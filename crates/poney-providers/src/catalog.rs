//! What Poney knows about each model. Prices are Anthropic's list prices as of 2026-12-10.

use poney_protocol::Usage;

#[derive(Clone, Copy, Debug)]
pub struct ModelInfo {
    pub id: &'static str,
    pub context: u64,
    pub max_output: u64,
    /// Dollars per million tokens.
    pub input: f64,
    pub output: f64,
    /// The price of a cache read, as a share of the input price.
    pub cache_read: f64,
    /// A context size, and how many times as much a request beyond it costs.
    pub long_context: Option<(u64, f64)>,
    /// Whether the model decides by itself how much to think.
    pub adaptive_thinking: bool,
    /// Whether the API can answer with another model when a safety check declines.
    pub fallback: bool,
}

const BASE: ModelInfo = ModelInfo {
    id: "",
    context: 1_000_000,
    max_output: 128_000,
    input: 0.0,
    output: 0.0,
    cache_read: 0.1,
    long_context: None,
    adaptive_thinking: true,
    fallback: false,
};

/// The first model is the default.
pub const MODELS: &[ModelInfo] = &[
    ModelInfo {
        id: "claude-opus-5-6",
        input: 4.0,
        output: 20.0,
        cache_read: 0.05,
        fallback: true,
        ..BASE
    },
    ModelInfo {
        id: "claude-sonnet-5-6",
        input: 2.0,
        output: 10.0,
        cache_read: 0.05,
        fallback: true,
        ..BASE
    },
    ModelInfo {
        id: "claude-haiku-5-5",
        input: 0.1,
        output: 0.5,
        long_context: Some((100_000, 5.0)),
        ..BASE
    },
    ModelInfo {
        id: "claude-fable-5-2",
        input: 8.0,
        output: 40.0,
        cache_read: 0.025,
        fallback: true,
        ..BASE
    },
    ModelInfo {
        id: "claude-opus-5-5",
        input: 4.0,
        output: 20.0,
        cache_read: 0.05,
        fallback: true,
        ..BASE
    },
    ModelInfo {
        id: "claude-sonnet-5-5",
        input: 2.0,
        output: 10.0,
        cache_read: 0.05,
        fallback: true,
        ..BASE
    },
    ModelInfo {
        id: "claude-opus-5",
        input: 5.0,
        output: 25.0,
        fallback: true,
        ..BASE
    },
    ModelInfo {
        id: "claude-opus-4-8",
        input: 5.0,
        output: 25.0,
        ..BASE
    },
    ModelInfo {
        id: "claude-sonnet-5",
        input: 2.0,
        output: 10.0,
        ..BASE
    },
];

pub fn model_info(id: &str) -> Option<&'static ModelInfo> {
    MODELS.iter().find(|model| model.id == id)
}

/// The list price of one request, or `None` if the model is not in the catalog.
pub fn cost_usd(model: &str, usage: &Usage) -> Option<f64> {
    /// The price of a five-minute cache write, as a share of the input price.
    const CACHE_WRITE: f64 = 1.25;

    let info = model_info(model)?;
    let input = usage.input as f64
        + usage.cache_write as f64 * CACHE_WRITE
        + usage.cache_read as f64 * info.cache_read;
    let price = (input * info.input + usage.output as f64 * info.output) / 1e6;
    let factor = match info.long_context {
        Some((limit, factor)) if usage.context() > limit => factor,
        _ => 1.0,
    };
    Some(price * factor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_counts_each_kind_of_token() {
        let usage = Usage {
            input: 1_000_000,
            output: 100_000,
            cache_read: 1_000_000,
            cache_write: 1_000_000,
        };
        let cost = cost_usd("claude-opus-5-6", &usage).unwrap();
        assert!((cost - (4.0 + 2.0 + 0.2 + 5.0)).abs() < 1e-9, "{cost}");
        assert_eq!(cost_usd("unheard-of", &usage), None);
    }

    #[test]
    fn long_prompts_cost_more_on_haiku() {
        let usage = |input| Usage {
            input,
            ..Usage::default()
        };
        let short = cost_usd("claude-haiku-5-5", &usage(100_000)).unwrap();
        let long = cost_usd("claude-haiku-5-5", &usage(200_000)).unwrap();
        assert!((long / short - 10.0).abs() < 1e-9);
    }
}
