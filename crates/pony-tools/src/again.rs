//! Sends a request again if a site or the network fails only for a moment. Many models give up after such a
//! failure, or take it for an answer.

use std::{error::Error, io, time::Duration};

use reqwest::{RequestBuilder, Response, StatusCode};

/// How long to wait before each new try.
const WAITS: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(3)];

/// Sends what `request` makes, and the same again if that could help. Only for requests that change nothing.
pub async fn send(request: impl Fn() -> RequestBuilder) -> reqwest::Result<Response> {
    for wait in WAITS {
        let result = request().send().await;
        if !passes_soon(&result) {
            return result;
        }
        tokio::time::sleep(wait).await;
    }
    request().send().await
}

fn passes_soon(result: &reqwest::Result<Response>) -> bool {
    match result {
        // A limit on requests mostly lasts longer, and asking again only makes that worse.
        Ok(response) => matches!(
            response.status(),
            StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE | StatusCode::GATEWAY_TIMEOUT
        ),
        // Nothing listens at an address that refuses, and what took too long would do so again.
        Err(error) => !error.is_timeout() && !error.is_builder() && !is_refused(error),
    }
}

fn is_refused(error: &reqwest::Error) -> bool {
    let mut cause = error.source();
    while let Some(error) = cause {
        let error_of_system = error.downcast_ref::<io::Error>();
        if error_of_system.is_some_and(|error| error.kind() == io::ErrorKind::ConnectionRefused) {
            return true;
        }
        cause = error.source();
    }
    false
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::Instant,
    };

    use super::*;

    /// Answers one request after the other with these status lines, and returns its address.
    fn site(answers: &'static [&str]) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 4096]).unwrap();
                let head = "content-length: 0\r\nconnection: close";
                write!(stream, "HTTP/1.1 {answer}\r\n{head}\r\n\r\n").unwrap();
            }
        });
        address
    }

    async fn status(address: &str) -> reqwest::Result<u16> {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let response = send(|| client.get(address)).await?;
        Ok(response.status().as_u16())
    }

    #[tokio::test]
    async fn a_short_failure_is_not_seen() {
        let address = site(&["503 Service Unavailable", "200 OK"]);
        assert_eq!(status(&address).await.unwrap(), 200);
    }

    #[tokio::test]
    async fn what_would_fail_again_is_not_tried_again() {
        // A second request would get the second answer.
        let address = site(&["404 Not Found", "200 OK"]);
        assert_eq!(status(&address).await.unwrap(), 404);

        let nobody = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", nobody.local_addr().unwrap());
        drop(nobody);
        let start = Instant::now();
        assert!(status(&address).await.is_err());
        // Windows itself tries for two seconds to reach a port that refuses.
        assert!(start.elapsed() < WAITS.iter().sum::<Duration>());
    }
}
