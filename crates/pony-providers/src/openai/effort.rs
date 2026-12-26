//! How hard a model thinks, on servers other than OpenAI's.
//!
//! llama-server, Ollama, vLLM and others share OpenAI's field for it. Which levels they take depends on
//! the model, and some refuse the field as a whole. No list could keep up with that, so Pony tries, and
//! remembers what the server took.

use std::{collections::HashMap, sync::Mutex};

use pony_protocol::Effort;
use serde_json::{Value, json};

use crate::{ErrorKind, ProviderError};

const OPENROUTER: &str = "https://openrouter.ai/";

/// What a server takes for a model and an effort.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// The level that was set.
    Own,
    /// The highest one that nearly every server has, instead of one above it.
    High,
    /// None, so the model decides.
    Unset,
}

#[derive(Default)]
pub struct Levels {
    taken: Mutex<HashMap<(String, &'static str), Level>>,
}

impl Levels {
    pub fn first(&self, model: &str, effort: Effort) -> Level {
        let taken = self.taken.lock().unwrap();
        let known = taken.get(&(model.to_owned(), effort.as_str()));
        known.copied().unwrap_or(Level::Own)
    }

    pub fn remember(&self, model: &str, effort: Effort, level: Level) {
        let mut taken = self.taken.lock().unwrap();
        taken.insert((model.to_owned(), effort.as_str()), level);
    }
}

impl Level {
    /// What to try after a server refused a request with this level. `None` if the level cannot be why.
    pub fn after(self, effort: Effort, error: &ProviderError) -> Option<Level> {
        if error.kind != ErrorKind::InvalidRequest || error.too_long {
            return None;
        }
        match self {
            Level::Own if matches!(effort, Effort::Xhigh | Effort::Max) => Some(Level::High),
            Level::Own | Level::High => Some(Level::Unset),
            Level::Unset => None,
        }
    }

    /// Puts the level into a request, instead of an earlier one.
    pub fn set(self, body: &mut Value, base_url: &str, effort: Effort) {
        let level = match self {
            Level::Own => effort.as_str(),
            Level::High => Effort::High.as_str(),
            Level::Unset => {
                if let Some(body) = body.as_object_mut() {
                    body.remove("reasoning_effort");
                    body.remove("reasoning");
                }
                return;
            }
        };
        match base_url.starts_with(OPENROUTER) {
            true => body["reasoning"] = json!({ "effort": level }),
            false => body["reasoning_effort"] = level.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: &str = "http://127.0.0.1:11434/v1";

    fn refused(kind: ErrorKind, too_long: bool) -> ProviderError {
        ProviderError {
            kind,
            message: "no".into(),
            too_long,
            retryable: false,
        }
    }

    #[test]
    fn each_server_gets_its_field() {
        let mut body = json!({});
        Level::Own.set(&mut body, LOCAL, Effort::Low);
        assert_eq!(body, json!({"reasoning_effort": "low"}));
        Level::Unset.set(&mut body, LOCAL, Effort::Low);
        assert_eq!(body, json!({}));
        Level::Own.set(&mut body, "https://openrouter.ai/api/v1", Effort::Max);
        assert_eq!(body, json!({"reasoning": {"effort": "max"}}));
    }

    #[test]
    fn a_refused_level_is_lowered_and_then_left_out() {
        let invalid = refused(ErrorKind::InvalidRequest, false);
        assert_eq!(Level::Own.after(Effort::Max, &invalid), Some(Level::High));
        assert_eq!(Level::Own.after(Effort::Low, &invalid), Some(Level::Unset));
        assert_eq!(Level::High.after(Effort::Max, &invalid), Some(Level::Unset));
        assert_eq!(Level::Unset.after(Effort::Max, &invalid), None);
        let long = refused(ErrorKind::InvalidRequest, true);
        assert_eq!(Level::Own.after(Effort::Max, &long), None);
        let busy = refused(ErrorKind::Unavailable, false);
        assert_eq!(Level::Own.after(Effort::Max, &busy), None);
    }
}
