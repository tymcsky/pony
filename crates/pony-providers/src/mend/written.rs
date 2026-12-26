//! Finds calls that a model wrote as text. Models are trained on a few forms for calls, and a server
//! that does not know the form of its model, or a model that gets it slightly wrong, lets them through:
//!
//! - `<tool_call>{"name": "read_file", "arguments": {"path": "a"}}</tool_call>`
//! - `<tool_call><function=read_file><parameter=path>a</parameter></function></tool_call>`
//! - `<tool_call>read_file<arg_key>path</arg_key><arg_value>a</arg_value></tool_call>`

use pony_protocol::model::ToolSpec;
use serde_json::{Map, Value};

use super::json;

pub(super) const OPEN: &str = "<tool_call>";
pub(super) const CLOSE: &str = "</tool_call>";
const FUNCTION: &str = "<function=";

type Call = (String, Value);

/// The calls at the end of a text, and the text in front of them. Calls that something follows, or that
/// are in a code block, are examples. If one of them cannot be read, none counts.
pub fn calls(text: &str, tools: &[ToolSpec]) -> Option<(String, Vec<Call>)> {
    let start = [OPEN, FUNCTION]
        .iter()
        .filter_map(|tag| text.find(tag))
        .min()?;
    let (before, mut rest) = text.split_at(start);
    if is_example(before) {
        return None;
    }
    let mut calls = Vec::new();
    while !rest.trim().is_empty() {
        let (call, after) = one(rest.trim_start())?;
        calls.push(read(call.trim(), tools)?);
        rest = without_end_tag(after);
    }
    Some((before.trim_end().to_owned(), calls))
}

/// Models also close tags such as `<answer>` behind a call.
fn without_end_tag(text: &str) -> &str {
    let tag = text.trim_start().strip_prefix("</");
    match tag.and_then(|tag| tag.split_once('>')) {
        Some((name, after)) if is_name(name) => after,
        _ => text,
    }
}

/// Whether what comes after this text is in a code block or in quotes.
pub(super) fn is_example(before: &str) -> bool {
    !before.matches("```").count().is_multiple_of(2) || before.ends_with('`')
}

/// Splits off the inside of the first call. The last one may lack its closing tag.
fn one(text: &str) -> Option<(&str, &str)> {
    let Some(inside) = text.strip_prefix(OPEN) else {
        // Without the outer tag, which some models forget.
        let end = text.find("</function>")? + "</function>".len();
        let after = text[end..].trim_start();
        return text
            .starts_with(FUNCTION)
            .then(|| (&text[..end], after.strip_prefix(CLOSE).unwrap_or(after)));
    };
    Some(match inside.split_once(CLOSE) {
        Some(parts) => parts,
        None => (inside, ""),
    })
}

pub(super) fn read(call: &str, tools: &[ToolSpec]) -> Option<Call> {
    if call.starts_with('{') {
        return from_json(call);
    }
    let (name, input) = match call.strip_prefix(FUNCTION) {
        Some(rest) => {
            let (name, rest) = rest.split_once('>')?;
            let body = rest.trim_end().strip_suffix("</function>")?;
            (name, with_parameters(body)?)
        }
        None => {
            let end = call.find("<arg_key>").unwrap_or(call.len());
            (&call[..end], with_pairs(&call[end..])?)
        }
    };
    let name = name.trim().trim_matches('"');
    let tool = tools.iter().find(|tool| tool.name == name);
    let input = input.into_iter().map(|(key, text)| {
        let value = typed(text, tool, &key);
        (key, value)
    });
    is_name(name).then(|| (name.into(), Value::Object(input.collect())))
}

fn from_json(call: &str) -> Option<Call> {
    let mut call = json::object(call)?;
    let input = ["arguments", "parameters", "input"]
        .iter()
        .find_map(|key| call.get_mut(*key).map(Value::take));
    let input = match input {
        None => Value::Object(Map::new()),
        Some(Value::String(text)) => json::object(&text)?,
        Some(input) => input,
    };
    let name = call["name"].as_str().filter(|name| is_name(name))?;
    input.is_object().then(|| (name.into(), input))
}

fn is_name(name: &str) -> bool {
    let fits = |c: char| c.is_ascii_alphanumeric() || "_-.".contains(c);
    !name.is_empty() && name.chars().all(fits)
}

/// `<parameter=path>a</parameter>`, one after the other.
fn with_parameters(mut body: &str) -> Option<Vec<(String, &str)>> {
    let mut found = Vec::new();
    while let Some(rest) = body.trim_start().strip_prefix("<parameter=") {
        let (name, rest) = rest.split_once('>')?;
        let (value, rest) = rest.split_once("</parameter>")?;
        found.push((name.trim().trim_matches('"').into(), inner(value)));
        body = rest;
    }
    body.trim().is_empty().then_some(found)
}

/// `<arg_key>path</arg_key><arg_value>a</arg_value>`, one after the other.
fn with_pairs(mut body: &str) -> Option<Vec<(String, &str)>> {
    let mut found = Vec::new();
    while let Some(rest) = body.trim_start().strip_prefix("<arg_key>") {
        let (name, rest) = rest.split_once("</arg_key>")?;
        let rest = rest.trim_start().strip_prefix("<arg_value>")?;
        let (value, rest) = rest.split_once("</arg_value>")?;
        found.push((name.trim().into(), inner(value)));
        body = rest;
    }
    body.trim().is_empty().then_some(found)
}

/// The form has one line break on each side of a value. Other spaces belong to it.
fn inner(value: &str) -> &str {
    let value = value.strip_prefix('\n').unwrap_or(value);
    value.strip_suffix('\n').unwrap_or(value)
}

/// These forms have no types, so the tool has to say which fields are texts.
fn typed(text: &str, tool: Option<&ToolSpec>, key: &str) -> Value {
    let kind = tool.map(|tool| &tool.input_schema["properties"][key]["type"]);
    match kind.and_then(Value::as_str) {
        Some("string") | None => text.into(),
        Some(_) => serde_json::from_str(text.trim()).unwrap_or_else(|_| text.into()),
    }
}
