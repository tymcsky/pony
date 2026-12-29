//! The agent loop. The modules below hold the parts that it is made of.

pub(super) mod answer;
mod before;
pub(super) mod calls;
mod compile;
mod difference;
mod examples;
mod garbled;
mod inside;
mod named;
mod news;
mod proof;
mod request;
mod room;
mod steps;
mod undo;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use pony_protocol::{
    Approval, Decision, Event, FileData, Item, ItemKind, Mode, NoticeLevel, ToolStatus, TurnStatus,
    model::{Block, Message},
    new_id,
};
use pony_providers::Stop;
use pony_tools::{APP_TOOLS, Tool};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use self::{
    calls::result,
    request::{Cause, Failure, Purpose},
};
use super::{
    Approvals, History, Input, Shared, ThreadConfig, Totals,
    advice::Moment,
    asker::Asker,
    compiler::Compiler,
    finish::{Finish, Looks},
    offer::Offers,
    own_turns::OwnTurns,
    pictures,
    steer::{App, Course, REPORT, Steer, nudge},
};
use crate::{
    agents::TOOL_NAMES,
    attachments::{self, Attachment},
    hooks::{HookEvent, Outcome},
    projects::news::News,
    prompt,
};
pub use before::Before;
pub use examples::Examples;
pub use room::Why;
pub use steps::Steps;

/// How often in a row a tool call may be cut off by the output limit.
const MAX_CUT_OFF: u32 = 3;
/// How many replies in a row may ask only for things that nobody is there to approve.
const MAX_DECLINED: u32 = 3;
/// How many calls in one turn may be declined because nobody is there to approve them.
const MAX_DECLINED_CALLS: usize = 12;
/// How often hooks may make the model go on in one turn.
const MAX_HOOK_ROUNDS: u32 = 3;
/// Models with less room than this get less at once, in results and for their own replies.
const SMALL_CONTEXT: u64 = 100_000;

pub struct Worker {
    pub session_id: String,
    pub config: ThreadConfig,
    pub shared: Arc<Shared>,
    pub tools: HashMap<String, Arc<dyn Tool>>,
    pub offers: Arc<Offers>,
    pub messages: Vec<Message>,
    /// Goes in front of the first message.
    pub opening: Option<String>,
    pub history: History,
    /// The mode that the model knows about.
    pub told: Mutex<Option<Mode>>,
    /// Things that happened between turns and that the model has to know.
    pub notes: Vec<String>,
    /// What the model knows about the shared files of the project.
    pub news: News,
    /// How many tokens the conversation had after the last reply. 0 if that is not known.
    pub used: u64,
    /// Whether the model can see pictures. `None` if that is not known.
    pub sees: Option<bool>,
    /// The model whose limit is known.
    pub sized_for: String,
    /// What the user wrote last.
    pub last_input: String,
    pub steer: Steer,
    pub looks: Looks,
    pub compiler: Compiler,
    pub examples: Examples,
    pub before: Before,
    pub steps: Steps,
    /// Whether the advisor has seen the plan for this request.
    pub was_advised: bool,
    pub asker: Arc<Asker>,
    /// What the check of auto mode has said about calls since the user wrote something. The error is why
    /// it refused one.
    pub checked: Mutex<HashMap<String, Result<(), String>>>,
    pub own_turns: OwnTurns,
}

pub struct Call {
    id: String,
    pub name: String,
    pub input: Value,
}

impl Worker {
    pub fn emit(&mut self, event: Event) {
        self.history.follow(&event);
        self.shared.hub.emit(event);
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
        let mut rescued = false;
        let mut started_fresh = false;
        let mut hook_rounds = 0;
        let mut results = Vec::new();
        self.steer.start_turn(self.agents().is_some());
        self.steer.can_report = self.tools.contains_key(REPORT);
        self.steer.lookup.can_search = self.tools.contains_key("web_search");
        self.steer.can_list =
            self.tools.contains_key("update_tasks") && self.config.parent.is_none();
        self.looks.begin_turn();
        // Agents have only their part, so what they did is checked as a whole later.
        let can_open = self.tools.contains_key(APP_TOOLS[0]) && self.config.parent.is_none();
        if self.messages.is_empty() {
            let started = self.hooks(HookEvent::SessionStart, None, json!({}), cancel);
            let started = started.await;
            self.notes.extend(started.output);
        }
        results.extend(self.begin_own_turn());
        loop {
            results.extend(self.take_news());
            if self.shared.model.lock().unwrap().0 != self.sized_for {
                self.find_limit().await;
            }
            if self.is_nearly_full(&results) && !self.drop_old_parts(&results) {
                // The model may have read so much at once that not even a summary has room. The same
                // happens after a change to a smaller model.
                let limit = *self.shared.limit.lock().unwrap();
                let expected = self.expected(&results);
                let is_too_long = limit.is_some_and(|limit| expected > limit - limit / 12);
                // What the user writes now stays word for word, so it comes after the summary.
                if !results.is_empty() {
                    self.push(Message::user(std::mem::take(&mut results)))?;
                }
                let why = if is_too_long { Why::TooLong } else { Why::Long };
                match self.compact(cancel, why).await {
                    Ok(TurnStatus::Interrupted) => return Ok(TurnStatus::Interrupted),
                    Ok(_) => {}
                    // There may still be enough room without it.
                    Err(message) => self.shared.hub.notice(NoticeLevel::Warning, message),
                }
            }
            let (inputs, held_back) = self.take_inputs(cancel).await;
            if held_back && inputs.is_empty() && results.is_empty() {
                return Ok(TurnStatus::Completed);
            }
            for input in &inputs {
                let examples = self.examples_before(&input.text, cancel).await;
                self.notes.extend(examples);
            }
            let agents = self.agents().cloned();
            if let (Some(opening), Some(agents)) = (&mut self.opening, agents) {
                opening.push_str(&prompt::at_once(agents.at_once().await));
            }
            self.add_user_message(std::mem::take(&mut results), inputs)?;
            if let Some(shown) = self.begin_with_tests(cancel).await? {
                results = shown;
                continue;
            }
            if !self.check_limits(requests, cancel).await? {
                return Ok(TurnStatus::Interrupted);
            }
            requests += 1;
            let reply = match self.request(&self.messages, Purpose::Turn, cancel).await {
                Ok(Some(reply)) if reply.stop == Stop::ContextFull => Err(Failure {
                    message: "The conversation is too long for the model. Start a new session \
                              with /clear."
                        .into(),
                    cause: Cause::TooLong,
                }),
                reply => reply,
            };
            let mut reply = match reply {
                Ok(Some(reply)) => reply,
                Ok(None) => return Ok(TurnStatus::Interrupted),
                Err(error) if error.cause == Cause::TooLong && !rescued => {
                    rescued = true;
                    match self.compact(cancel, Why::TooLong).await? {
                        TurnStatus::Interrupted => return Ok(TurnStatus::Interrupted),
                        _ => continue,
                    }
                }
                // Without any work there is nothing to begin again with.
                Err(error)
                    if error.cause == Cause::Circles
                        && !started_fresh
                        && self.messages.len() > 2 =>
                {
                    started_fresh = true;
                    match self.start_fresh(cancel).await? {
                        TurnStatus::Interrupted => return Ok(TurnStatus::Interrupted),
                        _ => continue,
                    }
                }
                // It would refuse the picture each time, and with it the whole conversation.
                Err(error)
                    if error.cause == Cause::Picture
                        && pictures::leave_out(&mut self.messages) > 0 =>
                {
                    self.publish();
                    let message = format!(
                        "The model goes on without the pictures in this conversation, because the \
                         server did not take them. {}",
                        error.message
                    );
                    self.shared.hub.notice(NoticeLevel::Warning, message);
                    continue;
                }
                Err(error) => return Err(error.message),
            };
            // An answer that Pony cut off comes without a count.
            if reply.usage.context() > 0 {
                self.used = reply.usage.context() + reply.usage.output;
            }
            rescued = false;
            let text = reply.message.text();
            if self.steer.is_written_call(&text) {
                nudge::forget_written_call(&mut reply.message);
                self.add_written_call();
            }
            let calls: Vec<Call> = reply
                .message
                .tool_uses()
                .map(|call| self.understand(call))
                .collect();
            match reply.stop {
                Stop::ToolUse if !calls.is_empty() => {
                    self.push(reply.message)?;
                    cut_off = 0;
                    let statuses;
                    self.make_way(&calls);
                    (results, statuses) = self.run_calls(&calls, cancel).await;
                    self.follow(&calls, &mut results, &statuses);
                    self.compile(cancel).await;
                    let examples = self.try_examples(cancel).await;
                    let tests = self.about_failed_tests(cancel).await;
                    self.steer.is_wrong = examples.is_some() && self.examples.are_wrong()
                        || statuses.contains(&ToolStatus::Failed)
                        || self.config.context.mistakes().is_some();
                    let course = self.steer.after_calls();
                    self.notes.extend(examples);
                    self.notes.extend(tests);
                    if let Some(agents) = &self.config.agents
                        && calls.iter().any(|call| TOOL_NAMES.contains(&&*call.name))
                    {
                        self.notes.extend(agents.still_working());
                    }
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
                    if self.steer.take_round_done()
                        && self.has_requests(requests)
                        && self.wants_look_in_between()
                    {
                        requests += 1;
                        match self.look_at_result(true, cancel).await {
                            Finish::Done => {}
                            Finish::Stopped => {
                                self.push(Message::user(results))?;
                                return Ok(TurnStatus::Interrupted);
                            }
                            Finish::Open(note) => self.notes.push(note),
                        }
                    }
                    if self.has_planned(&calls, &statuses) && self.has_requests(requests) {
                        requests += 1;
                        self.take_advice(Moment::Plan, cancel).await;
                    }
                    match course {
                        Course::Fine => {}
                        Course::Note(note) => self.notes.push(note),
                        Course::Stuck if !started_fresh => {
                            started_fresh = true;
                            self.push(Message::user(std::mem::take(&mut results)))?;
                            if self.start_fresh(cancel).await? == TurnStatus::Interrupted {
                                return Ok(TurnStatus::Interrupted);
                            }
                        }
                        Course::Stuck => {
                            self.push(Message::user(results))?;
                            return Err(
                                "Stopped because the model kept repeating calls that brought nothing \
                                 new. Tell it how to go on, or start again with /clear."
                                    .into(),
                            );
                        }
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
                    let cut_off = reply.stop == Stop::MaxTokens;
                    // Providers reject a message without content.
                    if !reply.message.content.is_empty() {
                        self.push(reply.message)?;
                    }
                    // This comes first, because an agent could finish right now.
                    let awaits = self.config.agents.as_ref().is_some_and(|a| a.awaits_any());
                    if awaits && !self.wait_for_news(cancel).await {
                        return Ok(TurnStatus::Interrupted);
                    }
                    if !self.shared.inputs.lock().unwrap().is_empty() || self.has_news() {
                        continue;
                    }
                    // It may be right to wait for its agents, whose answers start a new turn.
                    let waits = !text.trim().is_empty()
                        && self.config.agents.as_ref().is_some_and(|a| a.any_active());
                    let app = match can_open {
                        true => App::of(&self.config.context.root),
                        false => App::None,
                    };
                    // Who gave an agent its task can answer.
                    let is_alone =
                        self.config.approvals == Approvals::Decline && self.config.parent.is_none();
                    if !waits
                        && is_alone
                        && let Some(note) = self.steer.send_on_alone(&text)
                    {
                        let text = format!("<note>\n{note}\n</note>");
                        results = vec![Block::Text { text }];
                        continue;
                    }
                    if !waits && let Some(note) = self.steer.nudge(&text, cut_off, app) {
                        let last_step = self.last_step().unwrap_or_default();
                        let text = format!("<note>\n{note}{last_step}\n</note>");
                        results = vec![Block::Text { text }];
                        continue;
                    }
                    if !waits
                        && !cut_off
                        && let Some(note) = self.unproven(&text, cancel).await
                    {
                        let text = format!("<note>\n{note}\n</note>");
                        results = vec![Block::Text { text }];
                        continue;
                    }
                    if cancel.is_cancelled() {
                        return Ok(TurnStatus::Interrupted);
                    }
                    if !waits
                        && !cut_off
                        && self.has_requests(requests)
                        && self.wants_look(text.trim())
                    {
                        requests += 1;
                        match self.look_at_result(false, cancel).await {
                            Finish::Done => {}
                            Finish::Stopped => return Ok(TurnStatus::Interrupted),
                            Finish::Open(note) => {
                                let text = format!("<note>\n{note}\n</note>");
                                results = vec![Block::Text { text }];
                                continue;
                            }
                        }
                    }
                    if cut_off {
                        let message = "The answer was cut off by the output limit.";
                        self.shared.hub.notice(NoticeLevel::Warning, message);
                    } else if text.trim().is_empty() {
                        let message = "The model stopped without an answer.";
                        self.shared.hub.notice(NoticeLevel::Warning, message);
                    }
                    let ended = self
                        .hooks(HookEvent::TurnEnd, None, json!({}), cancel)
                        .await;
                    let Some(why) = ended.objection.filter(|_| hook_rounds < MAX_HOOK_ROUNDS)
                    else {
                        return Ok(TurnStatus::Completed);
                    };
                    hook_rounds += 1;
                    let message = format!("A hook lets Pony go on: {why}");
                    self.shared.hub.notice(NoticeLevel::Info, message);
                    let text = format!(
                        "<note>\nA hook that the person set up finds that you are not done:\n\
                         {why}\n</note>"
                    );
                    results = vec![Block::Text { text }];
                }
                Stop::Pause => self.push(reply.message)?,
                // These replies are not kept, because they can hold half a tool call.
                Stop::ContextFull => return Err("The conversation is too long.".into()),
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

    /// Lets a model that goes in circles begin again with a summary.
    async fn start_fresh(&mut self, cancel: &CancellationToken) -> Result<TurnStatus, String> {
        let message = "The model went in circles, so it starts again with a summary of its work.";
        self.shared.hub.notice(NoticeLevel::Info, message);
        self.steer.start_fresh();
        self.take_advice(Moment::Stuck, cancel).await;
        let status = self.compact(cancel, Why::Circles).await?;
        // Nothing else follows the summary that could carry the advice.
        if let Some(notes) = self.take_notes() {
            self.push(Message::user(vec![notes]))?;
        }
        Ok(status)
    }

    /// Whether there may be a request for a check, and one more to go on after it.
    fn has_requests(&self, made: u32) -> bool {
        self.config.max_requests.is_none_or(|max| made + 1 < max)
    }

    /// Checks whether another request may be made. A limit for the cost asks the user. Returns
    /// whether the turn goes on, or was stopped while the user was asked.
    async fn check_limits(
        &self,
        requests: u32,
        cancel: &CancellationToken,
    ) -> Result<bool, String> {
        if self.config.max_requests.is_some_and(|max| requests >= max) {
            return Err(format!(
                "Stopped after {requests} model requests, the limit."
            ));
        }
        let limits = &self.config.cost_limits;
        if limits.is_none() {
            return Ok(true);
        }
        // What a sub-agent uses counts for the whole session.
        let parent = self.config.parent.as_ref();
        let parent = parent.and_then(|parent| parent.shared.upgrade());
        let shared = parent.as_ref().unwrap_or(&self.shared);
        let mut raised = tokio::select! {
            () = cancel.cancelled() => return Ok(false),
            raised = shared.raised.lock() => raised,
        };
        let cost = shared.totals.lock().unwrap().cost_usd;
        let Some(reached) = raised.check(limits, &self.config.home, cost) else {
            return Ok(true);
        };
        let stopped = format!("Stopped because {}.", reached.message);
        if self.config.approvals == Approvals::Decline {
            return Err(stopped);
        }
        let mut title = reached.message.clone();
        title[..1].make_ascii_uppercase();
        let title = format!("{title}. Go on, for up to ${:.2} more?", reached.more);
        let approval_id = new_id();
        let answer = shared.ask(Approval {
            id: approval_id.clone(),
            item_id: new_id(),
            tool: "cost_limit".into(),
            detail: title.clone(),
            title,
            reason: "Your settings limit the cost".into(),
            session_scope: None,
            choices: Vec::new(),
            agent: None,
        });
        let decision = tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            decision = answer => decision.ok(),
        };
        shared.emit(Event::ApprovalResolved {
            approval_id,
            decision: decision.clone().unwrap_or(Decision::Deny { reason: None }),
        });
        match decision {
            None => Ok(false),
            Some(Decision::Deny { .. } | Decision::Answer { .. }) => Err(stopped),
            Some(Decision::Allow | Decision::AllowForSession) => {
                raised.raise(&reached);
                Ok(true)
            }
        }
    }

    /// Shows the conversation to the side chat.
    fn publish(&self) {
        let mut messages = self.messages.clone();
        if self.sees == Some(false) {
            pictures::leave_out(&mut messages);
        }
        *self.shared.seen.lock().unwrap() = Arc::new(messages);
    }

    fn push(&mut self, message: Message) -> Result<(), String> {
        let saved = self.shared.hub.save(&message);
        self.messages.push(message);
        self.publish();
        saved.map_err(|error| error.to_string())
    }

    /// Runs the user's hooks for an event, and shows what went wrong.
    async fn hooks(
        &self,
        event: HookEvent,
        tool: Option<&str>,
        mut input: Value,
        cancel: &CancellationToken,
    ) -> Outcome {
        let hooks = &self.config.hooks;
        if !hooks.has(event, tool) {
            return Outcome::default();
        }
        let context = &self.config.context;
        input["event"] = json!(event);
        input["session_id"] = self.session_id.as_str().into();
        input["cwd"] = context.root.display().to_string().into();
        input["mode"] = self.shared.gate.mode().to_string().into();
        if let Some(tool) = tool {
            input["tool"] = tool.into();
        }
        let outcome = hooks.run(event, tool, &input, context, cancel).await;
        for warning in &outcome.warnings {
            let warning = warning.as_str();
            self.shared.hub.notice(NoticeLevel::Warning, warning);
        }
        outcome
    }

    /// Takes what the user wrote, without what a hook holds back. Also returns whether one did.
    async fn take_inputs(&mut self, cancel: &CancellationToken) -> (Vec<Input>, bool) {
        let inputs: Vec<_> = self.shared.inputs.lock().unwrap().drain(..).collect();
        if let Some(agents) = &self.config.agents {
            agents.user_waits(false);
            if !inputs.is_empty() {
                agents.let_go();
            }
        }
        let mut kept = Vec::new();
        let mut held_back = false;
        for input in inputs {
            self.shared.hub.emit(Event::ItemCompleted {
                item: Item {
                    id: new_id(),
                    kind: ItemKind::UserMessage {
                        text: input.text.clone(),
                        images: input.images.len(),
                        files: input.files.iter().map(|file| file.name.clone()).collect(),
                    },
                },
            });
            let prompt = json!({ "prompt": input.text });
            let checked = self.hooks(HookEvent::BeforePrompt, None, prompt, cancel);
            let checked = checked.await;
            self.notes.extend(checked.output);
            match checked.objection {
                None => kept.push(input),
                Some(why) => {
                    held_back = true;
                    let message = format!("A hook held this message back: {why}");
                    self.shared.hub.notice(NoticeLevel::Error, message);
                }
            }
        }
        (kept, held_back)
    }

    /// Puts what the user attached into the project, and says so if that fails.
    fn save_attachments(&mut self, files: &[FileData]) -> Vec<Attachment> {
        let mut saved = Vec::new();
        for file in files {
            let context = &self.config.context;
            match attachments::save(&context.root, file, context.result_limit(usize::MAX)) {
                Ok(attachment) => saved.push(attachment),
                Err(why) => {
                    let message = format!("{} could not be attached: {why}.", file.name);
                    self.notes.push(message.clone());
                    self.shared.hub.notice(NoticeLevel::Error, message);
                }
            }
        }
        saved
    }

    /// Sends tool results together with everything the user wrote meanwhile.
    fn add_user_message(
        &mut self,
        mut blocks: Vec<Block>,
        inputs: Vec<Input>,
    ) -> Result<(), String> {
        let mut attached = Vec::new();
        for input in &inputs {
            attached.push(self.save_attachments(&input.files));
        }
        for (input, files) in inputs.iter().zip(&attached) {
            // A summary keeps this, so the model still finds the files afterwards.
            let asked = attachments::mention(&input.text, files);
            let named = pony_tools::named_files(&self.config.context.root, &input.text);
            if !input.text.trim().is_empty() {
                let note = self.steer.lookup.with_message();
                self.notes.extend(note.map(String::from));
                self.notes.extend(self.about_named_files(&named));
            }
            if self.steer.asked(&asked) {
                let turn_id = &self.history.turn_id;
                self.looks.begin_request(self.messages.len(), turn_id);
                self.compiler = Compiler::default();
                self.examples.begin_request(&asked);
                self.before = Before::default();
                self.was_advised = false;
                self.notes.extend(self.steer.old_tasks());
                if self.agents().is_some_and(|agents| agents.all_done()) {
                    self.notes.push(prompt::AGENTS_ARE_FREE.into());
                }
            }
            self.steer.not_there.extend(named.missing);
            self.last_input = asked;
            self.checked.lock().unwrap().clear();
            self.own_turns.allow();
        }
        if let Some(project) = &self.config.project {
            let meant = inputs
                .iter()
                .flat_map(|input| project.mentions(&input.text));
            self.notes.extend(meant);
            let tools = self.config.context.tools.as_deref();
            let opening = self.opening.is_some();
            let news = self.news.take(project, tools, opening, &self.messages);
            self.notes.extend(news);
        }
        if !blocks.is_empty() || !inputs.is_empty() {
            blocks.extend(self.take_notes());
        }
        if self.sees == Some(false) && inputs.iter().any(|input| !input.images.is_empty()) {
            let message = "This model cannot see pictures, so it only hears that there was one.";
            self.shared.hub.notice(NoticeLevel::Warning, message);
        }
        let mut is_first = true;
        for (input, files) in inputs.into_iter().zip(attached) {
            if let Some(text) = self.opening.take() {
                blocks.push(Block::Text { text });
            }
            // Behind all of that, small models take the message for one more part of it.
            let is_below_text = is_first && matches!(blocks.last(), Some(Block::Text { .. }));
            if is_below_text && !input.text.is_empty() && self.config.parent.is_none() {
                let text = prompt::MESSAGE_FOLLOWS.into();
                blocks.push(Block::Text { text });
            }
            is_first = false;
            blocks.extend(files.iter().map(|file| Block::Text {
                text: file.for_model(),
            }));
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
}
