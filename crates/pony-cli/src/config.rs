//! Reading and changing the settings, for the background process and for the terminal. Both change the
//! same file.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::Subcommand;
use pony_engine::{Settings, SettingsFile};
use pony_protocol::daemon::SettingChange;
use serde_json::{Value, json};

use crate::setup::Folders;

/// What the value of a setting is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Number,
    Switch,
    List,
}
use Kind::{List, Number, Switch, Text};

/// The settings with fixed names. In the ones of models and servers, `<name>` stands for any name.
const KEYS: &[(&str, Kind, &str)] = &[
    ("model", Text, "the model of the main agent"),
    (
        "effort",
        Text,
        "how hard it works: low, medium, high, xhigh or max",
    ),
    (
        "provider",
        Text,
        "the API of the main server: anthropic or openai",
    ),
    (
        "base_url",
        Text,
        "the address of the main server, if it is not the provider's own",
    ),
    (
        "api_key_env",
        Text,
        "the environment variable with the key for base_url",
    ),
    (
        "context_tokens",
        Number,
        "how long a conversation can be, if the server does not say it",
    ),
    (
        "parallel_requests",
        Number,
        "how many requests the server takes at once, if it does not say it",
    ),
    ("agents.model", Text, "the model of sub-agents"),
    ("agents.effort", Text, "how hard sub-agents work"),
    (
        "agents.max_running",
        Number,
        "how many sub-agents work at the same time",
    ),
    (
        "agents.enabled",
        Switch,
        "whether Pony can start sub-agents",
    ),
    (
        "agents.copies",
        Switch,
        "whether sub-agents change files in a copy of the project",
    ),
    ("max_cost_usd", Number, "the most that a session may cost"),
    (
        "max_cost_per_day_usd",
        Number,
        "the most that all sessions of a day may cost",
    ),
    (
        "memory",
        Switch,
        "whether Pony can keep notes for later sessions",
    ),
    (
        "suggestions",
        Switch,
        "whether Pony suggests what to do next when it is done",
    ),
    (
        "finish_check",
        Switch,
        "whether Pony compares its work with the request before it is done",
    ),
    (
        "advisor",
        Text,
        "the model that does this check, if it is not the main one, such as a stronger one",
    ),
    (
        "checkpoints",
        Switch,
        "whether files are saved before each turn, for /undo",
    ),
    ("shell", Text, "the program that runs commands"),
    (
        "permissions.allow",
        List,
        "calls that need no approval, such as shell(cargo test *)",
    ),
    (
        "permissions.ask",
        List,
        "calls that always ask, and that auto mode refuses",
    ),
    ("permissions.deny", List, "calls that never happen"),
    (
        "auto.model",
        Text,
        "the model that checks calls in auto mode, if it is not the main one",
    ),
    (
        "auto.notes",
        List,
        "what that check should know, in your words",
    ),
    (
        "sandbox.enabled",
        Switch,
        "whether commands run in a sandbox",
    ),
    (
        "sandbox.network",
        Switch,
        "whether commands in the sandbox may use the network",
    ),
    ("sandbox.hosts", List, "hosts that they may reach anyway"),
    ("sandbox.write", List, "more folders that they may change"),
    ("sandbox.read", List, "more folders that they may read"),
    (
        "search.service",
        Text,
        "where web searches go: tavily, brave, searxng or off",
    ),
    ("search.url", Text, "the address of your own search server"),
    (
        "search.key_env",
        Text,
        "the environment variable with the key for searches",
    ),
    (
        "search.server.program",
        Text,
        "the program of your own search server, which runs while Pony is in use",
    ),
    ("search.server.args", List, "its options"),
    (
        "search.server.folder",
        Text,
        "where it runs, if not in the folder of the program",
    ),
    (
        "search.server.stop",
        List,
        "the command that stops it, if it goes on without the program",
    ),
    (
        "models.<name>.model",
        Text,
        "what the server calls the model",
    ),
    (
        "models.<name>.provider",
        Text,
        "the API of its own server: anthropic or openai",
    ),
    (
        "models.<name>.base_url",
        Text,
        "the address of its own server",
    ),
    (
        "models.<name>.api_key_env",
        Text,
        "the environment variable with the key for it",
    ),
    (
        "models.<name>.parallel_requests",
        Number,
        "how many requests that server takes at once",
    ),
    (
        "models.<name>.sub_agents",
        Switch,
        "whether sub-agents can use it, and work next to it on its server",
    ),
    ("models.<name>.effort", Text, "how hard this model works"),
    (
        "models.<name>.context_tokens",
        Number,
        "how long a conversation can be",
    ),
    (
        "models.<name>.images",
        Switch,
        "whether it can see pictures, if Pony gets that wrong",
    ),
    (
        "models.<name>.max_output_tokens",
        Number,
        "how long one reply can be",
    ),
    (
        "models.<name>.max_thinking_tokens",
        Number,
        "after how many tokens it stops thinking (llama-server)",
    ),
    (
        "models.<name>.temperature",
        Number,
        "how varied its words are",
    ),
    (
        "models.<name>.top_p",
        Number,
        "picks from the most likely words up to this share",
    ),
    (
        "models.<name>.top_k",
        Number,
        "picks from this many of the most likely words",
    ),
    (
        "models.<name>.min_p",
        Number,
        "leaves out words less likely than this share of the best one (llama-server)",
    ),
    (
        "models.<name>.repeat_penalty",
        Number,
        "makes repeated words less likely (llama-server)",
    ),
    (
        "models.<name>.presence_penalty",
        Number,
        "makes words less likely that were there once (llama-server)",
    ),
    (
        "models.<name>.input_price",
        Number,
        "dollars per million tokens that it reads",
    ),
    (
        "models.<name>.output_price",
        Number,
        "dollars per million tokens that it writes",
    ),
    (
        "models.<name>.server.program",
        Text,
        "the program that serves the model on this computer",
    ),
    ("models.<name>.server.args", List, "its options"),
    (
        "models.<name>.server.folder",
        Text,
        "where it runs, if not in the folder of the program",
    ),
    (
        "models.<name>.server.stop",
        List,
        "the command that stops it, if it goes on without the program",
    ),
    ("mcp.<name>.command", Text, "the program of an MCP server"),
    ("mcp.<name>.args", List, "its options"),
    ("mcp.<name>.url", Text, "the address of an MCP server"),
    ("mcp.<name>.tools", List, "the only tools that it offers"),
    ("mcp.<name>.enabled", Switch, "whether new sessions use it"),
    (
        "mcp.<name>.timeout_seconds",
        Number,
        "how long one call may take",
    ),
    (
        "mcp.<name>.client_id",
        Text,
        "names Pony at a server that does not let it register",
    ),
    (
        "mcp.<name>.callback_port",
        Number,
        "where the browser comes back to after a sign-in",
    ),
];

#[derive(Subcommand)]
pub enum Action {
    /// Show what your settings file sets
    List,
    /// Show all settings that there are, and what they mean
    Keys,
    /// Show one setting
    Get {
        /// Such as `agents.max_running`
        key: String,
    },
    /// Change a setting
    Set {
        /// Such as `agents.max_running`
        key: String,
        /// The new value. A list can have several
        #[arg(required = true, allow_hyphen_values = true)]
        value: Vec<String>,
    },
    /// Remove a setting, so that the default counts again
    Unset { key: String },
    /// Add an entry to a list, such as a rule to `permissions.allow`
    Add {
        key: String,
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
    /// Take an entry out of a list
    Remove {
        key: String,
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
    /// Show where the file is
    Path,
}

/// The settings of the user alone, without those of a project.
pub fn of_user(home: &Path) -> anyhow::Result<Settings> {
    Ok(Settings::load(home, home)?)
}

pub fn change(home: &Path, changes: &[SettingChange]) -> anyhow::Result<()> {
    Ok(SettingsFile::read(home)?.change(changes)?)
}

pub fn set(home: &Path, path: &[&str], value: Value) -> anyhow::Result<()> {
    let path = path.iter().map(|name| (*name).to_owned()).collect();
    change(home, &[SettingChange { path, value }])
}

/// Splits a key such as `models.glimmer-1.5.top_k`. Names of models and servers can have dots, so
/// what comes after the name has to be a known setting.
fn split(key: &str) -> anyhow::Result<(Vec<String>, Option<Kind>)> {
    let path = |names: &[&str]| {
        names
            .iter()
            .map(|name| (*name).to_owned())
            .collect::<Vec<_>>()
    };
    if let Some((_, kind, _)) = KEYS.iter().find(|(known, ..)| *known == key) {
        return Ok((path(&key.split('.').collect::<Vec<_>>()), Some(*kind)));
    }
    if let Some(name) = key.strip_prefix("search.server.env.") {
        return Ok((path(&["search", "server", "env", name]), Some(Text)));
    }
    for table in ["models", "mcp"] {
        let Some(rest) = key
            .strip_prefix(table)
            .and_then(|rest| rest.strip_prefix('.'))
        else {
            continue;
        };
        let start = format!("{table}.<name>.");
        let known = KEYS.iter().filter_map(|(known, kind, _)| {
            let field = known.strip_prefix(&start)?;
            let name = rest.strip_suffix(field)?.strip_suffix('.')?;
            Some((name, field, *kind))
        });
        // `server.args` is longer than `args`, and wins.
        if let Some((name, field, kind)) = known.max_by_key(|(_, field, _)| field.len()) {
            let mut names = vec![table, name];
            names.extend(field.split('.'));
            return Ok((path(&names), Some(kind)));
        }
        for table_in_it in ["env", "headers", "server.env"] {
            if let Some((name, field)) = rest.split_once(&format!(".{table_in_it}.")) {
                let mut names = vec![table, name];
                names.extend(table_in_it.split('.'));
                names.push(field);
                return Ok((path(&names), Some(Text)));
            }
        }
        return Ok((path(&[table, rest]), None));
    }
    let is_table = |(known, ..): &(&str, Kind, &str)| known.split('.').next() == Some(key);
    if KEYS.iter().any(is_table) || key == "hooks" {
        return Ok((path(&[key]), None));
    }
    bail!("there is no setting {key}. `pony config keys` lists them")
}

fn parse(key: &str, kind: Option<Kind>, values: &[String]) -> anyhow::Result<Value> {
    let one = || match values {
        [value] => Ok(value.as_str()),
        _ => Err(anyhow::anyhow!("{key} takes one value")),
    };
    Ok(match kind {
        Some(List) => json!(values),
        Some(Text) => one()?.into(),
        Some(Switch) => match one()?.to_lowercase().as_str() {
            "true" | "on" | "yes" => true.into(),
            "false" | "off" | "no" => false.into(),
            _ => bail!("{key} is either true or false"),
        },
        Some(Number) => {
            let value = one()?;
            let whole = value.parse::<u64>().ok().map(Value::from);
            let number = whole.or_else(|| value.parse::<f64>().ok().map(Value::from));
            number.with_context(|| format!("{key} is a number"))?
        }
        None => bail!("{key} has several settings. Change one of them, see `pony config keys`"),
    })
}

fn find<'a>(values: &'a Value, path: &[String]) -> &'a Value {
    path.iter()
        .fold(values, |value, name| &value[name.as_str()])
}

/// All single settings in a value, one on each line.
fn flatten(name: &str, value: &Value, lines: &mut Vec<String>) {
    match value {
        Value::Object(fields) => {
            for (field, value) in fields {
                let name = if name.is_empty() {
                    field.clone()
                } else {
                    format!("{name}.{field}")
                };
                flatten(&name, value, lines);
            }
        }
        value => lines.push(format!("{name} = {value}")),
    }
}

fn show(name: &str, value: &Value) -> String {
    let mut lines = Vec::new();
    flatten(name, value, &mut lines);
    lines.join("\n")
}

/// `pony config`, and `/config` in a session. Returns what to show.
pub fn run(home: &Path, action: &Action) -> anyhow::Result<String> {
    let file = SettingsFile::read(home)?;
    let values = file.values();
    let write = |path: Vec<String>, value: Value| {
        SettingsFile::read(home)?.change(&[SettingChange { path, value }])?;
        anyhow::Ok(())
    };
    Ok(match action {
        Action::Path => file.info().path.display().to_string(),
        Action::List => {
            let info = file.info();
            let set = match show("", &values) {
                set if set.is_empty() => "Nothing is set, so all defaults count.".into(),
                set => set,
            };
            let problem = info
                .problem
                .map(|problem| format!("\n\nIt has a mistake: {problem}"));
            format!(
                "{set}\n\nFrom {}. `pony config keys` lists what else there is.{}",
                info.path.display(),
                problem.unwrap_or_default()
            )
        }
        Action::Keys => {
            let lines = KEYS
                .iter()
                .map(|(key, _, text)| format!("{key:<34} {text}"));
            lines.collect::<Vec<_>>().join("\n")
        }
        Action::Get { key } => match find(&values, &split(key)?.0) {
            Value::Null => format!("{key} is not set"),
            Value::String(text) => text.clone(),
            value => show(key, value),
        },
        Action::Set { key, value } => {
            let (path, kind) = split(key)?;
            let value = parse(key, kind, value)?;
            let text = format!("{key} = {value}");
            write(path, value)?;
            text
        }
        Action::Unset { key } => {
            write(split(key)?.0, Value::Null)?;
            format!("{key} is no longer set")
        }
        Action::Add { key, value } | Action::Remove { key, value } => {
            let (path, kind) = split(key)?;
            if kind != Some(List) {
                bail!("{key} is not a list. Use `set`");
            }
            let mut list: Vec<Value> = find(&values, &path).as_array().cloned().unwrap_or_default();
            let at = list.iter().position(|entry| entry == value.as_str());
            match (action, at) {
                (Action::Add { .. }, Some(_)) => bail!("{key} has this entry already"),
                (Action::Add { .. }, None) => list.push(value.as_str().into()),
                (_, Some(at)) => drop(list.remove(at)),
                (_, None) => bail!("{key} has no entry {value}"),
            }
            let text = format!("{key} = {}", json!(list));
            write(
                path,
                if list.is_empty() {
                    Value::Null
                } else {
                    json!(list)
                },
            )?;
            text
        }
    })
}

/// Reads what the user wrote after `/config`: a key alone shows it, and with a value sets it.
pub fn in_session(home: &Path, text: &str) -> anyhow::Result<String> {
    let mut words = text.splitn(2, char::is_whitespace);
    let first = words.next().unwrap_or_default().to_owned();
    let rest = words.next().unwrap_or_default().trim();
    let mut pair = rest.splitn(2, char::is_whitespace);
    let key = pair.next().unwrap_or_default().to_owned();
    let value = pair.next().unwrap_or_default().trim().to_owned();
    let action = match first.as_str() {
        "" => Action::List,
        "keys" => Action::Keys,
        "unset" => Action::Unset { key },
        "add" => Action::Add { key, value },
        "remove" => Action::Remove { key, value },
        "get" => Action::Get { key },
        "set" => Action::Set {
            key,
            value: vec![value],
        },
        _ if rest.is_empty() => Action::Get { key: first },
        _ => Action::Set {
            key: first,
            value: vec![rest.into()],
        },
    };
    let changes = !matches!(action, Action::List | Action::Keys | Action::Get { .. });
    let shown = run(home, &action)?;
    Ok(match changes {
        true => format!("{shown}\nThis counts from the next start of Pony on."),
        false => shown,
    })
}

#[derive(Subcommand)]
pub enum McpAction {
    /// Add a server: a program after `--`, or an address with --url
    Add {
        name: String,
        /// The address of a server on the network
        #[arg(long, conflicts_with = "command")]
        url: Option<String>,
        /// A header for the address, such as 'Authorization: Bearer ${TOKEN}'
        #[arg(long, requires = "url")]
        header: Vec<String>,
        /// A variable for the program, such as 'KEY=value'
        #[arg(long)]
        env: Vec<String>,
        /// The program and its options
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Remove a server from the settings
    Remove { name: String },
    /// Use a server again
    Enable { name: String },
    /// Keep a server in the settings without using it
    Disable { name: String },
    /// Sign in to a server in the browser
    Login {
        /// The name of the server in the settings
        name: String,
    },
    /// Forget the sign-in to a server
    Logout {
        /// The name of the server in the settings
        name: String,
    },
}

/// `pony mcp`
pub async fn mcp(folders: &Folders, action: McpAction) -> anyhow::Result<()> {
    let home = &folders.home;
    let has = |name: &str| {
        anyhow::Ok(
            SettingsFile::read(home)?.values()["mcp"]
                .get(name)
                .is_some(),
        )
    };
    let must_have = |name: &str| match has(name)? {
        true => Ok(()),
        false => bail!("your settings have no MCP server named {name}"),
    };
    let pairs = |texts: Vec<String>, sign: char| {
        let split = |text: String| {
            let pair = text
                .split_once(sign)
                .map(|(a, b)| (a.trim().to_owned(), json!(b.trim())));
            pair.with_context(|| format!("{text} has no {sign}"))
        };
        texts
            .into_iter()
            .map(split)
            .collect::<anyhow::Result<serde_json::Map<_, _>>>()
    };
    match action {
        McpAction::Add {
            name,
            url,
            header,
            env,
            command,
        } => {
            if has(&name)? {
                bail!("there is an MCP server named {name} already");
            }
            let mut server = json!({});
            match (url, &command[..]) {
                (Some(url), []) => {
                    server["url"] = url.into();
                    if !header.is_empty() {
                        server["headers"] = pairs(header, ':')?.into();
                    }
                }
                (None, [program, args @ ..]) => {
                    server["command"] = program.as_str().into();
                    if !args.is_empty() {
                        server["args"] = json!(args);
                    }
                    if !env.is_empty() {
                        server["env"] = pairs(env, '=')?.into();
                    }
                }
                _ => bail!("name either an address with --url, or a program after --"),
            }
            set(home, &["mcp", &name], server)?;
            println!("Added {name}. `pony mcp` shows whether it works.");
        }
        McpAction::Remove { name } => {
            must_have(&name)?;
            set(home, &["mcp", &name], Value::Null)?;
            println!("Removed {name}.");
        }
        McpAction::Enable { name } => {
            must_have(&name)?;
            set(home, &["mcp", &name, "enabled"], Value::Null)?;
            println!("New sessions use {name}.");
        }
        McpAction::Disable { name } => {
            must_have(&name)?;
            set(home, &["mcp", &name, "enabled"], false.into())?;
            println!("New sessions no longer use {name}.");
        }
        McpAction::Login { name } => crate::setup::mcp_login(folders, &name).await?,
        McpAction::Logout { name } => crate::setup::mcp_logout(folders, &name)?,
    }
    Ok(())
}

/// Reads a command from a script, or from a text.
pub fn read_command(
    script: Option<&PathBuf>,
    text: &str,
) -> Result<pony_protocol::daemon::ServerCommand, String> {
    let Some(script) = script else {
        return pony_local::read_command(text, None);
    };
    // The settings are read from other folders too.
    let script = &std::path::absolute(script).unwrap_or_else(|_| script.clone());
    let bytes = std::fs::read(script);
    let bytes = bytes.map_err(|error| format!("Cannot read {}: {error}", script.display()))?;
    pony_local::read_command(&String::from_utf8_lossy(&bytes), Some(script))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_changed_by_name() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let run = |text: &str| in_session(home, text).map_err(|error| error.to_string());
        run("agents.max_running 3").unwrap();
        run("models.glimmer-1.5.temperature 0.7").unwrap();
        run("models.glimmer-1.5.base_url http://127.0.0.1:8080").unwrap();
        run("models.glimmer-1.5.server.program C:\\llama\\llama-server.exe").unwrap();
        run("mcp.docs.url https://docs.example").unwrap();
        run("mcp.docs.headers.Authorization Bearer ${TOKEN}").unwrap();
        run("add permissions.allow shell(cargo test *)").unwrap();
        run("memory off").unwrap();
        assert_eq!(run("agents.max_running").unwrap(), "agents.max_running = 3");
        let settings = of_user(home).unwrap();
        assert_eq!(settings.agents.max_running, 3);
        assert_eq!(settings.models["glimmer-1.5"].temperature, Some(0.7));
        assert_eq!(settings.startable()[0].name, "glimmer-1.5");
        assert_eq!(
            settings.mcp["docs"].headers["Authorization"],
            "Bearer ${TOKEN}"
        );
        assert_eq!(settings.rules.allow.len(), 1);
        assert!(!settings.memory);
        run("remove permissions.allow shell(cargo test *)").unwrap();
        run("unset models.glimmer-1.5").unwrap();
        let settings = of_user(home).unwrap();
        assert!(settings.rules.allow.is_empty() && settings.models.is_empty());
        for wrong in [
            "modle x",
            "agents x",
            "memory maybe",
            "effort huge",
            "add memory x",
        ] {
            assert!(run(wrong).is_err(), "{wrong}");
        }
    }
}
