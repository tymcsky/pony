//! Edits whose old text is not quite what the file has. Small models often get the indentation
//! wrong, copy the line numbers, type a plain quote where the file has a curly one, or lose signs. If it is
//! clear what they mean, the edit is made anyway, and otherwise they see the place that comes closest.

mod from_memory;
pub(super) mod indentation;
mod one_sign;
mod replay;
mod signs;

use super::numbered;

/// An old text with fewer letters than this could match by accident.
const MIN_LETTERS: usize = 8;
/// A line has to have so many words of the old text to be shown for it, and four of five of them.
const MIN_WORDS: usize = 3;

/// Replaces `old`, which does not occur in `text` exactly. The error is a message for the model.
pub fn replace(text: &str, old: &str, new: &str) -> Result<String, String> {
    if let Some(changed) = signs::replace(text, old, new) {
        return Ok(changed);
    }
    if let Some(plain) = without_numbers(old) {
        let new = without_numbers(new).unwrap_or_else(|| new.into());
        return match text.matches(&plain).count() {
            1 => Ok(text.replacen(&plain, &new, 1)),
            _ => by_line(text, &plain, &new),
        };
    }
    by_line(text, old, new)
}

/// Takes away the numbers that read_file puts in front of each line. Small models leave out one of them, or
/// the tab behind it, so it is enough that most lines have one and that they count up.
fn without_numbers(text: &str) -> Option<String> {
    let mut plain = String::new();
    let mut last = None;
    let (mut numbered, mut others) = (0, 0);
    for line in text.split_inclusive('\n') {
        let Some((number, rest)) = number(line) else {
            others += usize::from(!line.trim().is_empty());
            plain.push_str(line);
            continue;
        };
        if last.is_some_and(|last| number <= last) {
            return None;
        }
        last = Some(number);
        numbered += 1;
        plain.push_str(rest);
    }
    let is_meant = numbered > others && !plain.trim().is_empty();
    is_meant.then_some(plain)
}

/// The number in front of a line, and what comes behind it.
fn number(line: &str) -> Option<(usize, &str)> {
    let line = line.trim_start_matches(' ');
    let end = line.find(|c: char| !c.is_ascii_digit())?;
    let number = line[..end].parse().ok()?;
    let rest = &line[end..];
    let is_empty = rest.trim().is_empty();
    let rest = if is_empty {
        rest.trim_start_matches([' ', '\t'])
    } else {
        rest.strip_prefix('\t')?
    };
    Some((number, rest))
}

/// Compares whole lines without the spaces around them.
fn by_line(text: &str, old: &str, new: &str) -> Result<String, String> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let wanted: Vec<&str> = old.split_inclusive('\n').collect();
    let same = |start: usize| {
        let pairs = lines[start..].iter().zip(&wanted);
        let same = pairs.filter(|(line, old)| line.trim() == old.trim());
        same.count()
    };
    let mut starts = (0..lines.len()).filter(|start| same(*start) == wanted.len());
    if let (Some(start), None) = (starts.next(), starts.next())
        && letters_in(old) >= MIN_LETTERS
        && let found = &lines[start..start + wanted.len()]
        && let Some(new) = indentation::fitted(found, &wanted, new)
    {
        let before = lines[..start].concat();
        let mut after = lines[start + wanted.len()..].concat();
        if !old.ends_with('\n') {
            let last = found.last().map_or("", |line| line);
            after.insert_str(0, &last[last.trim_end_matches(['\r', '\n']).len()..]);
        }
        return Ok(format!("{before}{new}{after}"));
    }

    let changed = replay::replace(text, old, new)
        .or_else(|| from_memory::replace(text, old, new))
        .or_else(|| one_sign::replace(text, old, new));
    if let Some(changed) = changed {
        return Ok(changed);
    }

    let score = |start: usize| -> usize {
        let pairs = lines[start..].iter().zip(&wanted);
        pairs.map(|(line, old)| likeness(line, old)).sum()
    };
    let mut best = (0, 0);
    for start in 0..lines.len() {
        let score = score(start);
        if score > best.0 {
            best = (score, start);
        }
    }
    let advice = "old_text was not found";
    if let Some(line) = line_of(new, text, &lines).filter(|_| letters_in(new) >= MIN_LETTERS) {
        return Err(format!(
            "{advice}, but new_text is already in the file, from line {line} on. So this change is in \
             place, and making it again does nothing."
        ));
    }
    if best.0 == 0 {
        return Err(format!(
            "{advice}. Find the place with grep, or read the file again, and copy the text exactly."
        ));
    }
    let shown: Vec<&str> = text.lines().collect();
    // The model may have left out a line.
    let end = (best.1 + wanted.len() + 1).min(shown.len());
    Err(format!(
        "{advice}. This part of the file comes closest. Copy the text from here, without the line \
         numbers:\n{}",
        numbered(&shown, best.1, end)
    ))
}

/// The number of the line where this text is, whatever indentation it has there.
fn line_of(wanted: &str, text: &str, lines: &[&str]) -> Option<usize> {
    if let Some(at) = text.find(wanted.trim()) {
        return Some(text[..at].matches('\n').count() + 1);
    }
    let wanted: Vec<&str> = wanted.trim().lines().map(str::trim).collect();
    let is_there = |place: &[&str]| place.iter().zip(&wanted).all(|(a, b)| a.trim() == *b);
    let start = lines.windows(wanted.len()).position(is_there)?;
    Some(start + 1)
}

/// How much a line is like the one that the model wrote. Lines such as `}` are everywhere and say nothing
/// about the place.
fn likeness(line: &str, old: &str) -> usize {
    let (line, old) = (line.trim(), old.trim());
    if old.len() <= 3 {
        return 0;
    }
    if line == old {
        return 3;
    }
    // Small models leave out signs, such as a semicolon or the quotes around a text.
    let (has, wants) = (words(line), words(old));
    let same = wants.iter().filter(|word| has.contains(word)).count();
    let is_like = same >= MIN_WORDS && same * 5 >= has.len().max(wants.len()) * 4;
    usize::from(is_like)
}

fn words(text: &str) -> Vec<&str> {
    let words = text.split(|c: char| !c.is_alphanumeric() && c != '_');
    words.filter(|word| !word.is_empty()).collect()
}

fn letters_in(text: &str) -> usize {
    text.chars().filter(|c| c.is_alphanumeric()).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "fn main() {\n    if ready {\n        start();\n    }\n}\n\nfn start() {\n    println!(\"started\");\n}\n";

    #[test]
    fn a_different_indentation_is_corrected() {
        let new = replace(
            FILE,
            "if ready {\n    start();\n}",
            "if ready {\n    prepare();\n\n    start();\n}",
        );
        let expected = "    if ready {\n        prepare();\n\n        start();\n    }\n}\n\nfn";
        assert!(new.unwrap().contains(expected));
        let deeper = replace(
            FILE,
            "            if ready {\n                start();\n",
            "            if done {\n                start();\n",
        );
        assert!(
            deeper
                .unwrap()
                .contains("\n    if done {\n        start();\n    }\n")
        );
        // Trailing spaces, and Windows line ends that stay.
        let new = replace(
            "let first = 1;\r\nnext\r\n",
            "let first = 1;  ",
            "let first = 2;",
        );
        assert_eq!(new.unwrap(), "let first = 2;\r\nnext\r\n");
    }

    #[test]
    fn line_numbers_are_taken_away() {
        let old = "3\t        start();\n4\t    }";
        let new = replace(FILE, old, "3\t        stop();\n4\t    }").unwrap();
        assert!(new.contains("    if ready {\n        stop();\n    }\n}\n"));

        // Without the tab of an empty line, and without one number.
        let old = "5\t}\n6\nfn start() {\n8\t    println!(\"started\");";
        let new = replace(FILE, old, "5\t}\n6\nfn begin() {\n8\t    ready();").unwrap();
        assert!(
            new.ends_with("    }\n}\n\nfn begin() {\n    ready();\n}\n"),
            "{new}"
        );

        assert_eq!(without_numbers("2\tb\n1\ta\n"), None);
        assert_eq!(without_numbers("1\ta\nb\nc\n"), None);
    }

    #[test]
    fn a_line_with_other_signs_is_shown() {
        let file =
            "import x from \"./x.js\";\n\nexport const line = (id) => `${x.get(id).name}`;\n";
        let old = "export const line = (id) => ${x.get(id).name};";
        let error = replace(file, old, "gone").unwrap_err();
        assert!(
            error.contains("3\texport const line = (id) => `$"),
            "{error}"
        );
        let error = replace(file, "export const other = 5;", "gone").unwrap_err();
        assert!(error.contains("Find the place with grep"), "{error}");
    }

    #[test]
    fn an_edit_that_was_made_before_is_named() {
        let error = replace("let count = 2;\n", "let count = 1;", "let count = 2;").unwrap_err();
        assert!(
            error.contains("already in the file, from line 1"),
            "{error}"
        );
        // The model wrote it with tabs, and Pony took over the spaces of the file.
        let new = "fn start() {\n\tprintln!(\"started\");\n}";
        let error = replace(FILE, "fn start() {\n\tprint(1);\n}", new).unwrap_err();
        assert!(error.contains("from line 7 on"), "{error}");
    }

    #[test]
    fn an_unclear_edit_is_refused() {
        // The same indentation stands for two in the file.
        let error = replace(FILE, "if ready {\n    start();\n    }", "x").unwrap_err();
        assert!(error.contains("3\t        start();"), "{error}");
        let error = replace(FILE, "fn start() {\n    println!(\"go\");\n}", "x").unwrap_err();
        assert!(error.contains("8\t    println!(\"started\");"), "{error}");
        assert!(
            replace(FILE, "nothing like it", "x")
                .unwrap_err()
                .contains("grep")
        );
        // There are two such places.
        let twice = "  call(first);\nother\n    call(first);\n";
        assert!(replace(twice, "call(first); ", "x").is_err());
        assert!(replace("  }\n", "} ", "x").is_err());
    }
}
