# Refactoring brief

You are a senior Rust engineer. Refactor **cmux-usage**, a small macOS terminal dashboard that shows Claude Code
usage limits in a cmux tab: https://github.com/jairoperezaquino/cmux-claude-code-usage

The app works and is well tested. The goal is code that a new contributor can understand in one sitting and
change without fear. It is not new features, and it is not more abstraction. If part of the code is already as
simple as it should be, say so and leave it alone.

## Start here

1. Read `README.md`, then all of `src/` (about 1,700 lines) and `tests/`.
2. Run the checks below and record the results as your baseline.
3. Write a short plan: the problems you found, ranked by how much they hurt, the structure you propose, and
   what you decided not to change. **Get it approved before you write code.**

## Where to look

These are leads from the author, not conclusions. Check each one, drop those that don't hold up, and add your own.

- **`State` has three jobs.** It holds the data on screen, decides when each source is due, and runs the reset
  question, mostly through public fields. The refresh schedule is the subtlest logic in the app and deserves to
  be readable and testable by itself.
- **Scheduling lives in two places.** `state.rs` times the API and `claude -p /usage`, while `main.rs` times
  reads of `~/.claude.json` and watches the installed binary. The part in `main.rs` has no unit tests.
- **Button positions are worked out twice.** `render` draws the buttons, and `button_at` separately recomputes
  where they are, relying on fixed line numbers. Drawing should produce the click areas.
- **Styling is raw escape codes inside format strings**, which makes the layout hard to see.
- **`parse.rs` covers three unrelated formats**, plus the Keychain entry.
- **Errors are plain `String`s.** Decide whether types would help here or only add ceremony.
- **A mouse click split across two reads is missed**, because each read is parsed by itself.
- **`unsafe` is spread over `term.rs` and `fetch.rs`.** Keep it small and in one place. A crate such as `rustix`
  is an option if it removes more than it adds.

## What must not change

- **Screen output:** layout, colours, bars, pace figures, countdowns, and how it adapts to narrow tabs.
- **Refresh schedule:** the API every 10 min, backing off 10, 20, 40, then 60 min; `claude -p /usage` hourly, on
  refresh, and every 10 min while the API is failing; `~/.claude.json` at most once a minute.
- **Reset question:** only an explicit Yes goes on, and only to open Claude Code's own command in a new tab. For
  a question opened by `ask-reset`, `y` is ignored and Yes takes a click.
- **Failures:** the last good data stays on screen, and missing or malformed JSON never crashes the app.
- **Terminal:** restored on Ctrl-C, SIGTERM, a closed tab and a panic.
- **Restart:** a running dashboard restarts itself when its binary is replaced.
- **Files:** the format of `~/.cache/cmux-usage/credits.json`.
- **Footprint:** no async runtime, TUI framework or linked TLS library, and no busy loops. Justify any new
  dependency by what it removes.

## Safety

- **Never run `/limit-reset`, in any form.** It can use up a real reset that can't be given back. Tests use a
  stand-in for `cmux`.
- Never print, log or save the login token, or pass it as an argument.
- Don't make API requests look like they come from Claude Code.
- Automated tests never call the live API. Sample data stays invented, with no real account details.

## Checks

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --examples && tools/compare.py
```

`compare.py` draws 754 screens with the original Python version and with this one, and compares them cell by cell.
Expect 743 identical, 11 that differ only by a character the Python version loses, and 0 other. Don't change the
Python reference or loosen a test to make a refactor pass. If you think a test is wrong, explain why first.

Baseline on an Apple Silicon Mac: 2 MB memory footprint, about 0.35 s of CPU per idle hour, 5 to 8 ms to the
first frame, one wake-up per second. Measure before and after, the same way, and report any regression.

## Delivering it

- Work on a branch and open a pull request. Don't push to `main`.
- Make small commits that each pass every check. Move code and change it in separate commits.
- Fix bugs in their own commits, each with a test that fails without the fix.
- In the pull request, say what changed and why, what you left alone, before and after numbers, and anything you
  couldn't verify. If a change turned out not to be worth it, say so.
