//! Draws the state as lines of text with colours. No I/O and no clock of its own.

use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};

use crate::clock::{self, MONTHS};
use crate::input::Button;
use crate::parse::{Credits, Limit};
use crate::reset::Asker;
use crate::schedule::REFRESH;
use crate::state::State;
use crate::wrap::wrap;

const DIM: &str = "\x1b[2m";
const BOLD: &str = "\x1b[1m";
const RESET: &str = "\x1b[0m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const RED: &str = "\x1b[31m";
const BLUE: &str = "\x1b[34m";
const WHITE: &str = "\x1b[97m";
const BLACK: &str = "\x1b[30m";
const GREEN_BG: &str = "\x1b[42m";
const YELLOW_BG: &str = "\x1b[43m";
const RED_BG: &str = "\x1b[41m";
const TRACK_BG: &str = "\x1b[48;5;238m";

const TITLE: &str = "  Claude usage   ";
const REFRESH_NOW: &str = " ↻ Refresh now ";
const REFRESHING: &str = " ↻ Refreshing… "; // same width
const USE_RESET: &str = " ⟲ Use a reset ";
const ASK: &str = "  Are you sure you want to use a reset?   ";
const YES: &str = " Yes, use it ";
const NO: &str = " No, keep it ";
const HEADER_LINE: usize = 1;
const ASK_LINE: usize = 3;

/// The button at a line and 1-based column, as laid out by `render`.
pub fn button_at(line: usize, col: usize, asking: bool) -> Option<Button> {
    // each pair of buttons has a two-column gap
    let pair = |lead: &str, a: (&str, Button), b: (&str, Button)| {
        let a_start = lead.chars().count() + 1;
        let b_start = a_start + a.0.chars().count() + 2;
        let within = |start: usize, text: &str| (start..start + text.chars().count()).contains(&col);
        if within(a_start, a.0) {
            Some(a.1)
        } else if within(b_start, b.0) {
            Some(b.1)
        } else {
            None
        }
    };
    match line {
        HEADER_LINE => pair(TITLE, (REFRESH_NOW, Button::Refresh), (USE_RESET, Button::Reset)),
        ASK_LINE if asking => pair(ASK, (YES, Button::Yes), (NO, Button::No)),
        _ => None,
    }
}

/// A solid bar painted with background colour. `mark`, the fraction of the window elapsed, is a
/// thin white line inside its cell, like the time marker in Claude Code's own panel.
pub fn bar(pct: f64, width: usize, mark: Option<f64>) -> String {
    let fill = if pct < 50.0 {
        GREEN_BG
    } else if pct < 80.0 {
        YELLOW_BG
    } else {
        RED_BG
    };
    let filled = ((width as f64 * pct / 100.0).round_ties_even().max(0.0) as usize).min(width);
    let at = mark.map(|m| ((width as f64 * m) as usize).min(width - 1));
    let mut out = String::new();
    let mut last = "";
    for i in 0..width {
        let bg = if i < filled { fill } else { TRACK_BG };
        if bg != last {
            out.push_str(bg);
            last = bg;
        }
        if at == Some(i) {
            out.push_str(&format!("{WHITE}{BOLD}│{RESET}"));
            last = "";
        } else {
            out.push(' ');
        }
    }
    out + RESET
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
        Some(p) => format!(" {DIM}→ ~{p:>3.0}%{RESET}"),
        None => " ".repeat(8),
    };
    format!("{color}{arrow}{:>3.0} {word:<5}{RESET}{tail}", delta.abs())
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
    let frac = clock::elapsed(&l.name, l.at, now);
    let tail = match l.at {
        None => format!("{DIM}resets {}{RESET}", l.resets),
        Some(at) => {
            let left = match clock::countdown(at, now) {
                Some(left) => format!("resets in {BOLD}{left}{RESET}"),
                None => format!("{GREEN}resetting…{RESET}"),
            };
            let date = if show_date { format!("  {DIM}{}{RESET}", l.resets) } else { String::new() };
            left + &date
        }
    };
    let pct = l.pct as f64;
    format!(
        "  {:<16} {} {BOLD}{:>3}%{RESET}  {}  {tail}",
        label(&l.name),
        bar(pct, width, frac),
        l.pct,
        pace(pct, frac)
    )
}

fn credits_line(c: &Credits, s: &State, now: &ZonedDateTime, width: usize) -> String {
    let (frac, resets) = clock::month_progress(now);
    let sym = if c.currency == "USD" { "$".to_string() } else { format!("{} ", c.currency) };
    let as_of = s.credits_at.map(|at| hour_minute(at, now.time_zone())).unwrap_or_default();
    let stale = match &s.credits_err {
        Some(e) => format!("  {YELLOW}stale ({e}){RESET}"),
        None => String::new(),
    };
    format!(
        "  {:<16} {} {BOLD}{:>3}%{RESET}  {}  {BOLD}{sym}{}{RESET} / {sym}{}  \
         {DIM}resets {} {} · as of {as_of}{RESET}{stale}",
        "Credits",
        bar(c.pct, width, Some(frac)),
        c.pct as i64,
        pace(c.pct, Some(frac)),
        money(c.used),
        money(c.limit),
        MONTHS[resets.month() as usize - 1],
        resets.day(),
    )
}

pub fn render(s: &State, now: &ZonedDateTime, cols: usize) -> Vec<String> {
    let zone = now.time_zone();
    // everything but the bar takes ~92 columns; on a narrow tab drop the dim reset date first
    let show_date = cols >= 92 + 20;
    let width = cols.saturating_sub(if show_date { 92 } else { 72 }).clamp(12, 40);

    let status = match s.limits_at {
        Some(at) => {
            let t = at.to_zoned_datetime(zone.clone());
            format!("updated {}:{:02}", hour_minute(at, zone), t.second())
        }
        None => "loading…".to_string(),
    };
    let refresh = if s.schedule.busy() {
        format!("{TRACK_BG}{DIM}{REFRESHING}{RESET}")
    } else {
        format!("{TRACK_BG}{WHITE}{BOLD}{REFRESH_NOW}{RESET}")
    };
    let mut out = vec![
        String::new(),
        format!(
            "{BOLD}{TITLE}{RESET}{refresh}  {TRACK_BG}{WHITE}{BOLD}{USE_RESET}{RESET}   \
             {DIM}{status} · every {} min · or press r{RESET}",
            REFRESH / 60
        ),
        String::new(),
    ];
    let mut block = |line: String| out.extend([line, String::new()]);
    if let Some(asker) = s.reset.asked_by {
        let hint = match asker {
            Asker::User => "or press y / n",
            Asker::Agent => "asked by an agent · click Yes, or press n",
        };
        block(format!(
            "{YELLOW}{BOLD}{ASK}{RESET}{YELLOW_BG}{BLACK}{BOLD}{YES}{RESET}  \
             {TRACK_BG}{WHITE}{BOLD}{NO}{RESET}   {DIM}{hint}{RESET}"
        ));
    }
    if let Some(e) = &s.reset.error {
        block(format!("  {RED}couldn't open /limit-reset:{RESET} {DIM}{e}{RESET}"));
    }
    if let Some(e) = &s.claude_err {
        block(format!("  {RED}refresh failed:{RESET} {DIM}{e}{RESET}"));
    }

    for offer in &s.offers {
        out.push(format!("  {YELLOW}{BOLD}★ {}{RESET}", offer.title));
        let text = wrap(&offer.text, cols.saturating_sub(6).clamp(20, 100));
        out.extend(text.iter().map(|l| format!("    {DIM}{l}{RESET}")));
    }
    if !s.offers.is_empty() {
        out.push(String::new());
    }

    for limit in &s.limits {
        if out.last().is_some_and(|l| !l.is_empty()) {
            out.push(String::new());
        }
        out.push(limit_line(limit, now.timestamp(), width, show_date));
    }

    if let Some(c) = &s.credits {
        out.extend([String::new(), credits_line(c, s, now, width)]);
    } else if let Some(e) = &s.credits_err {
        let e: String = e.chars().take(60).collect();
        let retry = hour_minute(s.schedule.api_wait().0, zone);
        let line = format!("  {:<16} {DIM}unavailable ({e}) · retry {retry}{RESET}", "Credits");
        out.extend([String::new(), line]);
    }

    for section in &s.sections {
        out.push(String::new());
        out.push(format!("  {BLUE}{}{RESET}  {DIM}{}{RESET}", section.title, section.detail));
        out.extend(section.reasons.iter().map(|(pct, text)| format!("    {pct:>3}%  {text}")));
    }
    out
}
