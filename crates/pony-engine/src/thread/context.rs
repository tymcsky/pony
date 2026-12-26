//! What fills the context. A server only says how many tokens a request had in all, so the parts are
//! worked out from how long their texts are.

use std::collections::HashMap;

use pony_protocol::{
    daemon::{ContextPart, ContextUse},
    model::{Block, Message, Role, ToolSpec},
};

use super::pictures;
use crate::{agents::TOOL_NAMES, attachments};

/// More or less what a picture counts, as the length of a text.
const IMAGE_BYTES: usize = pictures::TOKENS as usize * 4;

const INSTRUCTIONS: &str = "Pony's instructions";
const PROJECT: &str = "Project instructions";
const NOTES: &str = "Notes from earlier sessions";
const SKILLS: &str = "List of skills";
const SUMMARY: &str = "Summary of the work before";
const PICTURES: &str = "Pictures";

#[derive(Default)]
struct Parts(Vec<(&'static str, usize)>);

impl Parts {
    fn add(&mut self, name: &'static str, bytes: usize) {
        match self.0.iter_mut().find(|(known, _)| *known == name) {
            Some((_, sum)) => *sum += bytes,
            None => self.0.push((name, bytes)),
        }
    }

    /// The first message starts with what Pony knows about the project.
    fn add_opening(&mut self, text: &str) {
        let (opening, summary) = text.split_at(text.find("\n<summary>").unwrap_or(text.len()));
        self.add(SUMMARY, summary.len());
        let mut rest = opening.len();
        for (name, start, end) in [
            (PROJECT, "\n<instructions path=", "\n</instructions>"),
            (PROJECT, "\n<project name=", "\n</project>"),
            (NOTES, "\n<memory>\n", "\n</memory>"),
            (SKILLS, "\n<skills>\n", "</skills>"),
        ] {
            let found = opening.find(start).zip(opening.rfind(end));
            let bytes = found.map_or(0, |(start, end)| end.saturating_sub(start));
            let bytes = bytes.min(rest);
            rest -= bytes;
            self.add(name, bytes);
        }
        self.add(INSTRUCTIONS, rest);
    }
}

/// What the calls of a tool are about.
fn kind_of(tool: &str) -> &'static str {
    match tool {
        "read_file" | "glob" | "grep" => "Files that Pony read",
        tool if pony_tools::CHANGING_FILES.contains(&tool) => "Files that Pony changed",
        "shell" | "background_output" | "stop_background" => "Commands and their output",
        "web_fetch" | "web_search" => "Web pages",
        "open_app" | "use_app" => "Apps that Pony opened",
        tool if TOOL_NAMES.contains(&tool) => "Work of agents",
        tool if tool.starts_with("mcp__") => "Use of MCP tools",
        _ => "Other tool calls",
    }
}

/// Shares out `used` tokens. If that is not known, it is estimated too.
pub fn measure(
    system: &str,
    tools: &[ToolSpec],
    messages: &[Message],
    used: u64,
    limit: Option<u64>,
) -> ContextUse {
    let mut parts = Parts::default();
    parts.add(INSTRUCTIONS, system.len());
    for tool in tools {
        let schema = tool.input_schema.to_string();
        let bytes = tool.name.len() + tool.description.len() + schema.len();
        let is_mcp = tool.name.starts_with("mcp__");
        let name = if is_mcp { "MCP tools" } else { "Tools" };
        parts.add(name, bytes);
    }
    let mut calls = HashMap::new();
    for (index, message) in messages.iter().enumerate() {
        for block in &message.content {
            match block {
                Block::Text { text } if message.role == Role::Assistant => {
                    parts.add("Pony's answers", text.len());
                }
                Block::Text { text } if index == 0 && text.starts_with("<environment>") => {
                    parts.add_opening(text);
                }
                Block::Text { text } if text.starts_with("<note>") => {
                    parts.add("Notes for Pony and answers of agents", text.len());
                }
                Block::Text { text } if text.starts_with(attachments::START) => {
                    parts.add("Attached files", text.len());
                }
                Block::Text { text } => parts.add("Your messages", text.len()),
                Block::Image { .. } => parts.add(PICTURES, IMAGE_BYTES),
                Block::Reasoning { text } => parts.add("Pony's thoughts", text.len()),
                Block::ToolUse { id, name, input } => {
                    let kind = kind_of(name);
                    calls.insert(id.as_str(), kind);
                    parts.add(kind, name.len() + input.to_string().len());
                }
                Block::ToolResult {
                    tool_use_id,
                    text,
                    image,
                    ..
                } => {
                    let kind = calls.get(tool_use_id.as_str());
                    parts.add(kind.copied().unwrap_or(kind_of("")), text.len());
                    if image.is_some() {
                        parts.add(PICTURES, IMAGE_BYTES);
                    }
                }
            }
        }
    }
    let bytes: usize = parts.0.iter().map(|(_, bytes)| bytes).sum();
    let bytes = bytes.max(1) as u64;
    let used = if used == 0 { bytes / 4 } else { used };
    let mut parts: Vec<_> = parts
        .0
        .into_iter()
        .map(|(name, share)| ContextPart {
            name: name.into(),
            tokens: (u128::from(used) * share as u128 / u128::from(bytes)) as u64,
        })
        .filter(|part| part.tokens > 0)
        .collect();
    parts.sort_by_key(|part| std::cmp::Reverse(part.tokens));
    ContextUse { used, limit, parts }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_parts_add_up_to_what_the_server_counted() {
        let text = |text: &str| Block::Text { text: text.into() };
        let opening = format!(
            "<environment>\nx\n</environment>\n\n<instructions path=\"AGENTS.md\">\n{}\n\
             </instructions>\n",
            "i".repeat(4_000)
        );
        let tool = |name: &str| ToolSpec {
            name: name.into(),
            description: "d".repeat(400),
            input_schema: json!({}),
        };
        let mut answer = Message::user(vec![Block::ToolUse {
            id: "1".into(),
            name: "read_file".into(),
            input: json!({"path": "a"}),
        }]);
        answer.role = Role::Assistant;
        let messages = [
            Message::user(vec![text(&opening), text("Look at it")]),
            answer,
            Message::user(vec![Block::ToolResult {
                tool_use_id: "1".into(),
                text: "r".repeat(12_000),
                image: None,
                is_error: false,
            }]),
        ];
        let tools = [tool("read_file"), tool("mcp__docs__search")];
        let found = measure("s", &tools, &messages, 10_000, Some(32_000));
        let names: Vec<_> = found.parts.iter().map(|part| &*part.name).collect();
        assert_eq!(names[..2], ["Files that Pony read", "Project instructions"]);
        for name in ["Tools", "MCP tools", "Your messages", "Pony's instructions"] {
            assert!(names.contains(&name), "{names:?}");
        }
        let sum: u64 = found.parts.iter().map(|part| part.tokens).sum();
        assert!((9_980..=10_000).contains(&sum), "{sum}");
        // Before the first reply, only the length of the texts is known.
        let estimate = measure("s", &tools, &messages, 0, None);
        assert!((4_000..5_000).contains(&estimate.used), "{}", estimate.used);
    }

    #[test]
    fn a_summary_is_a_part_of_its_own() {
        let text = format!(
            "<environment>\n</environment>\n\n<summary>\n{}",
            "s".repeat(900)
        );
        let messages = [Message::user(vec![Block::Text { text }])];
        let found = measure("", &[], &messages, 1_000, None);
        assert_eq!(found.parts[0].name, SUMMARY);
        assert!(found.parts[0].tokens > 900);
    }
}
