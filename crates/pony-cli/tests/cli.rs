//! Runs the real program against a stand-in for the Anthropic API.

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use pony_daemon::{Client, Incoming, Program};
use pony_protocol::{
    Command as SessionCommand, Decision, Event, EventEnvelope,
    daemon::{
        Notification, Project as UserProject, ProjectText, Request, ScheduledTask, SessionInfo,
        SessionState, SettingChange, SettingsInfo,
    },
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    sync::mpsc::UnboundedReceiver,
    time::{sleep, timeout},
};

/// Answers each request with the next reply and keeps what was asked.
struct Server {
    url: String,
    requests: Arc<Mutex<Vec<Value>>>,
}

impl Server {
    fn start(replies: Vec<Value>) -> Self {
        Self::at("127.0.0.1:0", None, replies)
    }

    /// `props` is what a llama-server says about itself.
    fn at(address: &str, props: Option<Value>, replies: Vec<Value>) -> Self {
        let listener = TcpListener::bind(address).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        thread::spawn(move || {
            for reply in replies {
                // A question about the server itself does not count as a request.
                let request = loop {
                    let (stream, _) = listener.accept().unwrap();
                    if let Some(request) = answer(stream, &reply, props.as_ref()) {
                        break request;
                    }
                };
                seen.lock().unwrap().push(request);
            }
        });
        Server { url, requests }
    }

    fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }
}

fn answer(stream: TcpStream, content: &Value, props: Option<&Value>) -> Option<Value> {
    let mut reader = BufReader::new(stream);
    let mut length = 0;
    let mut had_key = false;
    let mut get = false;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if line.trim().is_empty() {
            break;
        }
        get |= line.starts_with("GET ");
        had_key |= line.contains("test-key");
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap();
        }
    }
    if get {
        let body = props.map(Value::to_string).unwrap_or_default();
        let status = if props.is_some() {
            "200 OK"
        } else {
            "404 Not Found"
        };
        let answer = format!(
            "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        reader.into_inner().write_all(answer.as_bytes()).unwrap();
        return None;
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let mut request: Value = serde_json::from_slice(&body).unwrap();
    request["had_key"] = had_key.into();

    let mut stream = reader.into_inner();
    let events = stream_of(content, &request["model"]);
    let headers = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
    stream.write_all(headers.as_bytes()).unwrap();
    for event in events {
        let text = format!(
            "event: {}\ndata: {event}\n\n",
            event["type"].as_str().unwrap()
        );
        stream.write_all(text.as_bytes()).unwrap();
    }
    Some(request)
}

/// The events with which the API sends a message of these content blocks.
fn stream_of(content: &Value, model: &Value) -> Vec<Value> {
    let usage = json!({"input_tokens": 1000, "output_tokens": 1});
    let mut events = vec![json!({"type": "message_start", "message": {
        "id": "msg_1", "type": "message", "role": "assistant", "model": model, "content": [],
        "stop_reason": null, "stop_sequence": null, "usage": usage,
    }})];
    let mut stop = "end_turn";
    for (index, block) in content.as_array().unwrap().iter().enumerate() {
        let mut start = block.clone();
        let delta = match block["type"].as_str().unwrap() {
            "text" => {
                start["text"] = json!("");
                json!({"type": "text_delta", "text": block["text"]})
            }
            _ => {
                stop = "tool_use";
                start["input"] = json!({});
                json!({"type": "input_json_delta", "partial_json": block["input"].to_string()})
            }
        };
        events.extend([
            json!({"type": "content_block_start", "index": index, "content_block": start}),
            json!({"type": "content_block_delta", "index": index, "delta": delta}),
            json!({"type": "content_block_stop", "index": index}),
        ]);
    }
    events.extend([
        json!({"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": null},
               "usage": {"output_tokens": 100}}),
        json!({"type": "message_stop"}),
    ]);
    events
}

fn say(text: &str) -> Value {
    json!([{"type": "text", "text": text}])
}

fn call(tool: &str, input: Value) -> Value {
    json!([{"type": "tool_use", "id": "toolu_1", "name": tool, "input": input}])
}

struct Project {
    dir: TempDir,
}

impl Project {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("work")).unwrap();
        let project = Project { dir };
        fs::write(project.path("bug.txt"), "1 + 1 = 3\n").unwrap();
        project
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join("work").join(name)
    }

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn pony(&self, server: &Server, args: &[&str], input: &str) -> Output {
        let mut child = self.command(server, args).spawn().unwrap();
        // The program may leave without reading its input.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        child.wait_with_output().unwrap()
    }

    fn command(&self, server: &Server, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pony"));
        command
            .args(args)
            .current_dir(self.path(""))
            .env("PONY_HOME", self.home())
            .env("ANTHROPIC_API_KEY", "test-key")
            .env("ANTHROPIC_BASE_URL", &server.url)
            .env("NO_PROXY", "127.0.0.1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
}

fn stdout(output: &Output) -> String {
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    String::from_utf8(output.stdout.clone()).unwrap()
}

#[test]
fn a_prompt_is_answered() {
    let server = Server::start(vec![say("Hello.")]);
    let output = Project::new().pony(&server, &["-p", "Greet me"], "some piped text");
    assert_eq!(stdout(&output), "Hello.\n");
    let request = &server.requests()[0];
    assert_eq!(request["model"], "claude-opus-5-6");
    assert_eq!(request["stream"], true);
    let message = request["messages"][0].to_string();
    assert!(message.contains("Greet me") && message.contains("some piped text"));
}

#[test]
fn a_local_server_without_a_model_in_the_settings_is_not_taken_for_claude() {
    let props = json!({"default_generation_settings": {"n_ctx": 32768}});
    let server = Server::at("127.0.0.1:0", Some(props), vec![say("Hello.")]);
    let project = Project::new();
    fs::create_dir_all(project.home()).unwrap();
    let url = &server.url;
    let settings = format!(
        "base_url = '{url}'\nfinish_check = false\n\
         [models.qwen]\nbase_url = '{url}'\nmax_thinking_tokens = 700\n"
    );
    fs::write(project.home().join("config.toml"), settings).unwrap();
    let output = project.pony(&server, &["-p", "Greet me"], "");
    assert_eq!(stdout(&output), "Hello.\n");
    let request = &server.requests()[0];
    assert_eq!(request["model"], "qwen");
    assert_eq!(request["extra_params"]["reasoning_budget_tokens"], 700);
}

#[test]
fn a_session_notes_the_version_of_pony() {
    let server = Server::start(vec![say("Hello.")]);
    let project = Project::new();
    stdout(&project.pony(&server, &["-p", "Greet me"], ""));
    let version = stdout(&project.pony(&server, &["--version"], ""));
    let version = version.trim().trim_start_matches("pony ");
    let files = fs::read_dir(project.home().join("sessions")).unwrap();
    let mut files = files.map(|file| file.unwrap().path());
    let file = files.find(|file| file.extension().is_some_and(|end| end == "jsonl"));
    let text = fs::read_to_string(file.unwrap()).unwrap();
    let meta: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(meta["pony_version"], version);
}

#[test]
fn a_bug_is_fixed_when_the_rules_allow_it() {
    let server = Server::start(vec![
        call("read_file", json!({"path": "bug.txt"})),
        call(
            "edit_file",
            json!({"path": "bug.txt", "old_text": "= 3", "new_text": "= 2"}),
        ),
        call("shell", json!({"command": "echo checked"})),
        say("Fixed."),
    ]);
    let project = Project::new();
    let args = ["-p", "Fix it", "--allow", "edit(*.txt)", "--output", "json"];
    let answer: Value = serde_json::from_str(&stdout(&project.pony(&server, &args, ""))).unwrap();
    assert_eq!(answer["answer"], "Fixed.");
    assert_eq!(answer["status"]["type"], "completed");
    assert_eq!(answer["usage"]["input"], 4000);
    assert_eq!(answer["cost_usd"], 0.024);
    let text = fs::read_to_string(project.path("bug.txt")).unwrap();
    assert_eq!(text, "1 + 1 = 2\n");
    let last = server.requests()[3]["messages"].to_string();
    assert!(last.contains("checked"), "{last}");
}

#[test]
fn a_tool_from_outside_the_sandbox_works_inside() {
    let by_shell = |posix, powershell| if cfg!(windows) { powershell } else { posix };
    let outside = by_shell(
        "cp /bin/sh \"$TMPDIR/tool\"; echo \"<$TMPDIR>\"",
        "Copy-Item $env:ComSpec \"$env:TEMP/tool.exe\"; echo \"<$env:TEMP>\"",
    );
    let inside = by_shell(
        "\"$TMPDIR/tool\" -c 'echo it-works'; echo \"<$TMPDIR>\"",
        "& \"$env:TEMP/tool.exe\" /c echo it-works; echo \"<$env:TEMP>\"",
    );
    let closed = by_shell("false", "Get-Item \"$env:USERPROFILE/pony-none/tool.exe\"");
    let server = Server::start(vec![
        call(
            "shell",
            json!({"command": outside, "outside_sandbox": true}),
        ),
        call("shell", json!({"command": inside})),
        call("shell", json!({"command": closed})),
        say("Done."),
    ]);
    let project = Project::new();
    let status = project.command(&server, &["sandbox"]).output().unwrap();
    if !status.status.success() {
        assert!(std::env::var_os("PONY_REQUIRE_SANDBOX").is_none());
        return;
    }
    let args = [
        "-p",
        "Go",
        "--allow",
        "shell",
        "--allow",
        "unsandboxed",
        "--output",
        "json",
    ];
    stdout(&project.pony(&server, &args, ""));
    let requests = server.requests();
    let result = |request: usize| {
        let message = requests[request]["messages"].as_array().unwrap();
        message.last().unwrap()["content"].to_string()
    };
    let folder = |text: String| {
        let (_, rest) = text.split_once('<').unwrap();
        rest.split_once('>').unwrap().0.to_owned()
    };
    assert!(result(2).contains("it-works"), "{}", result(2));
    assert_eq!(folder(result(1)), folder(result(2)));
    let hint = result(3).contains("commands in it cannot use");
    assert_eq!(hint, cfg!(windows), "{}", result(3));
}

#[test]
fn a_session_in_a_copy_leaves_the_project_alone() {
    let server = Server::start(vec![
        say("Nothing to do."),
        call("write_file", json!({"path": "new.txt", "content": "x"})),
        say("Written."),
    ]);
    let project = Project::new();
    let args = ["--copy", "-p", "Go", "--allow", "edit(*.txt)"];
    let unchanged = project.pony(&server, &args, "");
    assert!(!String::from_utf8_lossy(&unchanged.stderr).contains("/merge"));
    let output = project.pony(&server, &args, "");
    assert_eq!(stdout(&output), "Written.\n");
    assert!(!project.path("new.txt").exists());
    let told = String::from_utf8_lossy(&output.stderr).into_owned();
    // Other notes can come before it, such as one about a missing sandbox.
    let (_, folder) = told.split_once("The changes are in ").expect(&told);
    let folder = Path::new(folder.split(". To bring").next().unwrap());
    assert!(folder.join("new.txt").exists() && folder.join("bug.txt").exists());
    // The first copy is gone, and the sessions belong to the project.
    let copies = folder.parent().unwrap().parent().unwrap();
    assert_eq!(fs::read_dir(copies).unwrap().count(), 1);
    let sessions = stdout(&project.pony(&server, &["sessions"], ""));
    assert_eq!(sessions.lines().count(), 2, "{sessions}");
}

#[test]
fn an_agent_does_a_part_of_the_work() {
    let task = json!({"name": "reader", "task": "What does bug.txt say?"});
    let server = Server::start(vec![
        call("agent", task),
        call("read_file", json!({"path": "bug.txt"})),
        say("It says 3."),
        say("Your file says 3."),
    ]);
    let project = Project::new();
    let args = ["-p", "Ask an agent", "--output", "json"];
    let answer: Value = serde_json::from_str(&stdout(&project.pony(&server, &args, ""))).unwrap();
    assert_eq!(answer["answer"], "Your file says 3.");
    // The requests of the agent count too.
    assert_eq!(answer["usage"]["input"], 4000);
    let requests = server.requests();
    let task = requests[1]["messages"].to_string();
    assert!(task.contains("What does bug.txt say?") && !task.contains("Ask an agent"));
    let last = requests[3]["messages"].to_string();
    assert!(last.contains("It says 3."));
    // What the agent read stays with it. Pony itself shows a project this small at the start.
    let first = requests[0]["messages"].to_string();
    let shown = |messages: &str| messages.matches("1 + 1").count();
    assert_eq!(shown(&last), shown(&first));
    // Only the main session is listed.
    let sessions = stdout(&project.pony(&server, &["sessions"], ""));
    assert_eq!(sessions.lines().count(), 1, "{sessions}");
}

#[test]
fn a_change_without_permission_does_not_happen() {
    let server = Server::start(vec![
        call("write_file", json!({"path": "new.txt", "content": "x"})),
        say("I could not."),
    ]);
    let project = Project::new();
    let args = ["-p", "Write", "--output", "stream-json"];
    let events = stdout(&project.pony(&server, &args, ""));
    let events: Vec<Value> = events
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events[0]["event"]["type"], "thread_started");
    assert_eq!(events.last().unwrap()["event"]["type"], "turn_completed");
    assert!(
        events
            .iter()
            .any(|event| event["event"]["item"]["status"] == "denied")
    );
    assert!(!project.path("new.txt").exists());
}

#[test]
fn a_session_goes_on_where_it_stopped() {
    let server = Server::start(vec![say("One."), say("Two.")]);
    let project = Project::new();
    stdout(&project.pony(&server, &["-p", "first"], ""));
    let output = project.pony(&server, &["-c", "-p", "second"], "");
    assert_eq!(stdout(&output), "Two.\n");
    let requests = server.requests();
    let messages = requests[1]["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[1]["content"][0]["text"], "One.");
    assert_eq!(requests[0]["system"], requests[1]["system"]);
    assert_eq!(requests[0]["tools"], requests[1]["tools"]);

    let sessions = stdout(&project.pony(&server, &["sessions"], ""));
    assert!(sessions.contains("first"), "{sessions}");
}

#[test]
fn a_local_server_gets_no_key() {
    let server = Server::start(vec![say("Hi.")]);
    let project = Project::new();
    let home = project.dir.path().join("home");
    fs::create_dir(&home).unwrap();
    let config = format!("base_url = '{}'\nmodel = 'local'", server.url);
    fs::write(home.join("config.toml"), config).unwrap();
    // This address would refuse the connection.
    let elsewhere = Server {
        url: "http://127.0.0.1:1".into(),
        requests: Arc::default(),
    };
    let output = project.pony(&elsewhere, &["-p", "hello"], "");
    assert_eq!(stdout(&output), "Hi.\n");
    let request = &server.requests()[0];
    assert_eq!(request["model"], "local");
    assert_eq!(request["had_key"], false);
}

/// Answers one request like a server with the OpenAI API, and returns its head and body.
fn serve_openai(listener: TcpListener) -> (String, Value) {
    loop {
        let mut reader = BufReader::new(listener.accept().unwrap().0);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            reader.read_line(&mut head).unwrap();
        }
        let lower = head.to_lowercase();
        let length = lower
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"));
        let mut body = vec![0; length.map_or(0, |length| length.trim().parse().unwrap())];
        reader.read_exact(&mut body).unwrap();
        let mut stream = reader.into_inner();
        if head.starts_with("GET ") {
            let answer = "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
            stream.write_all(answer.as_bytes()).unwrap();
            continue;
        }
        let chunk = json!({"choices": [{"delta": {"content": "Hi."}, "finish_reason": "stop"}]});
        let answer = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n\
             data: {chunk}\n\ndata: [DONE]\n\n"
        );
        stream.write_all(answer.as_bytes()).unwrap();
        return (head, serde_json::from_slice(&body).unwrap());
    }
}

#[test]
fn another_api_can_be_used() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let project = Project::new();
    let home = project.dir.path().join("home");
    fs::create_dir(&home).unwrap();
    // The settings can name any variable. This one is set for every test.
    let config = format!(
        "provider = 'openai'\nbase_url = 'http://{address}/v1'\napi_key_env = 'CARGO_PKG_NAME'\n\
         model = 'local'"
    );
    fs::write(home.join("config.toml"), config).unwrap();
    let seen = thread::spawn(|| serve_openai(listener));
    let unused = Server::start(vec![]);
    let output = project.pony(&unused, &["-p", "hello"], "");
    assert_eq!(stdout(&output), "Hi.\n");
    let (head, body) = seen.join().unwrap();
    assert!(head.starts_with("POST /v1/chat/completions "), "{head}");
    assert!(head.contains("Bearer pony-cli") && !head.contains("test-key"));
    assert_eq!(body["model"], "local");
}

#[test]
fn a_session_can_be_branched_and_exported() {
    let server = Server::start(vec![
        call("read_file", json!({"path": "bug.txt"})),
        say("One."),
        say("Two."),
    ]);
    let project = Project::new();
    stdout(&project.pony(&server, &["-p", "first"], ""));
    let output = project.pony(&server, &["-c", "--branch", "-p", "second"], "");
    assert_eq!(stdout(&output), "Two.\n");
    let sessions = stdout(&project.pony(&server, &["sessions"], ""));
    assert_eq!(sessions.matches("first").count(), 2, "{sessions}");

    // The copy is the latest session now.
    let text = stdout(&project.pony(&server, &["export"], ""));
    assert!(text.starts_with("# Pony session\n"), "{text}");
    let parts = [
        "## You\n\nfirst",
        "**read_file**: `",
        "1 + 1 = 3",
        "## Pony\n\nOne.",
        "second",
    ];
    let places = parts.map(|part| text.find(part).unwrap_or_else(|| panic!("{part}: {text}")));
    assert!(places.is_sorted());
    stdout(&project.pony(&server, &["export", "-o", "out.md"], ""));
    assert_eq!(fs::read_to_string(project.path("out.md")).unwrap(), text);
    // A file that is there stays as it is.
    assert!(
        !project
            .pony(&server, &["export", "-o", "bug.txt"], "")
            .status
            .success()
    );
    assert!(
        !project
            .pony(&server, &["--branch", "-p", "x"], "")
            .status
            .success()
    );
}

#[test]
fn the_doctor_finds_problems() {
    let server = Server::start(vec![say("unused")]);
    let project = Project::new();
    let output = project.pony(&server, &["doctor"], "");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("ok    model"), "{text}");
    assert!(!text.contains("test-key"), "{text}");
    assert!(server.requests().is_empty());

    let config = "base_url = 'http://127.0.0.1:1'\nmodel = 'local'\n[mcp.gone]\ncommand = 'gone'";
    fs::write(project.dir.path().join("home/config.toml"), config).unwrap();
    let output = project.pony(&server, &["doctor"], "");
    assert!(!output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("FAIL  model"), "{text}");
    assert!(text.contains("FAIL  mcp           gone"), "{text}");
    fs::write(project.dir.path().join("home/config.toml"), "nonsense").unwrap();
    let output = project.pony(&server, &["doctor"], "");
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("FAIL  settings")
    );
}

#[test]
fn mistakes_are_explained() {
    let server = Server::start(vec![]);
    let project = Project::new();
    let run = |args: &[&str]| {
        let output = project.pony(&server, args, "");
        assert!(!output.status.success());
        String::from_utf8(output.stderr).unwrap()
    };
    assert!(run(&["-p", ""]).contains("the prompt is empty"));
    assert!(run(&["-p", "x", "--allow", "nonsense"]).contains("invalid rule"));
    assert!(run(&["-p", "x", "--resume", "missing"]).contains("missing"));
    assert!(run(&[]).contains("needs a terminal"));
}

#[test]
fn a_model_that_does_not_run_can_be_started() {
    let server = Server::start(vec![]);
    let project = Project::new();
    // Nothing listens there once the listener is gone.
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", free.local_addr().unwrap());
    drop(free);
    for name in ["swift", "steady"] {
        let command = ["models", "add", name, "--", "llama-server", "-m", "a.gguf"];
        stdout(&project.pony(&server, &command, ""));
        let key = format!("models.{name}.base_url");
        stdout(&project.pony(&server, &["config", "set", &key, &url], ""));
    }
    let output = project.pony(&server, &["-p", "x", "--model", "swift"], "");
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("`pony models start swift`"), "{error}");
}

/// Waits until a notification has what `find` looks for.
async fn wait<T>(
    incoming: &mut UnboundedReceiver<Incoming>,
    mut find: impl FnMut(Notification) -> Option<T>,
) -> T {
    let search = async {
        loop {
            match incoming.recv().await {
                Some(Incoming::Notification(notification)) => {
                    if let Some(found) = find(*notification) {
                        return found;
                    }
                }
                _ => panic!("the connection was lost"),
            }
        }
    };
    let found = timeout(Duration::from_secs(60), search).await;
    found.expect("it did not happen")
}

#[tokio::test]
async fn the_background_process_holds_sessions_for_all_clients() {
    let edit = json!({"path": "bug.txt", "old_text": "= 3", "new_text": "= 2"});
    let server = Server::start(vec![
        call("read_file", json!({"path": "bug.txt"})),
        call("edit_file", edit),
        say("Fixed."),
    ]);
    let project = Project::new();
    let mut process = project
        .command(&server, &["daemon", "run"])
        .spawn()
        .unwrap();
    let home = project.home();
    let connect = async || {
        for _ in 0..600 {
            if let Ok((client, _, incoming)) = Client::connect_running(&home, "test").await {
                return (client, incoming);
            }
            sleep(Duration::from_millis(50)).await;
        }
        panic!("the background process does not start");
    };
    let (client, _incoming) = connect().await;
    let info = client.project(project.path("")).await.unwrap();
    assert_eq!(info.model.as_deref(), Some("claude-opus-5-6"));
    let session = client.start(info.cwd, None, None, None).await.unwrap();
    assert!(session.loaded && session.state == SessionState::Idle);
    let id = session.session_id;
    let text = "Fix it".into();
    let images = Vec::new();
    client.send(
        &id,
        SessionCommand::SendMessage {
            text,
            images,
            files: Vec::new(),
        },
    );

    // Another client sees that the session needs the user, and answers for them.
    let (other, mut incoming) = connect().await;
    let mut session = loop {
        let sessions = other.list(None).await.unwrap();
        match sessions
            .into_iter()
            .find(|session| session.state == SessionState::NeedsYou)
        {
            Some(session) => break session,
            None => sleep(Duration::from_millis(20)).await,
        }
    };
    assert_eq!(
        (session.preview.as_str(), &session.session_id),
        ("Fix it", &id)
    );
    let missed = other.subscribe(&id, 0).await.unwrap().events;
    let approval = missed.iter().find_map(|envelope| match &envelope.event {
        Event::ApprovalRequested { approval } => Some(approval.id.clone()),
        _ => None,
    });
    let answer = SessionCommand::ResolveApproval {
        approval_id: approval.unwrap(),
        decision: Decision::Allow,
    };
    other.send(&id, answer);
    wait(&mut incoming, |notification| match notification {
        Notification::Event(envelope) => {
            matches!(envelope.event, Event::TurnCompleted { .. }).then_some(())
        }
        Notification::SessionChanged(info) => {
            session = *info;
            None
        }
    })
    .await;
    let fixed = fs::read_to_string(project.path("bug.txt")).unwrap();
    assert_eq!(fixed, "1 + 1 = 2\n");
    drop(client);

    // It can be put away and opened again.
    other.close(&id).await.unwrap();
    let archived = true;
    let session_id = id.clone();
    let archive = Request::Archive {
        session_id,
        archived,
    };
    other.call::<()>(&archive).await.unwrap();
    let session = other.list(None).await.unwrap().remove(0);
    assert!(!session.loaded && session.archived && session.state == SessionState::Idle);
    assert_eq!(session.usage.input, 3000);
    let opened = other.open(&id).await.unwrap();
    assert!(opened.loaded && opened.archived);
    assert_eq!(
        (opened.usage, opened.cost_usd),
        (session.usage, session.cost_usd)
    );
    let name = Some("copy".to_owned());
    let branch = Request::Branch {
        session_id: id,
        name,
    };
    let copy: SessionInfo = other.call(&branch).await.unwrap();
    assert_eq!(copy.name.as_deref(), Some("copy"));
    assert_eq!(other.list(None).await.unwrap().len(), 2);

    // A session with its own copy of the project loses it when nobody needs it any more.
    let start = Request::Start {
        cwd: project.path(""),
        model: None,
        effort: None,
        mode: None,
        copy: true,
        project: None,
    };
    let session: SessionInfo = other.call(&start).await.unwrap();
    let folder = session.copy.unwrap();
    assert!(folder.join("bug.txt").exists());
    let archive = |archived| Request::Archive {
        session_id: session.session_id.clone(),
        archived,
    };
    other.call::<()>(&archive(true)).await.unwrap();
    assert!(!folder.exists());
    other.call::<()>(&archive(false)).await.unwrap();
    other.open(&session.session_id).await.unwrap();
    assert!(folder.join("bug.txt").exists());

    let status = stdout(&project.pony(&server, &["daemon", "status"], ""));
    assert!(
        status.contains("idle") && status.contains("copy"),
        "{status}"
    );
    stdout(&project.pony(&server, &["daemon", "stop"], ""));
    assert!(process.wait().unwrap().success());
}

#[tokio::test]
async fn the_background_process_starts_when_a_client_needs_it() {
    let project = Project::new();
    let home = project.home();
    fs::create_dir(&home).unwrap();
    let program = Program::new(env!("CARGO_BIN_EXE_pony"));
    let (first, second) = tokio::join!(
        Client::connect(&home, &program, "first"),
        Client::connect(&home, &program, "second"),
    );
    let ((first, one, mut incoming), (_second, two, _)) = (first.unwrap(), second.unwrap());
    assert_eq!(one.pid, two.pid);
    assert!(first.list(None).await.unwrap().is_empty());
    assert!(Client::stop(&home).await.unwrap());
    let end = timeout(Duration::from_secs(60), incoming.recv()).await;
    assert!(matches!(end.unwrap(), Some(Incoming::Disconnected)));
}

#[test]
fn settings_can_be_changed_in_the_terminal() {
    let project = Project::new();
    let server = Server::start(Vec::new());
    let pony = |args: &[&str]| project.pony(&server, args, "");
    stdout(&pony(&["config", "set", "agents.max_running", "2"]));
    stdout(&pony(&[
        "config",
        "add",
        "permissions.allow",
        "shell(cargo test *)",
    ]));
    stdout(&pony(&[
        "mcp",
        "add",
        "docs",
        "--url",
        "https://docs.example/mcp",
    ]));
    stdout(&pony(&["mcp", "disable", "docs"]));
    let script = project.path("start.cmd");
    fs::write(
        &script,
        "\"%~dp0llama-server.exe\" ^\r\n -m a.gguf --port 8099 %*\r\n",
    )
    .unwrap();
    let script = script.display().to_string();
    stdout(&pony(&["models", "add", "small", "--script", &script]));
    stdout(&pony(&["models", "use", "small"]));
    let shown = stdout(&pony(&["config"]));
    for line in [
        "agents.max_running = 2",
        "permissions.allow = [\"shell(cargo test *)\"]",
        "mcp.docs.enabled = false",
        "model = \"small\"",
        "models.small.base_url = \"http://127.0.0.1:8099\"",
        "models.small.server.args = [\"-m\",\"a.gguf\",\"--port\",\"8099\"]",
    ] {
        assert!(shown.contains(line), "{line} is not in\n{shown}");
    }
    assert!(stdout(&pony(&["models"])).contains("small  http://127.0.0.1:8099  stopped"));
    // Any other server works too, and is reached in its own way.
    let added = stdout(&pony(&[
        "models",
        "add",
        "qwen",
        "--",
        "ollama",
        "run",
        "qwen3:14b",
    ]));
    assert!(added.contains("OLLAMA_CONTEXT_LENGTH"), "{added}");
    let shell = "source venv/bin/activate && vllm serve a/b --port 8098";
    stdout(&pony(&["models", "add", "big", "--", shell]));
    let shown = stdout(&pony(&["config"]));
    for line in [
        "models.qwen.base_url = \"http://127.0.0.1:11434/v1\"",
        "models.qwen.provider = \"openai\"",
        "models.qwen.model = \"qwen3:14b\"",
        "models.qwen.server.args = [\"serve\"]",
        "models.big.base_url = \"http://127.0.0.1:8098/v1\"",
        "models.big.model = \"a/b\"",
    ] {
        assert!(shown.contains(line), "{line} is not in\n{shown}");
    }
    let wrong = pony(&["config", "set", "agents.max_running", "some"]);
    assert!(!wrong.status.success());
}

#[tokio::test]
async fn an_open_session_gets_new_settings_when_it_is_opened_again() {
    let server = Server::start(Vec::new());
    let project = Project::new();
    let mut process = project
        .command(&server, &["daemon", "run"])
        .spawn()
        .unwrap();
    let home = project.home();
    let client = loop {
        if let Ok((client, _, _)) = Client::connect_running(&home, "test").await {
            break client;
        }
        sleep(Duration::from_millis(50)).await;
    };
    let session = client.start(project.path(""), None, None, None).await;
    let id = session.unwrap().session_id;
    let starts = async || {
        client.open(&id).await.unwrap();
        let events = client.subscribe(&id, 0).await.unwrap().events;
        let is_start =
            |envelope: &&EventEnvelope| matches!(envelope.event, Event::ThreadStarted { .. });
        events.iter().filter(is_start).count()
    };
    assert_eq!(starts().await, 1);

    let read: SettingsInfo = client.call(&Request::ReadSettings {}).await.unwrap();
    let change = |version: &str, value: Value| Request::ChangeSettings {
        version: version.into(),
        changes: vec![SettingChange {
            path: vec!["agents".into(), "max_running".into()],
            value,
        }],
    };
    let first = change(&read.version, json!(1));
    let changed = client.call::<SettingsInfo>(&first).await.unwrap();
    assert_eq!(changed.values["agents"]["max_running"], 1);
    // Someone else who still has the old version does not overwrite this.
    let second = change(&read.version, json!(2));
    let late = client.call::<SettingsInfo>(&second).await;
    assert!(late.unwrap_err().contains("changed elsewhere"));
    assert_eq!(starts().await, 2);
    assert_eq!(starts().await, 2);
    client.shutdown().await.unwrap();
    assert!(process.wait().unwrap().success());
}

#[tokio::test]
async fn sessions_of_a_project_share_its_instructions_and_files() {
    let plan = json!({"name": "plan.md", "content": "1. Fix the sum"});
    let server = Server::start(vec![
        call("save_artifact", plan),
        say("Saved."),
        say("Read."),
    ]);
    let project = Project::new();
    fs::create_dir(project.home()).unwrap();
    // Each request here is one that the test makes.
    fs::write(project.home().join("config.toml"), "suggestions = false\n").unwrap();
    let mut process = project
        .command(&server, &["daemon", "run"])
        .spawn()
        .unwrap();
    let home = project.home();
    let (client, mut incoming) = loop {
        if let Ok((client, _, incoming)) = Client::connect_running(&home, "test").await {
            break (client, incoming);
        }
        sleep(Duration::from_millis(50)).await;
    };
    let old = client.start(project.path(""), None, None, None).await;
    let old = old.unwrap().session_id;

    let text = ProjectText {
        name: "Sums".into(),
        cwd: project.path(""),
        instructions: "Always count twice.".into(),
        model: None,
        effort: None,
        mode: None,
        copy: false,
    };
    let save = Request::SaveProject {
        id: None,
        project: text,
    };
    let made: UserProject = client.call(&save).await.unwrap();
    let start = Request::Start {
        cwd: project.path(""),
        model: None,
        effort: None,
        mode: None,
        copy: false,
        project: Some(made.id.clone()),
    };
    let session: SessionInfo = client.call(&start).await.unwrap();
    assert_eq!(session.project.as_ref(), Some(&made.id));
    let mut ask = async |id: &str, text: &str| {
        let message = SessionCommand::SendMessage {
            text: text.into(),
            images: Vec::new(),
            files: Vec::new(),
        };
        client.subscribe(id, 0).await.unwrap();
        client.send(id, message);
        wait(&mut incoming, |notification| match notification {
            Notification::Event(envelope) if envelope.thread_id == id => {
                matches!(envelope.event, Event::TurnCompleted { .. }).then_some(())
            }
            _ => None,
        })
        .await;
    };
    ask(&session.session_id, "Plan it").await;
    let projects: Vec<UserProject> = client.call(&Request::Projects {}).await.unwrap();
    let file = &projects[0].files[0];
    assert!(file.by_pony && file.path == "artifacts/plan.md");
    let plan = made.folder.join(&file.path);
    assert_eq!(fs::read_to_string(&plan).unwrap(), "1. Fix the sum");

    // A session from before joins the project, and is told about it.
    let move_to = |project| Request::Move {
        session_ids: vec![old.clone()],
        project,
    };
    let nowhere = client.call::<()>(&move_to(Some("nowhere".into()))).await;
    assert!(nowhere.is_err());
    client
        .call::<()>(&move_to(Some(made.id.clone())))
        .await
        .unwrap();
    client.open(&old).await.unwrap();
    ask(&old, "Follow @plan.md").await;
    let requests = server.requests();
    for request in [&requests[0], &requests[2]] {
        assert!(request.to_string().contains("Always count twice."));
    }
    let tools = requests[2]["tools"].to_string();
    assert!(tools.contains("save_artifact"), "{tools}");
    let last = requests[2]["messages"].to_string();
    assert!(last.contains("With @plan.md the person means"), "{last}");

    // Without the project, its sessions and the folder are still there.
    let delete = Request::DeleteProject { id: made.id };
    client.call::<()>(&delete).await.unwrap();
    assert!(!plan.exists() && project.path("bug.txt").exists());
    assert_eq!(client.list(None).await.unwrap().len(), 2);
    let opened = client.open(&session.session_id).await.unwrap();
    assert_eq!(opened.preview, "Plan it");
    client.shutdown().await.unwrap();
    assert!(process.wait().unwrap().success());
}

#[test]
fn projects_can_be_managed_in_the_terminal() {
    let project = Project::new();
    let server = Server::start(vec![say("Hello."), say("Hello.")]);
    let pony = |args: &[&str]| project.pony(&server, args, "");
    let made = stdout(&pony(&[
        "project",
        "new",
        "Sums",
        "--instructions",
        "Be brief.",
    ]));
    assert!(made.contains("Made the project Sums"), "{made}");
    stdout(&pony(&["project", "add", "sums", "bug.txt"]));
    let shown = stdout(&pony(&["project", "show", "sums"]));
    assert!(
        shown.contains("Be brief.") && shown.contains("files/bug.txt"),
        "{shown}"
    );
    // The only project of a folder needs no option.
    stdout(&pony(&["-p", "Hi"]));
    stdout(&pony(&["-p", "Hi", "--project", "Sums"]));
    for request in server.requests() {
        assert!(request.to_string().contains("Be brief."));
    }
    assert!(!pony(&["-p", "Hi", "--project", "other"]).status.success());
    assert!(stdout(&pony(&["project"])).contains("2 sessions, 1 files"));

    // Nobody can answer the question here.
    assert!(!pony(&["project", "delete", "sums"]).status.success());
    stdout(&pony(&["project", "delete", "sums", "--yes"]));
    assert!(stdout(&pony(&["project"])).contains("no projects"));
    assert!(project.path("bug.txt").exists());
    stdout(&pony(&["daemon", "stop"]));
}

#[tokio::test]
async fn every_session_is_in_the_project_of_its_folder() {
    let project = Project::new();
    let server = Server::start(vec![say("Hello."), say("Hello.")]);
    stdout(&project.pony(&server, &["-p", "first"], ""));
    // As if the session came from a Pony that did not make projects by itself.
    let home = project.home();
    fs::remove_dir_all(home.join("projects")).unwrap();
    let program = Program::new(env!("CARGO_BIN_EXE_pony"));
    let (client, ..) = Client::connect(&home, &program, "test").await.unwrap();
    // The one session, once it is in the one project. That can take a moment after the start.
    let settled = async || {
        for _ in 0..200 {
            let projects: Vec<pony_protocol::daemon::Project> =
                client.call(&Request::Projects {}).await.unwrap();
            let sessions = client.list(None).await.unwrap();
            if let ([own], [session]) = (&projects[..], &sessions[..])
                && session.project.as_ref() == Some(&own.id)
            {
                return (own.clone(), session.clone());
            }
            sleep(Duration::from_millis(25)).await;
        }
        panic!("the session is in no project");
    };
    let (own, session) = settled().await;
    assert_eq!(own.text.name, "work");

    // A deleted project does not come back because of its sessions.
    let delete = Request::DeleteProject { id: own.id.clone() };
    client.call::<()>(&delete).await.unwrap();
    let projects: Vec<pony_protocol::daemon::Project> =
        client.call(&Request::Projects {}).await.unwrap();
    assert!(projects.is_empty());
    assert!(client.list(None).await.unwrap()[0].archived);
    let back = Request::Archive {
        session_id: session.session_id,
        archived: false,
    };
    client.call::<()>(&back).await.unwrap();
    let (new, session) = settled().await;
    assert!(new.id != own.id && !session.archived);

    // Resumed in a terminal, without the background process.
    client.shutdown().await.unwrap();
    fs::remove_dir_all(home.join("projects")).unwrap();
    stdout(&project.pony(&server, &["-c", "-p", "second"], ""));
    let listed = stdout(&project.pony(&server, &["project"], ""));
    assert!(listed.contains("1 sessions"), "{listed}");
}

/// Stands in for the GitHub CLI, with one pull request whose only check has failed.
#[cfg(unix)]
const GH: &str = r#"#!/bin/sh
for path; do :; done
head='"head": {"ref": "fix", "sha": "HEAD", "repo": {"full_name": "ann/sums"}}'
pull='{"number": 7, "title": "Sums", "state": "open", "mergeable_state": "unstable",
  "html_url": "https://github.com/ann/sums/pull/7", "base": {"ref": "main"}, '$head'}'
case "$path" in
  repos/ann/sums) echo '{"full_name": "ann/sums", "default_branch": "main"}';;
  */pulls\?*) echo "[$pull]";;
  */pulls/7) echo "$pull";;
  */check-runs*) echo '{"check_runs": [{"id": 5, "name": "test", "status": "completed",
    "conclusion": "failure", "app": {"slug": "github-actions"}}]}';;
  */status*) echo '{"statuses": []}';;
  */jobs/5/logs) echo 'bug.txt: 1 + 1 is not 3';;
  *) echo '[]';;
esac
"#;

#[cfg(unix)]
#[tokio::test]
async fn a_failed_check_of_a_pull_request_is_fixed() {
    use pony_protocol::daemon::{PullState, PullStatus};
    use std::os::unix::fs::PermissionsExt;

    let edit = json!({"path": "bug.txt", "old_text": "= 3", "new_text": "= 2"});
    let server = Server::start(vec![
        call("read_file", json!({"path": "bug.txt"})),
        call("edit_file", edit),
        say("It was wrong.\n\nCommit: Fix the sum"),
    ]);
    let project = Project::new();
    let folder = project.dir.path().to_owned();
    let git = |place: &Path, args: &[&str]| {
        let mut command = Command::new("git");
        stdout(&command.current_dir(place).args(args).output().unwrap())
    };
    let work = project.path("");
    git(&folder, &["init", "--quiet", "--bare", "remote"]);
    git(&work, &["init", "--quiet", "--initial-branch=fix"]);
    let url = "https://github.com/ann/sums.git";
    let instead = format!("url.{}.insteadOf", folder.join("remote").display());
    for (name, value) in [
        ("user.name", "t"),
        ("user.email", "t@example.com"),
        ("commit.gpgsign", "false"),
        (&instead, url),
    ] {
        git(&work, &["config", name, value]);
    }
    git(&work, &["remote", "add", "origin", url]);
    git(&work, &["add", "."]);
    git(&work, &["commit", "--quiet", "-m", "Sums"]);
    git(&work, &["push", "--quiet", "origin", "fix"]);
    let head = git(&work, &["rev-parse", "HEAD"]);
    let programs = folder.join("programs");
    fs::create_dir(&programs).unwrap();
    fs::write(programs.join("gh"), GH.replace("HEAD", head.trim())).unwrap();
    fs::set_permissions(programs.join("gh"), fs::Permissions::from_mode(0o755)).unwrap();

    let path = format!("{}:{}", programs.display(), std::env::var("PATH").unwrap());
    let mut process = project
        .command(&server, &["daemon", "run"])
        .env("PATH", path)
        .spawn()
        .unwrap();
    let home = project.home();
    let (client, mut incoming) = loop {
        if let Ok((client, _, incoming)) = Client::connect_running(&home, "test").await {
            break (client, incoming);
        }
        sleep(Duration::from_millis(50)).await;
    };
    let mode = Some(pony_protocol::Mode::AcceptEdits);
    let session = client.start(work.clone(), None, None, mode).await.unwrap();
    let id = session.session_id;
    let look = Request::LookAtPull {
        session_id: id.clone(),
    };
    let status: PullStatus = client.call(&look).await.unwrap();
    assert_eq!(status.pull.unwrap().state, PullState::Failing);
    let follow = Request::FollowPull {
        session_id: id.clone(),
        fix: Some(true),
        merge: Some(true),
    };
    let status: PullStatus = client.call(&follow).await.unwrap();
    assert!(status.fix && status.merge && status.fixing);
    wait(&mut incoming, |notification| match notification {
        Notification::SessionChanged(info) => {
            let note = info.github.and_then(|status| status.note);
            note.filter(|note| note == "Pushed: Fix the sum")
        }
        _ => None,
    })
    .await;
    let log = git(
        &folder.join("remote"),
        &["log", "--format=%s", "-p", "-1", "fix"],
    );
    assert!(log.starts_with("Fix the sum") && log.contains("+1 + 1 = 2"));
    let asked = server.requests()[0]["messages"].to_string();
    assert!(asked.contains("bug.txt: 1 + 1 is not 3"), "{asked}");

    // The choice outlives new settings, but not the archive.
    let read: SettingsInfo = client.call(&Request::ReadSettings {}).await.unwrap();
    let change = Request::ChangeSettings {
        version: read.version,
        changes: vec![SettingChange {
            path: vec!["effort".into()],
            value: json!("low"),
        }],
    };
    client.call::<SettingsInfo>(&change).await.unwrap();
    client.open(&id).await.unwrap();
    wait(&mut incoming, |notification| match notification {
        Notification::SessionChanged(info) => info.github.filter(|status| status.fix),
        _ => None,
    })
    .await;
    let archive = Request::Archive {
        session_id: id,
        archived: true,
    };
    client.call::<()>(&archive).await.unwrap();
    let session = client.list(None).await.unwrap().remove(0);
    assert!(
        !session
            .github
            .is_some_and(|status| status.fix || status.merge)
    );
    client.shutdown().await.unwrap();
    assert!(process.wait().unwrap().success());
}

#[tokio::test]
async fn a_scheduled_task_waits_until_its_model_runs() {
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = free.local_addr().unwrap().to_string();
    drop(free);
    let project = Project::new();
    let home = project.home();
    fs::create_dir(&home).unwrap();
    let settings = format!(
        "model = 'swift'\n[models.swift]\nbase_url = 'http://{address}'\n\
         [models.swift.server]\nprogram = 'no-such-server'\nargs = ['-m', 'a.gguf']\n"
    );
    fs::write(home.join("config.toml"), settings).unwrap();
    // The computer was off for some of its times.
    let hours = |count: u64| pony_protocol::now_ms() - count * 3_600_000;
    let saved = json!([{
        "id": "look", "enabled": true, "start_ms": hours(30), "handled_ms": hours(30),
        "task": {
            "name": "Morning look", "prompt": "Look around", "cwd": project.path(""),
            "when": {"type": "every", "minutes": 120},
        },
    }]);
    fs::write(home.join("schedule.json"), saved.to_string()).unwrap();
    let nobody = Server::start(Vec::new());
    let mut process = project
        .command(&nobody, &["daemon", "run"])
        .spawn()
        .unwrap();
    let client = loop {
        if let Ok((client, _, _)) = Client::connect_running(&home, "test").await {
            break client;
        }
        sleep(Duration::from_millis(50)).await;
    };
    let call = async |request: Request| client.call::<Vec<ScheduledTask>>(&request).await;
    let until = async |done: &dyn Fn(&ScheduledTask) -> bool| {
        let search = async {
            loop {
                let task = call(Request::Schedule {}).await.unwrap().remove(0);
                if done(&task) {
                    return task;
                }
                sleep(Duration::from_millis(50)).await;
            }
        };
        let found = timeout(Duration::from_secs(60), search).await;
        found.expect("it did not happen")
    };

    let task = until(&|task| task.waits.is_some()).await;
    assert_eq!(task.waits.unwrap(), "The model swift does not run.");
    let run = || Request::RunTask { id: "look".into() };
    let refused = call(run()).await.unwrap_err();
    assert_eq!(refused, "The model swift does not run.");
    // Only with the user's permission does it try to start the model.
    let save = |start_model| {
        let mut task = task.task.clone();
        task.start_model = start_model;
        let id = Some("look".into());
        Request::SaveTask { id, task }
    };
    call(save(true)).await.unwrap();
    call(run()).await.unwrap();
    let tried = until(&|task| task.waits.is_some()).await;
    let why = tried.waits.unwrap();
    assert!(why.contains("There is no program"), "{why}");
    call(save(false)).await.unwrap();
    assert!(client.list(None).await.unwrap().is_empty());

    // As long as it cannot be noted that the task has run, it would start again and again.
    let in_the_way = home.join("schedule.new");
    fs::create_dir(&in_the_way).unwrap();
    // The user starts it. All the times that were missed are one run.
    let props = json!({"model_path": "a.gguf"});
    let server = Server::at(&address, Some(props), vec![say("All is well.")]);
    until(&|task| matches!(&task.waits, Some(why) if why.contains("Cannot save"))).await;
    assert!(client.list(None).await.unwrap().is_empty());
    fs::remove_dir(&in_the_way).unwrap();
    // The note that it waited goes away a moment after the run is there.
    let task = until(&|task| !task.runs.is_empty() && task.waits.is_none()).await;
    assert!(task.next_ms.unwrap() > pony_protocol::now_ms());
    let id = task.runs[0].session_id.clone().unwrap();
    let ended = async {
        while server.requests().is_empty()
            || client.list(None).await.unwrap()[0].state != SessionState::Idle
        {
            sleep(Duration::from_millis(50)).await;
        }
    };
    timeout(Duration::from_secs(60), ended).await.unwrap();
    let sessions = client.list(None).await.unwrap();
    assert_eq!((sessions.len(), &sessions[0].session_id), (1, &id));
    assert_eq!(sessions[0].name.as_deref(), Some("Morning look"));
    assert_eq!(sessions[0].preview, "Look around");

    let pony = |args: &[&str]| stdout(&project.pony(&nobody, args, ""));
    let shown = pony(&["schedule"]);
    assert!(
        shown.contains("(every 2h)") && shown.contains("done."),
        "{shown}"
    );
    let add = [
        "schedule",
        "add",
        "--mode",
        "plan",
        "weekdays",
        "9:00",
        "Plan the day",
    ];
    assert!(pony(&add).contains("Added Plan the day."));
    pony(&["schedule", "pause", "1"]);
    pony(&["schedule", "remove", "Plan the day"]);
    let shown = pony(&["schedule"]);
    assert!(
        shown.contains("paused") && !shown.contains("Plan"),
        "{shown}"
    );
    client.shutdown().await.unwrap();
    assert!(process.wait().unwrap().success());
}
