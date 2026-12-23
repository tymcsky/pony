//! Tells the user how to start a model whose server does not answer.

use std::sync::Arc;

use async_trait::async_trait;
use pony_engine::Settings;
use pony_providers::{ErrorKind, ModelReply, ModelRequest, Provider, ProviderError, StreamPart};
use tokio::sync::mpsc::UnboundedSender;

struct Hinting {
    inner: Arc<dyn Provider>,
    /// The models that Pony can start at the address of the server.
    models: Vec<String>,
}

/// Adds the hint to a provider if Pony can start a model at its address.
pub fn with_hint(
    inner: Arc<dyn Provider>,
    url: Option<&str>,
    settings: &Settings,
) -> Arc<dyn Provider> {
    let place = |url: &str| {
        let url = url.trim_end_matches('/').trim_end_matches("/v1");
        url.replace("//localhost", "//127.0.0.1")
    };
    let url = url.map(place);
    let all = settings.startable();
    let here = all
        .iter()
        .filter(|model| Some(place(&model.url)) == url)
        .map(|model| model.name.clone());
    match here.collect::<Vec<_>>() {
        models if models.is_empty() => inner,
        models => Arc::new(Hinting { inner, models }),
    }
}

impl Hinting {
    fn explain(&self, mut error: ProviderError, model: &str) -> ProviderError {
        if error.kind == ErrorKind::Connection {
            let how = match &self.models[..] {
                [only] => format!("`pony models start {only}`"),
                all if all.iter().any(|name| name == model) => {
                    format!("`pony models start {model}`")
                }
                all => format!("`pony models start <name>`, with one of {}", all.join(", ")),
            };
            error.message += &format!(
                "\nIf no model runs there, start it with {how}, or under Models in the settings of the app."
            );
        }
        error
    }
}

#[async_trait]
impl Provider for Hinting {
    fn name(&self) -> &str {
        self.inner.name()
    }

    async fn send(
        &self,
        request: ModelRequest<'_>,
        parts: &UnboundedSender<StreamPart>,
    ) -> Result<ModelReply, ProviderError> {
        // The name that the server knows can differ, and then all of them are listed.
        let model = request.model.to_owned();
        let reply = self.inner.send(request, parts).await;
        reply.map_err(|error| self.explain(error, &model))
    }

    async fn check(&self, model: &str) -> Result<(), ProviderError> {
        let checked = self.inner.check(model).await;
        checked.map_err(|error| self.explain(error, model))
    }

    fn limits_thinking(&self) -> bool {
        self.inner.limits_thinking()
    }

    async fn context_size(&self, model: &str) -> Option<u64> {
        self.inner.context_size(model).await
    }

    async fn sees_images(&self, model: &str) -> Option<bool> {
        self.inner.sees_images(model).await
    }

    async fn model_file(&self) -> Option<String> {
        self.inner.model_file().await
    }

    async fn parallel_requests(&self) -> Option<usize> {
        self.inner.parallel_requests().await
    }
}
