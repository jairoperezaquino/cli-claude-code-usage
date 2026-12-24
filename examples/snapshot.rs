//! Reads scenarios as JSON on stdin and prints what the app would write for each, as a JSON
//! array of strings. Used by tools/compare.py.

use cmux_usage::{parse, render, reset::Asker, screen::Screen, state::State};
use jiff::{Timestamp, tz::TimeZone};
use serde_json::Value;

fn main() {
    let scenarios: Vec<Value> = serde_json::from_reader(std::io::stdin()).expect("scenarios");
    let zone = TimeZone::system();
    let time = |v: &Value| Some(Timestamp::from_microsecond(v.as_i64()?).unwrap());
    let text = |v: &Value| v.as_str().map(String::from);
    let out: Vec<String> = scenarios
        .iter()
        .map(|s| {
            let times: Vec<Timestamp> = s["times"].as_array().unwrap().iter().filter_map(time).collect();
            let start = times[0].to_zoned_datetime(zone.clone());
            let mut state = State::default();
            if let Some(credits) = s["credits"].as_str() {
                state.load_credits(credits, &start).expect("credits");
            }
            let usage = s["usage"].as_str().unwrap_or("");
            state.limits = parse::limits_text(usage, &start);
            state.sections = parse::sections(usage);
            state.offers =
                parse::claude_state(s["claude"].as_str().unwrap(), &start).unwrap().offers.unwrap();
            state.limits_at = time(&s["fetched_at"]);
            state.claude_err = text(&s["err"]);
            state.reset.error = text(&s["reset_err"]);
            state.reset.asked_by = (s["asking"] == true).then_some(Asker::User);
            if s["busy"] == true {
                state.schedule.next_job(None, times[0]).expect("due at the start");
            }
            let cols = s["cols"].as_u64().unwrap() as usize;
            // several times in a row, so partial redraws are compared too
            let mut screen = Screen::default();
            let draw = |t: Timestamp| {
                screen.update(render::render(&state, &t.to_zoned_datetime(zone.clone()), cols), cols, 200)
            };
            times.into_iter().map(draw).collect()
        })
        .collect();
    println!("{}", serde_json::to_string(&out).unwrap());
}
