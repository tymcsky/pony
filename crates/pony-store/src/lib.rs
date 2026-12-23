//! Append-only session logs.
//!
//! A session is one JSON Lines file. Nothing in it is ever rewritten: a rename or a model change
//! is one more record, and resuming reads the file from the top. A line that was cut off by a crash
//! is dropped.

use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use pony_protocol::{
    AgentInfo, Effort, Event, EventEnvelope, ItemKind, Mode, Usage,
    daemon::{SessionInfo, SessionState},
    model::{Block, Message, Role, ToolSpec},
    new_id, now_ms,
};
use serde::{Deserialize, Serialize};

const LOCK_TRIES: u32 = 10;
const LOCK_PAUSE: Duration = Duration::from_millis(30);

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("session storage failed: {0}")]
    Io(#[from] io::Error),
    #[error("no session matches `{0}`")]
    NotFound(String),
    #[error("`{0}` matches more than one session")]
    Ambiguous(String),
    #[error("session {0} is open in another Pony process")]
    InUse(String),
    #[error("the session has no turn {0}")]
    NoTurn(String),
    #[error("session file {path} is damaged at line {line}: {message}")]
    Damaged {
        path: PathBuf,
        line: usize,
        message: String,
    },
}

/// What a session was started with.
///
/// The system prompt and the tools are kept because replayed reasoning is only valid for exactly
/// the prompt it was produced with. A resumed session must therefore send the same ones.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionMeta {
    pub id: String,
    pub created_ms: u64,
    /// The project folder.
    pub cwd: PathBuf,
    /// The session's own copy of the project, if it works in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<CopyMeta>,
    pub model: String,
    pub effort: Effort,
    pub system: String,
    pub tools: Vec<ToolSpec>,
    /// Sessions from before the program was renamed have the old name.
    #[serde(alias = "poney_version")]
    pub pony_version: String,
    /// The session that this one works for, if it belongs to a sub-agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The project of the user that it belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyMeta {
    pub id: String,
    pub folder: PathBuf,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "record", rename_all = "snake_case")]
enum Record {
    Meta(SessionMeta),
    Message {
        message: Message,
    },
    Event {
        envelope: EventEnvelope,
    },
    /// The conversation goes on with only this message.
    Compact {
        message: Message,
    },
    /// The conversation goes on after its first `messages` messages. Older versions wrote this.
    Rewind {
        messages: usize,
    },
    /// The conversation goes on from where it was before a turn, also if it was summarized since.
    GoBack {
        turn_id: String,
    },
}

/// A session read back from disk.
#[derive(Clone, Debug)]
pub struct Session {
    pub meta: SessionMeta,
    pub name: Option<String>,
    pub messages: Vec<Message>,
    pub events: Vec<EventEnvelope>,
}

/// One line of a session list.
#[derive(Clone, Debug, Serialize)]
pub struct SessionSummary {
    pub id: String,
    pub cwd: PathBuf,
    pub model: String,
    pub name: Option<String>,
    /// The start of the first message.
    pub preview: String,
    pub updated_ms: u64,
    /// Set for the session of a sub-agent.
    pub parent: Option<String>,
}

/// The conversation while a log is read.
#[derive(Default)]
struct Conversation {
    messages: Vec<Message>,
    /// What each summary replaced.
    summarized: Vec<Vec<Message>>,
    turn_id: String,
    /// The turns, and how many summaries and messages there were before each of them.
    turns: Vec<(String, usize, usize)>,
}

impl Conversation {
    fn compact(&mut self, message: Message) {
        let old = std::mem::replace(&mut self.messages, vec![message]);
        self.summarized.push(old);
    }

    fn follow(&mut self, event: &Event) {
        match event {
            Event::TurnStarted { turn_id } => self.turn_id.clone_from(turn_id),
            Event::CheckpointSaved { .. } => {
                let turn_id = self.turn_id.clone();
                let turn = (turn_id, self.summarized.len(), self.messages.len());
                self.turns.push(turn);
            }
            _ => {}
        }
    }

    /// Returns whether the conversation still had this turn.
    fn go_back(&mut self, turn_id: &str) -> bool {
        let Some(at) = self.turns.iter().position(|(id, ..)| id == turn_id) else {
            return false;
        };
        let (_, summaries, messages) = self.turns[at];
        if summaries < self.summarized.len() {
            self.messages = self.summarized.swap_remove(summaries);
            self.summarized.truncate(summaries);
        }
        self.messages.truncate(messages);
        self.turns.truncate(at);
        true
    }
}

#[derive(Clone, Debug)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Store { dir: dir.into() }
    }

    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.jsonl"))
    }

    pub fn create(&self, meta: SessionMeta) -> Result<SessionWriter, StoreError> {
        create_private_dir(&self.dir)?;
        let lock = self.lock(&meta.id)?;
        let mut options = OpenOptions::new();
        options.append(true).create_new(true);
        private(&mut options);
        let file = options.open(self.path(&meta.id))?;
        let path = self.path(&meta.id);
        let mut writer = SessionWriter {
            file,
            path,
            cut_at: None,
            _lock: lock,
        };
        writer.append(&Record::Meta(meta))?;
        Ok(writer)
    }

    /// Opens a session to continue it.
    pub fn open(&self, id: &str) -> Result<(Session, SessionWriter), StoreError> {
        let id = self.resolve(id)?;
        let lock = self.lock(&id)?;
        let path = self.path(&id);
        let (mut session, valid_len) = read(&path)?;
        let file = OpenOptions::new().read(true).write(true).open(&path)?;
        // Drop a line that a crash cut off, so the next record starts on its own line.
        file.set_len(valid_len)?;
        drop(file);
        let file = OpenOptions::new().append(true).open(&path)?;
        let mut writer = SessionWriter {
            file,
            path,
            cut_at: None,
            _lock: lock,
        };
        if let Some(results) = answer_open_calls(&session.messages) {
            writer.message(&results)?;
            session.messages.push(results);
        }
        Ok((session, writer))
    }

    /// Copies a session, so that both can go on from here on their own. Returns the identifier of
    /// the copy.
    pub fn branch(&self, id: &str, name: Option<&str>) -> Result<String, StoreError> {
        let id = self.resolve(id)?;
        let path = self.path(&id);
        let (session, valid_len) = read(&path)?;
        let mut text = fs::read(&path)?;
        text.truncate(usize::try_from(valid_len).unwrap_or(usize::MAX));
        let new = new_id();
        let mut writer = self.create(SessionMeta {
            id: new.clone(),
            ..first_meta(&text).unwrap_or(session.meta)
        })?;
        for line in text.split_inclusive(|byte| *byte == b'\n').skip(1) {
            let mut record = serde_json::from_slice(line).map_err(io::Error::from)?;
            if let Record::Event { envelope } = &mut record {
                envelope.thread_id.clone_from(&new);
            }
            writer.append(&record)?;
        }
        // Two sessions with one name could not be told apart.
        let name = match (name, &session.name) {
            (Some(name), _) => Some(name.to_owned()),
            (None, Some(name)) => Some(self.free_name(name)?),
            (None, None) => None,
        };
        if let Some(name) = name {
            writer.event(&EventEnvelope {
                thread_id: new.clone(),
                seq: session.events.last().map_or(0, |event| event.seq) + 1,
                at_ms: now_ms(),
                event: Event::ThreadRenamed { name },
            })?;
        }
        Ok(new)
    }

    fn free_name(&self, name: &str) -> Result<String, StoreError> {
        let sessions = self.list()?;
        let is_free = |name: &String| sessions.iter().all(|s| s.name.as_ref() != Some(name));
        let mut names = (2..).map(|number| format!("{name} {number}"));
        Ok(names.find(is_free).unwrap_or_default())
    }

    pub fn read(&self, id: &str) -> Result<Session, StoreError> {
        Ok(read(&self.path(&self.resolve(id)?))?.0)
    }

    /// Finds the one session whose identifier or name is `query`, or whose identifier contains it.
    pub fn resolve(&self, query: &str) -> Result<String, StoreError> {
        // Mostly it is a whole identifier, and reading all sessions would take long.
        let is_plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        if query.chars().all(is_plain) && self.path(query).is_file() {
            return Ok(query.into());
        }
        let sessions = self.list()?;
        let exact = |s: &&SessionSummary| s.id == query || s.name.as_deref() == Some(query);
        let mut matches: Vec<_> = sessions.iter().filter(exact).collect();
        if matches.is_empty() && query.len() >= 4 {
            matches = sessions.iter().filter(|s| s.id.contains(query)).collect();
        }
        match matches.as_slice() {
            [] => Err(StoreError::NotFound(query.into())),
            [one] => Ok(one.id.clone()),
            _ => Err(StoreError::Ambiguous(query.into())),
        }
    }

    /// All sessions, most recently used first. Damaged files are left out.
    pub fn list(&self) -> Result<Vec<SessionSummary>, StoreError> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut sessions = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if path.extension().is_none_or(|e| e != "jsonl") {
                continue;
            }
            if let Ok((session, _)) = read(&path) {
                sessions.push(summarize(session));
            }
        }
        sessions.sort_by_key(|s| std::cmp::Reverse(s.updated_ms));
        Ok(sessions)
    }

    /// What a list shows about each session, most recently used first. Damaged files and the
    /// sessions of sub-agents are left out. `known` makes it faster to ask again.
    pub fn infos(&self, known: &mut KnownInfos) -> Result<Vec<SessionInfo>, StoreError> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut found = HashMap::new();
        for entry in entries {
            let path = entry?.path();
            if path.extension().is_none_or(|e| e != "jsonl") {
                continue;
            }
            // Windows only updates the entry of a folder when the file is closed.
            let Ok(file) = fs::metadata(&path) else {
                continue;
            };
            let state = (file.modified()?, file.len());
            let info = match known.0.remove(&path) {
                Some((known, info)) if known == state => info,
                _ => read(&path).ok().and_then(|(session, _)| {
                    let is_main = session.meta.parent.is_none();
                    is_main.then(|| info(&session))
                }),
            };
            found.insert(path, (state, info));
        }
        known.0 = found;
        let infos = known.0.values().filter_map(|(_, info)| info.clone());
        let mut infos: Vec<_> = infos.collect();
        infos.sort_by_key(|info| std::cmp::Reverse(info.updated_ms));
        Ok(infos)
    }

    /// Marks a session that is not open as one that lists can leave out, or takes the mark away.
    pub fn archive(&self, id: &str, archived: bool) -> Result<(), StoreError> {
        self.note(id, Event::ThreadArchived { archived })
    }

    /// Puts a session that is not open into a project of the user, or takes it out.
    pub fn move_to(&self, id: &str, project: Option<String>) -> Result<(), StoreError> {
        self.note(id, Event::ThreadMoved { project })
    }

    fn note(&self, id: &str, event: Event) -> Result<(), StoreError> {
        let (session, mut writer) = self.open(id)?;
        writer.event(&EventEnvelope {
            thread_id: session.meta.id,
            seq: session.events.last().map_or(0, |event| event.seq) + 1,
            at_ms: now_ms(),
            event,
        })
    }

    /// The most recent session that was started in `cwd`.
    pub fn latest_in(&self, cwd: &Path) -> Result<Option<String>, StoreError> {
        Ok(self
            .list()?
            .into_iter()
            .find(|s| s.cwd == cwd && s.parent.is_none())
            .map(|s| s.id))
    }

    fn lock(&self, id: &str) -> Result<File, StoreError> {
        // The lock is a separate file, because Windows would block readers of a locked log.
        let mut options = OpenOptions::new();
        options.create(true).truncate(false).write(true);
        private(&mut options);
        let file = options.open(self.dir.join(format!("{id}.lock")))?;
        // A program that is just being started can hold on to the lock of a closed session, until
        // it has let go of what it got from Pony.
        for _ in 0..LOCK_TRIES {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(fs::TryLockError::WouldBlock) => std::thread::sleep(LOCK_PAUSE),
                Err(fs::TryLockError::Error(error)) => return Err(error.into()),
            }
        }
        Err(StoreError::InUse(id.into()))
    }
}

/// What [`Store::infos`] found, and the state of the files at that time.
#[derive(Debug, Default)]
pub struct KnownInfos(HashMap<PathBuf, ((SystemTime, u64), Option<SessionInfo>)>);

/// What a list shows about a session that is not loaded.
pub fn info(session: &Session) -> SessionInfo {
    let mut info = SessionInfo {
        session_id: session.meta.id.clone(),
        cwd: session.meta.cwd.clone(),
        copy: session.meta.copy.as_ref().map(|copy| copy.folder.clone()),
        project: session.meta.project.clone(),
        name: session.name.clone(),
        preview: String::new(),
        created_ms: session.meta.created_ms,
        updated_ms: session.meta.created_ms,
        loaded: false,
        archived: false,
        state: SessionState::Idle,
        model: session.meta.model.clone(),
        effort: session.meta.effort,
        mode: Mode::default(),
        usage: Usage::default(),
        cost_usd: 0.0,
        cost_incomplete: false,
        context_tokens: 0,
        context_limit: None,
        agents: Vec::new(),
        background: Vec::new(),
        github: None,
    };
    for envelope in &session.events {
        follow(&mut info, envelope);
    }
    for AgentInfo {
        usage,
        cost_usd,
        cost_incomplete,
        ..
    } in &info.agents
    {
        info.usage += *usage;
        info.cost_usd += cost_usd;
        info.cost_incomplete |= cost_incomplete;
    }
    info
}

/// Takes in an event, except for what a loaded session knows better: whether it works, and what its
/// agents used.
pub fn follow(info: &mut SessionInfo, envelope: &EventEnvelope) {
    match &envelope.event {
        Event::ThreadRenamed { name } => info.name = Some(name.clone()),
        Event::ThreadArchived { archived } => info.archived = *archived,
        Event::ThreadMoved { project } => info.project.clone_from(project),
        Event::ModeChanged { mode } => info.mode = *mode,
        Event::Compacted { .. } => info.context_tokens = 0,
        Event::UsageUpdated {
            usage,
            cost_usd,
            aside,
            ..
        } => {
            info.usage += *usage;
            info.cost_usd += cost_usd.unwrap_or(0.0);
            info.cost_incomplete |= cost_usd.is_none();
            if !aside {
                info.context_tokens = usage.context() + usage.output;
            }
        }
        Event::AgentChanged { agent } => {
            match info.agents.iter_mut().find(|known| known.id == agent.id) {
                Some(known) => known.clone_from(agent),
                None => info.agents.push(agent.clone()),
            }
        }
        Event::ItemCompleted { item } => {
            if let ItemKind::UserMessage { text, .. } = &item.kind
                && info.preview.is_empty()
            {
                info.preview = preview(text);
            }
        }
        _ => {}
    }
    if is_use(&envelope.event) {
        info.updated_ms = envelope.at_ms;
    }
}

/// Whether the session was used, and not only opened or put somewhere else.
fn is_use(event: &Event) -> bool {
    !matches!(
        event,
        Event::ThreadStarted { .. } | Event::ThreadArchived { .. } | Event::ThreadMoved { .. }
    )
}

/// The start of a message, for a list.
fn preview(text: &str) -> String {
    text.lines().next().unwrap_or("").chars().take(80).collect()
}

/// The header as it was written, before later changes of the model.
fn first_meta(text: &[u8]) -> Option<SessionMeta> {
    let line = text.split(|byte| *byte == b'\n').next()?;
    match serde_json::from_slice(line).ok()? {
        Record::Meta(meta) => Some(meta),
        _ => None,
    }
}

fn summarize(session: Session) -> SessionSummary {
    // Prefer what the user typed over the first message sent, which starts with the environment.
    let typed = session.events.iter().find_map(|e| match &e.event {
        Event::ItemCompleted { item } => match &item.kind {
            ItemKind::UserMessage { text, .. } => Some(text.clone()),
            _ => None,
        },
        _ => None,
    });
    let last_use = session.events.iter().rfind(|e| is_use(&e.event));
    SessionSummary {
        updated_ms: last_use.map_or(session.meta.created_ms, |e| e.at_ms),
        preview: preview(&typed.unwrap_or_default()),
        id: session.meta.id,
        cwd: session.meta.cwd,
        model: session.meta.model,
        name: session.name,
        parent: session.meta.parent,
    }
}

fn read(path: &Path) -> Result<(Session, u64), StoreError> {
    let (mut session, conversation, valid_len) = read_log(path)?;
    session.messages = conversation.messages;
    Ok((session, valid_len))
}

/// Reads a log. The messages are only in the conversation.
fn read_log(path: &Path) -> Result<(Session, Conversation, u64), StoreError> {
    let mut reader = BufReader::new(File::open(path)?);
    let damaged = |line, message: String| StoreError::Damaged {
        path: path.into(),
        line,
        message,
    };
    let mut session: Option<Session> = None;
    let mut conversation = Conversation::default();
    let mut valid_len = 0;
    let mut buffer = Vec::new();
    let mut number = 0;
    loop {
        buffer.clear();
        number += 1;
        let len = reader.read_until(b'\n', &mut buffer)?;
        if len == 0 || buffer.last() != Some(&b'\n') {
            break;
        }
        let record = serde_json::from_slice(&buffer).map_err(|e| damaged(number, e.to_string()))?;
        match (record, &mut session) {
            (Record::Meta(meta), None) => {
                session = Some(Session {
                    meta,
                    name: None,
                    messages: Vec::new(),
                    events: Vec::new(),
                });
            }
            (Record::Meta(_), Some(_)) => return Err(damaged(number, "second header".into())),
            (_, None) => return Err(damaged(number, "missing header".into())),
            (Record::Message { message }, Some(_)) => conversation.messages.push(message),
            (Record::Compact { message }, Some(_)) => conversation.compact(message),
            (Record::Rewind { messages }, Some(_)) => conversation.messages.truncate(messages),
            (Record::GoBack { turn_id }, Some(_)) => {
                if !conversation.go_back(&turn_id) {
                    return Err(damaged(number, format!("there is no turn {turn_id}")));
                }
            }
            (Record::Event { envelope }, Some(session)) => {
                conversation.follow(&envelope.event);
                match &envelope.event {
                    Event::ThreadRenamed { name } => session.name = Some(name.clone()),
                    Event::ThreadMoved { project } => session.meta.project.clone_from(project),
                    Event::ThreadConfigured { model, effort } => {
                        session.meta.model.clone_from(model);
                        session.meta.effort = *effort;
                    }
                    _ => {}
                }
                session.events.push(envelope);
            }
        }
        valid_len += len as u64;
    }
    let session = session.ok_or_else(|| damaged(1, "missing header".into()))?;
    Ok((session, conversation, valid_len))
}

/// Gives a result to each tool call that a crash left open. Providers reject a conversation in
/// which a call has no result.
fn answer_open_calls(messages: &[Message]) -> Option<Message> {
    let last = messages.last().filter(|m| m.role == Role::Assistant)?;
    let results: Vec<_> = last
        .tool_uses()
        .map(|call| Block::ToolResult {
            tool_use_id: call.id.into(),
            text: "Pony stopped before this call finished. It may have run partly or fully.".into(),
            image: None,
            is_error: true,
        })
        .collect();
    (!results.is_empty()).then(|| Message::user(results))
}

/// Appends to a session. It holds the session's lock until it is dropped.
#[derive(Debug)]
pub struct SessionWriter {
    file: File,
    path: PathBuf,
    /// Where the file has to end again, after a line that could only be written in part.
    cut_at: Option<u64>,
    _lock: File,
}

impl SessionWriter {
    pub fn message(&mut self, message: &Message) -> Result<(), StoreError> {
        self.append(&Record::Message {
            message: message.clone(),
        })
    }

    pub fn event(&mut self, envelope: &EventEnvelope) -> Result<(), StoreError> {
        self.append(&Record::Event {
            envelope: envelope.clone(),
        })
    }

    /// Forgets a turn and all later ones, and returns the messages from before it. What was
    /// forgotten stays in the file.
    pub fn go_back(&mut self, turn_id: &str) -> Result<Vec<Message>, StoreError> {
        let (_, mut conversation, _) = read_log(&self.path)?;
        if !conversation.go_back(turn_id) {
            return Err(StoreError::NoTurn(turn_id.into()));
        }
        self.append(&Record::GoBack {
            turn_id: turn_id.into(),
        })?;
        Ok(conversation.messages)
    }

    /// Goes on with only this message. The older ones stay in the file.
    pub fn compact(&mut self, message: &Message) -> Result<(), StoreError> {
        self.append(&Record::Compact {
            message: message.clone(),
        })
    }

    fn append(&mut self, record: &Record) -> Result<(), StoreError> {
        let mut line = serde_json::to_vec(record).map_err(io::Error::from)?;
        line.push(b'\n');
        // The next line would be added to a cut off one, and nobody could read the session again.
        if let Some(len) = self.cut_at {
            OpenOptions::new()
                .write(true)
                .open(&self.path)?
                .set_len(len)?;
            self.cut_at = None;
        }
        let len = self.file.metadata()?.len();
        // One write per record, so that a crash can only cut off the last line.
        let written = self.file.write_all(&line);
        if written.is_err() {
            self.cut_at = Some(len);
        }
        Ok(written?)
    }
}

fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Sessions hold source code and command output, so only the user may read them.
fn private(options: &mut OpenOptions) {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    #[cfg(not(unix))]
    let _ = options;
}

#[cfg(test)]
mod tests {
    use super::*;
    use pony_protocol::{Checkpoint, Item};
    use serde_json::json;

    fn meta() -> SessionMeta {
        SessionMeta {
            id: new_id(),
            created_ms: now_ms(),
            cwd: "/work".into(),
            copy: None,
            model: "m1".into(),
            effort: Effort::Medium,
            system: "prompt".into(),
            tools: vec![],
            pony_version: "0".into(),
            parent: None,
            project: None,
        }
    }

    fn event(seq: u64, event: Event) -> EventEnvelope {
        EventEnvelope {
            thread_id: "t".into(),
            seq,
            at_ms: now_ms(),
            event,
        }
    }

    fn said(text: &str) -> Event {
        Event::ItemCompleted {
            item: Item {
                id: new_id(),
                kind: ItemKind::UserMessage {
                    text: text.into(),
                    images: 0,
                    files: vec![],
                },
            },
        }
    }

    #[test]
    fn a_session_survives_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let meta = meta();
        let mut writer = store.create(meta.clone()).unwrap();
        let hello = Message::user(vec![Block::Text { text: "hi".into() }]);
        writer.message(&hello).unwrap();
        writer.event(&event(1, said("hi"))).unwrap();
        let configured = Event::ThreadConfigured {
            model: "m2".into(),
            effort: Effort::High,
        };
        writer.event(&event(2, configured)).unwrap();
        writer
            .event(&event(3, Event::ThreadRenamed { name: "fix".into() }))
            .unwrap();
        drop(writer);

        let (session, writer) = store.open("fix").unwrap();
        drop(writer);
        assert_eq!(session.messages, [hello]);
        assert_eq!(session.meta.model, "m2");
        assert_eq!(session.meta.effort, Effort::High);
        assert_eq!(session.meta.system, "prompt");
        assert_eq!(store.list().unwrap()[0].preview, "hi");
        let latest = store.latest_in(Path::new("/work")).unwrap();
        assert_eq!(latest.as_ref(), Some(&meta.id));

        // The session of a sub-agent is newer, but it is not the one to continue.
        let child = SessionMeta {
            id: new_id(),
            created_ms: now_ms() + 1_000,
            parent: Some(meta.id.clone()),
            ..meta
        };
        drop(store.create(child).unwrap());
        assert_eq!(store.list().unwrap().len(), 2);
        assert_eq!(store.latest_in(Path::new("/work")).unwrap(), latest);

        let mut known = KnownInfos::default();
        let infos = store.infos(&mut known).unwrap();
        assert_eq!(infos.len(), 1);
        assert_eq!(infos[0].preview, "hi");
        assert_eq!(infos[0].name.as_deref(), Some("fix"));
        assert!(!infos[0].archived);
        store.archive(&infos[0].session_id, true).unwrap();
        let archived = &store.infos(&mut known).unwrap()[0];
        assert!(archived.archived);
        assert_eq!(archived.updated_ms, infos[0].updated_ms);
    }

    #[test]
    fn a_session_from_before_the_rename_opens() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let meta = meta();
        drop(store.create(meta.clone()).unwrap());
        let path = store.path(&meta.id);
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replace("pony_version", "poney_version")).unwrap();
        assert_eq!(store.open(&meta.id).unwrap().0.meta, meta);
    }

    #[test]
    fn a_branch_goes_its_own_way() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let meta = meta();
        let mut writer = store.create(meta.clone()).unwrap();
        let hello = Message::user(vec![Block::Text { text: "hi".into() }]);
        writer.message(&hello).unwrap();
        writer.event(&event(1, said("hi"))).unwrap();
        let named = Event::ThreadRenamed { name: "fix".into() };
        writer.event(&event(2, named)).unwrap();

        // This also works while the session is open.
        let branch = store.branch("fix", None).unwrap();
        let (copy, mut other) = store.open(&branch).unwrap();
        assert_eq!(copy.name.as_deref(), Some("fix 2"));
        assert_eq!(copy.messages, std::slice::from_ref(&hello));
        assert_eq!(copy.meta.system, meta.system);
        assert!(copy.events.iter().all(|event| event.thread_id == branch));
        let seqs: Vec<_> = copy.events.iter().map(|event| event.seq).collect();
        assert_eq!(seqs, [1, 2, 3]);
        other.message(&hello).unwrap();
        assert_eq!(store.read(&meta.id).unwrap().messages.len(), 1);

        let branch = store.branch("fix", Some("other")).unwrap();
        assert_eq!(store.resolve("other").unwrap(), branch);
    }

    #[test]
    fn a_session_goes_back_to_any_turn() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let meta = meta();
        let mut writer = store.create(meta.clone()).unwrap();
        let said = |text: &str| Message::user(vec![Block::Text { text: text.into() }]);
        let mut seq = 0;
        let mut turn = |writer: &mut SessionWriter, id: &str, messages: usize| {
            let started = Event::TurnStarted { turn_id: id.into() };
            let checkpoint = Checkpoint {
                files: None,
                messages,
            };
            for next in [started, Event::CheckpointSaved { checkpoint }] {
                seq += 1;
                writer.event(&event(seq, next)).unwrap();
            }
        };
        turn(&mut writer, "one", 0);
        writer.message(&said("1")).unwrap();
        turn(&mut writer, "two", 1);
        writer.message(&said("2")).unwrap();
        writer.compact(&said("first summary")).unwrap();
        turn(&mut writer, "three", 1);
        writer.message(&said("3")).unwrap();
        writer.compact(&said("second summary")).unwrap();
        turn(&mut writer, "four", 1);
        writer.message(&said("4")).unwrap();

        let saved = || store.read(&meta.id).unwrap().messages;
        assert_eq!(writer.go_back("four").unwrap(), [said("second summary")]);
        assert_eq!(saved(), [said("second summary")]);
        // The conversation from before a summary comes back.
        assert_eq!(writer.go_back("three").unwrap(), [said("first summary")]);
        assert_eq!(writer.go_back("two").unwrap(), [said("1")]);
        assert_eq!(saved(), [said("1")]);
        // What is gone cannot be gone back to, and trying does no harm.
        for id in ["two", "three", "other"] {
            assert!(matches!(writer.go_back(id), Err(StoreError::NoTurn(_))));
        }
        turn(&mut writer, "five", 1);
        writer.message(&said("5")).unwrap();
        let branch = store.branch(&meta.id, None).unwrap();
        let (_, mut other) = store.open(&branch).unwrap();
        assert_eq!(other.go_back("five").unwrap(), [said("1")]);
        assert_eq!(other.go_back("one").unwrap(), []);
        assert_eq!(saved(), [said("1"), said("5")]);
    }

    #[test]
    fn a_cut_off_line_is_dropped_and_writing_continues() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let meta = meta();
        drop(store.create(meta.clone()).unwrap());
        let path = store.path(&meta.id);
        let mut file = OpenOptions::new().append(true).open(path).unwrap();
        file.write_all(b"{\"record\":\"mess").unwrap();
        drop(file);

        let (_, mut writer) = store.open(&meta.id).unwrap();
        writer.event(&event(1, said("later"))).unwrap();
        drop(writer);
        assert_eq!(store.read(&meta.id).unwrap().events.len(), 1);
    }

    /// Such as on a full disk.
    #[test]
    fn a_line_that_was_written_in_part_does_not_damage_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let meta = meta();
        let mut writer = store.create(meta.clone()).unwrap();
        let path = store.path(&meta.id);
        let len = fs::metadata(&path).unwrap().len();
        // A file that is only open for reading refuses to be written.
        let file = std::mem::replace(&mut writer.file, File::open(&path).unwrap());
        assert!(writer.event(&event(1, said("lost"))).is_err());
        assert_eq!(writer.cut_at, Some(len));
        writer.file = file;
        writer.file.write_all(b"{\"record\":\"mess").unwrap();

        writer.event(&event(1, said("later"))).unwrap();
        writer.event(&event(2, said("last"))).unwrap();
        assert_eq!(store.read(&meta.id).unwrap().events.len(), 2);
    }

    #[test]
    fn an_identifier_comes_before_a_name() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let (first, second) = (meta(), meta());
        drop(store.create(first.clone()).unwrap());
        let mut writer = store.create(second.clone()).unwrap();
        let name = first.id.clone();
        writer
            .event(&event(1, Event::ThreadRenamed { name }))
            .unwrap();
        assert_eq!(store.resolve(&first.id).unwrap(), first.id);
        assert_eq!(store.resolve(&second.id[20..]).unwrap(), second.id);
    }

    #[test]
    fn open_tool_calls_get_a_result() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let meta = meta();
        let mut writer = store.create(meta.clone()).unwrap();
        writer
            .message(&Message {
                role: Role::Assistant,
                content: vec![Block::ToolUse {
                    id: "call".into(),
                    name: "shell".into(),
                    input: json!({}),
                }],
                raw: None,
            })
            .unwrap();
        drop(writer);
        drop(store.open(&meta.id).unwrap());
        // The result is saved, so a second resume sees it too.
        let session = store.read(&meta.id).unwrap();
        assert!(matches!(
            &session.messages[1].content[0],
            Block::ToolResult { tool_use_id, is_error: true, .. } if tool_use_id == "call"
        ));
    }

    #[test]
    fn a_session_moves_between_projects() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let meta = SessionMeta {
            project: Some("a".into()),
            ..meta()
        };
        let writer = store.create(meta.clone()).unwrap();
        // Whoever has it open does this instead.
        assert!(store.move_to(&meta.id, None).is_err());
        drop(writer);
        let project = || info(&store.read(&meta.id).unwrap()).project;
        assert_eq!(project().as_deref(), Some("a"));
        let updated = || store.list().unwrap()[0].updated_ms;
        let before = updated();
        std::thread::sleep(Duration::from_millis(5));
        store.move_to(&meta.id, Some("b".into())).unwrap();
        assert_eq!(project().as_deref(), Some("b"));
        assert_eq!(updated(), before, "moving a session is not a use of it");
        assert_eq!(
            store.infos(&mut KnownInfos::default()).unwrap()[0].project,
            project()
        );
        store.move_to(&meta.id, None).unwrap();
        assert_eq!(project(), None);
        // The next one to read it knows this too.
        assert_eq!(store.read(&meta.id).unwrap().meta.project, None);
    }

    #[test]
    fn a_session_has_one_writer() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let meta = meta();
        let _writer = store.create(meta.clone()).unwrap();
        assert!(matches!(store.open(&meta.id), Err(StoreError::InUse(_))));
        assert!(store.read(&meta.id).is_ok());
    }

    #[test]
    fn unknown_sessions_are_reported() {
        let store = Store::new("/nonexistent/pony");
        assert!(matches!(store.read("abcd"), Err(StoreError::NotFound(_))));
    }
}
