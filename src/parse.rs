//! Turns `/usage` text, the usage API response and `~/.claude.json` into plain data.
//! The JSON sources are undocumented, so anything missing or malformed is skipped.

use std::borrow::Cow;
use std::fmt;

use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::{Value, value::RawValue};

use crate::clock;

#[derive(Clone, Debug, PartialEq)]
pub struct Limit {
    /// "session", "week (all models)", "week (Fable)"
    pub name: String,
    pub pct: i64,
    /// "Dec 25 at 6am"
    pub resets: String,
    pub at: Option<Timestamp>,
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

// ---- `/usage` text ----

/// "Current session: 1% used · 14m of 5h · resets Dec 11 at 10:30pm (America/Sao_Paulo)"
/// The middle "· 14m of 5h" / "· day 1 of 7" part and the zone are optional.
pub fn limit_line(line: &str, now: &ZonedDateTime) -> Option<Limit> {
    let body = line.trim().strip_prefix("Current ")?;
    let (name, pct, rest) = body.match_indices(": ").filter(|(i, _)| *i > 0).find_map(|(i, sep)| {
        let (digits, rest) = body[i + sep.len()..].split_once("% used")?;
        let numeric = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
        numeric.then_some((&body[..i], digits, rest))
    })?;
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

// ---- usage API response ----

fn json_limit(name: String, pct: &Value, resets_at: &Value, zone: &TimeZone) -> Option<Limit> {
    let at = clock::to_minute(resets_at.as_str()?.parse().ok()?);
    let pct = pct.as_f64()?.round() as i64;
    Some(Limit { name, pct, resets: clock::reset_text(at, zone), at: Some(at) })
}

fn json_limits(usage: &Value, zone: &TimeZone) -> Vec<Limit> {
    let listed = usage["limits"].as_array().map(Vec::as_slice).unwrap_or_default();
    let limits: Vec<Limit> = listed
        .iter()
        .filter_map(|l| {
            let name = match l["kind"].as_str()? {
                "session" => "session".to_string(),
                "weekly_all" => "week (all models)".to_string(),
                "weekly_scoped" => {
                    let scope = &l["scope"];
                    let model = scope["model"]["display_name"].as_str();
                    let surface = scope["surface"]["display_name"].as_str().or(scope["surface"].as_str());
                    format!("week ({})", clean(model.or(surface)?))
                }
                _ => return None,
            };
            json_limit(name, &l["percent"], &l["resets_at"], zone)
        })
        .collect();
    if !limits.is_empty() {
        return limits;
    }
    [("five_hour", "session"), ("seven_day", "week (all models)")]
        .iter()
        .filter_map(|(key, name)| {
            let w = &usage[*key];
            json_limit(name.to_string(), &w["utilization"], &w["resets_at"], zone)
        })
        .collect()
}

fn json_credits(extra: &Value) -> Result<Option<Credits>, String> {
    if extra["is_enabled"] != Value::Bool(true) {
        return Ok(None);
    }
    let scale = 10f64.powi(extra["decimal_places"].as_i64().unwrap_or(2).clamp(0, 9) as i32);
    let field = |k: &str| extra[k].as_f64().ok_or_else(|| format!("no {k} in response"));
    Ok(Some(Credits {
        used: field("used_credits")? / scale,
        limit: field("monthly_limit")? / scale,
        pct: field("utilization")?,
        currency: clean(extra["currency"].as_str().unwrap_or("USD")),
    }))
}

pub fn usage_json(body: &str, zone: &TimeZone) -> Result<Usage, String> {
    let value: Value = serde_json::from_str(body).map_err(|_| "unreadable response".to_string())?;
    if !value.is_object() {
        return Err("unreadable response".to_string());
    }
    Ok(Usage { limits: json_limits(&value, zone), credits: json_credits(&value["extra_usage"]) })
}

// ---- ~/.claude.json ----

/// A JSON object as (key, unparsed value) pairs in file order.
struct RawMap<'a>(Vec<(Cow<'a, str>, &'a RawValue)>);

impl<'de> Deserialize<'de> for RawMap<'de> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = RawMap<'de>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut out = Vec::new();
                while let Some(entry) = map.next_entry::<Cow<'de, str>, &'de RawValue>()? {
                    out.push(entry);
                }
                Ok(RawMap(out))
            }
        }
        d.deserialize_map(V)
    }
}

/// Flag names are code names that change per campaign, so match on shape: a notice about usage
/// with a from/to window we are inside. This is what is announced, not proof a reset is unused.
fn live_offer(flag: &Value, now: Timestamp) -> Option<Offer> {
    let notice = flag["notice"].as_str()?;
    let from: Timestamp = flag["from"].as_str()?.parse().ok()?;
    let to: Timestamp = flag["to"].as_str()?.parse().ok()?;
    let lower = notice.to_lowercase();
    let about_usage = ["usage", "limit", "reset"].iter().any(|w| lower.contains(w));
    if !(from <= now && now < to && about_usage) {
        return None;
    }
    let plain = notice.replace("**", "").replace('`', "");
    let (title, text) = plain.split_once('\n').unwrap_or((&plain, ""));
    Some(Offer { title: clean(title), text: clean(text) })
}

fn offers(flags: &RawValue, now: Timestamp) -> Option<Vec<Offer>> {
    if flags.get() == "null" {
        return Some(Vec::new());
    }
    let RawMap(flags) = serde_json::from_str(flags.get()).ok()?;
    let offers: Vec<Offer> = flags
        .iter()
        // most flags are unrelated: parse only the ones that can match
        .filter(|(_, raw)| raw.get().starts_with('{') && raw.get().contains("\"notice\""))
        .filter_map(|(_, raw)| live_offer(&serde_json::from_str(raw.get()).ok()?, now))
        .collect();
    if !offers.is_empty() {
        return Some(offers);
    }
    // the one-line version Claude Code shows under its own bars
    let short = flags.iter().find(|(k, _)| k == "tengu_rate_limit_promo_notices");
    let short: Value = short.and_then(|(_, raw)| serde_json::from_str(raw.get()).ok()).unwrap_or(Value::Null);
    let items = short.as_array().map(Vec::as_slice).unwrap_or_default();
    let text = |n: &Value| Some(Offer { title: clean(n["text"].as_str()?), text: String::new() });
    Some(items.iter().filter_map(text).collect())
}

fn cached_usage(raw: &RawValue, zone: &TimeZone) -> Option<(Timestamp, Usage)> {
    let RawMap(cached) = serde_json::from_str(raw.get()).ok()?;
    let get = |key: &str| cached.iter().find(|(k, _)| k == key).map(|(_, v)| v.get());
    let at = Timestamp::from_millisecond(serde_json::from_str(get("fetchedAtMs")?).ok()?).ok()?;
    let body = get("utilization")?;
    let mut usage = usage_json(body, zone).ok()?;
    if !body.contains("\"extra_usage\"") {
        usage.credits = Err("not cached".to_string());
    }
    Some((at, usage))
}

/// None when the file is not a JSON object, for example when read mid-write.
pub fn claude_state(json: &str, now: &ZonedDateTime) -> Option<ClaudeState> {
    let RawMap(top) = serde_json::from_str(json).ok()?;
    let get = |key: &str| top.iter().find(|(k, _)| k == key).map(|(_, v)| *v);
    Some(ClaudeState {
        offers: get("cachedGrowthBookFeatures").map_or(Some(Vec::new()), |f| offers(f, now.timestamp())),
        usage: get("cachedUsageUtilization").and_then(|u| cached_usage(u, now.time_zone())),
    })
}

/// The access token inside the Keychain entry. The error never quotes the entry.
pub fn access_token(entry: &str) -> Result<String, String> {
    let value: Value = serde_json::from_str(entry.trim()).unwrap_or(Value::Null);
    let token = value["claudeAiOauth"]["accessToken"].as_str().unwrap_or("");
    // it goes into a quoted curl config line, so refuse anything that could end the quotes
    let safe = |b: u8| b.is_ascii_graphic() && b != b'"' && b != b'\\';
    if token.is_empty() || !token.bytes().all(safe) {
        return Err("no login token in Keychain".to_string());
    }
    Ok(token.to_string())
}
