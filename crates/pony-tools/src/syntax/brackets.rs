//! Finds brackets that are never closed, or that close nothing. The parser gives up on the whole file then, and
//! names its first line as the place of the mistake, which leads nowhere.

use tree_sitter::Node;

use super::line_at;

/// A bracket that is still open at the end.
pub struct Open {
    sign: char,
    pub at: usize,
}

impl Open {
    pub fn closing(&self) -> char {
        match self.sign {
            '(' => ')',
            '[' => ']',
            _ => '}',
        }
    }
}

pub struct Brackets {
    /// The outer ones come first.
    pub open: Vec<Open>,
    /// The first one that closes nothing, or not what was opened last.
    pub wrong: Option<(char, usize)>,
    /// The first one that seems to have been closed by a bracket that was meant for one further out, because
    /// that is indented less.
    taken: Option<Open>,
}

impl Brackets {
    /// Looks at the signs that the parser took for brackets, so those in texts and comments do not count.
    pub fn below(root: Node, text: &str) -> Self {
        let mut brackets = Self {
            open: Vec::new(),
            wrong: None,
            taken: None,
        };
        let mut cursor = root.walk();
        loop {
            if cursor.goto_first_child() {
                continue;
            }
            let node = cursor.node();
            if !brackets.add(text, &text[node.byte_range()], node.start_byte()) {
                return brackets;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return brackets;
                }
            }
        }
    }

    /// Returns whether the brackets are right so far.
    fn add(&mut self, text: &str, sign: &str, at: usize) -> bool {
        match sign {
            // The second one begins a value inside of a text.
            "(" | "[" | "{" | "${" => {
                let sign = sign.chars().next_back().unwrap_or('{');
                self.open.push(Open { sign, at });
            }
            ")" | "]" | "}" => {
                let sign = sign.chars().next().unwrap_or('}');
                if self.open.last().is_none_or(|open| open.closing() != sign) {
                    self.wrong = Some((sign, at));
                    return false;
                }
                let open = self.open.pop();
                if self.taken.is_none() {
                    self.taken = open.filter(|open| is_further_out(text, at, open.at));
                }
            }
            _ => {}
        }
        true
    }

    /// What is wrong, in words. `None` if all of them are closed.
    pub fn described(&self, text: &str) -> Option<String> {
        let last = match self.wrong {
            None if !self.open.is_empty() => self.taken.as_ref().or(self.open.last()),
            _ => self.open.last(),
        };
        let opened = |open: &Open| {
            let (number, line) = line_at(text, open.at);
            format!("the \"{}\" in line {number}: {line}", open.sign)
        };
        let Some((sign, at)) = self.wrong else {
            return last.map(|open| format!("Nothing closes {}", opened(open)));
        };
        let (number, line) = line_at(text, at);
        let found = format!("line {number}: \"{sign}\"");
        Some(match last {
            Some(open) => format!(
                "{found} comes where \"{}\" is needed: {line}\nIt has to close {}",
                open.closing(),
                opened(open)
            ),
            None => format!("{found} closes nothing, because all is closed before it: {line}"),
        })
    }
}

/// Whether a line begins with this bracket and is indented less than the line that opened it.
fn is_further_out(text: &str, closing: usize, opening: usize) -> bool {
    let before = |at: usize| &text[text[..at].rfind('\n').map_or(0, |end| end + 1)..at];
    let own = before(closing);
    let opened = before(opening);
    let indentation = opened.len() - opened.trim_start().len();
    own.trim().is_empty() && own.len() < indentation
}
