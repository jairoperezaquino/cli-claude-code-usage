//! What the dashboard shows, and how events and input change it.

use jiff::{Timestamp, ZonedDateTime, civil::DateTime};
use serde_json::{Value, json};

use crate::input::{Button, Input};
use crate::parse::{self, ClaudeState, Credits, Limit, Offer, Section, Usage};
use crate::reset::{Action, Reset};
use crate::schedule::{Schedule, after, newer};

#[derive(Debug)]
pub enum Event {
    Api(Result<Usage, String>),
    /// Output of `claude -p /usage`.
    Claude(Result<String, String>),
    JobDone,
    /// The tab running Claude Code's own reset command opened, or why it didn't.
    ResetOpened(Result<(), String>),
}

#[derive(Default)]
pub struct State {
    pub limits: Vec<Limit>,
    pub limits_at: Option<Timestamp>,
    pub sections: Vec<Section>,
    pub offers: Vec<Offer>,
    pub credits: Option<Credits>,
    pub credits_err: Option<String>,
    pub credits_at: Option<Timestamp>,
    pub claude_err: Option<String>,
    pub reset: Reset,
    pub schedule: Schedule,
}

impl State {
    pub fn apply(&mut self, event: Event, now: &ZonedDateTime) {
        let at = now.timestamp();
        match event {
            Event::Api(Ok(Usage { credits: Err(e), limits })) => {
                self.apply_limits(limits, at, at);
                self.api_failed(e, at);
            }
            Event::Api(Ok(usage)) => {
                self.apply_usage(usage, at, at);
                self.schedule.api_worked(at);
            }
            Event::Api(Err(e)) => self.api_failed(e, at),
            Event::Claude(Ok(text)) => {
                self.apply_limits(parse::limits_text(&text, now), at, at);
                self.sections = parse::sections(&text);
                self.claude_err = None;
                self.schedule.claude_worked(at);
            }
            Event::Claude(Err(e)) => {
                self.claude_err = Some(e);
                self.schedule.claude_failed(at);
            }
            Event::JobDone => self.schedule.job_done(),
            Event::ResetOpened(result) => self.reset.error = result.err(),
        }
    }

    /// The last good value stays.
    fn api_failed(&mut self, error: String, now: Timestamp) {
        self.credits_err = Some(error);
        self.schedule.api_failed(now);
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
        self.schedule.usage_seen(at, now);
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

    pub fn on_input(&mut self, input: &Input) -> Action {
        if input.clicked(Button::Refresh) || matches!(input.key, Some('r' | 'R')) {
            self.schedule.refresh();
        }
        self.reset.on_input(input)
    }

    // ---- ~/.cache/cmux-usage/credits.json, shared with the Python version ----

    pub fn saved_credits(&self, now: &ZonedDateTime) -> String {
        let local = |t: Timestamp| {
            t.to_zoned_datetime(now.time_zone().clone()).strftime("%Y-%m-%dT%H:%M:%S.%6f").to_string()
        };
        let (next, backoff) = self.schedule.api_wait();
        let credits = self
            .credits
            .as_ref()
            .map(|c| json!({"used": c.used, "limit": c.limit, "pct": c.pct, "currency": c.currency}));
        json!({
            "credits": credits,
            "credits_err": self.credits_err,
            "credits_at": self.credits_at.map(local),
            "credits_next": next.as_microsecond() as f64 / 1e6,
            "credits_backoff": backoff,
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
        self.schedule.restore_api_wait(next, backoff);
        Some(())
    }
}
