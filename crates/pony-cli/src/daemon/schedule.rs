//! Tasks that start a session at set times.
//!
//! A task never takes the graphics card by surprise: if its model is on this computer and does not
//! run, the task waits until the user starts the model, unless they allowed the task to do that.

use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, Weak},
    time::Duration,
};

use jiff::tz::TimeZone;
use pony_engine::{Projects, Settings, settings::ModelSettings};
use pony_protocol::{
    Command,
    daemon::{LocalState, Request, ScheduledTask, SessionState, TaskRun, TaskText},
    new_id, now_ms,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::{MissedTickBehavior, interval};

use super::{Daemon, text, times};
use crate::{Options, models, setup};

/// The computer may sleep in between, so this looks at the clock instead of waiting for a time.
const CHECK: Duration = Duration::from_secs(10);
/// A task that was missed for longer does not run any more.
const LATE_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// The sessions of older runs are archived.
const MAX_RUNS: usize = 20;
/// Whoever opens a session needs a moment before they follow it.
const UNLOAD_AFTER_MS: u64 = 60_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Saved {
    id: String,
    task: TaskText,
    enabled: bool,
    /// From when on its minutes count.
    start_ms: u64,
    /// All times until then are dealt with.
    handled_ms: u64,
    #[serde(default)]
    runs: Vec<TaskRun>,
}

impl Saved {
    fn next(&self, after_ms: u64) -> Option<u64> {
        let zone = TimeZone::system();
        times::next(&self.task.when, self.start_ms, after_ms, &zone)
    }

    /// The first time that has come and was not dealt with.
    fn due(&self, now: u64) -> Option<u64> {
        let after = self.handled_ms.max(now.saturating_sub(LATE_MS));
        self.next(after).filter(|at| self.enabled && *at <= now)
    }

    /// Several times that were missed are made up for by one run.
    fn handle(&mut self, now: u64) {
        self.handled_ms = now;
        self.enabled &= self.next(now).is_some();
    }
}

#[derive(Default)]
struct State {
    tasks: Vec<Saved>,
    /// Why the file cannot be read. It stays as it is then.
    broken: Option<String>,
    waits: HashMap<String, String>,
    /// The tasks that the user wants to run now.
    asked: HashSet<String>,
    /// For which of its times a task has started its model. If the user stops the model then, it
    /// stays stopped.
    started: HashMap<String, u64>,
}

pub struct Schedule {
    file: PathBuf,
    state: Mutex<State>,
    /// Held while tasks are started.
    starting: tokio::sync::Mutex<()>,
}

/// Why a task does not start.
enum Not {
    Yet(String),
    /// Waiting does not help.
    Possible(String),
}

fn file(home: &Path) -> PathBuf {
    home.join("schedule.json")
}

fn read(file: &Path) -> Result<Vec<Saved>, String> {
    let broken = |error: String| format!("Cannot read {}: {error}.", file.display());
    match fs::read(file) {
        Ok(text) => serde_json::from_slice(&text).map_err(|error| broken(error.to_string())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(broken(error.to_string())),
    }
}

/// Whether there is a task that still has to run.
pub fn has_tasks(home: &Path) -> bool {
    read(&file(home)).is_ok_and(|tasks| tasks.iter().any(|saved| saved.enabled))
}

impl Schedule {
    pub fn new(home: &Path) -> Self {
        let file = file(home);
        let (tasks, broken) = match read(&file) {
            Ok(tasks) => (tasks, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        let state = State {
            tasks,
            broken,
            ..State::default()
        };
        Schedule {
            file,
            state: Mutex::new(state),
            starting: tokio::sync::Mutex::default(),
        }
    }

    pub fn is_active(&self) -> bool {
        let state = self.state.lock().unwrap();
        !state.asked.is_empty() || state.tasks.iter().any(|saved| saved.enabled)
    }

    fn list(&self) -> Result<Vec<ScheduledTask>, String> {
        let state = self.state.lock().unwrap();
        if let Some(error) = &state.broken {
            return Err(error.clone());
        }
        let now = now_ms();
        let describe = |saved: &Saved| ScheduledTask {
            id: saved.id.clone(),
            task: saved.task.clone(),
            enabled: saved.enabled,
            next_ms: saved.next(now).filter(|_| saved.enabled),
            waits: state.waits.get(&saved.id).cloned(),
            runs: saved.runs.iter().rev().cloned().collect(),
        };
        Ok(state.tasks.iter().map(describe).collect())
    }

    /// Changes the tasks, if they can also be saved.
    fn change<T>(
        &self,
        change: impl FnOnce(&mut Vec<Saved>) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut state = self.state.lock().unwrap();
        if let Some(error) = &state.broken {
            return Err(error.clone());
        }
        let mut tasks = state.tasks.clone();
        let result = change(&mut tasks)?;
        let new = self.file.with_extension("new");
        let written = serde_json::to_vec_pretty(&tasks).map_err(io::Error::from);
        let written = written.and_then(|text| fs::write(&new, text));
        let written = written.and_then(|()| fs::rename(&new, &self.file));
        written.map_err(|error| format!("Cannot save the scheduled tasks: {error}."))?;
        state.tasks = tasks;
        Ok(result)
    }

    fn change_one<T>(&self, id: &str, change: impl FnOnce(&mut Saved) -> T) -> Result<T, String> {
        self.change(|tasks| {
            let saved = tasks.iter_mut().find(|saved| saved.id == id);
            Ok(change(saved.ok_or("This task is gone.")?))
        })
    }

    fn save(&self, id: Option<String>, mut task: TaskText) -> Result<(), String> {
        for field in [&mut task.name, &mut task.prompt] {
            *field = field.trim().to_owned();
            if field.is_empty() {
                return Err("A task needs a name, and a text that says what to do.".into());
            }
        }
        times::check(&task.when)?;
        task.cwd = setup::folder(&task.cwd).map_err(text)?;
        let now = now_ms();
        let known = id.as_ref();
        let done = self.change(|tasks| {
            let old = tasks.iter_mut().find(|saved| Some(&saved.id) == known);
            if known.is_some() && old.is_none() {
                return Err("This task is gone.".into());
            }
            let mut new = Saved {
                id: known.cloned().unwrap_or_else(new_id),
                enabled: true,
                start_ms: now,
                handled_ms: now,
                runs: old.as_ref().map_or(Vec::new(), |old| old.runs.clone()),
                task,
            };
            let same = old.as_ref().filter(|old| old.task.when == new.task.when);
            if let Some(old) = same {
                (new.enabled, new.start_ms, new.handled_ms) =
                    (old.enabled, old.start_ms, old.handled_ms);
            } else if new.next(now).is_none() {
                return Err("This time is already over.".into());
            }
            match old {
                Some(old) => *old = new,
                None => tasks.push(new),
            }
            Ok(())
        });
        done?;
        if let Some(id) = &id {
            self.forget(id);
        }
        Ok(())
    }

    fn enable(&self, id: &str, enabled: bool) -> Result<(), String> {
        let now = now_ms();
        let possible = self.change_one(id, |saved| {
            let possible = !enabled || saved.next(now).is_some();
            if possible && saved.enabled != enabled {
                saved.enabled = enabled;
                (saved.start_ms, saved.handled_ms) = (now, now);
            }
            possible
        })?;
        if !possible {
            return Err("The time of this task is over. Give it a new one.".into());
        }
        if !enabled {
            self.forget(id);
        }
        Ok(())
    }

    /// Notes why a task does not start yet. `asked` says whether the user wants to run it now.
    fn wait(&self, id: &str, asked: bool, why: String) {
        let mut state = self.state.lock().unwrap();
        // It can be gone or paused by now.
        let mut tasks = state.tasks.iter();
        if tasks.any(|own| own.id == id && (own.enabled || asked)) {
            state.waits.insert(id.into(), why);
        }
    }

    /// Pauses the tasks of a project that was deleted.
    pub fn leave_project(&self, id: &str) -> Result<(), String> {
        let is_own = |saved: &Saved| saved.task.project.as_deref() == Some(id);
        let own = {
            let state = self.state.lock().unwrap();
            let own = state.tasks.iter().filter(|saved| is_own(saved));
            own.map(|saved| saved.id.clone()).collect::<Vec<_>>()
        };
        if own.is_empty() {
            return Ok(());
        }
        self.change(|tasks| {
            for saved in tasks.iter_mut().filter(|saved| is_own(saved)) {
                saved.enabled = false;
                saved.task.project = None;
            }
            Ok(())
        })?;
        for id in own {
            self.forget(&id);
        }
        Ok(())
    }

    /// What is only known about the start that it waits for.
    fn forget(&self, id: &str) {
        let mut state = self.state.lock().unwrap();
        state.waits.remove(id);
        state.asked.remove(id);
        state.started.remove(id);
    }

    fn find(&self, id: &str) -> Result<Saved, String> {
        let state = self.state.lock().unwrap();
        let saved = state.tasks.iter().find(|saved| saved.id == id).cloned();
        saved.ok_or_else(|| "This task is gone.".into())
    }
}

/// Starts the tasks when their time has come, until the background process ends.
pub async fn run(daemon: Weak<Daemon>) {
    let mut check = interval(CHECK);
    check.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        check.tick().await;
        let Some(daemon) = daemon.upgrade() else {
            return;
        };
        daemon.start_due().await;
        daemon.unload_done().await;
    }
}

impl Daemon {
    pub(super) async fn schedule_call(&self, request: Request) -> Result<Value, String> {
        let schedule = &self.schedule;
        match request {
            Request::SaveTask { id, task } => schedule.save(id, task)?,
            Request::EnableTask { id, enabled } => schedule.enable(&id, enabled)?,
            Request::RunTask { id } => self.run_now(&id).await?,
            Request::DeleteTask { id } => {
                schedule.change(|tasks| {
                    tasks.retain(|saved| saved.id != id);
                    Ok(())
                })?;
                schedule.forget(&id);
            }
            _ => {}
        }
        Ok(json!(schedule.list()?))
    }

    async fn run_now(&self, id: &str) -> Result<(), String> {
        let _starting = self.schedule.starting.lock().await;
        let saved = self.schedule.find(id)?;
        match self.can_start(&saved, now_ms()).await {
            Ok(()) => self.start_task(&saved).await,
            // The user has to do something first, and may not want that.
            Err(Not::Yet(why)) if !saved.task.start_model => Err(why),
            Err(Not::Yet(why)) => {
                let mut state = self.schedule.state.lock().unwrap();
                state.asked.insert(id.into());
                state.waits.insert(id.into(), why);
                Ok(())
            }
            Err(Not::Possible(why)) => Err(why),
        }
    }

    async fn start_due(&self) {
        let _starting = self.schedule.starting.lock().await;
        let now = now_ms();
        let tasks = self.schedule.state.lock().unwrap().tasks.clone();
        for saved in tasks {
            let id = &saved.id;
            let asked = self.schedule.state.lock().unwrap().asked.contains(id);
            let due = saved.due(now);
            if due.is_none() && !asked {
                // Such as one that was missed for too long, and has no other time.
                if saved.enabled && saved.next(now).is_none() {
                    self.finish(id, Some("It was missed for more than a week.".into()));
                }
                continue;
            }
            let result = match self.can_start(&saved, due.unwrap_or(0)).await {
                Err(Not::Yet(why)) => {
                    self.schedule.wait(id, asked, why);
                    continue;
                }
                Err(Not::Possible(why)) => Err(why),
                Ok(()) => {
                    // The user can have changed it in the meantime.
                    let current = self.schedule.find(id);
                    let Some(current) = current.ok().filter(|own| own.enabled || asked) else {
                        continue;
                    };
                    // Even if this goes wrong, it does not go wrong again and again. If it cannot
                    // be noted, such as on a full disk, the task would start again and again.
                    if due.is_some()
                        && let Err(why) = self.schedule.change_one(id, |saved| saved.handle(now))
                    {
                        self.schedule.wait(id, asked, why);
                        continue;
                    }
                    self.start_task(&current).await
                }
            };
            if let Err(problem) = result {
                self.finish(id, Some(problem));
            }
            self.schedule.forget(id);
        }
    }

    /// Notes that the times of a task until now are over, and what went wrong.
    fn finish(&self, id: &str, problem: Option<String>) {
        let now = now_ms();
        let _ = self.schedule.change_one(id, |saved| {
            saved.handle(now);
            saved.runs.push(TaskRun {
                at_ms: now,
                session_id: None,
                problem,
            });
            let more = saved.runs.len().saturating_sub(MAX_RUNS);
            saved.runs.drain(..more);
        });
    }

    /// `due` is the time that it would start for.
    async fn can_start(&self, saved: &Saved, due: u64) -> Result<(), Not> {
        let last = saved
            .runs
            .iter()
            .rev()
            .find_map(|run| run.session_id.as_ref());
        if let Some(Ok(last)) = last.map(|id| self.find(id)) {
            let info = last.info();
            if info.state == SessionState::NeedsYou {
                return Err(Not::Yet("The last run still needs your answer.".into()));
            }
            // A server that it left running in the background does not count.
            if info.state != SessionState::Idle
                || info.agents.iter().any(|agent| agent.state.is_active())
            {
                return Err(Not::Yet("The last run still works.".into()));
            }
        }
        let task = &saved.task;
        let broken = |error: anyhow::Error| Not::Possible(text(error));
        let root = setup::folder(&task.cwd).map_err(broken)?;
        let settings = Settings::load(&self.home, &root);
        let settings = settings.map_err(|error| broken(error.into()))?;
        let project = task.project.as_deref();
        let project = project.and_then(|id| Projects::new(&self.home).find(id).ok());
        let of_project = project.as_ref().and_then(|own| own.text.model.as_ref());
        let model = task.model.as_ref().or(of_project).map(String::as_str);
        let model = model.or_else(|| settings.default_model());
        let own = model.and_then(|model| ModelSettings::named(&settings.models, model));
        let Some((name, _)) = own.filter(|(_, own)| own.server.is_some()) else {
            let own = own.map(|(_, own)| own).filter(|own| own.has_own_server());
            let url = match own {
                Some(own) => &own.base_url,
                None => &settings.base_url,
            };
            return match url {
                Some(url) if !self.local.is_ready(url).await => {
                    Err(Not::Yet(format!("No model runs at {url}.")))
                }
                _ => Ok(()),
            };
        };
        let status = self.local.status(&settings.startable()).await;
        let status = status.into_iter().find(|status| status.name == *name);
        let Some(status) = status else {
            return Err(Not::Possible(format!("The settings have no model {name}.")));
        };
        match (status.state, &status.instead) {
            (LocalState::Running, _) => return Ok(()),
            (LocalState::Starting, _) => {
                return Err(Not::Yet(format!("The model {name} is loading.")));
            }
            // Somebody uses the other one.
            (LocalState::Stopped, Some(other)) => {
                return Err(Not::Yet(format!(
                    "The model {name} does not run, because {other} runs in its place."
                )));
            }
            (LocalState::Stopped, None) => {}
        }
        let stopped = format!("The model {name} does not run.");
        if !task.start_model {
            return Err(Not::Yet(stopped));
        }
        let first = {
            let mut state = self.schedule.state.lock().unwrap();
            state.started.insert(saved.id.clone(), due) != Some(due)
        };
        if !first {
            let why = status.problem.unwrap_or_default();
            return Err(Not::Yet(format!("{stopped} {why}").trim().into()));
        }
        let model = models::find(&settings, name).map_err(Not::Possible)?;
        let hidden = setup::hidden_variables(&settings);
        let started = self.local.start(&model, &hidden).await;
        started.map_err(|why| Not::Yet(format!("{stopped} {why}")))?;
        Err(Not::Yet(format!("The model {name} is loading.")))
    }

    async fn start_task(&self, saved: &Saved) -> Result<(), String> {
        let task = saved.task.clone();
        let options = Options {
            model: task.model,
            effort: task.effort,
            mode: Some(task.mode),
            copy: task.copy,
            cwd: Some(task.cwd.clone()),
            project: task.project,
            ..Options::default()
        };
        let id = self.load(task.cwd, options).await?.session_id;
        let old = self.schedule.change_one(&saved.id, |saved| {
            saved.runs.push(TaskRun {
                at_ms: now_ms(),
                session_id: Some(id.clone()),
                problem: None,
            });
            let more = saved.runs.len().saturating_sub(MAX_RUNS);
            saved.runs.drain(..more).collect::<Vec<_>>()
        });
        {
            let loaded = self.find(&id)?;
            let thread = loaded.thread.lock().unwrap();
            let thread = thread.as_ref().ok_or("This session was just closed.")?;
            thread.send(Command::Rename { name: task.name });
            thread.send(Command::SendMessage {
                text: task.prompt,
                images: Vec::new(),
                files: Vec::new(),
            });
        }
        // The list of sessions would only grow otherwise.
        for id in old
            .unwrap_or_default()
            .into_iter()
            .filter_map(|run| run.session_id)
        {
            if !self.find(&id).is_ok_and(|loaded| loaded.is_busy()) {
                let _ = self.archive(&id, true).await;
            }
        }
        Ok(())
    }

    /// The process can stay for weeks, so it lets go of sessions that are done and that nobody
    /// looks at.
    async fn unload_done(&self) {
        let tasks = self.schedule.state.lock().unwrap().tasks.clone();
        let runs = tasks.into_iter().flat_map(|saved| saved.runs);
        for id in runs.filter_map(|run| run.session_id) {
            let _loading = self.loading.lock().await;
            let Ok(loaded) = self.find(&id) else {
                continue;
            };
            // The list of sessions follows each one too.
            let thread = loaded
                .thread
                .lock()
                .unwrap()
                .as_ref()
                .map(|t| t.subscribers());
            let is_seen = thread.is_some_and(|followers| followers > 1);
            let is_new = now_ms() < loaded.info().updated_ms + UNLOAD_AFTER_MS;
            if !is_seen && !is_new && !loaded.is_busy() {
                self.unload_now(&id).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pony_protocol::{Mode, daemon::When};

    const MINUTE: u64 = 60_000;

    fn task(cwd: &Path, minutes: u32) -> TaskText {
        TaskText {
            name: "Look".into(),
            prompt: "Look around".into(),
            cwd: cwd.into(),
            project: None,
            when: When::Every { minutes },
            model: None,
            effort: None,
            mode: Mode::Ask,
            copy: false,
            start_model: false,
        }
    }

    #[test]
    fn missed_times_are_made_up_for_once() {
        let now = 1000 * LATE_MS;
        let mut saved = Saved {
            id: "a".into(),
            task: task(Path::new("."), 60),
            enabled: true,
            start_ms: now - 200 * MINUTE,
            handled_ms: now - 200 * MINUTE,
            runs: Vec::new(),
        };
        assert_eq!(saved.due(now), Some(now - 140 * MINUTE));
        saved.handle(now);
        assert_eq!(saved.due(now), None);
        assert_eq!(saved.next(now), Some(now + 40 * MINUTE));
        saved.enabled = false;
        assert_eq!(saved.due(now + 60 * MINUTE), None);

        let at = "2020-01-01T00:00".into();
        saved.task.when = When::Once { at };
        (saved.enabled, saved.handled_ms) = (true, 0);
        // This is years ago.
        assert_eq!(saved.due(now_ms()), None);
        saved.handle(now_ms());
        assert!(!saved.enabled);
    }

    #[test]
    fn tasks_are_kept_and_a_broken_file_is_not_replaced() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let schedule = Schedule::new(home);
        assert!(!schedule.is_active() && !has_tasks(home));
        schedule.save(None, task(home, 30)).unwrap();
        assert!(schedule.save(None, task(home, 1)).is_err());
        assert!(schedule.save(None, task(&home.join("no"), 30)).is_err());
        let again = Schedule::new(home);
        let listed = again.list().unwrap();
        assert_eq!((listed.len(), &*listed[0].task.name), (1, "Look"));
        assert!(again.is_active() && has_tasks(home));

        // The time only starts again if it was changed.
        let id = listed[0].id.clone();
        let mut changed = task(home, 30);
        changed.name = "Search".into();
        let before = again.find(&id).unwrap().start_ms;
        again.save(Some(id.clone()), changed).unwrap();
        let after = again.find(&id).unwrap();
        assert_eq!((after.start_ms, &*after.task.name), (before, "Search"));
        again.enable(&id, false).unwrap();
        assert!(!again.is_active() && again.list().unwrap()[0].next_ms.is_none());

        fs::write(file(home), "{").unwrap();
        let broken = Schedule::new(home);
        assert!(broken.list().unwrap_err().contains("Cannot read"));
        assert!(broken.save(None, task(home, 30)).is_err());
        assert_eq!(fs::read_to_string(file(home)).unwrap(), "{");
    }
}
