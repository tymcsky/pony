//! Finds the plain wish to keep working until the person says stop. The model looks for it too, but a small
//! one can miss it, and then long work would end after its first round.

/// Words that show that the wish is about the work of the agent, not about what a program should do.
const WORK: [&str; 7] = [
    "work",
    "working",
    "going",
    "continue",
    "improve",
    "improving",
    "iterating",
];
const NOT: [&str; 4] = ["not", "don't", "dont", "never"];
/// How many words "until I" and "stop" may be apart, as in "until I tell you to stop".
const APART: usize = 5;

/// The sentence of a request that says so, if nothing after it speaks of stopping.
pub fn to_keep_going(request: &str) -> Option<&str> {
    let mut wish = None;
    for sentence in request.split(['.', '!', '?', '\n']) {
        let words = words(sentence);
        if says_so(&words) {
            wish = Some(sentence.trim());
        } else if words.iter().any(|word| word == "stop") {
            wish = None;
        }
    }
    wish
}

fn words(sentence: &str) -> Vec<String> {
    let sentence = sentence.to_lowercase().replace('’', "'");
    let words = sentence.split(|c: char| !c.is_alphanumeric() && c != '\'');
    words
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

fn says_so(words: &[String]) -> bool {
    let is_until = |pair: &[String]| matches!(pair[0].as_str(), "until" | "till") && pair[1] == "i";
    let Some(at) = words.windows(2).position(is_until) else {
        return false;
    };
    let (before, after) = words.split_at(at);
    let has = |list: &[&str]| before.iter().any(|word| list.contains(&word.as_str()));
    has(&WORK) && !has(&NOT) && after.iter().skip(2).take(APART).any(|word| word == "stop")
}

#[cfg(test)]
mod tests {
    use super::to_keep_going;

    #[test]
    fn the_wish_is_found_in_the_words_that_people_use() {
        let text = "I want you to work on this game until I tell you to stop. Improve the map.";
        let wish = "I want you to work on this game until I tell you to stop";
        assert_eq!(to_keep_going(text), Some(wish));
        assert!(to_keep_going("Improve it, and KEEP GOING till I say \"stop\"!").is_some());
        assert!(to_keep_going("Continue until I stop you").is_some());
    }

    #[test]
    fn other_sentences_are_no_wish() {
        for text in [
            "Keep going",
            "The alarm should ring until I say stop",
            "Do not work on the map until I tell you to stop the server",
            "Work on it until I am back",
            "Add a stop button",
        ] {
            assert_eq!(to_keep_going(text), None, "{text}");
        }
    }

    #[test]
    fn a_later_word_about_stopping_ends_it() {
        let text = "Keep working until I say stop\nStop when you finish the current task";
        assert_eq!(to_keep_going(text), None);
    }
}
