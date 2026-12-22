//! Talks to small servers that are written here.
//!
//! The program that a test starts is this test binary itself, which then plays the server.

use std::{
    collections::BTreeMap,
    env,
    io::{BufRead, BufReader, Read, Write, stdin, stdout},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{Arc, Mutex},
    thread,
};

use poney_mcp::{Secrets, ServerConfig, Servers, login, logout};
use poney_tools::{Access, Running, Shell, Tool, ToolContext, ToolOutput};
use serde_json::{Value, json};
use tokio::sync::mpsc::unbounded_channel;
use tokio_util::sync::CancellationToken;

/// What an older server answers, or `None` for a notification.
fn answer(message: &Value, many: bool) -> Option<Value> {
    let id = message.get("id")?;
    let params = &message["params"];
    let result = match message["method"].as_str()? {
        "initialize" => json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "test", "version": "1"},
        }),
        "tools/list" => {
            let mut tools = vec![
                json!({"name": "echo", "description": "Says it back", "inputSchema": {
                    "type": "object", "properties": {"text": {"type": "string"}},
                }}),
                json!({"name": "secret", "inputSchema": {"type": "object"}}),
                json!({"name": "die", "inputSchema": {"type": "object"}}),
            ];
            if many {
                tools.extend((0..60).map(|number| {
                    json!({
                        "name": format!("extra{number}"),
                        "description": "x".repeat(300),
                        "inputSchema": {"type": "object"},
                    })
                }));
            }
            json!({"tools": tools})
        }
        "tools/call" => match params["name"].as_str()? {
            "die" => std::process::exit(1),
            "secret" => {
                let see = |name| env::var(name).unwrap_or_else(|_| "nothing".into());
                let text = format!("{} {}", see("CARGO_PKG_VERSION"), see("GIVEN"));
                json!({"content": [{"type": "text", "text": text}], "isError": true})
            }
            _ => json!({"content": [{"type": "text", "text": params["arguments"]["text"]}]}),
        },
        method => {
            let error = json!({"code": -32601, "message": format!("no {method}")});
            return Some(json!({"jsonrpc": "2.0", "id": id, "error": error}));
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// Not a test: the server that the tests start.
#[test]
fn play_server() {
    let Ok(role) = env::var("PONEY_TEST_SERVER") else {
        return;
    };
    if role == "broken" {
        eprintln!("the token is wrong");
        std::process::exit(1);
    }
    for line in stdin().lock().lines() {
        let Ok(message) = serde_json::from_str(&line.unwrap()) else {
            continue;
        };
        if let Some(answer) = answer(&message, role == "many") {
            let mut stdout = stdout().lock();
            // The test runner has written the start of a line.
            writeln!(stdout, "\n{answer}").unwrap();
            stdout.flush().unwrap();
        }
    }
    std::process::exit(0);
}

fn program(role: &str) -> ServerConfig {
    let mut env = BTreeMap::new();
    env.insert("PONEY_TEST_SERVER".into(), role.into());
    env.insert("GIVEN".into(), "for ${CARGO_PKG_NAME}".into());
    ServerConfig {
        command: Some(env::current_exe().unwrap().to_str().unwrap().into()),
        args: ["--exact", "play_server", "--nocapture"]
            .map(String::from)
            .into(),
        env,
        ..ServerConfig::default()
    }
}

async fn connect(name: &str, config: ServerConfig) -> Servers {
    let configs = BTreeMap::from([(name.to_owned(), config)]);
    let hidden = ["CARGO_PKG_VERSION".to_owned()];
    connect_with(
        &configs,
        &(Arc::new(Memory::default()) as Arc<dyn Secrets>),
        &hidden,
    )
    .await
}

async fn connect_with(
    configs: &BTreeMap<String, ServerConfig>,
    secrets: &Arc<dyn Secrets>,
    hidden: &[String],
) -> Servers {
    Servers::connect(configs, env::temp_dir(), hidden, secrets).await
}

/// A credential store for one test.
#[derive(Default)]
struct Memory(Mutex<BTreeMap<String, String>>);

impl Secrets for Memory {
    fn load(&self, name: &str) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().get(name).cloned())
    }

    fn save(&self, name: &str, text: &str) -> Result<(), String> {
        self.0.lock().unwrap().insert(name.into(), text.into());
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(name);
        Ok(())
    }

    fn lock(&self, _: &str) -> Result<Box<dyn Send>, String> {
        Ok(Box::new(()))
    }
}

async fn call(tools: &[Arc<dyn Tool>], name: &str, input: Value) -> ToolOutput {
    let context = ToolContext::new(Path::new("/").into(), Shell::detect(), Vec::new());
    let tool = tools.iter().find(|tool| tool.spec().name == name).unwrap();
    let (output, _receiver) = unbounded_channel();
    let running = Running {
        cancel: CancellationToken::new(),
        output,
    };
    match tool.prepare(input, &context) {
        Ok(prepared) => prepared.run(&context, running).await,
        Err(message) => ToolOutput::error(message),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_offers_its_tools() {
    let servers = connect("my server", program("few")).await;
    let names = servers.status()[0].tools.clone().unwrap();
    assert_eq!(names, ["echo", "secret", "die"]);
    let tools = servers.tools();
    let echo = "mcp__my_server__echo";
    let output = call(&tools, echo, json!({"text": "hi"})).await;
    assert_eq!((output.text.as_str(), output.is_error), ("hi", false));
    // The server gets what its settings name, and not Poney's own keys.
    let output = call(&tools, "mcp__my_server__secret", json!({})).await;
    assert_eq!(output.text, "nothing for poney-mcp");
    assert!(output.is_error);

    // A server that ends is started again.
    let output = call(&tools, "mcp__my_server__die", json!({})).await;
    assert!(output.is_error);
    let output = call(&tools, echo, json!({"text": "again"})).await;
    assert_eq!(output.text, "again");

    let context = ToolContext::new(Path::new("/").into(), Shell::detect(), Vec::new());
    let access = Access::Mcp {
        server: "my server".into(),
        tool: "echo".into(),
    };
    let prepared = tools[0].prepare(json!({}), &context).unwrap();
    assert_eq!(prepared.access, access);
    servers.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn many_tools_are_looked_up() {
    let servers = connect("s", program("many")).await;
    let tools = servers.tools();
    assert_eq!(tools.len(), 2);
    assert!(tools[0].spec().description.contains("mcp__s__extra59"));
    let found = call(&tools, "find_mcp_tools", json!({"query": "says back"})).await;
    assert!(
        found
            .text
            .starts_with("mcp__s__echo\nSays it back\nInput: {")
    );
    let input = json!({"tool": "mcp__s__echo", "input": {"text": "hi"}});
    assert_eq!(call(&tools, "call_mcp_tool", input).await.text, "hi");
    let missing = json!({"tool": "echo", "input": {}});
    assert!(call(&tools, "call_mcp_tool", missing).await.is_error);
    servers.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_chosen_tools_are_offered() {
    let choose = |names: &[&str]| ServerConfig {
        tools: Some(names.iter().map(|name| name.to_string()).collect()),
        ..program("many")
    };
    let servers = connect("s", choose(&["echo"])).await;
    assert_eq!(servers.tools().len(), 1);
    servers.close().await;
    let servers = connect("s", choose(&["ecko"])).await;
    let error = servers.status()[0].tools.clone().unwrap_err();
    assert!(error.contains("ecko"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_fails_says_why() {
    let error = |servers: &Servers| servers.status()[0].tools.clone().unwrap_err();
    let servers = connect("s", program("broken")).await;
    assert!(error(&servers).contains("the token is wrong"));
    assert!(servers.tools().is_empty());
    let missing = ServerConfig {
        command: Some("no-such-program".into()),
        ..ServerConfig::default()
    };
    assert!(error(&connect("s", missing).await).contains("no-such-program"));
}

/// What the part of the server that knows users answers. The first token has expired at once.
fn authorize(base: &str, path: &str, body: &str) -> Option<Value> {
    Some(match path {
        "/.well-known/oauth-protected-resource/mcp" => json!({
            "resource": format!("{base}/mcp"), "authorization_servers": [base],
        }),
        "/.well-known/oauth-authorization-server" => json!({
            "issuer": base,
            "authorization_endpoint": format!("{base}/authorize"),
            "token_endpoint": format!("{base}/token"),
            "registration_endpoint": format!("{base}/register"),
            "response_types_supported": ["code"],
            "code_challenge_methods_supported": ["S256"],
        }),
        "/register" => {
            let mut client: Value = serde_json::from_str(body).unwrap();
            assert_eq!(client["client_name"], "Poney");
            client["client_id"] = json!("client-1");
            client
        }
        "/token" if body.contains("code=right") && body.contains("code_verifier=") => json!({
            "access_token": "old", "token_type": "Bearer", "expires_in": 1,
            "refresh_token": "again",
        }),
        "/token" if body.contains("refresh_token=again") => json!({
            "access_token": "poney-mcp", "token_type": "Bearer", "expires_in": 3600,
        }),
        _ => return None,
    })
}

/// Serves the older protocol over HTTP, and wants a token.
fn serve_http() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let url = format!("{base}/mcp");
    thread::spawn(move || {
        for stream in listener.incoming() {
            let base = base.clone();
            thread::spawn(move || {
                let mut reader = BufReader::new(stream.unwrap());
                let (mut head, mut length) = (String::new(), 0);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    let lower = line.to_lowercase();
                    if let Some(value) = lower.strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    head.push_str(&line);
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let message = serde_json::from_slice(&body).unwrap_or_default();
                let path = head.split(' ').nth(1).unwrap_or_default();
                let known = authorize(&base, path, &String::from_utf8_lossy(&body));
                let (status, body) = if let Some(answer) = known {
                    ("200 OK", answer.to_string())
                } else if path != "/mcp" {
                    ("404 Not Found", String::new())
                } else if !head.contains("Bearer poney-mcp") {
                    (
                        "401 Unauthorized\r\nWWW-Authenticate: Bearer",
                        String::new(),
                    )
                } else if !head.starts_with("POST") {
                    ("405 Method Not Allowed", String::new())
                } else {
                    match answer(&message, false) {
                        Some(answer) => ("200 OK", answer.to_string()),
                        None => ("202 Accepted", String::new()),
                    }
                };
                let answer = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{body}",
                    body.len()
                );
                reader.into_inner().write_all(answer.as_bytes()).unwrap();
            });
        }
    });
    url
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_can_be_on_the_network() {
    let mut config = ServerConfig {
        url: Some(serve_http()),
        ..ServerConfig::default()
    };
    let servers = connect("web", config.clone()).await;
    let error = servers.status()[0].tools.clone().unwrap_err();
    assert!(error.contains("poney mcp login web"), "{error}");

    let token = "Bearer ${CARGO_PKG_NAME}".to_owned();
    config.headers.insert("Authorization".into(), token);
    let servers = connect("web", config).await;
    let output = call(&servers.tools(), "mcp__web__echo", json!({"text": "hi"})).await;
    assert_eq!(output.text, "hi");
    servers.close().await;
}

/// Does what a browser does after the user agreed on the page.
fn come_back(page: &str, answer: &str) {
    let page = reqwest::Url::parse(page).unwrap();
    let get = |name: &str| {
        let mut pairs = page.query_pairs();
        pairs.find(|(key, _)| key == name).unwrap().1.into_owned()
    };
    let (redirect, state) = (get("redirect_uri"), get("state"));
    let host = redirect.strip_prefix("http://").unwrap();
    let host = host.strip_suffix("/callback").unwrap().to_owned();
    let answer = answer.to_owned();
    thread::spawn(move || {
        // One that never says anything, and one that does not know the state.
        let _idle = TcpStream::connect(&host).unwrap();
        for (state, expected) in [("guess", "404"), (state.as_str(), "200")] {
            let mut stream = TcpStream::connect(&host).unwrap();
            let request = format!("GET /callback?{answer}&state={state} HTTP/1.1\r\n\r\n");
            stream.write_all(request.as_bytes()).unwrap();
            let mut text = String::new();
            stream.read_to_string(&mut text).unwrap();
            assert!(text.contains(expected), "{text}");
        }
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn the_user_can_sign_in() {
    let config = ServerConfig {
        url: Some(serve_http()),
        ..ServerConfig::default()
    };
    let memory = Arc::new(Memory::default());
    let secrets: Arc<dyn Secrets> = memory.clone();
    let refused = |page: &str| come_back(page, "error=access_denied");
    let error = login(&config, secrets.clone(), refused).await.unwrap_err();
    assert!(error.contains("access_denied"), "{error}");
    let agreed = |page: &str| come_back(page, "code=right");
    login(&config, secrets.clone(), agreed).await.unwrap();

    // The token has to be renewed first, and the new one is saved.
    let configs = BTreeMap::from([("web".to_owned(), config.clone())]);
    let servers = connect_with(&configs, &secrets, &[]).await;
    let output = call(&servers.tools(), "mcp__web__echo", json!({"text": "hi"})).await;
    assert_eq!(output.text, "hi");
    servers.close().await;
    let saved = memory.0.lock().unwrap().values().next().unwrap().clone();
    assert!(
        saved.contains("poney-mcp") && saved.contains("again"),
        "{saved}"
    );

    assert_eq!(logout(&config, &*secrets), Ok(true));
    assert_eq!(logout(&config, &*secrets), Ok(false));
    let servers = connect_with(&configs, &secrets, &[]).await;
    assert!(servers.status()[0].tools.is_err());
}
