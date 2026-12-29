//! Reads plain values, such as `[1, "a"]`. Pony puts them into code that it runs, so nothing else may be in them.

use std::ops::Range;

/// Words that are values in one of the languages.
const WORDS: [&str; 7] = [
    "true",
    "false",
    "null",
    "undefined",
    "True",
    "False",
    "None",
];

/// Nobody writes values that are nested deeper, and a text made of brackets must not use up the stack.
const MAX_DEPTH: usize = 10;

/// The length of the value at the start of a text. `None` if there is none.
pub fn length(text: &str) -> Option<usize> {
    value(text, 0)
}

fn value(text: &str, depth: usize) -> Option<usize> {
    let first = text.chars().next()?;
    match first {
        '"' | '\'' => quoted(text, first),
        '[' | '{' if depth < MAX_DEPTH => list(text, first, depth + 1),
        '-' => Some(1 + number(&text[1..])?),
        '0'..='9' => number(text),
        _ => {
            let word = word(text);
            WORDS.contains(&word).then_some(word.len())
        }
    }
}

/// The value as one language writes it, with nothing but plain letters. The way to it may not know others.
pub fn written(value: &str, is_python: bool) -> String {
    let (mut result, mut rest) = (String::new(), value);
    while let Some(first) = rest.chars().next() {
        let length = match first {
            '"' | '\'' => quoted(rest, first).unwrap_or(rest.len()),
            c if c.is_alphabetic() || c == '_' => word(rest).len(),
            c => c.len_utf8(),
        };
        let (part, others) = rest.split_at(length);
        let is_key = others.trim_start().starts_with(':');
        match part {
            "true" | "True" if is_python => result.push_str("True"),
            "false" | "False" if is_python => result.push_str("False"),
            "null" | "undefined" | "None" if is_python => result.push_str("None"),
            "True" => result.push_str("true"),
            "False" => result.push_str("false"),
            "None" => result.push_str("null"),
            _ if is_python && is_key && first.is_alphabetic() => {
                result.push_str(&format!("'{part}'"));
            }
            _ => result.push_str(part),
        }
        rest = others;
    }
    let plain = result.chars().map(|c| match u32::from(c) {
        0..=127 => c.to_string(),
        code if is_python => format!("\\U{code:08x}"),
        code => format!("\\u{{{code:x}}}"),
    });
    plain.collect()
}

/// The length of the values up to the bracket that ends a call.
pub fn arguments(text: &str) -> Option<usize> {
    let mut at = 0;
    loop {
        at += spaces(&text[at..]);
        if text[at..].starts_with(')') {
            return Some(at);
        }
        at += length(&text[at..])?;
        at += spaces(&text[at..]);
        match text[at..].chars().next()? {
            ',' => at += 1,
            ')' => return Some(at),
            _ => return None,
        }
    }
}

/// Where each of the values of a call is.
pub fn places(arguments: &str) -> Option<Vec<Range<usize>>> {
    let mut places = Vec::new();
    let mut at = spaces(arguments);
    while at < arguments.len() {
        let end = at + length(&arguments[at..])?;
        places.push(at..end);
        at = end + spaces(&arguments[end..]);
        at += usize::from(arguments[at..].starts_with(','));
        at += spaces(&arguments[at..]);
    }
    Some(places)
}

fn quoted(text: &str, quote: char) -> Option<usize> {
    let mut is_escaped = false;
    for (at, c) in text.char_indices().skip(1) {
        match c {
            '\n' => return None,
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            c if c == quote => return Some(at + 1),
            _ => {}
        }
    }
    None
}

fn number(text: &str) -> Option<usize> {
    let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
    let whole = digits(text);
    // The dot can also end the sentence.
    let part = text[whole..].strip_prefix('.').map_or(0, digits);
    let end = whole + if part > 0 { part + 1 } else { 0 };
    let is_word = text[end..].starts_with(|c: char| c.is_alphanumeric() || c == '_');
    (whole > 0 && !is_word).then_some(end)
}

/// A list or an object, whose keys are texts or names.
fn list(text: &str, open: char, depth: usize) -> Option<usize> {
    let close = if open == '[' { ']' } else { '}' };
    let mut at = 1;
    loop {
        at += spaces(&text[at..]);
        if text[at..].starts_with(close) {
            return Some(at + 1);
        }
        if open == '{' {
            at += match text[at..].chars().next()? {
                quote @ ('"' | '\'') => quoted(&text[at..], quote)?,
                _ => Some(word(&text[at..]).len()).filter(|length| *length > 0)?,
            };
            at += spaces(&text[at..]);
            text[at..].strip_prefix(':')?;
            at += 1;
            at += spaces(&text[at..]);
        }
        at += value(&text[at..], depth)?;
        at += spaces(&text[at..]);
        match text[at..].chars().next()? {
            ',' => at += 1,
            c if c == close => return Some(at + 1),
            _ => return None,
        }
    }
}

fn word(text: &str) -> &str {
    let end = text.find(|c: char| !c.is_alphanumeric() && c != '_');
    &text[..end.unwrap_or(text.len())]
}

fn spaces(text: &str) -> usize {
    text.len() - text.trim_start().len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_values_are_read() {
        for value in [
            "\"a \\\" b\"",
            "'x'",
            "-1.5",
            "[1, [2], \"a\",]",
            "{ a: 1, 'b c': null }",
            "None",
            "[]",
        ] {
            assert_eq!(
                length(&format!("{value} and")),
                Some(value.len()),
                "{value}"
            );
        }
        for other in [
            "f(1)", "[f(1)]", "3rd", "{ a }", "[1", "`x`", "", "nullable",
        ] {
            assert_eq!(length(other), None, "{other}");
        }
        assert_eq!(length("1.5. Then"), Some(3));
        assert_eq!(length("2."), Some(1));
        assert_eq!(arguments("1, 'a)' ) x"), Some(8));
        assert_eq!(arguments(") x"), Some(0));
        assert_eq!(arguments("1, x)"), None);
    }

    #[test]
    fn each_language_gets_its_own_words() {
        let value = "[null, True, {a: 'true €'}]";
        assert_eq!(
            written(value, true),
            "[None, True, {'a': 'true \\U000020ac'}]"
        );
        assert_eq!(written(value, false), "[null, true, {a: 'true \\u{20ac}'}]");
    }

    /// The nesting of a request must not use up the stack.
    #[test]
    fn a_deep_list_is_no_problem() {
        assert_eq!(length(&"[".repeat(100_000)), None);
    }
}
