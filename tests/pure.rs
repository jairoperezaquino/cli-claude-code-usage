//! Everything that needs neither a terminal nor the network.

use std::fs;
use std::time::{Duration, Instant};

use cmux_usage::binary::Binary;
use cmux_usage::input::{self, Input};
use cmux_usage::parse::{self, Credits, Offer, Usage};
use cmux_usage::reset::{Action, Asker};
use cmux_usage::schedule::{Job, Schedule};
use cmux_usage::screen::Screen;
use cmux_usage::state::{Event, State};
use cmux_usage::{clock, render, wrap::wrap};
use jiff::{SignedDuration, Timestamp, ZonedDateTime};

const USAGE: &str = include_str!("fixtures/usage.txt");
const API: &str = include_str!("fixtures/usage_api.json");
const CLAUDE: &str = include_str!("fixtures/claude.json");
const CREDITS: &str = include_str!("fixtures/credits.json");

fn at(text: &str) -> ZonedDateTime {
    format!("{text}[America/Sao_Paulo]").parse().unwrap()
}
fn noon() -> ZonedDateTime {
    at("2026-12-24T12:00:00")
}
fn later(now: &ZonedDateTime, secs: i64) -> ZonedDateTime {
    now.checked_add(SignedDuration::from_secs(secs)).unwrap()
}
fn api() -> Usage {
    parse::usage_json(API, noon().time_zone()).unwrap()
}
/// Drops SGR codes.
fn plain(line: &str) -> String {
    let mut parts = line.split('\x1b');
    let first = parts.next().unwrap_or("").to_string();
    parts.fold(first, |out, p| out + p.split_once('m').map_or("", |(_, text)| text))
}

// ---- /usage text ----

#[test]
fn limit_with_and_without_middle_part() {
    let now = at("2026-12-11T20:00:00");
    let with = parse::limit_line(
        "Current session: 1% used · 14m of 5h · resets Dec 11 at 10:30pm (America/Sao_Paulo)",
        &now,
    );
    let without =
        parse::limit_line("Current session: 1% used · resets Dec 11 at 10:30pm (America/Sao_Paulo)", &now);
    assert_eq!(with, without);
    let limit = with.unwrap();
    assert_eq!((limit.name.as_str(), limit.pct, limit.resets.as_str()), ("session", 1, "Dec 11 at 10:30pm"));
    assert_eq!(limit.at, Some(at("2026-12-11T22:30:00").timestamp()));
    // no zone: local time
    let bare = parse::limit_line("Current session: 1% used · resets Dec 11 at 10:30pm", &now);
    assert_eq!(bare, Some(limit));
}

#[test]
fn lines_that_are_not_limits() {
    for line in [
        "",
        "Current session",
        "Current : 1% used · resets x",
        "Current session: x% used · resets Dec 1 at 1am",
        "Current session: 1% used",
        "Last 24h · 253 requests",
        "Current session: 1% used · resets",
    ] {
        assert_eq!(parse::limit_line(line, &noon()), None, "{line}");
    }
    let odd = parse::limit_line("Current session: 1% used · resets tomorrow", &noon()).unwrap();
    assert_eq!((odd.resets.as_str(), odd.at), ("tomorrow", None));
}

#[test]
fn whole_usage_output() {
    let limits = parse::limits_text(USAGE, &noon());
    let names: Vec<_> = limits.iter().map(|l| (l.name.as_str(), l.pct)).collect();
    assert_eq!(names, [("session", 34), ("week (all models)", 58), ("week (Fable)", 12)]);
    let sections = parse::sections(USAGE);
    assert_eq!(sections.len(), 2);
    assert_eq!(
        (sections[0].title.as_str(), sections[0].detail.as_str()),
        ("Last 24h", "120 requests · 6 sessions")
    );
    assert_eq!(sections[0].reasons.len(), 3);
    assert_eq!(sections[0].reasons[0], ("64".into(), "Start fresh when you switch tasks".into()));
}

// ---- the API response and Claude Code's cached copy ----

#[test]
fn api_gives_the_same_limits_as_the_text() {
    assert_eq!(api().limits, parse::limits_text(USAGE, &noon()));
    let credits = Credits { used: 12.5, limit: 50.0, pct: 25.0, currency: "USD".into() };
    assert_eq!(api().credits, Ok(Some(credits)));
}

#[test]
fn api_with_missing_parts() {
    let zone = noon().time_zone().clone();
    let parse = |s: &str| parse::usage_json(s, &zone);
    assert!(parse("").is_err() && parse("[]").is_err() && parse("null").is_err());
    assert_eq!(parse("{}"), Ok(Usage { limits: vec![], credits: Ok(None) }));
    assert!(parse(r#"{"extra_usage":{"is_enabled":true}}"#).unwrap().credits.is_err());
    // older shape, without `limits`
    let old =
        parse(r#"{"five_hour":{"utilization":5.0,"resets_at":"2026-12-24T19:40:00Z"},"limits":7}"#).unwrap();
    assert_eq!((old.limits.len(), old.limits[0].pct), (1, 5));
    let junk = r#"{"limits":[1,null,{},{"kind":"new"},{"kind":"session","percent":"x","resets_at":null},
        {"kind":"weekly_scoped","percent":1,"resets_at":"2026-12-24T19:40:00Z","scope":[]}]}"#;
    assert_eq!(parse(junk).unwrap().limits, vec![]);
}

#[test]
fn claude_file() {
    let file = parse::claude_state(CLAUDE, &noon()).unwrap();
    let (fetched, usage) = file.usage.unwrap();
    assert_eq!((fetched.as_millisecond(), usage), (1798124219489, api()));
    let offers = file.offers.unwrap();
    assert_eq!(offers.len(), 2);
    assert_eq!(offers[0].title, "2x usage and a free reset"); // file order, not alphabetical
    assert!(offers[0].text.ends_with("terms apply: clau.de/2x-terms"));
    assert_eq!(
        offers[1],
        Offer { title: "Extra limits for well-known long-running tasks".into(), text: "".into() }
    );
}

#[test]
fn offers_with_missing_or_malformed_fields() {
    let offers = |json: &str| parse::claude_state(json, &noon()).map(|f| f.offers);
    assert_eq!(offers("{}"), Some(Some(vec![])));
    assert_eq!(offers(r#"{"cachedGrowthBookFeatures":null}"#), Some(Some(vec![])));
    assert_eq!(offers(r#"{"cachedGrowthBookFeatures":[1]}"#), Some(None)); // unreadable: keep the last ones
    assert_eq!(offers("{\"cachedGrowth"), None); // mid-write
    let promo = |v: &str| {
        offers(&format!(r#"{{"cachedGrowthBookFeatures":{{"tengu_rate_limit_promo_notices":{v}}}}}"#))
    };
    assert_eq!(promo("5"), Some(Some(vec![])));
    assert_eq!(
        promo(r#"[1,{"text":2},{"text":"2x"}]"#),
        Some(Some(vec![Offer { title: "2x".into(), text: "".into() }]))
    );
    // text can't smuggle in terminal codes
    assert_eq!(promo("[{\"text\":\"a\\u001b[2Jb\\nc\"}]").unwrap().unwrap()[0].title, "a[2Jb c");
    // an unusable cache doesn't cost us the offers
    for cache in [
        "null",
        "3",
        "{}",
        r#"{"fetchedAtMs":"x"}"#,
        r#"{"fetchedAtMs":1,"utilization":null}"#,
        r#"{"fetchedAtMs":9e99,"utilization":{}}"#,
    ] {
        let f = parse::claude_state(&format!(r#"{{"cachedUsageUtilization":{cache}}}"#), &noon()).unwrap();
        assert!(f.usage.is_none() && f.offers.is_some(), "{cache}");
    }
}

#[test]
fn token_errors_never_quote_the_entry() {
    assert_eq!(parse::access_token("{\"claudeAiOauth\":{\"accessToken\":\"abc-1\"}}\n").unwrap(), "abc-1");
    for bad in
        ["", "secret", r#"{"claudeAiOauth":{}}"#, r#"{"claudeAiOauth":{"accessToken":"a\"\nurl = x"}}"#]
    {
        assert_eq!(parse::access_token(bad).unwrap_err(), "no login token in Keychain");
    }
}

// ---- dates ----

#[test]
fn reset_dates_across_the_new_year() {
    let reset = |text, now: &str| clock::parse_reset(text, Some("America/Sao_Paulo"), &at(now));
    let is = |s: &str| Some(at(s).timestamp());
    assert_eq!(reset("Jan 2 at 6am", "2026-12-30T12:00:00"), is("2027-01-02T06:00:00"));
    assert_eq!(reset("Dec 31 at 11:59pm", "2026-12-31T12:00:00"), is("2026-12-31T23:59:00"));
    assert_eq!(reset("Jan 1 at 12am", "2026-12-31T23:00:00"), is("2027-01-01T00:00:00"));
    assert_eq!(reset("Jan 1 at 12pm", "2027-01-01T11:00:00"), is("2027-01-01T12:00:00"));
    // just passed: still this year, shown as "resetting…"
    assert_eq!(reset("Dec 24 at 11am", "2026-12-24T12:00:00"), is("2026-12-24T11:00:00"));
    // the zone in the text decides, not the local one
    let tokyo = clock::parse_reset("Jan 1 at 6am", Some("Asia/Tokyo"), &at("2026-12-31T12:00:00"));
    assert_eq!(tokyo, is("2026-12-31T18:00:00"));
    assert_eq!(clock::parse_reset("Dec 25 at 6am", Some("Not/AZone"), &noon()), is("2026-12-25T06:00:00"));
    for bad in [
        "",
        "Dec",
        "Foo 1 at 1am",
        "Dec 32 at 1am",
        "Dec 1 at 1",
        "Dec 1 at 1:99am",
        "Dec 1 at pm",
        "Dec é at é",
    ] {
        assert_eq!(clock::parse_reset(bad, None, &noon()), None, "{bad}");
    }
}

#[test]
fn countdowns() {
    let now = noon().timestamp();
    let left = |secs| clock::countdown(later(&noon(), secs).timestamp(), now);
    assert_eq!(left(4 * 3600 + 65).unwrap(), "    4h 01m 05s");
    assert_eq!(left(6 * 86400 + 2 * 3600).unwrap(), "6d 02h 00m 00s");
    assert_eq!((left(0), left(-9)), (None, None));
}

// ---- maths ----

#[test]
fn pace_and_elapsed() {
    let now = noon();
    let half = later(&now, 9000).timestamp();
    assert_eq!(clock::elapsed("session", Some(half), now.timestamp()), Some(0.5));
    assert_eq!(clock::elapsed("week (Fable)", Some(half), now.timestamp()).map(|f| f > 0.98), Some(true));
    assert_eq!(clock::elapsed("session", Some(later(&now, 99999).timestamp()), now.timestamp()), Some(0.0));
    assert_eq!(clock::elapsed("month", Some(half), now.timestamp()), None);
    assert_eq!(clock::elapsed("session", None, now.timestamp()), None);

    assert_eq!(plain(&render::pace(25.0, Some(0.5))), "▼ 25 under → ~ 50%");
    assert_eq!(plain(&render::pace(75.0, Some(0.5))), "▲ 25 over  → ~150%");
    assert_eq!(plain(&render::pace(3.0, Some(0.05))), "▼  2 under        ");
    assert_eq!(render::pace(3.0, None), "");
    let color = |pct, frac| render::pace(pct, Some(frac))[..5].to_string();
    assert_eq!([color(50.0, 0.5), color(55.0, 0.5), color(75.0, 0.5)], ["\x1b[32m", "\x1b[33m", "\x1b[31m"]);
}

#[test]
fn bars() {
    let cells = |s: &str| plain(s).chars().count();
    assert_eq!(render::bar(50.0, 4, None), "\x1b[43m  \x1b[48;5;238m  \x1b[0m");
    for (pct, mark) in
        [(0.0, None), (100.0, Some(1.0)), (250.0, Some(0.0)), (-5.0, Some(0.5)), (49.9, Some(0.99))]
    {
        assert_eq!(cells(&render::bar(pct, 12, mark)), 12);
    }
    assert!(plain(&render::bar(10.0, 12, Some(1.0))).ends_with('│'));
    assert!(render::bar(49.0, 12, None).contains("[42m") && render::bar(80.0, 12, None).contains("[41m"));
}

#[test]
fn small_formats() {
    assert_eq!(
        ["1.00", "999.99", "1,000.00", "1,234,567.90"].map(String::from),
        [1.0, 999.99, 1000.0, 1234567.9].map(render::money)
    );
    assert_eq!(render::label("week (all models)"), "Week · all");
    assert_eq!(render::label("session"), "Session");
    let (frac, next) = clock::month_progress(&at("2026-12-16T12:00:00"));
    assert_eq!((frac, next.to_string().as_str()), (0.5, "2027-01-01"));
    assert_eq!(wrap("clau.de/2x-terms well-known", 22), ["clau.de/2x-terms well-", "known"]);
    assert_eq!(wrap("", 20), Vec::<String>::new());
}

// ---- clicks and keys ----

struct Ui {
    state: State,
    screen: Screen,
    cols: usize,
}

impl Ui {
    fn new(cols: usize) -> Ui {
        Ui { state: State::default(), screen: Screen::default(), cols }
    }
    fn draw(&mut self) {
        let lines = render::render(&self.state, &noon(), self.cols);
        self.screen.update(lines, self.cols, 40);
    }
    fn send(&mut self, bytes: &str) -> Action {
        self.draw();
        self.send_before_redraw(bytes)
    }
    /// Input that arrives together with whatever changed the state since the last `draw`.
    fn send_before_redraw(&mut self, bytes: &str) -> Action {
        let input = Input::parse(bytes.as_bytes(), |row, col| self.screen.button_at(row, col));
        self.state.on_input(&input)
    }
    /// Where a text is on screen, as (row, first column).
    fn find(&mut self, text: &str) -> (usize, usize) {
        let lines = render::render(&self.state, &noon(), self.cols);
        let mut row = 1;
        for line in lines.iter().map(|l| plain(&l.text)) {
            if let Some(i) = line.find(text) {
                let col = line[..i].chars().count();
                return (row + col / self.cols, col % self.cols + 1);
            }
            row += line.chars().count().max(1).div_ceil(self.cols);
        }
        panic!("{text} not on screen");
    }
    fn click(&mut self, (row, col): (usize, usize)) -> Action {
        self.send(&format!("\x1b[<0;{col};{row}M"))
    }
}

#[test]
fn click_positions() {
    // 60 columns wraps the header, which moves the question down a row
    for cols in [60, 80, 160] {
        let mut ui = Ui::new(cols);
        let (row, col) = ui.find(" ⟲ Use a reset ");
        for miss in [(row, col - 1), (row, col + 15), (row + 1, col), (row - 1, col)] {
            ui.click(miss);
            assert!(!ui.state.reset.asked_by.is_some(), "{cols} {miss:?}");
        }
        for hit in [col, col + 14] {
            ui.click((row, hit));
            assert!(ui.state.reset.asked_by.is_some());
            let no = ui.find(" No, keep it ");
            assert_eq!(ui.click((no.0, no.1 - 1)), Action::None);
            assert!(ui.state.reset.asked_by.is_some(), "the gap between the buttons is neither");
            assert_eq!(ui.click(no), Action::None);
            assert!(!ui.state.reset.asked_by.is_some());
        }
    }
}

#[test]
fn other_mouse_events_are_ignored() {
    let mut ui = Ui::new(160);
    let (row, col) = ui.find(" ⟲ Use a reset ");
    for event in [
        format!("\x1b[<0;{col};{row}m"),
        format!("\x1b[<2;{col};{row}M"),
        format!("\x1b[<64;{col};{row}M"),
        "\x1b[<0;;M".into(),
        "\x1b[<0;99999999999999999999;2M".into(),
        "\x1b[<0;".into(),
    ] {
        ui.send(&event);
        assert!(!ui.state.reset.asked_by.is_some(), "{event:?}");
    }
}

#[test]
fn clicks_cut_short_by_a_read() {
    let click = "\x1b[<0;36;2M";
    for end in 1..click.len() {
        assert!(input::cut_short(&click.as_bytes()[..end]), "{:?}", &click[..end]);
        assert!(input::cut_short(format!("{click}{}", &click[..end]).as_bytes()));
    }
    let endless = format!("\x1b[<{}", "1".repeat(50));
    for whole in ["", "y", "\x1b[A", "\x1b[<x", "\x1by", "[<0;36;2", click, endless.as_str()] {
        assert!(!input::cut_short(whole.as_bytes()), "{whole:?}");
    }
}

#[test]
fn reset_question_flow() {
    let mut ui = Ui::new(160);
    let button = ui.find(" ⟲ Use a reset ");
    // y does nothing unless the question is showing
    for key in ["y", "Y", "n", "\x1b"] {
        assert_eq!(ui.send(key), Action::None);
        assert!(!ui.state.reset.asked_by.is_some());
    }
    // opening never answers, even with the answer in the same input
    let yes_spot = {
        ui.click(button);
        let p = ui.find(" Yes, use it ");
        ui.send("n");
        p
    };
    let both = format!("\x1b[<0;{};{}M\x1b[<0;{};{}M", button.1, button.0, yes_spot.1, yes_spot.0);
    assert_eq!(ui.send(&both), Action::None);
    assert!(ui.state.reset.asked_by.is_some());
    // things that are not an answer leave it open
    for keys in ["yes", "yy", "x", "\r", "\x1b[A", "yn"] {
        assert_eq!(ui.send(keys), Action::None);
        assert!(ui.state.reset.asked_by.is_some(), "{keys:?}");
    }
    for no in ["n", "N", "\x1b"] {
        assert_eq!(ui.send(no), Action::None);
        assert!(!ui.state.reset.asked_by.is_some());
        ui.click(button);
    }
    // a no in the same input as a yes wins
    let (yes, no) = (ui.find(" Yes, use it "), ui.find(" No, keep it "));
    assert_eq!(ui.send(&format!("\x1b[<0;{};{}M\x1b[<0;{};{}M", yes.1, yes.0, no.1, no.0)), Action::None);
    assert!(!ui.state.reset.asked_by.is_some());
    // yes, by key and by click, exactly once
    for key in [Some("y"), Some("Y"), None] {
        ui.click(button);
        let action = match key {
            Some(k) => ui.send(k),
            None => ui.click(yes),
        };
        assert_eq!(action, Action::OpenReset);
        assert!(!ui.state.reset.asked_by.is_some());
        assert_eq!(ui.send("y"), Action::None);
    }
    // a failure to open is shown, and cleared by asking again
    ui.state.apply(Event::ResetOpened(Err("no socket".into())), &noon());
    ui.find("couldn't open the usage page: no socket");
    ui.click(button);
    assert_eq!(ui.state.reset.error, None);
}

// ---- refresh schedule ----

fn next_job(s: &mut State, now: &ZonedDateTime) -> Option<Job> {
    s.schedule.next_job(s.limits_at, now.timestamp())
}
fn done(s: &mut State, now: &ZonedDateTime, events: Vec<Event>) {
    events.into_iter().chain([Event::JobDone]).for_each(|e| s.apply(e, now));
}

#[test]
fn an_hour_of_refreshes() {
    let (mut s, start) = (State::default(), noon());
    let (mut api_calls, mut claude_calls) = (0, 0);
    for sec in 0..3600 {
        let now = later(&start, sec);
        if let Some(job) = next_job(&mut s, &now) {
            assert!(next_job(&mut s, &now).is_none(), "one at a time");
            let mut events = vec![];
            if job.api {
                api_calls += 1;
                events.push(Event::Api(Ok(api())));
            }
            if job.claude {
                claude_calls += 1;
                events.push(Event::Claude(Ok(USAGE.into())));
            }
            done(&mut s, &now, events);
        }
    }
    assert_eq!((api_calls, claude_calls), (6, 1));
}

#[test]
fn api_failures_back_off_and_claude_takes_over() {
    let (mut s, start) = (State::default(), noon());
    let (mut api_at, mut claude_at) = (vec![], vec![]);
    for sec in 0..4 * 3600 {
        let now = later(&start, sec);
        if let Some(job) = next_job(&mut s, &now) {
            let mut events = vec![];
            if job.api {
                api_at.push(sec);
                events.push(Event::Api(Err("HTTP 429".into())));
            }
            if job.claude {
                claude_at.push(sec);
                events.push(Event::Claude(Ok(USAGE.into())));
            }
            done(&mut s, &now, events);
        }
    }
    assert_eq!(api_at, [0, 600, 1800, 4200, 7800, 11400]); // 10, 20, 40, then every 60 min
    assert!(claude_at.windows(2).all(|w| (600..=601).contains(&(w[1] - w[0]))), "{claude_at:?}");
    s.apply(Event::Api(Ok(api())), &later(&start, 20000));
    assert_eq!((s.schedule.api_wait().1, s.credits_err.clone()), (600, None));
}

#[test]
fn useless_answers_do_not_cause_a_busy_loop() {
    for answer in [Ok("0 used, nothing we know".to_string()), Err("broken".to_string())] {
        let (mut s, mut calls) = (State::default(), 0);
        for sec in 0..3600 {
            let now = later(&noon(), sec);
            if let Some(Job { claude, .. }) = next_job(&mut s, &now) {
                calls += claude as i32;
                done(&mut s, &now, vec![Event::Api(Err("x".into())), Event::Claude(answer.clone())]);
            }
        }
        assert!(calls <= 6, "{calls}");
    }
}

#[test]
fn claude_file_is_read_when_it_changes_at_most_once_a_minute() {
    let (mut s, start) = (Schedule::default(), noon());
    // the file changes at 30 s and every second from 1000 s to 1200 s
    let version = |sec: i64| Some((if sec < 30 { 0 } else { sec.clamp(999, 1200) }, 0, 1));
    let mut looks = 0;
    let mut reads = vec![];
    for sec in 0..2500 {
        let look = || {
            looks += 1;
            version(sec)
        };
        if s.file_due(later(&start, sec).timestamp(), look) {
            reads.push(sec);
        }
    }
    // and after ten minutes without a change, as offers come and go by the clock
    assert_eq!(reads, [0, 60, 660, 1000, 1060, 1120, 1180, 1240, 1840, 2440]);
    assert!(looks < 2000, "it isn't looked at in the first minute after a read: {looks}");
}

#[test]
fn claude_file_is_read_right_after_a_claude_call() {
    let (mut s, now) = (Schedule::default(), noon().timestamp());
    let due = |s: &mut Schedule| s.file_due(now, || Some((1, 0, 1)));
    assert!(due(&mut s) && !due(&mut s));
    s.claude_worked(now);
    assert!(due(&mut s) && !due(&mut s));
    s.claude_failed(now);
    assert!(due(&mut s) && !due(&mut s));
    // the clock was set back an hour
    assert!(s.file_due(later(&noon(), -3600).timestamp(), || None));
}

#[test]
fn failures_keep_the_last_good_data() {
    let (mut s, now) = (State::default(), noon());
    done(&mut s, &now, vec![Event::Api(Ok(api())), Event::Claude(Ok(USAGE.into()))]);
    done(
        &mut s,
        &later(&now, 700),
        vec![Event::Api(Err("HTTP 500".into())), Event::Claude(Err("offline".into()))],
    );
    assert_eq!((s.limits.len(), s.sections.len(), s.credits.is_some()), (3, 2, true));
    let screen = render::render(&s, &later(&now, 700), 160)
        .iter()
        .map(|l| plain(&l.text))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        screen.contains("refresh failed: offline")
            && screen.contains("stale (HTTP 500)")
            && screen.contains("Week · Fable")
    );
}

#[test]
fn refresh_key_is_ignored_while_busy() {
    let mut ui = Ui::new(160);
    let now = noon();
    next_job(&mut ui.state, &now);
    ui.send("r"); // busy
    done(&mut ui.state, &now, vec![Event::Api(Ok(api())), Event::Claude(Ok(USAGE.into()))]);
    assert_eq!(next_job(&mut ui.state, &now), None);
    let spot = ui.find(" ↻ Refresh now ");
    for press in ["r".to_string(), "R".to_string(), format!("\x1b[<0;{};{}M", spot.1, spot.0)] {
        ui.send(&press);
        assert_eq!(next_job(&mut ui.state, &now), Some(Job { api: false, claude: true }));
        done(&mut ui.state, &now, vec![Event::Claude(Ok(USAGE.into()))]);
    }
}

#[test]
fn cached_copy_is_used_only_when_newer() {
    let mut s = State::default();
    let file = || parse::claude_state(CLAUDE, &noon()).unwrap();
    let fetched = Timestamp::from_millisecond(1798124219489).unwrap();
    s.apply_claude_state(file(), noon().timestamp());
    assert_eq!((s.limits_at, s.credits_at, s.offers.len()), (Some(fetched), Some(fetched), 2));
    done(
        &mut s,
        &noon(),
        vec![Event::Claude(Ok("Current session: 9% used · resets Dec 24 at 4:40pm".into()))],
    );
    s.apply_claude_state(file(), noon().timestamp());
    assert_eq!(s.limits[0].pct, 9);
    // a timestamp from the future would block every later update
    let mut s = State::default();
    s.apply_claude_state(file(), at("2026-12-20T12:00:00").timestamp());
    assert_eq!(s.limits_at, None);
}

#[test]
fn data_from_the_future_is_replaced() {
    // the clock was two hours fast, then put right
    let (mut s, now) = (State::default(), noon());
    done(&mut s, &later(&now, 7200), vec![Event::Api(Ok(api())), Event::Claude(Ok(USAGE.into()))]);
    let new = "Current session: 50% used · resets Dec 24 at 4:40pm";
    done(&mut s, &now, vec![Event::Claude(Ok(new.into()))]);
    assert_eq!((s.limits[0].pct, s.limits_at), (50, Some(now.timestamp())));
    // the credits file has local times without a zone: this one was just saved further east
    let mut s = State::default();
    let saved = CREDITS.replace("2026-12-23T21:25:15", "2026-12-24T23:55:00");
    assert_ne!(saved, CREDITS);
    s.load_credits(&saved, &now).unwrap();
    done(&mut s, &now, vec![Event::Api(Ok(api()))]);
    assert_eq!(
        (s.credits, s.credits_err, s.credits_at),
        (api().credits.unwrap(), None, Some(now.timestamp()))
    );
}

#[test]
fn credits_file_round_trip() {
    let mut s = State::default();
    s.load_credits(CREDITS, &noon()).unwrap();
    assert_eq!((s.credits_err.as_deref(), s.schedule.api_wait().1), (Some("HTTP 401"), 3600));
    assert_eq!(s.credits.as_ref().unwrap().used, 1234.56);
    let (mut again, saved) = (State::default(), s.saved_credits(&noon()));
    assert!(saved.contains("2026-12-23T21:25:15.562942"), "{saved}");
    again.load_credits(&saved, &noon()).unwrap();
    assert_eq!((again.credits_at, again.schedule.api_wait()), (s.credits_at, s.schedule.api_wait()));
    for bad in [
        "",
        "{}",
        "[]",
        r#"{"credits":{"used":"x"},"credits_err":null,"credits_at":null,"credits_next":0,"credits_backoff":600}"#,
    ] {
        let mut s = State::default();
        assert_eq!(s.load_credits(bad, &noon()), None);
        assert_eq!((s.credits, s.schedule.api_wait().0), (None, Timestamp::UNIX_EPOCH));
    }
}

// ---- replaced binary ----

#[test]
fn a_new_binary_is_started_once_it_has_settled() {
    let path = std::env::temp_dir().join(format!("cmux-usage-test-{}-binary", std::process::id()));
    fs::write(&path, "old").unwrap();
    let (mut binary, start) = (Binary::new(path.clone()), Instant::now());
    let mut replaced = |ms| binary.replaced(start + Duration::from_millis(ms));
    assert!(!replaced(0) && !replaced(5000), "nothing new");
    let install = |text| {
        // a new file each time, as a second write could fall within the clock's resolution
        fs::write(path.with_extension("new"), text).unwrap();
        fs::rename(path.with_extension("new"), &path).unwrap();
    };
    install("half a cop");
    // keys and clicks wake the app many times a second
    assert!((5000..5800).step_by(10).all(|ms| !replaced(ms)), "too early");
    install("a whole copy");
    assert!(!replaced(5900) && !replaced(6700), "changed again, so wait again");
    assert!(replaced(6900));
    fs::remove_file(&path).unwrap();
    assert!(!replaced(7000) && !replaced(9000), "gone");
}

// ---- drawing ----

#[test]
fn the_version_is_on_the_last_line() {
    for state in [State::default(), State { claude_err: Some("x".into()), ..State::default() }] {
        let lines = render::render(&state, &noon(), 160);
        assert_eq!(plain(&lines.last().unwrap().text), concat!("  cmux-usage ", env!("CARGO_PKG_VERSION")));
    }
}

#[test]
fn a_session_that_has_not_started_is_shown() {
    let api = r#"{"limits":[{"kind":"session","percent":0,"resets_at":null},
        {"kind":"weekly_all","percent":7,"resets_at":null}]}"#;
    let usage = parse::usage_json(api, noon().time_zone()).unwrap();
    assert_eq!(usage.limits.len(), 1, "something used but no reset date is not a limit we understand");
    assert_eq!(usage.limits, parse::limits_text("Current session: 0% used", &noon()));
    let old = r#"{"five_hour":{"utilization":0,"resets_at":null},"seven_day":null}"#;
    assert_eq!(parse::usage_json(old, noon().time_zone()).unwrap().limits, usage.limits);

    let mut ui = Ui::new(160);
    ui.state.apply(Event::Claude(Ok(USAGE.into())), &noon());
    let (_, col) = ui.find("resets in");
    ui.state.apply(Event::Api(Ok(usage)), &later(&noon(), 1));
    ui.find("Session  ");
    assert_eq!(ui.find("starts with your next message").1, col, "in line with the other rows");
}

#[test]
fn only_changed_lines_are_written() {
    let mut s = State::default();
    done(&mut s, &noon(), vec![Event::Api(Ok(api())), Event::Claude(Ok(USAGE.into()))]);
    let mut screen = Screen::default();
    let mut draw = |now: &ZonedDateTime, rows| screen.update(render::render(&s, now, 160), 160, rows);
    assert!(draw(&noon(), 40).contains("Claude usage"));
    assert_eq!(draw(&noon(), 40), "");
    let tick = draw(&later(&noon(), 1), 40);
    assert_eq!(tick.matches(";1H").count(), 3, "the three countdowns: {tick:?}");
    assert!(draw(&later(&noon(), 1), 10).starts_with("\x1b[2J"), "a new size repaints");
}

#[test]
fn a_question_not_drawn_yet_cannot_be_answered() {
    let mut ui = Ui::new(160);
    ui.state.apply(Event::Claude(Ok(USAGE.into())), &noon()); // something to click on in its place
    ui.state.reset.ask(Asker::Agent);
    let (row, col) = ui.find(" Yes, use it ");
    ui.send("n");
    ui.draw();
    // the signal from `ask-reset` and a click meant for something else, in one pass of the main loop
    ui.state.reset.ask(Asker::Agent);
    assert_eq!(ui.send_before_redraw(&format!("\x1b[<0;{col};{row}M")), Action::None);
    assert!(ui.state.reset.asked_by.is_some(), "still waiting for an answer");
    assert_eq!(ui.click((row, col)), Action::OpenReset);
}

#[test]
fn a_question_from_an_agent_takes_a_click() {
    let mut ui = Ui::new(160);
    assert!(ui.state.reset.ask(Asker::Agent));
    assert!(!ui.state.reset.ask(Asker::Agent), "already showing");
    let yes = ui.find(" Yes, use it ");
    ui.find("asked by an agent");
    for key in ["y", "Y", "\r"] {
        assert_eq!(ui.send(key), Action::None);
        assert!(ui.state.reset.asked_by.is_some());
    }
    ui.send("n");
    assert!(!ui.state.reset.asked_by.is_some());
    ui.state.reset.ask(Asker::Agent);
    assert_eq!(ui.click(yes), Action::OpenReset);
    // the next one, opened by hand, takes the key again
    let button = ui.find(" ⟲ Use a reset ");
    ui.click(button);
    assert!(!ui.state.reset.ask(Asker::Agent), "an agent can't take over an open question");
    assert_eq!(ui.send("y"), Action::OpenReset);
}
