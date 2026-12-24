//! Word wrapping with the same break points as Python's `textwrap.wrap`, including after hyphens.

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}
fn letter(c: char) -> bool {
    word(c) && !c.is_numeric()
}
fn word_punct(c: char) -> bool {
    word(c) || "!\"'&.,?".contains(c)
}

/// Splits into unbreakable pieces: spaces, words, hyphenated word parts and dashes.
fn chunks(text: &[char]) -> Vec<&[char]> {
    let at = |i: usize| text.get(i).copied();
    let is = |i: Option<usize>, f: fn(char) -> bool| i.and_then(at).is_some_and(f);
    let dash_run = |i: usize| text[i..].iter().take_while(|c| **c == '-').count();
    // a dash of 2+ hyphens between words
    let em_dash = |i: usize| {
        let n = if i < text.len() { dash_run(i) } else { 0 };
        (n >= 2 && is(i.checked_sub(1), word_punct) && is(Some(i + n), word)).then_some(n)
    };
    let hyphen_break = |i: usize| {
        let (b1, b2, b3) = (i.checked_sub(1), i.checked_sub(2), i.checked_sub(3));
        let before = (is(b1, letter) && is(b2, letter))
            || (is(b1, word_punct) && is(b2, |c| c == '-') && is(b3, letter));
        let second = if at(i + 2) == Some('-') { i + 3 } else { i + 2 };
        at(i) == Some('-') && before && is(Some(i + 1), letter) && is(Some(second), letter)
    };

    let mut out = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let end = if text[start] == ' ' {
            start + text[start..].iter().take_while(|c| **c == ' ').count()
        } else if let Some(n) = em_dash(start) {
            start + n
        } else {
            let mut i = start + 1;
            loop {
                if hyphen_break(i) {
                    break i + 1;
                }
                if i >= text.len() || text[i] == ' ' || em_dash(i).is_some() {
                    break i;
                }
                i += 1;
            }
        };
        out.push(&text[start..end]);
        start = end;
    }
    out
}

/// `text` must already have single spaces and no line breaks.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut queue: std::collections::VecDeque<&[char]> = chunks(&chars).into();
    let mut lines: Vec<String> = Vec::new();
    while !queue.is_empty() {
        if !lines.is_empty() && queue[0][0] == ' ' {
            queue.pop_front();
        }
        let mut line: Vec<char> = Vec::new();
        while let Some(c) = queue.front().filter(|c| line.len() + c.len() <= width) {
            line.extend_from_slice(c);
            queue.pop_front();
        }
        if let Some(long) = queue.front().copied().filter(|c| c.len() > width) {
            // a word longer than a whole line: cut it, after a hyphen if there is one
            let room = width - line.len();
            let hyphen = long[..room].iter().rposition(|c| *c == '-');
            let cut = hyphen.filter(|h| long[..*h].iter().any(|c| *c != '-')).map_or(room, |h| h + 1);
            line.extend_from_slice(&long[..cut]);
            queue[0] = &long[cut..];
        }
        while line.last() == Some(&' ') {
            line.pop();
        }
        if !line.is_empty() {
            lines.push(line.into_iter().collect());
        }
    }
    lines
}
