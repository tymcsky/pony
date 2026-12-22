//! The contract between the Poney engine and its clients.
//!
//! A client sends [`Command`]s and draws the [`EventEnvelope`]s it gets back. Three things nest: a
//! thread is one conversation, a turn is one request and all the work that follows it, and an
//! [`Item`] is one visible piece of that work.
//!
//! Every event has a sequence number, so a client that lost its connection can ask for everything
//! after the last number it saw.

pub mod model;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use model::{Effort, ImageData, Usage};

/// Returns a new identifier. Identifiers sort by creation time.
pub fn new_id() -> String {
    uuid::Uuid::now_v7().simple().to_string()
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Something a client asks the engine to do.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// Starts a turn, or steers the one that is running.
    SendMessage {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<ImageData>,
    },
    /// Stops the running turn.
    Interrupt,
    /// Answers an approval request. The first answer wins.
    ResolveApproval {
        approval_id: String,
        decision: Decision,
    },
    /// Changes the model or the effort from the next request on.
    Configure {
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        effort: Option<Effort>,
    },
    Rename {
        name: String,
    },
}

/// The answer to an approval request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Decision {
    Allow,
    /// Allows this call, and calls like it, until the session is closed.
    AllowForSession,
    Deny {
        #[serde(default)]
        reason: Option<String>,
    },
}

/// An event with its place in the thread's history.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct EventEnvelope {
    pub thread_id: String,
    pub seq: u64,
    pub at_ms: u64,
    pub event: Event,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    ThreadStarted {
        cwd: String,
        model: String,
        effort: Effort,
        resumed: bool,
    },
    ThreadRenamed {
        name: String,
    },
    ThreadConfigured {
        model: String,
        effort: Effort,
    },
    TurnStarted {
        turn_id: String,
    },
    ItemStarted {
        item: Item,
    },
    /// More text for an item that has started. Deltas are not kept in the session log.
    ItemDelta {
        item_id: String,
        text: String,
    },
    /// The final form of an item. It replaces everything that was streamed for it.
    ItemCompleted {
        item: Item,
    },
    /// What the model is doing while there is nothing to read yet, such as writing a tool call.
    Activity {
        message: String,
    },
    /// A tool call waits for an answer. Its item starts once it was allowed.
    ApprovalRequested {
        approval: Approval,
    },
    ApprovalResolved {
        approval_id: String,
        decision: Decision,
    },
    /// The usage of one model request.
    UsageUpdated {
        model: String,
        usage: Usage,
        /// `None` if the price of the model is not known.
        cost_usd: Option<f64>,
    },
    Notice {
        level: NoticeLevel,
        message: String,
    },
    TurnCompleted {
        turn_id: String,
        status: TurnStatus,
        usage: Usage,
        cost_usd: Option<f64>,
    },
}

impl Event {
    /// Whether the event is worth keeping once it has been shown.
    pub fn is_durable(&self) -> bool {
        !matches!(self, Event::ItemDelta { .. } | Event::Activity { .. })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TurnStatus {
    Completed,
    Interrupted,
    Failed { message: String },
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Item {
    pub id: String,
    #[serde(flatten)]
    pub kind: ItemKind,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ItemKind {
    UserMessage {
        text: String,
        images: usize,
    },
    AgentMessage {
        text: String,
    },
    Reasoning {
        text: String,
    },
    ToolCall {
        tool: String,
        /// One line that says what the call does, such as `cargo test`.
        title: String,
        input: Value,
        status: ToolStatus,
        output: String,
        /// A unified diff, for a call that changes a file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diff: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Running,
    Succeeded,
    Failed,
    Denied,
    Cancelled,
}

/// A tool call that waits for the user.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Approval {
    pub id: String,
    pub item_id: String,
    pub tool: String,
    pub title: String,
    /// Exactly what would run or change: the whole command, or the diff.
    pub detail: String,
    /// Why the call was not allowed automatically.
    pub reason: String,
    /// What [`Decision::AllowForSession`] would allow. `None` if it is not offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_scope: Option<String>,
}

/// The JSON Schema of everything that crosses the protocol.
pub fn schema() -> Value {
    serde_json::json!({
        "command": schemars::schema_for!(Command),
        "event": schemars::schema_for!(EventEnvelope),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_round_trip_through_json() {
        let event = EventEnvelope {
            thread_id: "t".into(),
            seq: 7,
            at_ms: 1,
            event: Event::ItemCompleted {
                item: Item {
                    id: "i".into(),
                    kind: ItemKind::ToolCall {
                        tool: "shell".into(),
                        title: "ls".into(),
                        input: serde_json::json!({"command": "ls"}),
                        status: ToolStatus::Succeeded,
                        output: "a\n".into(),
                        diff: None,
                    },
                },
            },
        };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["event"]["type"], "item_completed");
        assert_eq!(json["event"]["item"]["kind"], "tool_call");
        let back: EventEnvelope = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(serde_json::to_value(back).unwrap(), json);
    }

    #[test]
    fn schema_covers_both_directions() {
        let schema = schema();
        assert!(schema["command"]["oneOf"].is_array());
        assert!(schema["event"]["properties"]["seq"].is_object());
    }
}
