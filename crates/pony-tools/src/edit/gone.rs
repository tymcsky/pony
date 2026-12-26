//! Says what an edit took out of a file. A small model often wants to add something, but writes it in
//! place of what was there, and later looks for the old text in vain.

use std::collections::HashSet;

/// With more than this, a whole part is gone, and that was hardly a slip.
const MAX_WORDS: usize = 4;
/// Shorter words are often names of variables that mean nothing by themselves.
const MIN_LETTERS: usize = 3;

/// Names the words that are nowhere in the file any more. `None` if there are none, or many.
pub fn note(before: &[u8], after: &[u8]) -> Option<String> {
    let (before, after) = (
        std::str::from_utf8(before).ok()?,
        std::str::from_utf8(after).ok()?,
    );
    let left: HashSet<&str> = words(after).collect();
    let mut gone = Vec::new();
    for word in words(before) {
        if !left.contains(word) && !gone.contains(&word) {
            gone.push(word);
            if gone.len() > MAX_WORDS {
                return None;
            }
        }
    }
    (!gone.is_empty()).then(|| {
        format!(
            "[Nowhere in this file any more: {}. If you only wanted to add something, put that back.]\n",
            gone.join(", ")
        )
    })
}

/// What to add for a text that was not found, but was there before the last edit.
pub fn was_there(before: Option<&[u8]>, old_text: &str) -> &'static str {
    let plain = |text: &str| text.replace("\r\n", "\n");
    let is_known = before
        .and_then(|before| std::str::from_utf8(before).ok())
        .is_some_and(|before| plain(before).contains(&plain(old_text)));
    match is_known {
        true => {
            "\nIt was there until your last change of this file took it out. If that was a mistake, put \
             it back together with what you want to add."
        }
        false => "",
    }
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    let words = text.split(|c: char| !c.is_alphanumeric() && c != '_');
    words.filter(|word| {
        word.chars().count() >= MIN_LETTERS && !word.starts_with(|c: char| c.is_numeric())
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{edit::EditFile, read::ReadFile, testing::Project};

    #[test]
    fn only_words_that_are_gone_everywhere_count() {
        let note = |before: &str, after: &str| note(before.as_bytes(), after.as_bytes());
        let text = note("export { mean };\n", "export { median };\n").unwrap();
        assert!(text.contains("any more: mean."), "{text}");
        assert_eq!(note("mean(a)\nmean(b)\n", "mean(a)\nmedian(b)\n"), None);
        assert_eq!(note("h: 360, x\n", "h: 3600, y\n"), None);
        assert_eq!(note("one two three four five\n", ""), None);
    }

    #[tokio::test]
    async fn a_line_that_was_replaced_is_named_and_explained() {
        let project = Project::new(&[("a.md", "# Changes\n- Add mean\n")]);
        project.call(&ReadFile, json!({"path": "a.md"})).await;
        let edit = async |old: &str, new: &str| {
            let input = json!({"path": "a.md", "old_text": old, "new_text": new});
            project.call(&EditFile, input).await.text
        };
        let first = edit("- Add mean", "- Add median").await;
        assert!(first.contains("any more: mean"), "{first}");
        let second = edit("- Add mean", "- Add median\n- Add mean").await;
        assert!(second.contains("until your last change"), "{second}");
        let other = edit("- Add mode", "- Add x").await;
        assert!(!other.contains("until your last change"), "{other}");
    }
}
