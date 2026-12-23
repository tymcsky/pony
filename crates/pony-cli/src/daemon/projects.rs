//! The projects that the user sets up, and which sessions belong to them.

use pony_engine::Projects;
use pony_protocol::daemon::{ProjectText, Request};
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
                projects.delete(&id)?;
                // Their prompts can need the files that are gone now.
                self.schedule.leave_project(&id)?;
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
                Value::Null
            }
            _ => json!(projects.list()),
        })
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
