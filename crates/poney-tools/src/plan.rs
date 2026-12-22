use async_trait::async_trait;
use poney_protocol::model::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, parse};

/// Shows a plan to the user. The engine leaves plan mode if they agree to it.
pub struct PresentPlan;

#[derive(Deserialize)]
struct Input {
    plan: String,
}

struct Agreed;

impl Tool for PresentPlan {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "present_plan".into(),
            description:
                "Only for plan mode. Shows your finished plan to the person and asks them \
                          to approve it. Once they do, plan mode ends and you carry the plan out."
                    .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "plan": {
                        "type": "string",
                        "description": "What you will change, file by file, and how you will check \
                                        it. Markdown.",
                    },
                },
                "required": ["plan"],
                "additionalProperties": false,
            }),
        }
    }

    fn prepare(&self, input: Value, _: &ToolContext) -> Result<Prepared, String> {
        let input: Input = parse(input)?;
        if input.plan.trim().is_empty() {
            return Err("The plan is empty.".into());
        }
        Ok(Prepared {
            access: Access::Plan(input.plan),
            title: "Plan".into(),
            diff: None,
            action: Box::new(Agreed),
        })
    }
}

#[async_trait]
impl Action for Agreed {
    async fn run(self: Box<Self>, _: &ToolContext, _: Running) -> ToolOutput {
        ToolOutput::ok("The person approved the plan. Plan mode is over, so carry it out now.")
    }
}
