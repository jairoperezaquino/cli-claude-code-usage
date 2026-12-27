//! Runs the real program in a pseudo-terminal. Every outside command is a stand-in.

use std::fs;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const APP: &str = env!("CARGO_BIN_EXE_cmux-usage");
const LEAVE: &str = "\x1b[?1006l\x1b[?1000l\x1b[?25h";
const FAKE_TOKEN: &str = "fake-token-for-tests";

struct App {
    dir: PathBuf,
    child: Child,
    tty: fs::File,
    slave: OwnedFd,
    before: libc::termios,
    seen: String,
    all: String,
}

fn script(dir: &Path, name: &str, body: &str) {
    let path = dir.join("bin").join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn termios(fd: &impl AsRawFd) -> libc::termios {
    unsafe {
        let mut t = std::mem::zeroed();
        assert_eq!(libc::tcgetattr(fd.as_raw_fd(), &mut t), 0);
        t
    }
}

impl App {
    fn start(name: &str, setup: impl Fn(&Path)) -> App {
        Self::start_program(name, setup, |dir| {
            // a link, not a copy: macOS scans every new binary before its first run
            fs::hard_link(APP, dir.join("cmux-usage")).unwrap();
            dir.join("cmux-usage")
        })
    }

    fn start_program(name: &str, setup: impl Fn(&Path), program: impl Fn(&Path) -> PathBuf) -> App {
        let dir = std::env::temp_dir().join(format!("cmux-usage-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bin")).unwrap();
        let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
        // each stand-in logs its arguments
        let log = |n: &str| format!("echo \"{n} $*\" >> '{}/calls'", dir.display());
        script(&dir, "claude", &format!("{}\ncat '{fixtures}/usage.txt'", log("claude")));
        script(&dir, "open", &log("open"));
        script(
            &dir,
            "security",
            &format!(
                "{}\necho '{{\"claudeAiOauth\":{{\"accessToken\":\"{FAKE_TOKEN}\"}}}}'",
                log("security")
            ),
        );
        script(
            &dir,
            "curl",
            &format!(
                "{}\ncat > '{}/curl-stdin'\ncat '{fixtures}/usage_api.json'\nprintf '\\n200'",
                log("curl"),
                dir.display()
            ),
        );
        setup(&dir);
        let (mut master, mut slave) = (0, 0);
        let mut size = libc::winsize { ws_row: 50, ws_col: 160, ws_xpixel: 0, ws_ypixel: 0 };
        let (tty, slave) = unsafe {
            let null = std::ptr::null_mut();
            assert_eq!(libc::openpty(&mut master, &mut slave, null, null.cast(), &mut size), 0);
            for fd in [master, slave] {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            libc::fcntl(master, libc::F_SETFL, libc::O_NONBLOCK);
            (fs::File::from_raw_fd(master), OwnedFd::from_raw_fd(slave))
        };
        let before = termios(&slave);
        let mut cmd = Command::new(program(&dir));
        cmd.env("HOME", &dir).env("CMUX_USAGE_TEST_BIN", dir.join("bin"));
        cmd.stdin(slave.try_clone().unwrap())
            .stdout(slave.try_clone().unwrap())
            .stderr(slave.try_clone().unwrap());
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                libc::ioctl(0, libc::TIOCSCTTY as _, 0);
                Ok(())
            });
        }
        App { child: cmd.spawn().unwrap(), dir, tty, slave, before, seen: String::new(), all: String::new() }
    }

    fn read(&mut self) {
        let mut buf = [0; 65536];
        while let Ok(n @ 1..) = self.tty.read(&mut buf) {
            let text = String::from_utf8_lossy(&buf[..n]);
            self.seen += &text;
            self.all += &text;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    /// Waits for text in the output since the last call, and forgets everything up to it.
    fn wait_for(&mut self, text: &str) {
        let start = Instant::now();
        loop {
            self.read();
            if let Some(i) = self.seen.find(text) {
                self.seen.drain(..i + text.len());
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(30), "no {text:?} in {:?}", self.seen);
        }
    }

    fn ready(&mut self) {
        self.wait_for("Refresh now"); // drawn first as "Refreshing…": the fetch has finished
    }

    fn send(&mut self, bytes: &str) {
        use std::io::Write;
        self.tty.write_all(bytes.as_bytes()).unwrap();
    }

    /// Waits until the app has taken everything sent so far.
    fn wait_until_read(&self) {
        let start = Instant::now();
        let mut unread: libc::c_int = 1;
        while unread > 0 {
            assert!(start.elapsed() < Duration::from_secs(30), "input is never read");
            std::thread::yield_now();
            assert_eq!(unsafe { libc::ioctl(self.slave.as_raw_fd(), libc::FIONREAD, &mut unread) }, 0);
        }
    }

    fn signal(&self, signal: i32) {
        unsafe { libc::kill(self.child.id() as i32, signal) };
    }

    fn wait_exit(&mut self) -> ExitStatus {
        let start = Instant::now();
        loop {
            self.read();
            if let Some(status) = self.child.try_wait().unwrap() {
                self.read();
                return status;
            }
            assert!(start.elapsed() < Duration::from_secs(30), "still running");
        }
    }

    fn assert_restored(&self) {
        assert!(self.seen.contains(LEAVE), "{:?}", self.seen);
        let now = termios(&self.tty); // macOS revokes the other side once the program exits
        assert_eq!(
            (now.c_lflag, now.c_iflag, now.c_cc),
            (self.before.c_lflag, self.before.c_iflag, self.before.c_cc)
        );
    }

    fn calls(&self, name: &str) -> Vec<String> {
        let all = fs::read_to_string(self.dir.join("calls")).unwrap_or_default();
        all.lines().filter(|l| l.split(' ').next() == Some(name)).map(String::from).collect()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        // macOS holds a process in exit until its terminal output is read or the terminal closes
        self.tty = fs::File::open("/dev/null").unwrap();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn starts_and_ctrl_c_restores_the_terminal() {
    let mut app = App::start("ctrl-c", |_| {});
    app.ready();
    assert_ne!(termios(&app.slave).c_lflag, app.before.c_lflag);
    app.send("\x03");
    assert!(app.wait_exit().success());
    app.assert_restored();
}

#[test]
fn sigterm_restores_the_terminal() {
    let mut app = App::start("term", |_| {});
    app.ready();
    app.signal(libc::SIGTERM);
    assert_eq!(app.wait_exit().code(), Some(128 + libc::SIGTERM));
    app.assert_restored();
}

#[test]
fn hangup_signal_restores_the_terminal() {
    let mut app = App::start("hup", |_| {});
    app.ready();
    app.signal(libc::SIGHUP);
    app.wait_exit();
    app.assert_restored();
}

#[test]
fn closed_tab_ends_the_program() {
    let mut app = App::start("closed", |_| {});
    app.ready();
    let null = fs::File::open("/dev/null").unwrap();
    app.tty = null.try_clone().unwrap(); // closes the terminal side
    app.slave = null.into();
    let start = Instant::now();
    while app.child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(5), "still running after the tab closed");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn an_error_with_nowhere_to_print_it_is_not_a_crash() {
    // as when the tab closes while the app is drawing
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut cmd = Command::new(APP);
    cmd.env("HOME", "/nonexistent").env("CMUX_USAGE_TEST_BIN", "/nonexistent");
    let status = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(writer).status().unwrap();
    assert_eq!((status.code(), status.signal()), (Some(1), None));
}

#[test]
fn panic_restores_the_terminal() {
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/debug/examples/panic");
    let mut app = App::start_program("panic", |_| {}, |_| example.clone());
    let status = app.wait_exit();
    assert!(!status.success() || status.signal().is_some());
    app.assert_restored();
    assert!(app.seen.find(LEAVE) < app.seen.find("on purpose"), "message comes after the restore");
}

#[test]
fn token_stays_out_of_arguments_files_and_screen() {
    let mut app = App::start("token", |_| {});
    app.ready();
    assert!(fs::read_to_string(app.dir.join("curl-stdin")).unwrap().contains(FAKE_TOKEN));
    assert!(!fs::read_to_string(app.dir.join("calls")).unwrap().contains(FAKE_TOKEN));
    assert!(
        !fs::read_to_string(app.dir.join(".cache/cmux-usage/credits.json")).unwrap().contains(FAKE_TOKEN)
    );
    // the button is in the header, so the rest of that screen can still be on its way
    let start = Instant::now();
    while !app.all.contains("Last 7d") {
        assert!(start.elapsed() < Duration::from_secs(30), "lists never drawn: {:?}", app.all);
        app.read();
    }
    assert!(!app.all.contains(FAKE_TOKEN), "token on screen");
}

#[test]
fn failures_are_shown_and_do_not_stop_it() {
    let mut app = App::start("failures", |dir| {
        script(dir, "claude", "echo 'claude is\nbroken' >&2; exit 3");
        script(dir, "curl", "cat >/dev/null; printf '{}\\n429'");
        fs::write(dir.join(".claude.json"), "{\"cachedGrowth").unwrap();
    });
    app.wait_for("refresh failed:");
    app.wait_for("claude is broken");
    // drawn before those two, or in one redraw with them, in which case the order differs
    for text in ["unavailable (HTTP 429)", "Refresh now"] {
        app.seen = app.all.clone();
        app.wait_for(text);
    }
    app.send("r");
    app.wait_for("Refreshing");
}

#[test]
fn only_yes_opens_the_usage_page() {
    let mut app = App::start("reset", |_| {});
    app.ready();
    let button = "\x1b[<0;36;2M";
    app.send("y"); // no question yet
    app.send(button);
    app.wait_for("Are you sure");
    app.send("n");
    app.wait_for("\x1b[J");
    app.send(button);
    app.wait_for("Are you sure");
    assert_eq!(app.calls("open"), Vec::<String>::new());
    app.send("y");
    let start = Instant::now();
    while app.calls("open").is_empty() {
        app.read();
        assert!(start.elapsed() < Duration::from_secs(5));
    }
    assert_eq!(app.calls("open"), ["open https://claude.ai/settings/usage"]);
    // the app never runs the reset itself
    assert!(app.calls("claude").iter().all(|c| c.ends_with(" /usage")), "{:?}", app.calls("claude"));
}

#[test]
fn a_click_split_across_two_reads_still_counts() {
    let mut app = App::start("split", |_| {});
    app.ready();
    let button = "\x1b[<0;36;2M";
    for cut in [1, 2, 6, 9] {
        // the rest must come soon after the app has read the start, so allow for a busy machine
        let mut gaps = vec![];
        let opened = (0..5).any(|_| {
            app.send(&button[..cut]);
            app.wait_until_read();
            let start = Instant::now();
            app.send(&button[cut..]);
            gaps.push(start.elapsed());
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(1) && !app.seen.contains("Are you sure") {
                app.read();
            }
            app.seen.contains("Are you sure")
        });
        assert!(opened, "lost when split after {cut} bytes, sent {gaps:?} apart");
        app.wait_for("Are you sure");
        app.send("\x1b"); // Esc on its own is still a no
        app.wait_for("\x1b[J");
    }
}

#[test]
fn replaced_binary_is_started() {
    let mut app = App::start("reload", |_| {});
    app.ready();
    let new = app.dir.join("new");
    fs::copy(APP, &new).unwrap();
    fs::rename(&new, app.dir.join("cmux-usage")).unwrap();
    app.wait_for(LEAVE);
    app.wait_for("\x1b[?1000h");
    app.ready();
    app.send("\x03");
    assert!(app.wait_exit().success());
    app.assert_restored();
}

#[test]
fn broken_replacement_is_ignored() {
    let mut app = App::start("broken", |_| {});
    app.ready();
    fs::write(app.dir.join("new"), "not a program").unwrap();
    fs::rename(app.dir.join("new"), app.dir.join("cmux-usage")).unwrap();
    app.wait_for(LEAVE);
    app.wait_for("Claude usage"); // the old one carries on
    app.send("\x03");
    assert!(app.wait_exit().success());
    app.assert_restored();
}

#[test]
fn an_agent_can_ask_but_not_answer() {
    let mut app = App::start("agent", |_| {});
    app.ready();
    let ask = |app: &App| {
        let mut cmd = Command::new(APP);
        cmd.arg("ask-reset").env("HOME", &app.dir).env("CMUX_USAGE_TEST_BIN", app.dir.join("bin"));
        cmd.output().unwrap()
    };
    // the stand-in keeps this away from a real dashboard
    script(&app.dir, "pgrep", "exit 1");
    assert_eq!(ask(&app).status.code(), Some(1));
    script(&app.dir, "pgrep", &format!("echo {}", app.child.id()));
    assert!(ask(&app).status.success());
    app.wait_for("]777;notify;");
    app.wait_for("asked by an agent");
    app.send("y");
    std::thread::sleep(Duration::from_millis(300));
    app.send("n");
    app.wait_for("\x1b[J"); // still open until now
    assert_eq!(app.calls("open"), Vec::<String>::new());
}
