//! Reset dates, countdowns and how far into a window we are.

use jiff::{Timestamp, Unit, ZonedDateTime, civil, tz::TimeZone};

pub const MONTHS: [&str; 12] =
    ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

fn leading_digits(s: &str) -> (&str, &str) {
    s.split_at(s.bytes().take_while(u8::is_ascii_digit).count())
}

/// Parses "Dec 11 at 10:30pm" or "Dec 25 at 6am". The text has no year: a date more than a day
/// in the past belongs to next year.
pub fn parse_reset(text: &str, zone: Option<&str>, now: &ZonedDateTime) -> Option<Timestamp> {
    let (month, rest) = text.split_once(' ')?;
    let month = MONTHS.iter().position(|m| m.eq_ignore_ascii_case(month))? as i8 + 1;
    let (day, rest) = rest.split_once(" at ")?;
    let (hour, rest) = leading_digits(rest);
    let (minute, rest) = match rest.strip_prefix(':') {
        Some(r) => leading_digits(r),
        None => ("0", rest),
    };
    let pm = match rest.get(..2)? {
        "am" => false,
        "pm" => true,
        _ => return None,
    };
    let hour = hour.parse::<i8>().ok()? % 12 + if pm { 12 } else { 0 };
    let (day, minute) = (day.parse().ok()?, minute.parse().ok()?);

    let zone = zone.and_then(|name| TimeZone::get(name).ok()).unwrap_or_else(|| now.time_zone().clone());
    let in_year = |year: i16| {
        let date = civil::Date::new(year, month, day).ok()?;
        let time = civil::Time::new(hour, minute, 0, 0).ok()?;
        Some(date.to_datetime(time).to_zoned_datetime(zone.clone()).ok()?.timestamp())
    };
    let year = now.with_time_zone(zone.clone()).year();
    match in_year(year) {
        Some(when) if when.as_second() >= now.timestamp().as_second() - 86_400 => Some(when),
        _ => in_year(year + 1),
    }
}

/// The API gives a timestamp; `/usage` prints "Dec 25 at 6am". Produces the same text.
pub fn reset_text(when: Timestamp, zone: &TimeZone) -> String {
    let z = when.to_zoned_datetime(zone.clone());
    let (hour, half) = (z.hour(), if z.hour() < 12 { "am" } else { "pm" });
    let hour = if hour % 12 == 0 { 12 } else { hour % 12 };
    let minute = if z.minute() == 0 { String::new() } else { format!(":{:02}", z.minute()) };
    format!("{} {} at {hour}{minute}{half}", MONTHS[z.month() as usize - 1], z.day())
}

/// API timestamps can sit a fraction of a second off the minute.
pub fn to_minute(when: Timestamp) -> Timestamp {
    when.round(Unit::Minute).unwrap_or(when)
}

/// "6d 02h 03m 04s" or "4h 05m 06s", padded so the date column stays aligned. None once passed.
pub fn countdown(when: Timestamp, now: Timestamp) -> Option<String> {
    let secs = (when.as_microsecond() - now.as_microsecond()) / 1_000_000;
    if secs <= 0 {
        return None;
    }
    let (d, h, m, s) = (secs / 86_400, secs / 3600 % 24, secs / 60 % 60, secs % 60);
    let text = if d > 0 { format!("{d}d {h:02}h {m:02}m {s:02}s") } else { format!("{h}h {m:02}m {s:02}s") };
    Some(format!("{text:>14}"))
}

/// Fraction of the window behind us, or None when the window length is unknown.
pub fn elapsed(name: &str, when: Option<Timestamp>, now: Timestamp) -> Option<f64> {
    let hours = if name.starts_with("session") {
        5
    } else if name.starts_with("week") {
        7 * 24
    } else {
        return None;
    };
    let window = hours as f64 * 3600e6;
    let left = (when?.as_microsecond() - now.as_microsecond()) as f64 / window;
    Some((1.0 - left).clamp(0.0, 1.0))
}

/// Fraction of the calendar month behind us, and the first day of the next one.
pub fn month_progress(now: &ZonedDateTime) -> (f64, civil::Date) {
    let first = now.date().first_of_month();
    let next = first.last_of_month().tomorrow().unwrap_or(first);
    let micros = |a: civil::DateTime, b: civil::DateTime| a.duration_since(b).as_micros() as f64;
    let start = first.to_datetime(civil::Time::midnight());
    let end = next.to_datetime(civil::Time::midnight());
    (micros(now.datetime(), start) / micros(end, start), next)
}
