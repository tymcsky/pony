//! A conversation as text, for when it has to become shorter.

use pony_protocol::model::{Block, Message, Role};
use pony_tools::clip;
use serde_json::json;

/// How much of each tool result is in a transcript.
pub const RESULT_BYTES: usize = 1_000;
const CALL_BYTES: usize = 300;
/// The same for the last steps, of which more is needed.
const RECENT_RESULT_BYTES: usize = 2_000;
const RECENT_CALL_BYTES: usize = 1_000;

/// The same if no step may be missing: what it begins with, and where it ends.
const WHOLE_BYTES: usize = 2_000;
const MIN_WHOLE_BYTES: usize = 200;

/// How much there is at most of each call and of each result.
#[derive(Clone, Copy)]
struct Sizes {
    call: usize,
    result: usize,
}

/// The conversation as text. Each tool result gets at most `result_bytes`.
pub fn transcript(messages: &[Message], result_bytes: usize, max_bytes: usize) -> String {
    let sizes = Sizes {
        call: CALL_BYTES,
        result: result_bytes,
    };
    let mut parts = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        add_message(&mut parts, message, index == 0, sizes, max_bytes);
    }
    clip(&parts.join("\n\n"), max_bytes)
}

/// All steps as text, with as much of each call and result as there is room for in `max_bytes`. What a
/// call wrote is left out if `is_shown` says of its file that the reader sees the changes anyway.
pub fn whole(messages: &[Message], max_bytes: usize, is_shown: impl Fn(&str) -> bool) -> String {
    let messages: Vec<_> = messages
        .iter()
        .map(|message| without_written(message, &is_shown))
        .collect();
    let mut size = WHOLE_BYTES;
    loop {
        let sizes = Sizes {
            call: size,
            result: size,
        };
        let mut parts = Vec::new();
        for message in &messages {
            add_message(&mut parts, message, false, sizes, max_bytes);
        }
        let text = parts.join("\n\n");
        if text.len() <= max_bytes || size <= MIN_WHOLE_BYTES {
            return clip(&text, max_bytes);
        }
        size /= 2;
    }
}

fn without_written(message: &Message, is_shown: impl Fn(&str) -> bool) -> Message {
    let mut message = message.clone();
    for block in &mut message.content {
        let Block::ToolUse { name, input, .. } = block else {
            continue;
        };
        let path = input["path"].as_str().unwrap_or_default();
        if matches!(&**name, "edit_file" | "write_file") && is_shown(path) {
            *input = json!({ "path": path });
        }
    }
    message
}

/// The last steps as text, as many as fit into `max_bytes`. The first message is never part of it,
/// because what it says comes in front of every summary anyway.
pub fn recent(messages: &[Message], max_bytes: usize) -> String {
    let sizes = Sizes {
        call: RECENT_CALL_BYTES,
        result: RECENT_RESULT_BYTES,
    };
    let mut steps = Vec::new();
    let mut room = max_bytes;
    for message in messages.iter().skip(1).rev() {
        let mut parts = Vec::new();
        add_message(&mut parts, message, false, sizes, max_bytes);
        let text = parts.join("\n\n");
        if text.is_empty() {
            continue;
        }
        let Some(left) = room.checked_sub(text.len() + 2) else {
            break;
        };
        room = left;
        steps.push((text, has_results(message)));
    }
    // Results say nothing without their calls.
    while steps.last().is_some_and(|(_, has_results)| *has_results) {
        steps.pop();
    }
    let texts: Vec<_> = steps.into_iter().rev().map(|(text, _)| text).collect();
    texts.join("\n\n")
}

fn has_results(message: &Message) -> bool {
    let mut blocks = message.content.iter();
    blocks.any(|block| matches!(block, Block::ToolResult { .. }))
}

fn add_message(
    parts: &mut Vec<String>,
    message: &Message,
    is_first: bool,
    sizes: Sizes,
    max_bytes: usize,
) {
    let who = match message.role {
        Role::User => "Person",
        Role::Assistant => "You",
    };
    for block in &message.content {
        match block {
            Block::Text { text } => {
                // What comes before an earlier summary is added to each new one anyway.
                let text = match text.find("<summary>") {
                    Some(start) if is_first => clip(&text[start..], max_bytes / 3),
                    _ if is_first && text.contains("<environment>") => continue,
                    _ => clip(text, (max_bytes / 8).max(500)),
                };
                parts.push(format!("{who}: {}", text.trim()));
            }
            Block::ToolUse { name, input, .. } => {
                let input = clip(&input.to_string(), sizes.call);
                parts.push(format!("You called {name} {input}"));
            }
            Block::ToolResult { text, is_error, .. } => {
                let what = if *is_error { "Error" } else { "Result" };
                if sizes.result > 0 {
                    parts.push(format!("{what}: {}", clip(text, sizes.result)));
                } else if *is_error {
                    parts.push(format!("Error: {}", clip(text, 200)));
                }
            }
            Block::Image { .. } => parts.push(format!("{who}: [an image]")),
            Block::Reasoning { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(number: usize) -> [Message; 2] {
        let id = number.to_string();
        let call = Block::ToolUse {
            id: id.clone(),
            name: "shell".into(),
            input: json!({ "command": format!("run {number}") }),
        };
        let result = Block::ToolResult {
            tool_use_id: id,
            text: format!("result {number} {}", "x".repeat(200)),
            image: None,
            is_error: false,
        };
        let assistant = Message {
            role: Role::Assistant,
            content: vec![call],
            raw: None,
        };
        [assistant, Message::user(vec![result])]
    }

    #[test]
    fn every_step_stays_if_there_is_little_room() {
        let messages: Vec<_> = (1..=20).flat_map(step).collect();
        assert!(whole(&messages, 100_000, |_| false).contains(&"x".repeat(200)));
        let text = whole(&messages, 12_000, |_| false);
        assert!(text.len() <= 12_000);
        for number in 1..=20 {
            assert!(text.contains(&format!("run {number}\"")), "{text}");
        }
        assert!(whole(&messages, 1_000, |_| false).len() < 1_200);
    }

    #[test]
    fn the_last_steps_are_whole_and_in_order() {
        let first = Block::Text {
            text: "<environment>\nthe first message".into(),
        };
        let mut messages = vec![Message::user(vec![first])];
        messages.extend((1..=5).flat_map(step));
        let all = recent(&messages, 100_000);
        assert!(all.starts_with("You called shell {\"command\":\"run 1\"}"));
        assert!(!all.contains("the first message"));

        // There is room for two steps and for the result of a third.
        let text = recent(&messages, 750);
        assert!(
            text.starts_with("You called shell {\"command\":\"run 4\"}"),
            "{text}"
        );
        assert!(text.contains("result 4") && text.contains("run 5"));
        assert!(text.find("result 4") < text.find("result 5"));
        assert!(!text.contains("result 3"));
        assert_eq!(recent(&messages, 100), "");
        assert_eq!(recent(&messages[..1], 100_000), "");
    }
}
