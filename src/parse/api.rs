//! The usage API: its response, and the login token in the Keychain entry.

use jiff::tz::TimeZone;
use serde_json::Value;

use super::{Credits, Limit, Usage, clean};
use crate::clock;

fn json_limit(name: String, pct: &Value, resets_at: &Value, zone: &TimeZone) -> Option<Limit> {
    let pct = pct.as_f64()?;
    if resets_at.is_null() && pct == 0.0 {
        return Some(Limit::not_started(name));
    }
    let at = clock::to_minute(resets_at.as_str()?.parse().ok()?);
    let pct = pct.round() as i64;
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
