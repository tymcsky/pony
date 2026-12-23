//! Looks at the pull request from time to time, and does what the user has asked for.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use pony_protocol::{
    Event, EventEnvelope, ItemKind, TurnStatus,
    daemon::{CheckState, PullState, PullStatus},
    from_github,
};
use tokio::{
    sync::{
        mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
        oneshot, watch,
    },
    time::{Instant, sleep_until},
};

use crate::{
    github::{Comment, GitHub, Repository, Snapshot},
    local::Local,
    log,
};

const FIX: &str = include_str!("../prompts/fix.md");
const CONFLICTS: &str = include_str!("../prompts/conflicts.md");

/// How often the agent may try before the checks have passed once.
const MAX_TRIES: u32 = 3;
/// How many failed merges in a row end it.
const MAX_REFUSALS: u32 = 3;
/// How much text from GitHub a message has. Models with little room have to take it too.
const MAX_TEXT: usize = 16_000;
const MAX_FAILURES: usize = 4;
const MAX_TITLE: usize = 72;

struct Pace {
    /// Between two looks while checks run or something else is about to change.
    soon: Duration,
    /// Between two looks while Pony only waits for people.
    later: Duration,
    /// New checks take a moment to appear. Before that, everything would look ready.
    settle: Duration,
    /// How long GitHub needs to notice a push.
    moment: Duration,
}

const PACE: Pace = Pace {
    soon: Duration::from_secs(30),
    later: Duration::from_secs(90),
    settle: Duration::from_secs(45),
    moment: Duration::from_secs(5),
};

/// The conversation that belongs to the pull request.
pub trait Session: Send + Sync + 'static {
    /// Whether neither the session nor one of its agents works.
    fn is_idle(&self) -> bool;
    /// Whether the agent may change files at all.
    fn can_edit(&self) -> bool;
    /// All events from now on. `None` once the session is closed.
    fn events(&self) -> Option<UnboundedReceiver<EventEnvelope>>;
    fn send(&self, message: String);
}

/// Something that Pony did, or that ended what it did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct News {
    pub text: String,
    /// Whether the user probably has to do something now.
    pub is_problem: bool,
}

type Answer = oneshot::Sender<Result<Option<PullStatus>, String>>;

enum Ask {
    Look(Option<Answer>),
    Follow {
        fix: Option<bool>,
        merge: Option<bool>,
        answer: Answer,
    },
}

/// Follows the pull request of one session. Dropping it stops that.
pub struct Pulls {
    asks: UnboundedSender<Ask>,
    now: watch::Receiver<Option<PullStatus>>,
}

impl Pulls {
    /// `tell` is called after each change of the status. It must be called inside a Tokio runtime.
    pub fn new(
        folder: &Path,
        session: Arc<dyn Session>,
        tell: impl Fn(Option<News>) + Send + Sync + 'static,
    ) -> Self {
        Self::with(folder, session, tell, PACE, "gh".into())
    }

    fn with(
        folder: &Path,
        session: Arc<dyn Session>,
        tell: impl Fn(Option<News>) + Send + Sync + 'static,
        pace: Pace,
        program: PathBuf,
    ) -> Self {
        let (asks, receiver) = unbounded_channel();
        let (sender, now) = watch::channel(None);
        let worker = Worker {
            local: Local {
                folder: folder.into(),
            },
            github: GitHub {
                folder: folder.into(),
                program,
            },
            session,
            tell: Box::new(tell),
            now: sender,
            pace,
            repository: None,
            status: PullStatus::default(),
            snapshot: None,
            followed: None,
            did: None,
            waits: None,
            seen: None,
            tries: 0,
            refusals: 0,
            head_since: (String::new(), Instant::now()),
            fixing: None,
        };
        tokio::spawn(worker.run(receiver));
        Pulls { asks, now }
    }

    /// What was found last. `None` if the project is not on GitHub.
    pub fn status(&self) -> Option<PullStatus> {
        self.now.borrow().clone()
    }

    /// Whether Pony does something about the pull request by itself.
    pub fn is_active(&self) -> bool {
        let now = self.now.borrow();
        now.as_ref()
            .is_some_and(|now| now.fix || now.merge || now.fixing)
    }

    /// Looks again without waiting for the result.
    pub fn look_soon(&self) {
        let _ = self.asks.send(Ask::Look(None));
    }

    pub async fn look(&self) -> Result<Option<PullStatus>, String> {
        self.ask(|answer| Ask::Look(Some(answer))).await
    }

    /// Turns the fixes and the merge on or off. `None` leaves one as it is.
    pub async fn follow(
        &self,
        fix: Option<bool>,
        merge: Option<bool>,
    ) -> Result<Option<PullStatus>, String> {
        self.ask(|answer| Ask::Follow { fix, merge, answer }).await
    }

    async fn ask(&self, ask: impl FnOnce(Answer) -> Ask) -> Result<Option<PullStatus>, String> {
        let (sender, answer) = oneshot::channel();
        let _ = self.asks.send(ask(sender));
        let ended = |_| "This session was just closed.".to_owned();
        answer.await.map_err(ended)?
    }
}

/// A fix that the agent works on.
struct Fixing {
    events: UnboundedReceiver<EventEnvelope>,
    /// The message that started it.
    message: String,
    /// Whether the agent has received it.
    received: bool,
    /// Whether the user wrote something else meanwhile. Then the changes can be about anything.
    mixed: bool,
    /// The last thing that the agent said.
    answer: String,
    branch: String,
    head: String,
    /// Whether the turn ended with an error.
    broken: bool,
    /// The files with conflicts, if a merge is under way.
    conflicts: Option<Vec<String>>,
}

struct Worker {
    local: Local,
    github: GitHub,
    session: Arc<dyn Session>,
    tell: Box<dyn Fn(Option<News>) + Send + Sync>,
    now: watch::Sender<Option<PullStatus>>,
    pace: Pace,
    /// With the name that the remote has here, which can be an old one.
    repository: Option<(String, Repository)>,
    status: PullStatus,
    snapshot: Option<Snapshot>,
    /// The number of the pull request that `fix` and `merge` are for.
    followed: Option<u64>,
    /// What was done last, and what stands in the way of the next thing.
    did: Option<String>,
    waits: Option<String>,
    /// The comments that the agent has dealt with, or that are older than the fixes.
    seen: Option<HashSet<String>>,
    tries: u32,
    refusals: u32,
    /// The latest commit on GitHub, and since when it is known here.
    head_since: (String, Instant),
    fixing: Option<Fixing>,
}

impl Worker {
    async fn run(mut self, mut asks: UnboundedReceiver<Ask>) {
        let mut next: Option<Instant> = None;
        loop {
            let look = async {
                match next {
                    Some(at) => sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                ask = asks.recv() => match ask {
                    None => return,
                    Some(Ask::Look(answer)) => {
                        self.look().await;
                        if let Some(answer) = answer {
                            let _ = answer.send(Ok(self.now.borrow().clone()));
                        }
                    }
                    Some(Ask::Follow { fix, merge, answer }) => {
                        let result = self.follow(fix, merge).await;
                        let _ = answer.send(result.map(|()| self.now.borrow().clone()));
                    }
                },
                event = next_event(&mut self.fixing) => {
                    let Some(done) = self.event(event) else { continue };
                    self.finish(done).await;
                    // GitHub needs a moment to notice what was pushed.
                    next = Some(Instant::now() + self.pace.moment);
                    continue;
                }
                () = look => self.look().await,
            }
            next = self.pause().map(|pause| Instant::now() + pause);
        }
    }

    fn pause(&self) -> Option<Duration> {
        let state = self.status.pull.as_ref().map(|pull| pull.state);
        let is_active = self.status.fix || self.status.merge;
        match state {
            _ if self.fixing.is_some() => None,
            Some(PullState::Merged | PullState::Closed) => None,
            Some(PullState::Checking | PullState::Unknown) => Some(self.pace.soon),
            // The settling time has to pass, and a busy session has to become idle.
            Some(PullState::Ready) if self.status.merge => Some(self.pace.soon),
            _ if is_active && self.waits.is_some() => Some(self.pace.soon),
            _ if is_active => Some(self.pace.later),
            _ => None,
        }
    }

    fn publish(&mut self, news: Option<News>) {
        self.status.note = self.waits.clone().or_else(|| self.did.clone());
        self.status.fixing = self.fixing.is_some();
        let status = Some(self.status.clone());
        let is_new = self.now.send_if_modified(|now| {
            let is_new = *now != status;
            *now = status;
            is_new
        });
        if is_new || news.is_some() {
            (self.tell)(news);
        }
    }

    fn news(&mut self, text: String, is_problem: bool) {
        self.did = Some(text.clone());
        self.waits = None;
        self.publish(Some(News { text, is_problem }));
    }

    /// Ends both the fixes and the merge.
    fn stop(&mut self, text: String, is_problem: bool) {
        self.status.fix = false;
        self.status.merge = false;
        self.followed = None;
        self.news(text, is_problem);
    }

    async fn follow(&mut self, fix: Option<bool>, merge: Option<bool>) -> Result<(), String> {
        let wants = fix == Some(true) || merge == Some(true);
        if wants {
            self.read().await;
            if let Some(problem) = &self.status.problem {
                return Err(problem.clone());
            }
            let pull = self.status.pull.as_ref();
            let pull = pull.filter(|pull| !has_ended(pull.state));
            let pull = pull.ok_or("This branch has no open pull request.")?;
            self.followed = Some(pull.number);
        }
        if let Some(fix) = fix {
            if fix && !self.status.fix {
                self.seen = None;
                self.tries = 0;
            }
            self.status.fix = fix;
        }
        if let Some(merge) = merge {
            self.status.merge = merge;
            self.refusals = 0;
        }
        self.did = None;
        self.waits = None;
        if self.now.borrow().is_some() || wants {
            self.publish(None);
        }
        if wants {
            self.act().await;
            self.publish(None);
        }
        Ok(())
    }

    async fn look(&mut self) {
        if !self.read().await {
            if self.now.send_replace(None).is_some() {
                (self.tell)(None);
            }
            return;
        }
        let state = self.status.pull.as_ref().map(|pull| pull.state);
        let number = self.status.pull.as_ref().map(|pull| pull.number);
        if self.status.problem.is_none()
            && let Some(followed) = self.followed
            && self.fixing.is_none()
        {
            match state {
                Some(PullState::Merged) if number == self.followed => {
                    self.stop(format!("Pull request #{followed} was merged."), false);
                }
                Some(PullState::Closed) if number == self.followed => {
                    self.stop(format!("Pull request #{followed} was closed."), false);
                }
                _ if number != self.followed => self.stop(
                    format!(
                        "Pony no longer follows pull request #{followed}, because it is not the \
                         one of this branch any more."
                    ),
                    true,
                ),
                _ => self.act().await,
            }
        }
        self.publish(None);
    }

    /// Finds out how things are. Returns whether the project is on GitHub.
    async fn read(&mut self) -> bool {
        self.waits = None;
        let Some(branch) = self.local.branch().await else {
            return self.followed.is_some();
        };
        let Some((remote, name)) = self.local.remote(&branch).await else {
            return false;
        };
        match self.find(&branch, remote, name).await {
            Ok(()) => self.status.problem = None,
            // The last state stays visible, but nothing is done while it may be wrong.
            Err(problem) => self.status.problem = Some(problem),
        }
        true
    }

    async fn find(&mut self, branch: &str, remote: String, name: String) -> Result<(), String> {
        let known = self.repository.take();
        let known = known.filter(|(known, found)| *known == name && found.remote == remote);
        let repository = match known {
            Some((_, repository)) => repository,
            None => self.github.repository(remote, &name).await?,
        };
        self.status.on_main = branch == repository.main;
        let found = match self.status.on_main {
            true => Ok(None),
            false => {
                let head = self.local.head().await.unwrap_or_default();
                self.github.find(&repository, branch, &head).await
            }
        };
        self.repository = Some((name, repository));
        self.snapshot = found?;
        self.status.pull = self.snapshot.as_ref().map(|found| found.pull.clone());
        if let Some(Snapshot { head, .. }) = &self.snapshot
            && *head != self.head_since.0
        {
            self.head_since = (head.clone(), Instant::now());
        }
        Ok(())
    }

    /// Does the next thing about an open pull request, if there is one.
    async fn act(&mut self) {
        let Some(snapshot) = self.snapshot.clone() else {
            return;
        };
        if self.fixing.is_some() || !(self.status.fix || self.status.merge) {
            return;
        }
        if let Err(problem) = self.next_step(&snapshot).await {
            // What GitHub cannot say now, it may say later.
            self.waits = Some(problem);
        }
    }

    async fn next_step(&mut self, snapshot: &Snapshot) -> Result<(), String> {
        let state = snapshot.pull.state;
        if self.status.fix {
            let checks = &snapshot.pull.checks;
            let passed = checks.iter().all(|c| c.state == CheckState::Passed);
            if state == PullState::Ready || (passed && !checks.is_empty()) {
                self.tries = 0;
            }
            let comments = self.new_comments(snapshot).await?;
            // One fix for all failures is better than one for each.
            let runs = checks.iter().any(|c| c.state == CheckState::Waiting);
            let failed = !runs && !snapshot.failed.is_empty();
            let outdated = matches!(state, PullState::Conflicts | PullState::Behind);
            if failed || outdated || !comments.is_empty() {
                if !self.can_start(snapshot).await? {
                    return Ok(());
                }
                if self.tries >= MAX_TRIES {
                    self.stop(
                        format!(
                            "Pony stopped fixing pull request #{} after {MAX_TRIES} tries, because \
                             it still is not in order.",
                            snapshot.pull.number
                        ),
                        true,
                    );
                    return Ok(());
                }
                self.tries += 1;
                return match outdated {
                    true => self.update(snapshot).await,
                    false => self.fix(snapshot, comments, failed).await,
                };
            }
        }
        if self.status.merge && state == PullState::Ready {
            self.merge(snapshot).await?;
        }
        Ok(())
    }

    /// Whether the files here are the ones of the pull request, and nobody works on them.
    async fn can_start(&mut self, snapshot: &Snapshot) -> Result<bool, String> {
        if !self.session.is_idle() {
            self.waits = Some("Pony waits until the current work is done.".into());
            return Ok(false);
        }
        if !self.session.can_edit() {
            self.waits = Some("Plan mode allows no changes, so Pony cannot fix anything.".into());
            return Ok(false);
        }
        self.check_same(snapshot).await?;
        if !self.local.is_clean().await? {
            let wait = "Changes here are not committed yet. Pony only starts a fix without them.";
            self.waits = Some(wait.into());
            return Ok(false);
        }
        Ok(true)
    }

    async fn check_same(&self, snapshot: &Snapshot) -> Result<(), String> {
        if self.local.head().await.as_ref() == Some(&snapshot.head) {
            return Ok(());
        }
        Err(match self.local.contains(&snapshot.head).await {
            true => "Commits here are not pushed yet, so the pull request is not up to date.",
            false => "The pull request has commits that are missing here. Pull them first.",
        }
        .into())
    }

    async fn new_comments(&mut self, snapshot: &Snapshot) -> Result<Vec<Comment>, String> {
        let comments = self.github.comments(snapshot).await?;
        // Older ones were probably answered by a later commit.
        let seen = self.seen.get_or_insert_with(|| {
            let old = comments.iter().filter(|comment| !comment.is_current);
            old.map(|comment| comment.id.clone()).collect()
        });
        let new = comments
            .into_iter()
            .filter(|comment| !seen.contains(&comment.id));
        Ok(new.collect())
    }

    async fn fix(
        &mut self,
        snapshot: &Snapshot,
        comments: Vec<Comment>,
        failed: bool,
    ) -> Result<(), String> {
        let mut parts = Vec::new();
        for comment in &comments {
            let place = comment.place.as_deref().unwrap_or("the pull request");
            parts.push(format!(
                "{} wrote about {place}:\n{}",
                comment.author, comment.text
            ));
        }
        let failures = if failed { &snapshot.failed[..] } else { &[] };
        for failure in failures.iter().take(MAX_FAILURES) {
            let mut part = format!("The check {:?} failed.", failure.name);
            if !failure.summary.is_empty() {
                part = format!("{part}\n{}", failure.summary);
            }
            if let Some(job) = failure.job {
                // Without the log, the agent can still run the check here.
                match self.github.log(snapshot, job).await {
                    Ok(log) => part = format!("{part}\n{}", log::failure(&log)),
                    Err(error) => part = format!("{part}\nIts log could not be read. {error}"),
                }
            }
            parts.push(part);
        }
        if failures.len() > MAX_FAILURES {
            let more = failures.len() - MAX_FAILURES;
            parts.push(format!("{more} more checks failed."));
        }
        let room = MAX_TEXT / parts.len().max(1);
        let parts: Vec<_> = parts.iter().map(|part| shorten(part, room)).collect();
        let about = parts.join("\n\n");
        self.start(snapshot, FIX, &about, None)?;
        if let Some(seen) = &mut self.seen {
            seen.extend(comments.into_iter().map(|comment| comment.id));
        }
        Ok(())
    }

    fn start(
        &mut self,
        snapshot: &Snapshot,
        prompt: &str,
        about: &str,
        conflicts: Option<Vec<String>>,
    ) -> Result<(), String> {
        let pull = &snapshot.pull;
        let title = format!("Pull request #{}: {}", pull.number, pull.title);
        let message = format!(
            "{}\n\n{}",
            prompt.trim(),
            from_github(&format!("{title}\n\n{about}"))
        );
        let events = self.session.events().ok_or("This session was closed.")?;
        self.session.send(message.clone());
        self.fixing = Some(Fixing {
            events,
            message,
            received: false,
            mixed: false,
            broken: false,
            answer: String::new(),
            branch: self.branch(),
            head: snapshot.head.clone(),
            conflicts,
        });
        self.did = None;
        self.waits = None;
        self.publish(None);
        Ok(())
    }

    /// The branch that the snapshot is of. Its pull request was found by this name.
    fn branch(&self) -> String {
        self.snapshot
            .as_ref()
            .map(|snapshot| snapshot.branch.clone())
            .unwrap_or_default()
    }

    /// Brings the latest state of the other branch in. The agent only works if there are conflicts.
    async fn update(&mut self, snapshot: &Snapshot) -> Result<(), String> {
        let Some((_, repository)) = &self.repository else {
            return Ok(());
        };
        let from = match repository.name == snapshot.target {
            true => repository.remote.clone(),
            false => format!("https://github.com/{}.git", snapshot.target),
        };
        let remote = repository.remote.clone();
        let base = &snapshot.pull.base;
        let files = match self.local.merge(&from, base).await {
            Ok(files) => files,
            Err(error) => {
                self.leave_merge().await;
                self.stop(format!("Pony could not bring in {base}. {error}"), true);
                return Ok(());
            }
        };
        if !files.is_empty() {
            let about = format!(
                "It goes into {base}. Files with conflicts:\n{}",
                files.join("\n")
            );
            return self.start(snapshot, CONFLICTS, &about, Some(files));
        }
        if !self.local.is_merging().await {
            self.waits = Some("GitHub has not noticed the latest commits yet.".into());
            return Ok(());
        }
        let message = format!("Merge {base} into {}", snapshot.branch);
        let result = async {
            self.local.commit_all(&message).await?;
            self.local.push(&remote, &snapshot.branch).await
        };
        match result.await {
            Ok(()) => {
                let news = format!("Pony brought {base} into the branch and pushed that.");
                self.news(news, false);
            }
            Err(error) => {
                self.leave_merge().await;
                self.stop(format!("Pony could not bring in {base}. {error}"), true);
            }
        }
        Ok(())
    }

    async fn leave_merge(&self) {
        if self.local.is_merging().await {
            let _ = self.local.abort_merge().await;
        }
    }

    /// Follows the turn of a fix. Returns the fix once it has ended.
    fn event(&mut self, event: Option<EventEnvelope>) -> Option<(Fixing, Result<(), String>)> {
        let fixing = self.fixing.as_mut()?;
        let Some(EventEnvelope { event, .. }) = event else {
            let ended = Err("The session was closed".to_owned());
            return self.fixing.take().map(|fixing| (fixing, ended));
        };
        match event {
            Event::ItemCompleted { item } => match item.kind {
                ItemKind::UserMessage { text, .. } if text == fixing.message => {
                    fixing.received = true;
                }
                ItemKind::UserMessage { .. } => fixing.mixed = true,
                ItemKind::AgentMessage { text } => fixing.answer = text,
                _ => {}
            },
            Event::TurnCompleted { status, .. } if fixing.received => {
                let result = match status {
                    // Another turn begins once the agents in the background are done.
                    TurnStatus::Completed if !self.session.is_idle() => return None,
                    TurnStatus::Completed if fixing.mixed => {
                        Err("You asked for something else too".to_owned())
                    }
                    TurnStatus::Completed => Ok(()),
                    TurnStatus::Interrupted => Err("The fix was stopped".into()),
                    _ => {
                        fixing.broken = true;
                        Err("The fix failed".into())
                    }
                };
                return self.fixing.take().map(|fixing| (fixing, result));
            }
            _ => {}
        }
        None
    }

    async fn finish(&mut self, (fixing, result): (Fixing, Result<(), String>)) {
        let result = match result {
            Ok(()) if !self.status.fix => Err("The fixes were turned off".to_owned()),
            result => result,
        };
        let result = match result {
            Ok(()) => self.push(&fixing).await,
            // Without an agent, a project full of conflicts helps nobody.
            Err(why)
                if fixing.broken
                    && fixing.conflicts.is_some()
                    && self.local.abort_merge().await.is_ok() =>
            {
                Err(format!("{why}, so Pony took the merge back."))
            }
            Err(why) => Err(format!(
                "{why}, so Pony has pushed nothing. The changes are still here."
            )),
        };
        let result = match (result, self.local.is_merging().await) {
            (Err(problem), true) => Err(format!(
                "{problem} The merge is not finished. `git merge --abort` takes it back."
            )),
            (result, _) => result,
        };
        match result {
            Ok(title) => self.news(format!("Pushed: {title}"), false),
            Err(problem) => self.stop(problem, true),
        }
    }

    /// Commits what the agent changed and pushes it. Returns the title of the commit.
    async fn push(&mut self, fixing: &Fixing) -> Result<String, String> {
        const LEFT: &str = "Pony has pushed nothing, and the changes are still here.";
        let local = &self.local;
        let Some((_, repository)) = &self.repository else {
            return Err(LEFT.into());
        };
        if local.branch().await.as_ref() != Some(&fixing.branch)
            || !local.contains(&fixing.head).await
        {
            return Err(format!("Another branch or commit is checked out. {LEFT}"));
        }
        if let Some(files) = &fixing.conflicts
            && let Some(file) = local.unresolved(files).await
        {
            return Err(format!("{file} still has conflicts. {LEFT}"));
        }
        let mut title = title(&fixing.answer);
        if fixing.conflicts.is_some() {
            title = format!("Resolve the conflicts for {}", fixing.branch);
        }
        if !local.is_clean().await? || local.is_merging().await {
            if let Some(file) = local.secret().await? {
                return Err(format!("{file} may hold secrets. {LEFT}"));
            }
            let committed = local.commit_all(&title).await;
            committed.map_err(|error| format!("{error}\n{LEFT}"))?;
        }
        if local.head().await.as_ref() == Some(&fixing.head) {
            return Err("Pony changed nothing about this. Its answer says why.".into());
        }
        let pushed = local.push(&repository.remote, &fixing.branch).await;
        pushed.map_err(|error| format!("The fix is committed, but not pushed. {error}"))?;
        Ok(title)
    }

    async fn merge(&mut self, snapshot: &Snapshot) -> Result<(), String> {
        let (head, since) = &self.head_since;
        if *head != snapshot.head || since.elapsed() < self.pace.settle {
            self.waits = Some("Pony waits a moment, in case more checks start.".into());
            return Ok(());
        }
        if !self.session.is_idle() {
            self.waits = Some("Pony waits until the current work is done.".into());
            return Ok(());
        }
        self.check_same(snapshot).await?;
        let number = snapshot.pull.number;
        match self.github.merge(snapshot).await {
            Ok(()) => {
                self.status.pull = self.status.pull.take().map(|mut pull| {
                    pull.state = PullState::Merged;
                    pull
                });
                let base = &snapshot.pull.base;
                let text = format!("Pony merged pull request #{number} into {base}.");
                self.stop(text, false);
            }
            Err(error) => {
                self.refusals += 1;
                if self.refusals < MAX_REFUSALS {
                    return Err(error);
                }
                let text = format!("Pony could not merge pull request #{number}. {error}");
                self.stop(text, true);
            }
        }
        Ok(())
    }
}

async fn next_event(fixing: &mut Option<Fixing>) -> Option<EventEnvelope> {
    match fixing {
        Some(fixing) => fixing.events.recv().await,
        None => std::future::pending().await,
    }
}

fn has_ended(state: PullState) -> bool {
    matches!(state, PullState::Merged | PullState::Closed)
}

/// Keeps the end of a text, because that is where a log says what went wrong.
fn shorten(text: &str, room: usize) -> String {
    let Some(mut cut) = text.len().checked_sub(room).filter(|cut| *cut > 0) else {
        return text.into();
    };
    while !text.is_char_boundary(cut) {
        cut += 1;
    }
    let first = text.lines().next().unwrap_or_default();
    let first: String = first.chars().take(200).collect();
    format!("{first}\n[…]\n{}", &text[cut..])
}

/// The title for a commit that the agent has given in its answer.
fn title(answer: &str) -> String {
    let given = answer.lines().rev().find_map(|line| {
        let line = line.trim().trim_matches(['*', '`']);
        line.strip_prefix("Commit:")
    });
    let given = given.unwrap_or_default().trim_matches(['*', '`', ' ', '"']);
    let given: String = given.chars().filter(|c| !c.is_control()).collect();
    match given.is_empty() {
        true => "Fix what the pull request needs".into(),
        false if given.chars().count() > MAX_TITLE => {
            let cut: String = given.chars().take(MAX_TITLE - 1).collect();
            format!("{}…", cut.trim_end())
        }
        false => given,
    }
}

#[cfg(test)]
mod tests;
