//! Terminal settings, signals and waiting. Whatever ends the program, `restore` runs first.

use std::io::{self, ErrorKind};
use std::os::fd::RawFd;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{input, sys};

const STDIN: RawFd = 0;
const STDOUT: RawFd = 1;

const ENTER: &str = "\x1b]2;Usage\x07\x1b[?25l\x1b[2J\x1b[?1000h\x1b[?1006h";
const LEAVE: &str = "\x1b[?1006l\x1b[?1000l\x1b[?25h";

/// Sent by `cmux-usage ask-reset` to the running dashboard.
pub const ASK_RESET: i32 = libc::SIGUSR1;
/// Makes cmux show a notification for this tab.
pub const NOTIFY_ASK: &str = "\x1b]777;notify;Claude usage;An agent is asking to use a reset\x07";

static SAVED: OnceLock<sys::Termios> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Writes everything, or fails if the terminal has gone away.
pub fn write(text: &str) -> io::Result<()> {
    sys::write_all(STDOUT, text.as_bytes())
}

/// Clicks and keys arrive at once and unechoed; Ctrl-C still works.
pub fn enter() -> io::Result<()> {
    let current = sys::terminal_settings(STDIN)?;
    let mut settings = *SAVED.get_or_init(|| current);
    settings.c_lflag &= !(libc::ECHO | libc::ICANON);
    settings.c_iflag &= !libc::ICRNL;
    settings.c_cc[libc::VMIN] = 1;
    settings.c_cc[libc::VTIME] = 0;
    ACTIVE.store(true, Ordering::SeqCst);
    sys::set_terminal_settings(STDIN, &settings)?;
    write(ENTER)
}

/// Safe to call more than once, and when the terminal is already gone.
pub fn restore() {
    if !ACTIVE.swap(false, Ordering::SeqCst) {
        return;
    }
    let _ = write(LEAVE);
    if let Some(saved) = SAVED.get() {
        sys::discard_input(STDIN); // mouse reports meant for us
        let _ = sys::set_terminal_settings(STDIN, saved);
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

/// (columns, rows)
pub fn size() -> (usize, usize) {
    let (cols, rows) = sys::terminal_size(STDOUT);
    let or = |n: u16, default: usize| if n == 0 { default } else { n as usize };
    (or(cols, 100), or(rows, 30))
}

/// Signals and finished work both arrive as bytes in one pipe, so the main loop has one place
/// to sleep.
pub fn listen() -> io::Result<RawFd> {
    sys::signals_to_pipe(&[libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGWINCH, ASK_RESET])
}

/// Makes the main loop look for finished work.
pub fn wake() {
    sys::wake_with(0);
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
    let mut buf = [0u8; 1024];
    let [typed, signalled] = sys::wait_readable([STDIN, pipe], millis);
    if typed {
        match sys::read(STDIN, &mut buf) {
            Ok(0) => woken.hung_up = true,
            Ok(n) => woken.input = Some(with_rest_of_click(buf[..n].to_vec())),
            Err(e) => woken.hung_up = e.kind() != ErrorKind::Interrupted,
        }
    }
    if signalled {
        let n = sys::read(pipe, &mut buf).unwrap_or(0);
        woken.signals = buf[..n].iter().filter(|b| **b != 0).map(|b| *b as i32).collect();
    }
    woken
}

fn with_rest_of_click(mut input: Vec<u8>) -> Vec<u8> {
    let mut buf = [0u8; 1024];
    while input::cut_short(&input) && sys::wait_readable([STDIN], REST_OF_CLICK_MS) == [true] {
        match sys::read(STDIN, &mut buf) {
            Ok(n @ 1..) => input.extend_from_slice(&buf[..n]),
            _ => break, // a closed terminal shows again on the next call to `wait`
        }
    }
    input
}
