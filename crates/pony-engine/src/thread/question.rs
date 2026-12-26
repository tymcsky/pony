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

/// How a question begins that only offers more, after the work is done.
const OFFERS: [&str; 9] = [
    "would you like",
    "do you want me to",
    "want me to",
    "shall i also",
    "should i also",
    "can i help",
    "is there anything else",
    "anything else",
    "do you need anything else",
];
/// What the person has to decide even if it sounds like an offer.
const FOR_PERSON: [&str; 15] = [
    "delete",
    "remove",
    "overwrite",
    "drop",
    "reset",
    "push",
    "commit",
    "merge",
    "deploy",
    "publish",
    "release",
    "send",
    "install",
    "instead",
    "or",
];

/// Whether the model asks the person something.
pub fn asks_person(answer: &str) -> bool {
    answer.trim().ends_with('?') || !to_person(answer).is_empty()
}

/// Whether the work cannot go on without an answer of the person. An offer at the end does not say that the
/// work is complete, so it can be checked.
pub fn waits_for_person(answer: &str) -> bool {
    let questions = to_person(answer);
    asks_person(answer) && (questions.is_empty() || !questions.iter().all(|q| is_offer(q)))
}

/// The questions to the person at the end of an answer.
fn to_person(answer: &str) -> Vec<&str> {
    let paragraphs = answer.split("\n\n").filter(|part| !part.trim().is_empty());
    let last: Vec<_> = paragraphs.collect();
    let start = last.len().saturating_sub(PARAGRAPHS);
    last[start..]
        .iter()
        .flat_map(|part| questions(part))
        .collect()
}

fn questions(paragraph: &str) -> impl Iterator<Item = &str> {
    paragraph.match_indices('?').filter_map(|(at, _)| {
        // A mark in the middle of a word is part of a name or an address.
        let is_end = !paragraph[at + 1..].starts_with(|c: char| c.is_alphanumeric());
        let question = last_sentence(&paragraph[..at]);
        (is_end && is_to_person(question)).then_some(question)
    })
}

fn is_offer(question: &str) -> bool {
    let question = plain(question);
    OFFERS
        .iter()
        .any(|start| question.trim_start().starts_with(start))
        && !FOR_PERSON
            .iter()
            .any(|word| question.contains(&format!(" {word} ")))
}

/// The sentence at the end of a text.
fn last_sentence(text: &str) -> &str {
    let ends = [". ", "! ", "? ", "\n"].iter();
    let start = ends.filter_map(|end| text.rfind(end).map(|at| at + end.len()));
    &text[start.max().unwrap_or(0)..]
}

/// The words of a sentence in small letters, with a space around each.
fn plain(sentence: &str) -> String {
    let words = sentence.split(|c: char| !c.is_alphanumeric());
    let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
    format!(" {} ", words.join(" ").to_lowercase())
}

fn is_to_person(question: &str) -> bool {
    let question = plain(question);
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

    #[test]
    fn an_offer_does_not_wait_for_an_answer() {
        for text in [
            "The function is in.\n\nWould you like to add a test for `median`?",
            "Done. Do you want me to write a test too? The old ones pass.",
        ] {
            assert!(asks_person(text) && !waits_for_person(text), "{text}");
        }
        for text in [
            "Which one?",
            "Do you want me to delete the old files?",
            "Would you like tabs or spaces?",
            "Should I use the first one? Would you like a test?",
        ] {
            assert!(waits_for_person(text), "{text}");
        }
        assert!(!waits_for_person("All done."));
    }
}
