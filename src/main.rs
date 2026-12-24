use std::fs;
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Instant;

use cmux_usage::binary::Binary;
use cmux_usage::input::Input;
use cmux_usage::reset::{Action, Asker};
use cmux_usage::screen::Screen;
use cmux_usage::state::{Event, State};
use cmux_usage::{fetch, parse, render, term};
use jiff::ZonedDateTime;

struct App {
    state: State,
    screen: Screen,
    events: (Sender<Event>, Receiver<Event>),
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

    fn read_claude_state(&mut self, now: &ZonedDateTime) {
        let path = fetch::claude_state_path();
        if !self.state.schedule.file_due(now.timestamp(), || fetch::stamp(&path)) {
            return;
        }
        // unreadable or mid-write: keep what we have
        let text = fs::read_to_string(path).unwrap_or_default();
        if let Some(file) = parse::claude_state(&text, now) {
            self.state.apply_claude_state(file, now.timestamp());
        }
    }

    fn start_due_fetches(&mut self, now: &ZonedDateTime) {
        let Some(job) = self.state.schedule.next_job(self.state.limits_at, now.timestamp()) else {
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
            self.state.apply(event, now);
            if from_api {
                let _ = fetch::save_credits(&self.state.saved_credits(now));
            }
        }
    }

    fn draw(&mut self, now: &ZonedDateTime) -> std::io::Result<()> {
        let (cols, rows) = term::size();
        let lines = render::render(&self.state, now, cols);
        term::write(&self.screen.update(lines, cols, rows))
    }

    fn on_input(&mut self, bytes: &[u8]) {
        let asking = self.state.reset.asked_by.is_some();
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
    let mut binary = Binary::new(std::env::current_exe().unwrap_or_default());
    let pipe = term::listen()?;
    let _guard = term::Guard::new()?;
    let mut app = App { state: State::default(), screen: Screen::default(), events: channel() };
    if let Some(saved) = fetch::load_credits() {
        app.state.load_credits(&saved, &ZonedDateTime::now());
    }

    loop {
        if binary.replaced(Instant::now()) {
            term::restore();
            binary.restart();
            // still here: the new one can't start, so carry on with this one
            term::enter()?;
            app.screen.invalidate();
        }
        let now = ZonedDateTime::now();
        app.take_events(&now);
        app.read_claude_state(&now);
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
                    if app.state.reset.ask(Asker::Agent) {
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
