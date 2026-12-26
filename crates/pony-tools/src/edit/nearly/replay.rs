//! Edits that only change words, such as a rename, where the model lost signs of the file: a semicolon, the
//! quotes of a text, or an empty line. If the words of the old text are in the file once, in this order,
//! the same words are changed there, and all signs stay as the file has them.

use std::ops::Range;

/// An old text with fewer words than this could match by accident.
const MIN_WORDS: usize = 4;

pub fn replace(text: &str, old: &str, new: &str) -> Option<String> {
    let (old_words, new_words) = (words(old), words(new));
    // If the signs change too, it is not clear which ones the file should have.
    if old_words.len() < MIN_WORDS || signs(old, &old_words) != signs(new, &new_words) {
        return None;
    }
    let found = words(text);
    let wanted: Vec<&str> = old_words.iter().map(|word| &old[word.clone()]).collect();
    let mut places = found.windows(wanted.len()).filter(|place| {
        let mut pairs = place.iter().zip(&wanted);
        pairs.all(|(word, wanted)| text[word.clone()] == **wanted)
    });
    let (place, None) = (places.next()?, places.next()) else {
        return None;
    };
    let mut changed = String::new();
    let mut done = 0;
    for (word, new_word) in place.iter().zip(&new_words) {
        changed.push_str(&text[done..word.start]);
        changed.push_str(&new[new_word.clone()]);
        done = word.end;
    }
    Some(changed + &text[done..])
}

/// Where the words are.
fn words(text: &str) -> Vec<Range<usize>> {
    let mut words = Vec::new();
    let mut start = None;
    for (index, c) in text.char_indices() {
        match (c.is_alphanumeric() || c == '_', start) {
            (true, None) => start = Some(index),
            (false, Some(begin)) => {
                words.push(begin..index);
                start = None;
            }
            _ => {}
        }
    }
    words.extend(start.map(|begin| begin..text.len()));
    words
}

/// What stands before, between and behind the words.
fn signs<'a>(text: &'a str, words: &[Range<usize>]) -> Vec<&'a str> {
    let starts = std::iter::once(0).chain(words.iter().map(|word| word.end));
    let ends = words.iter().map(|word| word.start).chain([text.len()]);
    starts
        .zip(ends)
        .map(|(start, end)| &text[start..end])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "import { getUser } from \"./user.js\";\n\nexport const names = (ids) => ids.map(getUser);\nexport const line = (id) => `${getUser(id).name}!`;\n";

    #[test]
    fn a_rename_keeps_the_signs_of_the_file() {
        let old = "import { getUser } from \"./user.js\"\nexport const names = (ids) => ids.map(getUser);";
        let new = replace(FILE, old, &old.replace("getUser", "findUser")).unwrap();
        let start = "import { findUser } from \"./user.js\";\n\nexport const names = (ids) => ids.map(findUser);\n";
        assert!(new.starts_with(start), "{new}");
        let old = "export const line = (id) => ${getUser(id).name};";
        let new = replace(FILE, old, &old.replace("getUser", "findUser")).unwrap();
        assert!(new.ends_with("=> `${findUser(id).name}!`;\n"), "{new}");
    }

    #[test]
    fn anything_else_is_left_alone() {
        let old = "export const line = (id) => ${getUser(id).name};";
        // A sign or the number of words changes.
        assert_eq!(
            replace(
                FILE,
                old,
                "export const line = [id] => ${getUser(id).name};"
            ),
            None
        );
        assert_eq!(
            replace(
                FILE,
                old,
                "export const line = (id) => ${getUser(id).full.name};"
            ),
            None
        );
        // Too little, and more than one place.
        assert_eq!(replace(FILE, "getUser(id)", "findUser(id)"), None);
        let twice = "let a = one + two;\nlet a = one - two;\n";
        assert_eq!(replace(twice, "let a = one two", "let b = one two"), None);
        assert_eq!(replace("", "a b c d", "a b c e"), None);
    }
}
