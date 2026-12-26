//! What happened outside of the conversation and that the model has to hear about.

use pony_protocol::{Event, Mode, model::Block};
use tokio_util::sync::CancellationToken;

use super::Worker;
use crate::prompt;

impl Worker {
    /// Whether a sub-agent finished in the background. That starts a turn of its own.
    pub fn has_news(&self) -> bool {
        let agents = self.config.agents.as_ref();
        agents.is_some_and(|agents| agents.has_news())
    }

    /// Waits for the answer of an agent or for what the user writes. Returns whether the turn goes
    /// on, or was stopped.
    pub(super) async fn wait_for_news(&self, cancel: &CancellationToken) -> bool {
        let message = "Waiting for its agents".to_owned();
        self.shared.hub.emit(Event::Activity { message });
        let awaits = || self.config.agents.as_ref().is_some_and(|a| a.awaits_any());
        while self.shared.inputs.lock().unwrap().is_empty() && !self.has_news() && awaits() {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return false,
                () = self.shared.wake.notified() => {}
            }
        }
        true
    }

    /// The answers of sub-agents that finished in the background.
    pub(super) fn take_news(&self) -> Option<Block> {
        let limit = *self.shared.limit.lock().unwrap();
        let max = limit.map_or(usize::MAX, |limit| {
            usize::try_from(limit / 8 * 3).unwrap_or(usize::MAX)
        });
        let agents = self.config.agents.as_ref()?;
        let news = agents.take_news(max);
        if news.is_empty() {
            return None;
        }
        let mut text = format!("<note>\n{}\n</note>", news.join("\n\n"));
        if let Some(rest) = agents.still_working() {
            text.push_str(&format!("\n<note>\n{rest}\n</note>"));
        }
        Some(Block::Text { text })
    }

    /// Tells the model what changed, in front of or after what it gets anyway.
    pub(super) fn take_notes(&mut self) -> Option<Block> {
        let mode = self.shared.gate.mode();
        let changed = self.told.lock().unwrap().replace(mode) != Some(mode);
        // An agent that only looks does so in every mode.
        if changed && !self.shared.gate.is_read_only() {
            self.notes.push(match (&self.config.parent, mode) {
                (Some(_), Mode::Plan) => prompt::AGENT_PLAN_MODE.into(),
                _ => prompt::mode(mode).into(),
            });
        }
        self.notes
            .extend(self.config.context.background.take_ended());
        let errors = self.compiler_news();
        self.notes.extend(errors);
        if self.notes.is_empty() {
            return None;
        }
        let notes = std::mem::take(&mut self.notes).join("\n");
        let text = format!("<note>\n{notes}\n</note>");
        Some(Block::Text { text })
    }
}
