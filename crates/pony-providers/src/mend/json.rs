//! Reads JSON with the mistakes that models make in it.

use serde_json::Value;

/// Reads an object. It may have commas too many, line breaks in its texts, backslashes that nobody
/// doubled, or brackets that are missing at the end. A text without its end stays an error, because the
/// rest of it is missing too, and a file or command must not be cut off.
pub fn object(text: &str) -> Option<Value> {
    let read = |text: &str| serde_json::from_str::<Value>(text).ok();
    let value = read(text).or_else(|| read(&mended(text)?))?;
    value.is_object().then_some(value)
}

fn mended(text: &str) -> Option<String> {
    let mut mended = String::with_capacity(text.len() + 2);
    let mut open = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                mended.push(c);
                string(&mut chars, &mut mended)?;
            }
            '{' | '[' => {
                open.push(if c == '{' { '}' } else { ']' });
                mended.push(c);
            }
            '}' | ']' => {
                if open.pop() != Some(c) {
                    return None;
                }
                drop_comma(&mut mended);
                mended.push(c);
            }
            c => mended.push(c),
        }
    }
    // After a comma, more was to come.
    if !open.is_empty() && mended.trim_end().ends_with([',', ':']) {
        return None;
    }
    mended.extend(open.iter().rev());
    Some(mended)
}

/// Copies a text up to its closing quote. `None` if it has no end.
fn string(chars: &mut std::iter::Peekable<std::str::Chars>, mended: &mut String) -> Option<()> {
    loop {
        match chars.next()? {
            '"' => {
                mended.push('"');
                return Some(());
            }
            '\n' => mended.push_str("\\n"),
            '\r' => mended.push_str("\\r"),
            '\t' => mended.push_str("\\t"),
            '\\' => match chars.next()? {
                '\'' => mended.push('\''),
                c @ ('"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't' | 'u') => {
                    mended.extend(['\\', c]);
                }
                // Such as \d in a pattern.
                c => mended.extend(['\\', '\\', c]),
            },
            c => mended.push(c),
        }
    }
}

fn drop_comma(mended: &mut String) {
    let end = mended.trim_end();
    if let Some(rest) = end.strip_suffix(',') {
        mended.truncate(rest.len());
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn small_mistakes_are_mended() {
        for (text, expected) in [
            (r#"{"path": "a.py",}"#, json!({"path": "a.py"})),
            (r#"{"list": [1, 2, ], }"#, json!({"list": [1, 2]})),
            ("{\"text\": \"a\n\tb\"}", json!({"text": "a\n\tb"})),
            (r#"{"pattern": "\d+\s\\n"}"#, json!({"pattern": r"\d+\s\n"})),
            (r#"{"text": "it\'s, }"}"#, json!({"text": "it's, }"})),
            (r#"{"a": {"b": ["c"]"#, json!({"a": {"b": ["c"]}})),
        ] {
            assert_eq!(object(text), Some(expected), "{text}");
        }
    }

    #[test]
    fn what_is_cut_off_or_no_object_stays_an_error() {
        for text in [
            r#"{"command": "rm -r buil"#,
            r#"{"path": "a","#,
            r#"{"path":"#,
            r#"{"path": "a"]"#,
            r#"["a"]"#,
            "{oops",
            "{}}",
        ] {
            assert_eq!(object(text), None, "{text}");
        }
    }
}
