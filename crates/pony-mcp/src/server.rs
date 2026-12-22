//! The connection to one server.

use std::{env, path::PathBuf, sync::Arc, time::Duration};

use http::{HeaderName, HeaderValue, header::AUTHORIZATION};
use pony_tools::ToolOutput;
use reqwest::redirect::Policy;
use rmcp::{
    ClientServiceExt, Peer, RoleClient, ServiceError,
    model::{
        CallToolRequestParams, CallToolResult, ClientCapabilities, ClientConfig, ContentBlock,
        Implementation, JsonObject, ProtocolVersion, ResourceContents, Tool,
    },
    service::{ClientLifecycleMode, RunningService},
    transport::{
        StreamableHttpClientTransport, TokioChildProcess, auth::AuthClient,
        streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    sync::Mutex,
    time::timeout,
};

use crate::{Secrets, ServerConfig, expand, oauth};

/// Programs such as npx may have to download the server first.
const START_LIMIT: Duration = Duration::from_secs(60);
const MAX_ERROR_BYTES: usize = 2_000;

type Service = RunningService<RoleClient, ClientConfig>;

pub struct Server {
    pub name: String,
    config: ServerConfig,
    root: PathBuf,
    hidden_env: Vec<String>,
    secrets: Arc<dyn Secrets>,
    /// The connection, and how many there were before it.
    service: Mutex<(u64, Option<Service>)>,
}

impl Server {
    pub fn new(
        name: &str,
        config: ServerConfig,
        root: PathBuf,
        hidden_env: Vec<String>,
        secrets: Arc<dyn Secrets>,
    ) -> Self {
        Server {
            name: name.into(),
            config,
            root,
            hidden_env,
            secrets,
            service: Mutex::default(),
        }
    }

    pub async fn list_tools(&self) -> Result<Vec<Tool>, String> {
        let (_, peer) = self.peer().await?;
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
        let (number, peer) = match self.peer().await {
            Ok(found) => found,
            Err(error) => {
                let name = &self.name;
                return ToolOutput::error(format!("The MCP server {name} is not there: {error}."));
            }
        };
        let params = CallToolRequestParams::new(tool.to_owned()).with_arguments(input);
        let limit = self.config.timeout();
        match timeout(limit, peer.call_tool(params)).await {
            Ok(Ok(result)) => output(result),
            Ok(Err(error)) => {
                if let ServiceError::TransportClosed = error {
                    // The library may take a moment to notice this itself.
                    let mut service = self.service.lock().await;
                    if service.0 == number {
                        service.1 = None;
                    }
                }
                ToolOutput::error(format!("The call failed: {error}"))
            }
            Err(_) => ToolOutput::error(format!("Stopped after {} seconds.", limit.as_secs())),
        }
    }

    pub async fn close(&self) {
        if let Some(service) = self.service.lock().await.1.take() {
            let _ = timeout(Duration::from_secs(5), service.cancel()).await;
        }
    }

    /// The connection, which is made again if the server went away.
    async fn peer(&self) -> Result<(u64, Peer<RoleClient>), String> {
        let mut guard = self.service.lock().await;
        let (number, service) = &mut *guard;
        if let Some(service) = &*service
            && !service.is_closed()
            && !service.peer().is_transport_closed()
        {
            return Ok((*number, service.peer().clone()));
        }
        *service = None;
        let new = match &self.config.url {
            Some(url) => self.reach(url).await?,
            None => self.launch().await?,
        };
        let peer = new.peer().clone();
        *service = Some(new);
        *number += 1;
        Ok((*number, peer))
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
        let reader = errors.map(|errors| tokio::spawn(keep_last(errors, last.clone())));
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
                // What it wrote may still be on its way. The limit is for a program that it started
                // and that keeps the pipe open.
                if let Some(reader) = reader {
                    let _ = timeout(Duration::from_secs(1), reader).await;
                }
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
        // A token in the settings wins over a sign-in.
        let signed_in = match config.custom_headers.contains_key(&AUTHORIZATION) {
            true => None,
            false => oauth::saved(&self.config, &self.secrets).await?,
        };
        let service = async {
            match signed_in {
                Some(manager) => {
                    // The library sees to it that a token only goes to this server.
                    let http = reqwest::Client::builder().redirect(Policy::none()).build();
                    let http = http.expect("the client has no settings that can fail");
                    let http = AuthClient::new(http, manager);
                    let transport = StreamableHttpClientTransport::with_client(http, config);
                    client().serve_with_lifecycle(transport, lifecycle()).await
                }
                None => {
                    let transport = StreamableHttpClientTransport::from_config(config);
                    client().serve_with_lifecycle(transport, lifecycle()).await
                }
            }
        };
        match timeout(START_LIMIT, service).await {
            Ok(Ok(service)) => Ok(service),
            Ok(Err(error)) if error.is_authorization_required() => {
                Err(format!("it needs a sign-in: pony mcp login {}", self.name))
            }
            Ok(Err(error)) => Err(error.to_string()),
            Err(_) => Err("it does not answer".into()),
        }
    }
}

pub fn variable(name: &str) -> Option<String> {
    env::var(name).ok()
}

fn client() -> ClientConfig {
    let me = Implementation::new("pony", env!("CARGO_PKG_VERSION"));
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
                output.image = Some(pony_protocol::ImageData {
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
