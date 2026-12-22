//! Talks to small servers that are written here.
//!
//! The program that a test starts is this test binary itself, which then plays the server.

use std::{
    collections::BTreeMap,
    env,
    io::{BufRead, BufReader, Read, Write, stdin, stdout},
    net::TcpListener,
    path::Path,
    thread,
};

use poney_mcp::{ServerConfig, Servers};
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
    Servers::connect(&configs, env::temp_dir(), &hidden).await
}

async fn call(tools: &[std::sync::Arc<dyn Tool>], name: &str, input: Value) -> ToolOutput {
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

/// Serves the older protocol over HTTP, and wants a token.
fn serve_http() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming() {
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
                let (status, body) = if !head.contains("Bearer poney-mcp") {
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
    assert!(error.contains("sign-in"), "{error}");

    let token = "Bearer ${CARGO_PKG_NAME}".to_owned();
    config.headers.insert("Authorization".into(), token);
    let servers = connect("web", config).await;
    let output = call(&servers.tools(), "mcp__web__echo", json!({"text": "hi"})).await;
    assert_eq!(output.text, "hi");
    servers.close().await;
}
