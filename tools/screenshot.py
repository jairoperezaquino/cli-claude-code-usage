#!/usr/bin/env python3
"""Draws docs/screenshot.svg from the sample data, through the real renderer.

usage: tools/screenshot.py, after `cargo build --release --examples`"""
import json, os, subprocess
from datetime import datetime
from html import escape
from pathlib import Path

from terminal import screen

ROOT = Path(__file__).resolve().parent.parent
FIX, COLS = ROOT / "tests/fixtures", 122
CW, CH, PAD, TOP = 8.4, 19, 18, 40
COLOURS = {"32": "#3fb950", "33": "#d29922", "31": "#f85149", "34": "#58a6ff", "97": "#ffffff", "30": "#0d1117",
           "42": "#2ea043", "43": "#bb8009", "41": "#da3633", "48;5;238": "#3a3f47"}
os.environ["TZ"] = "America/Sao_Paulo"

now = int(datetime.fromisoformat("2026-12-24T14:10:00-03:00").timestamp() * 1e6)
claude = json.loads((FIX / "claude.json").read_text())
flags = claude["cachedGrowthBookFeatures"]
claude["cachedGrowthBookFeatures"] = {"zz_first": flags["zz_first"]}
credits = {"credits": {"used": 12.5, "limit": 50.0, "pct": 25.0, "currency": "USD"}, "credits_err": None,
           "credits_at": "2026-12-24T14:05:00", "credits_next": 0.0, "credits_backoff": 600}
scenario = {"times": [now], "cols": COLS, "usage": (FIX / "usage.txt").read_text(), "claude": json.dumps(claude),
            "credits": json.dumps(credits), "fetched_at": now - 290_000_000}
out = subprocess.run([ROOT / "target/release/examples/snapshot"], input=json.dumps([scenario]), capture_output=True, text=True, check=True)
grid = screen(json.loads(out.stdout)[0], COLS)

rects, texts = [], []
for (r, c), (ch, style) in sorted(grid.items()):
    style, x, y = dict(style), PAD + c * CW, TOP + r * CH
    if "bg" in style:
        last = rects[-1] if rects else None
        if last and last[1] == y and last[3] == style["bg"] and abs(last[0] + last[2] - x) < 0.01:
            last[2] += CW
        else:
            rects.append([x, y, CW, style["bg"]])
    if ch != " ":
        key = (y, COLOURS.get(style.get("fg"), "#e6edf3"), "bold" in style, "dim" in style)
        # words are placed one by one, so a fallback font for a symbol can't shift the rest
        if texts and texts[-1][0] == key and abs(texts[-1][1] + len(texts[-1][2]) * CW - x) < 0.01 and ch.isascii() and texts[-1][2].isascii():
            texts[-1][2] += ch
        else:
            texts.append([key, x, ch])
width, height = PAD * 2 + COLS * CW, TOP + (max(r for r, _ in grid) + 2) * CH
svg = [f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width:.0f} {height:.0f}" width="{width:.0f}" role="img" aria-label="The dashboard, drawn from sample data">',
       f'<rect width="100%" height="100%" rx="10" fill="#0d1117"/>',
       *(f'<circle cx="{20 + i * 18}" cy="20" r="5.5" fill="{c}"/>' for i, c in enumerate(("#ff5f57", "#febc2e", "#28c840"))),
       '<g font-family="ui-monospace, SFMono-Regular, Menlo, Consolas, monospace" font-size="14">']
svg += [f'<rect x="{x:.1f}" y="{y}" width="{w + 0.3:.1f}" height="{CH - 1}" fill="{COLOURS[bg]}"/>' for x, y, w, bg in rects]
for (y, fill, bold, dim), x, text in texts:
    extra = (' font-weight="700"' if bold else "") + (' opacity="0.6"' if dim else "")
    length = f' textLength="{len(text) * CW:.1f}"' if len(text) > 1 else ""
    svg.append(f'<text x="{x:.1f}" y="{y + 14}" fill="{fill}"{extra}{length}>{escape(text)}</text>')
(ROOT / "docs/screenshot.svg").write_text("\n".join(svg + ["</g>", "</svg>"]) + "\n")
