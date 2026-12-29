use pony_protocol::model::{RawReply, Role};

use super::*;

fn tools() -> Vec<ToolSpec> {
    let properties = json!({
        "path": {"type": "string"}, "content": {"type": "string"}, "limit": {"type": "integer"},
    });
    vec![ToolSpec {
        name: "read_file".into(),
        description: "Reads".into(),
        input_schema: json!({"type": "object", "properties": properties}),
    }]
}

fn reply(content: Vec<Block>, raw: Value) -> ModelReply {
    ModelReply {
        message: Message {
            role: Role::Assistant,
            content,
            raw: Some(RawReply {
                provider: "x".into(),
                content: raw,
            }),
        },
        stop: Stop::EndTurn,
        usage: Default::default(),
        model: "m".into(),
    }
}

fn mended(text: &str) -> ModelReply {
    let raw = json!({"role": "assistant", "content": text});
    let mut reply = reply(vec![Block::Text { text: text.into() }], raw);
    written_calls(&mut reply, &tools());
    reply
}

fn inputs(reply: &ModelReply) -> Vec<Value> {
    let calls = reply.message.tool_uses();
    calls.map(|call| json!([call.name, call.input])).collect()
}

#[test]
fn a_call_that_is_written_as_text_is_made() {
    let expected = json!(["read_file", {"path": "a.py", "limit": 5}]);
    for call in [
        "<tool_call>\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.py\", \"limit\": 5}}\n</tool_call>",
        "<tool_call>{\"name\": \"read_file\", \"arguments\": \"{\\\"path\\\": \\\"a.py\\\", \\\"limit\\\": 5}\"}",
        "<tool_call>\n<function=read_file>\n<parameter=path>\na.py\n</parameter>\n<parameter=limit>\n5\n</parameter>\n</function>\n</tool_call>",
        "<tool_call>{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.py\", \"limit\": 5}}</tool_call>\n</final_answer>",
        "<function=read_file><parameter=path>a.py</parameter><parameter=limit>5</parameter></function></tool_call>",
        "<tool_call>read_file\n<arg_key>path</arg_key>\n<arg_value>a.py</arg_value>\n<arg_key>limit</arg_key><arg_value>5</arg_value></tool_call>",
    ] {
        let reply = mended(&format!("I look at it.\n\n{call}\n"));
        assert_eq!(reply.stop, Stop::ToolUse, "{call}");
        assert_eq!(inputs(&reply), std::slice::from_ref(&expected), "{call}");
        assert_eq!(reply.message.text(), "I look at it.");
        // The server gets it back as a real call.
        let raw = reply.message.raw.unwrap().content;
        assert_eq!(raw["content"], "I look at it.");
        assert_eq!(raw["tool_calls"][0]["function"]["name"], "read_file");
    }
}

#[test]
fn several_calls_and_long_texts_are_read() {
    let text = "<tool_call>\n<function=write_file>\n<parameter=content>\n  12\n\n</parameter>\n</function>\n</tool_call>\n<tool_call>{\"name\": \"glob\"}</tool_call>";
    let expected = [
        json!(["write_file", {"content": "  12\n"}]),
        json!(["glob", {}]),
    ];
    assert_eq!(inputs(&mended(text)), expected);
}

#[test]
fn examples_and_broken_calls_stay_text() {
    let call = "<tool_call>{\"name\": \"read_file\", \"arguments\": {}}</tool_call>";
    for text in [
        format!("```\n{call}\n```"),
        format!("```\n{call}"),
        format!("A call looks like `{call}`."),
        format!("{call}\nThis is how a call looks."),
        "<tool_call>{\"name\": \"read_file\", \"arguments\": {\"path\": \"a".into(),
        "<tool_call>{\"name\": \"\", \"arguments\": {}}</tool_call>".into(),
        "<tool_call>not a call at all</tool_call>".into(),
        "Use the <tool_call> tag for it.".into(),
        "All done.".into(),
    ] {
        let reply = mended(&text);
        assert_eq!(reply.stop, Stop::EndTurn, "{text}");
        assert_eq!(reply.message.text(), text);
        assert_eq!(inputs(&reply), [] as [Value; 0]);
    }
}

#[test]
fn a_call_at_the_end_of_the_thoughts_counts_if_there_is_no_answer() {
    let thought = "I read it.\n<tool_call>{\"name\": \"read_file\"}</tool_call>";
    let thinking = Block::Reasoning {
        text: thought.into(),
    };
    let raw = json!([{"type": "thinking", "thinking": thought, "signature": ""}]);
    let mut silent = reply(vec![thinking.clone()], raw.clone());
    written_calls(&mut silent, &tools());
    assert_eq!(silent.stop, Stop::ToolUse);
    let blocks = silent.message.raw.unwrap().content;
    assert_eq!(blocks[1]["type"], "tool_use");
    assert_eq!(blocks[1]["name"], "read_file");

    let answer = Block::Text {
        text: "Done.".into(),
    };
    let mut answered = reply(vec![thinking.clone(), answer], raw.clone());
    written_calls(&mut answered, &tools());
    assert_eq!(answered.stop, Stop::EndTurn);
    // A request without tools cannot want a call.
    let mut without = reply(vec![thinking], raw);
    written_calls(&mut without, &[]);
    assert_eq!(without.stop, Stop::EndTurn);
}

#[test]
fn arguments_are_read_again() {
    assert_eq!(arguments(" "), json!({}));
    assert_eq!(arguments("{oops"), json!({"INVALID_JSON": "{oops"}));
    let input = json!({"INVALID_JSON": "{\"path\": \"a\",}"});
    assert_eq!(again(input), json!({"path": "a"}));
    assert_eq!(again(json!({"path": 1})), json!({"path": 1}));
}

#[test]
fn calls_of_a_tool_are_taken_out() {
    let call = |name: &str| Block::ToolUse {
        id: name.into(),
        name: name.into(),
        input: json!({"of": name}),
    };
    let both = vec![call("a"), call("b")];
    let raw = json!({"tool_calls": [openai::call_json("a", "a", &json!({})), openai::call_json("b", "b", &json!({}))]});
    let mut message = reply(both.clone(), raw).message;
    assert_eq!(take_calls(&mut message, "a"), [json!({"of": "a"})]);
    assert_eq!(message.tool_uses().count(), 1);
    let calls = |message: &Message| message.raw.as_ref().unwrap().content["tool_calls"].clone();
    assert_eq!(calls(&message)[0]["function"]["name"], "b");
    take_calls(&mut message, "b");
    assert_eq!(calls(&message), Value::Null);

    let raw = json!([{"type": "tool_use", "name": "a"}, {"type": "tool_use", "name": "b"}]);
    let mut message = reply(both, raw).message;
    take_calls(&mut message, "a");
    assert_eq!(
        message.raw.unwrap().content,
        json!([{"type": "tool_use", "name": "b"}])
    );
}
