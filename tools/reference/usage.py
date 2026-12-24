#!/usr/bin/env python3
import json
import os
import re
import select
import shutil
import subprocess
import sys
import termios
import textwrap
import threading
import time
import tty
import urllib.error
import urllib.request
from datetime import datetime, timedelta
from zoneinfo import ZoneInfo

REFRESH = 120
CREDITS_REFRESH = 600  # the usage endpoint rate-limits (429) when polled every 2 min
DIM, BOLD, RESET = "\033[2m", "\033[1m", "\033[0m"
GREEN, YELLOW, RED, BLUE = "\033[32m", "\033[33m", "\033[31m", "\033[34m"
GREY, WHITE = "\033[90m", "\033[97m"

# "Current session: 1% used · 14m of 5h · resets Dec 11 at 10:30pm (America/Sao_Paulo)"
# the middle "· 14m of 5h" / "· day 1 of 7" segment is optional
LIMIT_RE = re.compile(r"^Current (.+?): (\d+)% used(?: · (.+?))? · resets (.+?)(?: \((.+)\))?$")
USAGE_URL = "https://api.anthropic.com/api/oauth/usage"
# credits survive a reload (the tab re-execs on every edit) so a restart does not refetch into a 429
CREDITS_CACHE = os.path.expanduser("~/.cache/cmux-usage/credits.json")
CLAUDE_STATE = os.path.expanduser("~/.claude.json")  # Claude Code caches the offers it is showing here
WINDOW_RE = re.compile(r"^(Last \S+) · (.+)$")
REASON_RE = re.compile(r"^\s+(\d+)%\s+(.+?)(?: · .*)?$")

# the refresh button sits at a fixed spot in the header so a click can be matched by row/column
TITLE = "  Claude usage   "
BUTTON, BUTTON_BUSY = " ↻ Refresh now ", " ↻ Refreshing… "  # same width
BUTTON_ROW, BUTTON_COL = 2, len(TITLE) + 1
# Asks first, then opens Claude Code's own /limit-reset in a new tab: nothing here spends a reset.
RESET_BUTTON = " ⟲ Use a reset "
RESET_COL = BUTTON_COL + len(BUTTON) + 2
RESET_COMMAND = "claude /limit-reset"
# the question sits right under the header so its buttons have a fixed spot too
ASK, YES, NO = "  Are you sure you want to use a reset?   ", " Yes, use it ", " No, keep it "
ASK_ROW, YES_COL = 4, len(ASK) + 1
NO_COL = YES_COL + len(YES) + 2
MOUSE_ON, MOUSE_OFF = "\033[?1000h\033[?1006h", "\033[?1006l\033[?1000l"
CLICK_RE = re.compile(r"\033\[<0;(\d+);(\d+)M")  # left button pressed, SGR encoding: column;row

state = {"lines": [], "offers": [], "reset_asking": False, "reset_err": None, "fetched_at": None, "err": None, "busy": False, "credits": None, "credits_err": None,
         "credits_at": None, "credits_next": 0.0, "credits_backoff": CREDITS_REFRESH}
CACHED = ("credits", "credits_err", "credits_at", "credits_next", "credits_backoff")


def load_credits():
    try:
        with open(CREDITS_CACHE) as f:
            saved = json.load(f)
        saved["credits_at"] = saved["credits_at"] and datetime.fromisoformat(saved["credits_at"])
        state.update({k: saved[k] for k in CACHED})
    except (OSError, ValueError, KeyError):
        pass


def save_credits():
    data = {k: state[k] for k in CACHED}
    data["credits_at"] = data["credits_at"] and data["credits_at"].isoformat()
    os.makedirs(os.path.dirname(CREDITS_CACHE), exist_ok=True)
    tmp = CREDITS_CACHE + ".tmp"
    with open(tmp, "w") as f:
        json.dump(data, f)
    os.replace(tmp, CREDITS_CACHE)
lock = threading.Lock()


def fetch_credits():
    # /usage in print mode omits "Usage credits"; the interactive panel reads it from this endpoint.
    raw = subprocess.run(["security", "find-generic-password", "-s", "Claude Code-credentials", "-w"],
                         capture_output=True, text=True, timeout=10).stdout
    token = json.loads(raw)["claudeAiOauth"]["accessToken"]
    req = urllib.request.Request(USAGE_URL, headers={
        "Authorization": f"Bearer {token}", "anthropic-beta": "oauth-2025-04-20"})
    with urllib.request.urlopen(req, timeout=20) as r:
        extra = json.load(r).get("extra_usage") or {}
    if not extra.get("is_enabled"):
        return None
    scale = 10 ** extra.get("decimal_places", 2)
    return {"used": extra["used_credits"] / scale, "limit": extra["monthly_limit"] / scale,
            "pct": extra["utilization"], "currency": extra.get("currency", "USD")}


def load_offers(now=None):
    """Offers Claude Code currently announces (2x usage, free resets), as (title, text) pairs.

    Flag names are code names that change per campaign, so match on shape: a notice about usage
    with a from/to window we are inside. This is what is announced, not proof a reset is unused.
    """
    now = now or datetime.now().astimezone()
    with open(CLAUDE_STATE) as f:
        flags = json.load(f).get("cachedGrowthBookFeatures") or {}
    offers = []
    for flag in flags.values():
        if not isinstance(flag, dict) or not all(isinstance(flag.get(k), str) for k in ("notice", "from", "to")):
            continue
        try:
            live = datetime.fromisoformat(flag["from"]) <= now < datetime.fromisoformat(flag["to"])
        except (ValueError, TypeError):
            continue
        if live and re.search(r"usage|limit|reset", flag["notice"], re.I):
            title, _, text = re.sub(r"\*\*|`", "", flag["notice"]).partition("\n")
            offers.append((title.strip(), " ".join(text.split())))
    if not offers:  # the one-line version shown under the bars
        notices = flags.get("tengu_rate_limit_promo_notices")
        offers = [(n["text"], "") for n in (notices if isinstance(notices, list) else [])
                  if isinstance(n, dict) and isinstance(n.get("text"), str)]
    return offers


def fetch():
    try:
        offers = load_offers()
        with lock:
            state["offers"] = offers
    except (OSError, ValueError, AttributeError):
        pass  # unreadable or mid-write: keep the last ones
    if time.time() >= state["credits_next"]:  # wall clock: the deadline is cached across reloads
        try:
            credits = fetch_credits()
            with lock:
                state.update(credits=credits, credits_err=None, credits_at=datetime.now(),
                             credits_backoff=CREDITS_REFRESH, credits_next=time.time() + CREDITS_REFRESH)
        except Exception as e:
            with lock:  # keep the last good value; back off, doubling up to an hour
                state["credits_err"] = f"HTTP {e.code}" if isinstance(e, urllib.error.HTTPError) \
                    else str(e) or type(e).__name__
                state["credits_next"] = time.time() + state["credits_backoff"]
                state["credits_backoff"] = min(3600, state["credits_backoff"] * 2)
        with lock:
            try:
                save_credits()
            except OSError:
                pass
    try:
        out = subprocess.run(["claude", "-p", "/usage"], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=90)
        if out.returncode != 0 or "used" not in out.stdout:
            raise RuntimeError((out.stderr or out.stdout).strip()[:200])
        with lock:
            state.update(lines=out.stdout.splitlines(), fetched_at=datetime.now(), err=None)
    except Exception as e:
        with lock:
            state["err"] = str(e) or type(e).__name__
    finally:
        with lock:
            state["busy"] = False


def parse_reset(text, tz):
    m = re.match(r"(\w{3}) (\d{1,2}) at (\d{1,2})(?::(\d{2}))?(am|pm)", text)
    if not m:
        return None
    mon, day, hour, minute, ampm = m.groups()
    hour = int(hour) % 12 + (12 if ampm == "pm" else 0)
    zone = ZoneInfo(tz) if tz else None
    now = datetime.now(zone)
    month = datetime.strptime(mon, "%b").month
    when = datetime(now.year, month, int(day), hour, int(minute or 0), tzinfo=zone)
    if when < now - timedelta(days=1):
        when = when.replace(year=now.year + 1)
    return when


def countdown(when):
    secs = int((when - datetime.now(when.tzinfo)).total_seconds())
    if secs <= 0:
        return f"{GREEN}resetting…{RESET}"
    d, rem = divmod(secs, 86400)
    h, rem = divmod(rem, 3600)
    m, s = divmod(rem, 60)
    parts = (f"{d}d {h:02}h {m:02}m {s:02}s" if d else f"{h}h {m:02}m {s:02}s").rjust(14)  # keeps the date column aligned
    return f"resets in {BOLD}{parts}{RESET}"


FILL_BG = {GREEN: "\033[42m", YELLOW: "\033[43m", RED: "\033[41m"}
TRACK_BG = "\033[48;5;238m"


def bar(pct, width, mark=None):
    """A solid bar painted with background colour; mark (fraction of the window elapsed) is a
    thin white line drawn inside its cell, like the /usage panel's time marker."""
    color = GREEN if pct < 50 else YELLOW if pct < 80 else RED
    filled = min(width, round(width * pct / 100))
    at = None if mark is None else min(width - 1, int(width * mark))
    return "".join(f"{FILL_BG[color] if i < filled else TRACK_BG}{f'{WHITE}{BOLD}│' if i == at else ' '}{RESET}"
                   for i in range(width))


WINDOWS = {"session": timedelta(hours=5), "week": timedelta(days=7)}


def elapsed(name, when):
    """Fraction of the window behind us, or None when the window length is unknown."""
    window = next((w for k, w in WINDOWS.items() if name.startswith(k)), None)
    if not window or not when:
        return None
    left = (when - datetime.now(when.tzinfo)) / window
    return min(1.0, max(0.0, 1 - left))


def pace(pct, frac):
    """Usage against an even burn: points over/under the clock, and where that rate ends up."""
    if frac is None:
        return ""
    delta = pct - frac * 100
    arrow, word = ("▲", "over") if delta > 0 else ("▼", "under")
    proj = pct / frac if frac >= 0.1 else None  # too early in the window to extrapolate
    color = GREEN if (proj or 0) <= 100 and delta <= 10 else YELLOW if (proj or 0) <= 120 else RED
    text = f"{color}{arrow}{abs(delta):>3.0f} {word:<5}{RESET}"
    return text + (f" {DIM}→ ~{proj:>3.0f}%{RESET}" if proj is not None else " " * 8)


def label(name):
    name = name.replace("session", "Session").replace("all models", "all")
    return re.sub(r"^week \((.+)\)$", r"Week · \1", name)


def render():
    with lock:
        lines, fetched_at, err, busy = state["lines"], state["fetched_at"], state["err"], state["busy"]
        credits, credits_err, credits_at = state["credits"], state["credits_err"], state["credits_at"]
        offers, reset_err = state["offers"], state["reset_err"]
        asking = state["reset_asking"]
    cols = shutil.get_terminal_size((100, 30)).columns
    # everything but the bar takes ~92 columns; on a narrow tab drop the dim reset date first
    show_date = cols - 92 >= 20
    width = max(12, min(40, cols - (92 if show_date else 72)))

    status = f"updated {fetched_at:%H:%M:%S}" if fetched_at else "loading…"
    button = f"{TRACK_BG}{DIM}{BUTTON_BUSY}{RESET}" if busy else f"{TRACK_BG}{WHITE}{BOLD}{BUTTON}{RESET}"
    reset = f"{TRACK_BG}{WHITE}{BOLD}{RESET_BUTTON}{RESET}"
    out = ["", f"{BOLD}{TITLE}{RESET}{button}  {reset}   {DIM}{status} · every {REFRESH // 60} min · or press r{RESET}", ""]
    if asking:
        out += [f"{YELLOW}{BOLD}{ASK}{RESET}{FILL_BG[YELLOW]}\033[30m{BOLD}{YES}{RESET}  "
                f"{TRACK_BG}{WHITE}{BOLD}{NO}{RESET}   {DIM}or press y / n{RESET}", ""]
    if reset_err:
        out += [f"  {RED}couldn't open /limit-reset:{RESET} {DIM}{reset_err}{RESET}", ""]
    if err:
        out += [f"  {RED}refresh failed:{RESET} {DIM}{err}{RESET}", ""]

    for title, text in offers:
        out.append(f"  {YELLOW}{BOLD}★ {title}{RESET}")
        out += [f"    {DIM}{l}{RESET}" for l in textwrap.wrap(text, max(20, min(100, cols - 6)))]
    if offers:
        out.append("")

    for m in (LIMIT_RE.match(l.strip()) for l in lines):
        if not m:
            continue
        pct = int(m.group(2))
        when = parse_reset(m.group(4), m.group(5))
        frac = elapsed(m.group(1), when)
        date = f"  {DIM}{m.group(4)}{RESET}" if show_date else ""
        tail = f"{countdown(when)}{date}" if when else f"{DIM}resets {m.group(4)}{RESET}"
        out.append("") if out[-1] else None
        out.append(f"  {label(m.group(1)):<16} {bar(pct, width, frac)} {BOLD}{pct:>3}%{RESET}  "
                   f"{pace(pct, frac)}  {tail}")

    if credits or credits_err:
        out.append("")
    if credits:
        now = datetime.now()
        start = datetime(now.year, now.month, 1)
        resets = datetime(now.year + now.month // 12, now.month % 12 + 1, 1)
        frac = (now - start) / (resets - start)
        sym = "$" if credits["currency"] == "USD" else credits["currency"] + " "
        out.append(f"  {'Credits':<16} {bar(credits['pct'], width, frac)} {BOLD}{int(credits['pct']):>3}%{RESET}  "
                   f"{pace(credits['pct'], frac)}  "
                   f"{BOLD}{sym}{credits['used']:,.2f}{RESET} / {sym}{credits['limit']:,.2f}  "
                   f"{DIM}resets {resets:%b} {resets.day} · as of {credits_at:%H:%M}{RESET}"
                   + (f"  {YELLOW}stale ({credits_err}){RESET}" if credits_err else ""))
    elif credits_err:
        retry = datetime.fromtimestamp(state["credits_next"])
        out.append(f"  {'Credits':<16} {DIM}unavailable ({credits_err[:60]}) · retry {retry:%H:%M}{RESET}")

    section = None
    for l in lines:
        w = WINDOW_RE.match(l.strip())
        if w:
            section = w
            out += ["", f"  {BLUE}{w.group(1)}{RESET}  {DIM}{w.group(2)}{RESET}"]
            continue
        r = REASON_RE.match(l)
        if section and r:
            out.append(f"    {r.group(1):>3}%  {r.group(2)}")

    sys.stdout.write("\033[H" + "\n".join(line + "\033[K" for line in out) + "\n\033[J")
    sys.stdout.flush()


def clicked(keys, col, text, row=BUTTON_ROW):
    """True when the input holds a left click on the button drawn at row/col."""
    return any(int(r) == row and col <= int(c) < col + len(text) for c, r in CLICK_RE.findall(keys))


def wants_refresh(keys):
    """True when the input holds an r keypress or a left click on the button."""
    return clicked(keys, BUTTON_COL, BUTTON) or keys in ("r", "R")


def handle_reset(keys):
    """Open the question, or act on its answer. Only an explicit yes goes further."""
    with lock:
        if not state["reset_asking"]:
            if clicked(keys, RESET_COL, RESET_BUTTON):
                state.update(reset_asking=True, reset_err=None)
            return
        no = clicked(keys, NO_COL, NO, ASK_ROW) or keys in ("n", "N", "\033")
        yes = not no and (clicked(keys, YES_COL, YES, ASK_ROW) or keys in ("y", "Y"))
        if yes or no:
            state["reset_asking"] = False
    if yes:
        threading.Thread(target=open_reset, daemon=True).start()


def open_reset():
    # ~/scratch is a trusted folder, so claude starts without the trust prompt
    cmd = ["cmux", "new-surface", "--working-directory", os.path.expanduser("~/scratch"),
           "--command", RESET_COMMAND, "--focus", "true"]
    try:
        r = subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=15)
        err = None if r.returncode == 0 else (r.stderr or r.stdout).strip()[:200] or f"exit {r.returncode}"
    except (OSError, subprocess.TimeoutExpired) as e:
        err = str(e)
    with lock:
        state["reset_err"] = err


def main():
    fd = sys.stdin.fileno()
    saved_tty = termios.tcgetattr(fd)

    def restore():
        termios.tcsetattr(fd, termios.TCSADRAIN, saved_tty)
        sys.stdout.write(MOUSE_OFF + "\033[?25h")
        sys.stdout.flush()

    load_credits()
    next_fetch = 0.0
    mtime = os.path.getmtime(__file__)
    try:
        tty.setcbreak(fd)  # deliver clicks and keys at once, unechoed; Ctrl-C still works
        sys.stdout.write("\033]2;Usage\007\033[?25l\033[2J" + MOUSE_ON)
        while True:
            if os.path.getmtime(__file__) != mtime:
                restore()
                os.execv(sys.executable, [sys.executable, __file__])
            if time.monotonic() >= next_fetch:
                next_fetch = time.monotonic() + REFRESH
                with lock:
                    state["busy"] = True
                threading.Thread(target=fetch, daemon=True).start()
            render()
            if select.select([fd], [], [], 1 - time.time() % 1)[0]:
                keys = os.read(fd, 1024)
                if not keys:  # terminal went away
                    break
                with lock:
                    busy = state["busy"]
                keys = keys.decode(errors="ignore")
                handle_reset(keys)
                if not busy and wants_refresh(keys):
                    next_fetch = 0.0
    except KeyboardInterrupt:
        pass
    finally:
        restore()


if __name__ == "__main__":
    main()
