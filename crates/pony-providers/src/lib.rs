//! Adapters between Pony and model APIs.
//!
//! An adapter turns a [`ModelRequest`] into one API call, reports text while it arrives, and
//! returns the whole [`ModelReply`]. Nothing outside this crate knows what an API looks like.

pub mod anthropic;
mod catalog;
mod describe;
mod mend;
mod notes;
pub mod openai;
mod silence;

use async_trait::async_trait;
use pony_protocol::{
    Effort, Usage,
    model::{Block, Message, ToolSpec},
};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc::UnboundedSender;

pub use catalog::{MODELS, ModelInfo, cost_usd, model_info};
pub use describe::describe;
pub use mend::{calls_without_wait, set_text, take_calls};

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
    pub tuning: Tuning,
}

impl ModelRequest<'_> {
    /// Puts `choice` into the body if the reply has to be a call. It is what the API calls that.
    fn demand_call(&self, body: &mut Value, choice: Value) {
        if self.tuning.must_call && !self.tools.is_empty() {
            body["tool_choice"] = choice;
        }
    }
}

/// How a model writes. What is not set is left to the server.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tuning {
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub top_k: Option<u32>,
    /// Only llama-server knows this one.
    pub min_p: Option<f64>,
    /// How much less likely words are that were there before. Only llama-server gets it.
    pub repeat_penalty: Option<f64>,
    /// The same, but once for each word, however often it was there.
    pub presence_penalty: Option<f64>,
    /// After how many tokens the model has to stop thinking and act.
    pub max_thinking_tokens: Option<u64>,
    /// What the server then puts at the end of the thoughts, if the usual text does not fit.
    pub last_thought: Option<&'static str>,
    /// Whether the reply has to be a tool call. Only llama-server gets it, because others refuse it for some
    /// models.
    pub must_call: bool,
}

/// What ends the thoughts of a model that thought for too long. llama-server puts it there. It names
/// the next step, because a model that is only told to act likes to make some call that needs no
/// thought, and then thinks about the same thing again.
const ENOUGH: &str = "\n\nThat is enough thinking. My last idea is good enough to try. If a file has \
                      to change for it, I change that file now, in this step, and test it after \
                      that. I do not look again at what I have already seen.\n";

/// Shortens what the model thought in a reply to about the last `keep` bytes, where the conclusion
/// is, and returns how many bytes that saves. With `change` off it only counts. This is only for
/// servers that do not sign thoughts, such as llama-server.
pub fn shorten_reasoning(message: &mut Message, keep: usize, change: bool) -> usize {
    let mut saved = 0;
    let shorten = |text: &mut String| {
        if text.len() <= keep * 2 {
            return 0;
        }
        let mut start = text.len() - keep;
        while !text.is_char_boundary(start) {
            start += 1;
        }
        if change {
            *text = format!("… {}", &text[start..]);
        }
        start
    };
    for block in &mut message.content {
        if let Block::Reasoning { text } = block {
            saved += shorten(text);
        }
    }
    // The same text is in the raw reply, which is what the server gets.
    match message.raw.as_mut().map(|raw| &mut raw.content) {
        Some(Value::Array(blocks)) => {
            for block in blocks {
                if let Some(Value::String(text)) = block.get_mut("thinking") {
                    shorten(text);
                }
            }
        }
        Some(Value::Object(reply)) => {
            if let Some(Value::String(text)) = reply.get_mut("reasoning_content") {
                shorten(text);
            }
        }
        _ => {}
    }
    saved
}

impl Tuning {
    /// The fields that all servers share.
    fn add_to(&self, body: &mut Value) {
        if let Some(temperature) = self.temperature {
            body["temperature"] = temperature.into();
        }
        if let Some(top_p) = self.top_p {
            body["top_p"] = top_p.into();
        }
    }

    /// The fields that only llama-server has.
    fn for_llama(&self) -> Map<String, Value> {
        let mut fields = Map::new();
        // Templates that know one of these names keep all thoughts of the model then, not only the last ones. The
        // start of the conversation also stays the same, so the server need not read it again.
        let keep = json!({ "preserve_thinking": true, "clear_thinking": false });
        fields.insert("chat_template_kwargs".into(), keep);
        if let Some(top_k) = self.top_k {
            fields.insert("top_k".into(), top_k.into());
        }
        if let Some(min_p) = self.min_p {
            fields.insert("min_p".into(), min_p.into());
        }
        if let Some(penalty) = self.repeat_penalty {
            fields.insert("repeat_penalty".into(), penalty.into());
        }
        if let Some(penalty) = self.presence_penalty {
            fields.insert("presence_penalty".into(), penalty.into());
        }
        if let Some(max) = self.max_thinking_tokens {
            fields.insert("reasoning_budget_tokens".into(), max.into());
            fields.insert(
                "reasoning_budget_message".into(),
                self.last_thought.unwrap_or(ENOUGH).into(),
            );
        }
        fields
    }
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

    /// Whether the server can end the thoughts of a model. It is known after
    /// [`Provider::context_size`].
    fn limits_thinking(&self) -> bool {
        false
    }

    /// How many tokens a conversation with the model can have. `None` if that is not known.
    async fn context_size(&self, model: &str) -> Option<u64> {
        model_info(model).map(|info| info.context)
    }

    /// Whether the model can see pictures. `None` if that is not known.
    async fn sees_images(&self, _model: &str) -> Option<bool> {
        None
    }

    /// The file of the model that the server has loaded, if it says so.
    async fn model_file(&self) -> Option<String> {
        None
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

/// The file of the model that llama-server has loaded.
fn server_file(props: &Value) -> Option<String> {
    props["model_path"].as_str().map(Into::into)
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
    use pony_protocol::model::{RawReply, Role};

    use super::*;

    #[test]
    fn a_local_server_takes_one_request_unless_it_says_more() {
        let props = json!({ "total_slots": 4 });
        let local = "http://127.0.0.1:8080";
        assert_eq!(server_slots(local, Some(&props)), Some(4));
        assert_eq!(server_file(&props), None);
        let props = json!({ "model_path": "/models/a.gguf" });
        assert_eq!(server_file(&props).as_deref(), Some("/models/a.gguf"));
        assert_eq!(server_slots(local, None), Some(1));
        assert_eq!(server_slots("http://localhost:1234/v1", None), Some(1));
        assert_eq!(server_slots("https://openrouter.ai/api/v1", None), None);
    }

    #[test]
    fn old_thoughts_keep_their_end() {
        let thought = format!("{}é so I do this", "hm ".repeat(100));
        let raws = [
            json!([{"type": "thinking", "thinking": thought}, {"type": "text", "text": "Hi"}]),
            json!({"role": "assistant", "content": "Hi", "reasoning_content": thought}),
        ];
        for content in raws {
            let reasoning = Block::Reasoning {
                text: thought.clone(),
            };
            let mut message = Message {
                role: Role::Assistant,
                content: vec![reasoning],
                raw: Some(RawReply {
                    provider: "x".into(),
                    content,
                }),
            };
            let before = message.clone();
            let saved = shorten_reasoning(&mut message, 14, false);
            assert_eq!(message, before);
            assert_eq!(shorten_reasoning(&mut message, 14, true), saved);
            assert!(saved > 280);
            let raw = message.raw.unwrap().content.to_string();
            assert!(
                raw.contains("…  so I do this") && !raw.contains("hm"),
                "{raw}"
            );
            let text = "…  so I do this".to_owned();
            assert_eq!(message.content, [Block::Reasoning { text }]);
        }
    }
}
