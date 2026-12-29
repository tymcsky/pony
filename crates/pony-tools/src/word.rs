//! Finds a name in a text, but not where it is only a part of a longer one.

/// Whether a character can be a part of a name.
pub fn is_part(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Where the name is.
pub fn places<'a>(text: &'a str, name: &'a str) -> impl Iterator<Item = usize> + 'a {
    let places = text.match_indices(name).map(|(at, _)| at);
    places.filter(move |at| {
        !text[..*at].ends_with(is_part) && !text[at + name.len()..].starts_with(is_part)
    })
}

pub fn has(text: &str, name: &str) -> bool {
    places(text, name).next().is_some()
}

pub fn replace(text: &str, old: &str, new: &str) -> String {
    let (mut result, mut done) = (String::new(), 0);
    for at in places(text, old) {
        result.push_str(&text[done..at]);
        result.push_str(new);
        done = at + old.len();
    }
    result + &text[done..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_names_count() {
        let text = "get(getUser, $get, get_all).get";
        assert_eq!(
            replace(text, "get", "find"),
            "find(getUser, $get, get_all).find"
        );
        assert!(has("a.get()", "get") && !has("target getä", "get"));
    }
}
