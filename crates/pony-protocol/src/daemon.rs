//! What clients and the background process say to each other.
//!
//! Each message is one line of JSON in the form of JSON-RPC 2.0. A client starts with
//! [`Request::Hello`]. Then it can send requests, and gets [`Notification`]s in between.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{AgentInfo, Command, Effort, EventEnvelope, Mode, Usage};

/// Changes when older clients can no longer talk to the process.
pub const PROTOCOL: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "method", content = "params")]
pub enum Request {
    /// The answer is a [`Welcome`].
    #[serde(rename = "hello")]
    Hello {
        protocol: u32,
        /// What the client is, such as `desktop`.
        client: String,
    },
    /// All sessions, also those that are only saved. The answer is a list of [`SessionInfo`], the
    /// most recently used first.
    #[serde(rename = "sessions/list")]
    List {
        /// Only the sessions of this project folder.
        #[serde(default)]
        cwd: Option<PathBuf>,
    },
    /// Starts a new session. The answer is its [`SessionInfo`].
    #[serde(rename = "sessions/start")]
    Start {
        cwd: PathBuf,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        effort: Option<Effort>,
        #[serde(default)]
        mode: Option<Mode>,
        /// Whether the session gets its own copy of the project.
        #[serde(default)]
        copy: bool,
    },
    /// Loads a saved session, if it is not loaded yet. The answer is its [`SessionInfo`].
    #[serde(rename = "sessions/open")]
    Open { session_id: String },
    /// Follows a session. The answer is a [`Missed`]. All later events come as notifications.
    #[serde(rename = "sessions/subscribe")]
    Subscribe {
        /// This can also be the identifier of a sub-agent of a session that is loaded.
        session_id: String,
        /// The number of the last event that the client has seen.
        #[serde(default)]
        after: u64,
    },
    #[serde(rename = "sessions/unsubscribe")]
    Unsubscribe { session_id: String },
    /// Sends a command to a session, or to a sub-agent of a session that is loaded. A sub-agent
    /// takes messages, interruptions and answers to approvals.
    #[serde(rename = "sessions/send")]
    Send {
        session_id: String,
        command: Command,
    },
    /// Copies a session and loads the copy. The answer is the [`SessionInfo`] of the copy.
    #[serde(rename = "sessions/branch")]
    Branch {
        session_id: String,
        #[serde(default)]
        name: Option<String>,
    },
    /// Marks a session as one that lists can leave out, or takes the mark away.
    #[serde(rename = "sessions/archive")]
    Archive { session_id: String, archived: bool },
    /// Stops the work of a session and unloads it. It stays saved.
    #[serde(rename = "sessions/close")]
    Close { session_id: String },
    /// What a new session in this folder would have. The answer is a [`ProjectInfo`].
    #[serde(rename = "project/info")]
    Project { cwd: PathBuf },
    /// Lets the settings in a project folder loosen permissions, or takes that back. It counts for
    /// sessions that are loaded from then on.
    #[serde(rename = "project/trust")]
    Trust { cwd: PathBuf, trusted: bool },
    /// Stops all sessions and ends the process.
    #[serde(rename = "shutdown")]
    Shutdown {},
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Welcome {
    pub protocol: u32,
    pub version: String,
    /// The program that runs, and a mark that differs after an update of it.
    pub program: PathBuf,
    pub build: String,
    pub pid: u32,
    /// Whether a session works, or runs commands in the background.
    pub busy: bool,
}

/// The events that a client had not seen when it subscribed.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Missed {
    pub events: Vec<EventEnvelope>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "method", content = "params")]
pub enum Notification {
    /// Something happened in a session that the client subscribed to.
    #[serde(rename = "event")]
    Event(EventEnvelope),
    /// A session was loaded, changed or unloaded. Every client gets this for every session.
    #[serde(rename = "sessions/changed")]
    SessionChanged(SessionInfo),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    #[default]
    Idle,
    Working,
    /// A call waits for approval.
    NeedsYou,
}

/// A session, as a list shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SessionInfo {
    pub session_id: String,
    /// The project folder.
    pub cwd: PathBuf,
    /// The folder with the session's own copy of the project. `None` if it works in the project
    /// itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<PathBuf>,
    pub name: Option<String>,
    /// The start of the first message.
    pub preview: String,
    pub created_ms: u64,
    pub updated_ms: u64,
    /// Whether the background process holds the session. If not, it has to be opened first.
    pub loaded: bool,
    pub archived: bool,
    pub state: SessionState,
    pub model: String,
    pub effort: Effort,
    pub mode: Mode,
    pub usage: Usage,
    pub cost_usd: f64,
    /// Whether a model without a known price was used, so that the cost is too low.
    pub cost_incomplete: bool,
    /// How many tokens the conversation has.
    pub context_tokens: u64,
    /// How many tokens the model can take, once that is known.
    pub context_limit: Option<u64>,
    pub agents: Vec<AgentInfo>,
    /// Empty if the session is not loaded, because such commands end with it.
    pub background: Vec<BackgroundCommand>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackgroundCommand {
    pub id: usize,
    pub title: String,
    /// How it ended. `None` while it runs.
    pub end: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ProjectInfo {
    pub cwd: PathBuf,
    /// `None` if the settings have to name a model and do not.
    pub model: Option<String>,
    pub effort: Effort,
    /// The models that Pony knows. A provider can have others.
    pub models: Vec<ModelChoice>,
    pub skills: Vec<SkillChoice>,
    pub trusted: bool,
    /// Whether commands run in a sandbox.
    pub sandboxed: bool,
    pub network_blocked: bool,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ModelChoice {
    pub id: String,
    pub name: String,
    pub efforts: Vec<Effort>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct SkillChoice {
    pub name: String,
    pub description: String,
}
