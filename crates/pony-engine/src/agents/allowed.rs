//! Which models may do the work of agents. The user can turn sub-agents off for a model, for example
//! because its server only has room for one conversation.
//!
//! Such a model does no work as an agent, and nobody works next to it on its server. A model on
//! another server can still work for it.

use std::sync::Arc;

use super::{Agents, Base, Role};
use crate::{Server, server::find_server, settings::ModelSettings};

impl Agents {
    /// Whether the thread can start any kind of agent with the model that it has now.
    pub(crate) async fn are_allowed(&self) -> bool {
        let mut models = vec![None];
        for role in &self.roles.all {
            // Most roles have the model of all agents.
            if role.model.is_some() {
                models.push(Some(role));
            }
        }
        for role in models {
            if self.refusal(role).await.is_none() {
                return true;
            }
        }
        false
    }

    /// Why an agent cannot work with its model. The text is for the model that wants to start it.
    pub(super) async fn refusal(&self, role: Option<&Role>) -> Option<String> {
        let base = self.base();
        let main = base.parent.upgrade()?.model().0;
        let own = role.and_then(|role| role.model.as_ref());
        let wanted = own.or(self.model.as_ref()).unwrap_or(&main);
        let off = |name: &str| {
            Some(format!(
                "The person turned sub-agents off for the model {name}. Do this work yourself."
            ))
        };
        if let Some(name) = base.works_alone(wanted).await {
            return off(&name);
        }
        if *wanted == main || !base.share_server(wanted, &main) {
            return None;
        }
        off(&base.works_alone(&main).await?)
    }
}

impl Base {
    fn server<'a>(&'a self, model: &'a str) -> Option<&'a Server> {
        let found = find_server(&self.server, &self.other_servers, &self.models, model);
        found.ok().map(|(server, _)| server)
    }

    fn share_server(&self, one: &str, other: &str) -> bool {
        let servers = self.server(one).zip(self.server(other));
        servers.is_some_and(|(one, other)| Arc::ptr_eq(&one.lane, &other.lane))
    }

    /// The name of the settings that turn sub-agents off for this model, if there are any.
    async fn works_alone(&self, model: &str) -> Option<String> {
        if let Some((name, own)) = ModelSettings::named(&self.models, model) {
            return (own.sub_agents == Some(false)).then(|| name.clone());
        }
        // A name without settings, such as "local", stands for whatever the main server has loaded.
        let mut alone = self
            .models
            .iter()
            .filter(|(name, own)| own.sub_agents == Some(false) && self.share_server(name, model));
        let first = alone.next()?;
        let loaded = self.server.provider.model_file().await?;
        let mut alone = std::iter::once(first).chain(alone);
        let found = alone.find(|(_, own)| own.server.as_ref().is_some_and(|s| s.has(&loaded)));
        found.map(|(name, _)| name.clone())
    }
}
