//! Finds a call in a reply that is nothing but JSON. Some models were trained for harnesses that take their calls
//! in this form, and fall back into it:
//!
//! - `{"name": "read_file", "arguments": {"path": "a"}}`
//! - `{"action": "read_file", "path": "a"}`
//! - `{"plan": "I look at it", "steps": [{"tool": "read_file", "path": "a"}]}`
//! - `{"plan": "I look at it", "commands": [{"keystrokes": "ls -la\n"}, {"command": "cat a"}]}`
//!
//! It has to name one of the tools and have all fields that the tool needs, or be a list of commands for the
//! shell, so that nothing else is taken for a call.

use pony_protocol::model::ToolSpec;
use serde_json::{Map, Value, json};

use super::json::object;

const NAMES: [&str; 5] = ["name", "tool", "tool_name", "function", "action"];
const INPUTS: [&str; 5] = ["arguments", "parameters", "input", "tool_input", "args"];
const LISTS: [&str; 5] = ["tool_calls", "calls", "commands", "steps", "actions"];

/// What the items of a list of commands call the text of one.
const COMMANDS: [&str; 4] = ["command", "keystrokes", "cmd", "action"];

/// What such a reply has beside its commands. Without that, the list can be what the person asked for.
const BESIDE: [&str; 7] = [
    "plan",
    "analysis",
    "thought",
    "tasks",
    "update_tasks",
    "task_complete",
    "task_completed",
];

/// The call. Of several steps only the first one counts, because the model wrote the others before it saw what
/// that one brings. Commands are different: in the harnesses that take them, all of them run, one after the other.
pub fn call(text: &str, tools: &[ToolSpec]) -> Option<(String, Value)> {
    let text = text.trim();
    if !text.starts_with('{') {
        return None;
    }
    let reply = object(text).or_else(|| first_object(text))?;
    let first = LISTS.iter().find_map(|list| reply.get(*list)?.get(0));
    read(first.unwrap_or(&reply).as_object()?, tools).or_else(|| shell(&reply, tools))
}

/// The object at the start of a text that goes on with a tag, or with the same again. Small models miss the end
/// of their reply after such an object.
fn first_object(text: &str) -> Option<Value> {
    let mut values = serde_json::Deserializer::from_str(text).into_iter::<Value>();
    let first = values.next()?.ok()?;
    let rest = text[values.byte_offset()..].trim_start();
    rest.starts_with(['<', '{']).then_some(first)
}

/// All commands of a list as one, for the shell.
fn shell(reply: &Value, tools: &[ToolSpec]) -> Option<(String, Value)> {
    let needs_command = |tool: &&ToolSpec| tool.input_schema["required"] == json!(["command"]);
    let tool = tools.iter().find(needs_command)?;
    BESIDE.iter().find(|key| reply.get(**key).is_some())?;
    let commands = reply.get("commands")?.as_array()?;
    let commands: Option<Vec<&str>> = commands.iter().map(command).collect();
    let commands = commands.filter(|commands| !commands.is_empty())?;
    Some((tool.name.clone(), json!({ "command": commands.join("\n") })))
}

fn command(item: &Value) -> Option<&str> {
    let written = COMMANDS.iter().find_map(|key| item.get(*key)?.as_str());
    let command = written.or_else(|| item.as_str())?.trim();
    // A single word can be the name of a tool that Pony does not have, and `C-c` is a key.
    let is_known = item.get("action").is_none() || command.contains(' ');
    (is_known && !command.is_empty() && !command.starts_with("C-")).then_some(command)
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

    fn tool(name: &str, properties: Value, needed: &str) -> ToolSpec {
        ToolSpec {
            name: name.into(),
            description: "Does it".into(),
            input_schema: json!({"properties": properties, "required": [needed]}),
        }
    }

    fn any(text: &str) -> Option<(String, Value)> {
        let path = json!({"path": {"type": "string"}, "limit": {"type": "integer"}});
        let command = json!({"command": {"type": "string"}});
        let tools = [
            tool("read_file", path, "path"),
            tool("shell", command, "command"),
        ];
        call(text, &tools)
    }

    fn found(text: &str) -> Option<Value> {
        let (name, input) = any(text)?;
        assert_eq!(name, "read_file");
        Some(input)
    }

    #[test]
    fn a_list_of_commands_runs_in_the_shell() {
        let both = json!({"command": "ls -la\ncat a.js"});
        for (text, expected) in [
            (
                r#"{"plan": "I look.", "commands": [{"keystrokes": "ls -la\n", "duration": 1}, {"keystrokes": "cat a.js\n"}]}"#,
                &both,
            ),
            (
                r#"{"commands": [{"command": "ls -la"}, {"command": "cat a.js"}], "tasks": []}</think>"#,
                &both,
            ),
            (
                r#"{"plan": "", "commands": [{"action": "ls -la"}, "cat a.js"]} {"plan": ""}"#,
                &both,
            ),
        ] {
            let (name, input) = any(text).expect(text);
            assert_eq!((name.as_str(), &input), ("shell", expected), "{text}");
        }
        for text in [
            r#"{"plan": "Done.", "commands": []}"#,
            r#"{"plan": "", "commands": [{"action": "list_files", "path": "/tmp"}]}"#,
            r#"{"plan": "", "commands": [{"command": "ls"}, {"keystrokes": "C-c"}]}"#,
            r#"{"plan": "", "commands": [{"command": "ls"}]} is what I would run."#,
            r#"{"title": "How to list files", "commands": [{"command": "ls -la"}]}"#,
            r#"{"name": "a package", "scripts": {"command": "ls"}}"#,
        ] {
            assert_eq!(any(text), None, "{text}");
        }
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
