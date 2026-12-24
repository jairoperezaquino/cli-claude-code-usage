//! What the dashboard knows, when each source is due, and the reset question.

use jiff::{Timestamp, ZonedDateTime, civil::DateTime};
use serde_json::{Value, json};

use crate::input::{Button, Input};
use crate::parse::{self, ClaudeState, Credits, Limit, Offer, Section, Usage};

/// Bars and credits, from the usage API. It rate-limits (429) when polled every 2 min.
pub const REFRESH: i64 = 600;
/// `claude -p /usage` costs about a second of CPU, and only the slow-moving lists need it.
pub const LISTS_REFRESH: i64 = 3600;
const MAX_BACKOFF: i64 = 3600;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Job {
    pub api: bool,
    pub claude: bool,
}

#[derive(Debug)]
pub enum Event {
    Api(Result<Usage, String>),
    /// Output of `claude -p /usage`.
    Claude(Result<String, String>),
    JobDone,
    /// The tab running Claude Code's own reset command opened, or why it didn't.
    ResetOpened(Result<(), String>),
}

#[derive(Debug, PartialEq)]
pub enum Action {
    None,
    OpenReset,
}

pub struct State {
    pub limits: Vec<Limit>,
    pub limits_at: Option<Timestamp>,
    pub sections: Vec<Section>,
    pub offers: Vec<Offer>,
    pub credits: Option<Credits>,
    pub credits_err: Option<String>,
    pub credits_at: Option<Timestamp>,
    pub api_next: Timestamp,
    pub api_backoff: i64,
    pub claude_err: Option<String>,
    pub busy: bool,
    pub reset_asking: bool,
    /// The question was opened by `cmux-usage ask-reset`, not by someone at the keyboard.
    pub reset_by_agent: bool,
    pub reset_err: Option<String>,
    /// Age of the newest API-shaped data, live or cached: no need to ask again while it is fresh.
    usage_at: Option<Timestamp>,
    claude_next: Timestamp,
    claude_tried: Option<Timestamp>,
    forced: bool,
}

/// Wall clock throughout, so everything is due right after the Mac wakes up. A time far in the
/// future means the clock was set back.
fn due(next: Timestamp, now: Timestamp) -> bool {
    let wait = next.as_second() - now.as_second();
    wait <= 0 || wait > MAX_BACKOFF + 60
}

fn stale(at: Option<Timestamp>, now: Timestamp) -> bool {
    at.is_none_or(|at| !(-60..REFRESH).contains(&(now.as_second() - at.as_second())))
}

fn after(now: Timestamp, secs: i64) -> Timestamp {
    now.checked_add(jiff::SignedDuration::from_secs(secs)).unwrap_or(now)
}

/// Whether data from `at` replaces what we `have`. Data from the future doesn't count: it was dated
/// before the clock was set back, or saved in another time zone.
fn newer(at: Timestamp, have: Option<Timestamp>, now: Timestamp) -> bool {
    have.is_none_or(|have| at > have || have > after(now, 60))
}

impl Default for State {
    fn default() -> Self {
        State {
            limits: Vec::new(),
            limits_at: None,
            sections: Vec::new(),
            offers: Vec::new(),
            credits: None,
            credits_err: None,
            credits_at: None,
            api_next: Timestamp::UNIX_EPOCH,
            api_backoff: REFRESH,
            claude_err: None,
            busy: false,
            reset_asking: false,
            reset_by_agent: false,
            reset_err: None,
            usage_at: None,
            claude_next: Timestamp::UNIX_EPOCH,
            claude_tried: None,
            forced: false,
        }
    }
}

impl State {
    /// The next fetch to start, if any. The caller must run it and report `Event::JobDone`.
    pub fn next_job(&mut self, now: Timestamp) -> Option<Job> {
        if self.busy {
            return None;
        }
        let api = due(self.api_next, now) && (stale(self.usage_at, now) || stale(self.limits_at, now));
        // with the API failing, `claude -p /usage` keeps the bars going at the same pace
        let fallback = !api && stale(self.limits_at, now) && stale(self.claude_tried, now);
        let claude = self.forced || due(self.claude_next, now) || fallback;
        if !api && !claude {
            return None;
        }
        if claude {
            self.claude_tried = Some(now);
        }
        self.forced = false;
        self.busy = true;
        Some(Job { api, claude })
    }

    pub fn apply(&mut self, event: Event, now: &ZonedDateTime) {
        let at = now.timestamp();
        match event {
            Event::Api(Ok(Usage { credits: Err(e), limits })) => {
                self.apply_limits(limits, at, at);
                self.api_failed(e, at);
            }
            Event::Api(Ok(usage)) => {
                self.apply_usage(usage, at, at);
                self.api_backoff = REFRESH;
                self.api_next = after(at, REFRESH);
            }
            Event::Api(Err(e)) => self.api_failed(e, at),
            Event::Claude(Ok(text)) => {
                self.apply_limits(parse::limits_text(&text, now), at, at);
                self.sections = parse::sections(&text);
                self.claude_err = None;
                self.claude_next = after(at, LISTS_REFRESH);
            }
            Event::Claude(Err(e)) => {
                self.claude_err = Some(e);
                self.claude_next = after(at, REFRESH);
            }
            Event::JobDone => self.busy = false,
            Event::ResetOpened(result) => self.reset_err = result.err(),
        }
    }

    /// Keeps the last good value and waits longer each time, up to an hour.
    fn api_failed(&mut self, error: String, now: Timestamp) {
        self.credits_err = Some(error);
        self.api_next = after(now, self.api_backoff);
        self.api_backoff = (self.api_backoff * 2).min(MAX_BACKOFF);
    }

    fn apply_limits(&mut self, limits: Vec<Limit>, at: Timestamp, now: Timestamp) {
        if !limits.is_empty() && newer(at, self.limits_at, now) {
            self.limits = limits;
            self.limits_at = Some(at);
        }
    }

    fn apply_usage(&mut self, usage: Usage, at: Timestamp, now: Timestamp) {
        if let Ok(credits) = usage.credits
            && newer(at, self.credits_at, now)
        {
            self.credits = credits;
            self.credits_at = Some(at);
            self.credits_err = None;
        }
        self.apply_limits(usage.limits, at, now);
        if newer(at, self.usage_at, now) {
            self.usage_at = Some(at);
        }
    }

    /// Claude Code's own file: current offers, and its cached copy of the usage response.
    pub fn apply_claude_state(&mut self, file: ClaudeState, now: Timestamp) {
        if let Some(offers) = file.offers {
            self.offers = offers;
        }
        if let Some((at, usage)) = file.usage.filter(|(at, _)| *at <= after(now, 60)) {
            self.apply_usage(usage, at, now);
        }
    }

    /// Opens the question for an agent. True if it wasn't showing already.
    pub fn ask_for_agent(&mut self) -> bool {
        if self.reset_asking {
            return false;
        }
        (self.reset_asking, self.reset_by_agent, self.reset_err) = (true, true, None);
        true
    }

    pub fn on_input(&mut self, input: &Input) -> Action {
        if !self.busy && (input.clicked(Button::Refresh) || matches!(input.key, Some('r' | 'R'))) {
            self.forced = true;
        }
        if !self.reset_asking {
            if input.clicked(Button::Reset) {
                (self.reset_asking, self.reset_by_agent, self.reset_err) = (true, false, None);
            }
            return Action::None;
        }
        // only an explicit yes goes further, and a no in the same input wins
        let no = input.clicked(Button::No) || matches!(input.key, Some('n' | 'N' | '\x1b'));
        // an agent can type into the tab with `cmux send` but can't click, so its own question
        // takes a click
        let key_yes = !self.reset_by_agent && matches!(input.key, Some('y' | 'Y'));
        let yes = !no && (input.clicked(Button::Yes) || key_yes);
        if yes || no {
            self.reset_asking = false;
        }
        if yes { Action::OpenReset } else { Action::None }
    }

    // ---- ~/.cache/cmux-usage/credits.json, shared with the Python version ----

    pub fn saved_credits(&self, now: &ZonedDateTime) -> String {
        let local = |t: Timestamp| {
            t.to_zoned_datetime(now.time_zone().clone()).strftime("%Y-%m-%dT%H:%M:%S.%6f").to_string()
        };
        let credits = self
            .credits
            .as_ref()
            .map(|c| json!({"used": c.used, "limit": c.limit, "pct": c.pct, "currency": c.currency}));
        json!({
            "credits": credits,
            "credits_err": self.credits_err,
            "credits_at": self.credits_at.map(local),
            "credits_next": self.api_next.as_microsecond() as f64 / 1e6,
            "credits_backoff": self.api_backoff,
        })
        .to_string()
    }

    /// Ignores the file as a whole if any part of it is not as expected.
    pub fn load_credits(&mut self, text: &str, now: &ZonedDateTime) -> Option<()> {
        let saved: Value = serde_json::from_str(text).ok()?;
        let credits = match saved.get("credits")? {
            Value::Null => None,
            c => Some(Credits {
                used: c["used"].as_f64()?,
                limit: c["limit"].as_f64()?,
                pct: c["pct"].as_f64()?,
                currency: c["currency"].as_str()?.to_string(),
            }),
        };
        let at = match saved.get("credits_at")? {
            Value::Null => None,
            t => {
                let local: DateTime = t.as_str()?.parse().ok()?;
                Some(local.to_zoned_datetime(now.time_zone().clone()).ok()?.timestamp())
            }
        };
        let next = Timestamp::from_microsecond((saved["credits_next"].as_f64()? * 1e6) as i64).ok()?;
        let backoff = saved["credits_backoff"].as_f64()? as i64;
        self.credits_err = saved.get("credits_err")?.as_str().map(parse::clean);
        (self.credits, self.credits_at) = (credits, at);
        (self.api_next, self.api_backoff) = (next, backoff.clamp(REFRESH, MAX_BACKOFF));
        Some(())
    }
}
