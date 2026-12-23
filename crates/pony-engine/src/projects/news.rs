//! Tells a running session what others have added to its project: saved files and downloaded tools.

use std::{collections::HashSet, path::Path};

use pony_protocol::{
    daemon::ProjectFile,
    model::{Block, Message},
};

use super::{SessionProject, tools};

const MAX_NEWS: usize = 10;

/// What the model of a session has heard of already.
#[derive(Default)]
pub(crate) struct News {
    known: HashSet<String>,
}

impl News {
    /// What is new, as a note for the model. `opening` says that it gets the whole list anyway.
    pub fn take(
        &mut self,
        project: &SessionProject,
        tools: Option<&Path>,
        opening: bool,
        messages: &[Message],
    ) -> Option<String> {
        let project = project.projects.find(&project.id).ok()?;
        let mut news = Vec::new();
        for ProjectFile { path, name, .. } in &project.files {
            let given = format!("\"name\":{}", serde_json::json!(name));
            if self.is_new(path) && !opening && !says(messages, &[path, &given]) {
                news.push(project.folder.join(path).display().to_string());
            }
        }
        for name in tools.map(tools::names).unwrap_or_default() {
            let (posix, windows) = (format!("/{name}"), format!("\\{name}"));
            if self.is_new(&format!("tools/{name}"))
                && !opening
                && !says(messages, &[&posix, &windows])
            {
                news.extend(tools.map(|folder| tools::line(folder, &name)));
            }
        }
        if news.is_empty() {
            return None;
        }
        let more = news.len().saturating_sub(MAX_NEWS);
        news.truncate(MAX_NEWS);
        if more > 0 {
            news.push(format!("and {more} more"));
        }
        Some(format!(
            "These are in the project's shared files now, from other sessions, agents or the \
             person. Use them if they help with the task:\n- {}",
            news.join("\n- ")
        ))
    }

    /// Starts again, for a conversation that lost its end.
    pub fn forget(&mut self) {
        self.known.clear();
    }

    fn is_new(&mut self, key: &str) -> bool {
        self.known.insert(key.into())
    }
}

/// Whether the conversation has one of these texts, for example because the session itself made the
/// file, or was told about it before it was closed.
fn says(messages: &[Message], texts: &[&str]) -> bool {
    let has = |text: &str| texts.iter().any(|wanted| text.contains(wanted));
    let blocks = messages.iter().flat_map(|message| &message.content);
    blocks.into_iter().any(|block| match block {
        Block::Text { text } | Block::ToolResult { text, .. } => has(text),
        Block::ToolUse { input, .. } => has(&input.to_string()),
        Block::Reasoning { .. } | Block::Image { .. } => false,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;

    use super::*;
    use crate::projects::{
        Projects,
        tests::{file, text},
    };

    #[test]
    fn a_session_hears_once_about_what_others_add() {
        let dir = tempfile::tempdir().unwrap();
        let projects = Projects::new(dir.path());
        let made = projects.save(None, text("A", dir.path())).unwrap();
        let project = SessionProject::new(dir.path(), made.id.clone());
        let folder = projects.tools_folder(&made).unwrap();
        let tools = Some(&*folder);
        fs::write(folder.join("old.zip"), "").unwrap();
        let mut news = News::default();
        assert_eq!(news.take(&project, tools, true, &[]), None);

        fs::write(folder.join("engine.zip"), "").unwrap();
        projects.add_file(&made.id, &file("plan.md", b"x")).unwrap();
        let told = news.take(&project, tools, false, &[]).unwrap();
        assert!(told.contains("engine.zip") && told.contains("plan.md"));
        assert!(!told.contains("old.zip"));
        assert_eq!(news.take(&project, tools, false, &[]), None);

        // After a session is opened again, its conversation says what it knows.
        let own = [
            json!({"command": "curl -o $env:PONY_TOOLS\\engine.zip https://x.org"}),
            json!({"name": "plan.md", "content": "x"}),
        ];
        let calls = own.map(|input| Block::ToolUse {
            id: "1".into(),
            name: "shell".into(),
            input,
        });
        let messages = [Message::user(calls.to_vec())];
        let told = News::default().take(&project, tools, false, &messages);
        let told = told.unwrap();
        assert!(told.contains("old.zip"));
        assert!(!told.contains("engine.zip") && !told.contains("plan.md"));
    }
}
