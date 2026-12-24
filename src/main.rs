use std::fs;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use cmux_usage::input::Input;
use cmux_usage::screen::Screen;
use cmux_usage::state::{Action, Event, State};
use cmux_usage::{fetch, parse, render, term};
use jiff::ZonedDateTime;

/// Claude Code rewrites its state file constantly while in use, but renews the usage copy in it at
/// most about once a minute.
const FILE_INTERVAL: i64 = 60;
/// Offers start and end by the clock, so reread now and then even if the file didn't change.
const FILE_MAX_AGE: i64 = 600;

type Stamp = (i64, i64, u64);

fn stamp(path: &PathBuf) -> Option<Stamp> {
    let m = fs::metadata(path).ok()?;
    Some((m.mtime(), m.mtime_nsec(), m.ino()))
}

/// Our own binary. Restarts into a new one once it has been in place for a full check, so a
/// copy still being written is not started.
struct Binary {
    path: PathBuf,
    started: Option<Stamp>,
    seen: Option<Stamp>,
}

impl Binary {
    fn new() -> Binary {
        let path = std::env::current_exe().unwrap_or_default();
        let started = stamp(&path);
        Binary { path, started, seen: started }
    }

    fn replaced(&mut self) -> bool {
        let now = stamp(&self.path);
        let settled = now.is_some() && now == self.seen;
        self.seen = now;
        settled && now != self.started
    }
}

struct App {
    state: State,
    screen: Screen,
    events: (Sender<Event>, Receiver<Event>),
    file_stamp: Option<Stamp>,
    file_read_at: i64,
}

impl App {
    fn spawn(&self, work: impl FnOnce(&dyn Fn(Event)) + Send + 'static) {
        let sender = self.events.0.clone();
        thread::spawn(move || {
            work(&|event| {
                let _ = sender.send(event);
                term::wake();
            })
        });
    }

    fn read_claude_state(&mut self, now: &ZonedDateTime, force: bool) {
        let at = now.timestamp().as_second();
        let age = (at - self.file_read_at).abs();
        if !force && age < FILE_INTERVAL {
            return;
        }
        let path = fetch::claude_state_path();
        let stamp = stamp(&path);
        if !force && age < FILE_MAX_AGE && stamp == self.file_stamp {
            return;
        }
        (self.file_read_at, self.file_stamp) = (at, stamp);
        // unreadable or mid-write: keep what we have
        let text = fs::read_to_string(path).unwrap_or_default();
        if let Some(file) = parse::claude_state(&text, now) {
            self.state.apply_claude_state(file, now.timestamp());
        }
    }

    fn start_due_fetches(&mut self, now: &ZonedDateTime) {
        let Some(job) = self.state.next_job(now.timestamp()) else {
            return;
        };
        let zone = now.time_zone().clone();
        self.spawn(move |send| {
            if job.api {
                send(Event::Api(fetch::api_usage(&zone)));
            }
            if job.claude {
                send(Event::Claude(fetch::claude_usage()));
            }
            send(Event::JobDone);
        });
    }

    fn take_events(&mut self, now: &ZonedDateTime) {
        while let Ok(event) = self.events.1.try_recv() {
            let from_api = matches!(event, Event::Api(_));
            let from_claude = matches!(event, Event::Claude(_));
            self.state.apply(event, now);
            if from_api {
                let _ = fetch::save_credits(&self.state.saved_credits(now));
            }
            if from_claude {
                self.read_claude_state(now, true); // the call also renews Claude Code's cache
            }
        }
    }

    fn draw(&mut self, now: &ZonedDateTime) -> std::io::Result<()> {
        let (cols, rows) = term::size();
        let lines = render::render(&self.state, now, cols);
        term::write(&self.screen.update(lines, cols, rows))
    }

    fn on_input(&mut self, bytes: &[u8]) {
        let asking = self.state.reset_asking;
        let input = Input::parse(bytes, |row, col| {
            let (line, col) = self.screen.locate(row, col)?;
            render::button_at(line, col, asking)
        });
        if self.state.on_input(&input) == Action::OpenReset {
            self.spawn(|send| send(Event::ResetOpened(fetch::open_reset_tab())));
        }
    }
}

fn run() -> std::io::Result<ExitCode> {
    let mut binary = Binary::new();
    let pipe = term::listen()?;
    let _guard = term::Guard::new()?;
    let mut app = App {
        state: State::default(),
        screen: Screen::default(),
        events: channel(),
        file_stamp: None,
        file_read_at: 0,
    };
    if let Some(saved) = fetch::load_credits() {
        app.state.load_credits(&saved, &ZonedDateTime::now());
    }

    loop {
        if binary.replaced() {
            term::restore();
            // returns only if the new binary can't start: carry on with this one
            let _ = Command::new(&binary.path).exec();
            binary.started = binary.seen;
            term::enter()?;
            app.screen.invalidate();
        }
        let now = ZonedDateTime::now();
        app.take_events(&now);
        app.read_claude_state(&now, false);
        app.start_due_fetches(&now);
        app.draw(&now)?;

        // the countdowns change on the second
        let millis = 1000 - ZonedDateTime::now().timestamp().as_millisecond().rem_euclid(1000);
        let woken = term::wait(pipe, millis as i32);
        if woken.hung_up {
            return Ok(ExitCode::SUCCESS);
        }
        for signal in woken.signals {
            match signal {
                libc::SIGWINCH => app.screen.invalidate(),
                term::ASK_RESET => {
                    if app.state.ask_for_agent() {
                        term::write(term::NOTIFY_ASK)?;
                    }
                }
                libc::SIGINT => return Ok(ExitCode::SUCCESS),
                other => return Ok(ExitCode::from(128 + other as u8)),
            }
        }
        if let Some(bytes) = woken.input {
            app.on_input(&bytes);
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => {}
        ["ask-reset"] => {
            return match fetch::ask_running_dashboard() {
                Ok(()) => {
                    println!("The reset question is showing in the Usage tab. Only the user can answer it.");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("cmux-usage: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        _ => {
            eprintln!(
                "usage: cmux-usage             run the dashboard\n       cmux-usage ask-reset   show the reset question in the running dashboard"
            );
            return ExitCode::from(2);
        }
    }
    run().unwrap_or_else(|e| {
        eprintln!("cmux-usage: {e}");
        ExitCode::FAILURE
    })
}
