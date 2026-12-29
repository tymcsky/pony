//! Finds calls that a model writes as text in the middle of a reply. It expects a result after each of them, but
//! none can come before the reply ends. So a small model goes on with a few calls in turn, or makes up what they
//! gave and works with that, until its room is full.

use pony_protocol::{
    model::{Block, Message, Role, ToolSpec},
    new_id,
};

use super::{
    Call, python,
    written::{self, CLOSE, OPEN},
};

/// How much text behind a call shows that the model does not wait for its result.
const MAX_AFTER: usize = 400;

/// The reply up to where the model should have waited for the results of its calls. `None` as long as it is not
/// clear that it does not wait.
pub fn calls_without_wait(text: &str, tools: &[ToolSpec]) -> Option<Message> {
    if tools.is_empty() {
        return None;
    }
    let (before, calls) =
        before_same_call(text, tools).or_else(|| before_more_text(text, tools))?;
    let calls = calls.into_iter().map(|(name, input)| Block::ToolUse {
        id: format!("call_{}", new_id()),
        name,
        input,
    });
    let text = (!before.is_empty()).then_some(Block::Text { text: before });
    Some(Message {
        role: Role::Assistant,
        content: text.into_iter().chain(calls).collect(),
        raw: None,
    })
}

/// The first calls that much other text follows, and what stands in front of them.
fn before_more_text(text: &str, tools: &[ToolSpec]) -> Option<(String, Vec<Call>)> {
    let goes_on = |rest: &str| rest.trim().len() > MAX_AFTER;
    if let Some((calls, rest)) = text.split_once(python::END) {
        return goes_on(rest).then(|| python::calls(&format!("{calls}{}", python::END), tools))?;
    }
    let ends = text.match_indices(CLOSE).map(|(at, tag)| at + tag.len());
    let mut last = ends.filter(|end| {
        let rest = &text[*end..];
        goes_on(rest.split_once(OPEN).map_or(rest, |(between, _)| between))
    });
    written::calls(&text[..last.next()?], tools)
}

/// What came before the first call that is there twice.
fn before_same_call(text: &str, tools: &[ToolSpec]) -> Option<(String, Vec<Call>)> {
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
    let calls: Vec<Call> = calls
        .into_iter()
        .filter_map(|call| written::read(call, tools))
        .collect();
    (!calls.is_empty()).then(|| (before.trim().to_owned(), calls))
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
        let message = calls_without_wait(text, &tools)?;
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

    #[test]
    fn a_model_that_makes_up_the_result_is_stopped() {
        let made_up = "The file has a mistake in line 3, so I correct it now. ".repeat(10);
        let python = "{\n  \"read_file(path='a')]<|tool_call_end|>";
        for call in [call("a"), python.to_owned()] {
            assert_eq!(paths(&format!("{call}{}", &made_up[..100])), None);
            let text = format!("{call}{made_up}{call}");
            assert_eq!(paths(&text).unwrap(), ["\"a\""], "{text}");
        }
        let example = format!("Such as this:\n```\n{}\n```\n{made_up}", call("a"));
        assert_eq!(paths(&example), None);
        assert_eq!(
            paths(&format!("It ends with <|tool_call_end|>. {made_up}")),
            None
        );
    }
}
