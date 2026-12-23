//! Serves the phone's side of the connection to a browser on this computer, for working on the
//! interface and for testing it without a phone.
//!
//! ```text
//! cargo run -p pony-phone --example bridge -- /tmp/phone
//! ```
//!
//! It prints the address to open while `npm run dev` runs in `apps/ui`. The folder is where the
//! phone keeps its key.

use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use pony_phone::{Notice, Phone, Shell, State};
use tokio::{
    net::TcpListener,
    sync::mpsc::{UnboundedSender, unbounded_channel},
};
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{ErrorResponse, Request, Response},
    },
};

const PAGE: &str = "http://127.0.0.1:5199";

struct Page(UnboundedSender<String>);

impl Shell for Page {
    fn message(&self, text: String) {
        let _ = self.0.send(text);
    }

    fn notice(&self, notice: Notice) {
        println!("notice: {notice:?}");
    }

    fn changed(&self, state: State) {
        println!("state: {state:?}");
    }
}

#[tokio::main]
async fn main() {
    let folder = std::env::args().nth(1).expect("a folder for the key");
    let (sender, mut messages) = unbounded_channel();
    let file = std::path::Path::new(&folder).join("phone.json");
    let phone = Phone::new(file, "Test phone".into(), Arc::new(Page(sender))).unwrap();
    tokio::spawn(phone.clone().run());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let token = pony_protocol::new_id();
    println!("{PAGE}/#phone&connect=ws://{address}/{token}");
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        #[allow(clippy::result_large_err)]
        let check = |request: &Request, response: Response| {
            let origin = request.headers().get("origin");
            let known = origin.is_some_and(|origin| origin == PAGE);
            match known && request.uri().path() == format!("/{token}") {
                true => Ok(response),
                false => Err(ErrorResponse::new(None)),
            }
        };
        let Ok(socket) = accept_hdr_async(stream, check).await else {
            continue;
        };
        let (mut sink, mut requests) = socket.split();
        phone.set_visible(true);
        loop {
            tokio::select! {
                Some(text) = messages.recv() => {
                    if sink.send(Message::text(text)).await.is_err() {
                        break;
                    }
                }
                request = requests.next() => match request {
                    Some(Ok(Message::Text(text))) => phone.send(&text),
                    Some(Ok(_)) => {}
                    _ => break,
                },
            }
        }
        phone.set_visible(false);
    }
}
