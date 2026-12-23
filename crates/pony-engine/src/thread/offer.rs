//! What each request starts with: the system prompt and the tools. They are saved with the session
//! and stay the same, so that the server need not read the conversation again. Only the part about
//! agents is left out while the model works without them.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use pony_protocol::model::ToolSpec;

use super::turn::Worker;
use crate::{Agents, agents::TOOL_NAMES, prompt};

pub struct Offer {
    pub system: String,
    pub tools: Vec<ToolSpec>,
}

pub struct Offers {
    all: Arc<Offer>,
    without_agents: Arc<Offer>,
    has_agents: AtomicBool,
}

impl Offers {
    pub fn new(system: String, tools: Vec<ToolSpec>) -> Self {
        let others = tools
            .iter()
            .filter(|tool| !TOOL_NAMES.contains(&&*tool.name));
        Offers {
            without_agents: Arc::new(Offer {
                system: prompt::without_agents(&system),
                tools: others.cloned().collect(),
            }),
            all: Arc::new(Offer { system, tools }),
            has_agents: AtomicBool::new(true),
        }
    }

    /// Returns whether that is new.
    pub fn set_agents(&self, has_agents: bool) -> bool {
        self.has_agents.swap(has_agents, Ordering::Relaxed) != has_agents
    }

    pub fn has_agents(&self) -> bool {
        self.has_agents.load(Ordering::Relaxed)
    }

    pub fn now(&self) -> Arc<Offer> {
        match self.has_agents() {
            true => self.all.clone(),
            false => self.without_agents.clone(),
        }
    }
}

impl Worker {
    /// The agents, unless the model works without them.
    pub fn agents(&self) -> Option<&Arc<Agents>> {
        let agents = self.config.agents.as_ref();
        agents.filter(|_| self.offers.has_agents())
    }

    /// Finds out whether the current model works with agents, and tells it if that is new.
    pub async fn check_agents(&mut self) {
        let Some(agents) = self.config.agents.clone() else {
            return;
        };
        let are_allowed = agents.are_allowed().await;
        if !self.offers.set_agents(are_allowed) {
            return;
        }
        if !are_allowed {
            self.steer.works_alone();
        }
        // The first message comes with what counts then.
        if !self.messages.is_empty() {
            self.notes.push(match are_allowed {
                true => {
                    let at_once = prompt::at_once(agents.at_once().await);
                    format!("{}{at_once}", prompt::AGENTS_AGAIN)
                }
                false => prompt::NO_AGENTS.into(),
            });
        }
    }
}
