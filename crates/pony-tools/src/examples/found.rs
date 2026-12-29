//! Finds examples such as `add(1, 2)` has to give `3` in a request.

use super::literal;

/// What can stand between a call and the value that it should give.
const WANTED: [&str; 19] = [
    "has to give",
    "has to return",
    "has to be",
    "must give",
    "must return",
    "must be",
    "should give",
    "should return",
    "should be",
    "should equal",
    "gives",
    "returns",
    "is",
    "===",
    "==",
    "=>",
    "->",
    "→",
    "=",
];
/// With one of these in the same line, it may be about what the code does wrong now.
const OF_A_MISTAKE: [&str; 12] = [
    "but",
    "instead",
    "currently",
    "now",
    "wrong",
    "bug",
    "expected",
    "error",
    "not",
    "still",
    "today",
    "why",
];
const MAX: usize = 10;

/// A call and what it should give, as the person wrote both.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Example {
    pub name: String,
    pub arguments: String,
    pub wanted: String,
}

impl Example {
    pub fn call(&self) -> String {
        format!("{}({})", self.name, self.arguments)
    }
}

pub fn all(request: &str) -> Vec<Example> {
    let mut all: Vec<Example> = Vec::new();
    for line in request.lines() {
        for (at, _) in line.match_indices('(') {
            if let Some(example) = read(line, at).filter(|example| !all.contains(example)) {
                all.push(example);
            }
        }
    }
    all.truncate(MAX);
    all
}

/// Reads the call whose bracket is at this place.
fn read(line: &str, open: usize) -> Option<Example> {
    let before = &line[..open];
    let start = before
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '_')
        .last()?
        .0;
    let name = &before[start..];
    // A method needs its object, and a part of a longer call is something else.
    let is_alone = !before[..start].ends_with(['.', '(', '$', '#']);
    if !is_alone || name.starts_with(|c: char| c.is_numeric()) {
        return None;
    }
    let inside = &line[open + 1..];
    let end = literal::arguments(inside)?;
    let after = inside[end + 1..].trim_start_matches('`').trim_start();
    let word = WANTED.iter().find(|word| after.starts_with(**word))?;
    let is_order = ["has", "must", "should"]
        .iter()
        .any(|start| word.starts_with(start));
    let lower = line.to_lowercase();
    let mut words = lower.split(|c: char| !c.is_alphanumeric());
    if !is_order && words.any(|word| OF_A_MISTAKE.contains(&word)) {
        return None;
    }
    let value = after[word.len()..].trim_start().trim_start_matches('`');
    let length = literal::length(value)?;
    let rest = value[length..].trim_start_matches('`');
    // As in "is 2 digits long".
    let is_over = rest.trim().is_empty()
        || rest.starts_with(['.', ',', ';', ')', '!'])
        || rest.trim_start().starts_with("and ");
    is_over.then(|| Example {
        name: name.into(),
        arguments: inside[..end].trim().into(),
        wanted: value[..length].into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(request: &str) -> Vec<String> {
        let all = all(request).into_iter();
        all.map(|example| format!("{} {}", example.call(), example.wanted))
            .collect()
    }

    #[test]
    fn examples_are_read_as_people_write_them() {
        for (request, expected) in [
            (
                "In German, so formatPrice(1234.5, \"de\") has to give \"1.234,50 €\". English stays.",
                "formatPrice(1234.5, \"de\") \"1.234,50 €\"",
            ),
            (
                "- `slug(\"A b\")` returns `\"a-b\"`",
                "slug(\"A b\") \"a-b\"",
            ),
            ("median([]) should be null, as before", "median([]) null"),
            ("add(1, 2) = 3", "add(1, 2) 3"),
            (
                "Now f(1) gives 3, but it must be 4. g(1) must be 2.",
                "g(1) 2",
            ),
        ] {
            assert_eq!(found(request), [expected], "{request}");
        }
        assert_eq!(found("f(1) == 1 and f(2) == 4"), ["f(1) 1", "f(2) 4"]);
    }

    #[test]
    fn what_is_no_example_is_left_alone() {
        for request in [
            "f(1) gives 3 instead of 4",
            "f(x) returns 1",
            "median(numbers) returns the median",
            "list.size() is 3",
            "f(1) is 2 digits long",
            "g(f(1)) == 1",
            "(see 3) is 4",
        ] {
            assert_eq!(found(request), [""; 0], "{request}");
        }
    }
}
