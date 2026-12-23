//! Writes a session as Markdown.

use std::{fs::OpenOptions, io::Write, path::Path};

use anyhow::Context;
use pony_protocol::{Event, ItemKind, ToolStatus};
use pony_store::Session;

use crate::text;

pub fn markdown(session: &Session) -> String {
    let meta = &session.meta;
    let title = session.name.as_deref().unwrap_or("Pony session");
    let mut out = format!(
        "# {title}\n\n- Session: {}\n- Folder: {}\n- Model: {}\n",
        meta.id,
        meta.cwd.display(),
        meta.model
    );
    // Where each turn that can be undone starts.
    let mut turns: Vec<(&str, usize)> = Vec::new();
    let mut started = "";
    // How many of them have their changes in the files.
    let mut applied = 0;
    for envelope in &session.events {
        match &envelope.event {
            Event::TurnStarted { turn_id } => started = turn_id,
            Event::CheckpointSaved { .. } => {
                turns.push((started, out.len()));
                applied = turns.len();
            }
            Event::FilesRestored {
                conversation,
                redo: false,
                turn_id,
                ..
            } => {
                let named = turn_id.as_deref();
                let named = named.and_then(|id| turns.iter().position(|turn| turn.0 == id));
                let to = named.unwrap_or(applied.saturating_sub(1));
                applied = to;
                // What was taken back is no longer part of the conversation.
                if let Some((_, start)) = turns.get(to).filter(|_| *conversation) {
                    out.truncate(*start);
                    turns.truncate(to);
                }
            }
            Event::Compacted { .. } => {
                out.push_str("\n*The conversation was summarized here to make room.*\n");
            }
            Event::ItemCompleted { item } => add(&mut out, &item.kind),
            _ => {}
        }
    }
    out
}

fn add(out: &mut String, item: &ItemKind) {
    match item {
        ItemKind::UserMessage {
            text,
            images,
            files,
        } => {
            out.push_str(&format!("\n## You\n\n{}\n", text.trim()));
            if *images > 0 {
                out.push_str(&format!("\n*{images} image(s)*\n"));
            }
            for file in files {
                out.push_str(&format!("\n*Attached: {file}*\n"));
            }
        }
        ItemKind::AgentMessage { text } => {
            out.push_str(&format!("\n## Pony\n\n{}\n", text.trim()));
        }
        ItemKind::ToolCall {
            tool,
            title,
            status,
            output,
            diff,
            ..
        } => {
            let title = if title.is_empty() { tool } else { title };
            let mut lines = title.lines();
            let first = lines.next().unwrap_or_default().replace('`', "'");
            let note = match status {
                ToolStatus::Running | ToolStatus::Succeeded => "",
                ToolStatus::Failed => " (failed)",
                ToolStatus::Denied => " (not allowed)",
                ToolStatus::Cancelled => " (stopped)",
            };
            out.push_str(&format!("\n**{tool}**: `{first}`{note}\n"));
            match diff.as_ref().filter(|_| *status == ToolStatus::Succeeded) {
                Some(diff) => out.push_str(&block("diff", diff)),
                None => out.push_str(&block("", &text::plain_output(output))),
            }
        }
        ItemKind::Reasoning { .. } => {}
    }
}

/// A code block whose fence does not appear in the text.
fn block(language: &str, text: &str) -> String {
    let text = text.trim_end();
    if text.is_empty() {
        return String::new();
    }
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("\n{fence}{language}\n{text}\n{fence}\n")
}

/// Writes the session to a new file.
pub fn write(session: &Session, path: &Path) -> anyhow::Result<()> {
    let file = OpenOptions::new().write(true).create_new(true).open(path);
    let mut file = file.with_context(|| format!("cannot create {}", path.display()))?;
    file.write_all(markdown(session).as_bytes())
        .with_context(|| format!("cannot write {}", path.display()))
}

/// The name of the file if the user gives none.
pub fn default_name(id: &str) -> String {
    // The start of an identifier is its time, so the end tells sessions apart.
    format!("pony-{}.md", &id[id.len().saturating_sub(8)..])
}

#[cfg(test)]
mod tests {
    use pony_protocol::{Checkpoint, Effort, EventEnvelope, Item, new_id};
    use pony_store::SessionMeta;

    use super::*;

    #[test]
    fn what_was_undone_is_left_out() {
        let said = |text: &str| Event::ItemCompleted {
            item: Item {
                id: new_id(),
                kind: ItemKind::UserMessage {
                    text: text.into(),
                    images: 0,
                    files: vec![],
                },
            },
        };
        let saved = || Event::CheckpointSaved {
            checkpoint: Checkpoint {
                files: None,
                messages: 0,
            },
        };
        let undo = |conversation| Event::FilesRestored {
            files: Vec::new(),
            before: String::new(),
            conversation,
            redo: false,
            turn_id: None,
        };
        let started = |id: &str| Event::TurnStarted { turn_id: id.into() };
        let back = Event::FilesRestored {
            files: Vec::new(),
            before: String::new(),
            conversation: true,
            redo: false,
            turn_id: Some("b".into()),
        };
        let events = [
            saved(),
            said("one"),
            saved(),
            said("two"),
            undo(true),
            started("b"),
            saved(),
            said("two"),
            started("c"),
            saved(),
            said("two and a half"),
            back,
            saved(),
            said("three"),
            undo(false),
        ];
        let events = events
            .into_iter()
            .zip(1..)
            .map(|(event, seq)| EventEnvelope {
                thread_id: "x".into(),
                seq,
                at_ms: 0,
                event,
            });
        let session = Session {
            meta: SessionMeta {
                pony_version: String::new(),
                id: "x".into(),
                cwd: "/x".into(),
                copy: None,
                created_ms: 0,
                model: "m".into(),
                effort: Effort::default(),
                system: String::new(),
                tools: Vec::new(),
                parent: None,
                project: None,
            },
            name: None,
            messages: Vec::new(),
            events: events.collect(),
        };
        let text = markdown(&session);
        assert!(
            text.ends_with("## You\n\none\n\n## You\n\nthree\n"),
            "{text}"
        );
    }

    #[test]
    fn a_fence_is_longer_than_what_it_holds() {
        assert_eq!(block("", "a"), "\n```\na\n```\n");
        assert_eq!(block("", "```\nx\n```"), "\n````\n```\nx\n```\n````\n");
        assert_eq!(block("", " \n"), "");
    }
}
