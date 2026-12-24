//! Tells whether an answer ends by asking the person something. Then Pony must not send the model on,
//! because it would have to choose between the question and what Pony says.

/// How many paragraphs from the end can hold the question. What follows it is often a list of choices.
const PARAGRAPHS: usize = 2;
/// A question that has more text after it is only for the person with one of these. Others are part of
/// an explanation, such as "Why did it fail? The path was wrong."
const TO_PERSON: [&str; 9] = [
    "you",
    "your",
    "want me",
    "should i",
    "should we",
    "shall i",
    "shall we",
    "can i",
    "may i",
];

/// Whether the model waits for an answer of the person.
pub fn asks_person(answer: &str) -> bool {
    let answer = answer.trim();
    if answer.ends_with('?') {
        return true;
    }
    let paragraphs = answer.split("\n\n").filter(|part| !part.trim().is_empty());
    let last: Vec<_> = paragraphs.collect();
    let start = last.len().saturating_sub(PARAGRAPHS);
    last[start..].iter().any(|part| has_question(part))
}

fn has_question(paragraph: &str) -> bool {
    paragraph.match_indices('?').any(|(at, _)| {
        // A mark in the middle of a word is part of a name or an address.
        let is_end = !paragraph[at + 1..].starts_with(|c: char| c.is_alphanumeric());
        is_end && is_to_person(last_sentence(&paragraph[..at]))
    })
}

/// The sentence at the end of a text.
fn last_sentence(text: &str) -> &str {
    let ends = [". ", "! ", "? ", "\n"].iter();
    let start = ends.filter_map(|end| text.rfind(end).map(|at| at + end.len()));
    &text[start.max().unwrap_or(0)..]
}

fn is_to_person(question: &str) -> bool {
    let words: Vec<_> = question
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let question = format!(" {} ", words.join(" ").to_lowercase());
    TO_PERSON
        .iter()
        .any(|words| question.contains(&format!(" {words} ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_to_the_person_is_noticed_before_more_text() {
        for text in [
            "Which one?",
            "The key is fixed. Do you want me to repair the scene file too? I left the rest as it was.",
            "It starts.\n\nWant me to fix the errors next? They are the two loudest ones.",
            "Should I go on with one of these?\n\n- the menu\n- the sound",
        ] {
            assert!(asks_person(text), "{text}");
        }
    }

    #[test]
    fn other_text_is_not_a_question_to_the_person() {
        for text in [
            "",
            "All done.",
            "Why did it fail? The path was wrong.",
            "Open http://localhost/?you=1 to see it.",
            "Do you want sound? I took that as a yes.\n\nThe sound is in.\n\nThe tests pass.",
        ] {
            assert!(!asks_person(text), "{text}");
        }
    }
}
