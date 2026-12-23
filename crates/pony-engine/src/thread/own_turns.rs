//! Turns that Pony starts by itself because a background command ended.

use pony_protocol::{NoticeLevel, model::Block};

use super::{Approvals, ThreadConfig, turn::Worker};

/// How many of these turns may follow each other until the user writes again. Otherwise a model that
/// starts a new command each time would go on for ever.
const MAX_IN_A_ROW: usize = 20;

/// How many turns Pony may still start by itself.
#[derive(Default)]
pub struct OwnTurns {
    left: usize,
}

impl OwnTurns {
    /// The user wrote something, so Pony may go on with it.
    pub fn allow(&mut self) {
        self.left = MAX_IN_A_ROW;
    }

    /// The user stopped or took back the work, or it failed. It waits for the user now.
    pub fn pause(&mut self) {
        self.left = 0;
    }

    /// Uses one of them up. Returns whether there was one.
    pub fn take(&mut self) -> bool {
        let is_allowed = self.left > 0;
        self.left = self.left.saturating_sub(1);
        is_allowed
    }
}

/// Whether the session goes on by itself. Without a user it is over after its turn, and a sub-agent
/// has given its answer by then.
pub fn are_possible(config: &ThreadConfig) -> bool {
    config.approvals == Approvals::Ask && config.parent.is_none()
}

impl Worker {
    /// Whether a command ended that the model has to hear about now.
    pub fn goes_on(&self) -> bool {
        self.own_turns.left > 0
            && are_possible(&self.config)
            && !self.messages.is_empty()
            && self.config.context.background.has_news()
    }

    /// What such a turn begins with. `None` if there is another reason for the turn.
    pub fn begin_own_turn(&mut self) -> Option<Block> {
        if !self.shared.inputs.lock().unwrap().is_empty() || !self.goes_on() {
            return None;
        }
        self.own_turns.take();
        if self.own_turns.left == 0 {
            let message = format!(
                "Pony went on by itself {MAX_IN_A_ROW} times in a row. After this, it waits until \
                 you write."
            );
            self.shared.hub.notice(NoticeLevel::Info, message);
        }
        let ended = self.config.context.background.take_ended().join("\n");
        let text = format!(
            "<note>\n{ended}\nThe person has not written anything. If you were waiting for this, look \
             at the output with background_output and go on with the work. If not, only say in a \
             sentence what ended.\n</note>"
        );
        Some(Block::Text { text })
    }
}
