//! Finds the lines that gave a part of a wanted result, and that the model took out. A small model writes a function
//! anew without the constant above it, and then believes that this is still there.

use std::path::{Path, PathBuf};

use super::Example;
use crate::imports::only_file_with;

/// More lines are a rewrite, and say little.
const MAX_LINES: usize = 4;
/// A longer line is mostly data.
const MAX_LINE: usize = 200;

/// The file with the function of the examples, as it was before the work began.
#[derive(Debug)]
pub struct Original {
    path: PathBuf,
    text: String,
}

impl Original {
    pub fn of(root: &Path, examples: &[Example]) -> Option<Self> {
        let path = only_file_with(root, &examples.first()?.name)?;
        let text = std::fs::read_to_string(&path).ok()?;
        Some(Original { path, text })
    }

    /// The part of the wanted text that the call no longer gives, and the lines that are gone with it.
    pub fn lost<'a>(&self, given: &str, wanted: &'a str) -> Option<(&'a str, String)> {
        // Without the file, other notes say more.
        let now = std::fs::read_to_string(&self.path).ok()?;
        let parts = wanted
            .split_whitespace()
            .map(|part| part.trim_matches(['"', '\'', '`']))
            .filter(|part| !part.is_empty() && !given.contains(part) && !now.contains(part));
        parts
            .into_iter()
            .find_map(|part| Some((part, self.lines_gone(&now, part)?)))
    }

    fn lines_gone(&self, now: &str, part: &str) -> Option<String> {
        let is_there = |line: &str| now.lines().any(|other| other.trim() == line.trim());
        let gone = || self.text.lines().filter(|line| !is_there(line));
        let names: Vec<&str> = gone()
            .filter(|line| line.contains(part))
            .filter_map(name_of_value)
            .collect();
        let lines: Vec<&str> = gone()
            .filter(|line| line.contains(part) || names.iter().any(|name| has_word(line, name)))
            .collect();
        let is_short = lines.len() <= MAX_LINES && lines.iter().all(|line| line.len() <= MAX_LINE);
        (!lines.is_empty() && is_short).then(|| lines.join("\n"))
    }
}

/// `currency` for `const currency = "€"`.
fn name_of_value(line: &str) -> Option<&str> {
    let (before, _) = line.split_once('=')?;
    // A type can stand behind the name.
    let before = before.split(':').next()?;
    let name = before.split_whitespace().next_back()?;
    name.chars().all(is_letter).then_some(name)
}

fn has_word(line: &str, word: &str) -> bool {
    line.split(|c| !is_letter(c)).any(|other| other == word)
}

fn is_letter(c: char) -> bool {
    c.is_alphanumeric() || "_$".contains(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::examples::in_request;

    const CODE: &str = "const currency = '€'\n\nexport function price(value) {\n  return value + ' ' + currency\n}\n";

    fn lost(now: &str) -> Option<String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.js");
        std::fs::write(&path, CODE).unwrap();
        let original = Original::of(dir.path(), &in_request("price(1) is '1 €'")).unwrap();
        std::fs::write(&path, now).unwrap();
        let (part, lines) = original.lost("'1'", "'1 €'")?;
        assert_eq!(part, "€");
        Some(lines)
    }

    #[test]
    fn the_lines_that_gave_a_lost_part_are_found() {
        let expected = "const currency = '€'\n  return value + ' ' + currency";
        let now = "export function price(value) {\n  return String(value)\n}\n";
        assert_eq!(lost(now).as_deref(), Some(expected));
    }

    #[test]
    fn what_is_still_there_is_not_lost() {
        assert_eq!(lost(CODE), None);
        assert_eq!(lost("export const price = (value) => '€'\n"), None);
    }
}
