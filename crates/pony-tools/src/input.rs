//! Reads the input of a call. Models that run without a grammar for it get small things wrong, such as
//! a number in quotes, although it is clear what they mean.

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

/// Reads the input of a call. The error is a message for the model.
pub fn parse<T: DeserializeOwned>(input: Value) -> Result<T, String> {
    if input.get("INVALID_JSON").is_some() {
        return Err(format!("The input was not valid JSON. Received: {input}"));
    }
    let error = match T::deserialize(&input) {
        Ok(parsed) => return Ok(parsed),
        Err(error) => error,
    };
    let repaired = input.as_object().and_then(repair);
    repaired.ok_or_else(|| format!("Invalid input: {error}"))
}

/// Leaves out empty fields, and takes values out of quotes. Only a change that makes the input fit
/// counts, so a text that looks like a number stays a text where a text belongs.
fn repair<T: DeserializeOwned>(input: &Map<String, Value>) -> Option<T> {
    let mut input = input.clone();
    input.retain(|_, value| !value.is_null());
    let fits = |input: &Map<String, Value>| T::deserialize(&Value::Object(input.clone())).ok();
    if let Some(parsed) = fits(&input) {
        return Some(parsed);
    }
    let quoted: Vec<(String, Value)> = input
        .iter()
        .filter_map(|(name, value)| Some((name.clone(), unquoted(value)?)))
        .collect();
    let one = quoted.iter().find_map(|(name, value)| {
        let mut input = input.clone();
        input.insert(name.clone(), value.clone());
        fits(&input)
    });
    one.or_else(|| {
        input.extend(quoted);
        fits(&input)
    })
}

/// The number, list or other value that a text consists of.
fn unquoted(value: &Value) -> Option<Value> {
    let text = value.as_str()?.trim();
    let value = match text {
        "True" => Value::Bool(true),
        "False" => Value::Bool(false),
        text => serde_json::from_str(text).ok()?,
    };
    (!value.is_string()).then_some(value)
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use serde_json::json;

    use super::*;

    #[derive(Debug, Deserialize, PartialEq)]
    struct Input {
        text: String,
        #[serde(default)]
        line: Option<usize>,
        #[serde(default)]
        all: bool,
        #[serde(default)]
        list: Vec<usize>,
    }

    fn input(text: &str, line: Option<usize>, all: bool, list: &[usize]) -> Input {
        Input {
            text: text.into(),
            line,
            all,
            list: list.into(),
        }
    }

    #[test]
    fn values_in_quotes_and_empty_fields_are_understood() {
        let read = |value| parse::<Input>(value).unwrap();
        let value = json!({"text": "12", "line": "30"});
        assert_eq!(read(value), input("12", Some(30), false, &[]));
        let value = json!({"text": "a", "line": "3", "all": "True", "list": "[1, 2]"});
        assert_eq!(read(value), input("a", Some(3), true, &[1, 2]));
        let value = json!({"text": "a", "line": null, "all": null, "list": null});
        assert_eq!(read(value), input("a", None, false, &[]));
        // What fits stays as it is.
        let value = json!({"text": "true"});
        assert_eq!(read(value), input("true", None, false, &[]));
    }

    #[test]
    fn what_is_not_clear_is_an_error() {
        let error = |value| parse::<Input>(value).unwrap_err();
        assert!(error(json!({"line": 3})).contains("missing field `text`"));
        assert!(error(json!({"text": "a", "line": "three"})).contains("Invalid input"));
        assert!(error(json!({"text": null})).contains("Invalid input"));
        assert!(error(json!({"INVALID_JSON": "{"})).contains("not valid JSON"));
        assert!(error(json!("a")).contains("Invalid input"));
    }
}
