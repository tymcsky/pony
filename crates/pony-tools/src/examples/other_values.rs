//! Calls like the examples of a request, but with another option, such as `price(1234.5, "en")` beside
//! `price(1234.5, "de")`. What they give before and after a change shows whether it reaches further than it should. A
//! small model that has to change one case often changes all of them, and an example cannot show that.

use std::{ops::Range, path::Path};

use super::{Example, literal};
use crate::imports::{self, body, only_file_with};

const MAX: usize = 3;
/// Longer texts are content, and no option.
const MAX_OPTION: usize = 12;
/// A longer function would fill a small context.
const MAX_CODE: usize = 1_500;

/// A function as it was before the work began, and the case that an example is about.
#[derive(Debug, PartialEq, Eq)]
pub struct Former {
    /// Such as `language is "de"`.
    pub case: String,
    pub code: String,
}

impl Former {
    /// For the first example with an option.
    pub fn of(root: &Path, examples: &[Example]) -> Option<Self> {
        let (example, option) = examples
            .iter()
            .find_map(|example| Some((example, option_in(example)?)))?;
        let path = only_file_with(root, &example.name)?;
        let content = std::fs::read(&path).ok()?;
        let code = imports::code_of(&path, &content, &example.name)?;
        let name = body::parameter(&path, &content, &example.name, option.index)?;
        (code.len() <= MAX_CODE).then(|| Former {
            case: format!("{name} is \"{}\"", option.value),
            code,
        })
    }
}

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

/// A short text that a call has as one of its values, but not as the first.
struct Choice<'a> {
    index: usize,
    /// Where it is, with its quotes.
    place: Range<usize>,
    value: &'a str,
}

fn option_in(example: &Example) -> Option<Choice<'_>> {
    let places = literal::places(&example.arguments)?;
    let options = places.into_iter().enumerate().skip(1);
    let mut options = options.filter_map(|(index, place)| {
        let written = &example.arguments[place.clone()];
        let is_text = written.starts_with(['"', '\'']);
        let value = is_text.then(|| &written[1..written.len() - 1])?;
        is_option(value).then_some(Choice {
            index,
            place,
            value,
        })
    });
    options.next_back()
}

fn with_other_option(example: &Example) -> Option<Example> {
    let option = option_in(example)?;
    let other = format!("\"{}\"", other_than(option.value));
    let mut arguments = example.arguments.clone();
    arguments.replace_range(option.place, &other);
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
    fn the_former_code_comes_with_the_case_of_the_example() {
        let dir = tempfile::tempdir().unwrap();
        let price = "export function price(value, language) {\n  return value;\n}";
        let code = format!("// Prices\n{price}\nexport const add = (a, b) => a + b;\n");
        std::fs::write(dir.path().join("a.js"), code).unwrap();
        let former = |request: &str| Former::of(dir.path(), &in_request(request));
        let expected = Former {
            case: "language is \"de\"".into(),
            code: price.into(),
        };
        assert_eq!(
            former("add(1, 2) is 3. price(1, 'de') is 1"),
            Some(expected)
        );
        assert_eq!(former("add(1, 2) is 3"), None);
    }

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
