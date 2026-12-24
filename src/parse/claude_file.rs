//! `~/.claude.json`: current offers, and Claude Code's cached copy of the usage API response.

use std::borrow::Cow;
use std::fmt;

use jiff::{Timestamp, ZonedDateTime, tz::TimeZone};
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::{Value, value::RawValue};

use super::{ClaudeState, Offer, Usage, clean, usage_json};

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
