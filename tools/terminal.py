"""Turns the escape codes the dashboard writes into a grid of styled cells."""
import re


def screen(data, cols, rows=200):
    """A small terminal: enough of one for what the two programs send."""
    grid, r, c, sgr, i = {}, 0, 0, {}, 0
    for m in re.finditer(r"\x1b\[([\d;?]*)([A-Za-z])|\n|[^\x1b\n]", data):
        params, cmd = m.group(1), m.group(2)
        if m.group(0) == "\n":
            r, c = r + 1, 0
        elif cmd == "H":
            p = (params or "1;1").split(";"); r, c = int(p[0]) - 1, int(p[1]) - 1
        elif cmd == "K":  # with a wrap pending, the cursor is still on the last column
            grid = {k: v for k, v in grid.items() if not (k[0] == r and k[1] >= min(c, cols - 1))}
        elif cmd == "J":
            keep = (lambda k: False) if params == "2" else (lambda k: k[0] < r or (k[0] == r and k[1] < c))
            grid = {k: v for k, v in grid.items() if keep(k)}
        elif cmd == "m":
            p = params
            if p == "0": sgr = {}
            elif p == "1": sgr = {**sgr, "bold": 1}
            elif p == "2": sgr = {**sgr, "dim": 1}
            elif p.startswith("4"): sgr = {**sgr, "bg": p}
            else: sgr = {**sgr, "fg": p}
        elif cmd:
            raise SystemExit(f"unexpected escape {m.group(0)!r}")
        else:
            if c >= cols: r, c = r + 1, 0
            ch = m.group(0)
            style = {"bg": sgr["bg"]} if ch == " " and "bg" in sgr else {} if ch == " " else sgr
            if ch != " " or style: grid[r, c] = (ch, tuple(sorted(style.items())))
            else: grid.pop((r, c), None)
            c += 1
    return grid
