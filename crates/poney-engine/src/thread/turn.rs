//! The agent loop.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::future::join_all;
use poney_protocol::{
    Approval, Checkpoint, Decision, Event, Item, ItemKind, Mode, NoticeLevel, ToolStatus,
    TurnStatus,
    model::{Block, Message, ToolSpec},
    new_id,
};
use poney_providers::{
    ErrorKind, ModelReply, ModelRequest, Stop, StreamPart, cost_usd, model_info,
};
use poney_tools::{Access, Prepared, Running, Tool, ToolOutput};
use serde_json::Value;
use tokio::sync::{mpsc::unbounded_channel, oneshot};
use tokio_util::sync::CancellationToken;

use super::{Approvals, History, Job, Shared, ThreadConfig, Totals};
use crate::{instructions, permissions::Verdict, prompt};

/// How often a reply that broke off is requested again.
const MAX_RETRIES: u32 = 3;
/// How often in a row a tool call may be cut off by the output limit.
const MAX_CUT_OFF: u32 = 3;
/// How many replies in a row may ask only for things that nobody is there to approve.
const MAX_DECLINED: u32 = 3;
/// How many calls in one turn may be declined because nobody is there to approve them.
const MAX_DECLINED_CALLS: usize = 12;

pub struct Worker {
    pub config: ThreadConfig,
    pub shared: Arc<Shared>,
    pub tools: HashMap<String, Arc<dyn Tool>>,
    pub specs: Vec<ToolSpec>,
    pub system: String,
    pub messages: Vec<Message>,
    /// Goes in front of the first message.
    pub opening: Option<String>,
    pub history: History,
    /// The mode that the model knows about.
    pub told: Mutex<Option<Mode>>,
    /// Things that happened between turns and that the model has to know.
    pub notes: Vec<String>,
}

struct Call {
    id: String,
    name: String,
    input: Value,
}

impl Worker {
    /// Saves the files before a turn, so that it can be undone.
    pub async fn checkpoint(&mut self) {
        let files = match &self.config.checkpoints {
            None => None,
            Some(checkpoints) => match checkpoints.save().await {
                Ok(tree) => Some(tree),
                Err(error) => {
                    // It would fail again each time.
                    self.config.checkpoints = None;
                    let message = format!(
                        "The files could not be saved, so /undo cannot bring them back in this \
                         session: {error}."
                    );
                    self.shared.hub.notice(NoticeLevel::Warning, message);
                    None
                }
            },
        };
        let messages = self.messages.len();
        let checkpoint = Checkpoint { files, messages };
        self.emit(Event::CheckpointSaved { checkpoint });
    }

    fn emit(&mut self, event: Event) {
        self.history.follow(&event);
        self.shared.hub.emit(event);
    }

    pub async fn job(&mut self, job: Job) -> Result<(), String> {
        let (tree, messages, redo) = match job {
            Job::Undo { conversation } => {
                let last = self.history.checkpoints.last().cloned();
                let last = last.ok_or("There is nothing to undo.")?;
                if last.files.is_none() && !conversation {
                    return Err("The files were not saved before the last turn.".into());
                }
                (last.files, conversation.then_some(last.messages), false)
            }
            Job::Redo => {
                let tree = self.history.undone.clone();
                (Some(tree.ok_or("There is nothing to redo.")?), None, true)
            }
        };
        let (mut files, mut before) = (Vec::new(), String::new());
        if let Some(tree) = tree {
            let checkpoints = self.config.checkpoints.as_ref();
            let checkpoints = checkpoints.ok_or("Files are not saved in this session.")?;
            let restored = checkpoints.restore(&tree).await;
            let restored = restored.map_err(|error| {
                format!("The files could not be brought back completely: {error}.")
            })?;
            (files, before) = (restored.files, restored.before);
        }
        match messages {
            Some(messages) => self.rewind(messages)?,
            None if files.is_empty() => {}
            None => {
                let what = match redo {
                    true => "brought back the changes to files that they had undone",
                    false => "undid the changes to files from the last turn",
                };
                let files = files.join(", ");
                self.notes
                    .push(format!("The person {what}. These files changed: {files}"));
            }
        }
        self.emit(Event::FilesRestored {
            files,
            before,
            conversation: messages.is_some(),
            redo,
        });
        Ok(())
    }

    fn rewind(&mut self, messages: usize) -> Result<(), String> {
        let saved = self.shared.hub.rewind(messages);
        saved.map_err(|error| error.to_string())?;
        self.messages.truncate(messages);
        self.notes.clear();
        let told = match self.messages.is_empty() {
            true => {
                let context = &self.config.context;
                let instructions = instructions::load(&self.config.home, &context.root);
                let opening = prompt::opening(&context.root, &context.shell, &instructions);
                self.opening = Some(opening);
                Some(Mode::default())
            }
            // The message that named the mode may be gone.
            false => None,
        };
        *self.told.lock().unwrap() = told;
        Ok(())
    }

    /// Tells the model what changed, in front of or after what it gets anyway.
    fn take_notes(&mut self) -> Option<Block> {
        let mode = self.shared.gate.mode();
        if self.told.lock().unwrap().replace(mode) != Some(mode) {
            self.notes.push(prompt::mode(mode).into());
        }
        if self.notes.is_empty() {
            return None;
        }
        let notes = std::mem::take(&mut self.notes).join("\n");
        let text = format!("<note>\n{notes}\n</note>");
        Some(Block::Text { text })
    }

    pub fn start_turn(&self) -> Totals {
        let mut totals = self.shared.totals.lock().unwrap();
        // Whether the price is known is reported for each turn.
        let before = *totals;
        totals.cost_incomplete = false;
        before
    }

    pub fn used_since(&self, before: Totals) -> Totals {
        let mut totals = self.shared.totals.lock().unwrap();
        let mut used = *totals;
        used.usage.input -= before.usage.input;
        used.usage.output -= before.usage.output;
        used.usage.cache_read -= before.usage.cache_read;
        used.usage.cache_write -= before.usage.cache_write;
        used.cost_usd -= before.cost_usd;
        totals.cost_incomplete |= before.cost_incomplete;
        used
    }

    /// Works until the model has nothing left to do. The error is a message for the user.
    pub async fn run(&mut self, cancel: &CancellationToken) -> Result<TurnStatus, String> {
        let mut requests = 0;
        let mut cut_off = 0;
        let mut declined = 0;
        let mut declined_calls = 0;
        let mut results = Vec::new();
        loop {
            self.add_user_message(std::mem::take(&mut results))?;
            self.check_limits(requests)?;
            requests += 1;
            let Some(reply) = self.request(cancel).await? else {
                return Ok(TurnStatus::Interrupted);
            };
            let calls: Vec<Call> = reply
                .message
                .tool_uses()
                .map(|call| Call {
                    id: call.id.into(),
                    name: call.name.into(),
                    input: call.input.clone(),
                })
                .collect();
            match reply.stop {
                Stop::ToolUse if !calls.is_empty() => {
                    self.push(reply.message)?;
                    cut_off = 0;
                    let statuses;
                    (results, statuses) = self.run_calls(calls, cancel).await;
                    if cancel.is_cancelled() {
                        self.push(Message::user(results))?;
                        return Ok(TurnStatus::Interrupted);
                    }
                    // Some models would go on trying other ways for ever.
                    let denied = statuses
                        .iter()
                        .filter(|s| **s == ToolStatus::Denied)
                        .count();
                    declined_calls += denied;
                    declined = if denied == statuses.len() {
                        declined + 1
                    } else {
                        0
                    };
                    let stuck = declined >= MAX_DECLINED || declined_calls >= MAX_DECLINED_CALLS;
                    if self.config.approvals == Approvals::Decline && stuck {
                        self.push(Message::user(results))?;
                        return Err(
                            "Stopped because the model kept asking for calls that are not \
                                    allowed. Allow what it needs with --allow."
                                .into(),
                        );
                    }
                }
                Stop::MaxTokens if !calls.is_empty() => {
                    cut_off += 1;
                    if cut_off > MAX_CUT_OFF {
                        return Err("The model kept writing calls that are too long.".into());
                    }
                    self.push(reply.message)?;
                    let text = "This call was cut off by the output limit and did not run. Do the \
                                work in smaller steps.";
                    results = calls.iter().map(|call| result(call, text, true)).collect();
                }
                Stop::EndTurn | Stop::ToolUse | Stop::MaxTokens => {
                    if reply.stop == Stop::MaxTokens {
                        let message = "The answer was cut off by the output limit.";
                        self.shared.hub.notice(NoticeLevel::Warning, message);
                    }
                    // Providers reject a message without content.
                    if !reply.message.content.is_empty() {
                        self.push(reply.message)?;
                    }
                    if self.shared.inputs.lock().unwrap().is_empty() {
                        return Ok(TurnStatus::Completed);
                    }
                }
                Stop::Pause => self.push(reply.message)?,
                // These replies are not kept, because they can hold half a tool call.
                Stop::ContextFull => {
                    return Err(
                        "The conversation is too long for the model. Start a new session \
                                with /clear."
                            .into(),
                    );
                }
                Stop::Refusal(explanation) => {
                    let explanation = explanation.unwrap_or_default();
                    let message = format!("The model declined to answer. {explanation}");
                    return Err(message.trim_end().into());
                }
                Stop::Other(reason) => {
                    return Err(format!("The model stopped unexpectedly ({reason})."));
                }
            }
        }
    }

    fn check_limits(&self, requests: u32) -> Result<(), String> {
        if self.config.max_requests.is_some_and(|max| requests >= max) {
            return Err(format!(
                "Stopped after {requests} model requests, the limit."
            ));
        }
        let cost = self.shared.totals.lock().unwrap().cost_usd;
        match self.config.max_cost_usd {
            Some(max) if cost >= max => Err(format!(
                "Stopped because the session has cost ${cost:.2} and the limit is ${max:.2}."
            )),
            _ => Ok(()),
        }
    }

    fn push(&mut self, message: Message) -> Result<(), String> {
        let saved = self.shared.hub.save(&message);
        self.messages.push(message);
        saved.map_err(|error| error.to_string())
    }

    /// Sends tool results together with everything the user wrote meanwhile.
    fn add_user_message(&mut self, mut blocks: Vec<Block>) -> Result<(), String> {
        let inputs: Vec<_> = self.shared.inputs.lock().unwrap().drain(..).collect();
        if (!blocks.is_empty() || !inputs.is_empty())
            && let Some(notes) = self.take_notes()
        {
            blocks.push(notes);
        }
        for input in inputs {
            self.shared.hub.emit(Event::ItemCompleted {
                item: Item {
                    id: new_id(),
                    kind: ItemKind::UserMessage {
                        text: input.text.clone(),
                        images: input.images.len(),
                    },
                },
            });
            if let Some(text) = self.opening.take() {
                blocks.push(Block::Text { text });
            }
            let images = input.images.into_iter();
            blocks.extend(images.map(|image| Block::Image { image }));
            if !input.text.is_empty() {
                blocks.push(Block::Text { text: input.text });
            }
        }
        match blocks.is_empty() {
            true => Ok(()),
            false => self.push(Message::user(blocks)),
        }
    }

    /// Asks the model for the next reply. `None` means that the user stopped it.
    async fn request(&self, cancel: &CancellationToken) -> Result<Option<ModelReply>, String> {
        let hub = &self.shared.hub;
        let mut retries = 0;
        loop {
            let (model, effort) = self.shared.model.lock().unwrap().clone();
            let request = ModelRequest {
                model: &model,
                effort,
                system: &self.system,
                tools: &self.specs,
                messages: &self.messages,
            };
            let (sender, mut parts) = unbounded_channel();
            let mut streamed = Streamed::default();
            let send = self.config.provider.send(request, &sender);
            tokio::pin!(send);
            let outcome = loop {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => break None,
                    Some(part) = parts.recv() => streamed.add(part, &self.shared),
                    reply = &mut send => break Some(reply),
                }
            };
            while let Ok(part) = parts.try_recv() {
                streamed.add(part, &self.shared);
            }
            streamed.finish(&self.shared);
            let error = match outcome {
                None => return Ok(None),
                Some(Ok(reply)) => {
                    self.record_usage(&reply);
                    return Ok(Some(reply));
                }
                Some(Err(error)) => error,
            };
            if !error.retryable || retries == MAX_RETRIES {
                return Err(match error.kind {
                    ErrorKind::Credentials => {
                        format!("{error}\nCheck your API key with `poney auth status`.")
                    }
                    _ => error.to_string(),
                });
            }
            let delay = Duration::from_secs(1 << retries);
            retries += 1;
            let seconds = delay.as_secs();
            hub.notice(
                NoticeLevel::Warning,
                format!("The reply broke off ({error}). Trying again in {seconds} s."),
            );
            tokio::select! {
                () = cancel.cancelled() => return Ok(None),
                () = tokio::time::sleep(delay) => {}
            }
        }
    }

    fn record_usage(&self, reply: &ModelReply) {
        let cost = cost_usd(&reply.model, &reply.usage);
        self.shared.totals.lock().unwrap().add(reply.usage, cost);
        self.shared.hub.emit(Event::UsageUpdated {
            model: reply.model.clone(),
            usage: reply.usage,
            cost_usd: cost,
        });
        let used = reply.usage.context() + reply.usage.output;
        if let Some(info) = model_info(&reply.model)
            && used > info.context / 10 * 9
        {
            let message = "The conversation fills more than 90% of the model's context.";
            self.shared.hub.notice(NoticeLevel::Warning, message);
        }
    }

    /// Runs the calls of one reply. Neighbouring calls that only read run at the same time.
    async fn run_calls(
        &self,
        calls: Vec<Call>,
        cancel: &CancellationToken,
    ) -> (Vec<Block>, Vec<ToolStatus>) {
        let reads = |call: &Call| {
            let tool = self.tools.get(&call.name);
            tool.is_some_and(|tool| tool.is_read_only())
        };
        let mut results = Vec::with_capacity(calls.len());
        for group in calls.chunk_by(|a, b| reads(a) && reads(b)) {
            let running = group.iter().map(|call| self.run_call(call, cancel));
            results.extend(join_all(running).await);
        }
        results.into_iter().unzip()
    }

    async fn run_call(&self, call: &Call, cancel: &CancellationToken) -> (Block, ToolStatus) {
        let mut item = ToolItem {
            id: new_id(),
            tool: call.name.clone(),
            title: String::new(),
            input: call.input.clone(),
            diff: None,
        };
        let (status, output) = self.allow_and_run(call, &mut item, cancel).await;
        self.shared.hub.emit(Event::ItemCompleted {
            item: item.at(status, output.text.clone()),
        });
        let result = Block::ToolResult {
            tool_use_id: call.id.clone(),
            // Some providers reject an empty result.
            text: match output.text.is_empty() {
                true => "(no output)".into(),
                false => output.text,
            },
            image: output.image,
            is_error: output.is_error,
        };
        (result, status)
    }

    async fn allow_and_run(
        &self,
        call: &Call,
        item: &mut ToolItem,
        cancel: &CancellationToken,
    ) -> (ToolStatus, ToolOutput) {
        let cancelled = || {
            let text = "The user stopped the turn before this call ran.";
            (ToolStatus::Cancelled, ToolOutput::error(text))
        };
        if cancel.is_cancelled() {
            return cancelled();
        }
        let Some(tool) = self.tools.get(&call.name) else {
            let text = format!("There is no tool named {}.", call.name);
            return (ToolStatus::Failed, ToolOutput::error(text));
        };
        let prepared = match tool.prepare(call.input.clone(), &self.config.context) {
            Ok(prepared) => prepared,
            Err(message) => return (ToolStatus::Failed, ToolOutput::error(message)),
        };
        item.title.clone_from(&prepared.title);
        item.diff.clone_from(&prepared.diff);
        match self.permission(item, &prepared, cancel).await {
            Some(Decision::Allow | Decision::AllowForSession) => {}
            Some(Decision::Deny { reason }) => {
                let text = reason.unwrap_or_else(|| "The user declined this call.".into());
                return (ToolStatus::Denied, ToolOutput::error(text));
            }
            None => return cancelled(),
        }

        let hub = &self.shared.hub;
        hub.emit(Event::ItemStarted {
            item: item.at(ToolStatus::Running, String::new()),
        });
        let (sender, mut chunks) = unbounded_channel();
        let running = Running {
            cancel: cancel.clone(),
            output: sender,
        };
        let run = prepared.run(&self.config.context, running);
        tokio::pin!(run);
        let output = loop {
            tokio::select! {
                output = &mut run => break output,
                Some(text) = chunks.recv() => hub.emit(Event::ItemDelta {
                    item_id: item.id.clone(),
                    text,
                }),
            }
        };
        let status = match (output.is_error, cancel.is_cancelled()) {
            (false, _) => ToolStatus::Succeeded,
            (true, true) => ToolStatus::Cancelled,
            (true, false) => ToolStatus::Failed,
        };
        (status, output)
    }

    /// Asks the gate, and the user if the gate says so. `None` means that the turn was stopped.
    async fn permission(
        &self,
        item: &ToolItem,
        prepared: &Prepared,
        cancel: &CancellationToken,
    ) -> Option<Decision> {
        let gate = &self.shared.gate;
        let (reason, session) = match gate.check(&prepared.access) {
            Verdict::Allow => return Some(Decision::Allow),
            Verdict::Deny { reason } => {
                return Some(Decision::Deny {
                    reason: Some(reason),
                });
            }
            Verdict::Ask { reason, session } => (reason, session),
        };
        let plan = matches!(prepared.access, Access::Plan(_));
        if self.config.approvals == Approvals::Decline && plan {
            let reason = "Nobody is there to approve the plan. Give it as your answer instead.";
            return Some(Decision::Deny {
                reason: Some(reason.into()),
            });
        }
        if self.config.approvals == Approvals::Decline {
            return Some(Decision::Deny {
                reason: Some(format!(
                    "{reason}, and nobody can approve it, because Poney runs without a user. \
                     Do not try to reach the same result another way. If you cannot finish without \
                     it, stop and say what has to be allowed."
                )),
            });
        }
        let approval_id = new_id();
        let (sender, answer) = oneshot::channel();
        self.shared
            .approvals
            .lock()
            .unwrap()
            .insert(approval_id.clone(), sender);
        let detail = match (&prepared.access, &prepared.diff) {
            (Access::Shell(text) | Access::Unsandboxed(text) | Access::Plan(text), _) => {
                text.clone()
            }
            (_, Some(diff)) => diff.clone(),
            (_, None) => prepared.title.clone(),
        };
        let root = &self.config.context.root;
        self.shared.hub.emit(Event::ApprovalRequested {
            approval: Approval {
                id: approval_id.clone(),
                item_id: item.id.clone(),
                tool: item.tool.clone(),
                title: item.title.clone(),
                detail,
                reason,
                session_scope: session.as_ref().map(|grant| grant.describe(root)),
            },
        });
        let decision = tokio::select! {
            biased;
            () = cancel.cancelled() => return None,
            decision = answer => decision.ok()?,
        };
        let mode = match decision {
            Decision::Allow if plan => Some(Mode::Ask),
            Decision::AllowForSession if plan => Some(Mode::AcceptEdits),
            _ => None,
        };
        if let Some(mode) = mode {
            gate.set_mode(mode);
            // The result of the call says it.
            *self.told.lock().unwrap() = Some(mode);
            self.shared.hub.emit(Event::ModeChanged { mode });
        } else if decision == Decision::AllowForSession
            && let Some(grant) = session
        {
            gate.grant(grant);
        }
        self.shared.hub.emit(Event::ApprovalResolved {
            approval_id,
            decision: decision.clone(),
        });
        Some(match decision {
            Decision::Deny { reason: Some(why) } => Decision::Deny {
                reason: Some(format!("The user declined this call and said: {why}")),
            },
            decision => decision,
        })
    }
}

fn result(call: &Call, text: &str, is_error: bool) -> Block {
    Block::ToolResult {
        tool_use_id: call.id.clone(),
        text: text.into(),
        image: None,
        is_error,
    }
}

struct ToolItem {
    id: String,
    tool: String,
    title: String,
    input: Value,
    diff: Option<String>,
}

impl ToolItem {
    fn at(&self, status: ToolStatus, output: String) -> Item {
        Item {
            id: self.id.clone(),
            kind: ItemKind::ToolCall {
                tool: self.tool.clone(),
                title: self.title.clone(),
                input: self.input.clone(),
                status,
                output,
                diff: self.diff.clone(),
            },
        }
    }
}

/// Turns the parts of a reply into items while they arrive.
#[derive(Default)]
struct Streamed {
    current: Option<(String, ItemKind)>,
}

impl Streamed {
    fn add(&mut self, part: StreamPart, shared: &Shared) {
        let (chunk, reasoning) = match part {
            StreamPart::Text(chunk) => (chunk, false),
            StreamPart::Reasoning(chunk) => (chunk, true),
            StreamPart::ToolCall { name } => {
                self.finish(shared);
                let message = format!("Preparing {name}");
                shared.hub.emit(Event::Activity { message });
                return;
            }
        };
        if chunk.is_empty() {
            return;
        }
        let same = matches!(
            (&self.current, reasoning),
            (Some((_, ItemKind::Reasoning { .. })), true)
                | (Some((_, ItemKind::AgentMessage { .. })), false)
        );
        if !same {
            self.finish(shared);
            let text = String::new();
            let kind = match reasoning {
                true => ItemKind::Reasoning { text },
                false => ItemKind::AgentMessage { text },
            };
            let id = new_id();
            let item = Item {
                id: id.clone(),
                kind: kind.clone(),
            };
            shared.hub.emit(Event::ItemStarted { item });
            self.current = Some((id, kind));
        }
        if let Some((id, ItemKind::Reasoning { text } | ItemKind::AgentMessage { text })) =
            &mut self.current
        {
            text.push_str(&chunk);
            shared.hub.emit(Event::ItemDelta {
                item_id: id.clone(),
                text: chunk,
            });
        }
    }

    fn finish(&mut self, shared: &Shared) {
        if let Some((id, kind)) = self.current.take() {
            let item = Item { id, kind };
            shared.hub.emit(Event::ItemCompleted { item });
        }
    }
}
