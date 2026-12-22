//! Asking the user a question with choices.

use async_trait::async_trait;
use pony_protocol::model::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, parse};

const MAX_CHOICES: usize = 4;

pub struct AskUser;

#[derive(Deserialize)]
struct Input {
    question: String,
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    label: String,
    #[serde(default)]
    explanation: String,
}

/// The engine answers the call itself, so this only runs if the user leaves it open.
struct Undecided;

impl Tool for AskUser {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "ask_user".into(),
            description: format!(
                "Asks the person one question and waits for the answer. Use it only if the answer \
                 changes what you do, and neither the project nor their message tells you. Do not \
                 use it to ask whether to go on. Give 2 to {MAX_CHOICES} choices, with the one you \
                 recommend first. The person can also answer in their own words."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "question": {"type": "string"},
                    "choices": {
                        "type": "array",
                        "minItems": 2,
                        "maxItems": MAX_CHOICES,
                        "items": {
                            "type": "object",
                            "properties": {
                                "label": {"type": "string", "description": "A few words"},
                                "explanation": {"type": "string", "description": "What it means, in one sentence"},
                            },
                            "required": ["label"],
                            "additionalProperties": false,
                        },
                    },
                },
                "required": ["question", "choices"],
                "additionalProperties": false,
            }),
        }
    }

    fn prepare(&self, input: Value, _: &ToolContext) -> Result<Prepared, String> {
        let input: Input = parse(input)?;
        let question = input.question.trim().to_owned();
        if question.is_empty() {
            return Err("The question is empty.".into());
        }
        if !(2..=MAX_CHOICES).contains(&input.choices.len()) {
            return Err(format!("Give 2 to {MAX_CHOICES} choices."));
        }
        let choices = input.choices.into_iter();
        let choices: Vec<_> = choices
            .map(|choice| (choice.label.trim().to_owned(), choice.explanation))
            .collect();
        if choices.iter().any(|(label, _)| label.is_empty()) {
            return Err("A choice has no label.".into());
        }
        let title = question.lines().next().unwrap_or_default().to_owned();
        let access = Access::Question { question, choices };
        Ok(Prepared::new(access, title, Undecided))
    }
}

#[async_trait]
impl Action for Undecided {
    async fn run(self: Box<Self>, _: &ToolContext, _: Running) -> ToolOutput {
        ToolOutput::ok("The person leaves this to you. Take the choice you recommend and go on.")
    }
}
