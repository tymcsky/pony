//! Finds a call in a reply that is nothing but JSON. Some models were trained for harnesses that take their calls
//! in this form, and fall back into it:
//!
//! - `{"name": "read_file", "arguments": {"path": "a"}}`
//! - `{"action": "read_file", "path": "a"}`
//! - `{"plan": "I look at it", "steps": [{"tool": "read_file", "path": "a"}]}`
//!
//! It has to name one of the tools and have all fields that the tool needs, so that nothing else is taken for a
//! call.

use pony_protocol::model::ToolSpec;
use serde_json::{Map, Value};

use super::json;

const NAMES: [&str; 5] = ["name", "tool", "tool_name", "function", "action"];
const INPUTS: [&str; 5] = ["arguments", "parameters", "input", "tool_input", "args"];
const LISTS: [&str; 5] = ["tool_calls", "calls", "commands", "steps", "actions"];

/// The call. Of several steps only the first one counts, because the model wrote the others before it saw what
/// that one brings.
pub fn call(text: &str, tools: &[ToolSpec]) -> Option<(String, Value)> {
    let text = text.trim();
    if !text.starts_with('{') {
        return None;
    }
    let reply = json::object(text)?;
    let first = LISTS.iter().find_map(|list| reply.get(*list)?.get(0));
    read(first.unwrap_or(&reply).as_object()?, tools)
}

fn read(call: &Map<String, Value>, tools: &[ToolSpec]) -> Option<(String, Value)> {
    let names = NAMES.iter().filter_map(|key| call.get(*key)?.as_str());
    let tool = names
        .filter_map(|name| tools.iter().find(|tool| tool.name == name))
        .next()?;
    let inner = INPUTS.iter().find_map(|key| call.get(*key)?.as_object());
    let known = &tool.input_schema["properties"];
    let input: Map<String, Value> = inner
        .unwrap_or(call)
        .iter()
        // Beside the name there can be a thought or a status.
        .filter(|(key, _)| inner.is_some() || known.get(key.as_str()).is_some())
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let needed = tool.input_schema["required"].as_array();
    let has_all = needed.into_iter().flatten().all(|name| {
        let name = name.as_str().unwrap_or_default();
        input.contains_key(name)
    });
    (has_all && !input.is_empty()).then(|| (tool.name.clone(), Value::Object(input)))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn found(text: &str) -> Option<Value> {
        let tool = ToolSpec {
            name: "read_file".into(),
            description: "Reads".into(),
            input_schema: json!({
                "properties": {"path": {"type": "string"}, "limit": {"type": "integer"}},
                "required": ["path"],
            }),
        };
        let (name, input) = call(text, &[tool])?;
        assert_eq!(name, "read_file");
        Some(input)
    }

    #[test]
    fn a_reply_that_is_only_a_call_is_one() {
        for text in [
            r#"{"name": "read_file", "arguments": {"path": "a"}}"#,
            r#"{"action": "read_file", "path": "a", "status": "pending"}"#,
            r#"{"plan": "I look.", "steps": [{"tool": "read_file", "path": "a"}, {"tool": "edit"}]}"#,
            // The model forgot to close it.
            r#"{"name": "read_file", "path": "a""#,
        ] {
            assert_eq!(found(text), Some(json!({"path": "a"})), "{text}");
        }
    }

    #[test]
    fn other_json_is_no_call() {
        for text in [
            r#"{"name": "read_file"}"#,
            r#"{"name": "pony", "path": "a"}"#,
            r#"{"plan": "I read a file", "path": "a"}"#,
            r#"Like this: {"name": "read_file", "path": "a"}"#,
            r#"{"steps": ["read_file"]}"#,
        ] {
            assert_eq!(found(text), None, "{text}");
        }
    }
}
