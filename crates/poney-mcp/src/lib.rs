//! Tools from MCP servers.
//!
//! [`Servers::connect`] starts or reaches all servers of a session and asks for their tools. If the
//! descriptions of these tools are long, the model does not get them all, but two tools with which
//! it can find and call them.

mod oauth;
mod server;
mod tools;

use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};

use futures_util::future::join_all;
use poney_tools::Tool;
use serde::Deserialize;

pub use oauth::{Secrets, login, logout};
use server::Server;
use tools::{CallTool, FindTools, RemoteTool};

/// If the descriptions are longer than this in total, the model has to look them up. This is about
/// a tenth of a local model's context.
const MAX_DESCRIBED_BYTES: usize = 12_000;

/// How to start or reach a server.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    /// A program that speaks MCP over its input and output.
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// The address of a server on the network.
    pub url: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Names Poney at a server that does not let it register itself.
    pub client_id: Option<String>,
    /// Where the browser comes back to after a sign-in, for servers that need to know it before.
    pub callback_port: Option<u16>,
    /// The only tools to offer. All of them if this is missing.
    pub tools: Option<Vec<String>>,
    pub enabled: Option<bool>,
    /// How long one call may take.
    pub timeout_seconds: Option<u64>,
}

impl ServerConfig {
    /// Finds mistakes that need no connection.
    pub fn check(&self) -> Result<(), String> {
        match (&self.command, &self.url) {
            (Some(_), None) if !self.headers.is_empty() => {
                Err("headers only work together with url".into())
            }
            (Some(_), None) if self.client_id.is_some() || self.callback_port.is_some() => {
                Err("client_id and callback_port only work together with url".into())
            }
            (None, Some(_)) if !self.args.is_empty() || !self.env.is_empty() => {
                Err("args and env only work together with command".into())
            }
            (Some(_), None) | (None, Some(_)) => Ok(()),
            _ => Err("it needs either a command or a url".into()),
        }
    }

    /// The environment variables that the settings refer to as `${NAME}`. They hold secrets.
    pub fn variables(&self) -> Vec<String> {
        let texts = self.args.iter().chain(self.env.values());
        let texts = texts.chain(self.headers.values()).chain(&self.url);
        let mut names = Vec::new();
        for text in texts {
            let _ = expand(text, |name| {
                names.push(name.to_owned());
                Some(String::new())
            });
        }
        names
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout_seconds.unwrap_or(300).max(1))
    }
}

/// Replaces `${NAME}`. The error names a variable that is not set.
fn expand(text: &str, mut find: impl FnMut(&str) -> Option<String>) -> Result<String, String> {
    let mut parts = text.split("${");
    let mut expanded = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let Some((name, rest)) = part.split_once('}') else {
            expanded.push_str("${");
            expanded.push_str(part);
            continue;
        };
        let value = find(name);
        expanded.push_str(&value.ok_or_else(|| format!("the variable {name} is not set"))?);
        expanded.push_str(rest);
    }
    Ok(expanded)
}

/// What became of one server.
#[derive(Clone, Debug)]
pub struct Status {
    pub name: String,
    /// The names of its tools, or why it cannot be used.
    pub tools: Result<Vec<String>, String>,
}

/// The servers of a session.
#[derive(Default)]
pub struct Servers {
    servers: Vec<Arc<Server>>,
    tools: Vec<Arc<RemoteTool>>,
    status: Vec<Status>,
}

impl Servers {
    /// Connects to all servers at the same time. Servers that do not work are left out, and
    /// [`Servers::status`] says why. The servers do not see the variables in `hidden_env`, unless
    /// their settings name them. `secrets` has the sign-ins.
    pub async fn connect(
        configs: &BTreeMap<String, ServerConfig>,
        root: PathBuf,
        hidden_env: &[String],
        secrets: &Arc<dyn Secrets>,
    ) -> Self {
        let configs = configs
            .iter()
            .filter(|(_, config)| config.enabled != Some(false));
        let connections = configs.map(|(name, config)| {
            let server = Server::new(
                name,
                config.clone(),
                root.clone(),
                hidden_env.to_vec(),
                secrets.clone(),
            );
            async move {
                let tools = server.list_tools().await;
                (Arc::new(server), tools)
            }
        });
        let mut all = Servers::default();
        for (server, tools) in join_all(connections).await {
            let name = server.name.clone();
            let tools = tools.map(|tools| {
                let mut names = Vec::new();
                for tool in tools {
                    names.push(tool.name.to_string());
                    all.tools
                        .push(Arc::new(RemoteTool::new(server.clone(), &tool)));
                }
                names
            });
            all.status.push(Status { name, tools });
            all.servers.push(server);
        }
        tools::make_names_unique(&mut all.tools);
        all
    }

    pub fn status(&self) -> &[Status] {
        &self.status
    }

    /// The tools to offer to the model.
    pub fn tools(&self) -> Vec<Arc<dyn Tool>> {
        let size = self.tools.iter().map(|tool| tool.description_bytes());
        if size.sum::<usize>() <= MAX_DESCRIBED_BYTES {
            let tools = self.tools.iter();
            return tools.map(|tool| tool.clone() as Arc<dyn Tool>).collect();
        }
        vec![
            Arc::new(FindTools(self.tools.clone())),
            Arc::new(CallTool(self.tools.clone())),
        ]
    }

    /// Ends the servers that Poney started.
    pub async fn close(&self) {
        join_all(self.servers.iter().map(|server| server.close())).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_are_filled_in() {
        let find = |name: &str| (name == "KEY").then(|| "secret".to_owned());
        assert_eq!(expand("Bearer ${KEY}!", find).unwrap(), "Bearer secret!");
        assert_eq!(expand("$KEY ${open", find).unwrap(), "$KEY ${open");
        assert!(expand("${OTHER}", find).unwrap_err().contains("OTHER"));
    }

    #[test]
    fn a_server_is_a_program_or_an_address() {
        let program = ServerConfig {
            command: Some("x".into()),
            args: vec!["--key=${A}".into()],
            ..ServerConfig::default()
        };
        assert!(program.check().is_ok());
        assert_eq!(program.variables(), ["A"]);
        let both = ServerConfig {
            url: Some("http://x".into()),
            ..program
        };
        assert!(both.check().is_err());
        assert!(ServerConfig::default().check().is_err());
    }
}
