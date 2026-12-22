//! The Poney engine. All agent work happens here, and clients only send commands and draw events.

mod checkpoints;
mod command;
mod instructions;
pub mod permissions;
mod prompt;
pub mod settings;
mod thread;

pub use checkpoints::Checkpoints;
pub use permissions::{Gate, Rule, Rules};
pub use settings::Settings;
pub use thread::{Approvals, EngineError, Thread, ThreadConfig, Totals};
