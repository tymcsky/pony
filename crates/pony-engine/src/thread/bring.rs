//! How the work of a chat in its own copy of the project gets into the project.

use pony_protocol::{Event, NoticeLevel};
use tokio::sync::Mutex;

use super::{Input, turn::Worker};
use crate::{prompt, worktree::Merge};

/// Only one chat changes a project at a time.
static CHANGING: Mutex<()> = Mutex::const_new(());

impl Worker {
    /// Merges what the chat did into the project. If both changed the same places, the model first
    /// has to put them together, and the user then does this again.
    pub async fn bring_back(&mut self) -> Result<(), String> {
        let copy = self.config.copy.clone();
        let copy = copy.ok_or("This chat works in the project itself.")?;
        let _changing = CHANGING.lock().await;
        let failed = |error| format!("The changes could not be brought into the project: {error}.");
        match copy.files.merge().await.map_err(failed)? {
            Merge::Nothing => {
                let message = "The project already has everything from this chat.";
                self.shared.hub.notice(NoticeLevel::Info, message);
            }
            Merge::Conflicts(files) => {
                let input = Input {
                    text: prompt::chat_conflicts(&files),
                    images: Vec::new(),
                    files: Vec::new(),
                };
                self.emit(Event::CopyMerged {
                    files,
                    conflicts: true,
                });
                self.shared.inputs.lock().unwrap().push_back(input);
            }
            Merge::Ready(changes) => {
                copy.files.apply(&changes).await.map_err(failed)?;
                let files = changes.files;
                self.notes.push(format!(
                    "The person brought your changes into the project. These files changed there: \
                     {}. Your copy now also has what others changed in the project meanwhile",
                    files.join(", ")
                ));
                self.emit(Event::CopyMerged {
                    files,
                    conflicts: false,
                });
            }
        }
        Ok(())
    }
}
