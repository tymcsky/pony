//! What each request starts with: the system prompt and the tools. They are saved with the session
//! and stay the same, so that the server need not read the conversation again. Only the part about
//! agents is left out while the model works without them, and another version of Pony describes its
//! tools anew.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use pony_protocol::model::ToolSpec;
use pony_tools::Tool;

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

/// Another version of Pony may have saved the session. Its tools stay, but the model has to know how
/// they work now. If nothing changed, the server need not read the conversation again.
pub fn describe_again(specs: &mut [ToolSpec], tools: &[Arc<dyn Tool>]) {
    for now in tools.iter().map(|tool| tool.spec()) {
        if let Some(spec) = specs.iter_mut().find(|spec| spec.name == now.name) {
            *spec = now;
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

#[cfg(test)]
mod tests {
    use pony_tools::{Shell, builtin};

    use super::*;

    #[test]
    fn a_resumed_session_describes_its_tools_as_they_are_now() {
        let tools = builtin(&Shell::detect(), None);
        let now: Vec<_> = tools.iter().map(|tool| tool.spec()).collect();
        let mut saved = vec![now[1].clone(), now[0].clone()];
        saved[0].description = "As it was in an older version".into();
        saved.push(ToolSpec {
            name: "gone".into(),
            ..now[0].clone()
        });
        describe_again(&mut saved, &tools);
        // The order stays, no tool is added, and one that no longer exists is left alone.
        let names: Vec<_> = saved.iter().map(|spec| &*spec.name).collect();
        assert_eq!(names, [&*now[1].name, &*now[0].name, "gone"]);
        assert_eq!(saved[0].description, now[1].description);
    }
}
