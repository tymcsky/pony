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
