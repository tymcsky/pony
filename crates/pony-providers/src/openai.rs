//! The OpenAI Chat Completions API, which most other services and local servers speak too.

mod effort;

use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use pony_protocol::{
    Effort, Usage,
    model::{Block, ImageData, Message, RawReply, Role},
};
use reqwest::{RequestBuilder, Response, StatusCode, header};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;

use self::effort::Levels;
use crate::{
    ErrorKind, ModelReply, ModelRequest, Provider, ProviderError, Stop, StreamPart, is_too_long,
    mend, model_info,
    notes::arrange,
    server_context, server_file, server_slots,
    silence::{Piece, Silence},
};

const NAME: &str = "openai";
pub const BASE_URL: &str = "https://api.openai.com/v1";
/// A reply can pause for long while the model thinks or a local server reads the conversation.
const READ_TIMEOUT: Duration = Duration::from_secs(600);
const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;

pub struct OpenAi {
    name: String,
    base_url: String,
    key: Option<String>,
    client: reqwest::Client,
    /// What the server's list of models said about some of them. That list can be long.
    listed: Mutex<HashMap<String, Listed>>,
    /// Whether the server is a llama-server, which has fields of its own.
    is_llama: AtomicBool,
    /// Whether it sent the input of a call in pieces.
    passes_calls: AtomicBool,
    levels: Levels,
}

impl OpenAi {
    /// `base_url` includes the version, such as `http://127.0.0.1:1234/v1`.
    pub fn new(base_url: &str, key: Option<String>) -> Result<Self, ProviderError> {
        let client = reqwest::Client::builder()
            .user_agent(concat!("pony/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(READ_TIMEOUT)
            // A redirect could take the key to another server.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| connection_error(&error))?;
        Ok(OpenAi {
            name: NAME.into(),
            base_url: base_url.trim_end_matches('/').into(),
            key,
            client,
            listed: Mutex::default(),
            is_llama: AtomicBool::new(false),
            passes_calls: AtomicBool::new(false),
            levels: Levels::default(),
        })
    }

    /// For a server next to the main one. It does not get the raw replies of other servers, which
    /// could reject each other's.
    #[must_use]
    pub fn named(mut self, name: &str) -> Self {
        self.name = format!("{NAME}/{name}");
        self
    }

    fn authorize(&self, request: RequestBuilder) -> RequestBuilder {
        match &self.key {
            Some(key) => request.bearer_auth(key),
            None => request,
        }
    }

    /// Sends a request with the effort that the server takes.
    async fn answer(
        &self,
        request: &ModelRequest<'_>,
        mut body: Value,
    ) -> Result<Response, ProviderError> {
        if self.base_url == BASE_URL {
            return self.post(&body).await;
        }
        let (model, effort) = (request.model, request.effort);
        let first = self.levels.first(model, effort);
        let mut level = first;
        loop {
            level.set(&mut body, &self.base_url, effort);
            let error = match self.post(&body).await {
                Ok(response) => {
                    if level != first {
                        self.levels.remember(model, effort, level);
                    }
                    return Ok(response);
                }
                Err(error) => error,
            };
            level = level.after(effort, &error).ok_or(error)?;
        }
    }

    async fn post(&self, body: &Value) -> Result<Response, ProviderError> {
        let call = self
            .client
            .post(format!("{}/chat/completions", self.base_url))
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "text/event-stream")
            .body(body.to_string());
        let sent = self.authorize(call).send().await;
        let response = sent.map_err(|error| connection_error(&error))?;
        match response.status().is_success() {
            true => Ok(response),
            false => Err(status_error(response).await),
        }
    }

    async fn get(&self, url: &str) -> Option<Value> {
        let request = self.client.get(url).timeout(Duration::from_secs(5));
        let answer = self.authorize(request).send().await.ok()?;
        let body = answer.error_for_status().ok()?.bytes().await.ok()?;
        serde_json::from_slice(&body).ok()
    }

    /// What llama-server says about how it was started.
    async fn props(&self) -> Option<Value> {
        let root = self.base_url.trim_end_matches("/v1");
        self.get(&format!("{root}/props")).await
    }

    async fn listed(&self, model: &str) -> Option<Listed> {
        if let Some(listed) = self.listed.lock().unwrap().get(model) {
            return Some(*listed);
        }
        let list = self.get(&format!("{}/models", self.base_url)).await?;
        let listed = Listed {
            size: model_size(&list, model),
            sees: model_sees(&list, model),
        };
        self.listed.lock().unwrap().insert(model.into(), listed);
        Some(listed)
    }
}

/// What a list of models says about one of them.
#[derive(Clone, Copy)]
struct Listed {
    size: Option<u64>,
    sees: Option<bool>,
}

#[async_trait]
impl Provider for OpenAi {
    fn name(&self) -> &str {
        &self.name
    }

    async fn send(
        &self,
        request: ModelRequest<'_>,
        parts: &UnboundedSender<StreamPart>,
    ) -> Result<ModelReply, ProviderError> {
        let mut body = request_body(&request, self.base_url == BASE_URL, &self.name);
        if self.limits_thinking() {
            for (name, value) in request.tuning.for_llama() {
                body[name.as_str()] = value;
            }
            request.demand_call(&mut body, "required".into());
        }
        let mut response = self.answer(&request, body).await?;
        let mut reply = Reply::default();
        let mut buffer = Vec::new();
        let mut silence = Silence::new(&self.passes_calls);
        loop {
            let chunk = silence.wait(response.chunk()).await?;
            let Some(chunk) = chunk.map_err(|error| connection_error(&error))? else {
                break;
            };
            buffer.extend_from_slice(&chunk);
            let before = (reply.input_size(), reply.text_size());
            while let Some(end) = buffer.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = buffer.drain(..=end).collect();
                if reply.line(&line, parts)? {
                    return reply.finish(&request, &self.name);
                }
            }
            if self.limits_thinking() {
                if reply.input_size() > before.0 {
                    silence.piece(Piece::Call);
                } else if reply.text_size() > before.1 {
                    silence.piece(Piece::Text);
                }
            }
            if buffer.len() > MAX_LINE_BYTES {
                return Err(broken("The server sent a line that is too long.", false));
            }
        }
        reply.line(&buffer, parts)?;
        reply.finish(&request, &self.name)
    }

    async fn check(&self, model: &str) -> Result<(), ProviderError> {
        let request = self.client.get(format!("{}/models", self.base_url));
        let answer = self.authorize(request).send().await;
        let answer = answer.map_err(|error| connection_error(&error))?;
        // Not every server has this list.
        if answer.status() == StatusCode::NOT_FOUND {
            return Ok(());
        }
        if !answer.status().is_success() {
            return Err(status_error(answer).await);
        }
        let body = answer.bytes().await;
        let body = body.map_err(|error| connection_error(&error))?;
        let list: Value = serde_json::from_slice(&body).unwrap_or_default();
        // A server with a single model often takes any name for it.
        match list["data"].as_array() {
            Some(models) if models.len() > 1 && !models.iter().any(|m| m["id"] == model) => {
                Err(broken("The server does not have this model.", false))
            }
            _ => Ok(()),
        }
    }

    async fn context_size(&self, model: &str) -> Option<u64> {
        let known = model_info(model).map(|info| info.context);
        if self.base_url == BASE_URL {
            return known;
        }
        let size = self.props().await.as_ref().and_then(server_context);
        self.is_llama.store(size.is_some(), Ordering::Relaxed);
        match size {
            Some(size) => Some(size),
            None if known.is_some() => known,
            None => self.listed(model).await?.size,
        }
    }

    async fn sees_images(&self, model: &str) -> Option<bool> {
        if self.base_url == BASE_URL {
            return Some(true);
        }
        // llama-server only takes pictures if it was started with the file for them.
        if let Some(props) = self.props().await
            && let Some(sees) = props["modalities"]["vision"].as_bool()
        {
            return Some(sees);
        }
        self.listed(model).await?.sees
    }

    async fn model_file(&self) -> Option<String> {
        if self.base_url == BASE_URL {
            return None;
        }
        server_file(&self.props().await?)
    }

    async fn parallel_requests(&self) -> Option<usize> {
        if self.base_url == BASE_URL {
            return None;
        }
        server_slots(&self.base_url, self.props().await.as_ref())
    }

    fn limits_thinking(&self) -> bool {
        self.is_llama.load(Ordering::Relaxed)
    }
}

/// The size of a model in the answer to `/models`. The API itself has no field for it, but
/// OpenRouter and vLLM add one.
fn model_size(list: &Value, model: &str) -> Option<u64> {
    let models = list["data"].as_array()?;
    let model = models.iter().find(|entry| entry["id"] == model)?;
    ["context_length", "max_model_len"]
        .iter()
        .find_map(|name| model[name].as_u64())
        .filter(|size| *size > 0)
}

/// Whether a model takes pictures. OpenRouter has a list of what each one takes.
fn model_sees(list: &Value, model: &str) -> Option<bool> {
    let models = list["data"].as_array()?;
    let model = models.iter().find(|entry| entry["id"] == model)?;
    let takes = model["architecture"]["input_modalities"].as_array()?;
    Some(takes.iter().any(|kind| kind == "image"))
}

fn request_body(request: &ModelRequest<'_>, first_party: bool, name: &str) -> Value {
    let mut messages = vec![json!({ "role": "system", "content": request.system })];
    for message in request.messages {
        if first_party {
            add_message(&mut messages, message, name);
            continue;
        }
        for message in arrange(message) {
            add_message(&mut messages, &message, name);
        }
    }
    let mut body = json!({
        "model": request.model,
        "messages": messages,
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    // Some servers reject an empty list.
    if !request.tools.is_empty() {
        let tools = request.tools.iter().map(|tool| {
            json!({
                "type": "function",
                "function": {
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.input_schema,
                },
            })
        });
        body["tools"] = tools.collect();
    }
    if let Some(max) = request.max_output {
        // OpenAI's newer models reject the old name, and other servers may only know that one.
        let name = match first_party {
            true => "max_completion_tokens",
            false => "max_tokens",
        };
        body[name] = max.into();
    }
    request.tuning.add_to(&mut body);
    // Other servers can refuse it, so `answer` sees to them.
    if first_party && is_reasoning_model(request.model) {
        body["reasoning_effort"] = match request.effort {
            Effort::Max => "xhigh",
            effort => effort.as_str(),
        }
        .into();
    }
    body
}

/// Models such as gpt-4o reject an effort.
fn is_reasoning_model(model: &str) -> bool {
    let is_o = model.starts_with('o') && model[1..].starts_with(|c: char| c.is_ascii_digit());
    let version = model.strip_prefix("gpt-").and_then(|rest| {
        let digits = rest.split(|c: char| !c.is_ascii_digit()).next()?;
        digits.parse::<u32>().ok()
    });
    is_o || version.is_some_and(|version| version >= 5)
}

/// One message can become several, because each tool result is a message of its own here.
fn add_message(messages: &mut Vec<Value>, message: &Message, name: &str) {
    if let Some(raw) = message.raw.as_ref().filter(|raw| raw.provider == name) {
        messages.push(raw.content.clone());
        return;
    }
    if message.role == Role::Assistant {
        let calls = message.tool_uses();
        let calls = calls.map(|call| call_json(call.id, call.name, call.input));
        messages.push(assistant_json(&message.text(), calls.collect(), ""));
        return;
    }
    let mut parts = Vec::new();
    for block in &message.content {
        match block {
            Block::Text { text } if !text.is_empty() => {
                parts.push(json!({ "type": "text", "text": text }));
            }
            Block::Image { image } => parts.push(image_json(image)),
            Block::ToolResult {
                tool_use_id,
                text,
                image,
                is_error,
            } => {
                let text = match is_error {
                    true => format!("Error: {text}"),
                    false => text.clone(),
                };
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": tool_use_id,
                    "content": text,
                }));
                // A result can only hold text, so an image follows in a message.
                parts.extend(image.as_ref().map(image_json));
            }
            _ => {}
        }
    }
    // Plain text is what every server understands.
    let only_text: Option<Vec<_>> = parts.iter().map(|part| part["text"].as_str()).collect();
    let content = match only_text {
        _ if parts.is_empty() => return,
        Some(texts) => texts.join("\n\n").into(),
        None => Value::Array(parts),
    };
    messages.push(json!({ "role": "user", "content": content }));
}

fn image_json(image: &ImageData) -> Value {
    let url = format!("data:{};base64,{}", image.media_type, image.data);
    json!({ "type": "image_url", "image_url": { "url": url } })
}

pub fn call_json(id: &str, name: &str, input: &Value) -> Value {
    json!({
        "id": id,
        "type": "function",
        "function": { "name": name, "arguments": input.to_string() },
    })
}

fn assistant_json(text: &str, calls: Vec<Value>, reasoning: &str) -> Value {
    let mut message = json!({ "role": "assistant", "content": text });
    if !calls.is_empty() {
        message["tool_calls"] = calls.into();
    }
    // Servers that send reasoning want it back, so that the model can go on with it.
    if !reasoning.is_empty() {
        message["reasoning_content"] = reasoning.into();
    }
    message
}

/// A reply while it arrives.
#[derive(Default)]
struct Reply {
    text: String,
    reasoning: String,
    calls: Vec<PartialCall>,
    stop: Option<String>,
    usage: Usage,
    model: Option<String>,
}

#[derive(Default)]
struct PartialCall {
    index: Option<u64>,
    id: String,
    name: String,
    arguments: String,
}

impl Reply {
    /// How much of the calls' input is there.
    fn input_size(&self) -> usize {
        self.calls.iter().map(|call| call.arguments.len()).sum()
    }

    fn text_size(&self) -> usize {
        self.text.len() + self.reasoning.len()
    }

    /// Reads one line of the stream. Returns whether it was the last one.
    fn line(
        &mut self,
        line: &[u8],
        parts: &UnboundedSender<StreamPart>,
    ) -> Result<bool, ProviderError> {
        let line = String::from_utf8_lossy(line);
        let Some(data) = line.trim().strip_prefix("data:") else {
            return Ok(false);
        };
        let data = data.trim();
        if data == "[DONE]" {
            return Ok(true);
        }
        if data.is_empty() {
            return Ok(false);
        }
        let chunk: Value = serde_json::from_str(data)
            .map_err(|error| broken(&format!("The server sent invalid data: {error}"), false))?;
        if !chunk["error"].is_null() {
            let status = chunk["error"]["code"].as_u64().unwrap_or(500);
            return Err(api_error(status, &chunk));
        }
        self.chunk(&chunk, parts);
        Ok(false)
    }

    fn chunk(&mut self, chunk: &Value, parts: &UnboundedSender<StreamPart>) {
        // The receiver only goes away when the turn was cancelled.
        let send = |part| drop(parts.send(part));
        if let Some(model) = chunk["model"].as_str().filter(|model| !model.is_empty()) {
            self.model = Some(model.into());
        }
        if chunk["usage"].is_object() {
            self.usage = usage(&chunk["usage"]);
        }
        let choice = &chunk["choices"][0];
        if let Some(stop) = choice["finish_reason"].as_str() {
            self.stop = Some(stop.into());
        }
        let delta = &choice["delta"];
        let reasoning = ["reasoning_content", "reasoning"]
            .iter()
            .find_map(|name| delta[name].as_str());
        if let Some(text) = reasoning.filter(|text| !text.is_empty()) {
            self.reasoning.push_str(text);
            send(StreamPart::Reasoning(text.into()));
        }
        if let Some(text) = delta["content"].as_str().filter(|text| !text.is_empty()) {
            self.text.push_str(text);
            send(StreamPart::Text(text.into()));
        }
        for part in delta["tool_calls"].as_array().into_iter().flatten() {
            let index = part["index"].as_u64();
            let function = &part["function"];
            let known = match index {
                Some(_) => self.calls.iter().position(|call| call.index == index),
                // Some servers leave out the index and send each call whole.
                None => None,
            };
            let at = known.unwrap_or_else(|| {
                self.calls.push(PartialCall {
                    index,
                    ..PartialCall::default()
                });
                self.calls.len() - 1
            });
            let call = &mut self.calls[at];
            if let Some(id) = part["id"].as_str().filter(|_| call.id.is_empty()) {
                call.id = id.into();
            }
            if let Some(name) = function["name"].as_str()
                && call.name.is_empty()
                && !name.is_empty()
            {
                call.name = name.into();
                send(StreamPart::ToolCall { name: name.into() });
            }
            match &function["arguments"] {
                Value::String(text) => call.arguments.push_str(text),
                Value::Object(_) => call.arguments = function["arguments"].to_string(),
                _ => {}
            }
        }
    }

    fn finish(self, request: &ModelRequest<'_>, name: &str) -> Result<ModelReply, ProviderError> {
        let Some(stop) = self.stop else {
            return Err(broken("The connection ended before the reply did.", true));
        };
        let mut content = Vec::new();
        if !self.reasoning.trim().is_empty() {
            let text = self.reasoning.clone();
            content.push(Block::Reasoning { text });
        }
        if !self.text.trim().is_empty() {
            let text = self.text.clone();
            content.push(Block::Text { text });
        }
        let mut calls = Vec::new();
        for (index, call) in self.calls.into_iter().enumerate() {
            let input = mend::arguments(&call.arguments);
            let id = match call.id.is_empty() {
                true => format!("call_{index}_{}", pony_protocol::new_id()),
                false => call.id,
            };
            calls.push(call_json(&id, &call.name, &input));
            content.push(Block::ToolUse {
                id,
                name: call.name,
                input,
            });
        }
        let stop = match stop.as_str() {
            "length" => Stop::MaxTokens,
            "content_filter" => Stop::Refusal(None),
            // Some servers report a normal end after a call.
            "stop" | "tool_calls" | "function_call" => match calls.is_empty() {
                true => Stop::EndTurn,
                false => Stop::ToolUse,
            },
            other => Stop::Other(other.into()),
        };
        let raw = assistant_json(&self.text, calls, &self.reasoning);
        let mut reply = ModelReply {
            message: Message {
                role: Role::Assistant,
                content,
                raw: Some(RawReply {
                    provider: name.into(),
                    content: raw,
                }),
            },
            stop,
            usage: self.usage,
            model: self.model.unwrap_or_else(|| request.model.into()),
        };
        mend::written_calls(&mut reply, request.tools);
        Ok(reply)
    }
}

fn usage(usage: &Value) -> Usage {
    let count = |value: &Value| value.as_u64().unwrap_or(0);
    let cached = count(&usage["prompt_tokens_details"]["cached_tokens"]);
    Usage {
        input: count(&usage["prompt_tokens"]).saturating_sub(cached),
        output: count(&usage["completion_tokens"]),
        cache_read: cached,
        cache_write: 0,
    }
}

async fn status_error(response: Response) -> ProviderError {
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    let json = serde_json::from_str(&body).unwrap_or_else(|_| {
        let text = body.trim();
        let text: String = text.chars().take(500).collect();
        json!({ "error": { "message": text } })
    });
    api_error(status.as_u16().into(), &json)
}

fn api_error(status: u64, body: &Value) -> ProviderError {
    let error = &body["error"];
    let message = error["message"].as_str().or(error.as_str());
    let message = message.or(body["message"].as_str()).unwrap_or_default();
    let code = error["code"].as_str().unwrap_or_default();
    let kind = match status {
        401..=403 => ErrorKind::Credentials,
        429 => ErrorKind::RateLimit,
        400..=499 => ErrorKind::InvalidRequest,
        500..=599 => ErrorKind::Unavailable,
        _ => ErrorKind::Other,
    };
    let too_long = code == "context_length_exceeded" || is_too_long(message);
    let name = u16::try_from(status)
        .ok()
        .and_then(|status| StatusCode::from_u16(status).ok());
    let name = name.map_or_else(|| status.to_string(), |status| status.to_string());
    ProviderError {
        kind,
        message: match message.is_empty() {
            true => format!("The server answered {name}."),
            false => format!("The server answered {name}: {message}"),
        },
        too_long,
        retryable: !too_long
            && code != "insufficient_quota"
            && matches!(status, 408 | 409 | 429 | 500..=599),
    }
}

fn connection_error(error: &reqwest::Error) -> ProviderError {
    let mut message = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        message = format!("{message}: {cause}");
        source = cause.source();
    }
    ProviderError {
        kind: ErrorKind::Connection,
        message,
        too_long: false,
        retryable: !error.is_builder(),
    }
}

fn broken(message: &str, retryable: bool) -> ProviderError {
    ProviderError {
        kind: ErrorKind::Connection,
        message: message.into(),
        too_long: false,
        retryable,
    }
}

#[cfg(test)]
mod tests;
