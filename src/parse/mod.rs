//! Turns what the sources say into plain data, with one file per source.
//! The JSON sources are undocumented, so anything missing or malformed is skipped.

mod api;
mod claude_file;
mod usage_text;

use jiff::Timestamp;

pub use api::{access_token, usage_json};
pub use claude_file::claude_state;
pub use usage_text::{limit_line, limits_text, sections};

#[derive(Clone, Debug, PartialEq)]
pub struct Limit {
    /// "session", "week (all models)", "week (Fable)"
    pub name: String,
    pub pct: i64,
    /// "Dec 25 at 6am", or empty when the window hasn't started
    pub resets: String,
    pub at: Option<Timestamp>,
}

impl Limit {
    /// The 5 hours of a session start with the first message. Until then nothing is used and
    /// there is no reset date.
    fn not_started(name: String) -> Limit {
        Limit { name, pct: 0, resets: String::new(), at: None }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub title: String,
    pub detail: String,
    /// (percent, text)
    pub reasons: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Credits {
    pub used: f64,
    pub limit: f64,
    pub pct: f64,
    pub currency: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub title: String,
    pub text: String,
}

/// One usage API response, live or from Claude Code's cache.
#[derive(Clone, Debug, PartialEq)]
pub struct Usage {
    pub limits: Vec<Limit>,
    /// None when credits are switched off for the account.
    pub credits: Result<Option<Credits>, String>,
}

/// What we use from `~/.claude.json`.
#[derive(Debug, Default)]
pub struct ClaudeState {
    /// None when the section is unreadable: the caller keeps what it has.
    pub offers: Option<Vec<Offer>>,
    pub usage: Option<(Timestamp, Usage)>,
}

/// Collapses whitespace and drops control characters, so outside text can't move the cursor.
pub fn clean(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").chars().filter(|c| !c.is_control()).collect()
}
