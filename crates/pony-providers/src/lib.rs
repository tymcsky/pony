//! Adapters between Pony and model APIs.
//!
//! An adapter turns a [`ModelRequest`] into one API call, reports text while it arrives, and
//! returns the whole [`ModelReply`]. Nothing outside this crate knows what an API looks like.

pub mod anthropic;
mod catalog;
pub mod openai;

use async_trait::async_trait;
use pony_protocol::{
    Effort, Usage,
    model::{Message, ToolSpec},
};
use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;

pub use catalog::{MODELS, ModelInfo, cost_usd, model_info};

/// One request. `system`, `tools` and earlier `messages` must not change during a session, because
/// both caching and replayed reasoning depend on them.
#[derive(Clone, Copy, Debug)]
pub struct ModelRequest<'a> {
    pub model: &'a str,
    pub effort: Effort,
    pub system: &'a str,
    pub tools: &'a [ToolSpec],
    pub messages: &'a [Message],
    /// How long the reply can be, with what the model thinks. `None` leaves it to the adapter.
    pub max_output: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamPart {
    Text(String),
    Reasoning(String),
    /// The model started to write a tool call.
    ToolCall {
        name: String,
    },
}

#[derive(Clone, Debug)]
pub struct ModelReply {
    pub message: Message,
    pub stop: Stop,
    pub usage: Usage,
    /// The model that answered. It can differ from the one that was asked.
    pub model: String,
}

/// Why the model stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    EndTurn,
    /// The only stop after which tool calls may be run.
    ToolUse,
    /// The API paused a long turn. Send the conversation again to continue.
    Pause,
    MaxTokens,
    ContextFull,
    Refusal(Option<String>),
    Other(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    Credentials,
    RateLimit,
    InvalidRequest,
    Unavailable,
    Connection,
    Other,
}

#[derive(Clone, Debug, thiserror::Error)]
#[error("{message}")]
pub struct ProviderError {
    pub kind: ErrorKind,
    pub message: String,
    /// Whether the conversation is too long for the model.
    pub too_long: bool,
    /// Whether sending the same request again can succeed.
    pub retryable: bool,
}

#[async_trait]
pub trait Provider: Send + Sync {
    fn name(&self) -> &str;

    /// Sends a request. Dropping the future cancels it.
    async fn send(
        &self,
        request: ModelRequest<'_>,
        parts: &UnboundedSender<StreamPart>,
    ) -> Result<ModelReply, ProviderError>;

    /// Whether the server can be reached and knows the model. This uses no tokens.
    async fn check(&self, model: &str) -> Result<(), ProviderError>;

    /// How many tokens a conversation with the model can have. `None` if that is not known.
    async fn context_size(&self, model: &str) -> Option<u64> {
        model_info(model).map(|info| info.context)
    }

    /// How many requests the server works on at the same time. `None` if there is no limit that
    /// matters here.
    async fn parallel_requests(&self) -> Option<usize> {
        None
    }
}

/// There is no code for this error. Anthropic says "prompt is too long", llama-server "exceeds the
/// available context size", and others "maximum context length is".
fn is_too_long(message: &str) -> bool {
    let message = message.to_lowercase();
    message.contains("prompt is too long")
        || message.contains("maximum context length")
        || (message.contains("exceed") && message.contains("context"))
}

/// The answer of llama-server to `/props`, as far as it matters here.
fn server_context(props: &Value) -> Option<u64> {
    props["default_generation_settings"]["n_ctx"]
        .as_u64()
        .filter(|size| *size > 0)
}

/// How many requests a server at `url` takes at once. llama-server says it in `props`. Any other
/// server on this computer probably has room for one conversation only.
fn server_slots(url: &str, props: Option<&Value>) -> Option<usize> {
    let slots = props.and_then(|props| props["total_slots"].as_u64());
    let slots = slots.and_then(|slots| usize::try_from(slots).ok());
    let host = url.split_once("://").map_or(url, |(_, rest)| rest);
    let local = ["127.", "localhost", "[::1]", "0.0.0.0"];
    let is_local = local.iter().any(|name| host.starts_with(name));
    slots.filter(|slots| *slots > 0).or(is_local.then_some(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_local_server_takes_one_request_unless_it_says_more() {
        let props = json!({ "total_slots": 4 });
        let local = "http://127.0.0.1:8080";
        assert_eq!(server_slots(local, Some(&props)), Some(4));
        assert_eq!(server_slots(local, None), Some(1));
        assert_eq!(server_slots("http://localhost:1234/v1", None), Some(1));
        assert_eq!(server_slots("https://openrouter.ai/api/v1", None), None);
    }
}
