//! The tools as the model sees them.

use std::{collections::HashSet, sync::Arc};

use async_trait::async_trait;
use pony_protocol::model::ToolSpec;
use pony_tools::{
    Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, clip, clip_and_keep, parse,
};
use rmcp::model::JsonObject;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::server::Server;

/// The longest name that model APIs accept.
const MAX_NAME: usize = 64;
const MAX_DESCRIPTION_BYTES: usize = 4_000;
const MAX_OUTPUT_BYTES: usize = 50_000;
/// How many tools a search describes in full.
const MAX_FOUND: usize = 8;

/// One tool of a server.
pub struct RemoteTool {
    server: Arc<Server>,
    /// The name at the server.
    tool: String,
    spec: ToolSpec,
    read_only: bool,
}

impl RemoteTool {
    pub fn new(server: Arc<Server>, tool: &rmcp::model::Tool) -> Self {
        let description = tool.description.as_deref().unwrap_or_default();
        let mut schema = Value::Object((*tool.input_schema).clone());
        // Model APIs insist on this field.
        if schema["type"] != "object" {
            schema["type"] = "object".into();
        }
        let hints = tool.annotations.as_ref();
        RemoteTool {
            spec: ToolSpec {
                name: name(&server.name, &tool.name),
                description: clip(description, MAX_DESCRIPTION_BYTES),
                input_schema: schema,
            },
            tool: tool.name.to_string(),
            // This only decides whether calls may run side by side.
            read_only: hints.and_then(|hints| hints.read_only_hint) == Some(true),
            server,
        }
    }

    pub fn description_bytes(&self) -> usize {
        self.spec.description.len() + self.spec.input_schema.to_string().len()
    }

    fn matches(&self, words: &[String]) -> bool {
        let text = format!("{} {}", self.spec.name, self.spec.description).to_lowercase();
        words.iter().all(|word| text.contains(word))
    }
}

fn name(server: &str, tool: &str) -> String {
    let clean = |text: &str| -> String {
        let known = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
        text.chars()
            .map(|c| if known(c) { c } else { '_' })
            .collect()
    };
    let mut name = format!("mcp__{}__{}", clean(server), clean(tool));
    name.truncate(MAX_NAME);
    name
}

/// Long or unusual names can become the same when they are cleaned up.
pub fn make_names_unique(tools: &mut [Arc<RemoteTool>]) {
    let mut known = HashSet::new();
    for tool in tools {
        let base = tool.spec.name.clone();
        let mut name = base.clone();
        let mut number = 2;
        while !known.insert(name.clone()) {
            let end = format!("_{number}");
            name = format!("{}{end}", &base[..base.len().min(MAX_NAME - end.len())]);
            number += 1;
        }
        if name != base
            && let Some(tool) = Arc::get_mut(tool)
        {
            tool.spec.name = name;
        }
    }
}

struct Call {
    server: Arc<Server>,
    tool: String,
    input: JsonObject,
}

fn prepare(tool: &RemoteTool, input: Value) -> Result<Prepared, String> {
    let input: JsonObject = parse(input)?;
    Ok(Prepared::new(
        Access::Mcp {
            server: tool.server.name.clone(),
            tool: tool.tool.clone(),
        },
        format!("{}: {}", tool.server.name, tool.tool),
        Call {
            server: tool.server.clone(),
            tool: tool.tool.clone(),
            input,
        },
    ))
}

impl Tool for RemoteTool {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn is_read_only(&self) -> bool {
        self.read_only
    }

    fn prepare(&self, input: Value, _: &ToolContext) -> Result<Prepared, String> {
        prepare(self, input)
    }
}

#[async_trait]
impl Action for Call {
    async fn run(self: Box<Self>, context: &ToolContext, running: Running) -> ToolOutput {
        tokio::select! {
            () = running.cancel.cancelled() => ToolOutput::error("[stopped by the user]"),
            mut output = self.server.call(&self.tool, self.input) => {
                let max = context.result_limit(MAX_OUTPUT_BYTES);
                output.text = clip_and_keep(context, &output.text, max);
                output
            }
        }
    }
}

/// Finds tools, if there are too many to describe all of them.
pub struct FindTools(pub Vec<Arc<RemoteTool>>);

#[derive(Deserialize)]
struct FindInput {
    query: String,
}

impl Tool for FindTools {
    fn spec(&self) -> ToolSpec {
        let names: Vec<_> = self.0.iter().map(|tool| tool.spec.name.as_str()).collect();
        ToolSpec {
            name: "find_mcp_tools".into(),
            description: format!(
                "Describes tools of the connected MCP servers, with their input. Look a tool up \
                 here before you call it with call_mcp_tool. The tools are: {}",
                clip(&names.join(", "), MAX_DESCRIPTION_BYTES)
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "The name of a tool, or words from its description",
                    },
                },
                "required": ["query"],
                "additionalProperties": false,
            }),
        }
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn prepare(&self, input: Value, _: &ToolContext) -> Result<Prepared, String> {
        let input: FindInput = parse(input)?;
        let title = format!("Find tools: {}", input.query);
        let exact = self.0.iter().find(|tool| tool.spec.name == input.query);
        let found = match exact {
            Some(tool) => vec![tool],
            None => {
                let words = input.query.split_whitespace().map(str::to_lowercase);
                let words: Vec<_> = words.collect();
                self.0.iter().filter(|tool| tool.matches(&words)).collect()
            }
        };
        let mut text = String::new();
        for tool in found.iter().take(MAX_FOUND) {
            let ToolSpec {
                name,
                description,
                input_schema,
            } = &tool.spec;
            text.push_str(&format!("{name}\n{description}\nInput: {input_schema}\n\n"));
        }
        let rest: Vec<_> = found.iter().skip(MAX_FOUND).collect();
        if !rest.is_empty() {
            let names: Vec<_> = rest.iter().map(|tool| tool.spec.name.as_str()).collect();
            text.push_str(&format!("These match too: {}", names.join(", ")));
        }
        if text.is_empty() {
            text = "No tool matches. Try fewer words.".into();
        }
        Ok(Prepared::new(Access::Nothing, title, Found(text)))
    }
}

struct Found(String);

#[async_trait]
impl Action for Found {
    async fn run(self: Box<Self>, _: &ToolContext, _: Running) -> ToolOutput {
        ToolOutput::ok(self.0.trim_end())
    }
}

/// Calls a tool that the model found with [`FindTools`].
pub struct CallTool(pub Vec<Arc<RemoteTool>>);

#[derive(Deserialize)]
struct CallInput {
    tool: String,
    #[serde(default)]
    input: Value,
}

impl Tool for CallTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "call_mcp_tool".into(),
            description:
                "Calls a tool of an MCP server, with input as find_mcp_tools describes it.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tool": {"type": "string", "description": "The full name of the tool"},
                    "input": {"type": "object"},
                },
                "required": ["tool", "input"],
                "additionalProperties": false,
            }),
        }
    }

    fn prepare(&self, input: Value, _: &ToolContext) -> Result<Prepared, String> {
        let CallInput { tool: name, input } = parse(input)?;
        let tool = self.0.iter().find(|tool| tool.spec.name == name);
        let tool = tool.ok_or_else(|| format!("There is no tool named {name}."))?;
        let input = match input {
            Value::Null => json!({}),
            // Some models write the input as text.
            Value::String(text) => serde_json::from_str(&text)
                .map_err(|error| format!("The input is not a JSON object: {error}"))?,
            input => input,
        };
        prepare(tool, input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_fit_what_models_accept() {
        assert_eq!(name("my server", "a.b/c"), "mcp__my_server__a_b_c");
        assert_eq!(name("x", &"y".repeat(100)).len(), MAX_NAME);
    }
}
