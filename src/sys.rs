//! The system calls Rust's standard library doesn't offer, each behind a safe function. All `unsafe`
//! code is here; the compiler refuses it anywhere else.

use std::io::{self, ErrorKind};
use std::os::fd::RawFd;
use std::sync::atomic::{AtomicI32, Ordering};

pub use libc::termios as Termios;

fn check(result: libc::c_int) -> io::Result<()> {
    if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

fn check_len(result: isize) -> io::Result<usize> {
    usize::try_from(result).map_err(|_| io::Error::last_os_error())
}

pub fn read(fd: RawFd, buf: &mut [u8]) -> io::Result<usize> {
    // SAFETY: the pointer and length describe `buf`.
    check_len(unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) })
}

pub fn write_all(fd: RawFd, mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        // SAFETY: the pointer and length describe `bytes`.
        match check_len(unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) }) {
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Sleeps until one of `fds` has something to read or was closed, or `millis` have passed. Says which
/// ones; none after a signal. Negative ones are skipped.
pub fn wait_readable<const N: usize>(fds: [RawFd; N], millis: i32) -> [bool; N] {
    let mut fds = fds.map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
    // SAFETY: `fds` is a valid array of N pollfd for the duration of the call.
    unsafe { libc::poll(fds.as_mut_ptr(), N as libc::nfds_t, millis) };
    fds.map(|fd| fd.revents != 0)
}

pub fn terminal_settings(fd: RawFd) -> io::Result<Termios> {
    // SAFETY: termios is plain data, and the pointer is valid for the call.
    unsafe {
        let mut settings = std::mem::zeroed();
        check(libc::tcgetattr(fd, &mut settings))?;
        Ok(settings)
    }
}

pub fn set_terminal_settings(fd: RawFd, settings: &Termios) -> io::Result<()> {
    // SAFETY: the pointer is valid for the call.
    check(unsafe { libc::tcsetattr(fd, libc::TCSANOW, settings) })
}

pub fn discard_input(fd: RawFd) {
    // SAFETY: takes plain integers.
    unsafe { libc::tcflush(fd, libc::TCIFLUSH) };
}

/// (columns, rows), both 0 if unknown.
pub fn terminal_size(fd: RawFd) -> (u16, u16) {
    // SAFETY: winsize is plain data and the pointer is valid for the call.
    let size = unsafe {
        let mut size: libc::winsize = std::mem::zeroed();
        libc::ioctl(fd, libc::TIOCGWINSZ, &mut size);
        size
    };
    (size.ws_col, size.ws_row)
}

/// False if there is no such process, or it isn't ours.
pub fn send_signal(pid: i32, signal: i32) -> bool {
    // SAFETY: takes plain integers.
    unsafe { libc::kill(pid, signal) == 0 }
}

/// The end of the wake pipe to write to.
static WAKE: AtomicI32 = AtomicI32::new(-1);

/// Creates the wake pipe and returns the end to read. From then on, each of `signals` arrives there
/// as a byte with its number.
pub fn signals_to_pipe(signals: &[i32]) -> io::Result<RawFd> {
    let mut fds = [0; 2];
    // SAFETY: `fds` holds two ints as pipe() needs, and the handler is async-signal-safe.
    unsafe {
        check(libc::pipe(fds.as_mut_ptr()))?;
        for fd in fds {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK);
        }
        WAKE.store(fds[1], Ordering::SeqCst);
        for signal in signals {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_signal as *const () as usize;
            action.sa_flags = libc::SA_RESTART;
            libc::sigaction(*signal, &action, std::ptr::null_mut());
        }
    }
    Ok(fds[0])
}

extern "C" fn on_signal(signal: libc::c_int) {
    wake_with(signal as u8);
}

/// Puts a byte in the wake pipe. Only async-signal-safe calls, because the signal handler uses it.
pub fn wake_with(byte: u8) {
    // SAFETY: writes one byte from a live local; a full or closed pipe is harmless.
    unsafe {
        let errno = *libc::__error();
        libc::write(WAKE.load(Ordering::Relaxed), (&raw const byte).cast(), 1);
        *libc::__error() = errno;
    }
}
