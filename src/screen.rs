//! Remembers what is on screen and produces only the bytes needed to change it.

use std::fmt::Write;
use std::ops::Range;

use crate::input::Button;

/// Terminal columns a character takes. Covers what offers and labels can plausibly contain.
fn char_width(c: char) -> usize {
    match c as u32 {
        0x0300..=0x036F | 0x200B..=0x200F | 0xFE00..=0xFE0F => 0,
        0x1100..=0x115F
        | 0x2E80..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F680..=0x1F6FF
        | 0x1F900..=0x1FAFF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// (rows, columns used in the last row) once the terminal has wrapped the line. Skips SGR codes.
fn extent(line: &str, cols: usize) -> (usize, usize) {
    let (mut rows, mut col, mut chars) = (1, 0, line.chars());
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            chars.by_ref().find(|c| c.is_ascii_alphabetic());
            continue;
        }
        let w = char_width(c);
        if col + w > cols {
            rows += 1;
            col = 0;
        }
        col += w;
    }
    (rows, col)
}

/// One line of the dashboard: text with colours, and where the buttons in it are.
#[derive(Default)]
pub struct Line {
    pub text: String,
    /// The 1-based columns each button covers.
    buttons: Vec<(Range<usize>, Button)>,
}

impl From<String> for Line {
    fn from(text: String) -> Line {
        Line { text, buttons: Vec::new() }
    }
}

impl Line {
    pub fn text(mut self, text: &str) -> Line {
        self.text.push_str(text);
        self
    }

    /// Adds text that can be clicked.
    pub fn button(mut self, text: &str, button: Button) -> Line {
        let next_col = |line: &str| extent(line, usize::MAX).1 + 1;
        let start = next_col(&self.text);
        self.text.push_str(text);
        self.buttons.push((start..next_col(&self.text), button));
        self
    }
}

struct Drawn {
    line: Line,
    row: usize,
    rows: usize,
}

#[derive(Default)]
pub struct Screen {
    cols: usize,
    rows: usize,
    drawn: Vec<Drawn>,
}

impl Screen {
    /// Bytes that turn the current screen into `lines`; empty when nothing changed. Lines that
    /// don't fit the height are left out.
    pub fn update(&mut self, lines: Vec<Line>, cols: usize, rows: usize) -> String {
        let cols = cols.max(1);
        let mut out = String::new();
        if (cols, rows) != (self.cols, self.rows) {
            out.push_str("\x1b[2J");
            (self.cols, self.rows) = (cols, rows);
            self.drawn.clear();
        }
        let bottom = |drawn: &[Drawn]| drawn.last().map_or(1, |d| d.row + d.rows);
        let old_bottom = bottom(&self.drawn);
        let mut drawn: Vec<Drawn> = Vec::with_capacity(lines.len());
        for (i, line) in lines.into_iter().enumerate() {
            let row = bottom(&drawn);
            let (height, used) = extent(&line.text, cols);
            if row + height > rows + 1 {
                break;
            }
            if !self.drawn.get(i).is_some_and(|old| old.row == row && old.line.text == line.text) {
                let _ = write!(out, "\x1b[{row};1H{}", line.text);
                if used < cols {
                    out.push_str("\x1b[K"); // on a full row this would erase the last character
                }
            }
            drawn.push(Drawn { line, row, rows: height });
        }
        let end = bottom(&drawn);
        if end < old_bottom && end <= rows {
            let _ = write!(out, "\x1b[{end};1H\x1b[J");
        }
        self.drawn = drawn;
        out
    }

    /// The button drawn at a 1-based screen position.
    pub fn button_at(&self, row: usize, col: usize) -> Option<Button> {
        let drawn = self.drawn.iter().find(|d| (d.row..d.row + d.rows).contains(&row))?;
        let col = (row - drawn.row) * self.cols + col; // as if the line had not wrapped
        drawn.line.buttons.iter().find(|(cols, _)| cols.contains(&col)).map(|(_, button)| *button)
    }

    /// Forget what is drawn, so the next update repaints everything.
    pub fn invalidate(&mut self) {
        *self = Screen::default();
    }
}
