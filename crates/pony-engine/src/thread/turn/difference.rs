//! Says where a text differs from the one that it should be. A small model looks at `1.234,5` and `1.234,50 €`, and
//! sees twice the same.

/// Two texts with less in common than this many characters are just different.
const MIN_COMMON: usize = 3;

/// What a small difference is, for texts in quotes. `None` if they have little in common.
pub fn between(given: &str, wanted: &str) -> Option<String> {
    let (given, wanted) = (unquoted(given)?, unquoted(wanted)?);
    let start = common(given.chars(), wanted.chars());
    let (given_rest, wanted_rest) = (after(given, start), after(wanted, start));
    let end = common(given_rest.chars().rev(), wanted_rest.chars().rev());
    if start + end < MIN_COMMON {
        return None;
    }
    let extra = before_last(given_rest, end);
    let missing = before_last(wanted_rest, end);
    let place = match (start, end) {
        (_, 0) => "at its end".to_owned(),
        (0, _) => "at its start".to_owned(),
        _ => format!(
            "after \"{}\"",
            before_last(given, given.chars().count() - start)
        ),
    };
    match (extra, missing) {
        ("", "") => None,
        ("", missing) => Some(format!("\"{missing}\" is missing {place}")),
        (extra, "") => Some(format!("\"{extra}\" is too much {place}")),
        (extra, missing) => Some(format!("{place}, \"{extra}\" has to be \"{missing}\"")),
    }
}

fn unquoted(text: &str) -> Option<&str> {
    let text = text.trim();
    let quote = text.chars().next().filter(|c| "\"'`".contains(*c))?;
    text.strip_prefix(quote)?.strip_suffix(quote)
}

fn common(a: impl Iterator<Item = char>, b: impl Iterator<Item = char>) -> usize {
    a.zip(b).take_while(|(a, b)| a == b).count()
}

/// The text without its first characters.
fn after(text: &str, count: usize) -> &str {
    let at = text.char_indices().nth(count);
    &text[at.map_or(text.len(), |(at, _)| at)..]
}

/// The text without its last characters.
fn before_last(text: &str, count: usize) -> &str {
    let keep = text.chars().count().saturating_sub(count);
    &text[..text.len() - after(text, keep).len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_difference_is_named() {
        for (given, wanted, expected) in [
            (
                "'1.234,5'",
                "\"1.234,50 €\"",
                "\"0 €\" is missing at its end",
            ),
            (
                "'1.234,50 €'",
                "'1.234,50'",
                "\" €\" is too much at its end",
            ),
            (
                "'world-hello'",
                "'/world-hello'",
                "\"/\" is missing at its start",
            ),
            (
                "'1,234.50 €'",
                "'1.234,50 €'",
                "after \"1\", \",234.\" has to be \".234,\"",
            ),
            (
                "'hello--world'",
                "'hello-world'",
                "\"-\" is too much after \"hello-\"",
            ),
        ] {
            assert_eq!(between(given, wanted).as_deref(), Some(expected));
        }
    }

    #[test]
    fn other_differences_are_not_named() {
        for (given, wanted) in [
            ("'a'", "'b'"),
            ("3", "4"),
            ("'abc'", "'abc'"),
            ("[1]", "'1'"),
            ("'", "'"),
        ] {
            assert_eq!(between(given, wanted), None, "{given} {wanted}");
        }
    }
}
