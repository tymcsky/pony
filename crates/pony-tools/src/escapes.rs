//! Puts back a backslash that got lost on the way from the model. In the JSON of a call, `\b` is the sign that a
//! typewriter used to go back, and `\\b` is what a pattern needs. Models often write the first one and mean the
//! second one, and the pattern then never matches, without a trace in what they see.

use serde_json::Value;

const TOOLS_WITH_CODE: [&str; 4] = ["edit_file", "grep", "shell", "write_file"];

/// Corrects the texts in a call. No code has these signs on purpose where a letter follows.
pub fn restore(tool: &str, input: &mut Value) {
    if TOOLS_WITH_CODE.contains(&tool)
        && let Some(input) = input.as_object_mut()
    {
        for value in input.values_mut() {
            if let Value::String(text) = value
                && text.contains(['\u{8}', '\u{c}'])
            {
                *text = restored(text);
            }
        }
    }
}

fn restored(text: &str) -> String {
    let mut signs = text.chars().peekable();
    let mut restored = String::with_capacity(text.len() + 8);
    while let Some(sign) = signs.next() {
        match sign {
            '\u{8}' => restored.push_str("\\b"),
            // Some old files have this between their parts, on a line of its own.
            '\u{c}' if signs.peek().is_some_and(char::is_ascii_alphabetic) => {
                restored.push_str("\\f");
            }
            other => restored.push(other),
        }
    }
    restored
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_lost_backslash_comes_back() {
        // The JSON has one backslash where two were needed.
        let mut input: Value =
            serde_json::from_str(r#"{"new_text": "/\b(\\d+)\b/g; $\frac{1}{2}$\n\f\nend"}"#)
                .unwrap();
        let before = input.clone();
        restore("send_keys", &mut input);
        assert_eq!(input, before);
        restore("edit_file", &mut input);
        let wanted = "/\\b(\\d+)\\b/g; $\\frac{1}{2}$\n\u{c}\nend";
        assert_eq!(input, json!({ "new_text": wanted }));
    }
}
