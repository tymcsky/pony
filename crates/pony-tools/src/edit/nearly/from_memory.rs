//! Edits whose old text has a line or two that the file words differently. Small models write a long old text
//! from memory. If there is only one place that it can mean, and the edit leaves those lines alone, they stay as
//! the file has them and the rest is changed. Other quotes than in the file are no other words.

use similar::{DiffOp, TextDiff};

use super::{indentation, likeness};

/// How many lines have to be right for each one that is not.
const RIGHT_FOR_WRONG: usize = 4;
/// Shorter lines, such as `}`, say nothing about the place.
const MIN_LINE: usize = 4;

pub fn replace(text: &str, old: &str, new: &str) -> Option<String> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let wanted: Vec<&str> = old.split_inclusive('\n').collect();
    if wanted.is_empty() {
        return None;
    }
    let mut places = lines
        .windows(wanted.len())
        .enumerate()
        .filter(|(_, place)| is_meant(place, &wanted));
    let (Some((start, found)), None) = (places.next(), places.next()) else {
        return None;
    };
    let mut found = found.to_vec();
    let last = found.last_mut()?;
    let (inside, line_end) = match old.ends_with('\n') {
        true => (*last, ""),
        false => last.split_at(last.trim_end_matches(['\r', '\n']).len()),
    };
    *last = inside;
    let changed = changed(&found, &wanted, old, new)?;
    let (before, after) = (&lines[..start], &lines[start + wanted.len()..]);
    Some([&before.concat(), &*changed, line_end, &after.concat()].concat())
}

/// Whether the old text can only be about these lines: both ends are right, and so is nearly all between them.
fn is_meant(place: &[&str], wanted: &[&str]) -> bool {
    let is_same = |at: usize| is_same(place[at], wanted[at]);
    if !is_same(0) || !is_same(wanted.len() - 1) {
        return false;
    }
    let (mut right, mut wrong) = (0, 0);
    for (at, line) in wanted.iter().enumerate() {
        match is_same(at) {
            true => right += usize::from(line.trim().len() >= MIN_LINE),
            false if likeness(place[at], line) == 0 => return false,
            false => wrong += 1,
        }
    }
    right > 0 && right >= wrong * RIGHT_FOR_WRONG
}

fn is_same(line: &str, other: &str) -> bool {
    let signs = |line: &'_ str| -> String { line.trim().replace('\'', "\"") };
    signs(line) == signs(other)
}

/// The lines of the file with the change in them. `None` if it is about one that the model has wrong.
fn changed(found: &[&str], wanted: &[&str], old: &str, new: &str) -> Option<String> {
    let old = indentation::fitted(found, wanted, old)?;
    let new = indentation::fitted(found, wanted, new)?;
    let old: Vec<&str> = old.split_inclusive('\n').collect();
    let new: Vec<&str> = new.split_inclusive('\n').collect();
    let mut changed = String::new();
    for op in TextDiff::from_slices(&old, &new).ops() {
        let place = op.old_range();
        if let DiffOp::Equal { .. } = op {
            changed.extend(found[place].iter().copied());
            continue;
        }
        let mut pairs = found[place.clone()].iter().zip(&old[place]);
        if pairs.any(|(line, old)| !is_same(line, old)) {
            return None;
        }
        changed.extend(new[op.new_range()].iter().copied());
    }
    Some(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "\
test(\"a\", () => {
  // We only ensure that the function runs without an error.
  const title = \"a\" repeated 100;
  const result = slug(title);
  equal(result.length, 40);
  // Nothing else matters here.
});

test(\"b\", () => {});
";
    const OLD: &str = "\
test(\"a\", () => {
  // We only check that the function runs without an error.
  const title = \"a\" repeated 100;
  const result = slug(title);
  equal(result.length, 40);
  // Nothing else matters here.
});";

    #[test]
    fn a_line_that_the_edit_leaves_alone_stays_as_it_is() {
        let new = OLD
            .replace("\"a\" repeated 100", "\"a\".repeat(100)")
            .replace("  // Nothing else matters here.\n", "");
        let expected = FILE
            .replace("\"a\" repeated 100", "\"a\".repeat(100)")
            .replace("  // Nothing else matters here.\n", "");
        assert_eq!(replace(FILE, OLD, &new).as_deref(), Some(&*expected));

        // With another indentation too, and with Windows line ends.
        let tabs = |text: &str| text.replace("\n  ", "\n\t ");
        let changed = replace(FILE, &tabs(OLD), &tabs(&new));
        assert_eq!(changed.as_deref(), Some(&*expected));
        let windows = |text: &str| text.replace('\n', "\r\n");
        let changed = replace(&windows(FILE), &windows(OLD), &windows(&new));
        assert_eq!(changed, Some(windows(&expected)));
    }

    #[test]
    fn other_quotes_are_no_other_words() {
        let file = "import { a } from './a.js';\n\nsay('it');\nsay('that');\n";
        let old = "import { a } from \"./a.js\";\n\nsay(\"it\");";
        let new = "import { a, b } from \"./a.js\";\n\nsay(\"it\");";
        let expected = "import { a, b } from \"./a.js\";\n\nsay('it');\nsay('that');\n";
        assert_eq!(replace(file, old, new).as_deref(), Some(expected));
        assert_eq!(
            replace("say('it');\nsay(\"it\");\n", "say(`it`);", "b();"),
            None
        );
        assert_eq!(
            replace("say('it');\nsay('it');\n", "say(\"it\");", "b();"),
            None
        );
    }

    #[test]
    fn a_line_that_the_edit_changes_has_to_be_right() {
        let new = OLD.replace("runs without an error", "works");
        assert_eq!(replace(FILE, OLD, &new), None);
        assert_eq!(replace(FILE, OLD, ""), None);
    }

    #[test]
    fn the_place_has_to_be_clear() {
        let new = OLD.replace("40", "41");
        assert!(replace(FILE, OLD, &new).is_some());
        assert_eq!(replace(&FILE.repeat(2), OLD, &new), None);
        // Too much of it is wrong.
        let other = OLD.replace("slug(title)", "other(title, 1)");
        assert_eq!(replace(FILE, &other, &new), None);
        assert_eq!(replace("a\n", "", "b"), None);
    }
}
