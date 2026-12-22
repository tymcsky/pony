//! Signing in to a server in the browser.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use reqwest::Url;
use rmcp::transport::auth::{
    AuthError, AuthorizationManager, AuthorizationRequest, AuthorizationSession,
    CredentialRefreshGuard, CredentialStore, StoredCredentials,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    task::spawn_blocking,
    time::timeout,
};

use crate::{ServerConfig, server::variable};

/// How long the user has for the sign-in.
const SIGN_IN_LIMIT: Duration = Duration::from_secs(300);
const REQUEST_LIMIT: Duration = Duration::from_secs(10);

/// Keeps sign-ins, one text for each server address. The functions may block.
pub trait Secrets: Send + Sync {
    fn load(&self, name: &str) -> Result<Option<String>, String>;
    fn save(&self, name: &str, text: &str) -> Result<(), String>;
    fn delete(&self, name: &str) -> Result<(), String>;
    /// Waits until no other session of Poney renews the same sign-in. Dropping the result lets the
    /// next one go on.
    fn lock(&self, name: &str) -> Result<Box<dyn Send>, String>;
}

/// The sign-in to one server, for the MCP library.
#[derive(Clone)]
struct Store {
    secrets: Arc<dyn Secrets>,
    name: String,
}

impl Store {
    async fn with<T: Send + 'static>(
        &self,
        work: impl FnOnce(&dyn Secrets, &str) -> Result<T, String> + Send + 'static,
    ) -> Result<T, AuthError> {
        let Store { secrets, name } = self.clone();
        let done = spawn_blocking(move || work(&*secrets, &name)).await;
        let done = done.map_err(|error| error.to_string()).flatten();
        done.map_err(AuthError::CredentialStoreError)
    }
}

#[async_trait]
impl CredentialStore for Store {
    async fn load(&self) -> Result<Option<StoredCredentials>, AuthError> {
        let text = self.with(|secrets, name| secrets.load(name)).await?;
        // A sign-in that cannot be read is as good as none.
        Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
    }

    async fn save(&self, credentials: StoredCredentials) -> Result<(), AuthError> {
        let text = serde_json::to_string(&credentials);
        let text = text.map_err(|error| AuthError::CredentialStoreError(error.to_string()))?;
        self.with(move |secrets, name| secrets.save(name, &text))
            .await
    }

    async fn clear(&self) -> Result<(), AuthError> {
        self.with(|secrets, name| secrets.delete(name)).await
    }

    async fn acquire_refresh_guard(&self) -> Result<Option<CredentialRefreshGuard>, AuthError> {
        let guard = self.with(|secrets, name| secrets.lock(name)).await?;
        Ok(Some(CredentialRefreshGuard::new(guard)))
    }
}

/// Credentials must not travel in the open.
fn is_private(url: &Url) -> bool {
    let is_local = matches!(
        url.host_str(),
        Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
    );
    url.scheme() == "https" || (url.scheme() == "http" && is_local)
}

fn address(config: &ServerConfig) -> Result<Url, String> {
    let url = config.url.as_deref();
    let url = url.ok_or("only servers with a url have a sign-in")?;
    let url = crate::expand(url, variable)?;
    Url::parse(&url).map_err(|error| format!("the url is not valid: {error}"))
}

async fn manager(
    url: &Url,
    secrets: &Arc<dyn Secrets>,
) -> Result<(AuthorizationManager, Store), AuthError> {
    let mut manager = AuthorizationManager::new(url.as_str()).await?;
    let store = Store {
        secrets: secrets.clone(),
        name: url.to_string(),
    };
    manager.set_credential_store(store.clone());
    Ok((manager, store))
}

/// The saved sign-in for a server, if there is one.
pub(crate) async fn saved(
    config: &ServerConfig,
    secrets: &Arc<dyn Secrets>,
) -> Result<Option<AuthorizationManager>, String> {
    let url = address(config)?;
    if !is_private(&url) {
        return Ok(None);
    }
    let failed = |error: AuthError| format!("its sign-in cannot be used: {error}");
    let (mut manager, store) = manager(&url, secrets).await.map_err(failed)?;
    // Without a credential store nobody can have signed in.
    if !matches!(store.load().await, Ok(Some(_))) {
        return Ok(None);
    }
    let is_ready = manager.initialize_from_store().await.map_err(failed)?;
    Ok(is_ready.then_some(manager))
}

/// Lets the user sign in. `open` gets the address of the page for this.
pub async fn login(
    config: &ServerConfig,
    secrets: Arc<dyn Secrets>,
    open: impl FnOnce(&str),
) -> Result<(), String> {
    let url = address(config)?;
    if !is_private(&url) {
        return Err("a sign-in needs an address that starts with https".into());
    }
    let port = config.callback_port.unwrap_or(0);
    let listener = TcpListener::bind(("127.0.0.1", port)).await;
    let listener = listener.map_err(|error| format!("cannot listen on port {port}: {error}"))?;
    let port = listener.local_addr().map_err(|error| error.to_string())?;
    let redirect = format!("http://{port}/callback");

    let failed = |error: AuthError| match error {
        AuthError::NoAuthorizationSupport => "the server does not offer a sign-in".into(),
        AuthError::RegistrationFailed(reason) => format!(
            "the server does not let Poney register itself: {reason}. If you can register an app \
             there, set its client_id, and a callback_port, in the settings. A token under headers \
             may work too"
        ),
        error => error.to_string(),
    };
    let (mut manager, _) = manager(&url, &secrets).await.map_err(failed)?;
    let found = manager.resolve_metadata().await.map_err(failed)?;
    manager.set_metadata(found.metadata);
    let mut request = AuthorizationRequest::new(redirect.clone()).with_client_name("Poney");
    if let Some(id) = &config.client_id {
        request = request.with_preregistered_client(id);
    }
    let session = AuthorizationSession::new(manager, request).await;
    let session = session.map_err(|(_, error)| failed(error))?;

    let page = Url::parse(session.get_authorization_url()).map_err(|error| error.to_string())?;
    // The server chose this address, and it is about to be opened.
    if !is_private(&page) {
        return Err(format!("the page for the sign-in is not safe: {page}"));
    }
    let state = parameter(&page, "state").unwrap_or_default();
    open(page.as_str());
    let answer = timeout(SIGN_IN_LIMIT, wait(listener, redirect, state)).await;
    let answer = answer.map_err(|_| "nobody signed in within 5 minutes".to_owned())?;
    if let Some(error) = parameter(&answer, "error") {
        let more = parameter(&answer, "error_description").unwrap_or_default();
        return Err(format!("the server said no: {error} {more}")
            .trim_end()
            .into());
    }
    let done = session.handle_callback_url(answer.as_str()).await;
    done.map(drop).map_err(failed)
}

/// Forgets a sign-in. Says whether there was one.
pub fn logout(config: &ServerConfig, secrets: &dyn Secrets) -> Result<bool, String> {
    let name = address(config)?.to_string();
    let was_there = secrets.load(&name)?.is_some();
    secrets.delete(&name)?;
    Ok(was_there)
}

fn parameter(url: &Url, name: &str) -> Option<String> {
    let mut pairs = url.query_pairs();
    let (_, value) = pairs.find(|(key, _)| key == name)?;
    Some(value.into_owned())
}

/// Waits until the browser comes back with the answer to this sign-in.
async fn wait(listener: TcpListener, redirect: String, state: String) -> Url {
    let (sender, mut answers) = mpsc::channel(1);
    let accept = async {
        loop {
            // Browsers also open connections that they never use, so none may hold up the others.
            if let Ok((stream, _)) = listener.accept().await {
                let (sender, redirect, state) = (sender.clone(), redirect.clone(), state.clone());
                tokio::spawn(timeout(REQUEST_LIMIT, async move {
                    if let Some(url) = receive(stream, &redirect, &state).await {
                        let _ = sender.send(url).await;
                    }
                }));
            }
        }
    };
    tokio::select! {
        Some(answer) = answers.recv() => answer,
        () = accept => unreachable!("this loop has no end"),
    }
}

async fn receive(mut stream: TcpStream, redirect: &str, state: &str) -> Option<Url> {
    let (reader, mut writer) = stream.split();
    let mut lines = BufReader::new(reader).lines();
    let request = lines.next_line().await.ok()??;
    while lines.next_line().await.ok()?.is_some_and(|l| !l.is_empty()) {}
    let target = request.strip_prefix("GET ")?.split(' ').next()?;
    let url = Url::parse(redirect).ok()?.join(target).ok();
    let is_answer = |url: &Url| {
        url.as_str().split('?').next() == Some(redirect)
            && parameter(url, "state").as_deref() == Some(state)
    };
    let url = url.filter(is_answer);
    let (status, text) = match &url {
        Some(_) => (
            "200 OK",
            "Poney got the answer. You can close this page and go back to the terminal.",
        ),
        None => ("404 Not Found", "This is not the answer to a sign-in."),
    };
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{text}",
        text.len()
    );
    let _ = writer.write_all(answer.as_bytes()).await;
    let _ = writer.shutdown().await;
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_only_go_over_private_connections() {
        let check = |url: &str| is_private(&Url::parse(url).unwrap());
        assert!(check("https://example.com/mcp"));
        assert!(check("http://localhost:80/") && check("http://[::1]:80/"));
        assert!(!check("http://example.com/") && !check("http://127.0.0.1.example.com/"));
        assert!(!check("file:///x"));
    }
}
