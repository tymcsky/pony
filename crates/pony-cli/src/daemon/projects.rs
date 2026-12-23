//! The projects that the user sets up, and which sessions belong to them.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use pony_engine::Projects;
use pony_protocol::daemon::{ProjectText, Request, SessionInfo};
use serde_json::{Value, json};

use super::{Daemon, text};
use crate::setup;

impl Daemon {
    pub(super) async fn projects_call(&self, request: Request) -> Result<Value, String> {
        let projects = Projects::new(&self.home);
        Ok(match request {
            Request::SaveProject { id, project } => {
                let project = ProjectText {
                    cwd: setup::folder(&project.cwd).map_err(text)?,
                    ..project
                };
                json!(projects.save(id.as_deref(), project)?)
            }
            Request::DeleteProject { id } => {
                let sessions = self.list(None)?;
                projects.delete(&id)?;
                // Their prompts can need the files that are gone now.
                self.schedule.leave_project(&id)?;
                let is_own = |info: &&SessionInfo| info.project.as_ref() == Some(&id);
                for info in sessions.iter().filter(is_own).filter(|info| !info.archived) {
                    // One that is open in a terminal cannot be archived. It gets the project of its
                    // folder when it is opened the next time.
                    let _ = self.archive(&info.session_id, true).await;
                }
                Value::Null
            }
            Request::AddProjectFile { id, file } => json!(projects.add_file(&id, &file)?),
            Request::DeleteProjectFile { id, path } => json!(projects.delete_file(&id, &path)?),
            Request::Move {
                session_ids,
                project,
            } => {
                if let Some(id) = &project {
                    projects.find(id)?;
                }
                self.move_sessions(&session_ids, project.as_deref())?;
                if project.is_none() {
                    self.bring_home().await?;
                }
                Value::Null
            }
            _ => json!(projects.list()),
        })
    }

    /// Puts the sessions that are in no project into the one of their folder: those of an older
    /// Pony, and those that come back from the archive after their project was deleted.
    pub(super) async fn bring_home(&self) -> Result<(), String> {
        let projects = Projects::new(&self.home);
        // In this order, a session that starts meanwhile is not taken for one without a project.
        let sessions = self.list(None)?;
        let known: HashSet<_> = projects.list().into_iter().map(|own| own.id).collect();
        let mut folders: HashMap<PathBuf, Vec<String>> = HashMap::new();
        for info in sessions {
            if !info.archived && !info.project.is_some_and(|id| known.contains(&id)) {
                folders.entry(info.cwd).or_default().push(info.session_id);
            }
        }
        let mut problem = Ok(());
        for (cwd, ids) in folders {
            let own = projects.of_folder(&cwd)?;
            // Nobody opens or closes one of them meanwhile.
            let _loading = self.loading.lock().await;
            problem = problem.and(self.move_sessions(&ids, Some(&own.id)));
        }
        problem
    }

    /// Moves all that can be moved, also if one of them cannot.
    fn move_sessions(&self, ids: &[String], project: Option<&str>) -> Result<(), String> {
        let mut problems = Vec::new();
        for id in ids {
            let project = project.map(String::from);
            if let Ok(loaded) = self.find(id)
                && let Some(thread) = &*loaded.thread.lock().unwrap()
            {
                // The status is told to all clients like any other change.
                thread.move_to(project);
                continue;
            }
            let moved = self.store.move_to(id, project);
            match moved.and_then(|()| self.store.read(id)) {
                Ok(saved) => drop(self.changes.send(pony_store::info(&saved))),
                Err(error) => problems.push(text(error)),
            }
        }
        match problems.as_slice() {
            [] => Ok(()),
            [only] => Err(format!("One session could not be moved: {only}.")),
            [first, ..] => Err(format!(
                "{} sessions could not be moved. The first one: {first}.",
                problems.len()
            )),
        }
    }
}
