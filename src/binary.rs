//! Notices when a new version of the dashboard has been installed.

use std::path::PathBuf;

use crate::fetch::{Stamp, stamp};

/// Our own binary. Restarts into a new one once it has been in place for a full check, so a
/// copy still being written is not started.
pub struct Binary {
    pub path: PathBuf,
    pub started: Option<Stamp>,
    pub seen: Option<Stamp>,
}

impl Binary {
    pub fn new(path: PathBuf) -> Binary {
        let started = stamp(&path);
        Binary { path, started, seen: started }
    }

    pub fn replaced(&mut self) -> bool {
        let now = stamp(&self.path);
        let settled = now.is_some() && now == self.seen;
        self.seen = now;
        settled && now != self.started
    }
}
