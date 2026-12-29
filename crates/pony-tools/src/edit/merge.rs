//! Puts two changes of the same text together, line by line.

use std::ops::Range;

use similar::{DiffOp, TextDiff};

/// What becomes of some lines of the text that both changes began with.
struct Hunk<'a> {
    old: Range<usize>,
    new: &'a [&'a str],
}

/// Both changes in one text. Where they change the same lines, the second one counts, and the result says so.
pub struct Merged {
    pub text: String,
    pub has_conflict: bool,
}

pub fn merge(base: &str, first: &str, second: &str) -> Merged {
    let lines = |text| str::split_inclusive(text, '\n').collect::<Vec<_>>();
    let (base, first, second) = (lines(base), lines(first), lines(second));
    let first = hunks(&base, &first);
    let second = hunks(&base, &second);
    let (mut text, mut has_conflict) = (String::new(), false);
    let (mut at, mut a, mut b) = (0, 0, 0);
    loop {
        let starts = [first.get(a), second.get(b)];
        let Some(start) = starts.iter().flatten().map(|hunk| hunk.old.start).min() else {
            break;
        };
        text.extend(base[at..start].iter().copied());
        // All hunks that touch each other belong together.
        let (mut end, from) = (start, (a, b));
        loop {
            let next = |hunks: &[Hunk], i: usize| {
                hunks
                    .get(i)
                    .filter(|h| h.old.start <= end)
                    .map(|h| h.old.end)
            };
            if let Some(to) = next(&first, a) {
                (end, a) = (end.max(to), a + 1);
            } else if let Some(to) = next(&second, b) {
                (end, b) = (end.max(to), b + 1);
            } else {
                break;
            }
        }
        let (of_first, of_second) = (&first[from.0..a], &second[from.1..b]);
        let only_first = of_second.is_empty();
        has_conflict |= !only_first && !of_first.is_empty();
        apply(
            &base,
            start..end,
            if only_first { of_first } else { of_second },
            &mut text,
        );
        at = end;
    }
    text.extend(base[at..].iter().copied());
    Merged { text, has_conflict }
}

fn hunks<'a>(base: &[&str], changed: &'a [&'a str]) -> Vec<Hunk<'a>> {
    let diff = TextDiff::from_slices(base, changed);
    let ops = diff.ops().iter();
    ops.filter(|op| !matches!(op, DiffOp::Equal { .. }))
        .map(|op| Hunk {
            old: op.old_range(),
            new: &changed[op.new_range()],
        })
        .collect()
}

/// Writes a part of the text with these changes in it.
fn apply(base: &[&str], part: Range<usize>, hunks: &[Hunk], text: &mut String) {
    let mut at = part.start;
    for hunk in hunks {
        text.extend(base[at..hunk.old.start].iter().copied());
        text.extend(hunk.new.iter().copied());
        at = hunk.old.end;
    }
    text.extend(base[at..part.end].iter().copied());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_in_different_places_are_both_kept() {
        let base = "a\nb\nc\nd\ne\n";
        let merged = merge(base, "A\nb\nc\nd\ne\nf\n", "a\nb\nc\nD1\nD2\ne\n");
        assert_eq!(merged.text, "A\nb\nc\nD1\nD2\ne\nf\n");
        assert!(!merged.has_conflict);
        assert_eq!(merge(base, base, "x\n").text, "x\n");
        assert_eq!(merge(base, "x\n", base).text, "x\n");
    }

    #[test]
    fn the_second_change_wins_in_the_same_place() {
        let merged = merge("a\nb\nc\n", "a\nB\nc\n", "a\nb\nb2\nc\n");
        assert_eq!(merged.text, "a\nb\nb2\nc\n");
        assert!(merged.has_conflict);
        let merged = merge("a\nb\nc\nd\n", "a\nB\nC\nd\n", "a\nb\nX\nd\n");
        assert_eq!(merged.text, "a\nb\nX\nd\n");
        assert!(merged.has_conflict);
    }
}
