//! Calls like the examples of a request, but with another option, such as `price(1234.5, "en")` beside
//! `price(1234.5, "de")`. What they give before and after a change shows whether it reaches further than it should. A
//! small model that has to change one case often changes all of them, and an example cannot show that.

use super::{Example, literal};

const MAX: usize = 3;
/// Longer texts are content, and no option.
const MAX_OPTION: usize = 12;

pub fn others(examples: &[Example]) -> Vec<Example> {
    let mut others: Vec<Example> = Vec::new();
    for other in examples.iter().filter_map(with_other_option) {
        let written = |example: &Example| example.call().replace('\'', "\"");
        let is_known = |known: &Example| written(known) == written(&other);
        if !examples.iter().chain(&others).any(is_known) {
            others.push(other);
        }
    }
    others.truncate(MAX);
    others
}

/// The call with another value for its last option. A function with a single value has none.
fn with_other_option(example: &Example) -> Option<Example> {
    let places = literal::places(&example.arguments)?;
    let place = places.iter().skip(1).rfind(|place| {
        let value = &example.arguments[(*place).clone()];
        value.starts_with(['"', '\'']) && is_option(&value[1..value.len() - 1])
    })?;
    let value = &example.arguments[place.clone()];
    let mut arguments = example.arguments.clone();
    arguments.replace_range(
        place.clone(),
        &format!("\"{}\"", other_than(&value[1..value.len() - 1])),
    );
    Some(Example {
        name: example.name.clone(),
        arguments,
        // Nobody knows. Nothing gives this, so what the call gives is always shown.
        wanted: "\"\\u0000\"".into(),
    })
}

fn is_option(value: &str) -> bool {
    let is_word = value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c));
    is_word && (1..=MAX_OPTION).contains(&value.len())
}

/// Two small letters are mostly a language or a country.
fn other_than(value: &str) -> &'static str {
    let is_code = value.len() == 2 && value.chars().all(|c| c.is_ascii_lowercase());
    match value {
        "en" => "fr",
        _ if is_code => "en",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::{super::in_request, *};

    #[test]
    fn only_an_option_gets_another_value() {
        let calls = |request: &str| {
            let others = others(&in_request(request));
            others.iter().map(Example::call).collect::<Vec<_>>()
        };
        assert_eq!(
            calls("price(1, 'de') is \"1 €\". price(2, \"de\") is \"2 €\"."),
            ["price(1, \"en\")", "price(2, \"en\")"]
        );
        assert_eq!(
            calls("f([1, 'a'], 'desc', 2) is 1"),
            ["f([1, 'a'], \"other\", 2)"]
        );
        for request in [
            "slug('ab') is 'ab'",
            "add(1, 2) is 3",
            "join('a', 'some more text') is 'a'",
            "p(1, 'de') is 1. p(1, 'en') is 1.",
        ] {
            let known = ["p(1, \"fr\")"];
            let found = calls(request);
            assert!(found.is_empty() || found == known, "{found:?}");
        }
    }
}
