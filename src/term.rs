//! Terminal settings, signals and waiting. Whatever ends the program, `restore` runs first.

use std::io;
use std::os::fd::RawFd;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use crate::input;

const ENTER: &str = "\x1b]2;Usage\x07\x1b[?25l\x1b[2J\x1b[?1000h\x1b[?1006h";
const LEAVE: &str = "\x1b[?1006l\x1b[?1000l\x1b[?25h";

/// Sent by `cmux-usage ask-reset` to the running dashboard.
pub const ASK_RESET: i32 = libc::SIGUSR1;
/// Makes cmux show a notification for this tab.
pub const NOTIFY_ASK: &str = "\x1b]777;notify;Claude usage;An agent is asking to use a reset\x07";

static SAVED: OnceLock<libc::termios> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);
static WAKE: AtomicI32 = AtomicI32::new(-1);

/// Writes everything, or fails if the terminal has gone away.
pub fn write(text: &str) -> io::Result<()> {
    let mut rest = text.as_bytes();
    while !rest.is_empty() {
        // SAFETY: the pointer and length describe `rest`.
        let n = unsafe { libc::write(1, rest.as_ptr().cast(), rest.len()) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        } else {
            rest = &rest[n as usize..];
        }
    }
    Ok(())
}

/// Clicks and keys arrive at once and unechoed; Ctrl-C still works.
pub fn enter() -> io::Result<()> {
    // SAFETY: termios is plain data, and both calls get valid pointers to it.
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(0, &mut t) != 0 {
            return Err(io::Error::last_os_error());
        }
        let saved = *SAVED.get_or_init(|| t);
        t = saved;
        t.c_lflag &= !(libc::ECHO | libc::ICANON);
        t.c_iflag &= !libc::ICRNL;
        t.c_cc[libc::VMIN] = 1;
        t.c_cc[libc::VTIME] = 0;
        ACTIVE.store(true, Ordering::SeqCst);
        if libc::tcsetattr(0, libc::TCSANOW, &t) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    write(ENTER)
}

/// Safe to call more than once, and when the terminal is already gone.
pub fn restore() {
    if !ACTIVE.swap(false, Ordering::SeqCst) {
        return;
    }
    let _ = write(LEAVE);
    if let Some(saved) = SAVED.get() {
        // SAFETY: `saved` came from tcgetattr. The flush drops mouse reports meant for us.
        unsafe {
            libc::tcflush(0, libc::TCIFLUSH);
            libc::tcsetattr(0, libc::TCSANOW, saved);
        }
    }
}

/// Restores on every normal way out of `main`; the panic hook covers the rest.
pub struct Guard;

impl Guard {
    pub fn new() -> io::Result<Guard> {
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            default(info);
        }));
        let guard = Guard;
        enter()?;
        Ok(guard)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        restore();
    }
}

pub fn size() -> (usize, usize) {
    // SAFETY: winsize is plain data and the pointer is valid for the call.
    let w = unsafe {
        let mut w: libc::winsize = std::mem::zeroed();
        libc::ioctl(1, libc::TIOCGWINSZ, &mut w);
        w
    };
    let or = |n: u16, default: usize| if n == 0 { default } else { n as usize };
    (or(w.ws_col, 100), or(w.ws_row, 30))
}

extern "C" fn on_signal(signal: libc::c_int) {
    wake_with(signal as u8);
}

/// Only async-signal-safe calls, because the signal handler uses it.
fn wake_with(byte: u8) {
    // SAFETY: writes one byte from a live local; a full or closed pipe is harmless.
    unsafe {
        let errno = *libc::__error();
        libc::write(WAKE.load(Ordering::Relaxed), (&raw const byte).cast(), 1);
        *libc::__error() = errno;
    }
}

/// Makes the main loop look for finished work.
pub fn wake() {
    wake_with(0);
}

/// Signals and finished work both arrive as bytes in one pipe, so the main loop has one place
/// to sleep.
pub fn listen() -> io::Result<RawFd> {
    let mut fds = [0; 2];
    // SAFETY: `fds` holds two ints as pipe() needs, and the handler is async-signal-safe.
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        for fd in fds {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK);
        }
        WAKE.store(fds[1], Ordering::SeqCst);
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGWINCH, ASK_RESET] {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_signal as *const () as usize;
            action.sa_flags = libc::SA_RESTART;
            libc::sigaction(signal, &action, std::ptr::null_mut());
        }
    }
    Ok(fds[0])
}

/// How long to wait for the rest of a mouse report. Only the Esc key pays it, as it looks like the
/// start of one.
const REST_OF_CLICK_MS: i32 = 50;

#[derive(Default)]
pub struct Woken {
    /// Bytes typed or clicked; None when nothing arrived.
    pub input: Option<Vec<u8>>,
    pub signals: Vec<i32>,
    pub hung_up: bool,
}

/// Sleeps until there is input, a signal, finished work or `millis` have passed.
pub fn wait(pipe: RawFd, millis: i32) -> Woken {
    let mut woken = Woken::default();
    let watch = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    let mut fds = [0, pipe].map(watch);
    let mut buf = [0u8; 1024];
    // SAFETY: `fds` and `buf` are valid for the lengths given.
    unsafe {
        libc::poll(fds.as_mut_ptr(), 2, millis);
        if fds[0].revents != 0 {
            match libc::read(0, buf.as_mut_ptr().cast(), buf.len()) {
                n if n > 0 => woken.input = Some(buf[..n as usize].to_vec()),
                0 => woken.hung_up = true,
                _ => woken.hung_up = io::Error::last_os_error().kind() != io::ErrorKind::Interrupted,
            }
            while let Some(input) = woken.input.as_mut().filter(|i| input::cut_short(i)) {
                if libc::poll(&mut watch(0), 1, REST_OF_CLICK_MS) <= 0 {
                    break;
                }
                let n = libc::read(0, buf.as_mut_ptr().cast(), buf.len());
                if n <= 0 {
                    break; // a closed terminal shows again on the next call
                }
                input.extend_from_slice(&buf[..n as usize]);
            }
        }
        if fds[1].revents != 0 {
            let n = libc::read(pipe, buf.as_mut_ptr().cast(), buf.len()).max(0) as usize;
            woken.signals = buf[..n].iter().filter(|b| **b != 0).map(|b| *b as i32).collect();
        }
    }
    woken
}
