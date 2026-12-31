//! Lets a model give its answer by a call. Some small models fall back into plans and calls that are only
//! text, again and again. Each of them takes a reply, in which nothing happens. If every reply has to be a call,
//! the server does not let the model write anything else, but then it also needs a call to end with.

use std::borrow::Cow;

use pony_protocol::{ItemKind, model::ToolSpec};
use pony_providers::{ModelReply, Stop, set_text, take_calls};
use serde_json::json;

use super::Worker;
use crate::habits;

pub(super) const TOOL: &str = "final_answer";
/// After so many calls as text it is a habit.
const HABIT: u32 = 2;

impl Worker {
    /// Whether each reply has to be a call. Only llama-server can make sure of that.
    pub(in crate::thread) fn answers_by_call(&self) -> bool {
        let model = self.shared.model.lock().unwrap().0.clone();
        let server = self.config.server(&model);
        let has_habit = self.steer.written_calls >= HABIT
            || habits::writes_calls_as_text(&self.config.home, &model);
        has_habit && server.is_ok_and(|(server, _)| server.provider.limits_thinking())
    }

    pub(super) fn add_written_call(&mut self) {
        self.steer.written_calls += 1;
        if self.steer.written_calls == HABIT {
            let model = self.shared.model.lock().unwrap().0.clone();
            habits::note_calls_as_text(&self.config.home, &model);
        }
    }
}

/// The tools of a request, with the one for the answer.
pub(in crate::thread) fn with_tool(tools: &[ToolSpec]) -> Cow<'_, [ToolSpec]> {
    if tools.is_empty() {
        return Cow::Borrowed(tools);
    }
    let answer = ToolSpec {
        name: TOOL.into(),
        description: "Ends your work on the request with an answer to the person. Use it only when \
                      everything is done, or if you need something from the person. Until then, call the other \
                      tools."
            .into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "text": {
                    "type": "string",
                    "description": "What the person reads: plain sentences about what you did or found, or \
                                    your question",
                },
            },
            "required": ["text"],
            "additionalProperties": false,
        }),
    };
    tools.iter().cloned().chain([answer]).collect()
}

/// The answer in a reply that is written as data, such as `{"final_answer": "It works now.", "tasks": []}`.
pub(in crate::thread) fn in_data(text: &str) -> Option<String> {
    let text = text.trim_start();
    let text = text.strip_prefix("```json").unwrap_or(text).trim_start();
    let (_, after) = text.strip_prefix('{')?.split_once("\"final_answer\"")?;
    let value = after.trim_start().strip_prefix(':')?;
    // What comes behind it may be broken.
    let mut values = serde_json::Deserializer::from_str(value).into_iter::<String>();
    let answer = values.next()?.ok()?;
    (!answer.trim().is_empty()).then(|| answer.trim().to_owned())
}

/// Makes a normal answer of one that came as data or as a call, and returns it to be shown. Beside other calls it
/// comes too early, because the model has not seen what they bring.
pub(in crate::thread) fn settle(reply: &mut ModelReply) -> Option<ItemKind> {
    if reply.stop == Stop::EndTurn
        && let Some(text) = in_data(&reply.message.text())
    {
        set_text(&mut reply.message, &text);
        return Some(ItemKind::AgentMessage { text });
    }
    let input = take_calls(&mut reply.message, TOOL).pop()?;
    if reply.message.tool_uses().next().is_some() {
        return None;
    }
    let text = input["text"].as_str().unwrap_or_default().trim();
    let before = reply.message.text();
    let both = [before.trim(), text].join("\n\n");
    set_text(&mut reply.message, both.trim());
    if reply.stop == Stop::ToolUse {
        reply.stop = Stop::EndTurn;
    }
    (!text.is_empty()).then(|| ItemKind::AgentMessage { text: text.into() })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use pony_protocol::TurnStatus;

    use super::*;
    use crate::thread::{
        Thread,
        tests::{Client, Fixture, Step, texts},
    };

    const PLAN: &str = r#"{"plan": "I read it", "steps": [{"title": "Read a.txt"}]}"#;

    /// What the model was offered in each request, and what it saw in the last one.
    async fn with_plans(is_llama: bool, end: Step) -> (Vec<bool>, String, Fixture) {
        with_plans_in(None, is_llama, end).await
    }

    async fn with_plans_in(
        home: Option<&std::path::Path>,
        is_llama: bool,
        end: Step,
    ) -> (Vec<bool>, String, Fixture) {
        let read = || Step::Call(vec![("read_file", json!({"path": "a.txt"}))]);
        let steps = vec![
            Step::Say(PLAN),
            read(),
            Step::Say(PLAN),
            read(),
            end,
            Step::Say("Yes."),
        ];
        let f = Fixture::new(steps);
        f.script.limits_thinking.store(is_llama, Ordering::Relaxed);
        let mut config = f.config();
        if let Some(home) = home {
            config.home = home.into();
        }
        let mut client = Client::new(Thread::start(config).unwrap());
        client.say("What is in a.txt");
        assert_eq!(client.turn().await.0, TurnStatus::Completed);
        client.say("Sure?");
        client.turn().await;
        let offers = f.script.offers.lock().unwrap().clone();
        let has_tool = |(_, tools): &(String, Vec<String>)| tools.iter().any(|tool| tool == TOOL);
        let seen = f.requests().pop().unwrap();
        let seen = seen.iter().flat_map(texts).collect::<Vec<_>>().join("\n");
        (offers.iter().map(has_tool).collect(), seen, f)
    }

    #[tokio::test]
    async fn a_model_that_keeps_writing_plans_answers_by_a_call() {
        let answer = || Step::Call(vec![(TOOL, json!({"text": "It says one."}))]);
        let (offered, seen, _f) = with_plans(true, answer()).await;
        assert_eq!(offered, [false, false, false, true, true, true]);
        // From then on it looks like any other answer.
        assert!(
            seen.contains("It says one.") && !seen.contains(TOOL),
            "{seen}"
        );
    }

    #[test]
    fn an_answer_is_found_in_data() {
        let whole = r#"{"final_answer": "It \"works\" now.", "tasks": []}"#;
        let broken = "```json\n{\n  \"tasks\": [],\n  \"final_answer\" : \"It \\\"works\\\" now.\"} <note>\n";
        for text in [whole, broken] {
            assert_eq!(
                in_data(text).as_deref(),
                Some("It \"works\" now."),
                "{text}"
            );
        }
        for text in [
            PLAN,
            r#"{"final_answer": "It wor"#,
            r#"{"final_answer": ""}"#,
            r#"It has "final_answer": "a""#,
        ] {
            assert_eq!(in_data(text), None, "{text}");
        }
    }

    #[tokio::test]
    async fn an_answer_as_data_ends_the_work() {
        let end = Step::Say(r#"{"final_answer": "It says one.", "tasks": []}"#);
        let (offered, seen, _f) = with_plans(false, end).await;
        assert_eq!(offered.len(), 6);
        assert!(
            seen.contains("It says one.") && !seen.contains(TOOL),
            "{seen}"
        );
    }

    #[tokio::test]
    async fn the_next_chat_knows_it_from_the_start() {
        let home = tempfile::tempdir().unwrap();
        for expected in [false, true] {
            let answer = Step::Call(vec![(TOOL, json!({"text": "It says one."}))]);
            let (offered, ..) = with_plans_in(Some(home.path()), true, answer).await;
            assert_eq!(offered[0], expected);
        }
    }

    #[tokio::test]
    async fn other_servers_do_not_get_the_tool() {
        let (offered, ..) = with_plans(false, Step::Say("It says one.")).await;
        assert!(!offered.contains(&true));
    }
}
