//! The connection to one server.

use std::{env, path::PathBuf, sync::Arc, time::Duration};

use http::{HeaderName, HeaderValue};
use poney_tools::ToolOutput;
use rmcp::{
    ClientServiceExt, Peer, RoleClient,
    model::{
        CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, ContentBlock,
        Implementation, JsonObject, ProtocolVersion, ResourceContents, Tool,
    },
    service::{ClientLifecycleMode, RunningService},
    transport::{
        StreamableHttpClientTransport, TokioChildProcess,
        streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    sync::Mutex,
    time::timeout,
};

use crate::{ServerConfig, expand};

/// Programs such as npx may have to download the server first.
const START_LIMIT: Duration = Duration::from_secs(60);
const MAX_ERROR_BYTES: usize = 2_000;

type Service = RunningService<RoleClient, ClientConfig>;

pub struct Server {
    pub name: String,
    config: ServerConfig,
    root: PathBuf,
    hidden_env: Vec<String>,
    service: Mutex<Option<Service>>,
}

impl Server {
    pub fn new(name: &str, config: ServerConfig, root: PathBuf, hidden_env: Vec<String>) -> Self {
        Server {
            name: name.into(),
            config,
            root,
            hidden_env,
            service: Mutex::default(),
        }
    }

    pub async fn list_tools(&self) -> Result<Vec<Tool>, String> {
        let peer = self.peer().await?;
        let tools = timeout(START_LIMIT, peer.list_all_tools()).await;
        let tools = tools.map_err(|_| "it does not answer".to_owned())?;
        let mut tools = tools.map_err(|error| error.to_string())?;
        if let Some(only) = &self.config.tools {
            if let Some(name) = only
                .iter()
                .find(|name| !tools.iter().any(|tool| tool.name == name.as_str()))
            {
                return Err(format!("it has no tool named {name}"));
            }
            tools.retain(|tool| only.iter().any(|name| tool.name == name.as_str()));
        }
        Ok(tools)
    }

    /// Dropping the future cancels the call.
    pub async fn call(&self, tool: &str, input: JsonObject) -> ToolOutput {
        let peer = match self.peer().await {
            Ok(peer) => peer,
            Err(error) => {
                let name = &self.name;
                return ToolOutput::error(format!("The MCP server {name} is not there: {error}."));
            }
        };
        let params = CallToolRequestParams::new(tool.to_owned()).with_arguments(input);
        let limit = self.config.timeout();
        match timeout(limit, peer.call_tool(params)).await {
            Ok(Ok(result)) => output(result),
            Ok(Err(error)) => ToolOutput::error(format!("The call failed: {error}")),
            Err(_) => ToolOutput::error(format!("Stopped after {} seconds.", limit.as_secs())),
        }
    }

    pub async fn close(&self) {
        if let Some(service) = self.service.lock().await.take() {
            let _ = timeout(Duration::from_secs(5), service.cancel()).await;
        }
    }

    /// The connection, which is made again if the server went away.
    async fn peer(&self) -> Result<Peer<RoleClient>, String> {
        let mut service = self.service.lock().await;
        if let Some(service) = &*service
            && !service.is_closed()
            && !service.peer().is_transport_closed()
        {
            return Ok(service.peer().clone());
        }
        *service = None;
        let new = match &self.config.url {
            Some(url) => self.reach(url).await?,
            None => self.launch().await?,
        };
        let peer = new.peer().clone();
        *service = Some(new);
        Ok(peer)
    }

    async fn launch(&self) -> Result<Service, String> {
        let program = self.config.command.as_deref().unwrap_or_default();
        // This also finds scripts such as npx.cmd on Windows.
        let path = which::which_in(program, env::var_os("PATH"), &self.root)
            .map_err(|_| format!("there is no program {program}"))?;
        let mut command = Command::new(path);
        command.current_dir(&self.root);
        for name in &self.hidden_env {
            command.env_remove(name);
        }
        for arg in &self.config.args {
            command.arg(expand(arg, variable)?);
        }
        for (name, value) in &self.config.env {
            command.env(name, expand(value, variable)?);
        }
        let started = TokioChildProcess::builder(command)
            .stderr(std::process::Stdio::piped())
            .spawn();
        let (transport, errors) = started.map_err(|error| error.to_string())?;
        // Someone has to read this, or the server stops when the pipe is full.
        let last = Arc::new(std::sync::Mutex::new(Vec::new()));
        if let Some(errors) = errors {
            tokio::spawn(keep_last(errors, last.clone()));
        }
        let service = timeout(
            START_LIMIT,
            client().serve_with_lifecycle(transport, lifecycle()),
        );
        match service.await {
            Ok(Ok(service)) => Ok(service),
            failed => {
                let reason = match failed {
                    Ok(Err(error)) => error.to_string(),
                    _ => "it does not answer".into(),
                };
                let last = last.lock().unwrap();
                let last = String::from_utf8_lossy(&last);
                Err(match last.trim() {
                    "" => reason,
                    last => format!("{reason}. It wrote:\n{last}"),
                })
            }
        }
    }

    async fn reach(&self, url: &str) -> Result<Service, String> {
        let mut config = StreamableHttpClientTransportConfig::with_uri(expand(url, variable)?);
        for (name, value) in &self.config.headers {
            let value = expand(value, variable)?;
            let invalid = || format!("the header {name} is not valid");
            let header = HeaderName::from_bytes(name.as_bytes()).map_err(|_| invalid())?;
            let mut value = HeaderValue::from_str(&value).map_err(|_| invalid())?;
            value.set_sensitive(true);
            config.custom_headers.insert(header, value);
        }
        let transport = StreamableHttpClientTransport::from_config(config);
        let service = client().serve_with_lifecycle(transport, lifecycle());
        match timeout(START_LIMIT, service).await {
            Ok(Ok(service)) => Ok(service),
            Ok(Err(error)) if error.is_authorization_required() => Err(
                "it needs a sign-in, which Poney cannot do yet. If it accepts a token, set it \
                 under headers"
                    .into(),
            ),
            Ok(Err(error)) => Err(error.to_string()),
            Err(_) => Err("it does not answer".into()),
        }
    }
}

fn variable(name: &str) -> Option<String> {
    env::var(name).ok()
}

fn client() -> ClientConfig {
    let me = Implementation::new("poney", env!("CARGO_PKG_VERSION"));
    ClientConfig::new(ClientCapabilities::default(), me)
}

/// Uses the current protocol, or the older one with a handshake if the server does not know it.
fn lifecycle() -> ClientLifecycleMode {
    ClientLifecycleMode::Auto {
        preferred_versions: vec![ProtocolVersion::LATEST],
        legacy_version: Some(ProtocolVersion::LATEST_WITH_INITIALIZE),
    }
}

async fn keep_last(mut pipe: impl AsyncRead + Unpin, last: Arc<std::sync::Mutex<Vec<u8>>>) {
    let mut buffer = [0; 4096];
    while let Ok(len @ 1..) = pipe.read(&mut buffer).await {
        let mut last = last.lock().unwrap();
        last.extend_from_slice(&buffer[..len]);
        let extra = last.len().saturating_sub(MAX_ERROR_BYTES);
        last.drain(..extra);
    }
}

fn output(result: CallToolResult) -> ToolOutput {
    let mut output = ToolOutput {
        is_error: result.is_error.unwrap_or(false),
        ..ToolOutput::default()
    };
    let mut texts = Vec::new();
    for block in result.content {
        match block {
            ContentBlock::Text(text) => texts.push(text.text),
            ContentBlock::Image(image)
                if output.image.is_none() && is_known_image(&image.mime_type) =>
            {
                output.image = Some(poney_protocol::ImageData {
                    media_type: image.mime_type,
                    data: image.data,
                });
            }
            ContentBlock::Resource(resource) => match resource.resource {
                ResourceContents::TextResourceContents { uri, text, .. } => {
                    texts.push(format!("{uri}:\n{text}"));
                }
                ResourceContents::BlobResourceContents { uri, .. } => {
                    texts.push(format!("[{uri} is not text and was left out]"));
                }
                _ => {}
            },
            ContentBlock::ResourceLink(link) => texts.push(format!("[see {}]", link.uri)),
            _ => texts.push("[something other than text was left out]".into()),
        }
    }
    if texts.is_empty()
        && output.image.is_none()
        && let Some(value) = result.structured_content
    {
        texts.push(value.to_string());
    }
    output.text = texts.join("\n\n");
    output
}

fn is_known_image(media_type: &str) -> bool {
    ["image/png", "image/jpeg", "image/gif", "image/webp"].contains(&media_type)
}
