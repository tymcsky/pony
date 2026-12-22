//! The development servers that a project can start.
//!
//! They come from `.pony/launch.json` or `.claude/launch.json`, which have the same format, or
//! from the scripts in `package.json`. Nothing here starts one: the client shows the command, and
//! the user decides.

use std::{collections::BTreeMap, fs};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Workspace, terminal::Command};

const FILES: [&str; 2] = [".pony/launch.json", ".claude/launch.json"];
const DEFAULT_PORT: u16 = 3000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Launch {
    pub name: String,
    pub command: Command,
    /// The folder it starts in, as a path in the project.
    pub cwd: String,
    /// `None` if the address is only known from what the server prints.
    pub url: Option<String>,
    /// The file that names it.
    pub source: String,
}

#[derive(Deserialize)]
struct Config {
    #[serde(default)]
    configurations: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    name: String,
    runtime_executable: Option<String>,
    #[serde(default)]
    runtime_args: Vec<String>,
    program: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    port: Option<u16>,
    url: Option<String>,
    cwd: Option<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

impl Workspace {
    pub fn launches(&self) -> Result<Vec<Launch>, String> {
        for file in FILES {
            let Ok(text) = fs::read_to_string(self.root.join(file)) else {
                continue;
            };
            let config: Config = serde_json::from_str(&text)
                .map_err(|error| format!("{file} has a mistake: {error}"))?;
            let entries = config.configurations.into_iter();
            return entries.map(|entry| self.launch(entry, file)).collect();
        }
        Ok(self.scripts())
    }

    fn launch(&self, entry: Entry, source: &str) -> Result<Launch, String> {
        let Entry { name, cwd, .. } = entry;
        let cwd = cwd.unwrap_or_default();
        let cwd = cwd.replace("${workspaceFolder}", ".");
        self.resolve(&cwd)?;
        let (program, args) = match (entry.runtime_executable, entry.program) {
            (Some(program), None) => (program, entry.runtime_args),
            (program, Some(script)) => {
                let mut args = entry.runtime_args;
                args.push(script);
                args.extend(entry.args);
                (program.unwrap_or_else(|| "node".into()), args)
            }
            (None, None) => return Err(format!("{source} does not say how to start {name}.")),
        };
        let port = entry.port.unwrap_or(DEFAULT_PORT);
        let url = entry
            .url
            .map(|url| url.replace("${port}", &port.to_string()));
        Ok(Launch {
            name,
            command: Command {
                program,
                args,
                env: entry.env,
            },
            cwd,
            url: Some(url.unwrap_or_else(|| format!("http://localhost:{port}"))),
            source: source.into(),
        })
    }

    fn scripts(&self) -> Vec<Launch> {
        let source = "package.json";
        let package = fs::read_to_string(self.root.join(source)).ok();
        let package = package.and_then(|text| serde_json::from_str::<Value>(&text).ok());
        let Some(scripts) = package.as_ref().and_then(|p| p["scripts"].as_object()) else {
            return Vec::new();
        };
        let exists = |name: &str| self.root.join(name).exists();
        let manager = if exists("pnpm-lock.yaml") {
            "pnpm"
        } else if exists("yarn.lock") {
            "yarn"
        } else if exists("bun.lock") || exists("bun.lockb") {
            "bun"
        } else {
            "npm"
        };
        ["dev", "start", "preview"]
            .into_iter()
            .filter(|name| scripts.contains_key(*name))
            .map(|name| Launch {
                name: name.into(),
                command: Command {
                    program: manager.into(),
                    args: vec!["run".into(), name.into()],
                    env: BTreeMap::new(),
                },
                cwd: String::new(),
                url: None,
                source: source.into(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::Project;

    #[test]
    fn servers_come_from_the_launch_file() {
        let launch = r#"{"version": "0.0.1", "configurations": [
            {"name": "web", "runtimeExecutable": "npm", "runtimeArgs": ["run", "dev"], "port": 5173},
            {"name": "api", "program": "server.js", "args": ["-v"], "cwd": "api"}
        ]}"#;
        let project = Project::new(&[
            (".claude/launch.json", launch),
            ("package.json", r#"{"scripts": {"dev": "vite"}}"#),
            ("api/server.js", ""),
        ]);
        let found = project.workspace.launches().unwrap();
        assert_eq!(found[0].command.args, ["run", "dev"]);
        assert_eq!(found[0].url.as_deref(), Some("http://localhost:5173"));
        assert_eq!(found[1].command.program, "node");
        assert_eq!(found[1].command.args, ["server.js", "-v"]);
        assert_eq!(found[1].url.as_deref(), Some("http://localhost:3000"));
        project.write(".pony/launch.json", "{");
        let error = project.workspace.launches().unwrap_err();
        assert!(error.starts_with(".pony/launch.json has a mistake"));
    }

    #[test]
    fn a_server_cannot_start_outside_the_project() {
        let launch = r#"{"configurations": [{"name": "x", "program": "x", "cwd": ".."}]}"#;
        let project = Project::new(&[(".pony/launch.json", launch)]);
        assert!(project.workspace.launches().is_err());
    }

    #[test]
    fn scripts_are_found_without_a_launch_file() {
        let project = Project::new(&[
            (
                "package.json",
                r#"{"scripts": {"dev": "vite", "test": "x"}}"#,
            ),
            ("pnpm-lock.yaml", ""),
        ]);
        let found = project.workspace.launches().unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].command.program, "pnpm");
        assert_eq!(found[0].url, None);
    }
}
