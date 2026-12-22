//! Asks a server about itself, for the settings.

use std::time::Duration;

use pony_protocol::daemon::ServerInfo;
use reqwest::{Client, RequestBuilder, StatusCode};
use serde_json::Value;

use crate::{openai, server_context};

const ANTHROPIC_URL: &str = "https://api.anthropic.com";
const LIMIT: Duration = Duration::from_secs(8);

/// Which models a server has, and what it says about its size. `url` is `None` for the provider's
/// own server. This uses no tokens.
pub async fn describe(
    is_openai: bool,
    url: Option<&str>,
    key: Option<&str>,
) -> Result<ServerInfo, String> {
    let own = if is_openai {
        openai::BASE_URL
    } else {
        ANTHROPIC_URL
    };
    let base = url.unwrap_or(own).trim_end_matches('/');
    // Only the address for the OpenAI API has the version in it.
    let list = if is_openai {
        "models"
    } else {
        "v1/models?limit=100"
    };
    let client = Client::builder()
        .timeout(LIMIT)
        // A redirect could take the key to another server.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| error.to_string())?;
    let authorize = |request: RequestBuilder| match key {
        None => request,
        Some(key) if is_openai => request.bearer_auth(key),
        Some(key) => request.header("x-api-key", key),
    };
    let request = client.get(format!("{base}/{list}"));
    let request = request.header("anthropic-version", "2023-06-01");
    let answer = authorize(request)
        .send()
        .await
        .map_err(|error| match error.is_connect() {
            true => format!("Nothing answers at {base}."),
            false => format!("{base} does not answer in time."),
        })?;
    let status = answer.status();
    if [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN].contains(&status) {
        return Err(match key {
            None => "The server wants an API key.".into(),
            Some(_) => "The server does not accept the API key.".into(),
        });
    }
    if status == StatusCode::SERVICE_UNAVAILABLE {
        return Err("The server is still loading its model.".into());
    }
    // Not every server has this list.
    if !status.is_success() && status != StatusCode::NOT_FOUND {
        return Err(format!("The server answers with an error: {status}."));
    }
    let list = json(answer).await.unwrap_or_default();
    let models = list["data"].as_array().into_iter().flatten();
    let models = models.filter_map(|model| model["id"].as_str().map(String::from));
    let mut info = ServerInfo {
        models: models.collect(),
        context: None,
        slots: None,
        model_file: None,
    };
    if url.is_some() {
        let root = base.trim_end_matches("/v1");
        let props = authorize(client.get(format!("{root}/props"))).send().await;
        if let Ok(answer) = props
            && answer.status().is_success()
            && let Some(props) = json(answer).await
        {
            info.context = server_context(&props);
            info.slots = props["total_slots"].as_u64();
            info.model_file = props["model_path"].as_str().map(Into::into);
        }
    }
    Ok(info)
}

async fn json(answer: reqwest::Response) -> Option<Value> {
    serde_json::from_slice(&answer.bytes().await.ok()?).ok()
}
