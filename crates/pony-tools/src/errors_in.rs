//! Finds what looks like an error in the middle of a long output. A build or a test run prints its failures
//! where they happen, and the start and the end of the output often show none of them.

use std::ops::Range;

use crate::clip;

/// What stands in the line of an error, in small letters. A name such as `error.rs` is not one.
const SIGNS: [&str; 19] = [
    "error:",
    "error[",
    "error ",
    "errors ",
    "exception",
    "traceback",
    "panicked at",
    "failed",
    "failure",
    "fail ",
    "fail:",
    "not ok ",
    "fatal",
    "cannot find",
    "undefined reference",
    "assertion",
    "✗",
    "✖",
    "✕",
];
/// What says that all is well, although a sign is in the line.
const HARMLESS: [&str; 11] = [
    " 0 fail",
    " 0 error",
    "no error",
    "without error",
    "errors: 0",
    "error: 0",
    "failed: 0",
    "failures: 0",
    "failed=0",
    "fail 0",
    "... ok",
];
/// How such a line begins if it is about a test that passed and has a sign in its name.
const PASSED: [&str; 5] = ["ok ", "pass", "✓", "✔", "√"];
/// How many lines behind the first one say what is wrong.
const LINES_AFTER: usize = 5;
const LINE_BYTES: usize = 300;

/// The lines in this part of a text that look like errors, with a few lines behind each and the numbers
/// that they have in the whole text. The first ones, as many as there is room for.
pub fn errors_in(text: &str, part: Range<usize>, max: usize) -> Option<String> {
    let mut found = String::new();
    let (mut start, mut shown_to, mut left) = (0, 0, 0);
    let mut lines = Vec::new();
    for line in text.split_inclusive('\n') {
        lines.push((start, line.trim_end()));
        start += line.len();
    }
    for (index, (start, line)) in lines.iter().enumerate() {
        if !part.contains(start) || index < shown_to || !is_error(line) {
            continue;
        }
        let end = (index + 1 + LINES_AFTER).min(lines.len());
        let place: String = (index..end)
            .map(|i| format!("{}\t{}\n", i + 1, clip(lines[i].1, LINE_BYTES)))
            .collect();
        // The first one is often the reason for the others, so none of them takes its place.
        if left > 0 || found.len() + place.len() > max {
            left += 1;
            continue;
        }
        if shown_to > 0 && shown_to < index {
            found.push_str("...\n");
        }
        found.push_str(&place);
        shown_to = end;
    }
    if found.is_empty() {
        return None;
    }
    if left > 0 {
        found.push_str(&format!("[{left} more lines look like errors]\n"));
    }
    Some(found)
}

fn is_error(line: &str) -> bool {
    let line = format!("{} ", line.trim().to_lowercase());
    SIGNS.iter().any(|sign| line.contains(sign))
        && !HARMLESS.iter().any(|sign| line.contains(sign))
        && !PASSED.iter().any(|sign| line.starts_with(sign))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_errors_are_told_from_others() {
        for line in [
            "error[E0432]: unresolved import",
            "not ok 3 - reads durations",
            "test a::b ... FAILED",
            "thread 'a' panicked at src/a.rs:3:5:",
            "ValueError: bad",
            "FAIL src/a.test.js",
        ] {
            assert!(is_error(line), "{line}");
        }
        for line in [
            "test error_is_shown ... ok",
            "ok 4 - throws an error for no input",
            "✔ failed logins are counted (2ms)",
            "Compiling error.rs",
            "120 passed, 0 failed",
            "# fail 0",
        ] {
            assert!(!is_error(line), "{line}");
        }
    }

    #[test]
    fn the_first_errors_are_shown_with_their_lines() {
        let mut lines = vec!["fine"; 100];
        lines[0] = "error: before";
        lines[50] = "error: one";
        lines[51] = "  because";
        lines[80] = "error: two";
        let text = lines.join("\n");
        let found = errors_in(&text, 20..text.len(), 1_000).unwrap();
        assert!(
            found.starts_with("51\terror: one\n52\t  because\n"),
            "{found}"
        );
        assert!(found.contains("...\n81\terror: two") && !found.contains("before"));
        let found = errors_in(&text, 20..text.len(), 80).unwrap();
        assert!(
            found.ends_with("[1 more lines look like errors]\n"),
            "{found}"
        );
        assert_eq!(errors_in("fine\nfine\n", 0..10, 1_000), None);
    }
}
