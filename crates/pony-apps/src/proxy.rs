//! The only way out for the browser.
//!
//! A page that Pony wrote runs whatever is in it, so it must not reach any site that it likes. The
//! browser sends everything that is not on this computer here, and only the allowed sites go on.

use std::{
    io,
    net::{IpAddr, Ipv4Addr},
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::{TcpListener, TcpStream, lookup_host},
    task::JoinHandle,
    time::timeout,
};

/// Where pages usually load libraries and fonts from. Their owners do not pass on who asked for what.
const LIBRARIES: [&str; 9] = [
    "cdn.jsdelivr.net",
    "unpkg.com",
    "cdnjs.cloudflare.com",
    "esm.sh",
    "ga.jspm.io",
    "ajax.googleapis.com",
    "fonts.googleapis.com",
    "fonts.gstatic.com",
    "cdn.tailwindcss.com",
];
const MAX_HEAD: usize = 64 * 1024;
const TIME_LIMIT: Duration = Duration::from_secs(20);

pub struct Proxy {
    pub port: u16,
    task: JoinHandle<()>,
}

/// A free port that commands in Pony's sandbox cannot reach. On Windows they can use the ports from
/// 49152 on, and elsewhere none.
pub fn free_port() -> io::Result<std::net::TcpListener> {
    // Browsers that start at the same time must not try the same port.
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let next = NEXT.fetch_add(7, Ordering::Relaxed);
    let start = 20_000 + (std::process::id().wrapping_add(next) % 20_000) as u16;
    (start..49_000)
        .chain(20_000..start)
        .find_map(|port| std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).ok())
        .ok_or_else(|| io::Error::other("no port is free"))
}

impl Proxy {
    /// `site` is allowed next to the libraries.
    pub fn start(site: Option<String>) -> io::Result<Self> {
        let listener = free_port()?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let listener = TcpListener::from_std(listener)?;
        let site = site.map(|site| site.to_lowercase());
        let task = tokio::spawn(async move {
            let mut clients = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    client = listener.accept() => if let Ok((client, _)) = client {
                        // A connection that breaks concerns only the page.
                        clients.spawn(serve(client, site.clone()));
                    },
                    Some(_) = clients.join_next() => {}
                }
            }
        });
        Ok(Proxy { port, task })
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn is_allowed(host: &str, port: u16, site: Option<&str>) -> bool {
    let host = host.to_lowercase();
    if port == 443 && LIBRARIES.contains(&host.as_str()) {
        return true;
    }
    site.is_some_and(|site| match site.rsplit_once(':') {
        Some((name, own)) if own.parse() == Ok(port) => name == host,
        _ => site == host && matches!(port, 80 | 443),
    })
}

/// Whether an address is on the internet. A name must not lead into the local network.
fn is_public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_multicast()
                || ip.is_broadcast()
                || a == 0
                || (a == 100 && b & 0xc0 == 64))
        }
        IpAddr::V6(ip) => {
            !(ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                || ip.is_unique_local()
                || ip.is_unicast_link_local())
        }
    }
}

async fn serve(mut client: TcpStream, site: Option<String>) -> io::Result<()> {
    let head = timeout(TIME_LIMIT, read_head(&mut client)).await??;
    let Some((method, host, port)) = target(&head) else {
        return answer(client, "400 Bad Request").await;
    };
    let is_site = site
        .as_deref()
        .is_some_and(|site| is_allowed(&host, port, Some(site)));
    if !is_allowed(&host, port, site.as_deref()) {
        return answer(client, "403 Forbidden").await;
    }
    let mut server = None;
    for address in timeout(TIME_LIMIT, lookup_host((host.as_str(), port))).await?? {
        // The user may have allowed a site in their own network by its name.
        if (is_site || is_public(address.ip()))
            && let Ok(Ok(stream)) = timeout(TIME_LIMIT, TcpStream::connect(address)).await
        {
            server = Some(stream);
            break;
        }
    }
    let Some(mut server) = server else {
        return answer(client, "502 Bad Gateway").await;
    };
    if method == "CONNECT" {
        let ready = b"HTTP/1.1 200 Connection established\r\n\r\n";
        client.write_all(ready).await?;
    } else {
        server.write_all(&direct(&head)).await?;
    }
    copy_bidirectional(&mut client, &mut server).await?;
    Ok(())
}

async fn answer(mut client: TcpStream, status: &str) -> io::Result<()> {
    let text = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    client.write_all(text.as_bytes()).await?;
    client.shutdown().await
}

/// Reads up to the empty line, and maybe a part of what follows.
async fn read_head(client: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    loop {
        if client.read_buf(&mut data).await? == 0 || data.len() > MAX_HEAD {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if data.windows(4).any(|part| part == b"\r\n\r\n") {
            return Ok(data);
        }
    }
}

fn first_line(head: &[u8]) -> &[u8] {
    head.split(|byte| *byte == b'\r').next().unwrap_or(head)
}

/// The method, and where the request goes.
fn target(head: &[u8]) -> Option<(String, String, u16)> {
    let line = std::str::from_utf8(first_line(head)).ok()?;
    let mut words = line.split(' ');
    let (method, target) = (words.next()?, words.next()?);
    let (site, default) = match method {
        "CONNECT" => (target, None),
        _ => {
            let rest = target.strip_prefix("http://")?;
            (rest.split(['/', '?']).next()?, Some(80))
        }
    };
    let (host, port) = match site.rsplit_once(':') {
        Some((host, port)) if !port.ends_with(']') => (host, port.parse().ok()?),
        _ => (site, default?),
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    Some((method.into(), host.into(), port))
}

/// The request as the server expects it, for one connection only, so that the next one is checked
/// again.
fn direct(head: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(first_line(head));
    let mut words = text.split(' ');
    let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let path = target.strip_prefix("http://").unwrap_or(target);
    let path = path.find(['/', '?']).map_or("/", |at| &path[at..]);
    let slash = if path.starts_with('/') { "" } else { "/" };
    let mut request = format!("{method} {slash}{path} HTTP/1.1\r\nConnection: close").into_bytes();
    let mut rest = &head[first_line(head).len()..];
    // Take out the header that would keep the connection open.
    while let Some(line) = rest.strip_prefix(b"\r\n") {
        let end = line.windows(2).position(|part| part == b"\r\n");
        let end = end.unwrap_or(line.len());
        let name = line[..end].to_ascii_lowercase();
        if end == 0 {
            break;
        }
        if !name.starts_with(b"connection:") && !name.starts_with(b"proxy-") {
            request.extend_from_slice(&rest[..2 + end]);
        }
        rest = &line[end..];
    }
    request.extend_from_slice(rest);
    request
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_libraries_and_the_site_are_allowed() {
        let allowed = |host, port| is_allowed(host, port, Some("example.com"));
        assert!(allowed("unpkg.com", 443) && allowed("Example.com", 443));
        assert!(!allowed("unpkg.com", 80) && !allowed("evil.example.com", 443));
        assert!(!allowed("example.com", 8080) && !is_allowed("example.com", 443, None));
        assert!(is_allowed("example.com", 8080, Some("example.com:8080")));
    }

    #[test]
    fn requests_are_read_and_passed_on() {
        let tunnel = b"CONNECT unpkg.com:443 HTTP/1.1\r\n\r\n";
        assert_eq!(
            target(tunnel),
            Some(("CONNECT".into(), "unpkg.com".into(), 443))
        );
        let plain = b"GET http://a.b/c?d HTTP/1.1\r\nHost: a.b\r\nConnection: keep-alive\r\n\r\nx";
        assert_eq!(target(plain), Some(("GET".into(), "a.b".into(), 80)));
        assert_eq!(
            String::from_utf8(direct(plain)).unwrap(),
            "GET /c?d HTTP/1.1\r\nConnection: close\r\nHost: a.b\r\n\r\nx"
        );
        assert_eq!(target(b"GET / HTTP/1.1\r\n\r\n"), None);
    }
}
