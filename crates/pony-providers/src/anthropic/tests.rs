use anthropic::transport::mock::MockHttpClient;
use pony_protocol::{Effort, model::ToolSpec};
use tokio::sync::mpsc::unbounded_channel;

use super::*;
use crate::Tuning;

fn events(blocks: &[(Value, Vec<Value>)], stop_reason: &str) -> Vec<(&'static str, Value)> {
    let mut events = vec![(
        "message_start",
        json!({"type": "message_start", "message": {
            "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-opus-5-6",
            "content": [], "stop_reason": null, "stop_sequence": null,
            "usage": {"input_tokens": 10, "output_tokens": 1,
                "cache_read_input_tokens": 200, "cache_creation_input_tokens": 30},
        }}),
    )];
    for (index, (block, deltas)) in blocks.iter().enumerate() {
        events.push((
            "content_block_start",
            json!({"type": "content_block_start", "index": index, "content_block": block}),
        ));
        for delta in deltas {
            events.push((
                "content_block_delta",
                json!({"type": "content_block_delta", "index": index, "delta": delta}),
            ));
        }
        events.push((
            "content_block_stop",
            json!({"type": "content_block_stop", "index": index}),
        ));
    }
    events.push((
        "message_delta",
        json!({"type": "message_delta",
            "delta": {"stop_reason": stop_reason, "stop_sequence": null},
            "usage": {"output_tokens": 25}}),
    ));
    events.push(("message_stop", json!({"type": "message_stop"})));
    events
}

fn tool_call(json: &str) -> (Value, Vec<Value>) {
    (
        json!({"type": "tool_use", "id": "toolu_1", "name": "shell", "input": {}}),
        vec![json!({"type": "input_json_delta", "partial_json": json})],
    )
}

fn thinking() -> (Value, Vec<Value>) {
    (
        json!({"type": "thinking", "thinking": "", "signature": ""}),
        vec![
            json!({"type": "thinking_delta", "thinking": "Look first."}),
            json!({"type": "signature_delta", "signature": "sig=="}),
        ],
    )
}

fn text(text: &str) -> (Value, Vec<Value>) {
    (
        json!({"type": "text", "text": ""}),
        vec![json!({"type": "text_delta", "text": text})],
    )
}

async fn send(
    mock: &MockHttpClient,
    messages: &[Message],
) -> (Result<ModelReply, ProviderError>, Vec<StreamPart>) {
    let tools = [ToolSpec {
        name: "shell".into(),
        description: "Runs a command".into(),
        input_schema: json!({"type": "object"}),
    }];
    let request = ModelRequest {
        model: "claude-opus-5-6",
        effort: Effort::High,
        system: "Be useful.",
        tools: &tools,
        messages,
        max_output: None,
        tuning: Tuning::default(),
    };
    let (sender, mut receiver) = unbounded_channel();
    let result = Anthropic::new(mock.client()).send(request, &sender).await;
    drop(sender);
    let mut parts = Vec::new();
    while let Some(part) = receiver.recv().await {
        parts.push(part);
    }
    (result, parts)
}

fn hello() -> Message {
    Message::user(vec![Block::Text { text: "hi".into() }])
}

#[tokio::test]
async fn a_reply_is_streamed_and_replayed_unchanged() {
    let mock = MockHttpClient::new();
    let blocks = [
        thinking(),
        text("Running it."),
        tool_call(r#"{"command":"ls"}"#),
    ];
    mock.push_events(events(&blocks, "tool_use"));
    let (reply, parts) = send(&mock, &[hello()]).await;
    let reply = reply.unwrap();
    assert_eq!(
        parts,
        [
            StreamPart::Reasoning("Look first.".into()),
            StreamPart::Text("Running it.".into()),
            StreamPart::ToolCall {
                name: "shell".into()
            },
        ]
    );
    assert_eq!(reply.stop, Stop::ToolUse);
    let expected = Usage {
        input: 10,
        output: 25,
        cache_read: 200,
        cache_write: 30,
    };
    assert_eq!(reply.usage, expected);
    let call = reply.message.tool_uses().next().unwrap();
    assert_eq!(call.input, &json!({"command": "ls"}));

    mock.push_events(events(&[text("Done.")], "end_turn"));
    let result = Message::user(vec![Block::ToolResult {
        tool_use_id: "toolu_1".into(),
        text: "a.txt".into(),
        image: None,
        is_error: false,
    }]);
    let (second, _) = send(&mock, &[hello(), reply.message, result]).await;
    second.unwrap();

    let requests = mock.requests();
    let (first, second) = (requests[0].json(), requests[1].json());
    for fixed in ["system", "tools"] {
        assert_eq!(first[fixed], second[fixed]);
    }
    assert_eq!(first["messages"][0], second["messages"][0]);
    let replayed = &second["messages"][1]["content"];
    assert_eq!(replayed[0]["thinking"], "Look first.");
    assert_eq!(replayed[0]["signature"], "sig==");
    assert_eq!(replayed[2]["input"]["command"], "ls");
    assert_eq!(second["messages"][2]["content"][0]["type"], "tool_result");
    assert_eq!(first["output_config"]["effort"], "high");
    assert_eq!(first["thinking"]["type"], "adaptive");
    assert_eq!(first["stream"], true);
}

#[tokio::test]
async fn malformed_tool_input_is_kept_visible() {
    let mock = MockHttpClient::new();
    mock.push_events(events(&[tool_call(r#"{"command":"l"#)], "max_tokens"));
    let (reply, _) = send(&mock, &[hello()]).await;
    let reply = reply.unwrap();
    assert_eq!(reply.stop, Stop::MaxTokens);
    let call = reply.message.tool_uses().next().unwrap();
    assert_eq!(call.input["INVALID_JSON"], r#"{"command":"l"#);
}

#[tokio::test]
async fn calls_from_before_a_fallback_are_dropped() {
    let mock = MockHttpClient::new();
    let switch = (
        json!({"type": "fallback", "from": {"model": "claude-opus-5-6"},
            "to": {"model": "claude-opus-4-8"},
            "trigger": {"type": "refusal", "category": null}}),
        vec![],
    );
    let blocks = [
        thinking(),
        text("Let me"),
        tool_call("{}"),
        switch,
        text("Hello"),
    ];
    mock.push_events(events(&blocks, "end_turn"));
    let (reply, _) = send(&mock, &[hello()]).await;
    let message = reply.unwrap().message;
    assert_eq!(message.tool_uses().count(), 0);
    let raw = message.raw.unwrap().content;
    let kinds: Vec<_> = (raw.as_array().unwrap().iter())
        .map(|block| block["type"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["text", "fallback", "text"]);
}

#[tokio::test]
async fn a_rejected_key_is_a_credentials_error() {
    let mock = MockHttpClient::new();
    let body = json!({"type": "error",
        "error": {"type": "authentication_error", "message": "invalid x-api-key"}});
    mock.push_json(401, body);
    let (reply, _) = send(&mock, &[hello()]).await;
    let error = reply.unwrap_err();
    assert_eq!(error.kind, ErrorKind::Credentials);
    assert!(!error.retryable);
}

#[tokio::test]
async fn an_error_inside_the_stream_can_be_retried() {
    let mock = MockHttpClient::new();
    let mut partial = events(&[text("Hal")], "end_turn");
    partial.truncate(3);
    let error = json!({"type": "error",
        "error": {"type": "overloaded_error", "message": "Overloaded"}});
    partial.push(("error", error));
    mock.push_events(partial);
    let (reply, parts) = send(&mock, &[hello()]).await;
    let error = reply.unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unavailable);
    assert!(error.retryable);
    assert_eq!(parts, [StreamPart::Text("Hal".into())]);
}

#[test]
fn optional_fields_are_only_sent_to_anthropic() {
    let request = ModelRequest {
        model: "claude-opus-5-6",
        effort: Effort::Medium,
        system: "",
        tools: &[],
        messages: &[],
        max_output: None,
        tuning: Tuning::default(),
    };
    assert_eq!(request_body(&request, true, NAME)["fallbacks"], "default");
    assert!(
        request_body(&request, false, NAME)
            .get("fallbacks")
            .is_none()
    );
    assert_eq!(request_body(&request, false, NAME)["max_tokens"], 128_000);
    let request = ModelRequest {
        max_output: Some(12_000),
        ..request
    };
    assert_eq!(request_body(&request, false, NAME)["max_tokens"], 12_000);
}

#[test]
fn only_other_servers_get_a_note_inside_of_the_result() {
    let text = |text: &str| Block::Text { text: text.into() };
    let result = Block::ToolResult {
        tool_use_id: "1".into(),
        text: "ok".into(),
        image: None,
        is_error: false,
    };
    let note = "<note>\nx\n</note>";
    let messages = [Message::user(vec![result, text(note)])];
    let request = ModelRequest {
        model: "local",
        effort: Effort::Medium,
        system: "",
        tools: &[],
        messages: &messages,
        max_output: None,
        tuning: Tuning::default(),
    };
    let sent = |first_party| request_body(&request, first_party, NAME)["messages"].clone();
    assert_eq!(sent(true)[0]["content"][1]["text"], note);
    let content = &sent(false)[0]["content"];
    assert_eq!(content.as_array().unwrap().len(), 1);
    assert_eq!(content[0]["content"][0]["text"], format!("ok\n\n{note}"));
}

/// What llama-server sends: blocks start without the fields that are still empty.
#[tokio::test]
async fn empty_fields_may_be_missing() {
    let without = |(mut block, deltas): (Value, Vec<Value>), names: &[&str]| {
        for name in names {
            block.as_object_mut().unwrap().remove(*name);
        }
        (block, deltas)
    };
    let mock = MockHttpClient::new();
    let blocks = [
        without(thinking(), &["thinking", "signature"]),
        without(text("Running it."), &["text"]),
        without(tool_call(r#"{"command": "ls"}"#), &["input"]),
    ];
    mock.push_events(events(&blocks, "tool_use"));
    let (reply, _) = send(&mock, &[Message::user(vec![])]).await;
    let message = reply.unwrap().message;
    assert_eq!(message.text(), "Running it.");
    let calls: Vec<_> = message.tool_uses().collect();
    assert_eq!(calls[0].input, &json!({"command": "ls"}));
}

#[test]
fn a_conversation_that_is_too_long_is_recognized() {
    assert!(is_too_long(
        "400: prompt is too long: 200001 tokens > 200000 maximum"
    ));
    assert!(is_too_long(
        "the request exceeds the available context size, try increasing it"
    ));
    assert!(!is_too_long("messages: field required"));
    let props = json!({"default_generation_settings": {"n_ctx": 32768}});
    assert_eq!(server_context(&props), Some(32768));
    assert_eq!(server_context(&json!({})), None);
}

#[test]
fn raw_replies_only_go_back_to_the_same_server() {
    let message = Message {
        role: Role::Assistant,
        content: vec![Block::Text { text: "hi".into() }],
        raw: Some(RawReply {
            provider: format!("{NAME}/cloud"),
            content: json!([{ "type": "thinking", "signature": "x" }]),
        }),
    };
    assert_eq!(
        message_json(&message, "anthropic/cloud")["content"][0]["signature"],
        "x"
    );
    assert_eq!(message_json(&message, NAME)["content"][0]["text"], "hi");
}

/// A server on this computer that says `props` about itself.
async fn local_server(props: &'static str) -> Anthropic {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket.read(&mut [0; 4096]).await.unwrap();
            let length = props.len();
            let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {length}\r\n");
            let answer = format!("{head}connection: close\r\n\r\n{props}");
            socket.write_all(answer.as_bytes()).await.unwrap();
        }
    });
    let client = Client::builder().api_key("test").base_url(url).build();
    Anthropic::new(client.unwrap())
}

#[tokio::test]
async fn llama_server_is_asked_even_if_the_model_is_named_like_claude() {
    let props =
        r#"{"default_generation_settings": {"n_ctx": 32768}, "modalities": {"vision": false}}"#;
    let llama = local_server(props).await;
    assert_eq!(llama.context_size("claude-opus-5-6").await, Some(32768));
    assert!(llama.limits_thinking());
    assert_eq!(llama.sees_images("claude-opus-5-6").await, Some(false));

    // A gateway to Claude says nothing of the kind.
    let gateway = local_server("{}").await;
    let claude = model_info("claude-opus-5-6").unwrap().context;
    assert_eq!(gateway.context_size("claude-opus-5-6").await, Some(claude));
    assert_eq!(gateway.sees_images("claude-opus-5-6").await, Some(true));
    assert!(!gateway.limits_thinking());
}
