//! Edits of a function that the model wrote itself a moment ago, with an old text that is not in the file. A small
//! model still has another version in mind. If both texts are the whole function, it is clear what it wants: this
//! version in place of the one that is there.

use std::path::Path;

use super::nearly::indentation;
use crate::imports::pieces::{self, Piece};

/// The file with the new version. `before` is the file as it was before the last change of the model. It also
/// counts instead of `now` if that change broke the file.
pub fn replace(path: &Path, before: &str, now: &str, old: &str, new: &str) -> Option<String> {
    let old_pieces = pieces::of(path, old)?;
    let new_pieces = pieces::of(path, new)?;
    // The others only say where it is.
    let is_changed = |piece: &&Piece| {
        !new_pieces
            .iter()
            .any(|other| piece.is_same(old, other, new))
    };
    let mut changed = old_pieces.iter().filter(is_changed);
    let (Some(meant), None) = (changed.next(), changed.next()) else {
        return None;
    };
    let [name] = &meant.names[..] else {
        return None;
    };
    let next = only(&new_pieces, name)?;
    if around(meant, old) != around(next, new) {
        return None;
    }
    let (pieces, code, other) = match pieces::of(path, now) {
        Some(pieces) => (pieces, now, before),
        None => (pieces::of(path, before)?, before, now),
    };
    let there = only(&pieces, name)?;
    // Without a change of the model in it, it is not its own.
    if other.contains(there.code(code)) || knows_too_little(there.code(code), other, old) {
        return None;
    }
    if there.is_exported != next.is_exported {
        return None;
    }
    let own = there.code(code);
    let fitted = match (first_deep(own), first_deep(meant.code(old))) {
        (Some(line), Some(old)) => indentation::fitted(&[line], &[old], next.code(new)),
        _ => None,
    };
    let start = there.range().start;
    let new = fitted.unwrap_or_else(|| next.code(new).to_owned());
    Some([&code[..start], &*new, &code[start + own.len()..]].concat())
}

/// What stands before and behind it.
fn around<'a>(piece: &Piece, code: &'a str) -> (&'a str, &'a str) {
    let range = piece.range();
    (code[..range.start].trim(), code[range.end..].trim())
}

/// Whether a line of the function that the last change left alone is not in the old text. The new version would
/// take it out without the model knowing of it.
fn knows_too_little(own: &str, other: &str, old: &str) -> bool {
    let has = |code: &str, line: &str| code.lines().any(|other| other.trim() == line);
    let mut lines = own.lines().map(str::trim);
    lines.any(|line| !line.is_empty() && has(other, line) && !has(old, line))
}

fn only<'a>(pieces: &'a [Piece], name: &str) -> Option<&'a Piece> {
    let mut found = pieces
        .iter()
        .filter(|piece| piece.names.iter().any(|its_name| its_name == name));
    found
        .next()
        .filter(|piece| found.next().is_none() && piece.names.len() == 1)
}

/// The first line that is indented.
fn first_deep(code: &str) -> Option<&str> {
    let mut lines = code.lines();
    lines.find(|line| line.starts_with([' ', '\t']) && !line.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEFORE: &str =
        "// Prices\nexport function price(a) {\n  return a;\n}\n\nexport const b = 1;\n";
    const OLD: &str = "export function price(a) {\n\treturn a.toFixed(2);\n}";
    const NEW: &str = "export function price(a) {\n\treturn a + 2;\n}\n";

    fn result(now: &str, old: &str, new: &str) -> Option<String> {
        replace(Path::new("a.js"), BEFORE, now, old, new)
    }

    #[test]
    fn the_own_version_of_a_function_is_replaced() {
        let now = BEFORE.replace("return a;", "return a + 1;");
        let expected = BEFORE.replace("return a;", "return a + 2;");
        assert_eq!(result(&now, OLD, NEW).as_deref(), Some(&*expected));
        // What stands around it says where it is.
        let with_more = |code: &str| format!("// Prices\n{code}\n\nexport const b = 1;");
        let more = result(&now, &with_more(OLD), &with_more(NEW));
        assert_eq!(more.as_deref(), Some(&*expected));
        // The last change broke the file.
        let broken = BEFORE.replace("return a;", "return a + 'b'c';");
        assert_eq!(result(&broken, OLD, NEW).as_deref(), Some(&*expected));
    }

    #[test]
    fn what_is_not_clear_is_left_alone() {
        // The model did not change this function.
        assert_eq!(result(BEFORE, OLD, NEW), None);
        let now = BEFORE.replace("return a;", "return a + 1;");
        // The model leaves out a line that it does not know of.
        let longer = |code: &str| code.replace("{\n", "{\n  check(a);\n");
        let (was, now_longer) = (longer(BEFORE), longer(&now));
        let path = Path::new("a.js");
        assert_eq!(replace(path, &was, &now_longer, OLD, NEW), None);
        // Only a part of the function, another change beside it, or another function.
        assert_eq!(result(&now, "return a.toFixed(2);", "return a + 2;"), None);
        let more = format!("{NEW}\nimport c from 'c';");
        assert_eq!(result(&now, OLD, &more), None);
        let more = |code: &str, value: u8| format!("{code}\nexport const b = {value};");
        assert_eq!(result(&now, &more(OLD, 1), &more(NEW, 2)), None);
        assert_eq!(result(&now, OLD, &NEW.replace("price", "cost")), None);
        assert_eq!(
            result(&now, OLD, NEW.strip_prefix("export ").unwrap()),
            None
        );
    }
}
