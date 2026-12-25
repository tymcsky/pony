//! Undo and redo: takes the files and the conversation of a session back to an earlier turn.

use pony_protocol::{Checkpoint, Event, Mode, NoticeLevel};

use super::Worker;
use crate::{
    checkpoints::Restored,
    instructions,
    thread::{Job, finish::Looks, steer::Steer},
};

impl Worker {
    /// Saves the files before a turn, so that it can be undone.
    pub async fn checkpoint(&mut self) {
        let files = match &self.config.checkpoints {
            None => None,
            Some(checkpoints) => match checkpoints.save().await {
                Ok(tree) => Some(tree),
                Err(error) => {
                    // It would fail again each time.
                    self.config.checkpoints = None;
                    let message = format!(
                        "The files could not be saved, so /undo cannot bring them back in this \
                         session: {error}."
                    );
                    self.shared.hub.notice(NoticeLevel::Warning, message);
                    None
                }
            },
        };
        let messages = self.messages.len();
        let checkpoint = Checkpoint { files, messages };
        self.emit(Event::CheckpointSaved { checkpoint });
    }

    pub async fn job(&mut self, job: Job) -> Result<(), String> {
        match job {
            Job::Compact => Ok(()),
            Job::BringBack => self.bring_back().await,
            Job::Undo { conversation } => {
                let last = self.history.applied.checked_sub(1);
                let last = last.ok_or("There is nothing to undo.")?;
                // Without a copy of the files, at least the conversation can go back.
                let files = !conversation || self.history.turns[last].files.is_some();
                self.go_back(last, files, conversation).await
            }
            Job::GoBack {
                turn_id,
                files,
                conversation,
            } => {
                let turn = self.history.find(&turn_id);
                let turn = turn.ok_or("That message is no longer part of the conversation.")?;
                self.go_back(turn, files, conversation).await
            }
            Job::Redo => {
                let undone = self.history.undone.as_ref();
                let tree = undone.map(|(tree, _)| tree.clone());
                let restored = self
                    .restore(&tree.ok_or("There is nothing to redo.")?)
                    .await?;
                if !restored.files.is_empty() {
                    let files = restored.files.join(", ");
                    self.notes.push(format!(
                        "The person brought back the changes to files that they had undone. These \
                         files changed: {files}"
                    ));
                }
                self.emit(Event::FilesRestored {
                    files: restored.files,
                    before: restored.before,
                    conversation: false,
                    redo: true,
                    turn_id: None,
                });
                Ok(())
            }
        }
    }

    async fn restore(&self, tree: &str) -> Result<Restored, String> {
        let checkpoints = self.config.checkpoints.as_ref();
        let checkpoints = checkpoints.ok_or("Files are not saved in this session.")?;
        let restored = checkpoints.restore(tree).await;
        restored
            .map_err(|error| format!("The files could not be brought back completely: {error}."))
    }

    /// Goes back to where the session was before one of its turns.
    async fn go_back(
        &mut self,
        turn: usize,
        files: bool,
        conversation: bool,
    ) -> Result<(), String> {
        if !files && !conversation {
            return Ok(());
        }
        self.own_turns.pause();
        let point = &self.history.turns[turn];
        let turn_id = point.turn_id.clone();
        let restored = match (files, &point.files) {
            (false, _) => None,
            (true, Some(tree)) => Some(self.restore(tree).await?),
            (true, None) => return Err("The files from before that turn are not kept.".into()),
        };
        if conversation {
            self.forget_from(&turn_id)?;
            if restored.is_none() && !self.messages.is_empty() {
                let note = "The person took the conversation back to this point. The project's \
                            files stayed as they are now, so they can have changes that you do \
                            not know about.";
                self.notes.push(note.into());
            }
        } else if let Some(restored) = &restored
            && !restored.files.is_empty()
        {
            let since = match self.history.turns.len() - turn {
                1 => "the last turn".to_owned(),
                count => format!("the last {count} turns"),
            };
            let files = restored.files.join(", ");
            self.notes.push(format!(
                "The person brought the project's files back to how they were before {since}. \
                 These files changed: {files}"
            ));
        }
        let (files, before) = match restored {
            Some(restored) => (restored.files, restored.before),
            None => Default::default(),
        };
        self.emit(Event::FilesRestored {
            files,
            before,
            conversation,
            redo: false,
            turn_id: Some(turn_id),
        });
        Ok(())
    }

    /// Takes a turn and all later ones out of the conversation.
    fn forget_from(&mut self, turn_id: &str) -> Result<(), String> {
        let messages = self.shared.hub.go_back(turn_id);
        self.messages = messages.map_err(|error| error.to_string())?;
        self.publish();
        self.steer = Steer::resume(&self.messages);
        self.looks = Looks::default();
        self.used = 0;
        self.notes.clear();
        self.news.forget();
        let told = match self.messages.is_empty() {
            true => {
                let context = &self.config.context;
                let instructions = instructions::load(&self.config.home, &context.root);
                let opening = self.config.opening(&instructions);
                self.opening = Some(opening);
                Some(Mode::default())
            }
            // The message that named the mode may be gone.
            false => None,
        };
        *self.told.lock().unwrap() = told;
        Ok(())
    }
}
