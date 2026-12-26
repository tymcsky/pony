//! Edits of a function that the model wrote itself a moment ago, with an old text that is not in the file. A small
//! model still has another version in mind. If both texts are the whole function, it is clear what it wants: this
//! version in place of the one that is there.

use std::path::Path;

use super::nearly::indentation;
use crate::imports::pieces::{self, Piece};

/// The file with the new version. `before` is the file as it was before the last change of the model. It also
/// counts instead of `now` if that change broke the file.
pub fn replace(path: &Path, before: &str, now: &str, old: &str, new: &str) -> Option<String> {
    let old = old.trim();
    let [meant] = &pieces::of(path, old)?[..] else {
        return None;
    };
    // Something else beside the function would have to be found too.
    if meant.code(old) != old {
        return None;
    }
    let [name] = &meant.names[..] else {
        return None;
    };
    let new_pieces = pieces::of(path, new)?;
    let next = only(&new_pieces, name)?;
    let pieces_before = pieces::of(path, before)?;
    let was = only(&pieces_before, name).map(|piece| piece.code(before));
    if knows_too_little(was.unwrap_or_default(), now, old) {
        return None;
    }
    let pieces_now = pieces::of(path, now);
    let (code, there) = match &pieces_now {
        Some(pieces) => {
            let there = only(pieces, name)?;
            // Nobody but the person wrote this one.
            if was == Some(there.code(now)) {
                return None;
            }
            (now, there)
        }
        None => (before, only(&pieces_before, name)?),
    };
    if there.is_exported != next.is_exported {
        return None;
    }
    let own = there.code(code);
    let fitted = match (first_deep(own), first_deep(old)) {
        (Some(line), Some(old)) => indentation::fitted(&[line], &[old], new.trim()),
        _ => None,
    };
    let start = there.range().start;
    let new = fitted.unwrap_or_else(|| new.trim().to_owned());
    Some([&code[..start], &*new, &code[start + own.len()..]].concat())
}

/// Whether a line of the function that the last change left alone is not in the old text. The new version would
/// take it out without the model knowing of it.
fn knows_too_little(was: &str, now: &str, old: &str) -> bool {
    let has = |code: &str, line: &str| code.lines().any(|other| other.trim() == line);
    let mut lines = was.lines().map(str::trim);
    lines.any(|line| !line.is_empty() && has(now, line) && !has(old, line))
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
        // Only a part of the function, more than it, or another one.
        assert_eq!(result(&now, "return a.toFixed(2);", "return a + 2;"), None);
        let more = format!("import c from 'c';\n{OLD}");
        assert_eq!(result(&now, &more, NEW), None);
        assert_eq!(result(&now, OLD, &NEW.replace("price", "cost")), None);
        assert_eq!(
            result(&now, OLD, NEW.strip_prefix("export ").unwrap()),
            None
        );
    }
}
