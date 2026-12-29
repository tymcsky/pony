//! Which model a session gets if neither the person nor the settings name one.

use pony_local::is_local;
use pony_providers::MODELS;

use super::{Api, Settings};

/// Stands for the model that the main server has loaded. Pony then asks the server what it can do.
const LOADED: &str = "local";

impl Settings {
    /// The model for new sessions, or `None` if the person has to name one.
    pub fn default_model(&self) -> Option<&str> {
        if let Some(model) = &self.model {
            return Some(model);
        }
        match (self.provider, self.base_url.as_deref()) {
            (Api::OpenAi, _) => None,
            // A server on this computer has a model of its own. With the name of a Claude model, Pony
            // would expect the context of Claude, and miss the settings of the real model.
            (Api::Anthropic, Some(url)) if is_local(url) => {
                Some(self.only_model_at(url).unwrap_or(LOADED))
            }
            // Another server can be a gateway to Claude.
            (Api::Anthropic, _) => Some(MODELS[0].id),
        }
    }

    /// The model with settings of its own for this address. If several share it, any could be loaded.
    fn only_model_at(&self, url: &str) -> Option<&str> {
        let same = |other: &str| other.trim_end_matches('/') == url.trim_end_matches('/');
        let mut names = self
            .models
            .iter()
            .filter(|(_, own)| own.base_url.as_deref().is_some_and(same))
            .map(|(name, _)| name.as_str());
        let first = names.next()?;
        names.next().is_none().then_some(first)
    }
}

#[cfg(test)]
mod tests {
    use super::super::ModelSettings;
    use super::*;

    fn at(url: &str) -> Settings {
        Settings {
            base_url: Some(url.into()),
            ..Settings::default()
        }
    }

    fn add(settings: &mut Settings, name: &str, url: &str) {
        let own = ModelSettings {
            base_url: Some(url.into()),
            ..ModelSettings::default()
        };
        settings.models.insert(name.into(), own);
    }

    #[test]
    fn a_local_server_is_not_taken_for_claude() {
        let mut settings = at("http://127.0.0.1:8080");
        assert_eq!(settings.default_model(), Some("local"));
        add(&mut settings, "elsewhere", "http://127.0.0.1:9090");
        assert_eq!(settings.default_model(), Some("local"));
        add(&mut settings, "qwen", "http://127.0.0.1:8080/");
        assert_eq!(settings.default_model(), Some("qwen"));
        // Nobody knows which of the two is loaded.
        add(&mut settings, "other", "http://127.0.0.1:8080");
        assert_eq!(settings.default_model(), Some("local"));
        settings.model = Some("other".into());
        assert_eq!(settings.default_model(), Some("other"));
    }

    #[test]
    fn claude_is_the_default_where_it_can_be() {
        let claude = Some(MODELS[0].id);
        assert_eq!(Settings::default().default_model(), claude);
        assert_eq!(at("https://gateway.example.com").default_model(), claude);
        let open_ai = Settings {
            provider: Api::OpenAi,
            ..Settings::default()
        };
        assert_eq!(open_ai.default_model(), None);
    }
}
