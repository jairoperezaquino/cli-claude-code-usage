//! Draws the state as lines of text with colours. No I/O and no clock of its own.

use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};

use crate::clock::{self, MONTHS};
use crate::input::Button;
use crate::parse::{Credits, Limit};
use crate::reset::Asker;
use crate::schedule::REFRESH;
use crate::screen::Line;
use crate::state::State;
use crate::style::*;
use crate::wrap::wrap;

const VERSION: &str = concat!("cmux-usage ", env!("CARGO_PKG_VERSION"));

/// A solid bar painted with background colour. `mark`, the fraction of the window elapsed, is a
/// thin white line inside its cell, like the time marker in Claude Code's own panel.
pub fn bar(pct: f64, width: usize, mark: Option<f64>) -> String {
    let fill = if pct < 50.0 {
        BAR_GREEN
    } else if pct < 80.0 {
        BAR_YELLOW
    } else {
        BAR_RED
    };
    let filled = ((width as f64 * pct / 100.0).round_ties_even().max(0.0) as usize).min(width);
    let at = mark.map(|m| ((width as f64 * m) as usize).min(width - 1));
    let mut out = String::new();
    let mut last = RESET;
    for i in 0..width {
        let bg = if i < filled { fill } else { BAR_EMPTY };
        if bg != last {
            out += bg.0;
            last = bg;
        }
        if at == Some(i) {
            out += &BAR_MARK.paint("│");
            last = RESET;
        } else {
            out.push(' ');
        }
    }
    out + RESET.0
}

/// Usage against an even burn: points over/under the clock, and where that rate ends up.
pub fn pace(pct: f64, frac: Option<f64>) -> String {
    let Some(frac) = frac else {
        return String::new();
    };
    let delta = pct - frac * 100.0;
    let (arrow, word) = if delta > 0.0 { ("▲", "over") } else { ("▼", "under") };
    // too early in the window to extrapolate
    let projected = (frac >= 0.1).then_some(pct / frac);
    let end = projected.unwrap_or(0.0);
    let color = if end <= 100.0 && delta <= 10.0 {
        GREEN
    } else if end <= 120.0 {
        YELLOW
    } else {
        RED
    };
    let tail = match projected {
        Some(p) => format!(" {}", DIM.paint(&format!("→ ~{p:>3.0}%"))),
        None => " ".repeat(8),
    };
    color.paint(&format!("{arrow}{:>3.0} {word:<5}", delta.abs())) + &tail
}

/// "week (all models)" -> "Week · all"
pub fn label(name: &str) -> String {
    let name = name.replace("session", "Session").replace("all models", "all");
    match name.strip_prefix("week (").and_then(|n| n.strip_suffix(')')).filter(|n| !n.is_empty()) {
        Some(which) => format!("Week · {which}"),
        None => name,
    }
}

/// 1234.5 -> "1,234.50"
pub fn money(value: f64) -> String {
    let text = format!("{:.2}", value.abs());
    let (whole, cents) = text.split_at(text.len() - 3);
    let mut out = String::from(if value < 0.0 { "-" } else { "" });
    for (i, digit) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out + cents
}

fn hour_minute(at: Timestamp, zone: &TimeZone) -> String {
    let t = at.to_zoned_datetime(zone.clone());
    format!("{:02}:{:02}", t.hour(), t.minute())
}

fn limit_line(l: &Limit, now: Timestamp, width: usize, show_date: bool) -> String {
    if l.resets.is_empty() {
        let what = if l.name == "session" { "starts with your next message" } else { "not started" };
        // the spaces stand in for the pace
        return bar_line(&label(&l.name), 0.0, None, width) + &" ".repeat(18) + &DIM.paint(what);
    }
    let frac = clock::elapsed(&l.name, l.at, now);
    let tail = match l.at {
        None => DIM.paint(&format!("resets {}", l.resets)),
        Some(at) => {
            let left = match clock::countdown(at, now) {
                Some(left) => format!("resets in {}", BOLD.paint(&left)),
                None => GREEN.paint("resetting…"),
            };
            let date = if show_date { format!("  {}", DIM.paint(&l.resets)) } else { String::new() };
            left + &date
        }
    };
    bar_line(&label(&l.name), l.pct as f64, frac, width) + &tail
}

fn credits_line(c: &Credits, s: &State, now: &ZonedDateTime, width: usize) -> String {
    let (frac, resets) = clock::month_progress(now);
    let sym = if c.currency == "USD" { "$".to_string() } else { format!("{} ", c.currency) };
    let used = BOLD.paint(&format!("{sym}{}", money(c.used)));
    let limit = format!("{sym}{}", money(c.limit));
    let month = MONTHS[resets.month() as usize - 1];
    let as_of = s.credits_at.map(|at| hour_minute(at, now.time_zone())).unwrap_or_default();
    let dates = DIM.paint(&format!("resets {month} {} · as of {as_of}", resets.day()));
    let stale = match &s.credits_err {
        Some(e) => format!("  {}", YELLOW.paint(&format!("stale ({e})"))),
        None => String::new(),
    };
    bar_line("Credits", c.pct, Some(frac), width) + &format!("{used} / {limit}  {dates}{stale}")
}

/// What limits and credits have in common: name, bar, percent and pace.
fn bar_line(name: &str, pct: f64, frac: Option<f64>, width: usize) -> String {
    let percent = BOLD.paint(&format!("{:>3}%", pct as i64));
    format!("  {name:<16} {} {percent}  {}  ", bar(pct, width, frac), pace(pct, frac))
}

fn header(s: &State, zone: &TimeZone) -> Line {
    let refresh = if s.schedule.busy() {
        BUTTON_BUSY.paint(" ↻ Refreshing… ") // same width, so that nothing moves
    } else {
        BUTTON.paint(" ↻ Refresh now ")
    };
    let status = match s.limits_at {
        Some(at) => {
            format!("updated {}:{:02}", hour_minute(at, zone), at.to_zoned_datetime(zone.clone()).second())
        }
        None => "loading…".to_string(),
    };
    Line::from(BOLD.paint("  Claude usage   "))
        .button(&refresh, Button::Refresh)
        .text("  ")
        .button(&BUTTON.paint(" ⟲ Use a reset "), Button::Reset)
        .text("   ")
        .text(&DIM.paint(&format!("{status} · every {} min · or press r", REFRESH / 60)))
}

fn question(asker: Asker) -> Line {
    let hint = match asker {
        Asker::User => "or press y / n",
        Asker::Agent => "asked by an agent · click Yes, or press n",
    };
    Line::from(NOTICE.paint("  Are you sure you want to use a reset?   "))
        .button(&BUTTON_YES.paint(" Yes, use it "), Button::Yes)
        .text("  ")
        .button(&BUTTON.paint(" No, keep it "), Button::No)
        .text("   ")
        .text(&DIM.paint(hint))
}

fn error_line(what: &str, error: &str) -> String {
    format!("  {} {}", RED.paint(what), DIM.paint(error))
}

pub fn render(s: &State, now: &ZonedDateTime, cols: usize) -> Vec<Line> {
    let zone = now.time_zone();
    // everything but the bar takes ~92 columns; on a narrow tab drop the dim reset date first
    let show_date = cols >= 92 + 20;
    let width = cols.saturating_sub(if show_date { 92 } else { 72 }).clamp(12, 40);
    let blank = Line::default;

    let mut out = vec![blank(), header(s, zone), blank()];
    if let Some(asker) = s.reset.asked_by {
        out.extend([question(asker), blank()]);
    }
    if let Some(e) = &s.reset.error {
        out.extend([error_line("couldn't open the usage page:", e).into(), blank()]);
    }
    if let Some(e) = &s.claude_err {
        out.extend([error_line("refresh failed:", e).into(), blank()]);
    }

    for offer in &s.offers {
        out.push(format!("  {}", NOTICE.paint(&format!("★ {}", offer.title))).into());
        let text = wrap(&offer.text, cols.saturating_sub(6).clamp(20, 100));
        out.extend(text.iter().map(|l| format!("    {}", DIM.paint(l)).into()));
    }
    if !s.offers.is_empty() {
        out.push(blank());
    }

    for (i, limit) in s.limits.iter().enumerate() {
        if i > 0 {
            out.push(blank());
        }
        out.push(limit_line(limit, now.timestamp(), width, show_date).into());
    }

    if let Some(c) = &s.credits {
        out.extend([blank(), credits_line(c, s, now, width).into()]);
    } else if let Some(e) = &s.credits_err {
        let e: String = e.chars().take(60).collect();
        let retry = hour_minute(s.schedule.api_wait().0, zone);
        let text = DIM.paint(&format!("unavailable ({e}) · retry {retry}"));
        out.extend([blank(), format!("  {:<16} {text}", "Credits").into()]);
    }

    for section in &s.sections {
        out.push(blank());
        out.push(format!("  {}  {}", BLUE.paint(&section.title), DIM.paint(&section.detail)).into());
        out.extend(section.reasons.iter().map(|(pct, text)| format!("    {pct:>3}%  {text}").into()));
    }
    out.extend([blank(), format!("  {}", DIM.paint(VERSION)).into()]);
    out
}
