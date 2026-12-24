//! When each source is due. No I/O and no clock of its own.
//!
//! It goes by the wall clock, so everything is due right after the Mac wakes up.

use jiff::{SignedDuration, Timestamp};

use crate::fetch::Stamp;

/// Seconds between calls to the usage API. It rate-limits (429) when polled every 2 min.
pub const REFRESH: i64 = 600;
/// `claude -p /usage` costs about a second of CPU, and only the slow-moving lists need it.
const LISTS_REFRESH: i64 = 3600;
const MAX_BACKOFF: i64 = 3600;
/// Claude Code rewrites `~/.claude.json` constantly while in use, but renews the usage copy in it at
/// most about once a minute.
const FILE_INTERVAL: i64 = 60;
/// Offers start and end by the clock, so reread now and then even if the file didn't change.
const FILE_MAX_AGE: i64 = 600;

/// What to fetch now, in one go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Job {
    pub api: bool,
    pub claude: bool,
}

pub struct Schedule {
    /// A job is running. There is only ever one.
    busy: bool,
    refresh_asked: bool,
    api_next: Timestamp,
    /// How long to wait after the next failure.
    api_backoff: i64,
    /// Time of the newest API response, live or from Claude Code's cache.
    usage_at: Option<Timestamp>,
    claude_next: Timestamp,
    claude_tried: Option<Timestamp>,
    /// None when `~/.claude.json` should be read at once.
    file_read_at: Option<Timestamp>,
    file_stamp: Option<Stamp>,
}

impl Default for Schedule {
    /// Everything is due.
    fn default() -> Self {
        Schedule {
            busy: false,
            refresh_asked: false,
            api_next: Timestamp::UNIX_EPOCH,
            api_backoff: REFRESH,
            usage_at: None,
            claude_next: Timestamp::UNIX_EPOCH,
            claude_tried: None,
            file_read_at: None,
            file_stamp: None,
        }
    }
}

impl Schedule {
    /// The next job to start, if any. The caller must run it, and call `job_done` after.
    /// `limits_at` is the time of the limits on screen, whichever source they came from.
    pub fn next_job(&mut self, limits_at: Option<Timestamp>, now: Timestamp) -> Option<Job> {
        if self.busy {
            return None;
        }
        // no need to ask while Claude Code's cached copy is fresh
        let api = due(self.api_next, now) && (stale(self.usage_at, now) || stale(limits_at, now));
        // with the API failing, `claude -p /usage` keeps the bars going at the same pace
        let fallback = !api && stale(limits_at, now) && stale(self.claude_tried, now);
        let claude = self.refresh_asked || due(self.claude_next, now) || fallback;
        if !api && !claude {
            return None;
        }
        if claude {
            self.claude_tried = Some(now);
        }
        self.refresh_asked = false;
        self.busy = true;
        Some(Job { api, claude })
    }

    pub fn job_done(&mut self) {
        self.busy = false;
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    /// Runs `claude -p /usage` as soon as possible, unless a job is already running.
    pub fn refresh(&mut self) {
        self.refresh_asked |= !self.busy;
    }

    /// Usage data from `at` came in, live or cached.
    pub fn usage_seen(&mut self, at: Timestamp, now: Timestamp) {
        if newer(at, self.usage_at, now) {
            self.usage_at = Some(at);
        }
    }

    pub fn api_worked(&mut self, now: Timestamp) {
        self.api_backoff = REFRESH;
        self.api_next = after(now, REFRESH);
    }

    /// Waits longer each time, up to an hour.
    pub fn api_failed(&mut self, now: Timestamp) {
        self.api_next = after(now, self.api_backoff);
        self.api_backoff = (self.api_backoff * 2).min(MAX_BACKOFF);
    }

    pub fn claude_worked(&mut self, now: Timestamp) {
        self.claude_next = after(now, LISTS_REFRESH);
        self.file_read_at = None; // the call also renews Claude Code's cache
    }

    pub fn claude_failed(&mut self, now: Timestamp) {
        self.claude_next = after(now, REFRESH);
        self.file_read_at = None;
    }

    /// Whether to read `~/.claude.json` now. `stamp` looks at the file, which is not needed on most calls.
    pub fn file_due(&mut self, now: Timestamp, stamp: impl FnOnce() -> Option<Stamp>) -> bool {
        let age = self.file_read_at.map_or(i64::MAX, |at| (now.as_second() - at.as_second()).abs());
        if age < FILE_INTERVAL {
            return false;
        }
        let stamp = stamp();
        if age < FILE_MAX_AGE && stamp == self.file_stamp {
            return false;
        }
        (self.file_read_at, self.file_stamp) = (Some(now), stamp);
        true
    }

    /// When the API is next due, and how long to wait after a failure then. Kept across restarts,
    /// so that restarting doesn't get around the backoff.
    pub fn api_wait(&self) -> (Timestamp, i64) {
        (self.api_next, self.api_backoff)
    }

    pub fn restore_api_wait(&mut self, next: Timestamp, backoff: i64) {
        (self.api_next, self.api_backoff) = (next, backoff.clamp(REFRESH, MAX_BACKOFF));
    }
}

/// A time far in the future means the clock was set back.
fn due(next: Timestamp, now: Timestamp) -> bool {
    let wait = next.as_second() - now.as_second();
    wait <= 0 || wait > MAX_BACKOFF + 60
}

fn stale(at: Option<Timestamp>, now: Timestamp) -> bool {
    at.is_none_or(|at| !(-60..REFRESH).contains(&(now.as_second() - at.as_second())))
}

pub fn after(now: Timestamp, secs: i64) -> Timestamp {
    now.checked_add(SignedDuration::from_secs(secs)).unwrap_or(now)
}

/// Whether data from `at` replaces what we `have`. Data from the future doesn't count: it was dated
/// before the clock was set back, or saved in another time zone.
pub fn newer(at: Timestamp, have: Option<Timestamp>, now: Timestamp) -> bool {
    have.is_none_or(|have| at > have || have > after(now, 60))
}
