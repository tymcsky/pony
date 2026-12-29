//! Runs the tool calls of a reply, after the permission check.

use futures_util::future::join_all;
use pony_protocol::{
    Approval, Decision, Event, Item, ItemKind, Mode, ToolStatus,
    model::{Block, ToolUse},
    new_id,
};
use pony_tools::{Access, Prepared, Running, ToolOutput, clip, escapes, names};
use serde_json::{Value, json};
use tokio::sync::{mpsc::unbounded_channel, oneshot};
use tokio_util::sync::CancellationToken;

use super::{Call, Worker, inside};
use crate::{
    hooks::HookEvent,
    permissions::Verdict,
    prompt,
    thread::{
        Approvals,
        auto::Checked,
        steer::{Course, Done, changed_code},
    },
};

const MIN_RESULT_BYTES: usize = 4_000;

impl Worker {
    /// Reads a call, also if the model used the names that another agent has for the same thing.
    pub(super) fn understand(&self, call: ToolUse<'_>) -> Call {
        let exists = |name: &str| self.tools.contains_key(name);
        let name = match exists(call.name) {
            true => call.name,
            false => names::tool(call.name, exists).unwrap_or(call.name),
        };
        let mut input = call.input.clone();
        names::fields(name, &mut input);
        escapes::restore(name, &mut input);
        Call {
            id: call.id.into(),
            name: name.into(),
            input,
        }
    }

    /// Runs the calls of one reply. Neighbouring calls that only read run at the same time.
    pub(super) async fn run_calls(
        &self,
        calls: &[Call],
        cancel: &CancellationToken,
    ) -> (Vec<Block>, Vec<ToolStatus>) {
        let reads = |call: &Call| {
            let tool = self.tools.get(&call.name);
            tool.is_some_and(|tool| tool.is_read_only())
        };
        // One result can take an eighth of a small model's room, and all of them together a third.
        // Tools that return long text in parts then say how to get the next one.
        let limit = *self.shared.limit.lock().unwrap();
        let max = limit.map_or(usize::MAX, |limit| {
            let limit = usize::try_from(limit).unwrap_or(usize::MAX);
            let each = (limit / 8 * 3).min(limit / calls.len().max(1));
            each.max(MIN_RESULT_BYTES)
        });
        self.config.context.limit_results(max);
        let mut results = Vec::with_capacity(calls.len());
        for group in calls.chunk_by(|a, b| reads(a) && reads(b)) {
            let running = group.iter().map(|call| self.run_call(call, cancel));
            results.extend(join_all(running).await);
        }
        results.into_iter().unzip()
    }

    /// Follows the calls of one reply, and says how the model goes on.
    pub(super) fn steer(
        &mut self,
        calls: &[Call],
        results: &mut [Block],
        statuses: &[ToolStatus],
    ) -> Course {
        self.follow(calls, results, statuses);
        self.steer.after_calls()
    }

    /// Follows the calls of one reply, and shortens results that the model already has.
    pub(super) fn follow(
        &mut self,
        calls: &[Call],
        results: &mut [Block],
        statuses: &[ToolStatus],
    ) {
        for ((call, block), status) in calls.iter().zip(results).zip(statuses) {
            let Block::ToolResult { text, image, .. } = block else {
                continue;
            };
            let failed = match status {
                ToolStatus::Succeeded => false,
                ToolStatus::Failed => true,
                _ => {
                    self.steer.circles.follow_other();
                    continue;
                }
            };
            if !failed {
                self.steer.follow(&call.name, &call.input);
            }
            // This needs the whole result, so it comes before the result is replaced.
            let done = Done {
                name: &call.name,
                input: &call.input,
                text,
                image: image.as_ref(),
                failed,
            };
            self.steer.circles.follow(&done);
            self.steer.lookup.follow(&done);
            self.steer.checks.follow(&done);
            self.steer.tests_run.follow(&done);
            self.before.follow(&done);
            self.steps.follow(&done);
            if let Some(file) = changed_code(&done) {
                self.compiler.changed(file);
                self.examples.code_changed();
            } else if failed && pony_tools::CHANGING_FILES.contains(&&*call.name) {
                self.examples.change_failed();
            }
            if image.is_none() {
                self.steer
                    .check_result(&call.name, &call.input, text, failed);
            }
        }
    }

    /// Where the model can write without a permission, if that is what was refused.
    fn own_place(&self, access: &Access) -> String {
        match (access, &self.config.context.sandbox) {
            (Access::Write(_), Some(sandbox)) => format!(
                " A file of your own, such as a script for a try, can go to {}, which needs no permission.",
                sandbox.temp().display()
            ),
            _ => String::new(),
        }
    }

    async fn run_call(&self, call: &Call, cancel: &CancellationToken) -> (Block, ToolStatus) {
        let mut item = ToolItem {
            id: new_id(),
            tool: call.name.clone(),
            // It counts until the tool says what this call does, or if it never can.
            title: in_words(&call.name),
            input: call.input.clone(),
            diff: None,
        };
        let (status, mut output) = self.allow_and_run(call, &mut item, cancel).await;
        // A small model could not even take one long file. This is about a quarter of its room.
        if let Some(limit) = *self.shared.limit.lock().unwrap() {
            let max = usize::try_from(limit / 4 * 3).unwrap_or(usize::MAX);
            output.text = clip(&output.text, max.max(2_000));
        }
        // Such a server rejects the whole conversation if there is a picture in it.
        if self.sees == Some(false) && output.image.take().is_some() {
            output
                .text
                .push_str("\n[There is a picture, but you cannot see pictures.]");
        }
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
            let mut names: Vec<_> = self.tools.keys().map(String::as_str).collect();
            names.sort_unstable();
            let names = names.join(", ");
            let text = format!(
                "There is no tool named {}. The tools are: {names}.",
                call.name
            );
            return (ToolStatus::Failed, ToolOutput::error(text));
        };
        let mut prepared = match tool.prepare(call.input.clone(), &self.config.context) {
            Ok(prepared) => prepared,
            Err(message) => return (ToolStatus::Failed, ToolOutput::error(message)),
        };
        item.title.clone_from(&prepared.title);
        item.diff.clone_from(&prepared.diff);
        let name = Some(call.name.as_str());
        let input = json!({ "title": prepared.title, "input": call.input });
        let checked = self.hooks(HookEvent::BeforeTool, name, input.clone(), cancel);
        if let Some(why) = checked.await.objection {
            let text = format!("A hook that the person set up prevents this call: {why}");
            return (ToolStatus::Denied, ToolOutput::error(text));
        }
        let mut ran_inside = false;
        match self.permission(item, &prepared, cancel).await {
            Some(Decision::Allow | Decision::AllowForSession) => {}
            Some(Decision::Deny { reason }) => {
                let Some(inside) = self.inside_instead(call, &prepared) else {
                    let text = reason.unwrap_or_else(|| "The user declined this call.".into());
                    return (ToolStatus::Denied, ToolOutput::error(text));
                };
                item.title.clone_from(&inside.title);
                prepared = inside;
                ran_inside = true;
            }
            Some(Decision::Answer { text }) => {
                let text = format!("The person answered: {text}");
                return match matches!(prepared.access, Access::Question { .. }) {
                    true => (ToolStatus::Succeeded, ToolOutput::ok(text)),
                    false => (ToolStatus::Denied, ToolOutput::error(text)),
                };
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
        let mut output = loop {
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
        if ran_inside {
            output.text.push_str(inside::RAN_INSIDE);
        }
        let mut input = input;
        input["output"] = output.text.as_str().into();
        input["is_error"] = output.is_error.into();
        let checked = self.hooks(HookEvent::AfterTool, name, input, cancel).await;
        if let Some(why) = checked.objection {
            let note = format!("\n\n[A hook that the person set up says: {why}]");
            output.text.push_str(&note);
        }
        (status, output)
    }

    /// Asks the gate, and the user if the gate says so and it is not auto mode. `None` means that the
    /// turn was stopped.
    async fn permission(
        &self,
        item: &ToolItem,
        prepared: &Prepared,
        cancel: &CancellationToken,
    ) -> Option<Decision> {
        let gate = &self.shared.gate;
        let (reason, session, person) = match gate.check(&prepared.access) {
            Verdict::Allow => return Some(Decision::Allow),
            Verdict::Deny { reason } => {
                return Some(Decision::Deny {
                    reason: Some(reason),
                });
            }
            Verdict::Ask {
                reason,
                session,
                person,
            } => (reason, session, person),
        };
        if !person
            && let Access::Shell(script) = &prepared.access
            && gate.only_deletes(script, &self.config.context.own_files())
        {
            return Some(Decision::Allow);
        }
        let plan = matches!(prepared.access, Access::Plan(_));
        let question = matches!(prepared.access, Access::Question { .. });
        let mut reason = reason;
        if gate.mode() == Mode::Auto && !plan && !question {
            let checked = match person {
                true => Checked::Refused(format!("{reason}, which only the person may allow")),
                false => self.check_call(prepared, &item.input, cancel).await,
            };
            match checked {
                Checked::Fine => return Some(Decision::Allow),
                Checked::Stopped => return None,
                Checked::Refused(why) if gate.mode() == Mode::Auto => {
                    return Some(Decision::Deny {
                        reason: Some(prompt::refused(&why) + &self.own_place(&prepared.access)),
                    });
                }
                // The person chose another mode in the meantime.
                Checked::Refused(why) => reason = why,
            }
        }
        if self.config.approvals == Approvals::Decline && plan {
            let reason = "Nobody is there to approve the plan. Give it as your answer instead.";
            return Some(Decision::Deny {
                reason: Some(reason.into()),
            });
        }
        if self.config.approvals == Approvals::Decline && question {
            return Some(Decision::Deny {
                reason: Some(self.steer.answer_for_nobody()),
            });
        }
        if self.config.approvals == Approvals::Decline {
            return Some(Decision::Deny {
                reason: Some(format!(
                    "{reason}, and nobody can approve it, because Pony runs without a user. \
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
        let detail = detail(prepared, &item.input);
        let choices = match &prepared.access {
            Access::Question { choices, .. } => choices.iter().map(|c| c.0.clone()).collect(),
            _ => Vec::new(),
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
                choices,
                agent: None,
            },
        });
        let input = json!({ "title": item.title, "input": item.input });
        let tell = self.hooks(HookEvent::NeedsApproval, Some(&item.tool), input, cancel);
        // The hook must not delay the answer.
        let told = async {
            tell.await;
            std::future::pending::<()>().await;
        };
        let decision = tokio::select! {
            biased;
            () = cancel.cancelled() => return None,
            decision = answer => decision.ok()?,
            () = told => return None,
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

/// What a call does in full, for whoever decides about it.
pub fn detail(prepared: &Prepared, input: &Value) -> String {
    match (&prepared.access, &prepared.diff) {
        (Access::Shell(text) | Access::Unsandboxed(text) | Access::Plan(text), _) => text.clone(),
        (Access::Question { question, choices }, _) => {
            let mut text = question.clone();
            for (index, (label, explanation)) in choices.iter().enumerate() {
                text.push_str(&format!("\n{}. {label}", index + 1));
                if !explanation.is_empty() {
                    text.push_str(&format!(": {explanation}"));
                }
            }
            text
        }
        (Access::Mcp { .. }, _) => {
            let input = serde_json::to_string_pretty(input).unwrap_or_default();
            format!("{}\n{input}", prepared.title)
        }
        (_, Some(diff)) => diff.clone(),
        (_, None) => prepared.title.clone(),
    }
}

pub(super) fn result(call: &Call, text: &str, is_error: bool) -> Block {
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

/// The name of a tool as a title, such as "Background output".
fn in_words(tool: &str) -> String {
    let words: Vec<_> = tool.split('_').filter(|word| !word.is_empty()).collect();
    let mut letters = words.join(" ");
    if let Some(first) = letters.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    letters
}
