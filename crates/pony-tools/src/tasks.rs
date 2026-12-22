//! The task list that the model keeps for longer work.

use std::fmt::Write;

use async_trait::async_trait;
use pony_protocol::model::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, parse};

pub struct UpdateTasks;

#[derive(Deserialize)]
struct Input {
    tasks: Vec<Task>,
}

#[derive(Deserialize)]
struct Task {
    title: String,
    status: Status,
    /// Who does it. `None` if it is the model that keeps the list.
    agent: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Pending,
    InProgress,
    #[serde(alias = "completed")]
    Done,
}

struct Show(String);

impl Tool for UpdateTasks {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "update_tasks".into(),
            description: "Shows the person your list of steps. Use it for work with three or more \
                          steps: once at the start, and again when a step is done. Each call \
                          replaces the whole list. Do not use it for small requests."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tasks": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "title": {"type": "string"},
                                "status": {"enum": ["pending", "in_progress", "done"]},
                                "agent": {
                                    "type": "string",
                                    "description": "The name of the agent that does it, if it is \
                                                    not you.",
                                },
                            },
                            "required": ["title", "status"],
                            "additionalProperties": false,
                        },
                    },
                },
                "required": ["tasks"],
                "additionalProperties": false,
            }),
        }
    }

    fn prepare(&self, input: Value, _: &ToolContext) -> Result<Prepared, String> {
        let input: Input = parse(input)?;
        let done = input.tasks.iter().filter(|t| t.status == Status::Done);
        let title = format!("Tasks: {} of {} done", done.count(), input.tasks.len());
        let mut list = String::new();
        for task in &input.tasks {
            let mark = match task.status {
                Status::Pending => "○",
                Status::InProgress => "▶",
                Status::Done => "✓",
            };
            let title = task.title.replace('\n', " ");
            let agent = match task.agent.as_deref().map(str::trim) {
                None | Some("") => String::new(),
                Some(name) => format!(" (agent {})", name.replace('\n', " ")),
            };
            writeln!(list, "{mark} {title}{agent}").unwrap();
        }
        Ok(Prepared {
            access: Access::Nothing,
            title,
            diff: None,
            action: Box::new(Show(list)),
        })
    }
}

#[async_trait]
impl Action for Show {
    async fn run(self: Box<Self>, _: &ToolContext, _: Running) -> ToolOutput {
        ToolOutput::ok(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Project;

    #[tokio::test]
    async fn the_list_says_which_agent_does_a_task() {
        let tasks = json!({"tasks": [
            {"title": "Sound", "status": "in_progress", "agent": "sound"},
            {"title": "Menu", "status": "pending"},
            {"title": "Page", "status": "done", "agent": ""},
        ]});
        let output = Project::new(&[]).call(&UpdateTasks, tasks).await;
        assert_eq!(output.text, "▶ Sound (agent sound)\n○ Menu\n✓ Page\n");
    }
}
