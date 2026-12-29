//! Mends the tool calls of weaker models: calls that they wrote as plain text instead of making them,
//! and arguments that are almost JSON.

mod bare;
mod json;
mod no_wait;
mod python;
mod written;

use pony_protocol::{
    model::{Block, Message, ToolSpec},
    new_id,
};
use serde_json::{Value, json};

use crate::{ModelReply, Stop, openai};

pub use no_wait::calls_without_wait;

/// The name of a tool and its input.
type Call = (String, Value);

/// The field that holds arguments which nobody could read. The tool explains it to the model.
const INVALID: &str = "INVALID_JSON";

/// Reads the arguments of a call.
pub fn arguments(text: &str) -> Value {
    let text = text.trim();
    if text.is_empty() {
        return json!({});
    }
    json::object(text).unwrap_or_else(|| json!({ INVALID: text }))
}

/// Reads arguments again that a client library could not read.
pub fn again(input: Value) -> Value {
    match input.get(INVALID).and_then(Value::as_str) {
        Some(text) => arguments(text),
        None => input,
    }
}

/// Makes calls of what the model wrote as text at the end of its reply. This only counts if the model
/// could make calls and made none, because then its turn would end there.
pub fn written_calls(reply: &mut ModelReply, tools: &[ToolSpec]) {
    if tools.is_empty() || reply.stop != Stop::EndTurn {
        return;
    }
    let text = reply.message.text();
    // Some models already write the call while they think, and then say nothing.
    let source = match text.trim().is_empty() {
        true => last_thought(&reply.message),
        false => Some(text.as_str()),
    };
    let written =
        source.and_then(|text| written::calls(text, tools).or_else(|| python::calls(text, tools)));
    let bare = || Some((String::new(), vec![bare::call(&text, tools)?]));
    let Some((before, calls)) = written.or_else(bare) else {
        return;
    };
    if !text.trim().is_empty() {
        set_text(&mut reply.message, &before);
    }
    for (name, input) in calls {
        add_call(&mut reply.message, name, input);
    }
    reply.stop = Stop::ToolUse;
}

fn last_thought(message: &Message) -> Option<&str> {
    message.content.iter().rev().find_map(|block| match block {
        Block::Reasoning { text } => Some(text.as_str()),
        _ => None,
    })
}

/// Replaces the text of a reply, also in the raw one, which is what the server gets back.
pub fn set_text(message: &mut Message, text: &str) {
    let keeps_text = !text.is_empty();
    message
        .content
        .retain(|block| !matches!(block, Block::Text { .. }));
    if keeps_text {
        message.content.push(Block::Text { text: text.into() });
    }
    match message.raw.as_mut().map(|raw| &mut raw.content) {
        Some(Value::Array(blocks)) => {
            blocks.retain(|block| block["type"] != "text");
            if keeps_text {
                blocks.push(json!({ "type": "text", "text": text }));
            }
        }
        Some(Value::Object(reply)) => {
            reply.insert("content".into(), text.into());
        }
        _ => {}
    }
}

/// Takes the calls of a tool out of a reply, also out of the raw one, and returns what they had as input.
pub fn take_calls(message: &mut Message, tool: &str) -> Vec<Value> {
    let mut inputs = Vec::new();
    message.content.retain_mut(|block| match block {
        Block::ToolUse { name, input, .. } if name == tool => {
            inputs.push(input.take());
            false
        }
        _ => true,
    });
    match message.raw.as_mut().map(|raw| &mut raw.content) {
        Some(Value::Array(blocks)) => {
            blocks.retain(|block| block["type"] != "tool_use" || block["name"] != tool);
        }
        Some(Value::Object(reply)) => {
            if let Some(Value::Array(calls)) = reply.get_mut("tool_calls") {
                calls.retain(|call| call["function"]["name"] != tool);
                // Servers do not take an empty list.
                if calls.is_empty() {
                    reply.remove("tool_calls");
                }
            }
        }
        _ => {}
    }
    inputs
}

fn add_call(message: &mut Message, name: String, input: Value) {
    let id = format!("call_{}", new_id());
    match message.raw.as_mut().map(|raw| &mut raw.content) {
        Some(Value::Array(blocks)) => blocks.push(json!({
            "type": "tool_use", "id": id, "name": name, "input": input,
        })),
        Some(Value::Object(reply)) => {
            let calls = reply.entry("tool_calls").or_insert_with(|| json!([]));
            if let Some(calls) = calls.as_array_mut() {
                calls.push(openai::call_json(&id, &name, &input));
            }
        }
        _ => {}
    }
    message.content.push(Block::ToolUse { id, name, input });
}

#[cfg(test)]
mod tests;
