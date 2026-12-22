//! The Poney engine. All agent work happens here, and clients only send commands and draw events.

mod command;
mod instructions;
pub mod permissions;
mod prompt;
pub mod settings;
mod thread;

pub use permissions::{Gate, Rule, Rules};
pub use settings::Settings;
pub use thread::{Approvals, EngineError, Thread, ThreadConfig, Totals};
