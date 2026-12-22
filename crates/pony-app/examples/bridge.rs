//! Serves the interface to a browser on this computer, for working on it and for testing it.
//!
//! ```text
//! cargo build -p pony-cli
//! cargo run -p pony-app --example bridge -- target/debug/pony
//! ```
//!
//! It prints the address to open while `npm run dev` runs in `apps/ui`. Whoever has the token in it
//! can use the terminal, so it is new each time.

use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use pony_app::App;
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::broadcast};
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{ErrorResponse, Request, Response},
        http::StatusCode,
    },
};

const PAGE: &str = "http://127.0.0.1:5199";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let program = std::env::args().nth(1).unwrap_or("pony".into());
    let program = std::fs::canonicalize(&program).unwrap_or(program.into());
    let (sender, _) = broadcast::channel::<String>(10_000);
    let tell = sender.clone();
    let app = Arc::new(App::new(program, move |notification| {
        let _ = tell.send(notification.to_string());
    })?);
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let token = pony_protocol::new_id();
    let token = format!("{token}{}", pony_protocol::new_id());
    println!("{PAGE}/#connect=ws://{}/{token}", listener.local_addr()?);
    loop {
        let (stream, _) = listener.accept().await?;
        let (app, token) = (app.clone(), token.clone());
        let mut notifications = sender.subscribe();
        tokio::spawn(async move {
            #[allow(clippy::result_large_err)]
            let check = move |request: &Request, response: Response| {
                let origin = request.headers().get("origin");
                let known = origin.is_some_and(|origin| origin == PAGE)
                    && request.uri().path() == format!("/{token}");
                match known {
                    true => Ok(response),
                    false => {
                        let mut refused = ErrorResponse::new(None);
                        *refused.status_mut() = StatusCode::FORBIDDEN;
                        Err(refused)
                    }
                }
            };
            let Ok(socket) = accept_hdr_async(stream, check).await else {
                return;
            };
            let (mut sink, mut requests) = socket.split();
            let (answers, mut answered) = tokio::sync::mpsc::unbounded_channel::<String>();
            let write = tokio::spawn(async move {
                loop {
                    let text = tokio::select! {
                        Some(answer) = answered.recv() => answer,
                        Ok(notification) = notifications.recv() => notification,
                        else => break,
                    };
                    if sink.send(Message::text(text)).await.is_err() {
                        break;
                    }
                }
            });
            let _ = app.connect().await;
            while let Some(Ok(message)) = requests.next().await {
                let Ok(text) = message.to_text() else {
                    continue;
                };
                let Ok(mut request) = serde_json::from_str::<Value>(text) else {
                    continue;
                };
                let (app, answers) = (app.clone(), answers.clone());
                tokio::spawn(async move {
                    let method = request["method"].as_str().unwrap_or_default().to_owned();
                    let answer = match app.call(&method, request["params"].take()).await {
                        Ok(result) => json!({ "id": request["id"], "result": result }),
                        Err(message) => {
                            json!({ "id": request["id"], "error": { "message": message } })
                        }
                    };
                    let _ = answers.send(answer.to_string());
                });
            }
            write.abort();
        });
    }
}
