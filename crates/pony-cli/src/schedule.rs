//! `pony schedule`: tasks that start a session at set times. The background process runs them.

use std::{env, path::Path};

use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use jiff::{ToSpan, ZonedDateTime};
use pony_daemon::{Client, Program};
use pony_engine::Projects;
use pony_protocol::{
    Effort, Mode,
    daemon::{Day, Request, ScheduledTask, SessionInfo, SessionState, TaskText, When},
};

use crate::{
    daemon::{describe_time, has_tasks},
    setup::Folders,
    text,
};

const USAGE: &str = "\
/schedule                             the tasks, and when they run
/schedule daily 09:00 <prompt>        every day. weekdays or mon,thu name certain days
/schedule every 2h <prompt>           every so often, in m, h or d
/schedule tomorrow 09:00 <prompt>     once. 2026-12-24 09:00 names any other day
/schedule run <task>                  run one now
/schedule pause <task>                pause one. resume lets it go on
/schedule remove <task>               remove one. The sessions that it started stay

A task is its number or its name. It works in this project, in the mode of this session.";
const WHEN: &str = "say when, such as daily 09:00, weekdays 09:00, mon,thu 09:00, every 2h, \
                    tomorrow 09:00 or 2026-12-24 09:00, and then what to do";
const DAYS: [(&str, Day); 7] = [
    ("mon", Day::Mon),
    ("tue", Day::Tue),
    ("wed", Day::Wed),
    ("thu", Day::Thu),
    ("fri", Day::Fri),
    ("sat", Day::Sat),
    ("sun", Day::Sun),
];

#[derive(Subcommand)]
pub enum Action {
    /// Show the tasks, and when they run
    List,
    /// Add a task for the current folder, such as: add weekdays 09:00 "Look for new issues"
    Add {
        #[command(flatten)]
        options: TaskOptions,
        /// When: daily 09:00, weekdays 09:00, mon,thu 09:00, every 2h, tomorrow 09:00 or
        /// 2026-12-24 09:00. After that, what to do
        #[arg(required = true, value_name = "WHEN AND PROMPT")]
        text: Vec<String>,
    },
    /// Go on with the last session of a task here, also if it waits for an answer
    Open { task: String },
    /// Run a task now, in addition to its times
    Run { task: String },
    /// Pause a task
    Pause { task: String },
    /// Let a paused task go on
    Resume { task: String },
    /// Remove a task. The sessions that it started stay
    Remove { task: String },
}

#[derive(Args, Default)]
pub struct TaskOptions {
    /// What the task and its sessions are called. The start of the prompt if it is missing
    #[arg(long)]
    name: Option<String>,
    /// The model to use
    #[arg(short, long)]
    model: Option<String>,
    /// How hard the model works: low, medium, high, xhigh or max
    #[arg(short, long)]
    effort: Option<Effort>,
    /// What is allowed without asking: ask, accept-edits, plan or auto. The session waits for you
    /// if it has to ask
    #[arg(long, default_value_t)]
    mode: Mode,
    /// Work in a new copy of the project each time
    #[arg(long)]
    copy: bool,
    /// Start the model if it is on this computer and does not run. Without this, the task waits
    /// until you start it
    #[arg(long)]
    start_model: bool,
}

/// Lets the tasks run while a terminal session is open, if the background process does not run.
pub fn wake(home: &Path) {
    if !has_tasks(home) {
        return;
    }
    let home = home.to_owned();
    tokio::spawn(async move {
        let program = Program::new(env::current_exe()?);
        // Without it, `pony schedule` says what is wrong.
        let _ = Client::connect(&home, &program, "schedule").await;
        anyhow::Ok(())
    });
}

/// `/schedule` in a session.
pub async fn in_session(folders: &Folders, text: &str, mode: Mode) -> anyhow::Result<String> {
    let (first, rest) = word(text);
    let task = rest.to_owned();
    let action = match first {
        "" | "list" => Action::List,
        "help" => return Ok(USAGE.into()),
        "open" => Action::Open { task },
        "run" => Action::Run { task },
        "pause" => Action::Pause { task },
        "resume" => Action::Resume { task },
        "remove" => Action::Remove { task },
        _ => Action::Add {
            options: TaskOptions {
                mode,
                ..TaskOptions::default()
            },
            text: vec![if first == "add" { task } else { text.into() }],
        },
    };
    run(folders, action).await
}

/// Takes the last session of a task from the background process, so that it can be opened here.
pub async fn take(folders: &Folders, task: &str) -> anyhow::Result<SessionInfo> {
    let program = Program::new(env::current_exe()?);
    let (client, ..) = Client::connect(&folders.home, &program, "schedule").await?;
    let tasks: Result<Vec<_>, _> = client.call(&Request::Schedule {}).await;
    let tasks = tasks.map_err(anyhow::Error::msg)?;
    let mut runs = find(&tasks, task)?.runs.iter();
    let id = runs.find_map(|run| run.session_id.as_deref());
    let id = id.context("this task has not run yet")?;
    let sessions = client.list(None).await.map_err(anyhow::Error::msg)?;
    let session = sessions.into_iter().find(|own| own.session_id == id);
    let session = session.context("the session of the last run is gone")?;
    if session.state == SessionState::Working {
        bail!("the last run still works. The desktop app can show it meanwhile");
    }
    client.close(id).await.map_err(anyhow::Error::msg)?;
    Ok(session)
}

/// Deletes a project. If there are scheduled tasks, the background process has to pause its own.
pub async fn delete_project(
    folders: &Folders,
    projects: &Projects,
    id: &str,
) -> anyhow::Result<()> {
    if !folders.home.join("schedule.json").exists() {
        return projects.delete(id).map_err(anyhow::Error::msg);
    }
    let program = Program::new(env::current_exe()?);
    let (client, ..) = Client::connect(&folders.home, &program, "projects").await?;
    let request = Request::DeleteProject { id: id.into() };
    client.call(&request).await.map_err(anyhow::Error::msg)
}

/// Returns what to show.
pub async fn run(folders: &Folders, action: Action) -> anyhow::Result<String> {
    let program = Program::new(env::current_exe()?);
    let (client, ..) = Client::connect(&folders.home, &program, "schedule").await?;
    let call = async |request: Request| -> anyhow::Result<Vec<ScheduledTask>> {
        client.call(&request).await.map_err(anyhow::Error::msg)
    };
    let tasks = call(Request::Schedule {}).await?;
    let find = |wanted: &str| find(&tasks, wanted).map(|task| task.id.clone());
    let (request, done) = match action {
        Action::List => {
            let sessions = client.list(None).await.map_err(anyhow::Error::msg)?;
            return Ok(describe(&tasks, &sessions));
        }
        Action::Add { options, text } => {
            let text = text.join(" ");
            let (when, prompt) = read(&text, &ZonedDateTime::now()).context(WHEN)?;
            let first = prompt.lines().next().unwrap_or_default();
            let task = TaskText {
                name: options.name.unwrap_or_else(|| text::shorten(first, 50)),
                prompt: prompt.into(),
                cwd: folders.root.clone(),
                project: Projects::new(&folders.home)
                    .only_in(&folders.root)
                    .map(|project| project.id),
                when,
                model: options.model,
                effort: options.effort,
                mode: options.mode,
                copy: options.copy,
                start_model: options.start_model,
            };
            let tasks = call(Request::SaveTask { id: None, task }).await?;
            let new = tasks.last().context("the task is gone")?;
            let next = new.next_ms.map(describe_time).unwrap_or_default();
            return Ok(text::printable(&format!(
                "Added {}. It runs first {next}, in {}.\nIt needs this computer on, and you signed \
                 in. After a restart of the computer, open Pony once.",
                new.task.name,
                new.task.cwd.display()
            )));
        }
        Action::Open { .. } => bail!("leave this session first, and use `pony schedule open`"),
        Action::Run { task } => (Request::RunTask { id: find(&task)? }, "Started"),
        Action::Pause { task } => {
            let (id, enabled) = (find(&task)?, false);
            (Request::EnableTask { id, enabled }, "Paused")
        }
        Action::Resume { task } => {
            let (id, enabled) = (find(&task)?, true);
            (Request::EnableTask { id, enabled }, "Resumed")
        }
        Action::Remove { task } => (Request::DeleteTask { id: find(&task)? }, "Removed"),
    };
    let id = match &request {
        Request::RunTask { id } | Request::EnableTask { id, .. } | Request::DeleteTask { id } => id,
        _ => unreachable!("the others have returned"),
    };
    let known = tasks.iter().find(|task| task.id == *id);
    let name = known.map(|task| task.task.name.clone()).unwrap_or_default();
    let id = id.clone();
    let after = call(request).await?;
    let waits = after.iter().find(|task| task.id == id);
    let waits = waits.and_then(|task| task.waits.as_ref());
    Ok(text::printable(&match (done, waits) {
        ("Started", Some(why)) => format!("{name} starts as soon as it can. {why}"),
        _ => format!("{done} {name}."),
    }))
}

/// By its number in the list, its name or the start of its identifier.
fn find<'a>(tasks: &'a [ScheduledTask], wanted: &str) -> anyhow::Result<&'a ScheduledTask> {
    if wanted.is_empty() {
        bail!("which task? `schedule` lists them");
    }
    let number = wanted.parse::<usize>().ok();
    if let Some(task) = number.and_then(|number| tasks.get(number.checked_sub(1)?)) {
        return Ok(task);
    }
    let found = tasks
        .iter()
        .filter(|task| task.task.name.to_lowercase() == wanted.to_lowercase() || task.id == wanted);
    match found.collect::<Vec<_>>()[..] {
        [task] => Ok(task),
        [] => bail!("there is no task {wanted}. `schedule` lists them"),
        _ => bail!("several tasks are called {wanted}. Use the number of one"),
    }
}

/// The first word, and what follows it.
fn word(text: &str) -> (&str, &str) {
    let text = text.trim();
    let (first, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    (first, rest.trim_start())
}

/// Splits a text into when to do something, and what.
fn read<'a>(text: &'a str, now: &ZonedDateTime) -> Option<(When, &'a str)> {
    let (first, rest) = word(text);
    let first = first.to_lowercase();
    let (second, prompt) = word(rest);
    if prompt.is_empty() {
        return None;
    }
    let time = || {
        let (hours, minutes) = second.split_once(':')?;
        let is_time = minutes.len() == 2 && hours.parse::<u8>().is_ok();
        is_time.then(|| format!("{hours:0>2}:{minutes}"))
    };
    let on = |days: Vec<Day>| {
        let time = time()?;
        Some(When::Daily { time, days })
    };
    let when = match first.as_str() {
        "daily" => on(Vec::new())?,
        "weekdays" => on(DAYS[..5].iter().map(|(_, day)| *day).collect())?,
        "every" => {
            let (at, unit) = second.char_indices().last()?;
            let factor = match unit {
                'm' => 1,
                'h' => 60,
                'd' => 60 * 24,
                _ => return None,
            };
            let count: u32 = second[..at].parse().ok()?;
            let minutes = count.checked_mul(factor)?;
            When::Every { minutes }
        }
        "today" | "tomorrow" => {
            let days = i64::from(first == "tomorrow");
            let date = now.date().checked_add(days.days()).ok()?;
            let at = format!("{date}T{}", time()?);
            When::Once { at }
        }
        _ if first.starts_with(|c: char| c.is_ascii_digit()) => {
            let at = format!("{first}T{}", time()?);
            When::Once { at }
        }
        _ => {
            let day = |name: &str| {
                let known = DAYS.iter().find(|(known, _)| *known == name);
                known.map(|(_, day)| *day)
            };
            on(first.split(',').map(day).collect::<Option<_>>()?)?
        }
    };
    Some((when, prompt))
}

fn describe_when(when: &When) -> String {
    match when {
        When::Once { at } => format!("once, {}", at.replace('T', " ")),
        When::Every { minutes } => match minutes {
            minutes if minutes % (60 * 24) == 0 => format!("every {}d", minutes / (60 * 24)),
            minutes if minutes % 60 == 0 => format!("every {}h", minutes / 60),
            _ => format!("every {minutes}m"),
        },
        When::Daily { time, days } => {
            let named = DAYS.iter().filter(|(_, day)| days.contains(day));
            let named: Vec<_> = named.map(|(name, _)| *name).collect();
            match named.join(",").as_str() {
                "" => format!("daily {time}"),
                "mon,tue,wed,thu,fri" => format!("weekdays {time}"),
                days => format!("{days} {time}"),
            }
        }
    }
}

fn describe(tasks: &[ScheduledTask], sessions: &[SessionInfo]) -> String {
    if tasks.is_empty() {
        return "No scheduled tasks. `schedule add daily 09:00 <prompt>` adds one.".into();
    }
    let mut lines = Vec::new();
    for (index, task) in tasks.iter().enumerate() {
        let (name, when) = (&task.task.name, describe_when(&task.task.when));
        lines.push(format!("{:>3}  {name}  ({when})", index + 1));
        lines.push(format!("     {}", task.task.cwd.display()));
        let next = task.next_ms.map(describe_time);
        lines.push(match (&task.waits, task.enabled, next) {
            (Some(why), ..) => format!("     waits: {why}"),
            (_, true, Some(next)) => format!("     next: {next}"),
            (_, true, None) => "     starts now".into(),
            _ if matches!(task.task.when, When::Once { .. }) && !task.runs.is_empty() => {
                "     is over".into()
            }
            _ => "     paused".into(),
        });
        if let Some(run) = task.runs.first() {
            let id = run.session_id.as_deref();
            let session = sessions.iter().find(|own| Some(&*own.session_id) == id);
            let result = match (&run.problem, session.map(|session| session.state)) {
                (Some(problem), _) => problem.clone(),
                (_, Some(SessionState::Working)) => "works".into(),
                (_, Some(state)) => {
                    let what = match state {
                        SessionState::NeedsYou => "needs you",
                        _ => "done",
                    };
                    format!("{what}. `pony schedule open {}` shows it", index + 1)
                }
                (_, None) => "its session is gone".into(),
            };
            lines.push(format!("     last: {}, {result}", describe_time(run.at_ms)));
        }
    }
    text::printable(&lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_comes_before_the_prompt() {
        let now: ZonedDateTime = "2026-12-31T10:00[Europe/Berlin]".parse().unwrap();
        for (text, when, again) in [
            ("daily 9:00 Look  around", "daily 09:00", true),
            ("weekdays 09:00 Look  around", "weekdays 09:00", true),
            ("Mon,thu 18:30 Look  around", "mon,thu 18:30", true),
            ("every 90m Look  around", "every 90m", true),
            ("every 2h Look  around", "every 2h", true),
            ("every 1d Look  around", "every 1d", true),
            ("today 18:00 Look  around", "once, 2026-12-31 18:00", false),
            (
                "tomorrow 09:00 Look  around",
                "once, 2027-01-01 09:00",
                false,
            ),
            (
                "2026-12-24 09:00 Look  around",
                "once, 2026-12-24 09:00",
                false,
            ),
        ] {
            let (found, prompt) = read(text, &now).unwrap();
            assert_eq!((&*describe_when(&found), prompt), (when, "Look  around"));
            if again {
                let text = format!("{when} x");
                assert_eq!(read(&text, &now).unwrap().0, found);
            }
        }
        for wrong in [
            "",
            "daily 09:00",
            "daily Look around",
            "every 5 minutes",
            "every m x",
            "every 99999999d x",
            "Look around 09:00",
            "mon,xyz 09:00 Look",
        ] {
            assert!(read(wrong, &now).is_none(), "{wrong}");
        }
    }
}
