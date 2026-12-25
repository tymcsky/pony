//! How the work of an agent in a copy of the project gets into the project.

use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use pony_protocol::{Approval, NoticeLevel, new_id};

use super::*;
use crate::{
    permissions::{Grant, Verdict},
    worktree::{Changes, Merge},
};

/// How often an agent may solve conflicts. After that, somebody has to look.
const MAX_ROUNDS: u32 = 4;

pub struct Copy {
    pub files: Worktree,
    pub sandbox: Option<Arc<Sandbox>>,
    /// Whether the user has already seen all changes, because each one asked.
    approved: AtomicBool,
}

impl Copy {
    /// Whether nothing that runs in the copy can reach anything else. Then changes to its files need
    /// no approval before they are merged, even if commands that run them are allowed.
    pub fn is_closed(&self) -> bool {
        let sandbox = self.sandbox.as_ref();
        sandbox.is_some_and(|sandbox| sandbox.blocks_network())
    }

    /// Gets the copy ready for a task.
    pub async fn update(&self) -> Result<(), String> {
        if self.files.update().await? {
            self.approved.store(!self.is_closed(), Ordering::Relaxed);
        }
        Ok(())
    }

    /// The message for the agent, with the paths of its copy.
    pub fn task(&self, project: &Path, text: &str) -> String {
        let (from, to) = (project.display(), self.files.root.display());
        let text = text.replace(&from.to_string(), &to.to_string());
        format!("{}{text}", prompt::in_copy(project))
    }
}

impl Agents {
    /// The agent's copy of the project, which is made if there is none yet.
    pub(super) async fn copy_for<'a>(&self, agent: &'a Agent) -> Option<&'a Copy> {
        if agent.kind != Kind::Work || !self.copies {
            return None;
        }
        let make = async || {
            let base = self.base();
            let mut cleaned = self.copying.lock().await;
            if !*cleaned {
                *cleaned = true;
                worktree::clean_up(&base.home).await;
            }
            match self.make_copy(&agent.info().id).await {
                Ok(copy) => {
                    agent.info.lock().unwrap().copy = Some(copy.files.root.clone());
                    Some(copy)
                }
                Err(error) => {
                    self.emit(Event::Notice {
                        level: NoticeLevel::Warning,
                        message: format!(
                            "The agent {} gets no copy of the project, so agents that change \
                             files take turns: {error}.",
                            agent.info().name
                        ),
                    });
                    None
                }
            }
        };
        agent.copy.get_or_init(make).await.as_ref()
    }

    async fn make_copy(&self, id: &str) -> Result<Copy, String> {
        let base = self.base();
        let files = Worktree::open(&base.home, &base.root, id).await?;
        let sandbox = match &base.sandbox {
            Some(sandbox) => {
                let (sandbox, root) = (sandbox.clone(), files.root.clone());
                let project = base.root.clone();
                let made = move || sandbox.for_copy(root, project);
                let made = tokio::task::spawn_blocking(made).await;
                Some(Arc::new(made.map_err(|error| error.to_string())??))
            }
            None => None,
        };
        Ok(Copy {
            files,
            sandbox,
            approved: AtomicBool::new(false),
        })
    }

    /// Merges what an agent did into the project. The error is a message for the agent, which has to
    /// solve conflicts first.
    pub(super) async fn bring_back(
        &self,
        agent: &Agent,
        copy: &Copy,
        mut report: Report,
        round: u32,
        stop: &CancellationToken,
    ) -> Result<Report, String> {
        let base = self.base();
        // The parent knows the files by their paths in the project.
        let (from, to) = (copy.files.root.display(), base.root.display());
        report.text = report.text.replace(&from.to_string(), &to.to_string());
        let problem = match report.state {
            AgentState::Done => match self.merge(agent, copy, stop).await {
                Ok(Merged::Done(files)) => {
                    if !files.is_empty() {
                        let files = files.join("\n- ");
                        let note = format!("\n\n[Its changes are now in the project:\n- {files}]");
                        report.text.push_str(&note);
                    }
                    return Ok(report);
                }
                Ok(Merged::Conflicts(files)) if round < MAX_ROUNDS => {
                    return Err(prompt::conflicts(&files));
                }
                Ok(Merged::Conflicts(files)) => {
                    format!(
                        "The project changed in the same places of {}",
                        files.join(", ")
                    )
                }
                Err(problem) => problem,
            },
            // What is only half done must not get into the project.
            _ => "It did not finish".into(),
        };
        if let Ok(Merge::Nothing) = copy.files.merge().await {
            return Ok(report);
        }
        report.state = match report.state {
            AgentState::Done => AgentState::Failed,
            state => state,
        };
        report.text = format!(
            "{}\n\n[Its changes are NOT in the project. {problem}. They are only in its copy, {from}. \
             If you tell it to go on with message_agent, they are merged when it is done.]",
            report.text
        );
        Ok(report)
    }

    async fn merge(
        &self,
        agent: &Agent,
        copy: &Copy,
        stop: &CancellationToken,
    ) -> Result<Merged, String> {
        // The state of the copy that the user has agreed to.
        let mut allowed = None;
        loop {
            let _changing = self.changing.acquire().await;
            let changes = match copy.files.merge().await? {
                Merge::Nothing => return Ok(Merged::Done(Vec::new())),
                Merge::Conflicts(files) => return Ok(Merged::Conflicts(files)),
                Merge::Ready(changes) => changes,
            };
            if allowed.as_ref() != Some(&changes.from_copy) {
                let paths = changes.files.iter();
                let paths: Vec<_> = paths.map(|file| copy.files.in_project(file)).collect();
                match self.base().gate.check_changes(&paths) {
                    Verdict::Allow => {}
                    Verdict::Ask { .. } if copy.approved.load(Ordering::Relaxed) => {}
                    Verdict::Deny { reason } => {
                        return Err(reason.trim_end_matches('.').into());
                    }
                    Verdict::Ask { reason, .. } if self.base().gate.mode() == Mode::Auto => {
                        return Err(format!(
                            "{reason}, which only the person may allow, and auto mode does not ask \
                             them"
                        ));
                    }
                    Verdict::Ask {
                        reason, session, ..
                    } => {
                        // Meanwhile, others can bring back theirs.
                        drop(_changing);
                        self.ask(agent, copy, &changes, reason, session, stop)
                            .await?;
                        allowed = Some(changes.from_copy);
                        continue;
                    }
                }
            }
            copy.files.apply(&changes).await?;
            return Ok(Merged::Done(changes.files));
        }
    }

    /// Asks the user about the changes. The error says why they do not get into the project.
    async fn ask(
        &self,
        agent: &Agent,
        copy: &Copy,
        changes: &Changes,
        reason: String,
        session: Option<Grant>,
        stop: &CancellationToken,
    ) -> Result<(), String> {
        let base = self.base();
        if base.approvals == Approvals::Decline {
            return Err(format!(
                "{reason}, and nobody can approve it, because Pony runs without a user"
            ));
        }
        let name = agent.info().name;
        let count = match changes.files.len() {
            1 => "1 file".into(),
            count => format!("{count} files"),
        };
        let approval = Approval {
            id: new_id(),
            item_id: new_id(),
            tool: "agent".into(),
            title: format!("Merge the changes of {name} to {count} into the project"),
            detail: copy.files.diff(changes).await?,
            reason,
            session_scope: session.as_ref().map(|grant| grant.describe(&base.root)),
            choices: Vec::new(),
            agent: Some(name),
        };
        let approval_id = approval.id.clone();
        let parent = base.parent.upgrade().ok_or("The session is closed")?;
        let answer = parent.ask(approval);
        drop(parent);
        let decision = tokio::select! {
            biased;
            () = stop.cancelled() => None,
            decision = answer => decision.ok(),
        };
        let shown = decision.clone().unwrap_or(Decision::Deny { reason: None });
        self.emit(Event::ApprovalResolved {
            approval_id,
            decision: shown,
        });
        match decision {
            Some(Decision::Allow) => Ok(()),
            Some(Decision::AllowForSession) => {
                if let Some(grant) = session {
                    base.gate.grant(grant);
                }
                Ok(())
            }
            Some(Decision::Deny { reason: Some(why) } | Decision::Answer { text: why }) => {
                Err(format!("The person declined them and said: {why}"))
            }
            Some(Decision::Deny { reason: None }) => Err("The person declined them".into()),
            None => Err("It was stopped".into()),
        }
    }
}

enum Merged {
    /// These files of the project changed.
    Done(Vec<String>),
    Conflicts(Vec<String>),
}
