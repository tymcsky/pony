//! The Anthropic Messages API, through the official SDK.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use anthropic::{
    ApiErrorKind, CallError, Client, StreamError, Unvalidated,
    error::{ParseJsonError, RequestError},
    streaming::{BetaMessageAccumulator, EventStream},
    types::beta::messages::{
        BetaContentBlock as ContentBlock, BetaContentBlockDelta as Delta,
        BetaContentBlockStartEventContentBlock as StartBlock, BetaMessage,
        BetaMessageStreamEvent as StreamEvent, BetaStopReason as StopReason,
    },
    types::models::ModelListParams,
};
use async_trait::async_trait;
use pony_protocol::{
    Usage,
    model::{Block, ImageData, Message, RawReply, Role},
};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;

use crate::{
    ErrorKind, ModelReply, ModelRequest, Provider, ProviderError, Stop, StreamPart, is_too_long,
    mend, model_info,
    notes::arrange,
    server_context, server_file, server_slots,
    silence::{Piece, Silence},
};

const NAME: &str = "anthropic";
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

pub struct Anthropic {
    name: String,
    client: Client,
    /// Whether the server is a llama-server, which has fields of its own.
    is_llama: AtomicBool,
    /// Whether it sent the input of a call in pieces.
    passes_calls: AtomicBool,
}

impl Anthropic {
    pub fn new(client: Client) -> Self {
        Anthropic {
            name: NAME.into(),
            client,
            is_llama: AtomicBool::new(false),
            passes_calls: AtomicBool::new(false),
        }
    }

    /// For a server next to the main one. It does not get the raw replies of other servers, which
    /// could reject each other's.
    #[must_use]
    pub fn named(mut self, name: &str) -> Self {
        self.name = format!("{NAME}/{name}");
        self
    }

    /// Gateways can reject optional fields, so those are only sent to Anthropic itself.
    fn is_first_party(&self) -> bool {
        let url = self.client.base_url();
        url.trim_end_matches('/') == "https://api.anthropic.com"
    }

    /// What llama-server says about how it was started.
    async fn props(&self) -> Option<Value> {
        let url = format!("{}/props", self.client.base_url().trim_end_matches('/'));
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build();
        let answer = client.ok()?.get(url).send().await.ok()?;
        let body = answer.error_for_status().ok()?.bytes().await.ok()?;
        serde_json::from_slice(&body).ok()
    }
}

#[async_trait]
impl Provider for Anthropic {
    fn name(&self) -> &str {
        &self.name
    }

    async fn send(
        &self,
        request: ModelRequest<'_>,
        parts: &UnboundedSender<StreamPart>,
    ) -> Result<ModelReply, ProviderError> {
        let first_party = self.is_first_party();
        let mut body = request_body(&request, first_party, &self.name);
        if self.limits_thinking() {
            body["extra_params"] = request.tuning.for_llama().into();
            request.demand_call(&mut body, json!({ "type": "any" }));
        }
        let mut call = self
            .client
            .post::<EventStream<StreamEvent>>("/v1/messages")
            .query("beta", "true")
            .json_body(&body);
        if body.get("fallbacks").is_some() {
            call = call.header("anthropic-beta", FALLBACK_BETA);
        }
        let mut stream = call.unvalidated().await.map_err(call_error)?;
        let mut message = BetaMessageAccumulator::new();
        let mut silence = Silence::new(&self.passes_calls);
        while let Some(event) = silence
            .wait(stream.try_next())
            .await?
            .map_err(stream_error)?
        {
            let event = read_event(&event).map_err(|error| ProviderError {
                kind: ErrorKind::Other,
                message: error.to_string(),
                too_long: false,
                retryable: false,
            })?;
            message.push(&event);
            if self.limits_thinking() {
                listen(&mut silence, &event);
            }
            if let Some(part) = stream_part(&event) {
                // The receiver only goes away when the turn was cancelled.
                let _ = parts.send(part);
            }
        }
        let message = message.finish().map_err(|error| ProviderError {
            kind: ErrorKind::Connection,
            message: error.to_string(),
            too_long: false,
            retryable: true,
        })?;
        let mut reply = reply(&message, &self.name);
        mend::written_calls(&mut reply, request.tools);
        Ok(reply)
    }

    async fn check(&self, model: &str) -> Result<(), ProviderError> {
        let models = self.client.models();
        if self.is_first_party() {
            return models.retrieve(model).await.map(drop).map_err(call_error);
        }
        // Other servers may describe their models in another way. An answer is enough.
        let list = models.list(ModelListParams::new()).await;
        match list.map(drop).map_err(call_error) {
            Err(error) if matches!(error.kind, ErrorKind::Connection | ErrorKind::Credentials) => {
                Err(error)
            }
            _ => Ok(()),
        }
    }

    async fn context_size(&self, model: &str) -> Option<u64> {
        let known = model_info(model).map(|info| info.context);
        if self.is_first_party() {
            return known;
        }
        // llama-server answers to every name, also to that of a Claude model.
        let size = self.props().await.as_ref().and_then(server_context);
        self.is_llama.store(size.is_some(), Ordering::Relaxed);
        size.or(known)
    }

    fn limits_thinking(&self) -> bool {
        self.is_llama.load(Ordering::Relaxed)
    }

    async fn sees_images(&self, model: &str) -> Option<bool> {
        if self.is_first_party() {
            return Some(true);
        }
        let props = self.props().await;
        let sees = props.and_then(|props| props["modalities"]["vision"].as_bool());
        sees.or(model_info(model).map(|_| true))
    }

    async fn model_file(&self) -> Option<String> {
        if self.is_first_party() {
            return None;
        }
        server_file(&self.props().await?)
    }

    async fn parallel_requests(&self) -> Option<usize> {
        if self.is_first_party() {
            return None;
        }
        server_slots(self.client.base_url(), self.props().await.as_ref())
    }
}

fn listen(silence: &mut Silence, event: &StreamEvent) {
    if let StreamEvent::ContentBlockDelta(event) = event {
        silence.piece(match event.delta {
            Delta::InputJson(_) => Piece::Call,
            _ => Piece::Text,
        });
    }
}

/// Reads one event. Compatible servers such as llama-server leave out the fields that are still
/// empty when a block starts, and the SDK would reject the whole reply for that.
fn read_event(event: &Unvalidated<StreamEvent>) -> Result<StreamEvent, ParseJsonError> {
    let error = match StreamEvent::try_from(event) {
        Ok(event) => return Ok(event),
        Err(error) => error,
    };
    let Ok(mut json) = serde_json::from_str::<Value>(event.as_json_str()) else {
        return Err(error);
    };
    let Some(block) = json["content_block"].as_object_mut() else {
        return Err(error);
    };
    let empty = match block.get("type").and_then(Value::as_str) {
        Some("text") => vec![("text", json!(""))],
        Some("thinking") => vec![("thinking", json!("")), ("signature", json!(""))],
        Some("tool_use") => vec![("input", json!({}))],
        _ => return Err(error),
    };
    for (name, value) in empty {
        block.entry(name).or_insert(value);
    }
    let completed = json.to_string().parse::<Unvalidated<StreamEvent>>();
    completed
        .ok()
        .and_then(|event| StreamEvent::try_from(event).ok())
        .ok_or(error)
}

fn request_body(request: &ModelRequest<'_>, first_party: bool, name: &str) -> Value {
    let messages: Vec<_> = if first_party {
        let messages = request.messages.iter();
        messages
            .map(|message| message_json(message, name))
            .collect()
    } else {
        let messages = request.messages.iter().flat_map(arrange);
        messages
            .map(|message| message_json(&message, name))
            .collect()
    };
    let info = model_info(request.model);
    let tools: Vec<_> = request
        .tools
        .iter()
        .map(|tool| {
            let mut json = json!({
                "name": tool.name,
                "description": tool.description,
                "input_schema": tool.input_schema,
            });
            if first_party {
                // Long inputs, such as whole files, then arrive while they are written.
                json["eager_input_streaming"] = true.into();
            }
            json
        })
        .collect();
    let cache = json!({ "type": "ephemeral" });
    let mut body = json!({
        "model": request.model,
        "max_tokens": request
            .max_output
            .unwrap_or_else(|| info.map_or(64_000, |info| info.max_output)),
        "stream": true,
        // One breakpoint after the fixed part, and an automatic one that moves with the messages.
        "system": [{ "type": "text", "text": request.system, "cache_control": cache }],
        "cache_control": cache,
        "tools": tools,
        "messages": messages,
    });
    if info.is_none_or(|info| info.adaptive_thinking) {
        body["thinking"] = json!({ "type": "adaptive", "display": "summarized" });
        body["output_config"] = json!({ "effort": request.effort.as_str() });
    }
    request.tuning.add_to(&mut body);
    if let Some(top_k) = request.tuning.top_k {
        body["top_k"] = top_k.into();
    }
    if first_party && info.is_some_and(|info| info.fallback) {
        body["fallbacks"] = "default".into();
    }
    body
}

fn message_json(message: &Message, name: &str) -> Value {
    if let Some(raw) = message.raw.as_ref().filter(|raw| raw.provider == name) {
        return json!({ "role": "assistant", "content": raw.content });
    }
    let content: Vec<_> = message.content.iter().filter_map(block_json).collect();
    let role = match message.role {
        Role::User => "user",
        Role::Assistant => "assistant",
    };
    json!({ "role": role, "content": content })
}

fn block_json(block: &Block) -> Option<Value> {
    Some(match block {
        Block::Text { text } if text.is_empty() => return None,
        Block::Text { text } => json!({ "type": "text", "text": text }),
        Block::Image { image } => image_json(image),
        Block::Reasoning { .. } => return None,
        Block::ToolUse { id, name, input } => {
            json!({ "type": "tool_use", "id": id, "name": name, "input": input })
        }
        Block::ToolResult {
            tool_use_id,
            text,
            image,
            is_error,
        } => {
            let mut content = Vec::new();
            if !text.is_empty() {
                content.push(json!({ "type": "text", "text": text }));
            }
            content.extend(image.as_ref().map(image_json));
            json!({
                "type": "tool_result",
                "tool_use_id": tool_use_id,
                "content": content,
                "is_error": is_error,
            })
        }
    })
}

fn image_json(image: &ImageData) -> Value {
    json!({
        "type": "image",
        "source": { "type": "base64", "media_type": image.media_type, "data": image.data },
    })
}

fn stream_part(event: &StreamEvent) -> Option<StreamPart> {
    match event {
        StreamEvent::ContentBlockDelta(event) => match &event.delta {
            Delta::Text(delta) => Some(StreamPart::Text(delta.text.clone())),
            Delta::Thinking(delta) => Some(StreamPart::Reasoning(delta.thinking.clone())),
            _ => None,
        },
        StreamEvent::ContentBlockStart(event) => match &event.content_block {
            StartBlock::ToolUse(call) => Some(StreamPart::ToolCall {
                name: call.name.clone(),
            }),
            _ => None,
        },
        _ => None,
    }
}

fn reply(message: &BetaMessage, name: &str) -> ModelReply {
    // After a fallback, reasoning and calls that come before the switch belong to the model that
    // declined. They must be neither run nor sent back.
    let switch = (message.content.iter()).rposition(|block| block.kind() == "fallback");
    let kept: Vec<_> = message
        .content
        .iter()
        .enumerate()
        .filter(|(index, block)| match block.kind() {
            "text" => !matches!(block, ContentBlock::Text(text) if text.text.is_empty()),
            "fallback" => true,
            _ => switch.is_none_or(|switch| *index > switch),
        })
        .map(|(_, block)| block)
        .collect();
    let content = kept
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text(text) => Some(Block::Text {
                text: text.text.clone(),
            }),
            ContentBlock::Thinking(block) if !block.thinking.is_empty() => Some(Block::Reasoning {
                text: block.thinking.clone(),
            }),
            ContentBlock::ToolUse(call) => Some(Block::ToolUse {
                id: call.id.clone(),
                name: call.name.clone(),
                input: mend::again(serde_json::to_value(&call.input).unwrap_or_default()),
            }),
            _ => None,
        })
        .collect();
    let mut raw = serde_json::to_value(&kept).unwrap_or_default();
    for block in raw.as_array_mut().into_iter().flatten() {
        if block["type"] == "tool_use" {
            block["input"] = mend::again(block["input"].take());
        }
    }
    let usage = &message.usage;
    ModelReply {
        message: Message {
            role: Role::Assistant,
            content,
            raw: Some(RawReply {
                provider: name.into(),
                content: raw,
            }),
        },
        stop: stop(message),
        usage: Usage {
            input: count(Some(usage.input_tokens)),
            output: count(Some(usage.output_tokens)),
            cache_read: count(usage.cache_read_input_tokens),
            cache_write: count(usage.cache_creation_input_tokens),
        },
        model: message.model.as_str().into(),
    }
}

fn count(tokens: Option<i64>) -> u64 {
    tokens.and_then(|n| u64::try_from(n).ok()).unwrap_or(0)
}

fn stop(message: &BetaMessage) -> Stop {
    match &message.stop_reason {
        Some(StopReason::EndTurn | StopReason::StopSequence) => Stop::EndTurn,
        Some(StopReason::ToolUse) => Stop::ToolUse,
        Some(StopReason::PauseTurn) => Stop::Pause,
        Some(StopReason::MaxTokens) => Stop::MaxTokens,
        Some(StopReason::ModelContextWindowExceeded) => Stop::ContextFull,
        Some(StopReason::Refusal) => {
            let details = serde_json::to_value(&message.stop_details).unwrap_or_default();
            Stop::Refusal(details["explanation"].as_str().map(Into::into))
        }
        Some(other) => Stop::Other(other.as_str().into()),
        None => Stop::Other("no reason given".into()),
    }
}

fn call_error(error: CallError) -> ProviderError {
    let kind = match &error {
        CallError::Api(error) => kind(error.kind()),
        CallError::Request(
            RequestError::MissingCredentials { .. } | RequestError::Credentials(_),
        ) => ErrorKind::Credentials,
        CallError::Request(_) => ErrorKind::InvalidRequest,
        CallError::Timeout(_) | CallError::Connection(_) => ErrorKind::Connection,
        _ => ErrorKind::Other,
    };
    let message = error.to_string();
    ProviderError {
        kind,
        too_long: is_too_long(&message),
        message,
        // The SDK has already retried what can be retried.
        retryable: false,
    }
}

/// The SDK does not retry once a stream has started, so the engine has to.
fn stream_error(error: StreamError) -> ProviderError {
    let (kind, retryable) = match &error {
        StreamError::Event(event) => (kind(event.kind()), event.is_retryable()),
        StreamError::Timeout(_) | StreamError::Connection(_) => (ErrorKind::Connection, true),
        _ => (ErrorKind::Other, false),
    };
    let message = error.to_string();
    ProviderError {
        kind,
        too_long: is_too_long(&message),
        message,
        retryable,
    }
}

fn kind(kind: ApiErrorKind) -> ErrorKind {
    match kind {
        ApiErrorKind::Authentication
        | ApiErrorKind::PermissionDenied
        | ApiErrorKind::PaymentRequired => ErrorKind::Credentials,
        ApiErrorKind::RateLimit => ErrorKind::RateLimit,
        ApiErrorKind::BadRequest | ApiErrorKind::NotFound | ApiErrorKind::ContentTooLarge => {
            ErrorKind::InvalidRequest
        }
        ApiErrorKind::InternalServerError
        | ApiErrorKind::ServiceUnavailable
        | ApiErrorKind::Overloaded => ErrorKind::Unavailable,
        _ => ErrorKind::Other,
    }
}

#[cfg(test)]
mod tests;
