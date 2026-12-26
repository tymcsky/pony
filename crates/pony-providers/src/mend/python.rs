//! Finds calls that look like Python. Several families of models are trained on this form:
//!
//! - `<|tool_call_start|>[read_file(path='a'), glob(pattern='*.rs')]<|tool_call_end|>`
//! - `[read_file(path="a", limit=5)]`
//!
//! With a tag, there may be a slip in front of the first call. Without one, the reply has to be only the list.
//! In both cases every name has to be one of the tools.

use pony_protocol::model::ToolSpec;
use serde_json::{Map, Value};

const START: &str = "<|tool_call_start|>";
const END: &str = "<|tool_call_end|>";
/// Lists in lists beyond this are no call.
const MAX_DEPTH: usize = 32;

type Call = (String, Value);

/// The calls at the end of a text, and the text in front of them.
pub fn calls(text: &str, tools: &[ToolSpec]) -> Option<(String, Vec<Call>)> {
    let text = text.trim();
    let open = text.strip_suffix(END).unwrap_or(text);
    if let Some((before, list)) = open.split_once(START) {
        return outside_code(before)
            .then(|| Some((before.trim_end().into(), list_of(list, tools)?)))?;
    }
    if open.len() == text.len() {
        let list = text.starts_with('[').then_some(text)?;
        return Some((String::new(), list_of(list, tools)?));
    }
    // The model lost the first tag, so the calls begin at the first name of a tool from which on all is a call.
    let starts = tools.iter().flat_map(|tool| {
        let name = format!("{}(", tool.name);
        let found = open.match_indices(&name).map(|(at, _)| at);
        found.collect::<Vec<_>>()
    });
    let mut starts: Vec<usize> = starts.collect();
    starts.sort_unstable();
    starts.into_iter().find_map(|at| {
        let before = &open[..at];
        let calls = outside_code(before).then(|| list_of(&open[at..], tools))??;
        // What stands between the text and the first name belongs to the slip.
        let text = before.trim_end_matches(|c: char| c.is_whitespace() || "[{(\"'`".contains(c));
        Some((text.into(), calls))
    })
}

/// In a code block it is an example.
fn outside_code(before: &str) -> bool {
    before.matches("```").count().is_multiple_of(2) && !before.ends_with('`')
}

/// Reads `[a(x=1), b()]`, also without the brackets.
fn list_of(text: &str, tools: &[ToolSpec]) -> Option<Vec<Call>> {
    let mut reader = Reader {
        rest: text.trim_start(),
    };
    reader.skip('[');
    let mut calls = Vec::new();
    while !reader.rest.is_empty() && !reader.rest.starts_with(']') {
        let name = reader.name()?;
        let tool = tools.iter().find(|tool| tool.name == name)?;
        calls.push((tool.name.clone(), reader.arguments()?));
        if !reader.skip(',') {
            break;
        }
    }
    reader.skip(']');
    (reader.rest.is_empty() && !calls.is_empty()).then_some(calls)
}

/// What is still to be read. Spaces in front of it are always gone.
struct Reader<'a> {
    rest: &'a str,
}

impl<'a> Reader<'a> {
    fn advance(&mut self, bytes: usize) {
        self.rest = self.rest[bytes..].trim_start();
    }

    fn skip(&mut self, sign: char) -> bool {
        let found = self.rest.starts_with(sign);
        if found {
            self.advance(sign.len_utf8());
        }
        found
    }

    fn name(&mut self) -> Option<&'a str> {
        let fits = |c: char| c.is_alphanumeric() || "_-.".contains(c);
        let end = self.rest.find(|c| !fits(c)).unwrap_or(self.rest.len());
        let name = &self.rest[..end];
        self.advance(end);
        (!name.is_empty()).then_some(name)
    }

    /// `(path='a', limit=5)`
    fn arguments(&mut self) -> Option<Value> {
        let mut input = Map::new();
        if !self.skip('(') {
            return None;
        }
        while !self.skip(')') {
            let name = self.name()?;
            if !self.skip('=') {
                return None;
            }
            input.insert(name.into(), self.value(0)?);
            if !self.skip(',') && !self.rest.starts_with(')') {
                return None;
            }
        }
        Some(Value::Object(input))
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        match self.rest.chars().next()? {
            '\'' | '"' => self.text().map(Value::String),
            '[' => self.list(depth),
            '{' => self.object(depth),
            _ => self.word(),
        }
    }

    fn list(&mut self, depth: usize) -> Option<Value> {
        let mut values = Vec::new();
        self.skip('[');
        while !self.skip(']') {
            values.push(self.value(depth + 1)?);
            if !self.skip(',') && !self.rest.starts_with(']') {
                return None;
            }
        }
        Some(Value::Array(values))
    }

    fn object(&mut self, depth: usize) -> Option<Value> {
        let mut fields = Map::new();
        self.skip('{');
        while !self.skip('}') {
            let name = self.text()?;
            if !self.skip(':') {
                return None;
            }
            fields.insert(name, self.value(depth + 1)?);
            if !self.skip(',') && !self.rest.starts_with('}') {
                return None;
            }
        }
        Some(Value::Object(fields))
    }

    /// A number, `True`, `None` and so on.
    fn word(&mut self) -> Option<Value> {
        let end = self.rest.find([',', ')', ']', '}'])?;
        let value = match self.rest[..end].trim_end() {
            "True" => true.into(),
            "False" => false.into(),
            "None" => Value::Null,
            word => serde_json::from_str(word).ok()?,
        };
        self.advance(end);
        Some(value)
    }

    fn text(&mut self) -> Option<String> {
        let quote = ["'''", "\"\"\"", "'", "\""]
            .into_iter()
            .find(|quote| self.rest.starts_with(quote))?;
        let inside = &self.rest[quote.len()..];
        let mut text = String::new();
        let mut at = 0;
        while !inside[at..].starts_with(quote) {
            let sign = inside[at..].chars().next()?;
            at += sign.len_utf8();
            if sign == '\\' {
                at += escaped(&inside[at..], &mut text)?;
            } else {
                text.push(sign);
            }
        }
        self.advance(quote.len() + at + quote.len());
        Some(text)
    }
}

/// Adds what an escape stands for, and returns how long it is behind the backslash.
fn escaped(rest: &str, text: &mut String) -> Option<usize> {
    let sign = rest.chars().next()?;
    let digits = match sign {
        'x' => 2,
        'u' => 4,
        'U' => 8,
        _ => 0,
    };
    if digits > 0 {
        let code = u32::from_str_radix(rest.get(1..=digits)?, 16).ok()?;
        text.push(char::from_u32(code)?);
        return Some(1 + digits);
    }
    match sign {
        'n' => text.push('\n'),
        't' => text.push('\t'),
        'r' => text.push('\r'),
        '\\' | '\'' | '"' => text.push(sign),
        // A line that goes on in the next one.
        '\n' => {}
        // Python keeps the backslash of an escape that it does not know, such as in a pattern.
        _ => text.extend(['\\', sign]),
    }
    Some(sign.len_utf8())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn found(text: &str) -> Option<(String, Value)> {
        let tools = ["read_file", "edit_file"].map(|name| ToolSpec {
            name: name.into(),
            description: String::new(),
            input_schema: json!({}),
        });
        let (before, calls) = calls(text, &tools)?;
        Some((before, json!(calls)))
    }

    #[test]
    fn calls_like_python_are_read() {
        let one = json!([["read_file", {"path": "a.py", "limit": 5}]]);
        for text in [
            "<|tool_call_start|>[read_file(path='a.py', limit=5)]<|tool_call_end|>",
            "<|tool_call_start|>[read_file(path=\"a.py\", limit = 5)]",
            "[read_file(path='''a.py''', limit=5,)]",
        ] {
            assert_eq!(found(text), Some((String::new(), one.clone())), "{text}");
        }
        let text = "I look.\n<|tool_call_start|>[read_file(path='a.py', limit=5)]<|tool_call_end|>";
        assert_eq!(found(text), Some(("I look.".into(), one)));
    }

    #[test]
    fn a_slip_in_front_of_the_calls_does_not_matter() {
        // What LFM2.5 wrote in a trial, where its first tag had become the begin of a JSON object.
        let text =
            "{\n  \"read_file(path='src/mean.js'), read_file(path='index.js')]<|tool_call_end|>";
        let both =
            json!([["read_file", {"path": "src/mean.js"}], ["read_file", {"path": "index.js"}]]);
        assert_eq!(found(text), Some((String::new(), both)));
    }

    #[test]
    fn values_are_read_as_python_does() {
        let text = r#"[edit_file(a='it\'s\n\d \u00e9', b=[1, -2.5, None], c={'x': True, "y": {}}, d="(,)]")]"#;
        let expected = json!([["edit_file", {
            "a": "it's\n\\d é", "b": [1, -2.5, null], "c": {"x": true, "y": {}}, "d": "(,)]",
        }]]);
        assert_eq!(found(text), Some((String::new(), expected)));
    }

    #[test]
    fn other_text_is_no_call() {
        for text in [
            "[unknown(path='a')]<|tool_call_end|>",
            "[read_file(path='a'), unknown()]",
            "[read_file('a')]",
            "[read_file(path='a]",
            "[read_file(path=a)]",
            "[]",
            "Call [read_file(path='a')]",
            "[read_file(path='a')] is how a call looks.",
            "```\n<|tool_call_start|>[read_file(path='a')]<|tool_call_end|>\n```",
            "```\n<|tool_call_start|>[read_file(path='a')]<|tool_call_end|>",
            "`<|tool_call_start|>",
        ] {
            assert_eq!(found(text), None, "{text}");
        }
        let deep = format!("[read_file(path={}", "[".repeat(100_000));
        assert_eq!(found(&deep), None);
    }
}
