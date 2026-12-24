//! Subprocesses and files. Nothing here decides when to run or how to show the result.

use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use jiff::tz::TimeZone;

use crate::parse::{self, Usage};

const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
/// Claude Code's own command. It is only ever opened in a new tab, after an explicit yes.
const RESET_COMMAND: &str = "claude /limit-reset";

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

pub fn claude_state_path() -> PathBuf {
    home().join(".claude.json")
}

fn credits_path() -> PathBuf {
    home().join(".cache/cmux-usage/credits.json")
}

/// Debug builds can swap every program for a stand-in, so tests never reach the real ones.
fn program(path: &str) -> PathBuf {
    #[cfg(debug_assertions)]
    if let Some(dir) = std::env::var_os("CMUX_USAGE_TEST_BIN") {
        return PathBuf::from(dir).join(path.rsplit('/').next().unwrap_or(path));
    }
    PathBuf::from(path)
}

pub struct Output {
    pub ok: bool,
    pub status: String,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    /// The first 200 characters of what the program said went wrong, on one line.
    fn message(&self) -> String {
        let text = if self.stderr.trim().is_empty() { &self.stdout } else { &self.stderr };
        let text: String = parse::clean(text).chars().take(200).collect();
        if text.is_empty() { self.status.clone() } else { text }
    }
}

fn read_both(child: &mut Child, deadline: Instant) -> io::Result<[Vec<u8>; 2]> {
    let (mut stdout, mut stderr) = (child.stdout.take(), child.stderr.take());
    let mut data = [Vec::new(), Vec::new()];
    let mut buf = [0u8; 8192];
    loop {
        let fd =
            |raw: Option<RawFd>| libc::pollfd { fd: raw.unwrap_or(-1), events: libc::POLLIN, revents: 0 };
        let mut fds =
            [fd(stdout.as_ref().map(|s| s.as_raw_fd())), fd(stderr.as_ref().map(|s| s.as_raw_fd()))];
        if fds.iter().all(|f| f.fd < 0) {
            return Ok(data);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        // SAFETY: `fds` is a valid array of two pollfd for the duration of the call.
        unsafe { libc::poll(fds.as_mut_ptr(), 2, left.as_millis() as i32 + 1) };
        if fds[0].revents != 0 {
            match stdout.as_mut().map_or(Ok(0), |s| s.read(&mut buf))? {
                0 => stdout = None,
                n => data[0].extend_from_slice(&buf[..n]),
            }
        }
        if fds[1].revents != 0 {
            match stderr.as_mut().map_or(Ok(0), |s| s.read(&mut buf))? {
                0 => stderr = None,
                n => data[1].extend_from_slice(&buf[..n]),
            }
        }
    }
}

/// Runs a program to completion, or kills it after `timeout`.
pub fn run(cmd: &mut Command, input: Option<&str>, timeout: Duration) -> Result<Output, String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let deadline = Instant::now() + timeout;
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child =
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("{name}: {e}"))?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        let _ = stdin.write_all(text.as_bytes()); // a program that quit early reports its own error
    }
    let result = read_both(&mut child, deadline).and_then(|data| {
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok((data, status));
            }
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    let ([stdout, stderr], status) = result.map_err(|e| {
        let _ = child.kill();
        let _ = child.wait();
        match e.kind() {
            io::ErrorKind::TimedOut => format!("{name} timed out after {} s", timeout.as_secs()),
            _ => format!("{name}: {e}"),
        }
    })?;
    Ok(Output {
        ok: status.success(),
        status: status.to_string(),
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    })
}

/// Session and week limits plus the "what's contributing" lists. The flags skip MCP servers,
/// settings, tools and the session file that each call would otherwise leave behind.
pub fn claude_usage() -> Result<String, String> {
    let mut cmd = Command::new(program("claude"));
    cmd.args(["-p", "--no-session-persistence", "--strict-mcp-config"]);
    cmd.args(["--setting-sources=", "--tools=", "/usage"]);
    let out = run(&mut cmd, None, Duration::from_secs(90))?;
    if !out.ok || !out.stdout.contains("used") {
        return Err(out.message());
    }
    Ok(out.stdout)
}

fn token() -> Result<String, String> {
    let mut cmd = Command::new(program("/usr/bin/security"));
    cmd.args(["find-generic-password", "-s", "Claude Code-credentials", "-w"]);
    parse::access_token(&run(&mut cmd, None, Duration::from_secs(10))?.stdout)
}

/// The usage API, through the curl that ships with macOS: no TLS library to link and update.
/// The token goes in on stdin, so it never shows up in a process list.
pub fn api_usage(zone: &TimeZone) -> Result<Usage, String> {
    let config = format!(
        "url = \"{USAGE_URL}\"\nheader = \"Authorization: Bearer {}\"\nheader = \"anthropic-beta: oauth-2025-04-20\"\n",
        token()?
    );
    let mut cmd = Command::new(program("/usr/bin/curl"));
    // -q: a ~/.curlrc could turn on logging that includes headers
    cmd.args(["-q", "-sS", "--proto", "=https", "--max-time", "20"]);
    cmd.args(["-w", "\n%{http_code}", "--config", "-"]);
    let out = run(&mut cmd, Some(&config), Duration::from_secs(25))?;
    if !out.ok {
        return Err(out.message());
    }
    match out.stdout.rsplit_once('\n') {
        Some((body, "200")) => parse::usage_json(body, zone),
        Some((_, code)) => Err(format!("HTTP {code}")),
        None => Err("empty response".to_string()),
    }
}

/// Opens a tab where Claude Code itself asks about the reset. Nothing here spends one.
pub fn open_reset_tab() -> Result<(), String> {
    let mut cmd = Command::new(program("cmux"));
    // claude asks whether to trust the home folder every time, so prefer ~/scratch if there is one
    let scratch = home().join("scratch");
    let dir = if scratch.is_dir() { scratch } else { home() };
    cmd.args(["new-surface", "--working-directory"]).arg(dir);
    cmd.args(["--command", RESET_COMMAND, "--focus", "true"]);
    let out = run(&mut cmd, None, Duration::from_secs(15))?;
    if out.ok { Ok(()) } else { Err(out.message()) }
}

/// Asks the running dashboard to show the reset question. It never answers it.
pub fn ask_running_dashboard() -> Result<(), String> {
    let mut cmd = Command::new(program("/usr/bin/pgrep"));
    let found = run(cmd.args(["-x", "cmux-usage"]), None, Duration::from_secs(5))?.stdout;
    let me = std::process::id() as i32;
    let pids = found.lines().filter_map(|l| l.trim().parse::<i32>().ok()).filter(|p| *p > 1 && *p != me);
    // SAFETY: kill takes plain integers.
    let asked = pids.filter(|p| unsafe { libc::kill(*p, crate::term::ASK_RESET) } == 0).count();
    if asked == 0 { Err("the dashboard is not running".to_string()) } else { Ok(()) }
}

/// Changes whenever a file is written or replaced: modification time and inode.
pub type Stamp = (i64, i64, u64);

pub fn stamp(path: &Path) -> Option<Stamp> {
    let m = fs::metadata(path).ok()?;
    Some((m.mtime(), m.mtime_nsec(), m.ino()))
}

pub fn load_credits() -> Option<String> {
    fs::read_to_string(credits_path()).ok()
}

pub fn save_credits(json: &str) -> io::Result<()> {
    let path = credits_path();
    fs::create_dir_all(path.parent().unwrap_or(&path))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json)?;
    fs::rename(tmp, path)
}
