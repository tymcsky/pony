//! A proxy on this computer that leads only to the allowed hosts.
//!
//! Windows keeps commands off the network, apart from this. The proxy looks up names itself, so
//! that commands need no name service, and it does not look inside encrypted connections.

use std::{
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};

const MAX_HEAD: usize = 64 * 1024;
const MAX_CONNECTIONS: usize = 128;
const HEAD_TIME: Duration = Duration::from_secs(30);
const CONNECT_TIME: Duration = Duration::from_secs(20);

#[derive(Debug)]
pub struct Proxy {
    address: SocketAddr,
    secret: String,
    stop: Arc<AtomicBool>,
}

#[derive(Debug)]
struct Rules {
    hosts: Vec<Host>,
    /// The header that a command of this session sends. Other programs could find the port.
    login: String,
}

impl Proxy {
    /// Starts the proxy on a port that is not below `first_port`. The hosts were checked with
    /// [`crate::check_host`].
    pub fn start(hosts: &[String], first_port: u16) -> io::Result<Self> {
        let listener = listen(first_port)?;
        let address = listener.local_addr()?;
        let secret = secret()?;
        let rules = Arc::new(Rules {
            hosts: hosts.iter().map(|host| Host::new(host)).collect(),
            login: format!("Basic {}", STANDARD.encode(format!("pony:{secret}"))),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let count = Arc::new(AtomicUsize::new(0));
        thread::spawn(move || {
            for client in listener.incoming() {
                if stopped.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(client) = client else { continue };
                if count.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
                    continue;
                }
                count.fetch_add(1, Ordering::Relaxed);
                let (rules, count) = (rules.clone(), count.clone());
                thread::spawn(move || {
                    // A connection that breaks concerns only the command that made it.
                    let _ = serve(client, &rules);
                    count.fetch_sub(1, Ordering::Relaxed);
                });
            }
        });
        Ok(Proxy {
            address,
            secret,
            stop,
        })
    }

    /// The environment variables that lead programs to the proxy.
    pub fn variables(&self) -> Vec<(&'static str, String)> {
        let address = format!("http://pony:{}@{}", self.secret, self.address);
        vec![
            ("HTTP_PROXY", address.clone()),
            ("HTTPS_PROXY", address.clone()),
            ("ALL_PROXY", address),
            ("NO_PROXY", "localhost,127.0.0.1,::1".into()),
            // Node.js looks at the variables only if this is set.
            ("NODE_USE_ENV_PROXY", "1".into()),
            // Windows would ask the certificate's issuer directly, which is blocked.
            ("CARGO_HTTP_CHECK_REVOKE", "false".into()),
        ]
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Wakes the thread that waits for connections.
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_secs(1));
    }
}

fn listen(first_port: u16) -> io::Result<TcpListener> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    // The range can be set differently on a computer.
    if listener.local_addr()?.port() >= first_port {
        return Ok(listener);
    }
    let bind = |port| TcpListener::bind((Ipv4Addr::LOCALHOST, port)).ok();
    (first_port..=u16::MAX)
        .find_map(bind)
        .ok_or_else(|| io::Error::other("no port is free"))
}

fn secret() -> io::Result<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[derive(Debug)]
struct Host {
    name: String,
    /// Whether it stands for the names below it instead.
    below: bool,
    port: Option<u16>,
}

impl Host {
    fn new(text: &str) -> Self {
        let (name, port) = match text.split_once(':') {
            Some((name, port)) => (name, port.parse().ok()),
            None => (text, None),
        };
        let short = name.strip_prefix("*.");
        Host {
            name: short.unwrap_or(name).trim_end_matches('.').to_lowercase(),
            below: short.is_some(),
            port,
        }
    }

    fn allows(&self, name: &str, port: u16) -> bool {
        let port_fits = match self.port {
            Some(own) => own == port,
            None => matches!(port, 80 | 443),
        };
        let name = name.trim_end_matches('.').to_lowercase();
        port_fits
            && match self.below {
                false => name == self.name,
                true => name
                    .strip_suffix(&self.name)
                    .is_some_and(|rest| rest.len() > 1 && rest.ends_with('.')),
            }
    }
}

/// Whether an address is on the internet, and not in the local network or this computer.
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

fn serve(mut client: TcpStream, rules: &Rules) -> io::Result<()> {
    client.set_read_timeout(Some(HEAD_TIME))?;
    let Some((head, rest)) = read_head(&mut client)? else {
        return Ok(());
    };
    let Some(request) = Request::parse(&head) else {
        return refuse(
            client,
            "400 Bad Request",
            "",
            "This is not a proxy request.",
        );
    };
    if request.login != Some(rules.login.as_str()) {
        let ask = "Proxy-Authenticate: Basic realm=\"pony\"\r\n";
        return refuse(client, "407 Proxy Authentication Required", ask, "");
    }
    let (name, port) = (request.host, request.port);
    let mut fitting = rules.hosts.iter().filter(|host| host.allows(name, port));
    let Some(rule) = fitting.next() else {
        let message = format!(
            "Pony's sandbox does not allow {name}:{port}. The person can add it to `hosts` under \
             [sandbox] in the settings."
        );
        return refuse(client, "403 Forbidden", "", &message);
    };
    // Whoever owns a domain decides where the names below it lead, so a wildcard must not open the
    // local network.
    let exact = !rule.below || fitting.any(|host| !host.below);
    let mut server = match connect(name, port, exact) {
        Ok(server) => server,
        Err(error) => {
            let message = format!("Cannot reach {name}:{port}: {error}");
            return refuse(client, "502 Bad Gateway", "", &message);
        }
    };
    client.set_read_timeout(None)?;
    match request.head {
        Some(head) => server.write_all(head.as_bytes())?,
        None => client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")?,
    }
    server.write_all(&rest)?;
    let (mut from, mut to) = (client.try_clone()?, server.try_clone()?);
    let up = thread::spawn(move || {
        let _ = io::copy(&mut from, &mut to);
        let _ = to.shutdown(Shutdown::Write);
    });
    let _ = io::copy(&mut server, &mut client);
    let _ = client.shutdown(Shutdown::Both);
    let _ = server.shutdown(Shutdown::Both);
    let _ = up.join();
    Ok(())
}

fn connect(name: &str, port: u16, exact: bool) -> io::Result<TcpStream> {
    let mut last = io::Error::other("it has no public address");
    for address in (name, port).to_socket_addrs()? {
        if !exact && !is_public(address.ip()) {
            continue;
        }
        match TcpStream::connect_timeout(&address, CONNECT_TIME) {
            Ok(server) => return Ok(server),
            Err(error) => last = error,
        }
    }
    Err(last)
}

fn refuse(mut client: TcpStream, status: &str, header: &str, message: &str) -> io::Result<()> {
    let len = message.len();
    write!(
        client,
        "HTTP/1.1 {status}\r\n{header}Content-Type: text/plain\r\nContent-Length: {len}\r\n\
         Connection: close\r\n\r\n{message}"
    )?;
    client.shutdown(Shutdown::Write)
}

/// Reads up to the empty line, and returns what came after it too.
fn read_head(client: &mut TcpStream) -> io::Result<Option<(String, Vec<u8>)>> {
    let mut data = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let len = client.read(&mut buffer)?;
        if len == 0 {
            return Ok(None);
        }
        data.extend_from_slice(&buffer[..len]);
        if let Some(end) = data.windows(4).position(|part| part == b"\r\n\r\n") {
            let rest = data.split_off(end + 4);
            return Ok(String::from_utf8(data).ok().map(|head| (head, rest)));
        }
        if data.len() > MAX_HEAD {
            return Ok(None);
        }
    }
}

struct Request<'a> {
    host: &'a str,
    port: u16,
    login: Option<&'a str>,
    /// What to send to the server, if the request is not for a tunnel.
    head: Option<String>,
}

impl<'a> Request<'a> {
    fn parse(head: &'a str) -> Option<Self> {
        let mut lines = head.split("\r\n").filter(|line| !line.is_empty());
        let mut first = lines.next()?.split(' ');
        let (method, target, version) = (first.next()?, first.next()?, first.next()?);
        let headers = lines
            .map(|line| line.split_once(':'))
            .collect::<Option<Vec<_>>>()?;
        let is = |name: &str, other: &str| name.trim().eq_ignore_ascii_case(other);
        let login = headers
            .iter()
            .find(|(name, _)| is(name, "Proxy-Authorization"))
            .map(|(_, value)| value.trim());
        if method == "CONNECT" {
            let (host, port) = split_port(target)?;
            return Some(Request {
                host,
                port: port?,
                login,
                head: None,
            });
        }
        let target = target.strip_prefix("http://")?;
        let end = target.find(['/', '?']).unwrap_or(target.len());
        let (host, path) = target.split_at(end);
        let slash = if path.starts_with('/') { "" } else { "/" };
        // One request per connection, so that the next one is checked again. The server learns the
        // host that was checked, and not another one.
        let mut text = format!("{method} {slash}{path} {version}\r\nHost: {host}\r\n");
        text.push_str("Connection: close\r\n");
        for (name, value) in headers {
            let own = [
                "Host",
                "Connection",
                "Proxy-Connection",
                "Proxy-Authorization",
            ];
            if !own.iter().any(|other| is(name, other)) {
                text.push_str(&format!("{name}:{value}\r\n"));
            }
        }
        text.push_str("\r\n");
        let (host, port) = split_port(host)?;
        Some(Request {
            host,
            port: port.unwrap_or(80),
            login,
            head: Some(text),
        })
    }
}

/// Splits `name:port`. IPv6 addresses in brackets are never allowed, so they are not understood.
fn split_port(text: &str) -> Option<(&str, Option<u16>)> {
    let (name, port) = match text.split_once(':') {
        Some((name, port)) => (name, Some(port.parse().ok()?)),
        None => (text, None),
    };
    let fine = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    (!name.is_empty() && name.chars().all(fine)).then_some((name, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(proxy: &Proxy, request: &str) -> String {
        let mut client = TcpStream::connect(proxy.address).unwrap();
        client.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        answer
    }

    fn login(proxy: &Proxy) -> String {
        let login = STANDARD.encode(format!("pony:{}", proxy.secret));
        format!("Proxy-Authorization: Basic {login}\r\n")
    }

    /// A server that answers with the request that it got.
    fn echo() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for client in listener.incoming() {
                let mut client = client.unwrap();
                let (head, _) = read_head(&mut client).unwrap().unwrap();
                write!(client, "HTTP/1.1 200 OK\r\n\r\n{head}").unwrap();
            }
        });
        port
    }

    #[test]
    fn only_allowed_hosts_are_reached() {
        let port = echo();
        let proxy = Proxy::start(&[format!("localhost:{port}")], 49152).unwrap();
        assert!(proxy.address.port() >= 49152);
        let address = format!("http://pony:{}@{}", proxy.secret, proxy.address);
        assert!(proxy.variables().contains(&("HTTPS_PROXY", address)));
        let login = login(&proxy);

        let get = format!("GET http://localhost:{port}/a?b HTTP/1.1\r\nHost: evil.test\r\n");
        let answer = ask(&proxy, &format!("{get}{login}X-Own: 1\r\n\r\n"));
        assert!(answer.contains("\r\n\r\nGET /a?b HTTP/1.1\r\n"), "{answer}");
        assert!(answer.contains(&format!("Host: localhost:{port}\r\n")));
        assert!(answer.contains("X-Own: 1"));
        assert!(!answer.contains("evil") && !answer.contains("Basic"));

        let tunnel =
            format!("CONNECT localhost:{port} HTTP/1.1\r\n{login}\r\nGET / HTTP/1.1\r\n\r\n");
        let answer = ask(&proxy, &tunnel);
        assert!(answer.starts_with("HTTP/1.1 200 Connection"), "{answer}");
        assert!(answer.ends_with("GET / HTTP/1.1\r\n\r\n"), "{answer}");

        for target in ["example.com:443", "127.0.0.1:443", "localhost:1"] {
            let answer = ask(&proxy, &format!("CONNECT {target} HTTP/1.1\r\n{login}\r\n"));
            assert!(answer.starts_with("HTTP/1.1 403"), "{target}: {answer}");
        }
        let answer = ask(&proxy, &format!("{get}\r\n"));
        assert!(answer.starts_with("HTTP/1.1 407"), "{answer}");
        let answer = ask(&proxy, "GET / HTTP/1.1\r\n\r\n");
        assert!(answer.starts_with("HTTP/1.1 400"), "{answer}");
    }

    #[test]
    fn hosts_are_compared_by_whole_names() {
        let host = Host::new("*.Crates.io");
        assert!(host.allows("static.crates.io", 443));
        assert!(host.allows("INDEX.crates.io.", 80));
        assert!(!host.allows("crates.io", 443));
        assert!(!host.allows(".crates.io", 443));
        assert!(!host.allows("evilcrates.io", 443));
        assert!(!host.allows("static.crates.io", 22));
        assert!(!host.allows("static.crates.io.evil.com", 443));
        assert!(Host::new("git.example.com:22").allows("git.example.com", 22));
        assert!(!Host::new("git.example.com:22").allows("git.example.com", 443));
    }

    #[test]
    fn wildcards_do_not_open_the_local_network() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "169.254.169.254",
            "100.64.0.1",
            "::1",
            "fd00::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        assert!(!is_public("::ffff:192.168.1.1".parse().unwrap()));
        assert!(is_public("1.1.1.1".parse().unwrap()));
    }

    #[test]
    fn entries_are_checked() {
        for good in ["crates.io", "*.crates.io", "localhost:8080", "10.0.0.1"] {
            assert!(crate::check_host(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "*",
            "*.",
            "https://crates.io",
            "a b",
            "a.*.io",
            "x:port",
            "x/y",
        ] {
            assert!(crate::check_host(bad).is_err(), "{bad}");
        }
    }
}
