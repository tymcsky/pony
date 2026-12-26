//! Says what an edit took out of a file. A small model often wants to add something, but writes it in
//! place of what was there, and later looks for the old text in vain.

use std::{collections::HashSet, path::Path};

use super::{merge::merge, own_function};
use crate::syntax;

/// With more than this, a whole part is gone, and single words say little.
const MAX_WORDS: usize = 4;
/// How many functions and classes are named.
const MAX_PARTS: usize = 10;
/// Shorter words are often names of variables that mean nothing by themselves.
const MIN_LETTERS: usize = 3;

/// Names what is nowhere in the file any more: a few words, or functions and classes. `None` if there is
/// nothing to say.
pub fn note(path: &Path, before: &[u8], after: &[u8]) -> Option<String> {
    let (before, after) = (
        std::str::from_utf8(before).ok()?,
        std::str::from_utf8(after).ok()?,
    );
    let left: HashSet<&str> = words(after).collect();
    let is_gone = |word: &str| !left.contains(word);
    let mut gone: Vec<&str> = Vec::new();
    for word in words(before).filter(|word| is_gone(word)) {
        if !gone.contains(&word) {
            gone.push(word);
        }
    }
    if gone.is_empty() {
        return None;
    }
    if gone.len() <= MAX_WORDS {
        return Some(format!(
            "[Nowhere in this file any more: {}. If you only wanted to add something, put that back.]\n",
            gone.join(", ")
        ));
    }
    let mut parts = syntax::definitions(path, before.as_bytes());
    parts.retain(|name| is_gone(name));
    parts.truncate(MAX_PARTS);
    (!parts.is_empty()).then(|| {
        format!(
            "[This took whole parts out of the file: {}. If you did not mean to, put them back. To change \
             only a part of a file, use edit_file.]\n",
            parts.join(", ")
        )
    })
}

/// What a file had in it before its last change.
pub struct Replaced {
    before: Vec<u8>,
    /// A text that the model looked for, although that change took it out.
    missed: Option<String>,
}

impl Replaced {
    pub fn new(before: Vec<u8>) -> Self {
        Self {
            before,
            missed: None,
        }
    }

    /// Makes an edit of a text that the last change took out. `edit` makes it in the text from before that,
    /// and both are put together. If they are about the same lines, this first gives only what to add to the
    /// error. A model that then tries it again still has the old file in mind, and would do so for
    /// ever. It wants this edit in place of its last one, so it gets that, and at once if the last one left the
    /// file broken.
    pub fn instead(
        &mut self,
        path: &Path,
        now: &str,
        (old, new): (&str, &str),
        is_broken: bool,
        edit: impl FnOnce(&str) -> Result<String, String>,
    ) -> Result<String, &'static str> {
        let before = std::str::from_utf8(&self.before).map_err(|_| "")?;
        let Ok(wanted) = edit(before) else {
            // Without this either, its own error is the right one.
            return own_function::replace(path, before, now, old, new).ok_or("");
        };
        let merged = merge(before, now, &wanted);
        if merged.text == now {
            return Err("");
        }
        let is_again = self.missed.replace(old.to_owned()).as_deref() == Some(old);
        // What was broken before is not what it wants back.
        let was_broken = || syntax::count_errors(path, before).is_some_and(|errors| errors > 0);
        if !merged.has_conflict || is_again || is_broken || was_broken() {
            return Ok(merged.text);
        }
        own_function::replace(path, before, now, old, new).ok_or(
            "\nIt was there until your last change of this file took it out. If that was a mistake, \
             put it back together with what you want to add.",
        )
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
        let note = |before: &str, after: &str| {
            note(Path::new("a.js"), before.as_bytes(), after.as_bytes())
        };
        let text = note("export { mean };\n", "export { median };\n").unwrap();
        assert!(text.contains("any more: mean."), "{text}");
        assert_eq!(note("mean(a)\nmean(b)\n", "mean(a)\nmedian(b)\n"), None);
        assert_eq!(note("h: 360, x\n", "h: 3600, y\n"), None);
        assert_eq!(note("one two three four five\n", ""), None);

        let one = "export function seconds(text) {\n  return text;\n}\n";
        let two = "function duration(total) {\n  const parts = [], rest = total, all = 1;\n}\n";
        let text = note(&format!("{one}{two}"), one).unwrap();
        assert!(text.contains("parts out of the file: duration."), "{text}");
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
        assert!(second.contains("not found"), "{second}");
        let other = edit("- Add mode", "- Add x").await;
        assert!(!other.contains("until your last change"), "{other}");
    }

    #[tokio::test]
    async fn a_second_version_takes_the_place_of_a_broken_one() {
        let project = Project::new(&[("a.js", "const a = 1;\nconst b = 2;\n")]);
        project.call(&ReadFile, json!({"path": "a.js"})).await;
        let edit = async |new: &str| {
            let input = json!({"path": "a.js", "old_text": "const a = 1;", "new_text": new});
            project.call(&EditFile, input).await
        };
        let first = edit("const a = '$1,'$2';").await;
        assert!(first.text.contains("syntax error"), "{}", first.text);
        for new in ["const a = '$1,$2';", "const a = '$2';"] {
            let next = edit(new).await;
            assert!(!next.is_error, "{}", next.text);
            assert_eq!(project.text("a.js"), format!("{new}\nconst b = 2;\n"));
        }
    }

    #[test]
    fn an_edit_of_the_text_from_before_is_put_together_with_the_last_one() {
        let mut replaced = Replaced::new(b"a\n- Add mean\nb\nc\nd\n".to_vec());
        let path = Path::new("a.md");
        let now = "a\n- Add median\nb\nc\nd\n";
        let change = |from: &'static str, to: &'static str| {
            move |text: &str| match text.contains(from) {
                true => Ok(text.replace(from, to)),
                false => Err(String::new()),
            }
        };
        // Both are about the same line, so it takes two tries.
        let both = change("- Add mean\n", "- Add median\n- Add mean\n");
        assert!(
            replaced
                .instead(path, now, ("- Add mean", ""), false, both)
                .is_err()
        );
        let again = replaced.instead(path, now, ("- Add mean", ""), false, both);
        assert_eq!(
            again.as_deref(),
            Ok("a\n- Add median\n- Add mean\nb\nc\nd\n")
        );
        // This one is about another line.
        let other = replaced.instead(
            path,
            now,
            ("- Add mean\nb\nc\nd", ""),
            false,
            change("d\n", "D\n"),
        );
        assert_eq!(other.as_deref(), Ok("a\n- Add median\nb\nc\nD\n"));
        assert_eq!(
            replaced.instead(path, now, ("mode", ""), false, change("mode", "x")),
            Err("")
        );
    }
}
