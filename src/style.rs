//! The colours in use, and what the less obvious ones are for.

use std::fmt::{self, Display};

/// Terminal codes that switch a style on. Displays as those codes.
#[derive(Clone, Copy, PartialEq)]
pub struct Style(&'static str);

/// Switches every style off.
pub const RESET: Style = Style("\x1b[0m");

pub const BOLD: Style = Style("\x1b[1m");
pub const DIM: Style = Style("\x1b[2m");
pub const RED: Style = Style("\x1b[31m");
pub const GREEN: Style = Style("\x1b[32m");
pub const YELLOW: Style = Style("\x1b[33m");
pub const BLUE: Style = Style("\x1b[34m");
/// The reset question and offers: bold yellow.
pub const NOTICE: Style = Style("\x1b[33m\x1b[1m");

// bold white, dim, and bold black on yellow
pub const BUTTON: Style = Style("\x1b[48;5;238m\x1b[97m\x1b[1m");
pub const BUTTON_BUSY: Style = Style("\x1b[48;5;238m\x1b[2m");
pub const BUTTON_YES: Style = Style("\x1b[43m\x1b[30m\x1b[1m");

// background colours that fill a bar, and the mark in it
pub const BAR_GREEN: Style = Style("\x1b[42m");
pub const BAR_YELLOW: Style = Style("\x1b[43m");
pub const BAR_RED: Style = Style("\x1b[41m");
pub const BAR_EMPTY: Style = Style("\x1b[48;5;238m");
pub const BAR_MARK: Style = Style("\x1b[97m\x1b[1m");

impl Style {
    /// `text` in this style, and plain after it.
    pub fn paint(self, text: impl Display) -> String {
        format!("{self}{text}{RESET}")
    }
}

impl Display for Style {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.0)
    }
}
