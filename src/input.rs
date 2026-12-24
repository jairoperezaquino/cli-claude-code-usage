//! Keys and mouse clicks from one read of the terminal.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Refresh,
    Reset,
    Yes,
    No,
}

#[derive(Debug, Default, PartialEq)]
pub struct Input {
    pub clicks: Vec<Button>,
    /// Set only when the read held exactly one character, so pasted text never counts as an answer.
    pub key: Option<char>,
}

impl Input {
    pub fn clicked(&self, button: Button) -> bool {
        self.clicks.contains(&button)
    }

    /// `hit` maps a 1-based (row, column) to the button drawn there.
    pub fn parse(bytes: &[u8], hit: impl Fn(usize, usize) -> Option<Button>) -> Input {
        let text = String::from_utf8_lossy(bytes);
        let mut chars = text.chars();
        let key = chars.next().filter(|_| chars.next().is_none());
        let clicks = left_clicks(&text).into_iter().filter_map(|(row, col)| hit(row, col)).collect();
        Input { clicks, key }
    }
}

/// Whether the read ended inside a mouse report, "ESC [ < 0 ; column ; row M", whose rest is still on
/// its way. A lone ESC may be the key or the start of one.
pub fn cut_short(bytes: &[u8]) -> bool {
    let Some(start) = bytes.iter().rposition(|b| *b == b'\x1b') else {
        return false;
    };
    match &bytes[start + 1..] {
        [] | [b'['] => true,
        [b'[', b'<', rest @ ..] => rest.len() < 16 && rest.iter().all(|b| b.is_ascii_digit() || *b == b';'),
        _ => false,
    }
}

/// Left button presses in SGR encoding, "ESC [ < 0 ; column ; row M", as (row, column).
fn left_clicks(text: &str) -> Vec<(usize, usize)> {
    let report = |part: &str| {
        let (col, rest) = part.split_once(';')?;
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let pressed = rest[digits..].starts_with('M');
        pressed.then_some((rest[..digits].parse().ok()?, col.parse().ok()?))
    };
    text.split("\x1b[<0;").skip(1).filter_map(report).collect()
}
