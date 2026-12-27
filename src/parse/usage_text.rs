//! The text `claude -p /usage` prints.

use jiff::ZonedDateTime;

use super::{Limit, Section, clean};
use crate::clock;

/// "Current session: 1% used · 14m of 5h · resets Dec 11 at 10:30pm (America/Sao_Paulo)"
/// The middle "· 14m of 5h" / "· day 1 of 7" part and the zone are optional.
pub fn limit_line(line: &str, now: &ZonedDateTime) -> Option<Limit> {
    let body = line.trim().strip_prefix("Current ")?;
    let (name, pct, rest) = body.match_indices(": ").filter(|(i, _)| *i > 0).find_map(|(i, sep)| {
        let (digits, rest) = body[i + sep.len()..].split_once("% used")?;
        let numeric = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
        numeric.then_some((&body[..i], digits, rest))
    })?;
    if rest.is_empty() && pct == "0" {
        return Some(Limit::not_started(clean(name)));
    }
    let rest = rest.strip_prefix(" · ")?;
    let resets = match rest.split_once(" · resets ") {
        Some((middle, after)) if !middle.is_empty() => after,
        _ => rest.strip_prefix("resets ")?,
    };
    let (resets, zone) = match resets.strip_suffix(')').and_then(|r| r.split_once(" (")) {
        Some((text, zone)) => (text, Some(zone)),
        None => (resets, None),
    };
    Some(Limit {
        name: clean(name),
        pct: pct.parse().ok()?,
        resets: clean(resets),
        at: clock::parse_reset(resets, zone, now),
    })
}

pub fn limits_text(text: &str, now: &ZonedDateTime) -> Vec<Limit> {
    text.lines().filter_map(|l| limit_line(l, now)).collect()
}

/// "  64%  Start fresh when you switch tasks · run /clear" -> ("64", "Start fresh …")
fn reason(line: &str) -> Option<(String, String)> {
    let body = line.trim_start();
    let (pct, rest) = body.split_once('%')?;
    let text = rest.trim_start();
    let indented = body.len() < line.len() && text.len() < rest.len() && !text.is_empty();
    if !indented || pct.is_empty() || !pct.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((pct.to_string(), clean(text.split(" · ").next().unwrap_or(text))))
}

/// The "What's contributing" lists, one per "Last 24h · …" heading.
pub fn sections(text: &str) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    for line in text.lines() {
        let heading = line.trim().split_once(" · ").filter(|(title, detail)| {
            let window = title.strip_prefix("Last ").unwrap_or("");
            !window.is_empty() && !window.contains(char::is_whitespace) && !detail.is_empty()
        });
        if let Some((title, detail)) = heading {
            out.push(Section { title: clean(title), detail: clean(detail), reasons: Vec::new() });
        } else if let (Some(section), Some(r)) = (out.last_mut(), reason(line)) {
            section.reasons.push(r);
        }
    }
    out
}
