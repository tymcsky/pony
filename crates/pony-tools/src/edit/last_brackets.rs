//! Closes what is still open at the end of a file. Small models often leave out the last `});` of a long file.

use std::path::Path;

use crate::{
    imports::Correction,
    syntax::{self, brackets::Open},
};

/// With more of them, much of the file is missing.
const MAX_OPEN: usize = 8;

/// The content with the brackets that are missing at its end. `None` if there is no new syntax error, or if they
/// are missing somewhere else.
pub fn correct(path: &Path, before: Option<&[u8]>, after: &[u8]) -> Option<Correction> {
    syntax::new_errors(path, before, after)?;
    let text = std::str::from_utf8(after).ok()?;
    let brackets = syntax::brackets(path, text)?;
    let open = brackets.open;
    if brackets.wrong.is_some() || open.is_empty() || open.len() > MAX_OPEN {
        return None;
    }
    if !open.iter().all(|open| goes_to_the_end(text, open.at)) {
        return None;
    }
    let line_end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let closing = closing(text, &open, line_end);
    let errors = syntax::count_errors(path, text)?;
    // Where statements end with it, so does this one.
    let sign = match text.contains(";\n") || text.contains(";\r\n") {
        true if closing.ends_with(')') => ";",
        _ => "",
    };
    let content = format!("{}{line_end}{closing}{sign}{line_end}", text.trim_end());
    let is_better = syntax::count_errors(path, &content)? < errors
        && syntax::brackets(path, &content)?.open.is_empty();
    is_better.then(|| Correction {
        content: content.into_bytes(),
        note: format!(
            "[The file ended before all brackets were closed, so this was added at its end: {}{sign} If more was \
             to come there, add it. Otherwise leave it like this, and go on.]\n",
            closing.split_whitespace().collect::<Vec<_>>().join(" ")
        ),
    })
}

/// Whether all lines below belong to what this bracket opens, by their indentation. If not, the bracket is missing
/// further up.
fn goes_to_the_end(text: &str, at: usize) -> bool {
    let start = text[..at].rfind('\n').map_or(0, |end| end + 1);
    let own = indentation(&text[start..]).len();
    let mut below = text[start..].lines().skip(1);
    below.all(|line| line.trim().is_empty() || indentation(line).len() > own)
}

/// The brackets for the end. Those that were opened in one line are closed in one.
fn closing(text: &str, open: &[Open], line_end: &str) -> String {
    let mut lines: Vec<(usize, String)> = Vec::new();
    for bracket in open.iter().rev() {
        let start = text[..bracket.at].rfind('\n').map_or(0, |end| end + 1);
        match lines.last_mut().filter(|(line, _)| *line == start) {
            Some((_, signs)) => signs.push(bracket.closing()),
            None => {
                let signs = format!("{}{}", indentation(&text[start..]), bracket.closing());
                lines.push((start, signs));
            }
        }
    }
    let lines: Vec<String> = lines.into_iter().map(|(_, signs)| signs).collect();
    lines.join(line_end)
}

fn indentation(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn corrected(name: &str, code: &str) -> Option<String> {
        let correction = correct(Path::new(name), None, code.as_bytes())?;
        Some(String::from_utf8(correction.content).unwrap())
    }

    #[test]
    fn what_is_open_at_the_end_is_closed() {
        for (name, code, end) in [
            (
                "a.js",
                "describe('a', () => {\n  it('b {', () => {\n    f(1);\n  });\n\n  it('c', () => {})\n",
                "});\n",
            ),
            (
                "a.ts",
                "export class A {\r\n  b(): void {\r\n    c();\r\n",
                "  }\r\n}\r\n",
            ),
            ("a.rs", "fn a() {\n    b();\n", "}\n"),
            ("a.py", "a = [\n    1,\n    2,\n", "]\n"),
            ("a.json", "{\n  \"a\": [\n    1\n  ]\n", "}\n"),
        ] {
            let expected = format!("{code}{end}");
            assert_eq!(corrected(name, code), Some(expected), "{code}");
        }
    }

    #[test]
    fn a_bracket_that_is_missing_further_up_is_left_to_the_model() {
        for (name, code) in [
            // The first test is not closed.
            (
                "a.js",
                "it('a', () => {\n  f(1);\n\nit('b', () => {\n  f(2);\n});\n",
            ),
            ("a.js", "f(1));\n"),
            ("a.js", "let a = 1;\n"),
            ("a.txt", "f(\n"),
        ] {
            assert_eq!(corrected(name, code), None, "{code}");
        }
    }
}
