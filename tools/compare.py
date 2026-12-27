#!/usr/bin/env python3
"""Feeds the Python dashboard and the Rust one the same data, clock and width, and compares the
resulting screens cell by cell (character, colours, bold, dim).

usage: tools/compare.py [--show], after `cargo build --release --examples`"""
import contextlib, importlib.util, io, json, os, random, re, subprocess, sys, tempfile, time
from datetime import datetime as real_datetime
from pathlib import Path

from terminal import screen

sys.dont_write_bytecode = True
os.environ["TZ"] = "America/Sao_Paulo"
time.tzset()
ROOT = Path(__file__).resolve().parent.parent
VERSION = re.search(r'^version = "(.+)"', (ROOT / "Cargo.toml").read_text(), re.M)[1]
FIX, SNAPSHOT = ROOT / "tests/fixtures", ROOT / "target/release/examples/snapshot"
spec = importlib.util.spec_from_file_location("usage", ROOT / "tools/reference/usage.py")
usage = importlib.util.module_from_spec(spec)
spec.loader.exec_module(usage)
usage.REFRESH = 600  # an intended difference: the header names the new interval


def python_frame(s):
    now = s["times"][-1] / 1e6
    class Clock(real_datetime):
        @classmethod
        def now(cls, tz=None): return cls.fromtimestamp(now, tz)
    usage.datetime = Clock
    usage.shutil.get_terminal_size = lambda *_: os.terminal_size((s["cols"], 200))
    tmp = Path(tempfile.gettempdir()) / f"compare-{os.getpid()}"
    tmp.write_text(s["claude"]); usage.CLAUDE_STATE = tmp
    usage.state.update(credits=None, credits_err=None, credits_at=None)
    if s["credits"]:
        (cr := tmp.with_suffix(".credits")).write_text(s["credits"]); usage.CREDITS_CACHE = cr
        usage.load_credits(); cr.unlink()
    usage.state.update(lines=(s["usage"] or "").splitlines(), offers=usage.load_offers(), err=s["err"], busy=s["busy"],
                       reset_asking=s["asking"], reset_err=s["reset_err"],
                       fetched_at=s["fetched_at"] and real_datetime.fromtimestamp(s["fetched_at"] / 1e6))
    tmp.unlink()
    with contextlib.redirect_stdout(io.StringIO()) as out: usage.render()
    # two more intended differences: Yes opens the usage page, not a tab with /limit-reset, and
    # the last line is the version
    frame = out.getvalue().replace("couldn't open /limit-reset:", "couldn't open the usage page:")
    end = "\033[K\n\033[J"
    assert frame.endswith(end)
    return frame.removesuffix(end) + f"\033[K\n\033[K\n  \033[2mcmux-usage {VERSION}\033[0m" + end


def us(text): return int(real_datetime.fromisoformat(text + "-03:00").timestamp() * 1e6)


TEXT, CLAUDE, CREDITS = [(FIX / f).read_text() for f in ("usage.txt", "claude.json", "credits.json")]
NOON = us("2026-12-24T12:00:00") + 250_000
BASE = dict(times=[NOON], cols=160, usage=TEXT, claude=CLAUDE, credits=CREDITS, err=None, reset_err=None,
            asking=False, busy=False, fetched_at=NOON - 65_000_000)
WIDTHS = [30, 49, 60, 72, 80, 84, 92, 100, 111, 112, 120, 132, 160, 200]
cases = []
def add(name, **kw): cases.extend((f"{name} @{w}", {**BASE, **kw, "cols": w}) for w in WIDTHS)
add("normal")
add("ticking", times=[NOON + n * 1_000_000 for n in (0, 1, 2, 61, 3600)])
add("loading", usage="", credits=None, fetched_at=None, busy=True)
add("question", asking=True, busy=True)
add("errors", err="claude: something broke", reset_err="no socket")
add("no zone, no middle", usage="Current session: 80% used · resets Dec 24 at 1pm\nCurrent month: 5% used · resets whenever\n")
add("resetting", usage="Current session: 100% used · resets Dec 24 at 11:59am (America/Sao_Paulo)")
add("new year", times=[us("2026-12-31T23:30:00")], usage=TEXT.replace("Dec 24 at 4:40pm", "Jan 1 at 2am").replace("Dec 25", "Jan 3"))
add("credits unavailable", credits=json.dumps({"credits": None, "credits_err": "HTTP 429 " * 9, "credits_at": None, "credits_next": NOON / 1e6 + 900, "credits_backoff": 600}))
add("euros, no error", credits=CREDITS.replace("USD", "EUR").replace('"HTTP 401"', "null"))
add("one-line offers", claude='{"cachedGrowthBookFeatures":{"tengu_rate_limit_promo_notices":[{"text":"Up to 2x"},{"x":1}]}}')

rnd = random.Random(7)
WORDS = ["a", "usage", "well-known", "long-running", "x-1", "2x-terms", "it's", "one--two", "--", "-a", "e-mail", "clau.de/2x-terms",
         "https://example.com/" + "path-" * 25 + "end", "w" * 130, "—", "Olá", "(re-use)", "a-b-c-d", "foo-bar--baz", "...--x", "3-D"]
for n in range(600):
    when = NOON + rnd.randrange(0, 86400 * 9) * 1_000_000 + rnd.randrange(1_000_000)
    def reset(hours):
        d = real_datetime.fromtimestamp(when / 1e6 + rnd.uniform(0, hours * 3600))
        return f"{d:%b} {d.day} at {d.hour % 12 or 12}{f':{d.minute:02}' if d.minute % 3 else ''}{'am' if d.hour < 12 else 'pm'} (America/Sao_Paulo)"
    text = f"Current session: {rnd.randrange(130)}% used · resets {reset(5)}\nCurrent week (all models): {rnd.randrange(101)}% used · day 2 of 7 · resets {reset(168)}\n"
    notice = "usage " + rnd.choice(["", "**t**"]) + "\n" + " ".join(rnd.choices(WORDS, k=rnd.randrange(1, 40)))
    claude = json.dumps({"cachedGrowthBookFeatures": {"f": {"from": "2026-01-01T00:00:00Z", "to": "2028-01-01T00:00:00Z", "notice": notice}}})
    used = rnd.uniform(0, 5e6) / 100
    credits = json.dumps({"credits": {"used": used, "limit": 50000.0, "pct": used / 500, "currency": "USD"}, "credits_err": None,
                          "credits_at": "2026-12-23T21:25:15", "credits_next": 0.0, "credits_backoff": 600})
    cases.append((f"random {n}", {**BASE, "times": [when - 5_000_000, when], "cols": rnd.randrange(40, 220), "usage": text, "claude": claude, "credits": credits}))

rust = json.loads(subprocess.run([SNAPSHOT], input=json.dumps([s for _, s in cases]), capture_output=True, text=True, check=True).stdout)
def rows(grid):
    out = {}
    for (r, c), cell in sorted(grid.items()): out.setdefault(r, {})[c] = cell
    return out
def line(row): return "".join(row.get(c, " ")[0] for c in range(max(row, default=-1) + 1))
def last_column_only(py, rs, cols):
    """The Python version clears to the end of the line after drawing it. On a line that exactly
    fills the tab that wipes its last character, so the Rust version doesn't do it."""
    extra = {k: v for k, v in rs.items() if py.get(k) != v}
    return bool(extra) and set(py) <= set(rs) and all(k not in py and k[1] == cols - 1 for k in extra)
bad = known = 0
for (name, s), theirs in zip(cases, rust):
    py, rs = screen(python_frame(s), s["cols"]), screen(theirs, s["cols"])
    if last_column_only(py, rs, s["cols"]):
        known += 1
    elif py != rs:
        bad += 1
        if bad <= 6 or "random" not in name:
            a, b = rows(py), rows(rs)
            print(f"DIFF {name} (cols {s['cols']})")
            for r in sorted(set(a) | set(b)):
                if a.get(r) != b.get(r): print(f"  row {r + 1}\n    py {line(a.get(r, {}))!r}\n    rs {line(b.get(r, {}))!r}")
    if "--show" in sys.argv and name in ("question @160", "normal @80"):
        print(f"--- {name}"); print("\n".join(line(rows(rs).get(r, {})) for r in range(max(rows(rs)) + 1)))
print(f"{len(cases) - bad - known} of {len(cases)} screens identical, {known} differ only by Python's lost last character, {bad} other")
sys.exit(bool(bad))
