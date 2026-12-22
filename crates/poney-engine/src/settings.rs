//! Settings files.
//!
//! Three layers are read in order: the user's `~/.poney/config.toml`, the project's
//! `.poney/config.toml` and the private `.poney/config.local.toml`. A later layer replaces single
//! values and adds to rule lists. A project can always restrict the agent, but it can loosen
//! nothing until the user trusts the folder.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use poney_protocol::Effort;
use poney_tools::paths;
use serde::{Deserialize, Serialize};

use crate::permissions::{Rule, Rules};

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("cannot read {0}: {1}")]
    Read(PathBuf, io::Error),
    #[error("cannot write {0}: {1}")]
    Write(PathBuf, io::Error),
    #[error("{0} is invalid: {1}")]
    Invalid(PathBuf, String),
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    model: Option<String>,
    effort: Option<Effort>,
    shell: Option<PathBuf>,
    max_cost_usd: Option<f64>,
    base_url: Option<String>,
    context_tokens: Option<u64>,
    checkpoints: Option<bool>,
    #[serde(default)]
    sandbox: FileSandbox,
    #[serde(default)]
    permissions: FileRules,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileSandbox {
    enabled: Option<bool>,
    network: Option<bool>,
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
    pub max_cost_usd: Option<f64>,
    /// Another server with the Anthropic API, such as llama-server. It is only read from the user's
    /// own file, because the server gets to see everything.
    pub base_url: Option<String>,
    /// How long a conversation can be, for a model that Poney does not know.
    pub context_tokens: Option<u64>,
    /// Whether the project's files are saved before each turn.
    pub checkpoints: bool,
    pub sandbox: SandboxSettings,
    pub rules: Rules,
    /// Things the user should know, such as project settings that were ignored.
    pub warnings: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            model: None,
            effort: None,
            shell: None,
            max_cost_usd: None,
            base_url: None,
            context_tokens: None,
            checkpoints: true,
            sandbox: SandboxSettings::default(),
            rules: Rules::default(),
            warnings: Vec::new(),
        }
    }
}

impl Settings {
    /// Loads the settings for the project folder `root`.
    pub fn load(home: &Path, root: &Path) -> Result<Self, SettingsError> {
        let mut settings = Settings::default();
        if let Some(file) = read(&home.join("config.toml"))? {
            settings.base_url.clone_from(&file.1.base_url);
            settings.add(file, true)?;
        }
        let folder = root.join(".poney");
        // The home folder itself is not a project with settings of its own.
        if paths::canonical(&folder).ok() == paths::canonical(home).ok() {
            return Ok(settings);
        }
        let trusted = is_trusted(home, root)?;
        for name in ["config.toml", "config.local.toml"] {
            if let Some(file) = read(&folder.join(name))? {
                if file.1.base_url.is_some() {
                    settings.warnings.push(format!(
                        "Ignored base_url in {}. It only works in {}.",
                        file.0.display(),
                        home.join("config.toml").display()
                    ));
                }
                settings.add(file, trusted)?;
            }
        }
        Ok(settings)
    }

    fn add(&mut self, (path, file): (PathBuf, File), trusted: bool) -> Result<(), SettingsError> {
        let rules = |texts: &[String]| -> Result<Vec<Rule>, SettingsError> {
            let parse = |text: &String| {
                text.parse()
                    .map_err(|error| SettingsError::Invalid(path.clone(), error))
            };
            texts.iter().map(parse).collect()
        };
        let allow = rules(&file.permissions.allow)?;
        self.rules.ask.extend(rules(&file.permissions.ask)?);
        self.rules.deny.extend(rules(&file.permissions.deny)?);
        if trusted {
            self.rules.allow.extend(allow);
            self.model = file.model.or(self.model.take());
            self.effort = file.effort.or(self.effort);
            self.shell = file.shell.or(self.shell.take());
            self.max_cost_usd = file.max_cost_usd.or(self.max_cost_usd);
            self.context_tokens = file.context_tokens.or(self.context_tokens);
            self.checkpoints = file.checkpoints.unwrap_or(self.checkpoints);
            let sandbox = &mut self.sandbox;
            sandbox.enabled = file.sandbox.enabled.unwrap_or(sandbox.enabled);
            sandbox.network = file.sandbox.network.unwrap_or(sandbox.network);
            sandbox.write.extend(file.sandbox.write);
            sandbox.read.extend(file.sandbox.read);
            return Ok(());
        }
        let mut ignored = Vec::new();
        if !allow.is_empty() {
            ignored.push("allow rules");
        }
        if file.model.is_some() || file.effort.is_some() || file.context_tokens.is_some() {
            ignored.push("model settings");
        }
        if file.shell.is_some() {
            ignored.push("shell");
        }
        if file.max_cost_usd.is_some() {
            ignored.push("cost limit");
        }
        if file.checkpoints.is_some() {
            ignored.push("checkpoints setting");
        }
        let FileSandbox {
            enabled,
            network,
            write,
            read,
        } = &file.sandbox;
        if enabled.is_some() || network.is_some() || !write.is_empty() || !read.is_empty() {
            ignored.push("sandbox settings");
        }
        if !ignored.is_empty() {
            self.warnings.push(format!(
                "Ignored the {} in {}, because this folder is not trusted. Run `poney trust` if \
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
    match toml::from_str(&text) {
        Ok(file) => Ok(Some((path.into(), file))),
        Err(error) => Err(SettingsError::Invalid(path.into(), error.to_string())),
    }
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
            &root.join(".poney"),
            "config.toml",
            "model = 'b'\nbase_url = 'http://x'\n[sandbox]\nenabled = false\n[permissions]\nallow = ['shell']\ndeny = ['read(x)']",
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

        set_trusted(&home, &root, false).unwrap();
        assert!(!is_trusted(&home, &root).unwrap());
    }

    #[test]
    fn mistakes_are_not_ignored() {
        let dir = tempfile::tempdir().unwrap();
        for text in ["modle = 'a'", "[permissions]\ndeny = ['wirte(x)']"] {
            write(dir.path(), "config.toml", text);
            let result = Settings::load(dir.path(), &dir.path().join("project"));
            assert!(matches!(result, Err(SettingsError::Invalid(..))), "{text}");
        }
    }
}
