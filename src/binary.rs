//! Notices when a new version of the dashboard has been installed.

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::fetch::{Stamp, stamp};

/// How long a new binary must stay the same before it is started, so that a copy still being
/// written is not. A little under the one-second tick, or it would often take a tick longer.
const SETTLE: Duration = Duration::from_millis(900);

/// Our own binary on disk.
pub struct Binary {
    path: PathBuf,
    started: Option<Stamp>,
    seen: Option<Stamp>,
    seen_since: Instant,
}

impl Binary {
    pub fn new(path: PathBuf) -> Binary {
        let started = stamp(&path);
        Binary { path, started, seen: started, seen_since: Instant::now() }
    }

    /// True once a new binary has been in place for a while. Call it often: it looks at the file
    /// each time.
    pub fn replaced(&mut self, now: Instant) -> bool {
        let found = stamp(&self.path);
        if found != self.seen {
            (self.seen, self.seen_since) = (found, now);
        }
        found.is_some() && found != self.started && now.duration_since(self.seen_since) >= SETTLE
    }

    /// Turns this process into the new binary. Returns only if that can't start, and then forgets
    /// about it.
    pub fn restart(&mut self) {
        let _ = Command::new(&self.path).exec();
        self.started = self.seen;
    }
}
