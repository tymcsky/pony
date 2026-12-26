//! Small models lose signs when they copy code from one file to another: `get total() {` becomes `get total {`.
//! If that breaks the new file, and the lines as they were make it right, they are put back.

use std::path::Path;

use crate::{imports::Correction, syntax};

/// A line with fewer words, such as `return x`, looks like many others.
const MIN_WORDS: usize = 2;
const MAX_LINES: usize = 20;

/// The content with the lines as they are in `sources`. `None` if the file has no new syntax error, or still has
/// one then.
pub fn correct(
    path: &Path,
    before: Option<&[u8]>,
    after: &[u8],
    sources: &[&str],
) -> Option<Correction> {
    let is_broken = |text: &str| syntax::new_errors(path, before, text.as_bytes()).is_some();
    let text = std::str::from_utf8(after).ok()?;
    if !is_broken(text) {
        return None;
    }
    let known: Vec<&str> = sources
        .iter()
        .flat_map(|source| source.lines().map(str::trim))
        .collect();
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut wrong: Vec<(usize, &str)> = lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| Some((index, original(line.trim(), &known)?)))
        .collect();
    if wrong.is_empty() || wrong.len() > MAX_LINES {
        return None;
    }
    let with = |wrong: &[(usize, &str)]| {
        let mut lines: Vec<String> = lines.iter().map(|line| (*line).to_owned()).collect();
        for (index, right) in wrong {
            lines[*index] = lines[*index].replacen(lines[*index].clone().trim(), right, 1);
        }
        lines.concat()
    };
    if is_broken(&with(&wrong)) {
        return None;
    }
    // What the model changed on purpose stays: only the lines that the file needs are put back.
    let mut index = 0;
    while index < wrong.len() {
        let mut fewer = wrong.clone();
        fewer.remove(index);
        match is_broken(&with(&fewer)) {
            true => index += 1,
            false => wrong = fewer,
        }
    }
    let shown: Vec<String> = wrong
        .iter()
        .map(|(index, right)| format!("line {}: {right}", index + 1))
        .collect();
    Some(Correction {
        content: with(&wrong).into_bytes(),
        note: format!(
            "[Signs were missing in code that you copied, so it was corrected for you after the original:\n{}\n\
             Leave it like this, and go on.]\n",
            shown.join("\n")
        ),
    })
}

/// The one line that has the same words, but other signs.
fn original<'a>(line: &str, known: &[&'a str]) -> Option<&'a str> {
    let wanted = words(line);
    if wanted.len() < MIN_WORDS || known.contains(&line) {
        return None;
    }
    let mut same = known.iter().filter(|other| words(other) == wanted);
    let first = *same.next()?;
    same.all(|other| *other == first).then_some(first)
}

fn words(line: &str) -> Vec<&str> {
    let words = line.split(|c: char| !c.is_alphanumeric() && c != '_');
    words.filter(|word| !word.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOP: &str = "class Cart {\n  add(item, more = 1) {\n    this.items.push(item);\n  }\n\n  get total() {\n    \
                        return round(sum(this.items));\n  }\n}\n";

    fn corrected(code: &str) -> Option<String> {
        let correction = correct(Path::new("cart.js"), None, code.as_bytes(), &[SHOP])?;
        Some(String::from_utf8(correction.content).unwrap())
    }

    #[test]
    fn lost_signs_come_back() {
        let broken = SHOP
            .replace("total()", "total")
            .replace("total {\n    ", "total {\n        ")
            .replace("(this.items));", "(this.items);");
        let right = SHOP.replace("total() {\n    ", "total() {\n        ");
        assert_eq!(corrected(&broken).unwrap(), right);
    }

    #[test]
    fn what_was_changed_on_purpose_stays() {
        let changed = SHOP
            .replace("more = 1", "more, 1")
            .replace("more, 1", "more /* 1 */");
        assert_eq!(corrected(&changed), None);
        let both = changed.replace("total()", "total");
        assert_eq!(corrected(&both).unwrap(), changed);
        // Nothing in the file that was read says what is missing here.
        assert_eq!(corrected("function other( {\n}\n"), None);
    }
}
