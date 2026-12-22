//! The tools with which a thread uses its agents.

use std::sync::{Arc, atomic::Ordering};

use async_trait::async_trait;
use pony_protocol::{AgentState, model::ToolSpec};
use pony_tools::{Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, clip, parse};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Agent, Agents, Kind, MAX_ANSWER_BYTES};
use crate::Approvals;

pub const NAMES: [&str; 3] = ["agent", "message_agent", "stop_agent"];

pub fn all(agents: &Arc<Agents>) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(StartAgent(agents.clone())),
        Arc::new(MessageAgent(agents.clone())),
        Arc::new(StopAgent(agents.clone())),
    ]
}

struct StartAgent(Arc<Agents>);

#[derive(Deserialize)]
struct StartInput {
    name: String,
    task: String,
    kind: Option<String>,
    #[serde(default)]
    background: bool,
}

struct Start {
    agents: Arc<Agents>,
    name: String,
    task: String,
    kind: String,
    background: bool,
}

impl Tool for StartAgent {
    fn spec(&self) -> ToolSpec {
        let more = match self.0.roles.list() {
            list if list.is_empty() => list,
            list => format!(" The person has added these kinds:{list}"),
        };
        ToolSpec {
            name: "agent".into(),
            description: "Gives a task to another agent, which works on it alone and returns only \
                          its final answer. Use it without being asked: to read or search through \
                          many files, to find out something that takes many tries, and to do parts \
                          of the work in different files at the same time. For agents that work at \
                          the same time, make several calls in one reply. Do a small change or a \
                          quick look yourself."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "A short new name, such as parser-review",
                    },
                    "task": {
                        "type": "string",
                        "description": "Everything it needs to know, because it does not see this \
                                        conversation: the goal, the paths, and what to answer.",
                    },
                    "kind": {
                        "enum": self.0.kinds(),
                        "description": format!("explore only reads, and is the default. work can also \
                                        change files. If possible, it does so in a copy of the \
                                        project, and its changes are merged into the project when \
                                        it is done. Give agents that work at the same time \
                                        different files.{more}"),
                    },
                    "background": {
                        "type": "boolean",
                        "description": "Go on without waiting. You get the answer in a note later, \
                                        so do not ask for it.",
                    },
                },
                "required": ["name", "task"],
                "additionalProperties": false,
            }),
        }
    }

    // Agents may work at the same time. Those that change something wait for each other.
    fn is_read_only(&self) -> bool {
        true
    }

    fn prepare(&self, input: Value, _: &ToolContext) -> Result<Prepared, String> {
        let input: StartInput = parse(input)?;
        let name = input.name.trim().to_owned();
        let valid = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
        if name.is_empty() || name.len() > 40 || !name.chars().all(valid) {
            return Err("The name may only have letters, digits and hyphens, up to 40.".into());
        }
        if input.task.trim().is_empty() {
            return Err("The task is empty.".into());
        }
        let kind = input.kind.unwrap_or_else(|| Kind::Explore.as_str().into());
        if self.0.kind(&kind).is_none() {
            let kinds = self.0.kinds().join(", ");
            return Err(format!("There is no kind {kind}. The kinds are: {kinds}."));
        }
        let first = input.task.trim().lines().next().unwrap_or_default();
        let title = format!("Agent {name}: {first}");
        Ok(Prepared::new(
            Access::Nothing,
            title,
            Start {
                agents: self.0.clone(),
                name,
                task: input.task,
                kind,
                background: input.background,
            },
        ))
    }
}

#[async_trait]
impl Action for Start {
    async fn run(self: Box<Self>, context: &ToolContext, running: Running) -> ToolOutput {
        match self.agents.start(&self.name, &self.kind, &self.task) {
            Err(message) => ToolOutput::error(message),
            Ok(agent) => {
                let wait = !self.background;
                answer(&self.agents, &agent, wait, context, &running).await
            }
        }
    }
}

struct MessageAgent(Arc<Agents>);

#[derive(Deserialize)]
struct MessageInput {
    name: String,
    message: String,
    #[serde(default)]
    background: bool,
}

struct Message {
    agents: Arc<Agents>,
    agent: Arc<Agent>,
    text: String,
    background: bool,
}

impl Tool for MessageAgent {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "message_agent".into(),
            description:
                "Tells one of your agents something and returns its next answer. An agent \
                          that is done still knows its task and what it found, so use this for a \
                          question about its answer or for more work on the same thing. One \
                          that still works, or has not begun, gets the message too. Use that, in \
                          the background, to pass on what another agent found."
                    .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string"},
                    "message": {"type": "string"},
                    "background": {
                        "type": "boolean",
                        "description": "Go on without waiting for the answer",
                    },
                },
                "required": ["name", "message"],
                "additionalProperties": false,
            }),
        }
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn prepare(&self, input: Value, _: &ToolContext) -> Result<Prepared, String> {
        let input: MessageInput = parse(input)?;
        let agent = self.0.find(&input.name)?;
        if input.message.trim().is_empty() {
            return Err("The message is empty.".into());
        }
        let first = input.message.trim().lines().next().unwrap_or_default();
        Ok(Prepared::new(
            Access::Nothing,
            format!("To agent {}: {first}", input.name),
            Message {
                agents: self.0.clone(),
                agent,
                text: input.message,
                background: input.background,
            },
        ))
    }
}

#[async_trait]
impl Action for Message {
    async fn run(self: Box<Self>, context: &ToolContext, running: Running) -> ToolOutput {
        match self.agents.tell(&self.agent, &self.text, false) {
            Err(message) => ToolOutput::error(message),
            Ok(()) => {
                let wait = !self.background;
                answer(&self.agents, &self.agent, wait, context, &running).await
            }
        }
    }
}

/// Waits for what an agent answers. The user, or a turn that is stopped, ends the wait.
async fn answer(
    agents: &Agents,
    agent: &Agent,
    wait: bool,
    context: &ToolContext,
    running: &Running,
) -> ToolOutput {
    if !wait {
        // Without a user, Pony ends with the parent's turn, so that has to go on until then.
        if agents.base().approvals == Approvals::Decline {
            agent.awaited.store(true, Ordering::Relaxed);
        }
        return ToolOutput::ok("It works in the background now. You get its answer in a note.");
    }
    let mut report = agent.report.subscribe();
    let mut user = agents.user_waits.subscribe();
    let mut finished = agents.finished.subscribe();
    let another = async {
        let _ = finished.changed().await;
        tokio::time::sleep(agents.grace).await;
    };
    let stopped = tokio::select! {
        biased;
        _ = report.wait_for(Option::is_some) => false,
        () = running.cancel.cancelled() => true,
        _ = user.wait_for(|waits| *waits) => {
            return ToolOutput::ok(
                "The person wrote something, so you no longer wait for this agent. It goes on in \
                 the background, and you get its answer in a note.",
            );
        }
        () = another => {
            agent.awaited.store(true, Ordering::Relaxed);
            // It may have finished just now.
            if agent.report.borrow().is_none() {
                return ToolOutput::ok(
                    "It is not done yet, but another agent is. You get its answer in a note.",
                );
            }
            false
        }
    };
    if stopped {
        agent.stop.lock().unwrap().cancel();
        let _ = report.wait_for(Option::is_some).await;
    }
    let Some(report) = agent.take_report() else {
        return ToolOutput::error("The agent gave no answer.");
    };
    let text = clip(
        &agent.for_parent(&report),
        context.result_limit(MAX_ANSWER_BYTES),
    );
    match report.state {
        AgentState::Done => ToolOutput::ok(text),
        _ => ToolOutput::error(text),
    }
}

struct StopAgent(Arc<Agents>);

#[derive(Deserialize)]
struct StopInput {
    name: String,
}

struct Stop(Arc<Agent>);

impl Tool for StopAgent {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "stop_agent".into(),
            description: "Stops one of your agents that is still working.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {"name": {"type": "string"}},
                "required": ["name"],
                "additionalProperties": false,
            }),
        }
    }

    fn prepare(&self, input: Value, _: &ToolContext) -> Result<Prepared, String> {
        let input: StopInput = parse(input)?;
        let agent = self.0.find(&input.name)?;
        let title = format!("Stop agent {}", input.name);
        Ok(Prepared::new(Access::Nothing, title, Stop(agent)))
    }
}

#[async_trait]
impl Action for Stop {
    async fn run(self: Box<Self>, _: &ToolContext, _: Running) -> ToolOutput {
        if !self.0.info().state.is_active() {
            return ToolOutput::ok("It was not working any more.");
        }
        self.0.stop.lock().unwrap().cancel();
        let mut report = self.0.report.subscribe();
        let _ = report.wait_for(Option::is_some).await;
        match self.0.take_report() {
            Some(report) => ToolOutput::ok(format!("Stopped. {}", report.text)),
            None => ToolOutput::ok("Stopped."),
        }
    }
}
