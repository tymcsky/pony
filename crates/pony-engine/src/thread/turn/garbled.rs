//! Calls in which the model lost its way, for example after a stray quote: the rest of a text then becomes a
//! long list of made-up arguments. Such a call does something half, and small models copy it from then on.

use pony_protocol::model::ToolSpec;

use super::Call;

/// So many arguments that a tool does not have are no mix-up of names any more.
const MIN_MADE_UP: usize = 3;
/// How often a reply is thrown away for that. The next one can only be read as it is.
pub const MAX: u32 = 1;

/// Whether most arguments of a call are made up.
pub fn is_garbled(call: &Call, tools: &[ToolSpec]) -> bool {
    let schema = tools.iter().find(|tool| tool.name == call.name);
    let Some(schema) = schema.map(|tool| &tool.input_schema) else {
        return false;
    };
    let takes_others = [
        "additionalProperties",
        "patternProperties",
        "anyOf",
        "oneOf",
        "allOf",
    ]
    .iter()
    .any(|key| schema.get(key).is_some_and(|value| value != false));
    let (Some(known), Some(given)) = (schema["properties"].as_object(), call.input.as_object())
    else {
        return false;
    };
    let made_up = given.keys().filter(|key| !known.contains_key(*key)).count();
    !takes_others && made_up >= MIN_MADE_UP && made_up * 2 > given.len()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn tool(schema: Value) -> ToolSpec {
        ToolSpec {
            name: "write_file".into(),
            description: String::new(),
            input_schema: schema,
        }
    }

    fn call(input: Value) -> Call {
        Call {
            id: "1".into(),
            name: "write_file".into(),
            input,
        }
    }

    #[test]
    fn many_made_up_arguments_are_a_garbled_call() {
        let fields = json!({"path": {}, "content": {}});
        let tools = [tool(json!({"properties": fields}))];
        let garbled = call(json!({
            "path": "a.js", "content": "test('", "async.a": 1, "async.b": 2, "title": "Hello",
        }));
        assert!(is_garbled(&garbled, &tools));
        // One or two are an invented option.
        let option = call(json!({"path": "a.js", "content": "", "encoding": "utf8", "mode": 1}));
        assert!(!is_garbled(&option, &tools));
        assert!(!is_garbled(&garbled, &[]));
        let open = [tool(
            json!({"properties": fields, "additionalProperties": true}),
        )];
        assert!(!is_garbled(&garbled, &open));
    }
}
