//! Opens what Pony builds, looks at it and uses it, as a person would.
//!
//! There are three kinds of apps: pages in a browser, programs in a terminal, and programs with a
//! window. All of them answer the same few [`Step`]s, and all of them can be described in text,
//! because many local models cannot see pictures.

mod browser;
mod clicks;
mod group;
mod keys;
mod picture;
mod proxy;
mod terminal;
mod web;
#[cfg(windows)]
mod window;
mod zoom;

use async_trait::async_trait;
use pony_protocol::model::ImageData;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

pub use browser::find as find_browser;
pub use group::Group;
pub use picture::Picture;
pub use terminal::Terminal;
pub use web::{Page, PageOptions};
#[cfg(windows)]
pub use window::Window;

/// How long one step may wait or hold a key.
pub const MAX_SECONDS: f64 = 30.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Do {
    Click,
    DoubleClick,
    RightClick,
    Type,
    Press,
    Move,
    Drag,
    Scroll,
    Wait,
    /// Shows a point or a part with its surroundings larger at the next look.
    Zoom,
    RunJs,
    Resize,
    Reload,
    Close,
}

/// One thing to do in an app.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub action: Do,
    /// What it is about: a number from the last look, a text that can be seen, or `x,y`.
    #[serde(default, deserialize_with = "text")]
    pub target: Option<String>,
    /// The text to type, the key to press and so on.
    #[serde(
        default,
        deserialize_with = "text",
        alias = "text",
        alias = "key",
        alias = "script"
    )]
    pub value: Option<String>,
    #[serde(default)]
    pub seconds: Option<f64>,
    /// Use the real mouse and keyboard of the person, for a window that ignores everything else.
    #[serde(default)]
    pub real: bool,
}

/// Models also give a number where a text belongs.
fn text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Null => None,
        Value::String(text) => Some(text),
        other => Some(other.to_string()),
    })
}

impl Step {
    pub fn seconds(&self, default: f64) -> std::time::Duration {
        let seconds = self.seconds.filter(|seconds| seconds.is_finite());
        std::time::Duration::from_secs_f64(seconds.unwrap_or(default).clamp(0.0, MAX_SECONDS))
    }

    fn target(&self) -> Result<&str, String> {
        let target = self.target.as_deref().map(str::trim);
        target
            .filter(|target| !target.is_empty())
            .ok_or_else(|| "This action needs a target.".into())
    }

    /// How far to turn the wheel of a mouse. Up is positive.
    #[cfg(any(windows, test))]
    fn notches(&self) -> Result<i32, String> {
        let distance = match self.value.as_deref().unwrap_or("down").trim() {
            "down" => 600.0,
            "up" => -600.0,
            other => other
                .parse::<f64>()
                .map_err(|_| "Scroll by up, down or a number of pixels.")?,
        };
        Ok((-distance / 100.0).round().clamp(-100.0, 100.0) as i32)
    }

    fn value(&self) -> Result<&str, String> {
        let value = self.value.as_deref().filter(|value| !value.is_empty());
        value.ok_or_else(|| "This action needs a value.".into())
    }
}

/// What can be seen of an app.
#[derive(Debug, Default)]
pub struct Look {
    pub text: String,
    /// Errors and other messages since the last look.
    pub messages: Vec<String>,
    /// A small copy, for describing it in words.
    pub picture: Option<Picture>,
    /// Whether the app draws by itself, so that a picture of one colour is a sign of a mistake.
    pub draws: bool,
    /// For models that see.
    pub image: Option<ImageData>,
}

/// An open app. It ends when this is dropped.
#[async_trait]
pub trait App: Send {
    /// Takes a step. The answer says what happened, if there is something to say.
    async fn step(&mut self, step: &Step) -> Result<Option<String>, String>;

    /// Describes the app in at most `max` bytes, more or less.
    async fn look(&mut self, max: usize, with_image: bool) -> Result<Look, String>;
}

/// Reads a size such as `390x844`.
pub fn parse_size(text: &str) -> Result<(u32, u32), String> {
    let parts = text.trim().to_lowercase();
    let parts = parts.split_once(['x', '×', ',']);
    let size = parts.and_then(|(w, h)| Some((w.trim().parse().ok()?, h.trim().parse().ok()?)));
    size.filter(|(w, h)| (1..=4000).contains(w) && (1..=4000).contains(h))
        .ok_or_else(|| format!("`{text}` is not a size. Write it as 1280x720."))
}

/// Reads a point such as `120,80`.
fn parse_point(text: &str) -> Option<(f64, f64)> {
    let text = text.trim().trim_start_matches('(').trim_end_matches(')');
    let (x, y) = text.split_once(',')?;
    let (x, y): (f64, f64) = (x.trim().parse().ok()?, y.trim().parse().ok()?);
    (x.is_finite() && y.is_finite()).then_some((x, y))
}

#[cfg(any(windows, test))]
/// Reads the number of an element, such as `12` or `[12]`.
fn parse_ref(text: &str) -> Option<u32> {
    let text = text.trim();
    let inner = text.strip_prefix('[').and_then(|t| t.strip_suffix(']'));
    inner.unwrap_or(text).parse().ok()
}

/// The start of a text, cut at a whole character.
fn start(text: &str, max: usize) -> &str {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_are_understood() {
        assert_eq!(parse_ref("[12]"), Some(12));
        assert_eq!(parse_ref("12"), Some(12));
        assert_eq!(parse_ref("Start"), None);
        assert_eq!(parse_point("(10, 20.5)"), Some((10.0, 20.5)));
        assert_eq!(parse_point("Hello, world"), None);
        let notches = |value: &str| {
            let step = serde_json::json!({"action": "scroll", "value": value});
            serde_json::from_value::<Step>(step).unwrap().notches()
        };
        assert_eq!((notches("down"), notches("-300")), (Ok(-6), Ok(3)));
        assert!(notches("far").is_err());
        assert_eq!(parse_size("390x844"), Ok((390, 844)));
        assert!(parse_size("0x5").is_err() && parse_size("big").is_err());
    }
}
