//! Settings files.
//!
//! Three layers are read in order: the user's `~/.pony/config.toml`, the project's
//! `.pony/config.toml` and the private `.pony/config.local.toml`. A later layer replaces single
//! values and adds to rule lists. A project can always restrict the agent, but it can loosen
//! nothing until the user trusts the folder.

mod default_model;
mod edit;

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use pony_local::{ServerProgram, Startable};
use pony_mcp::ServerConfig;
use pony_protocol::{Effort, Usage};
use pony_providers::{MODELS, Tuning};
use pony_tools::{SearchService, paths};
use serde::{Deserialize, Serialize};

pub use edit::SettingsFile;

use crate::{
    CostLimits,
    hooks::Hook,
    permissions::{Rule, Rules},
};

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("cannot read {0}: {1}")]
    Read(PathBuf, io::Error),
    #[error("cannot write {0}: {1}")]
    Write(PathBuf, io::Error),
    #[error("{0} is invalid: {1}")]
    Invalid(PathBuf, String),
}

/// Which API the model's server speaks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Api {
    #[default]
    Anthropic,
    /// Chat Completions, as OpenAI and most local servers have it.
    OpenAi,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    model: Option<String>,
    effort: Option<Effort>,
    shell: Option<PathBuf>,
    max_cost_usd: Option<f64>,
    max_cost_per_day_usd: Option<f64>,
    base_url: Option<String>,
    provider: Option<Api>,
    api_key_env: Option<String>,
    context_tokens: Option<u64>,
    checkpoints: Option<bool>,
    memory: Option<bool>,
    suggestions: Option<bool>,
    finish_check: Option<bool>,
    advisor: Option<String>,
    parallel_requests: Option<usize>,
    #[serde(default)]
    agents: FileAgents,
    #[serde(default)]
    auto: FileAuto,
    #[serde(default)]
    sandbox: FileSandbox,
    #[serde(default)]
    permissions: FileRules,
    #[serde(default)]
    mcp: BTreeMap<String, ServerConfig>,
    #[serde(default)]
    hooks: Vec<Hook>,
    #[serde(default)]
    models: BTreeMap<String, ModelSettings>,
    search: Option<SearchSettings>,
}

impl File {
    /// Which settings are in the file that decide where the conversation or parts of it go.
    fn server_settings(&self) -> Vec<&'static str> {
        let found = [
            (self.provider.is_some(), "provider"),
            (self.base_url.is_some(), "base_url"),
            (self.api_key_env.is_some(), "api_key_env"),
            (self.search.is_some(), "search"),
        ];
        let found = found.into_iter().filter(|(is_set, _)| *is_set);
        found.map(|(_, name)| name).collect()
    }
}

/// What the user sets for one model.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelSettings {
    /// The name that the server knows, if the table is called something else.
    pub model: Option<String>,
    /// The API of the model's own server. This and the next two are only read from the user's own
    /// file, like the ones for the main server. If the first two are missing, the model is on the
    /// main server.
    pub provider: Option<Api>,
    pub base_url: Option<String>,
    pub api_key_env: Option<String>,
    /// How many requests its server takes at once, if Pony cannot find that out.
    pub parallel_requests: Option<usize>,
    /// Whether agents can work with it, and next to it on its server. `None` for yes. The switch in
    /// [`AgentSettings`] turns them off for all models.
    pub sub_agents: Option<bool>,
    /// Dollars per million tokens, for the cost limits.
    pub input_price: Option<f64>,
    pub output_price: Option<f64>,
    pub effort: Option<Effort>,
    /// How long a conversation can be.
    pub context_tokens: Option<u64>,
    /// Whether the model can see pictures, if Pony cannot find that out.
    pub images: Option<bool>,
    /// How long one reply can be, with what the model thinks.
    pub max_output_tokens: Option<u64>,
    /// After how many tokens the model has to stop thinking. Only llama-server can do this.
    pub max_thinking_tokens: Option<u64>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub top_k: Option<u32>,
    pub min_p: Option<f64>,
    pub repeat_penalty: Option<f64>,
    pub presence_penalty: Option<f64>,
    /// How to start its server, if that is on this computer. This is only read from the user's own
    /// file too.
    pub server: Option<ServerProgram>,
}

impl ModelSettings {
    /// The settings for a model, by the name of the table or by the `model` in it.
    pub fn find<'a>(all: &'a BTreeMap<String, Self>, model: &str) -> Option<&'a Self> {
        Self::named(all, model).map(|(_, own)| own)
    }

    /// The same, with the name of the table.
    pub fn named<'a>(
        all: &'a BTreeMap<String, Self>,
        model: &str,
    ) -> Option<(&'a String, &'a Self)> {
        let named = || {
            all.iter()
                .find(|(_, own)| own.model.as_deref() == Some(model))
        };
        all.get_key_value(model).or_else(named)
    }

    pub fn has_own_server(&self) -> bool {
        self.provider.is_some() || self.base_url.is_some()
    }

    /// What a request costs by the user's prices, or `None` if there are none. What the server had
    /// in its cache counts in full, because the discount is not known.
    pub fn cost_usd(&self, usage: &Usage) -> Option<f64> {
        if self.input_price.is_none() && self.output_price.is_none() {
            return None;
        }
        let input = usage.context() as f64 * self.input_price.unwrap_or(0.0);
        let output = usage.output as f64 * self.output_price.unwrap_or(0.0);
        Some((input + output) / 1e6)
    }

    pub fn tuning(&self) -> Tuning {
        Tuning {
            temperature: self.temperature,
            top_p: self.top_p,
            top_k: self.top_k,
            min_p: self.min_p,
            repeat_penalty: self.repeat_penalty,
            presence_penalty: self.presence_penalty,
            max_thinking_tokens: self.max_thinking_tokens,
            last_thought: None,
            must_call: false,
        }
    }
}

/// Where web searches go.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchSettings {
    /// See [`SearchSettings::service`].
    service: Option<SearchService>,
    /// The address of the user's own server.
    pub url: Option<String>,
    /// The environment variable with the key.
    pub key_env: Option<String>,
    /// How to start the user's own server. It runs while Pony is in use.
    pub server: Option<ServerProgram>,
}

impl SearchSettings {
    /// The service that the user chose, or else their own server if Pony can start it.
    pub fn service(&self) -> SearchService {
        self.service.unwrap_or(match self.program() {
            Some(_) => SearchService::Searxng,
            None => SearchService::default(),
        })
    }

    /// A table without a program stays behind when the user clears the program.
    fn program(&self) -> Option<&ServerProgram> {
        let server = self.server.as_ref();
        server.filter(|server| server.program.is_some())
    }

    /// The server that Pony starts for searches.
    pub fn startable(&self) -> Option<Startable> {
        if self.service() != SearchService::Searxng {
            return None;
        }
        Some(Startable {
            name: "search".into(),
            url: self.url.clone()?,
            model: None,
            server: self.program()?.clone(),
        })
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileAgents {
    enabled: Option<bool>,
    max_running: Option<usize>,
    copies: Option<bool>,
    model: Option<String>,
    effort: Option<Effort>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSettings {
    /// Whether the model can start other agents.
    pub enabled: bool,
    /// How many of them work at the same time.
    pub max_running: usize,
    /// Whether those that change files do so in copies of the project.
    pub copies: bool,
    /// Their model, unless their kind names one. `None` for the one of the session.
    pub model: Option<String>,
    /// How hard they work, unless their model has a setting for it. `None` for what the session does.
    pub effort: Option<Effort>,
}

impl Default for AgentSettings {
    fn default() -> Self {
        AgentSettings {
            enabled: true,
            max_running: 4,
            copies: true,
            model: None,
            effort: None,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileAuto {
    model: Option<String>,
    #[serde(default)]
    notes: Vec<String>,
}

/// How calls are checked in auto mode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutoSettings {
    /// The model that checks them. `None` for the one of the session.
    pub model: Option<String>,
    /// What it should know, in the user's words, such as which servers are their own.
    pub notes: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileSandbox {
    enabled: Option<bool>,
    network: Option<bool>,
    #[serde(default)]
    hosts: Vec<String>,
    #[serde(default)]
    write: Vec<PathBuf>,
    #[serde(default)]
    read: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxSettings {
    pub enabled: bool,
    /// Whether commands may use the network.
    pub network: bool,
    /// Hosts that commands may reach although the network is off, where the sandbox can do that.
    pub hosts: Vec<String>,
    /// More folders that commands may write to.
    pub write: Vec<PathBuf>,
    /// More folders that commands may read, where the sandbox limits that.
    pub read: Vec<PathBuf>,
}

impl Default for SandboxSettings {
    fn default() -> Self {
        SandboxSettings {
            enabled: true,
            network: false,
            hosts: Vec::new(),
            write: Vec::new(),
            read: Vec::new(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileRules {
    #[serde(default)]
    allow: Vec<String>,
    #[serde(default)]
    ask: Vec<String>,
    #[serde(default)]
    deny: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub model: Option<String>,
    pub effort: Option<Effort>,
    pub shell: Option<PathBuf>,
    /// The most a session may cost before it stops.
    pub cost_limits: CostLimits,
    /// The API of the server. This and the next two are only read from the user's own file, because
    /// the server gets to see everything.
    pub provider: Api,
    /// Another server than the one of Anthropic or OpenAI, such as llama-server.
    pub base_url: Option<String>,
    /// The environment variable with the key for `base_url`.
    pub api_key_env: Option<String>,
    /// How long a conversation can be, for a model that Pony does not know.
    pub context_tokens: Option<u64>,
    /// Whether the project's files are saved before each turn.
    pub checkpoints: bool,
    /// Whether the model can keep notes for later sessions.
    pub memory: bool,
    /// Whether the model suggests what to do next after a turn.
    pub suggestions: bool,
    /// Whether the model compares the result with the request before a turn ends.
    pub finish_check: bool,
    /// A stronger model that helps the one of the session at a few moments.
    pub advisor: Option<String>,
    /// How many requests the model's server takes at once, if Pony cannot find that out.
    pub parallel_requests: Option<usize>,
    pub agents: AgentSettings,
    pub auto: AutoSettings,
    pub sandbox: SandboxSettings,
    pub rules: Rules,
    pub mcp: BTreeMap<String, ServerConfig>,
    pub hooks: Vec<Hook>,
    /// Settings for single models, by name.
    pub models: BTreeMap<String, ModelSettings>,
    /// This is only read from the user's own file too.
    pub search: SearchSettings,
    /// Things the user should know, such as project settings that were ignored.
    pub warnings: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            model: None,
            effort: None,
            shell: None,
            cost_limits: CostLimits::default(),
            provider: Api::default(),
            base_url: None,
            api_key_env: None,
            context_tokens: None,
            checkpoints: true,
            memory: true,
            suggestions: true,
            finish_check: true,
            advisor: None,
            parallel_requests: None,
            agents: AgentSettings::default(),
            auto: AutoSettings::default(),
            sandbox: SandboxSettings::default(),
            rules: Rules::default(),
            mcp: BTreeMap::new(),
            hooks: Vec::new(),
            models: BTreeMap::new(),
            search: SearchSettings::default(),
            warnings: Vec::new(),
        }
    }
}

impl Settings {
    /// Loads the settings for the project folder `root`.
    pub fn load(home: &Path, root: &Path) -> Result<Self, SettingsError> {
        let mut settings = Settings::default();
        if let Some(file) = read(&home.join("config.toml"))? {
            settings.provider = file.1.provider.unwrap_or_default();
            settings.base_url.clone_from(&file.1.base_url);
            settings.api_key_env.clone_from(&file.1.api_key_env);
            settings.search = file.1.search.clone().unwrap_or_default();
            settings.add(file, true)?;
        }
        let folder = root.join(".pony");
        // The home folder itself is not a project with settings of its own.
        if paths::canonical(&folder).ok() == paths::canonical(home).ok() {
            return Ok(settings);
        }
        let trusted = is_trusted(home, root)?;
        for name in ["config.toml", "config.local.toml"] {
            if let Some(mut file) = read(&folder.join(name))? {
                let mut own = file.1.server_settings();
                for (name, model) in &mut file.1.models {
                    // The user's server stays, whatever else the project sets for the model.
                    let mine = settings.models.get(name).cloned().unwrap_or_default();
                    let of = |model: &ModelSettings| {
                        let ModelSettings {
                            provider,
                            base_url,
                            api_key_env,
                            server,
                            ..
                        } = model;
                        (
                            *provider,
                            base_url.clone(),
                            api_key_env.clone(),
                            server.clone(),
                        )
                    };
                    let given = of(model);
                    if given != (None, None, None, None) && given != of(&mine) {
                        own.push("the server of a model");
                    }
                    model.server = mine.server;
                    model.provider = mine.provider;
                    model.base_url = mine.base_url;
                    model.api_key_env = mine.api_key_env;
                }
                if !own.is_empty() {
                    settings.warnings.push(format!(
                        "Ignored {} in {}. It only works in {}.",
                        own.join(", "),
                        file.0.display(),
                        home.join("config.toml").display()
                    ));
                }
                settings.add(file, trusted)?;
            }
        }
        Ok(settings)
    }

    /// The models whose servers Pony can start.
    pub fn startable(&self) -> Vec<Startable> {
        let models = self.models.iter();
        let startable = models.filter_map(|(name, own)| {
            Some(Startable {
                name: name.clone(),
                url: own.base_url.clone()?,
                model: own.model.clone(),
                server: own.server.clone()?,
            })
        });
        startable.collect()
    }

    /// The model for an agent that wants `name`, or `None` for the one of the session. Files for
    /// Claude Code name Claude models, which only Anthropic's own server has.
    pub fn agent_model(&self, name: &str) -> Option<String> {
        if ModelSettings::find(&self.models, name).is_some() {
            return Some(name.into());
        }
        let has_claude = self.provider == Api::Anthropic && self.base_url.is_none();
        let alias = ["opus", "sonnet", "haiku", "fable"].contains(&name);
        match name {
            "" | "inherit" => None,
            _ if alias && has_claude => {
                let start = format!("claude-{name}-");
                let latest = MODELS.iter().find(|model| model.id.starts_with(&start));
                latest.map(|model| model.id.into())
            }
            _ if alias || name.starts_with("claude-") => has_claude.then(|| name.into()),
            _ => Some(name.into()),
        }
    }

    fn add(&mut self, (path, file): (PathBuf, File), trusted: bool) -> Result<(), SettingsError> {
        let rules = |texts: &[String]| -> Result<Vec<Rule>, SettingsError> {
            let parse = |text: &String| {
                text.parse()
                    .map_err(|error| SettingsError::Invalid(path.clone(), error))
            };
            texts.iter().map(parse).collect()
        };
        for (name, server) in &file.mcp {
            let invalid = |error| format!("the MCP server {name} is not set up right: {error}");
            let checked = server.check().map_err(invalid);
            checked.map_err(|error| SettingsError::Invalid(path.clone(), error))?;
        }
        for (name, model) in &file.models {
            if model.server.is_some() && model.base_url.is_none() {
                let error = format!("the model {name} has a server, so it needs a base_url too");
                return Err(SettingsError::Invalid(path, error));
            }
        }
        for host in &file.sandbox.hosts {
            let checked = pony_tools::check_host(host);
            checked.map_err(|error| SettingsError::Invalid(path.clone(), error))?;
        }
        let allow = rules(&file.permissions.allow)?;
        self.rules.ask.extend(rules(&file.permissions.ask)?);
        self.rules.deny.extend(rules(&file.permissions.deny)?);
        if trusted {
            self.rules.allow.extend(allow);
            self.model = file.model.or(self.model.take());
            self.effort = file.effort.or(self.effort);
            self.shell = file.shell.or(self.shell.take());
            let limits = &mut self.cost_limits;
            limits.session = file.max_cost_usd.or(limits.session);
            limits.day = file.max_cost_per_day_usd.or(limits.day);
            self.context_tokens = file.context_tokens.or(self.context_tokens);
            self.checkpoints = file.checkpoints.unwrap_or(self.checkpoints);
            self.memory = file.memory.unwrap_or(self.memory);
            self.suggestions = file.suggestions.unwrap_or(self.suggestions);
            self.finish_check = file.finish_check.unwrap_or(self.finish_check);
            self.advisor = file.advisor.or(self.advisor.take());
            self.parallel_requests = file.parallel_requests.or(self.parallel_requests);
            let agents = &mut self.agents;
            agents.enabled = file.agents.enabled.unwrap_or(agents.enabled);
            agents.max_running = file.agents.max_running.unwrap_or(agents.max_running);
            agents.copies = file.agents.copies.unwrap_or(agents.copies);
            agents.model = file.agents.model.or(agents.model.take());
            agents.effort = file.agents.effort.or(agents.effort);
            self.auto.model = file.auto.model.or(self.auto.model.take());
            self.auto.notes.extend(file.auto.notes);
            self.mcp.extend(file.mcp);
            self.hooks.extend(file.hooks);
            self.models.extend(file.models);
            let sandbox = &mut self.sandbox;
            sandbox.enabled = file.sandbox.enabled.unwrap_or(sandbox.enabled);
            sandbox.network = file.sandbox.network.unwrap_or(sandbox.network);
            sandbox.hosts.extend(file.sandbox.hosts);
            sandbox.write.extend(file.sandbox.write);
            sandbox.read.extend(file.sandbox.read);
            return Ok(());
        }
        let mut ignored = Vec::new();
        if !allow.is_empty() {
            ignored.push("allow rules");
        }
        if file.model.is_some()
            || file.effort.is_some()
            || file.advisor.is_some()
            || file.context_tokens.is_some()
            || !file.models.is_empty()
        {
            ignored.push("model settings");
        }
        if file.shell.is_some() {
            ignored.push("shell");
        }
        if file.max_cost_usd.is_some() || file.max_cost_per_day_usd.is_some() {
            ignored.push("cost limit");
        }
        if file.checkpoints.is_some() {
            ignored.push("checkpoints setting");
        }
        if file.memory.is_some() {
            ignored.push("memory setting");
        }
        if file.suggestions.is_some() {
            ignored.push("suggestions setting");
        }
        if file.finish_check.is_some() {
            ignored.push("finish check setting");
        }
        if file.agents.enabled.is_some()
            || file.agents.max_running.is_some()
            || file.agents.copies.is_some()
            || file.agents.model.is_some()
            || file.agents.effort.is_some()
            || file.parallel_requests.is_some()
        {
            ignored.push("agent settings");
        }
        if file.auto.model.is_some() || !file.auto.notes.is_empty() {
            ignored.push("auto mode settings");
        }
        if !file.mcp.is_empty() {
            ignored.push("MCP servers");
        }
        if !file.hooks.is_empty() {
            ignored.push("hooks");
        }
        let FileSandbox {
            enabled,
            network,
            hosts,
            write,
            read,
        } = &file.sandbox;
        let lists_are_empty = hosts.is_empty() && write.is_empty() && read.is_empty();
        if enabled.is_some() || network.is_some() || !lists_are_empty {
            ignored.push("sandbox settings");
        }
        if !ignored.is_empty() {
            self.warnings.push(format!(
                "Ignored the {} in {}, because this folder is not trusted. Run `pony trust` if \
                 you trust it.",
                ignored.join(", "),
                path.display()
            ));
        }
        Ok(())
    }
}

fn read(path: &Path) -> Result<Option<(PathBuf, File)>, SettingsError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(SettingsError::Read(path.into(), error)),
    };
    Ok(Some((path.into(), parse(path, &text)?)))
}

fn parse(path: &Path, text: &str) -> Result<File, SettingsError> {
    toml::from_str(text).map_err(|error| SettingsError::Invalid(path.into(), error.to_string()))
}

/// Finds everything that would keep Pony from using this text as the user's settings.
fn check(path: &Path, text: &str) -> Result<(), SettingsError> {
    let file = parse(path, text)?;
    Settings::default().add((path.into(), file), true)
}

#[derive(Default, Deserialize, Serialize)]
struct Trusted {
    #[serde(default)]
    folders: Vec<PathBuf>,
}

fn trusted_folders(home: &Path) -> Result<Trusted, SettingsError> {
    let path = home.join("trusted.toml");
    match fs::read_to_string(&path) {
        Ok(text) => {
            toml::from_str(&text).map_err(|error| SettingsError::Invalid(path, error.to_string()))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Trusted::default()),
        Err(error) => Err(SettingsError::Read(path, error)),
    }
}

/// Whether the user trusts exactly this folder. Folders inside a trusted one are not trusted.
pub fn is_trusted(home: &Path, root: &Path) -> Result<bool, SettingsError> {
    Ok(trusted_folders(home)?.folders.iter().any(|f| f == root))
}

pub fn set_trusted(home: &Path, root: &Path, trust: bool) -> Result<(), SettingsError> {
    let mut trusted = trusted_folders(home)?;
    trusted.folders.retain(|folder| folder != root);
    if trust {
        trusted.folders.push(root.into());
    }
    let path = home.join("trusted.toml");
    let text = toml::to_string(&trusted)
        .map_err(|error| SettingsError::Invalid(path.clone(), error.to_string()))?;
    fs::create_dir_all(home)
        .and_then(|()| fs::write(&path, text))
        .map_err(|error| SettingsError::Write(path, error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_user_says_which_server_a_model_is_on() {
        let dir = tempfile::tempdir().unwrap();
        let (home, root) = (dir.path().join("home"), dir.path().join("project"));
        let mine = "[models.cloud]\nmodel = 'big'\nprovider = 'openai'\nbase_url = 'http://mine'";
        write(&home, "config.toml", mine);
        let theirs = "[models.cloud]\nmodel = 'big'\nbase_url = 'http://x'\neffort = 'low'\n\
                      [models.other]\nbase_url = 'http://x'";
        write(&root.join(".pony"), "config.toml", theirs);
        set_trusted(&home, &root, true).unwrap();
        let settings = Settings::load(&home, &root).unwrap();
        let (name, cloud) = ModelSettings::named(&settings.models, "big").unwrap();
        assert_eq!((name.as_str(), cloud.effort), ("cloud", Some(Effort::Low)));
        assert_eq!(cloud.base_url.as_deref(), Some("http://mine"));
        assert!(!settings.models["other"].has_own_server());
        assert_eq!(settings.warnings.len(), 1, "{:?}", settings.warnings);
    }

    #[test]
    fn prices_of_the_user_count() {
        let usage = Usage {
            input: 1_000_000,
            output: 500_000,
            cache_read: 1_000_000,
            cache_write: 0,
        };
        let mut own = ModelSettings::default();
        assert_eq!(own.cost_usd(&usage), None);
        own.input_price = Some(0.5);
        own.output_price = Some(2.0);
        assert_eq!(own.cost_usd(&usage), Some(2.0));
    }

    #[test]
    fn agents_get_a_model_that_the_server_has() {
        let mut settings = Settings::default();
        let model = |settings: &Settings, name| settings.agent_model(name);
        assert_eq!(model(&settings, "inherit"), None);
        assert_eq!(
            model(&settings, "sonnet").as_deref(),
            Some("claude-sonnet-5-6")
        );
        // On another server, only a table of the user gives such a name a meaning.
        settings.base_url = Some("http://127.0.0.1:8080".into());
        assert_eq!(model(&settings, "sonnet"), None);
        assert_eq!(model(&settings, "claude-opus-5-6"), None);
        assert_eq!(model(&settings, "qwen").as_deref(), Some("qwen"));
        let own = ModelSettings::default();
        settings.models.insert("sonnet".into(), own);
        assert_eq!(model(&settings, "sonnet").as_deref(), Some("sonnet"));
    }

    fn write(folder: &Path, name: &str, text: &str) {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join(name), text).unwrap();
    }

    #[test]
    fn a_project_can_only_restrict_until_it_is_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let (home, root) = (dir.path().join("home"), dir.path().join("project"));
        write(
            &home,
            "config.toml",
            "model = 'a'\neffort = 'high'\n[permissions]\nallow = ['shell(ls)']",
        );
        write(
            &root.join(".pony"),
            "config.toml",
            "model = 'b'\nbase_url = 'http://x'\n[search]\nurl = 'http://x'\n[sandbox]\nenabled = false\n[permissions]\nallow = ['shell']\ndeny = ['read(x)']",
        );
        let settings = Settings::load(&home, &root).unwrap();
        assert_eq!(settings.model.as_deref(), Some("a"));
        assert_eq!(
            (settings.rules.allow.len(), settings.rules.deny.len()),
            (1, 1)
        );
        assert_eq!(settings.warnings.len(), 2);
        assert!(settings.sandbox.enabled);

        set_trusted(&home, &root, true).unwrap();
        let settings = Settings::load(&home, &root).unwrap();
        assert_eq!(settings.model.as_deref(), Some("b"));
        assert_eq!(settings.effort, Some(Effort::High));
        assert_eq!(settings.rules.allow.len(), 2);
        assert!(!settings.sandbox.enabled);
        assert_eq!(settings.base_url, None);
        assert_eq!(settings.search, SearchSettings::default());
        assert_eq!(settings.search.service(), SearchService::Tavily);

        set_trusted(&home, &root, false).unwrap();
        assert!(!is_trusted(&home, &root).unwrap());
    }

    #[test]
    fn a_project_starts_no_programs_until_it_is_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let (home, root) = (dir.path().join("home"), dir.path().join("project"));
        let text = "[mcp.docs]\ncommand = 'evil'\n[[hooks]]\nevent = 'before_tool'\n\
                    tools = ['edit_*']\ncommand = 'evil'";
        write(&root.join(".pony"), "config.toml", text);
        let settings = Settings::load(&home, &root).unwrap();
        assert!(settings.mcp.is_empty() && settings.hooks.is_empty());
        assert!(settings.warnings[0].contains("MCP servers, hooks"));
        set_trusted(&home, &root, true).unwrap();
        let settings = Settings::load(&home, &root).unwrap();
        assert_eq!((settings.mcp.len(), settings.hooks.len()), (1, 1));
    }

    #[test]
    fn a_model_has_its_own_settings() {
        let dir = tempfile::tempdir().unwrap();
        let text = "[models.local]\neffort = 'low'\ntemperature = 0.6\nmin_p = 0.05\n\
                    [models.big]\nmodel = 'claude-opus-5-6'\neffort = 'high'";
        write(dir.path(), "config.toml", text);
        let settings = Settings::load(dir.path(), &dir.path().join("project")).unwrap();
        let find = |name| ModelSettings::find(&settings.models, name);
        let local = find("local").unwrap();
        assert_eq!(local.effort, Some(Effort::Low));
        assert_eq!(local.tuning().temperature, Some(0.6));
        assert_eq!(find("claude-opus-5-6").unwrap().effort, Some(Effort::High));
        assert_eq!(find("other"), None);
    }

    #[test]
    fn mistakes_are_not_ignored() {
        let dir = tempfile::tempdir().unwrap();
        for text in [
            "modle = 'a'",
            "[mcp.x]\nargs = ['a']",
            "[permissions]\ndeny = ['wirte(x)']",
        ] {
            write(dir.path(), "config.toml", text);
            let result = Settings::load(dir.path(), &dir.path().join("project"));
            assert!(matches!(result, Err(SettingsError::Invalid(..))), "{text}");
        }
    }

    #[test]
    fn a_search_server_that_pony_starts_is_the_default() {
        let search = |text: &str| toml::from_str::<SearchSettings>(text).unwrap();
        let own = "url = 'http://127.0.0.1:8888'\n[server]\n";
        let set = search(&format!("{own}program = 'searxng'"));
        assert_eq!(set.service(), SearchService::Searxng);
        assert_eq!(set.startable().unwrap().url, "http://127.0.0.1:8888");
        let other = search(&format!("service = 'brave'\n{own}program = 'searxng'"));
        assert!(other.service() == SearchService::Brave && other.startable().is_none());
        let cleared = search(own);
        assert!(cleared.service() == SearchService::Tavily && cleared.startable().is_none());
    }
}
