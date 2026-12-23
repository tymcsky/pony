//! What clients and the background process say to each other.
//!
//! Each message is one line of JSON in the form of JSON-RPC 2.0. A client starts with
//! [`Request::Hello`]. Then it can send requests, and gets [`Notification`]s in between.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{AgentInfo, Command, Effort, EventEnvelope, FileData, Mode, Usage};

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
        /// The [`Project`] that it belongs to. The one of the folder if it is missing.
        #[serde(default)]
        project: Option<String>,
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
    /// What a command in the background has printed. The answer is a [`CommandOutput`].
    #[serde(rename = "sessions/output")]
    Output {
        session_id: String,
        /// The one of a [`BackgroundCommand`].
        id: usize,
        /// The `printed` of the answer before. If nothing came since then, there is no text.
        #[serde(default)]
        seen: Option<usize>,
    },
    /// What fills the context of a session. The answer is a [`ContextUse`].
    #[serde(rename = "sessions/context")]
    Context { session_id: String },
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
    /// Puts sessions into a [`Project`], or into the one of their folder if none is named. They
    /// keep their folder.
    #[serde(rename = "sessions/move")]
    Move {
        session_ids: Vec<String>,
        #[serde(default)]
        project: Option<String>,
    },
    /// Stops the work of a session and unloads it. It stays saved.
    #[serde(rename = "sessions/close")]
    Close { session_id: String },
    /// The projects that the user has set up. The answer is a list of [`Project`].
    #[serde(rename = "projects/list")]
    Projects {},
    /// Adds a project, or changes one. The first that the user makes for a folder takes the place
    /// of the one that Pony made there. The answer is the [`Project`].
    #[serde(rename = "projects/save")]
    SaveProject {
        /// The project to change. A new one if it is missing.
        #[serde(default)]
        id: Option<String>,
        project: ProjectText,
    },
    /// Deletes a project with its files, and pauses its scheduled tasks. The folder that it works
    /// in stays as it is, and its sessions go to the archive.
    #[serde(rename = "projects/delete")]
    DeleteProject { id: String },
    /// Adds a file that all sessions of a project can read, in place of one with the same name.
    /// The answer is the [`Project`].
    #[serde(rename = "projects/add_file")]
    AddProjectFile { id: String, file: FileData },
    /// Deletes a file or an artifact. The answer is the [`Project`].
    #[serde(rename = "projects/delete_file")]
    DeleteProjectFile {
        id: String,
        /// The one of a [`ProjectFile`].
        path: String,
    },
    /// What a new session in this folder would have. The answer is a [`ProjectInfo`].
    #[serde(rename = "project/info")]
    Project { cwd: PathBuf },
    /// Lets the settings in a project folder loosen permissions, or takes that back. It counts for
    /// sessions that are loaded from then on.
    #[serde(rename = "project/trust")]
    Trust { cwd: PathBuf, trusted: bool },
    /// The user's settings file. The answer is a [`SettingsInfo`].
    #[serde(rename = "settings/read")]
    ReadSettings {},
    /// Changes single settings, and leaves everything else in the file as it is. The answer is the
    /// new [`SettingsInfo`]. New sessions have the new settings, and so has a session that is opened
    /// again while it is idle.
    #[serde(rename = "settings/change")]
    ChangeSettings {
        /// The version that the changes are based on.
        version: String,
        changes: Vec<SettingChange>,
    },
    /// Replaces the text of the settings file. The answer is the new [`SettingsInfo`].
    #[serde(rename = "settings/write")]
    WriteSettings { version: String, text: String },
    /// Which API keys there are. The answer is a list of [`KeyInfo`].
    #[serde(rename = "settings/keys")]
    Keys {},
    /// Saves an API key in the system's credential store, or deletes it. The answer is the new list
    /// of [`KeyInfo`].
    #[serde(rename = "settings/save_key")]
    SaveKey {
        /// The one of a [`KeyInfo`].
        service: String,
        /// `None` deletes it.
        #[serde(default)]
        key: Option<String>,
    },
    /// Asks a server which models it has. The answer is a [`ServerInfo`].
    #[serde(rename = "settings/check_server")]
    CheckServer {
        /// `anthropic` or `openai`, as in the settings.
        #[serde(default)]
        provider: Option<String>,
        #[serde(default)]
        base_url: Option<String>,
        #[serde(default)]
        api_key_env: Option<String>,
        /// A key to try before it is saved. Without it, the saved one is used.
        #[serde(default)]
        key: Option<String>,
    },
    /// Connects to an MCP server of the settings. The answer is the list of the names of its tools.
    #[serde(rename = "settings/check_mcp")]
    CheckMcp { name: String },
    /// Opens the browser for a sign-in to an MCP server, and waits until it is done.
    #[serde(rename = "settings/mcp_sign_in")]
    McpSignIn { name: String },
    /// Forgets the sign-in to an MCP server.
    #[serde(rename = "settings/mcp_sign_out")]
    McpSignOut { name: String },
    /// The agents that the user or a project describes. The answer is an [`AgentFiles`].
    #[serde(rename = "settings/agents")]
    Agents {
        #[serde(default)]
        cwd: Option<PathBuf>,
    },
    /// Saves an agent of the user. The answer is the new [`AgentFiles`].
    #[serde(rename = "settings/save_agent")]
    SaveAgent {
        /// The file to change. A new one if it is missing.
        #[serde(default)]
        file: Option<PathBuf>,
        agent: AgentText,
    },
    #[serde(rename = "settings/delete_agent")]
    DeleteAgent { file: PathBuf },
    /// The models that Pony can start on this computer. The answer is a [`LocalStatus`].
    #[serde(rename = "local/status")]
    LocalStatus {},
    /// Starts the server of a model, in place of the one that runs at its address.
    #[serde(rename = "local/start")]
    LocalStart { name: String },
    /// Stops the server at the address of a model.
    #[serde(rename = "local/stop")]
    LocalStop { name: String },
    /// The end of what the server of a model wrote, as text.
    #[serde(rename = "local/log")]
    LocalLog { name: String },
    /// Model files that are probably meant for new models. The answer is a list of [`ModelFile`].
    #[serde(rename = "local/files")]
    LocalFiles {},
    /// Finds the command that starts a server in a script, or in a text. The answer is a
    /// [`ServerCommand`].
    #[serde(rename = "local/read_command")]
    LocalReadCommand {
        #[serde(default)]
        script: Option<PathBuf>,
        #[serde(default)]
        text: String,
    },
    /// Whether phones can reach this computer, and which ones. The answer is a [`PhoneStatus`].
    #[serde(rename = "phones/status")]
    Phones {},
    /// Lets paired phones reach this computer, or stops that. The answer is the new
    /// [`PhoneStatus`].
    #[serde(rename = "phones/enable")]
    EnablePhones { enabled: bool },
    /// Makes a link that pairs one phone. It takes the place of an earlier one. The answer is a
    /// [`PhoneLink`].
    #[serde(rename = "phones/pair")]
    PairPhone {},
    /// Forgets a phone. The answer is the new [`PhoneStatus`].
    #[serde(rename = "phones/remove")]
    RemovePhone { id: String },
    /// The tasks that start sessions at set times. The answer to this and to the other requests
    /// about them is the list of [`ScheduledTask`].
    #[serde(rename = "schedule/list")]
    Schedule {},
    /// Adds a task, or changes one.
    #[serde(rename = "schedule/save")]
    SaveTask {
        /// The task to change. A new one if it is missing.
        #[serde(default)]
        id: Option<String>,
        task: TaskText,
    },
    /// Pauses a task, or lets it go on with the next time that is still to come.
    #[serde(rename = "schedule/enable")]
    EnableTask { id: String, enabled: bool },
    /// Runs a task at once, in addition to its times.
    #[serde(rename = "schedule/run")]
    RunTask { id: String },
    /// Removes a task. The sessions that it started stay.
    #[serde(rename = "schedule/delete")]
    DeleteTask { id: String },
    /// The changes in a project. A client on this computer looks at the files by itself, so these
    /// are for the others.
    #[serde(rename = "workspace/changes")]
    Changes {
        cwd: PathBuf,
        /// `uncommitted` or `branch`.
        scope: String,
    },
    #[serde(rename = "workspace/list")]
    ListFolder { cwd: PathBuf, path: String },
    #[serde(rename = "workspace/read")]
    ReadFile { cwd: PathBuf, path: String },
    #[serde(rename = "workspace/find")]
    FindFiles { cwd: PathBuf, query: String },
    /// Looks at the pull request of a session's branch. The answer is a [`PullStatus`], or nothing
    /// if the project is not on GitHub. Later changes come with the [`SessionInfo`].
    #[serde(rename = "pulls/look")]
    LookAtPull { session_id: String },
    /// Chooses what Pony does about the pull request by itself. The answer is the new
    /// [`PullStatus`].
    #[serde(rename = "pulls/follow")]
    FollowPull {
        session_id: String,
        /// Whether the agent fixes failed checks, review comments and conflicts. Pony pushes that.
        /// `None` leaves it as it is.
        #[serde(default)]
        fix: Option<bool>,
        /// Whether Pony merges once everything is ready.
        #[serde(default)]
        merge: Option<bool>,
    },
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
    Event(Box<EventEnvelope>),
    /// A session was loaded, changed or unloaded. Every client gets this for every session.
    #[serde(rename = "sessions/changed")]
    SessionChanged(Box<SessionInfo>),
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
    /// The [`Project`] that it belongs to. That can be deleted by now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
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
    /// `None` if the project is not on GitHub, or as long as that is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<PullStatus>,
}

/// What is known about the pull request of a session's branch.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PullStatus {
    /// Whether the main branch is checked out, which has no pull request.
    pub on_main: bool,
    pub pull: Option<PullRequest>,
    /// Why Pony could not look, as a message for the user.
    pub problem: Option<String>,
    /// What Pony last did about the pull request, or why it waits.
    pub note: Option<String>,
    /// Whether the agent fixes failed checks, review comments and conflicts.
    pub fix: bool,
    /// Whether Pony merges once everything is ready.
    pub merge: bool,
    /// Whether the agent works on such a fix now.
    pub fixing: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub url: String,
    /// The branch that it goes into.
    pub base: String,
    pub state: PullState,
    pub checks: Vec<Check>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PullState {
    Merged,
    Closed,
    Draft,
    /// It cannot be merged, because the other branch changed in the same places.
    Conflicts,
    /// A check has failed. Others may still run.
    Failing,
    /// Checks still run.
    Checking,
    ChangesRequested,
    /// The repository wants the latest state of the other branch in it first.
    Behind,
    /// The repository wants something else first, such as an approval.
    Blocked,
    Ready,
    /// GitHub has not found out yet.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Check {
    pub name: String,
    pub state: CheckState,
    pub url: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    Waiting,
    Passed,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackgroundCommand {
    pub id: usize,
    pub title: String,
    /// How it ended. `None` while it runs.
    pub end: Option<String>,
}

/// What a command in the background has printed so far.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CommandOutput {
    /// The end of it. `None` if the client has it already.
    pub text: Option<String>,
    /// How many bytes the command printed in all.
    pub printed: usize,
    /// Whether the start is missing in `text`.
    pub is_cut: bool,
    /// How the command ended. `None` while it runs.
    pub end: Option<String>,
}

/// What fills the context of a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ContextUse {
    /// How many tokens the conversation has.
    pub used: u64,
    /// How many tokens the model can take, once that is known.
    pub limit: Option<u64>,
    /// The largest first. Servers only say how many tokens there are in all, so how they are shared
    /// out is an estimate from the length of the texts.
    pub parts: Vec<ContextPart>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ContextPart {
    pub name: String,
    pub tokens: u64,
}

/// What the user sets for a project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProjectText {
    pub name: String,
    /// The folder that its sessions work in.
    pub cwd: PathBuf,
    /// What each new session is told.
    #[serde(default)]
    pub instructions: String,
    /// The rest is how new sessions start. `None` for what counts without a project.
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<Effort>,
    #[serde(default)]
    pub mode: Option<Mode>,
    /// Whether each session gets its own copy of the folder.
    #[serde(default)]
    pub copy: bool,
}

/// A project of the user, which groups sessions and what they share.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Project {
    pub id: String,
    #[serde(flatten)]
    pub text: ProjectText,
    pub created_ms: u64,
    /// Where its files are. This is not the folder that the sessions work in.
    pub folder: PathBuf,
    pub files: Vec<ProjectFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProjectFile {
    /// From the folder of the project, with `/`.
    pub path: String,
    pub name: String,
    pub bytes: u64,
    pub changed_ms: u64,
    /// Whether the agent saved it as an artifact. Otherwise the user added it.
    pub by_pony: bool,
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

/// The user's own settings file.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct SettingsInfo {
    pub path: PathBuf,
    pub text: String,
    /// Differs after each change of the file.
    pub version: String,
    /// What is set in the file, in its own structure.
    pub values: Value,
    /// Why Pony cannot use the file.
    pub problem: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct SettingChange {
    /// The names on the way to the setting, such as `agents` and `model`.
    pub path: Vec<String>,
    /// `null` removes it, so that the default counts.
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct KeyInfo {
    /// `anthropic`, `openai`, or `server` and an address.
    pub service: String,
    /// Where the key comes from that is used now.
    pub source: KeySource,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum KeySource {
    None,
    /// The system's credential store.
    Saved,
    Variable {
        name: String,
    },
}

/// What a server says about itself.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ServerInfo {
    /// Empty if it has no list.
    pub models: Vec<String>,
    /// How many tokens one conversation can have, if it says so.
    pub context: Option<u64>,
    /// How many requests it takes at once.
    pub slots: Option<u64>,
    /// The file of the model, which only llama-server names.
    pub model_file: Option<String>,
}

/// An agent of the user, as its file describes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AgentText {
    pub name: String,
    pub description: String,
    pub instructions: String,
    /// `None` for the one of all agents.
    pub model: Option<String>,
    /// `None` for all tools.
    pub tools: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AgentFile {
    pub file: PathBuf,
    #[serde(flatten)]
    pub agent: AgentText,
    /// Whether it is in Pony's own folder. Pony does not change the files of others.
    pub editable: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct AgentFiles {
    pub agents: Vec<AgentFile>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LocalState {
    Stopped,
    /// The model is being loaded.
    Starting,
    Running,
}

/// A model with a server that Pony can start.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct LocalModel {
    pub name: String,
    pub url: String,
    pub state: LocalState,
    /// How many tokens one conversation can have, while it runs.
    pub context: Option<u64>,
    /// How many conversations it works on at once, while it runs.
    pub slots: Option<u64>,
    /// What runs at its address instead of it.
    pub instead: Option<String>,
    /// Why it ended by itself.
    pub problem: Option<String>,
    /// The names that its server has, if it runs but has no model with the name in the settings.
    pub offers: Option<Vec<String>>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct LocalStatus {
    pub models: Vec<LocalModel>,
    /// Where llama-server is, if Pony finds it.
    pub llama_server: Option<PathBuf>,
    pub gpu: Option<Gpu>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Gpu {
    pub name: String,
    pub used_mb: u64,
    pub total_mb: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ModelFile {
    pub name: String,
    pub path: PathBuf,
    pub bytes: u64,
}

/// What Pony makes of a command that starts a server.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ServerCommand {
    /// Where a name for the model can come from: a file, or the name that the server has for it.
    pub name: String,
    /// The table of the model for the settings.
    pub table: Value,
    /// What the user should know about this server.
    pub notes: Vec<String>,
}

/// The phones that can use Pony on this computer.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct PhoneStatus {
    pub enabled: bool,
    /// Whether phones in other networks find this computer.
    pub reachable: bool,
    /// Why phones cannot connect, although that is on.
    pub problem: Option<String>,
    pub phones: Vec<PhoneInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PhoneInfo {
    pub id: String,
    pub name: String,
    pub paired_ms: u64,
    /// When it was connected last.
    pub seen_ms: u64,
    pub connected: bool,
}

/// What a phone scans to be paired.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct PhoneLink {
    pub link: String,
    /// The link as a QR code: one text for each row, with `1` for each dark square.
    pub code: Vec<String>,
    /// It works once, and only until then.
    pub expires_ms: u64,
}

/// What a scheduled task does, and when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TaskText {
    /// The sessions of the task get this name.
    pub name: String,
    /// The message that each session starts with.
    pub prompt: String,
    pub cwd: PathBuf,
    /// The [`Project`] that the sessions belong to.
    #[serde(default)]
    pub project: Option<String>,
    pub when: When,
    /// `None` for the one of the project.
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<Effort>,
    #[serde(default)]
    pub mode: Mode,
    /// Whether each session gets its own copy of the project.
    #[serde(default)]
    pub copy: bool,
    /// Whether Pony may start the model if it is on this computer and does not run. Otherwise the
    /// task waits until the user has started it.
    #[serde(default)]
    pub start_model: bool,
}

/// When a task runs, in the time of this computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum When {
    Once {
        /// Such as `2026-12-24T09:00`.
        at: String,
    },
    Daily {
        /// Such as `09:00`.
        time: String,
        /// Empty for all days.
        #[serde(default)]
        days: Vec<Day>,
    },
    Every {
        minutes: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Day {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ScheduledTask {
    pub id: String,
    pub task: TaskText,
    pub enabled: bool,
    /// `None` if it is paused, or if there is no other time.
    pub next_ms: Option<u64>,
    /// Why it has not started yet, although its time has come.
    pub waits: Option<String>,
    /// The latest ones, the last one first.
    pub runs: Vec<TaskRun>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TaskRun {
    pub at_ms: u64,
    /// `None` if there is no session, because of `problem`.
    pub session_id: Option<String>,
    pub problem: Option<String>,
}
