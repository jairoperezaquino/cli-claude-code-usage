# cmux-usage

[![CI](https://github.com/jairoperezaquino/cmux-claude-code-usage/actions/workflows/ci.yml/badge.svg)](https://github.com/jairoperezaquino/cmux-claude-code-usage/actions/workflows/ci.yml)

Your Claude Code limits, live in a [cmux](https://cmux.com) tab: how much of the session and week you have
used, whether you are ahead of the clock, when each limit resets, and what is using it up.

![The dashboard, drawn from sample data](docs/screenshot.svg)

- **Pace, not just percent.** The white line in each bar is the time gone by. "▼ 16 under → ~68%" means you
  are 16 points behind an even burn and heading for about 68% by the reset.
- **Light enough to leave open all day.** About 2 MB of memory, a few milliseconds to start, and it sleeps
  between one-second ticks, writing only the lines that changed.
- **Careful with resets.** "Use a reset" asks first, then opens your usage page on claude.ai, where you can
  use one. The dashboard never uses one itself.

> Unofficial, and not affiliated with Anthropic or cmux. It reads data that Claude Code keeps for its own use
> and an API that isn't documented, so an update to either can break it.

## Install

You need macOS, [cmux](https://cmux.com), [Claude Code](https://claude.com/claude-code) signed in with a
Claude subscription, and [Rust](https://rustup.rs).

```sh
git clone https://github.com/jairoperezaquino/cmux-claude-code-usage
cd cmux-claude-code-usage
cargo install --locked --path . --root ~/.local
~/.local/bin/cmux-usage
```

To update, `git pull` and run `cargo install` again. A running dashboard restarts itself into the new version,
and shows which one it is on its last line.

### Give it a workspace

Add this to `commands` in `~/.config/cmux/cmux.json`, then run "Usage" from the command palette:

```json
{
  "name": "Usage",
  "description": "Claude Code usage",
  "keywords": ["usage", "claude", "limits"],
  "restart": "ignore",
  "workspace": {
    "name": "Usage",
    "cwd": "~",
    "layout": { "pane": { "surfaces": [ { "type": "terminal", "focus": true, "name": "Usage", "command": "clear; ~/.local/bin/cmux-usage" } ] } }
  }
}
```

## Using it

| | |
|---|---|
| `r`, or click **Refresh now** | update everything now |
| click **Use a reset** | asks "Are you sure?"; answer with a click, `y`, or `n` / Esc |
| Ctrl-C | quit |

`cmux-usage ask-reset` lets a script or an agent open that question in the running dashboard, with a cmux
notification. For a question opened this way `y` is ignored and **Yes** takes a click, so a stray key can't
answer it. A program can still send a click as text with `cmux send`, but all Yes does is open the web page.

## Where the numbers come from

| Source | When | Used for |
|---|---|---|
| Claude's usage API | every 10 min; after an error, 10, 20, 40, then 60 min | bars, credits |
| `~/.claude.json` | when it changes, at most once a minute | offers, and Claude Code's own cached copy of the API response when newer |
| `claude -p /usage` | hourly, on refresh, and every 10 min while the API is failing | the "Last 24h" and "Last 7d" lists, bars |

`claude -p /usage` costs over a second of CPU per call, which is why it runs hourly and not every few minutes.

### Your login

The dashboard uses the login Claude Code already keeps in the macOS Keychain. It reads the token for each API
call, passes it to `/usr/bin/curl` over stdin, and sends it only to `api.anthropic.com`. The token is never
written to disk, printed, or put in a command line. The only file the dashboard writes is
`~/.cache/cmux-usage/credits.json`, which holds your credit totals.

## Development

```sh
cargo test                                             # stand-ins replace every outside program
cargo build --release --examples && tools/compare.py   # same screen as the Python original?
tools/screenshot.py                                    # redraw docs/screenshot.svg
```

| | |
|---|---|
| `main` | the event loop: handle results, start what is due, draw, sleep |
| `state` `schedule` `reset` | what is on screen, when each source is due, the reset question |
| `parse` `clock` | the sources' formats, one file each; dates and countdowns |
| `render` `style` `wrap` `screen` `input` | the layout, its colours, writing only what changed, clicks and keys |
| `fetch` `binary` `term` `sys` | programs and files, restarting into a new version, the terminal, all `unsafe` code |
| `tests/pure.rs` | everything that needs no terminal |
| `tests/pty.rs` | the real program in a pseudo-terminal |
| `tools/reference/usage.py` | the original, kept as the reference for layout and maths |

Raise `version` in `Cargo.toml` with every change people will install: the dashboard shows it.

Tests must never reach the live API or run `/limit-reset`, which can use up a real reset.

Planning a bigger change? [docs/refactoring-brief.md](docs/refactoring-brief.md) lists what must keep working
and where the code could be better.
