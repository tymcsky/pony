use pony_protocol::model::ToolSpec;
use tokio::sync::mpsc::unbounded_channel;

use super::*;
use crate::Tuning;

fn read(chunks: &[Value]) -> (Result<ModelReply, ProviderError>, Vec<StreamPart>) {
    let (sender, mut parts) = unbounded_channel();
    let mut reply = Reply::default();
    for chunk in chunks {
        let line = format!("data: {chunk}\r\n");
        if let Err(error) = reply.line(line.as_bytes(), &sender) {
            return (Err(error), Vec::new());
        }
    }
    assert!(reply.line(b"data: [DONE]", &sender).unwrap());
    drop(sender);
    let mut seen = Vec::new();
    while let Ok(part) = parts.try_recv() {
        seen.push(part);
    }
    let request = ModelRequest {
        model: "asked",
        effort: Effort::Max,
        system: "",
        tools: &[],
        messages: &[],
        max_output: None,
        tuning: Tuning::default(),
    };
    (reply.finish(&request, NAME), seen)
}

fn delta(delta: Value) -> Value {
    json!({"model": "m", "choices": [{"index": 0, "delta": delta}]})
}

fn end(reason: &str) -> Value {
    json!({"choices": [{"index": 0, "delta": {}, "finish_reason": reason}]})
}

fn body(messages: &[Message], model: &str, first_party: bool) -> Value {
    limited_body(messages, model, first_party, None)
}

fn limited_body(messages: &[Message], model: &str, first_party: bool, max: Option<u64>) -> Value {
    let tools = [ToolSpec {
        name: "read_file".into(),
        description: "Reads".into(),
        input_schema: json!({"type": "object"}),
    }];
    let request = ModelRequest {
        model,
        effort: Effort::Max,
        system: "Be kind.",
        tools: &tools,
        messages,
        max_output: max,
        tuning: Tuning::default(),
    };
    request_body(&request, first_party, NAME)
}

#[test]
fn calls_arrive_in_pieces() {
    let call = |index: u64, id: &str, name: &str, arguments: &str| {
        delta(json!({"tool_calls": [{
            "index": index, "id": id, "type": "function",
            "function": {"name": name, "arguments": arguments},
        }]}))
    };
    let more = |index: u64, arguments: &str| {
        delta(json!({"tool_calls": [{"index": index, "function": {"arguments": arguments}}]}))
    };
    let (reply, parts) = read(&[
        delta(json!({"role": "assistant", "content": null, "reasoning_content": "Hm."})),
        delta(json!({"content": "Looking."})),
        call(0, "a", "read_file", ""),
        more(0, "{\"path\":"),
        more(0, "\"x\"}"),
        call(1, "b", "grep", "{oops"),
        end("tool_calls"),
        json!({"choices": [], "usage": {
            "prompt_tokens": 100, "completion_tokens": 7,
            "prompt_tokens_details": {"cached_tokens": 60},
        }}),
    ]);
    let reply = reply.unwrap();
    assert_eq!(reply.stop, Stop::ToolUse);
    assert_eq!(reply.model, "m");
    let used = &reply.usage;
    assert_eq!((used.input, used.cache_read, used.output), (40, 60, 7));
    let calls: Vec<_> = reply.message.tool_uses().collect();
    assert_eq!((calls[0].id, calls[0].name), ("a", "read_file"));
    assert_eq!(calls[0].input, &json!({"path": "x"}));
    assert_eq!(calls[1].input, &json!({"INVALID_JSON": "{oops"}));
    assert_eq!(parts.len(), 4);
    assert_eq!(parts[0], StreamPart::Reasoning("Hm.".into()));

    // The reply goes back with its reasoning, and with arguments that every server can read.
    let results = Message::user(vec![
        Block::ToolResult {
            tool_use_id: "a".into(),
            text: "gone".into(),
            image: None,
            is_error: true,
        },
        Block::Text {
            text: "Use tabs".into(),
        },
    ]);
    let body = body(&[reply.message, results], "local", false);
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages[0]["role"], "system");
    assert_eq!(messages[1]["reasoning_content"], "Hm.");
    let arguments = &messages[1]["tool_calls"][1]["function"]["arguments"];
    assert_eq!(arguments, "{\"INVALID_JSON\":\"{oops\"}");
    assert_eq!(
        messages[2],
        json!({"role": "tool", "tool_call_id": "a", "content": "Error: gone"})
    );
    assert_eq!(messages[3], json!({"role": "user", "content": "Use tabs"}));
    assert_eq!(body["tools"][0]["function"]["name"], "read_file");
    assert_eq!(body.get("reasoning_effort"), None);
}

#[test]
fn servers_differ() {
    // The whole call at once, without an index or identifier, and with an unusual reason.
    let (reply, _) = read(&[
        delta(json!({"tool_calls": [{"function": {"name": "glob", "arguments": {"a": 1}}}]})),
        end("stop"),
    ]);
    let reply = reply.unwrap();
    assert_eq!(reply.stop, Stop::ToolUse);
    let call = reply.message.tool_uses().next().unwrap();
    assert!(!call.id.is_empty());
    assert_eq!(call.input, &json!({"a": 1}));

    let (reply, _) = read(&[delta(json!({"content": "half"}))]);
    assert!(reply.unwrap_err().retryable);
    let (reply, _) = read(&[delta(json!({"content": "x"})), end("length")]);
    assert_eq!(reply.unwrap().stop, Stop::MaxTokens);
}

#[test]
fn errors_are_understood() {
    let error = |message: &str, code: &str| json!({"error": {"message": message, "code": code}});
    let long = api_error(400, &error("too many", "context_length_exceeded"));
    assert!(long.too_long && !long.retryable);
    let busy = api_error(503, &error("Loading model", ""));
    assert!(busy.retryable && busy.message.contains("Loading model"));
    let poor = api_error(429, &error("no money", "insufficient_quota"));
    assert!(!poor.retryable);
    assert_eq!(api_error(401, &json!({})).kind, ErrorKind::Credentials);
    let (reply, _) = read(&[error("boom", "")]);
    assert!(reply.unwrap_err().retryable);
}

#[test]
fn only_openai_gets_an_effort() {
    let effort = |model, own| body(&[], model, own)["reasoning_effort"].clone();
    assert_eq!(effort("gpt-5.4", true), "xhigh");
    assert_eq!(effort("o3", true), "xhigh");
    assert_eq!(effort("gpt-4o", true), Value::Null);
    assert_eq!(effort("gpt-5.4", false), Value::Null);
}

#[test]
fn a_limit_has_another_name_at_openai() {
    let body = |own| limited_body(&[], "m", own, Some(500));
    assert_eq!(body(true)["max_completion_tokens"], 500);
    assert_eq!(body(true).get("max_tokens"), None);
    assert_eq!(body(false)["max_tokens"], 500);
}

#[test]
fn llama_server_gets_a_limit_for_thinking() {
    let tuning = Tuning {
        temperature: Some(0.5),
        min_p: Some(0.05),
        max_thinking_tokens: Some(4096),
        ..Tuning::default()
    };
    let fields = tuning.for_llama();
    assert_eq!(fields["reasoning_budget_tokens"], 4096);
    assert_eq!(fields["min_p"], 0.05);
    assert_eq!(fields["chat_template_kwargs"]["preserve_thinking"], true);
    assert!(!fields.contains_key("temperature") && !fields.contains_key("top_k"));
    let mut body = json!({});
    tuning.add_to(&mut body);
    assert_eq!(body, json!({"temperature": 0.5}));
}

#[test]
fn images_follow_as_a_message() {
    let image = ImageData {
        media_type: "image/png".into(),
        data: "AAAA".into(),
    };
    let result = Message::user(vec![Block::ToolResult {
        tool_use_id: "a".into(),
        text: "An image".into(),
        image: Some(image),
        is_error: false,
    }]);
    let body = body(&[result], "m", false);
    assert_eq!(body["messages"][1]["content"], "An image");
    let url = &body["messages"][2]["content"][0]["image_url"]["url"];
    assert_eq!(url, "data:image/png;base64,AAAA");
}

#[test]
fn some_servers_say_how_large_a_model_is() {
    let list = json!({"data": [
        {"id": "a", "context_length": 128_000}, {"id": "b", "max_model_len": 4096}, {"id": "c"},
    ]});
    assert_eq!(model_size(&list, "a"), Some(128_000));
    assert_eq!(model_size(&list, "b"), Some(4096));
    assert_eq!(model_size(&list, "c"), None);
}

#[test]
fn a_list_can_say_what_a_model_takes() {
    let takes = |kinds: Value| json!({"id": "m", "architecture": {"input_modalities": kinds}});
    let sees = |entry: Value| model_sees(&json!({"data": [entry]}), "m");
    assert_eq!(sees(takes(json!(["text", "image"]))), Some(true));
    assert_eq!(sees(takes(json!(["text"]))), Some(false));
    assert_eq!(sees(json!({"id": "m"})), None);
}

/// A server that refuses each request with an effort above low. Returns its address and the efforts that
/// it was asked for.
async fn strict_server() -> (String, std::sync::Arc<Mutex<Vec<Value>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let asked = std::sync::Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let body = loop {
                socket.read_buf(&mut request).await.unwrap();
                let text = String::from_utf8_lossy(&request);
                let body = text.split_once("\r\n\r\n").map(|(_, body)| body);
                if let Some(body) = body.and_then(|body| serde_json::from_str::<Value>(body).ok()) {
                    break body;
                }
            };
            let effort = body["reasoning_effort"].clone();
            let (status, text) = match effort.is_null() || effort == "low" {
                true => (
                    "200 OK",
                    format!("data: {}\n\ndata: [DONE]\n\n", end("stop")),
                ),
                false => ("400 Bad Request", "{\"error\": \"no thinking\"}".into()),
            };
            seen.lock().unwrap().push(effort);
            let head = format!("HTTP/1.1 {status}\r\nConnection: close\r\n");
            let answer = format!("{head}Content-Length: {}\r\n\r\n{text}", text.len());
            socket.write_all(answer.as_bytes()).await.unwrap();
        }
    });
    (url, asked)
}

#[tokio::test]
async fn a_server_gets_the_effort_unless_it_refuses_it() {
    let (url, asked) = strict_server().await;
    let provider = OpenAi::new(&url, None).unwrap();
    let ask = async |effort| {
        let request = ModelRequest {
            model: "m",
            effort,
            system: "",
            tools: &[],
            messages: &[],
            max_output: None,
            tuning: Tuning::default(),
        };
        let (sender, _parts) = unbounded_channel();
        provider.send(request, &sender).await.unwrap();
        std::mem::take(&mut *asked.lock().unwrap())
    };
    assert_eq!(ask(Effort::Low).await, ["low"]);
    assert_eq!(
        ask(Effort::Max).await,
        [json!("max"), json!("high"), Value::Null]
    );
    // The next request does not try again.
    assert_eq!(ask(Effort::Max).await, [Value::Null]);
    assert_eq!(ask(Effort::Low).await, ["low"]);
}

#[test]
fn a_call_is_only_demanded_with_tools() {
    let tool = ToolSpec {
        name: "shell".into(),
        description: String::new(),
        input_schema: json!({}),
    };
    let choice = |tools: &[ToolSpec], must_call| {
        let request = ModelRequest {
            model: "m",
            effort: Effort::High,
            system: "",
            tools,
            messages: &[],
            max_output: None,
            tuning: Tuning {
                must_call,
                ..Tuning::default()
            },
        };
        let mut body = json!({});
        request.demand_call(&mut body, "required".into());
        body.get("tool_choice").cloned()
    };
    assert_eq!(
        choice(std::slice::from_ref(&tool), true),
        Some("required".into())
    );
    assert_eq!(choice(&[tool], false), None);
    assert_eq!(choice(&[], true), None);
}
