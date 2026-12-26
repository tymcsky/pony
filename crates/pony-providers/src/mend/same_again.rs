//! Finds calls that a model writes as text again and again. It expects a result after each of them, but none can
//! come before the reply ends, so a small model goes on with a few calls in turn until its room is full.

use pony_protocol::{
    model::{Block, Message, Role, ToolSpec},
    new_id,
};

use super::written::{self, CLOSE, OPEN};

/// The reply as it was before the first call came again. `None` as long as none did.
pub fn before_same_call(text: &str, tools: &[ToolSpec]) -> Option<Message> {
    if tools.is_empty() {
        return None;
    }
    let (before, rest) = text.split_once(OPEN)?;
    if written::is_example(before) {
        return None;
    }
    let mut calls: Vec<&str> = Vec::new();
    let mut comes_again = false;
    for part in rest.split(OPEN) {
        // The last one may not be there as a whole yet.
        let Some((call, _)) = part.split_once(CLOSE) else {
            break;
        };
        comes_again = calls.contains(&call.trim());
        if comes_again {
            break;
        }
        calls.push(call.trim());
    }
    if !comes_again {
        return None;
    }
    let mut content: Vec<Block> = calls
        .into_iter()
        .filter_map(|call| written::read(call, tools))
        .map(|(name, input)| Block::ToolUse {
            id: format!("call_{}", new_id()),
            name,
            input,
        })
        .collect();
    if content.is_empty() {
        return None;
    }
    let text = before.trim();
    if !text.is_empty() {
        content.insert(0, Block::Text { text: text.into() });
    }
    Some(Message {
        role: Role::Assistant,
        content,
        raw: None,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn call(path: &str) -> String {
        format!(
            "<tool_call>\n{{\"name\": \"read_file\", \"arguments\": {{\"path\": \"{path}\"}}}}\n</tool_call> "
        )
    }

    fn paths(text: &str) -> Option<Vec<String>> {
        let tools = [ToolSpec {
            name: "read_file".into(),
            description: "Reads".into(),
            input_schema: json!({"type": "object"}),
        }];
        let message = before_same_call(text, &tools)?;
        let paths = message.tool_uses();
        Some(paths.map(|call| call.input["path"].to_string()).collect())
    }

    #[test]
    fn the_calls_before_the_first_repeat_count() {
        let (a, b) = (call("a"), call("b"));
        assert_eq!(paths(&format!("I look.\n{a}{b}")), None);
        // Other signs in between do not matter, and neither does a call that nobody can read.
        let broken = "<tool_call>{\"name\": \"read_file\"\"}</tool_call>";
        let again = format!("I look.\n{a}</answer>{broken}{b}{a}<tool_call>{{\"na");
        assert_eq!(paths(&again).unwrap(), ["\"a\"", "\"b\""]);
        assert_eq!(paths(&format!("Such as this:\n```\n{a}{a}")), None);
        assert_eq!(paths(&broken.repeat(3)), None);
    }
}
