//! Old parts of a conversation, which go first when it needs room.

use std::collections::HashMap;

use pony_protocol::model::{Block, Message};
use pony_providers::shorten_reasoning;

use super::pictures;

/// How many of the last steps keep their results when old ones are dropped.
const KEPT_STEPS: usize = 4;
/// An old result that is shorter than this stays.
const SHORT_BYTES: usize = 400;
/// How much of the end of an old thought stays.
const KEPT_THOUGHT_BYTES: usize = 500;
const DROPPED: &str = "[This old result was dropped to make room. Make the call again only if you \
                       need it again.]";

/// What is dropped before the last few steps.
#[derive(Clone, Copy, Default)]
pub struct Old {
    /// Whether most of what the model thought goes too.
    pub thoughts: bool,
    /// How many bytes of the files and web pages that it read last stay. It often still works with
    /// them, and would only read them again.
    pub kept_files: usize,
}

impl Old {
    /// How many bytes these parts have.
    pub fn size(self, messages: &[Message]) -> usize {
        let mut messages = messages.to_vec();
        self.drop_from(&mut messages)
    }

    /// Drops them, and returns how many bytes they had.
    pub fn drop_from(self, messages: &mut [Message]) -> usize {
        let end = end_of_old(messages);
        let kept = newest_files(messages, end, self.kept_files);
        let mut bytes = 0;
        for (index, message) in messages[..end].iter_mut().enumerate() {
            if self.thoughts {
                bytes += shorten_reasoning(message, KEPT_THOUGHT_BYTES, true);
            }
            for (place, block) in message.content.iter_mut().enumerate() {
                if !kept.contains(&(index, place)) {
                    bytes += drop_result(block);
                }
            }
        }
        bytes
    }
}

fn drop_result(block: &mut Block) -> usize {
    let Block::ToolResult { text, image, .. } = block else {
        return 0;
    };
    // The caller counts four bytes for each token.
    let picture = match image.take() {
        Some(_) => pictures::TOKENS as usize * 4,
        None => 0,
    };
    if text.len() > SHORT_BYTES {
        let saved = text.len() - DROPPED.len();
        *text = DROPPED.into();
        return picture + saved;
    }
    if picture > 0 {
        text.push_str(pictures::DROPPED);
    }
    picture
}

/// Where the last few steps with results begin.
fn end_of_old(messages: &[Message]) -> usize {
    let has_results = |message: &Message| {
        let mut blocks = message.content.iter();
        blocks.any(|block| matches!(block, Block::ToolResult { .. }))
    };
    let steps = messages.iter().enumerate().rev();
    let mut steps = steps.filter(|(_, message)| has_results(message));
    steps.nth(KEPT_STEPS).map_or(0, |(index, _)| index + 1)
}

/// Where the text of the files and web pages is that the model read last before `end`, as many as fit into `room`
/// bytes. If it read the same part of a file again, also after `end`, only the later one counts.
fn newest_files(messages: &[Message], end: usize, mut room: usize) -> Vec<(usize, usize)> {
    let mut reads = HashMap::new();
    for block in messages.iter().flat_map(|message| &message.content) {
        if let Block::ToolUse { id, name, input } = block
            && matches!(name.as_str(), "read_file" | "web_fetch")
        {
            reads.insert(id.as_str(), input);
        }
    }
    let mut seen = Vec::new();
    let mut kept = Vec::new();
    for (index, message) in messages.iter().enumerate().rev() {
        for (place, block) in message.content.iter().enumerate().rev() {
            let Block::ToolResult {
                tool_use_id,
                text,
                image: None,
                is_error: false,
            } = block
            else {
                continue;
            };
            let Some(input) = reads.get(tool_use_id.as_str()) else {
                continue;
            };
            if text.len() <= SHORT_BYTES || seen.contains(input) {
                continue;
            }
            seen.push(*input);
            if index >= end {
                continue;
            }
            // A long file must not keep out the shorter ones before it.
            if let Some(left) = room.checked_sub(text.len()) {
                room = left;
                kept.push((index, place));
            }
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use pony_protocol::model::Role;
    use serde_json::json;

    use super::*;

    fn step(id: usize, tool: &str, path: &str, bytes: usize) -> [Message; 2] {
        let call = Block::ToolUse {
            id: id.to_string(),
            name: tool.into(),
            input: json!({ "path": path }),
        };
        let result = Block::ToolResult {
            tool_use_id: id.to_string(),
            text: "x".repeat(bytes),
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

    fn conversation(steps: &[(&str, &str, usize)]) -> Vec<Message> {
        let steps = steps.iter().enumerate();
        steps
            .flat_map(|(id, (tool, path, bytes))| step(id, tool, path, *bytes))
            .collect()
    }

    /// Which steps lost their result.
    fn dropped(messages: &[Message]) -> Vec<usize> {
        let results = messages.iter().skip(1).step_by(2);
        let is_dropped = |message: &Message| matches!(&message.content[0], Block::ToolResult { text, .. } if text == DROPPED);
        let results = results.enumerate();
        results
            .filter(|(_, message)| is_dropped(message))
            .map(|(step, _)| step)
            .collect()
    }

    #[test]
    fn the_files_that_were_read_last_stay() {
        let mut messages = conversation(&[
            ("read_file", "old", 5_000),
            ("read_file", "twice", 1_000),
            ("read_file", "long", 9_000),
            ("read_file", "twice", 1_000),
            ("shell", "", 2_000),
            ("web_fetch", "new", 3_000),
            ("shell", "", 1_000),
            ("shell", "", 1_000),
            ("shell", "", 1_000),
            ("read_file", "last", 9_000),
        ]);
        let before = messages.clone();
        let old = Old {
            kept_files: 5_000,
            ..Old::default()
        };
        let size = old.size(&messages);
        assert_eq!(messages, before);
        assert_eq!(size, 5_000 + 1_000 + 9_000 + 2_000 - 4 * DROPPED.len());
        assert_eq!(old.drop_from(&mut messages), size);
        assert_eq!(dropped(&messages), [0, 1, 2, 4]);

        // Without room for them, only the last steps stay.
        Old::default().drop_from(&mut messages);
        assert_eq!(dropped(&messages), [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn a_short_conversation_has_nothing_old() {
        let messages = conversation(&[("shell", "", 5_000); 4]);
        assert_eq!(Old::default().size(&messages), 0);
    }
}
