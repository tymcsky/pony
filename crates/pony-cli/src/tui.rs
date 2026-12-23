//! The interactive session.

mod editor;
mod markdown;
mod screen;
mod view;

use std::{
    collections::VecDeque,
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};

use crossterm::{
    event::{Event as Input, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    style::{Color, Stylize},
};
use futures_util::StreamExt;
use pony_engine::{Approvals, Skill, Thread, settings};
use pony_protocol::{
    AgentInfo, AgentState, Approval, Aside, AsideState, Command, Decision, Effort, Event,
    EventEnvelope, FollowUp, Item, ItemKind, Mode, NoticeLevel, ToolStatus, TurnStatus, Usage,
};
use pony_providers::{MODELS, model_info};
use pony_pulls::{News, Pulls};
use pony_tools::{Attached, JobSummary};
use tokio::{
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    time::timeout,
};

use crate::{
    config, export, models, pulls, schedule,
    setup::{self, Session},
    text,
};
use editor::Editor;
use screen::{Line, Live, Screen, color, dim, plain};

const HELP: &str = "\
/model [name]    show the models, or switch to one
/effort <level>  low, medium, high, xhigh or max
/mode [name]     what is allowed without asking: ask, accept-edits, plan or auto
/btw <question>  ask something on the side, also while Pony works. It does not hear of it.
                 /btw alone forgets these questions
/undo            take back the last turn, with its changes to files
/undo files      take back only the changes to files
/rewind          list your messages. /rewind <number> goes back to before one of them, with
                 the files and the chat. /rewind <number> files or chat takes only one of both
/redo            bring back the files that the last undo changed
/merge           bring the changes into the project, if you started with pony --copy
/follow-up       other work that Pony suggested. /follow-up <number> starts it in a new session
/compact         replace the conversation with a summary, to make room
/tasks           what goes on: the steps, the agents that work and the commands in the
                 background. /tasks <number> shows what a command printed, and
                 /tasks stop <name or number> ends an agent or a command
/context         what fills the context
/agents          the agents that Pony started. /agents stop <name> ends one's work, and
                 /agents tell <name> <message> tells it something
/skills          the skills that Pony found. /<name> uses one
/mcp             the MCP servers and their tools
/config [name] [value]  your settings, one of them, or a new value for it. /config keys lists all
/models          the models on this computer. /models start <name> and /models stop <name>
/schedule        the tasks that start a session at set times. /schedule daily 09:00 <prompt>
                 adds one. /schedule help says what else there is
/sandbox         whether commands are sandboxed
/cost            what this session has used
/attach <file>   attach a picture, a PDF or any other file to the next message
/init            write an AGENTS.md that tells Pony about this project
/review [what]   look for bugs in the current changes, or in what you name
/coordinate <goal>  let several agents work on a goal at the same time
/commit          commit the changes
/rename <name>   name this session
/branch [name]   go on in a copy, and keep this session as it is
/export [file]   write this session as Markdown
/memory          what Pony noted about this project
/pr              the pull request of this branch, and its checks
/pr open         let Pony open one
/pr fix [off]    let Pony fix failed checks, review comments and conflicts, and push that
/pr merge [off]  merge it once everything is ready, while Pony runs
/new, /clear     start a new session
/quit            leave

Tab takes the message that Pony suggests. Shift+Tab switches the mode. Enter sends, also while Pony works. Ctrl+J starts a new line, and so does \\ before Enter.
Esc stops the current work. Ctrl+C twice leaves.";

// The desktop app offers the same.
const COMMIT: &str = include_str!("../prompts/commit.md");
const INIT: &str = include_str!("../prompts/init.md");
const PULL: &str = include_str!("../prompts/pull.md");
const COORDINATE: &str = include_str!("../prompts/coordinate.md");
const REVIEW: &str = include_str!("../prompts/review.md");

const REWIND_USAGE: &str = "Use /rewind to list your messages, and then /rewind <number>, \
                            /rewind <number> files or /rewind <number> chat.";

const MODES: &str = "\
ask           asks about each change and each command
accept-edits  changes files in the project without asking, and asks about commands that the
              sandbox does not keep in the project
plan          changes nothing, and asks you to approve a plan first
auto          like accept-edits, but the model first checks what would ask, and you only
              hear of what is not a normal part of the work";

/// An answer only counts after this long without a key press. Otherwise a question that appears
/// while the user writes a message would take the next letter as the answer.
const SETTLE: Duration = Duration::from_millis(500);
/// How soon Ctrl+C has to be pressed again.
const QUIT_WINDOW: Duration = Duration::from_secs(2);
/// Keys that arrive faster than this were pasted.
const PASTE_GAP: Duration = Duration::from_millis(8);

pub async fn run(session: Session, attached: Attached) -> anyhow::Result<ExitCode> {
    let thread = session.start(Approvals::Ask)?;
    let mut app = App::new(session, attached);
    app.screen = Some(Screen::open()?);
    let result = app.run(thread).await;
    drop(app.screen.take());
    app.session.mcp.close().await;
    let id = result?;
    if app.session.leave_copy(&id).await {
        println!(
            "Its files are in {}. /merge brings the changes into the project.",
            app.session.root().display()
        );
    }
    println!("Continue with: pony --resume {id}");
    Ok(ExitCode::SUCCESS)
}

/// What the main loop does after a key press.
enum Next {
    Go,
    NewSession,
    /// Starts a session with this message.
    FollowUp(String),
    /// Goes on in a copy, which may have a name.
    Branch(Option<String>),
    /// Shows, starts or stops models on this computer.
    Models(String),
    /// Shows or follows the pull request.
    Pull(String),
    /// Shows, adds or changes scheduled tasks.
    Schedule(String),
    Quit,
}

struct Running {
    id: String,
    tool: String,
    title: String,
    output: String,
}

/// A turn that the user can go back to the start of.
struct Turn {
    id: String,
    /// The message that started it. Empty if an agent did that.
    text: String,
    has_files: bool,
}

struct App {
    session: Session,
    screen: Option<Screen>,
    editor: Editor,
    /// Lines that go to the terminal's history with the next frame.
    finished: Vec<Line>,
    /// The part of the current answer that is not finished yet.
    answer: String,
    reasoning: String,
    running: Vec<Running>,
    /// The list of steps that the model wrote last.
    tasks: String,
    /// The agents that work now, and what each of them does.
    agents: Vec<(AgentInfo, String, Instant)>,
    /// The question of the side chat that is being answered.
    aside: Option<Aside>,
    approvals: VecDeque<Approval>,
    /// The approval that was printed last, so that it is not printed again.
    printed: Option<String>,
    /// Calls that the user has seen in full because they were asked about them.
    seen: Vec<String>,
    /// The user writes why they decline.
    declining: bool,
    /// Messages that the model has not received yet.
    queued: VecDeque<String>,
    attached: Attached,
    working_since: Option<Instant>,
    activity: String,
    /// The tokens in the last request.
    context: u64,
    /// The turns in the conversation, and the identifier of the one that started last.
    turns: Vec<Turn>,
    turn_id: String,
    /// What the user could write next, as Pony suggests it.
    next: Option<String>,
    /// Other work that Pony suggested in this session.
    follow_ups: Vec<FollowUp>,
    /// The message that the user goes back to, so that they can change it.
    again: Option<String>,
    last_key: Instant,
    quit_asked: Option<Instant>,
    pulls: Option<Pulls>,
    pull_news: (
        UnboundedSender<Option<News>>,
        UnboundedReceiver<Option<News>>,
    ),
}

impl App {
    fn new(session: Session, attached: Attached) -> Self {
        App {
            session,
            screen: None,
            editor: Editor::default(),
            finished: Vec::new(),
            answer: String::new(),
            reasoning: String::new(),
            running: Vec::new(),
            agents: Vec::new(),
            aside: None,
            approvals: VecDeque::new(),
            printed: None,
            seen: Vec::new(),
            declining: false,
            queued: VecDeque::new(),
            attached,
            working_since: None,
            activity: String::new(),
            tasks: String::new(),
            context: 0,
            turns: Vec::new(),
            turn_id: String::new(),
            next: None,
            follow_ups: Vec::new(),
            again: None,
            last_key: Instant::now(),
            quit_asked: None,
            pulls: None,
            pull_news: unbounded_channel(),
        }
    }

    fn width(&self) -> usize {
        self.screen.as_ref().map_or(80, |screen| screen.width)
    }

    /// Runs until the user leaves. Returns the identifier of the last session.
    async fn run(&mut self, mut thread: Thread) -> anyhow::Result<String> {
        let title = Line::new("Pony ", plain().bold())
            .add(crate::VERSION, dim())
            .add("  /help shows what you can do", dim());
        self.finished.push(title);
        for warning in self.session.settings.warnings.clone() {
            self.notice(NoticeLevel::Warning, &warning);
        }
        let mut events = self.open(&thread);
        let mut input = EventStream::new();
        loop {
            self.draw(&thread)?;
            let tick = async {
                match self.working_since.is_some() || !self.agents.is_empty() {
                    true => tokio::time::sleep(Duration::from_millis(120)).await,
                    false => std::future::pending().await,
                }
            };
            tokio::select! {
                Some(event) = events.recv() => {
                    self.event(event.event);
                    while let Ok(event) = events.try_recv() {
                        self.event(event.event);
                    }
                }
                next = input.next() => {
                    let Some(next) = next else { break };
                    match self.input(next?, &mut input, &thread).await? {
                        Next::Go => {}
                        Next::Quit => break,
                        Next::Models(argument) => self.models(&argument).await,
                        Next::Pull(argument) => self.pull(&argument).await,
                        Next::Schedule(argument) => self.schedule(&argument, &thread).await,
                        Next::Branch(name) => {
                            let store = self.session.folders.store();
                            match store.branch(thread.id(), name.as_deref()) {
                                Err(error) => {
                                    self.notice(NoticeLevel::Error, &error.to_string());
                                }
                                Ok(id) => {
                                    let mode = thread.mode();
                                    let old = thread.id().to_owned();
                                    thread.close().await;
                                    thread = self.session.resume(Approvals::Ask, &id)?;
                                    thread.send(Command::SetMode { mode });
                                    events = thread.subscribe(0).1;
                                    self.follow_pull(&thread);
                                    self.info(&format!(
                                        "This is a copy now. The session before is {old}."
                                    ));
                                }
                            }
                        }
                        next @ (Next::NewSession | Next::FollowUp(_)) => {
                            let (model, effort) = thread.model();
                            let mode = thread.mode();
                            thread.close().await;
                            thread = self.session.start_new(Approvals::Ask, model, effort)?;
                            thread.send(Command::SetMode { mode });
                            self.reset();
                            events = self.open(&thread);
                            if let Next::FollowUp(prompt) = next {
                                self.say(&prompt, &thread);
                            }
                        }
                    }
                }
                Some(news) = self.pull_news.1.recv() => {
                    if let Some(News { text, is_problem }) = news {
                        let level = match is_problem {
                            true => NoticeLevel::Warning,
                            false => NoticeLevel::Info,
                        };
                        self.notice(level, &text);
                    }
                }
                () = tick => {}
            }
        }
        let id = thread.id().to_owned();
        thread.close().await;
        Ok(id)
    }

    fn reset(&mut self) {
        self.answer.clear();
        self.reasoning.clear();
        self.running.clear();
        self.agents.clear();
        self.aside = None;
        self.approvals.clear();
        self.queued.clear();
        self.declining = false;
        self.working_since = None;
        self.context = 0;
        self.turns.clear();
        self.again = None;
        self.next = None;
        self.follow_ups.clear();
        self.print(vec![Line::new("New session.", dim())]);
    }

    fn follow_pull(&mut self, thread: &Thread) {
        if self.pulls.take().is_some_and(|pulls| pulls.is_active()) {
            self.info("Pony no longer fixes or merges the pull request. /pr turns it on again.");
        }
        let news = self.pull_news.0.clone();
        let tell = move |new| drop(news.send(new));
        let pulls = pulls::of(thread, self.session.root(), tell);
        pulls.look_soon();
        self.pulls = Some(pulls);
    }

    async fn pull(&mut self, argument: &str) {
        let Some(pulls) = &self.pulls else { return };
        let (result, done) = match argument {
            "" => (pulls.look().await, None),
            "fix" => (
                pulls.follow(Some(true), None).await,
                Some(
                    "Pony now fixes failed checks, review comments and conflicts, and pushes that.",
                ),
            ),
            "fix off" => (pulls.follow(Some(false), None).await, Some("Off.")),
            "merge" => (
                pulls.follow(None, Some(true)).await,
                Some("Pony merges it once everything is ready, as long as this session is open."),
            ),
            "merge off" => (pulls.follow(None, Some(false)).await, Some("Off.")),
            _ => (
                Err("Use /pr, /pr open, /pr fix [off] or /pr merge [off].".into()),
                None,
            ),
        };
        match (result, done) {
            (Err(problem), _) => self.notice(NoticeLevel::Error, &problem),
            (Ok(status), None) => self.info(&pulls::describe(status.as_ref())),
            // It may be merged already, and then that is told too.
            (Ok(_), Some(done)) => self.info(done),
        }
    }

    /// Shows what happened in the session so far and follows it from here on.
    fn open(&mut self, thread: &Thread) -> UnboundedReceiver<EventEnvelope> {
        self.follow_pull(thread);
        let (history, events) = thread.subscribe(0);
        for envelope in history {
            // Old questions were answered, or their turn is gone, and no agent works any more.
            if !matches!(
                envelope.event,
                Event::ApprovalRequested { .. } | Event::AgentChanged { .. }
            ) {
                self.event(envelope.event);
            }
        }
        // A session that was cut off can end inside a turn.
        self.working_since = None;
        self.running.clear();
        self.agents.clear();
        events
    }

    /// Prints lines to the history, with an empty line before them.
    fn print(&mut self, lines: Vec<Line>) {
        self.finished.push(Line::default());
        self.finished.extend(lines);
    }

    fn notice(&mut self, level: NoticeLevel, message: &str) {
        self.print(view::notice(level, message, self.width()));
    }

    fn info(&mut self, message: &str) {
        self.notice(NoticeLevel::Info, message);
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::TurnStarted { turn_id } => {
                self.turn_id = turn_id;
                self.next = None;
                self.working_since = Some(Instant::now());
                self.activity = "Thinking".into();
            }
            Event::TurnCompleted { status, .. } => {
                self.working_since = None;
                // Agents in the background still wait for their answers.
                self.approvals.retain(|approval| approval.agent.is_some());
                self.declining &= !self.approvals.is_empty();
                self.reasoning.clear();
                self.seen.clear();
                // Pony may have pushed something, or opened a pull request.
                if let Some(pulls) = &self.pulls {
                    pulls.look_soon();
                }
                if status == TurnStatus::Interrupted {
                    self.info("Stopped.");
                }
            }
            Event::ItemStarted { item } => self.item_started(item),
            Event::ItemDelta { item_id, text } => {
                match self.running.iter_mut().find(|call| call.id == item_id) {
                    Some(call) => call.output.push_str(&text),
                    None if self.activity == "Answering" => self.stream(&text),
                    None => self.reasoning.push_str(&text),
                }
            }
            Event::ItemCompleted { item } => self.item_completed(item),
            Event::Activity { message } => self.activity = message,
            Event::ApprovalRequested { approval } => self.approvals.push_back(approval),
            Event::ApprovalResolved { approval_id, .. } => {
                self.approvals.retain(|approval| approval.id != approval_id);
            }
            Event::AgentChanged { agent } => self.agent_changed(agent),
            Event::AgentActivity { name, message } => {
                let mut agents = self.agents.iter_mut();
                if let Some(agent) = agents.find(|(agent, ..)| agent.name == name) {
                    agent.1 = message;
                }
            }
            Event::UsageUpdated { usage, aside, .. } => {
                if !aside {
                    self.context = usage.context() + usage.output;
                }
            }
            Event::AsideChanged { aside } => self.aside_changed(aside),
            Event::AsideDelta { id, text } => {
                if let Some(aside) = self.aside.as_mut().filter(|aside| aside.id == id) {
                    aside.answer.push_str(&text);
                }
            }
            Event::Suggested { next, tasks } => {
                self.next = next;
                if !tasks.is_empty() {
                    let first = self.follow_ups.len() + 1;
                    self.follow_ups.extend(tasks);
                    self.list_follow_ups(first);
                }
            }
            Event::Notice { level, message } => self.notice(level, &message),
            Event::Compacted { .. } => {
                self.context = 0;
                self.info("Summarized the conversation to make room.");
            }
            Event::FilesRestored {
                files,
                conversation,
                redo,
                before,
                turn_id,
            } => {
                let at = self
                    .turns
                    .iter()
                    .position(|turn| Some(&turn.id) == turn_id.as_ref());
                let message = at
                    .map(|at| self.turns[at].text.as_str())
                    .unwrap_or_default();
                let what = match before.is_empty() {
                    _ if redo => "Brought the changes back",
                    true => "The chat went back",
                    false if conversation => "The files and the chat went back",
                    false => "The files went back",
                };
                let mut text = what.to_owned();
                if !redo {
                    text.push_str(&match message {
                        "" => " by one turn".to_owned(),
                        message => format!(" to before \"{}\"", text::shorten(message, 60)),
                    });
                }
                match files.is_empty() {
                    true if !redo && before.is_empty() => text.push('.'),
                    true => text.push_str(". No file changed."),
                    false => text.push_str(&format!(". Files:\n  {}", files.join("\n  "))),
                }
                self.info(&text);
                if conversation {
                    let last = self.turns.len().saturating_sub(1);
                    self.turns.truncate(at.unwrap_or(last));
                    self.context = 0;
                    if let Some(again) = self.again.take()
                        && self.editor.text().is_empty()
                    {
                        self.editor.set(again);
                    }
                }
            }
            Event::CopyMerged { files, conflicts } => {
                for turn in &mut self.turns {
                    turn.has_files = false;
                }
                let files = files.join("\n  ");
                self.info(&match conflicts {
                    false => format!(
                        "Brought the changes into the project. /undo no longer changes files from \
                         before this. Files:\n  {files}"
                    ),
                    true => format!(
                        "The project changed in the same places, so nothing changed there yet. \
                         Pony now puts both versions together here. Then use /merge again. \
                         Files:\n  {files}"
                    ),
                });
            }
            Event::CheckpointSaved { checkpoint } => self.turns.push(Turn {
                id: self.turn_id.clone(),
                text: String::new(),
                has_files: checkpoint.files.is_some(),
            }),
            Event::ThreadStarted { .. }
            | Event::ModeChanged { .. }
            | Event::ThreadRenamed { .. }
            | Event::FindingMarked { .. }
            | Event::ThreadArchived { .. }
            | Event::ThreadMoved { .. }
            | Event::ThreadConfigured { .. } => {}
        }
    }

    /// Shows a question of the side chat with its answer, once that is complete.
    /// Shows the suggested work from this number on, with everything that a session would start with.
    fn list_follow_ups(&mut self, first: usize) {
        let tasks = self.follow_ups.iter().enumerate().skip(first - 1);
        let tasks = tasks
            .map(|(at, FollowUp { title, prompt })| format!("{}. {title}\n   {prompt}\n", at + 1));
        let tasks: String = tasks.collect();
        self.info(&format!(
            "Other work that Pony came across:\n{tasks}/follow-up <number> starts it in a new session."
        ));
    }

    fn aside_changed(&mut self, aside: Aside) {
        self.aside = None;
        let end = match aside.state {
            AsideState::Working => {
                self.aside = Some(aside);
                return;
            }
            AsideState::Done => aside.answer,
            AsideState::Failed => format!("No answer: {}", aside.answer),
            AsideState::Stopped => "Stopped.".into(),
        };
        let width = self.width().saturating_sub(2);
        let mut lines = vec![Line::new("On the side: ", color(Color::Magenta)).add(
            text::shorten(&text::printable(&aside.question), width.saturating_sub(13)),
            plain(),
        )];
        lines.extend(view::agent(&end, width));
        self.print(view::beside(lines));
    }

    fn agent_changed(&mut self, agent: AgentInfo) {
        let known = self.agents.iter().position(|(a, ..)| a.name == agent.name);
        match (known, agent.state.is_active()) {
            (Some(index), true) => self.agents[index].0 = agent,
            (None, true) => self.agents.push((agent, String::new(), Instant::now())),
            (None, false) => {}
            (Some(index), false) => {
                let (.., since) = self.agents.remove(index);
                let time = text::duration(since.elapsed());
                let message = match agent.state {
                    AgentState::Done => format!("Agent {} is done after {time}.", agent.name),
                    AgentState::Failed => format!("Agent {} failed after {time}.", agent.name),
                    _ => format!("Agent {} was stopped after {time}.", agent.name),
                };
                self.info(&message);
            }
        }
    }

    fn item_started(&mut self, item: Item) {
        match item.kind {
            ItemKind::AgentMessage { .. } => {
                self.activity = "Answering".into();
                self.answer.clear();
                self.finished.push(Line::default());
            }
            ItemKind::Reasoning { .. } => {
                self.activity = "Thinking".into();
                self.reasoning.clear();
            }
            ItemKind::ToolCall { tool, title, .. } => {
                self.activity = "Working".into();
                self.running.push(Running {
                    id: item.id,
                    tool,
                    title,
                    output: String::new(),
                });
            }
            ItemKind::UserMessage { .. } => {}
        }
    }

    /// Adds to the answer, and prints the part of it that is finished.
    fn stream(&mut self, text: &str) {
        self.answer.push_str(text);
        let (done, rest) = markdown::finished_part(&self.answer);
        if done.is_empty() {
            return;
        }
        let mut lines = view::agent(done, self.width());
        lines.push(Line::default());
        self.answer = rest.to_owned();
        self.finished.extend(lines);
    }

    fn item_completed(&mut self, item: Item) {
        let width = self.width();
        match item.kind {
            ItemKind::UserMessage {
                text,
                images,
                files,
            } => {
                // Pony itself can write one too.
                if self.queued.front() == Some(&text) {
                    self.queued.pop_front();
                }
                if let Some(turn) = self.turns.last_mut()
                    && turn.text.is_empty()
                {
                    turn.text.clone_from(&text);
                }
                self.print(view::user(&text, images, &files, width));
                self.activity = "Thinking".into();
            }
            ItemKind::AgentMessage { text } => {
                // Deltas are not kept, so the text of an older message only comes now.
                if self.answer.is_empty() && self.activity == "Answering" {
                    self.stream(&text);
                }
                let rest = std::mem::take(&mut self.answer);
                self.finished.extend(view::agent(&rest, width));
                self.activity = "Thinking".into();
            }
            ItemKind::Reasoning { .. } => self.reasoning.clear(),
            ItemKind::ToolCall {
                tool,
                title,
                status,
                output,
                diff,
                ..
            } => {
                self.running.retain(|call| call.id != item.id);
                if tool == "update_tasks" && status == ToolStatus::Succeeded {
                    self.tasks.clone_from(&output);
                }
                let call = view::ToolCall {
                    tool: &tool,
                    title: &title,
                    status,
                    output: &output,
                    diff: diff.as_deref(),
                    was_shown: self.seen.contains(&item.id),
                };
                let lines = view::tool(&call, width);
                self.print(lines);
                self.activity = "Thinking".into();
            }
        }
    }

    fn draw(&mut self, thread: &Thread) -> anyhow::Result<()> {
        let Some(mut screen) = self.screen.take() else {
            return Ok(());
        };
        let live = self.live(thread, screen.width, screen.height);
        let finished = std::mem::take(&mut self.finished);
        let drawn = screen.draw(&finished, &live);
        self.screen = Some(screen);
        Ok(drawn?)
    }

    fn live(&mut self, thread: &Thread, width: usize, height: usize) -> Live {
        // Print the question in full, where it can be scrolled.
        if let Some(approval) = self.approvals.front()
            && self.printed.as_ref() != Some(&approval.id)
        {
            self.printed = Some(approval.id.clone());
            self.seen.push(approval.item_id.clone());
            let lines = view::approval(approval, width);
            self.print(lines);
            self.last_key = Instant::now();
        }

        let mut above = Vec::new();
        if !self.answer.is_empty() {
            above.extend(view::agent(&self.answer, width));
        } else if !self.reasoning.trim().is_empty() {
            let reasoning = text::printable(self.reasoning.trim());
            let lines: Vec<_> = reasoning.lines().map(|l| Line::new(l, dim())).collect();
            let lines = view::wrap_all(lines, width, "");
            above.extend_from_slice(&lines[lines.len().saturating_sub(4)..]);
        }
        // The lines about agents say more than their calls.
        let is_agent = |call: &&Running| matches!(call.tool.as_str(), "agent" | "message_agent");
        let calls: Vec<_> = self.running.iter().filter(|call| !is_agent(call)).collect();
        if !calls.is_empty() || !self.agents.is_empty() {
            above.push(Line::default());
        }
        for (agent, activity, since) in &self.agents {
            let asks = self.approvals.iter();
            let asks = asks
                .filter(|a| a.agent.as_ref() == Some(&agent.name))
                .count()
                > 0;
            above.push(view::working_agent(
                agent,
                activity,
                asks,
                since.elapsed(),
                width,
            ));
        }
        for call in calls {
            above.extend(view::running(&call.tool, &call.title, &call.output, width));
        }
        if let Some(aside) = &self.aside {
            let text = match aside.answer.is_empty() {
                true => format!("{} …", aside.question),
                false => aside.answer.replace('\n', " "),
            };
            // The end is what is new.
            let text = text::printable(&text);
            let room = width.saturating_sub(17);
            let skip = text.chars().count().saturating_sub(room);
            let text: String = text.chars().skip(skip).collect();
            above.push(Line::new(
                format!("  On the side: {text}"),
                color(Color::Magenta),
            ));
        }
        for message in &self.queued {
            let message = text::shorten(&text::printable(message), width.saturating_sub(10));
            above.push(Line::new(format!("  Queued: {message}"), dim()));
        }

        let mut below = vec![Line::default()];
        below.extend(self.status(width));
        let (rows, (row, column)) = self.editor.rows(width.saturating_sub(3));
        // Keep the row with the cursor visible.
        let visible = rows.len().min((height / 3).max(1));
        let first = (row + 1).saturating_sub(visible);
        let rule = Line::new("─".repeat(width), dim());
        below.push(rule.clone());
        let cursor_line = below.len() + row - first;
        for (index, row) in rows.iter().enumerate().skip(first).take(visible) {
            let mark = if index == 0 { "> " } else { "  " };
            let line = Line::new(mark, color(Color::Cyan)).add(row, plain());
            below.push(match self.suggested() {
                Some(next) => {
                    let next = text::shorten(&text::printable(next), width.saturating_sub(14));
                    line.add(next, dim()).add("  Tab takes it", dim())
                }
                None => line,
            });
        }
        below.push(rule);
        below.push(self.footer(thread, width));

        // Leave a row free, because the live area must be smaller than the screen.
        let room = height.saturating_sub(1);
        let cut_below = below.len().saturating_sub(room);
        below.drain(..cut_below);
        let start = above.len().saturating_sub(room - below.len());
        let mut lines = above.split_off(start);
        let cursor = (lines.len() + cursor_line).saturating_sub(cut_below);
        lines.append(&mut below);
        let asks = !self.approvals.is_empty() && !self.declining;
        Live {
            lines,
            cursor: (!asks).then_some((cursor, column + 2)),
        }
    }

    /// The suggested message, while it can be taken.
    fn suggested(&self) -> Option<&str> {
        let free = self.editor.text().is_empty()
            && self.working_since.is_none()
            && self.queued.is_empty()
            && self.approvals.is_empty();
        self.next.as_deref().filter(|_| free)
    }

    fn status(&self, width: usize) -> Vec<Line> {
        if self.declining {
            let text = match self.asks_question() {
                true => "Write your answer. Enter sends it, Esc goes back.",
                false => "What should Pony do instead? Enter sends it, Esc goes back.",
            };
            return vec![Line::new(text, color(Color::Yellow))];
        }
        if let Some(approval) = self.approvals.front() {
            let who = match &approval.agent {
                Some(name) => format!("Agent {name}: "),
                None => String::new(),
            };
            let mut lines = vec![Line::new(
                format!("{who}{}.", approval.reason),
                color(Color::Yellow),
            )];
            let option = |line: Line, key: &str, text: &str| {
                line.add(key, plain().bold())
                    .add(format!(" {text}   "), plain())
            };
            if !approval.choices.is_empty() {
                let keys = format!("1-{}", approval.choices.len());
                let mut options = option(Line::default(), &keys, "choose");
                options = option(options, "t", "answer in your own words");
                options = option(options, "n", "let Pony decide");
                lines.push(option(options, "Esc", "stop"));
                return view::wrap_all(lines, width, "");
            }
            let once = match approval.tool.as_str() {
                "present_plan" => "approve, and ask about each change",
                _ => "allow once",
            };
            let mut options = option(Line::default(), "y", once);
            options = option(options, "n", "decline");
            options = option(options, "t", "decline and say why");
            lines.push(option(options, "Esc", "stop"));
            if let Some(scope) = &approval.session_scope {
                let text = match approval.tool.as_str() {
                    "present_plan" => format!("approve, and allow {scope}"),
                    _ => format!("allow {scope} for this session"),
                };
                lines.push(option(Line::default(), "a", &text));
            }
            return view::wrap_all(lines, width, "");
        }
        let Some(since) = self.working_since else {
            return Vec::new();
        };
        const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        let elapsed = since.elapsed();
        let frame = FRAMES[elapsed.as_millis() as usize / 120 % FRAMES.len()];
        let time = text::duration(elapsed);
        let line = Line::new(format!("{frame} {}", self.activity), color(Color::Cyan));
        vec![line.add(format!("  {time}, Esc stops"), dim())]
    }

    fn footer(&self, thread: &Thread, width: usize) -> Line {
        let (model, effort) = thread.model();
        let totals = thread.totals();
        let mut parts = vec![format!("{model} ({effort})")];
        let more = if totals.cost_incomplete { "+" } else { "" };
        match thread.mode() {
            Mode::Ask => {}
            Mode::AcceptEdits => parts.insert(0, "accept edits".into()),
            Mode::Plan => parts.insert(0, "plan mode".into()),
            Mode::Auto => parts.insert(0, "auto mode".into()),
        }
        if self.session.sandbox.is_none() {
            parts.push("no sandbox".into());
        }
        parts.push(format!("${:.2}{more}", totals.cost_usd));
        let limit = thread.context_limit();
        if let Some(limit) = limit.or(model_info(&model).map(|info| info.context))
            && self.context > 0
        {
            parts.push(format!("{}% context", self.context * 100 / limit.max(1)));
        }
        let jobs = thread.background().list();
        match jobs.iter().filter(|job| job.end.is_none()).count() {
            0 => {}
            count => parts.push(format!("{count} in background")),
        }
        let status = self.pulls.as_ref().and_then(Pulls::status);
        parts.extend(status.as_ref().and_then(pulls::short));
        if !self.attached.is_empty() {
            parts.push(format!("{} attached", self.attached.len()));
        }
        let quitting = self.quit_asked.is_some_and(|at| at.elapsed() < QUIT_WINDOW);
        match quitting {
            true => parts = vec!["Press Ctrl+C again to leave".into()],
            false => {
                let what = match &self.session.copy {
                    Some(_) => "a copy of ",
                    None => "",
                };
                parts.push(format!("{what}{}", self.session.folders.root.display()));
            }
        }
        Line::new(text::shorten(&parts.join("  ·  "), width), dim())
    }

    async fn input(
        &mut self,
        input: Input,
        stream: &mut EventStream,
        thread: &Thread,
    ) -> anyhow::Result<Next> {
        match input {
            Input::Paste(text) => {
                self.last_key = Instant::now();
                self.editor.insert(&text);
            }
            Input::Resize(..) => {
                if let Some(screen) = &mut self.screen {
                    screen.resize()?;
                }
            }
            Input::Key(key) if key.kind != KeyEventKind::Release => {
                // Windows sends pasted text as key presses. An Enter that is directly followed by
                // another key belongs to a paste, and must not send half of it.
                if cfg!(windows) && key.code == KeyCode::Enter && self.approvals.is_empty() {
                    while let Ok(Some(next)) = timeout(PASTE_GAP, stream.next()).await {
                        match next? {
                            Input::Key(next) if next.kind == KeyEventKind::Release => {}
                            Input::Key(next) => {
                                self.editor.insert("\n");
                                return self.key(next, thread);
                            }
                            _ => break,
                        }
                    }
                }
                return self.key(key, thread);
            }
            _ => {}
        }
        Ok(Next::Go)
    }

    fn key(&mut self, key: KeyEvent, thread: &Thread) -> anyhow::Result<Next> {
        let settled = self.last_key.elapsed() >= SETTLE;
        self.last_key = Instant::now();
        let ctrl = key.modifiers == KeyModifiers::CONTROL;

        if ctrl && key.code == KeyCode::Char('c') {
            if self.quit_asked.is_some_and(|at| at.elapsed() < QUIT_WINDOW) {
                return Ok(Next::Quit);
            }
            self.quit_asked = Some(Instant::now());
            thread.send(Command::Interrupt);
            self.declining = false;
            self.editor.take();
            return Ok(Next::Go);
        }
        self.quit_asked = None;

        if key.code == KeyCode::BackTab {
            let mode = thread.mode().next();
            thread.send(Command::SetMode { mode });
            return Ok(Next::Go);
        }
        if self.declining {
            match key.code {
                KeyCode::Esc => self.declining = false,
                KeyCode::Enter => {
                    let reason = self.editor.take().trim().to_owned();
                    let decision = match self.asks_question() {
                        // An empty answer is none.
                        true if reason.is_empty() => return Ok(Next::Go),
                        true => Decision::Answer { text: reason },
                        false => Decision::Deny {
                            reason: (!reason.is_empty()).then_some(reason),
                        },
                    };
                    self.answer_approval(decision, thread);
                }
                _ => {
                    self.editor.key(key);
                }
            }
            return Ok(Next::Go);
        }
        if let Some(approval) = self.approvals.front()
            && (settled || key.code == KeyCode::Esc)
        {
            let choice = match key.code {
                KeyCode::Char(key @ '1'..='9') => approval.choices.get(key as usize - '1' as usize),
                _ => None,
            };
            let decision = match key.code {
                _ if let Some(text) = choice => Decision::Answer { text: text.clone() },
                KeyCode::Char('n') if !approval.choices.is_empty() => Decision::Allow,
                KeyCode::Char('y') if approval.choices.is_empty() => Decision::Allow,
                KeyCode::Char('a') if approval.session_scope.is_some() => Decision::AllowForSession,
                KeyCode::Char('n') => Decision::Deny { reason: None },
                KeyCode::Char('t') => {
                    self.declining = true;
                    return Ok(Next::Go);
                }
                KeyCode::Esc => {
                    // An agent in the background does not end with the turn.
                    if let Some(name) = approval.agent.clone() {
                        thread.send(Command::StopAgent { name });
                    }
                    thread.send(Command::Interrupt);
                    return Ok(Next::Go);
                }
                // Anything else is the start of a message.
                _ => return self.edit(key, thread),
            };
            self.answer_approval(decision, thread);
            return Ok(Next::Go);
        }

        self.edit(key, thread)
    }

    fn edit(&mut self, key: KeyEvent, thread: &Thread) -> anyhow::Result<Next> {
        let ctrl = key.modifiers == KeyModifiers::CONTROL;
        match key.code {
            KeyCode::Esc => thread.send(Command::Interrupt),
            KeyCode::Char('d') if ctrl && self.editor.text().is_empty() => return Ok(Next::Quit),
            KeyCode::Enter
                if key
                    .modifiers
                    .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT) =>
            {
                self.editor.insert("\n");
            }
            KeyCode::Enter if self.editor.text().ends_with('\\') => {
                let text = self.editor.take();
                self.editor.insert(text.trim_end_matches('\\'));
                self.editor.insert("\n");
            }
            KeyCode::Enter => return self.submit(thread),
            KeyCode::Tab if let Some(next) = self.suggested() => {
                let next = next.to_owned();
                self.editor.insert(&next);
            }
            _ => {
                self.editor.key(key);
            }
        }
        Ok(Next::Go)
    }

    /// Whether the user is asked a question, rather than for a permission.
    fn asks_question(&self) -> bool {
        let approval = self.approvals.front();
        approval.is_some_and(|approval| !approval.choices.is_empty())
    }

    fn answer_approval(&mut self, decision: Decision, thread: &Thread) {
        self.declining = false;
        if let Some(approval) = self.approvals.pop_front() {
            thread.send(Command::ResolveApproval {
                approval_id: approval.id,
                decision,
            });
        }
    }

    fn submit(&mut self, thread: &Thread) -> anyhow::Result<Next> {
        let text = self.editor.take();
        let text = text.trim();
        if text.is_empty() && self.attached.is_empty() {
            return Ok(Next::Go);
        }
        if !text.is_empty() {
            self.editor.remember(text);
        }
        let first = text.split_whitespace().next().unwrap_or("");
        // A message can also start with a path, such as /etc/hosts.
        if first.starts_with('/') && !first[1..].contains(['/', '.']) {
            let argument = text[first.len()..].trim().to_owned();
            if first == "/models" {
                return Ok(Next::Models(argument));
            }
            if first == "/pr" && !argument.starts_with("open") {
                return Ok(Next::Pull(argument));
            }
            if first == "/schedule" {
                return Ok(Next::Schedule(argument));
            }
            return Ok(self.command(&first[1..], &argument, thread));
        }
        self.say(text, thread);
        Ok(Next::Go)
    }

    fn say(&mut self, text: &str, thread: &Thread) {
        self.queued.push_back(text.into());
        let Attached { images, files } = std::mem::take(&mut self.attached);
        thread.send(Command::SendMessage {
            text: text.into(),
            images,
            files,
        });
    }

    async fn models(&mut self, argument: &str) {
        let folders = &self.session.folders;
        let result = match argument.split_once(char::is_whitespace) {
            None if argument.is_empty() => models::list(folders).await,
            Some(("start", name)) => models::begin(folders, name.trim()).await,
            Some(("stop", name)) => models::stop(folders, name.trim()).await,
            _ => Err(anyhow::anyhow!(
                "Use /models, /models start <name> or /models stop <name>"
            )),
        };
        match result {
            Ok(shown) => self.info(&shown),
            Err(error) => self.notice(NoticeLevel::Error, &format!("{error:#}")),
        }
    }

    async fn schedule(&mut self, argument: &str, thread: &Thread) {
        let folders = &self.session.folders;
        match schedule::in_session(folders, argument, thread.mode()).await {
            Ok(shown) => self.info(&shown),
            Err(error) => self.notice(NoticeLevel::Error, &format!("{error:#}")),
        }
    }

    /// Lists the user's messages, or goes back to before one of them.
    fn rewind(&mut self, argument: &str, thread: &Thread) {
        if argument.is_empty() {
            let width = self.width().saturating_sub(8);
            let turns = self.turns.iter().enumerate();
            let turns = turns.filter(|(_, turn)| !turn.text.is_empty());
            let lines = turns.map(|(at, turn)| {
                let text = text::printable(turn.text.lines().next().unwrap_or_default());
                format!("{:>3}  {}", at + 1, text::shorten(&text, width))
            });
            let lines: Vec<_> = lines.collect();
            return match lines.is_empty() {
                true => self.info("There is no message to go back to."),
                false => self.info(&format!(
                    "{}\n\n/rewind <number> takes the files and the chat back to before that \
                     message. Add files or chat for only one of them.",
                    lines.join("\n")
                )),
            };
        }
        let mut words = argument.split_whitespace();
        let number = words.next().and_then(|word| word.parse::<usize>().ok());
        let (files, conversation) = match (words.next(), words.next()) {
            (None, _) => (true, true),
            (Some("files"), None) => (true, false),
            (Some("chat"), None) => (false, true),
            _ => return self.notice(NoticeLevel::Error, REWIND_USAGE),
        };
        let turn = number.and_then(|number| self.turns.get(number.checked_sub(1)?));
        let Some(turn) = turn else {
            return self.notice(NoticeLevel::Error, REWIND_USAGE);
        };
        if files && !turn.has_files {
            let message = "The files from before that message are not kept. Add chat to take only \
                           the chat back.";
            return self.notice(NoticeLevel::Error, message);
        }
        self.again = conversation.then(|| turn.text.clone());
        thread.send(Command::GoBack {
            turn_id: turn.id.clone(),
            files,
            conversation,
        });
    }

    fn command(&mut self, name: &str, argument: &str, thread: &Thread) -> Next {
        match (name, argument) {
            ("help", _) => self.info(HELP),
            ("quit" | "exit", _) => return Next::Quit,
            ("new" | "clear", _) => return Next::NewSession,
            ("follow-up", "") => match self.follow_ups.is_empty() {
                true => self.info("Pony has suggested no other work in this session."),
                false => self.list_follow_ups(1),
            },
            ("follow-up", number) => {
                let number = number.parse::<usize>().ok();
                let task = number.and_then(|number| self.follow_ups.get(number.checked_sub(1)?));
                match task {
                    Some(task) => return Next::FollowUp(task.prompt.clone()),
                    None => self.notice(NoticeLevel::Error, "There is no work with this number."),
                }
            }
            ("model", "") => {
                let (current, _) = thread.model();
                let models = MODELS.iter().map(|model| {
                    let mark = if model.id == current { "●" } else { " " };
                    let (input, output) = (model.input, model.output);
                    format!("{mark} {:<20} ${input:.2} in, ${output:.2} out", model.id)
                });
                let own = &self.session.settings.models;
                let own = own.keys().filter(|name| model_info(name).is_none());
                let own = own.map(|name| {
                    let mark = if *name == current { "●" } else { " " };
                    format!("{mark} {name:<20} from your settings")
                });
                let models: Vec<_> = models.chain(own).collect();
                let text = "Dollars per million tokens. Switch with /model <name>.";
                self.info(&format!("{}\n{text}", models.join("\n")));
            }
            ("model", model) => {
                thread.send(Command::Configure {
                    model: Some(model.into()),
                    effort: None,
                });
                let own = settings::ModelSettings::find(&self.session.settings.models, model);
                let name = own.and_then(|own| own.model.as_deref()).unwrap_or(model);
                let has_price = own.is_some_and(|own| own.cost_usd(&Usage::default()).is_some());
                match model_info(name).is_some() || has_price {
                    true => self.info(&format!("Using {model} from the next request on.")),
                    false => self.info(&format!(
                        "Using {model} from the next request on. Pony does not know its price, so \
                         its cost is not counted."
                    )),
                }
            }
            ("effort", level) => match level.parse::<Effort>() {
                Ok(effort) => {
                    thread.send(Command::Configure {
                        model: None,
                        effort: Some(effort),
                    });
                    self.info(&format!("Using {effort} effort from the next request on."));
                }
                Err(message) => self.notice(NoticeLevel::Error, &message),
            },
            ("mode", "") => self.info(&format!("{MODES}\n\nNow: {}", thread.mode())),
            ("mode", name) => match name.parse::<Mode>() {
                Ok(mode) => {
                    thread.send(Command::SetMode { mode });
                    self.info(&format!("The mode is now {mode}."));
                }
                Err(message) => self.notice(NoticeLevel::Error, &message),
            },
            ("undo", "") => thread.send(Command::Undo { conversation: true }),
            ("undo", "files") => thread.send(Command::Undo {
                conversation: false,
            }),
            ("undo", _) => self.notice(NoticeLevel::Error, "Use /undo or /undo files."),
            ("rewind", argument) => self.rewind(argument, thread),
            ("btw", "") => {
                thread.send(Command::EndAside);
                self.info("Forgot the questions on the side. /btw <question> asks a new one.");
            }
            ("btw", question) => thread.send(Command::AskAside {
                text: question.into(),
            }),
            ("compact", _) => thread.send(Command::Compact),
            ("merge", _) => thread.send(Command::BringBack),
            ("tasks", "") => {
                let line = |job: &JobSummary| {
                    let state = job.end.as_deref().unwrap_or("running");
                    format!("{:>3}  {}  ({state})", job.id, job.title)
                };
                let agents = thread.agents();
                let working = agents.iter().filter(|agent| {
                    matches!(agent.state, AgentState::Working | AgentState::Waiting)
                });
                let parts = [
                    ("Steps", self.tasks.lines().map(Into::into).collect()),
                    ("Agents at work", working.map(view::agent_summary).collect()),
                    (
                        "In the background",
                        thread.background().list().iter().map(line).collect(),
                    ),
                ];
                let describe = |(title, lines): &(&str, Vec<String>)| match lines.is_empty() {
                    true => format!("{title}: none"),
                    false => format!("{title}:\n{}", lines.join("\n")),
                };
                self.info(&parts.each_ref().map(describe).join("\n\n"));
            }
            ("tasks", id) if id.parse::<usize>().is_ok() => {
                let output = thread.background().output(id.parse().unwrap_or_default());
                match output {
                    Ok(output) => self.info(&view::output(&output)),
                    Err(message) => self.notice(NoticeLevel::Error, &message),
                }
            }
            ("context", _) => self.info(&view::context(&thread.context_use(self.context))),
            ("tasks", action) => {
                let wanted = action.strip_prefix("stop").map(str::trim);
                let agents = thread.agents();
                let agent = agents.iter().find(|agent| Some(&*agent.name) == wanted);
                let stopped = match (agent, wanted.and_then(|wanted| wanted.parse().ok())) {
                    (Some(agent), _) => {
                        let name = agent.name.clone();
                        thread.send(Command::StopAgent { name });
                        return Next::Go;
                    }
                    (None, Some(id)) => thread.background().stop(id),
                    _ => Err("Use /tasks, /tasks <number> or /tasks stop <name or number>.".into()),
                };
                match stopped {
                    Ok(()) => self.info("Stopped."),
                    Err(message) => self.notice(NoticeLevel::Error, &message),
                }
            }
            ("agents", "") => {
                let mut lines: Vec<_> = thread.agents().iter().map(view::agent_summary).collect();
                if lines.is_empty() {
                    lines.push("No agents were started in this session.".into());
                }
                let roles = self.session.roles.all.iter();
                let roles: Vec<_> = roles.map(|role| role.name.as_str()).collect();
                if !roles.is_empty() {
                    lines.push(format!("Your own kinds of agents: {}", roles.join(", ")));
                }
                self.info(&lines.join("\n"));
            }
            ("agents", action) => {
                let mut words = action.splitn(3, char::is_whitespace).map(str::trim);
                let command = match (words.next(), words.next(), words.next()) {
                    (Some("stop"), Some(name), None) => Command::StopAgent { name: name.into() },
                    (Some("tell"), Some(name), Some(text)) if !text.is_empty() => {
                        Command::MessageAgent {
                            name: name.into(),
                            text: text.into(),
                        }
                    }
                    _ => {
                        let usage = "Use /agents, /agents stop <name> or /agents tell <name> \
                                     <message>.";
                        self.notice(NoticeLevel::Error, usage);
                        return Next::Go;
                    }
                };
                thread.send(command);
            }
            ("redo", _) => thread.send(Command::Redo),
            ("mcp", _) => self.info(&setup::describe_servers(&self.session.mcp)),
            ("config", text) => match config::in_session(&self.session.folders.home, text) {
                Ok(shown) => self.info(&shown),
                Err(error) => self.notice(NoticeLevel::Error, &format!("{error:#}.")),
            },
            ("skills", _) => {
                let skills = self.session.skills.all.iter();
                let line = |skill: &Skill| {
                    let description = text::shorten(&skill.description, 100);
                    format!("/{}  {description}", skill.name)
                };
                let lines: Vec<_> = skills.map(line).collect();
                match lines.is_empty() {
                    true => self.info("No skills. They go into .pony/skills/<name>/SKILL.md."),
                    false => self.info(&lines.join("\n")),
                }
            }
            ("sandbox", _) => {
                let message = match &self.session.sandbox {
                    None => {
                        "Commands run without a sandbox. They can do whatever you can do.".into()
                    }
                    Some(sandbox) => {
                        let network = match (sandbox.blocks_network(), sandbox.hosts()) {
                            (true, []) => "They have no network.".into(),
                            (true, hosts) => format!("They can only reach {}.", hosts.join(", ")),
                            (false, _) => match sandbox.network_problem() {
                                Some(problem) => format!("They can use the network: {problem}."),
                                None => "They can use the network.".into(),
                            },
                        };
                        format!(
                            "Commands can write only to the project and a temporary folder. \
                             {network} Pony asks before it runs one outside the sandbox."
                        )
                    }
                };
                self.info(&message);
            }
            ("cost", _) => {
                let totals = thread.totals();
                let usage = totals.usage;
                let more = match totals.cost_incomplete {
                    true => " and the unknown price of some requests",
                    false => "",
                };
                self.info(&format!(
                    "${:.4}{more}, at list prices\n{} tokens in, {} read from the cache, {} \
                     written to it, {} out",
                    totals.cost_usd, usage.input, usage.cache_read, usage.cache_write, usage.output
                ));
            }
            ("attach" | "image", "") => {
                self.notice(NoticeLevel::Error, "Which file? /attach <file>");
            }
            ("attach" | "image", file) => {
                let path = self
                    .session
                    .folders
                    .root
                    .join(Path::new(file.trim_matches('"')));
                if let Err(message) = self.attached.add(&path) {
                    self.notice(NoticeLevel::Error, &message);
                }
            }
            ("init", "") => self.say(INIT, thread),
            ("init", more) => self.say(&format!("{INIT}\n\n{more}"), thread),
            ("review", "") => {
                let what = "the changes that are not committed yet. If there are none, the \
                            commits of this branch that the main branch does not have.";
                self.say(&format!("{REVIEW}{what}"), thread);
            }
            ("review", what) => self.say(&format!("{REVIEW}{what}"), thread),
            ("pr", open) => match open.strip_prefix("open").map_or("", str::trim) {
                "" => self.say(PULL, thread),
                more => self.say(&format!("{PULL}\n\n{more}"), thread),
            },
            ("commit", "") => self.say(COMMIT, thread),
            ("commit", more) => self.say(&format!("{COMMIT}\n\n{more}"), thread),
            ("coordinate", "") => {
                self.notice(NoticeLevel::Error, "Use /coordinate <goal>.");
            }
            ("coordinate", _) if !self.session.settings.agents.enabled => {
                let message = "The settings turn agents off, under [agents].";
                self.notice(NoticeLevel::Error, message);
            }
            ("coordinate", goal) => self.say(&format!("{COORDINATE}\n\nThe goal: {goal}"), thread),
            ("branch", _) if self.working_since.is_some() => {
                self.notice(NoticeLevel::Error, "Stop the current work first.");
            }
            ("branch", name) => {
                return Next::Branch((!name.is_empty()).then(|| name.to_owned()));
            }
            ("export", file) => {
                let folders = &self.session.folders;
                let file = match file.trim_matches('"') {
                    "" => export::default_name(thread.id()),
                    file => file.to_owned(),
                };
                let path = folders.root.join(file);
                let session = folders.store().read(thread.id());
                let written = session
                    .map_err(anyhow::Error::from)
                    .and_then(|session| export::write(&session, &path));
                match written {
                    Ok(()) => self.info(&format!("Wrote {}.", path.display())),
                    Err(error) => self.notice(NoticeLevel::Error, &format!("{error:#}")),
                }
            }
            ("memory", _) => {
                let message = match self.session.memory() {
                    None => "The settings turn this off.".to_owned(),
                    Some(memory) => match memory.notes() {
                        notes if notes.is_empty() => {
                            "There are no notes about this project.".into()
                        }
                        notes => format!("{notes}\n\nYou can edit {}.", memory.path().display()),
                    },
                };
                self.info(&message);
            }
            ("rename", "") => self.notice(NoticeLevel::Error, "Which name? /rename <name>"),
            ("rename", name) => {
                thread.send(Command::Rename { name: name.into() });
                self.info(&format!("This session is now called {name}."));
            }
            _ if self.session.skills.find(name).is_some() => {
                let more = match argument {
                    "" => String::new(),
                    argument => format!(" Arguments: {argument}"),
                };
                self.say(&format!("Use the skill {name}.{more}"), thread);
            }
            _ => {
                let message = format!("There is no command /{name}. /help lists them.");
                self.notice(NoticeLevel::Error, &message);
            }
        }
        Next::Go
    }
}
