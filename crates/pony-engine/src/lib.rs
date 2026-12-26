//! The Pony engine. All agent work happens here, and clients only send commands and draw events.

mod agents;
mod attachments;
mod checkpoints;
mod command;
mod habits;
pub mod hooks;
mod instructions;
mod lane;
mod memory;
pub mod permissions;
mod powershell;
mod projects;
mod prompt;
mod roles;
mod server;
pub mod settings;
mod skills;
mod spending;
mod thread;
mod worktree;

pub use agents::Agents;
pub use checkpoints::Checkpoints;
pub use lane::Lane;
pub use memory::{Memory, Remember};
pub use permissions::{Gate, Rule, Rules};
pub use projects::{Projects, SaveArtifact, SessionProject};
pub use roles::{Role, Roles, delete_agent, save_agent};
pub use server::{OtherServers, Server};
pub use settings::{Settings, SettingsFile};
pub use skills::{Skill, Skills, UseSkill};
pub use spending::CostLimits;
pub use thread::{Approvals, EngineError, Parent, Thread, ThreadConfig, ThreadLink, Totals};
pub use worktree::ProjectCopy;
