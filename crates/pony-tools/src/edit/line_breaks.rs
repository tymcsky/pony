//! Writes `\n` for a line break that stands in the middle of a quoted text or a pattern. Models mix up the two when they write
//! code inside of a call, where `\n` has a meaning of its own, and most languages do not allow it.

use std::path::Path;

use crate::{
    imports::{Correction, is_script},
    syntax,
};

/// Over how many lines a quoted text may go on.
const MAX_LINES: usize = 6;
/// How many of them are corrected in one file.
const MAX_TEXTS: usize = 20;

/// The content with such line breaks written as `\n`. `None` if the file has no new syntax error, or none that
/// goes away with this.
pub fn correct(path: &Path, before: Option<&[u8]>, after: &[u8]) -> Option<Correction> {
    syntax::new_errors(path, before, after)?;
    let mut text = std::str::from_utf8(after).ok()?.to_owned();
    let mut errors = syntax::count_errors(path, &text)?;
    let has_patterns = is_script(path);
    let mut corrected = Vec::new();
    let mut at = 0;
    while at < text.lines().count() && corrected.len() < MAX_TEXTS {
        if let Some(joined) = joined(&text, at, has_patterns) {
            let fewer = syntax::count_errors(path, &joined)?;
            if fewer < errors {
                (text, errors) = (joined, fewer);
                corrected.push((at + 1).to_string());
            }
        }
        at += 1;
    }
    (!corrected.is_empty()).then(|| Correction {
        content: text.into_bytes(),
        note: format!(
            "[A text in quotes or a pattern cannot go on in the next line, so the line break in it was written as \\n for \
             you, in line {}. Leave it like this, and go on.]\n",
            corrected.join(" and ")
        ),
    })
}

/// The text with this line and the next ones as one, if its last quotes only end there.
fn joined(text: &str, at: usize, has_patterns: bool) -> Option<String> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut whole = without_end(lines[at]).to_owned();
    if !is_open(&whole, has_patterns) {
        return None;
    }
    for last in at + 1..lines.len().min(at + MAX_LINES) {
        whole.push_str("\\n");
        whole.push_str(without_end(lines[last]));
        if !is_open(&whole, has_patterns) {
            let line_end = &lines[last][without_end(lines[last]).len()..];
            return Some(
                [
                    &lines[..at].concat(),
                    &*whole,
                    line_end,
                    &lines[last + 1..].concat(),
                ]
                .concat(),
            );
        }
    }
    None
}

fn without_end(line: &str) -> &str {
    line.trim_end_matches(['\r', '\n'])
}

/// Whether the line ends in the middle of a quoted text or a pattern such as `/a/g`. A comment can have a sign that
/// looks like the start of one.
fn is_open(line: &str, has_patterns: bool) -> bool {
    let mut open = None;
    let mut last = ' ';
    // Behind these a slash does not divide.
    let mut can_be_pattern = has_patterns;
    let mut signs = line.chars().peekable();
    while let Some(sign) = signs.next() {
        let is_comment = sign == '#' && last.is_whitespace() || (last, sign) == ('/', '/');
        if open.is_none() && is_comment {
            return false;
        }
        last = sign;
        match (sign, open) {
            ('\\', Some(_)) => {
                signs.next();
            }
            ('"' | '\'', None) => open = Some(sign),
            ('/', None) if can_be_pattern && !matches!(signs.peek(), Some('/' | '*')) => {
                open = Some(sign);
            }
            (_, Some(quote)) if sign == quote => open = None,
            _ => {}
        }
        if !sign.is_whitespace() {
            can_be_pattern = has_patterns && "(=,:[!&|?{};".contains(sign);
        }
    }
    open.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn corrected(name: &str, code: &str) -> Option<String> {
        let correction = correct(Path::new(name), None, code.as_bytes())?;
        Some(String::from_utf8(correction.content).unwrap())
    }

    #[test]
    fn a_line_break_in_quotes_is_written_as_a_sign() {
        for (name, code, expected) in [
            (
                "a.js",
                "// It's a test.\nf(\"Hello!\n World\");\ng('a\n\nb', \"it's\");\n",
                "// It's a test.\nf(\"Hello!\\n World\");\ng('a\\n\\nb', \"it's\");\n",
            ),
            (
                "a.py",
                "print(\"a\r\n\")\r\nb = 1\r\n",
                "print(\"a\\n\")\r\nb = 1\r\n",
            ),
            (
                "a.js",
                "const b = 6 / 2; // a / b\nf(b.replace(/\n/g, ' ')); /* c\n*/\n",
                "const b = 6 / 2; // a / b\nf(b.replace(/\\n/g, ' ')); /* c\n*/\n",
            ),
            ("a.json", "{\"a\": \"b\nc\"}", "{\"a\": \"b\\nc\"}"),
            // Another mistake is left for the model.
            (
                "a.js",
                "import a from 'a' from 'b';\nf(\"x\ny\");\n",
                "import a from 'a' from 'b';\nf(\"x\\ny\");\n",
            ),
        ] {
            assert_eq!(corrected(name, code).as_deref(), Some(expected), "{code}");
        }
    }

    #[test]
    fn what_is_right_or_wrong_in_another_way_stays() {
        for (name, code) in [
            ("a.js", "f(`a\nb`);\n"),
            ("a.py", "\"\"\"It's\n\"fine\".\n\"\"\"\n"),
            ("a.js", "f(\"a);\ng(1);\n"),
            ("a.js", "// don't\nf(;\n// it's\n"),
            ("a.rs", "const A: &str = \"a\nb\";\n"),
        ] {
            assert_eq!(corrected(name, code), None, "{code}");
        }
    }
}
