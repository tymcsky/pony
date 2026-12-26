//! What a model hears that asks something while nobody is there to answer.

use super::{super::question::asks_person, Steer};

/// A longer answer that ends with a question mostly says something, and only offers more.
const SHORT_ANSWER: usize = 600;

impl Steer {
    /// The request again, because a small model that asks has often lost sight of it.
    pub fn answer_for_nobody(&self) -> String {
        format!(
            "Nobody is there to answer. This is all that the person wrote:\n<request>\n{}\n</request>\nTake \
             the most likely reading, go on, and say in your answer which one you took.",
            self.request.text()
        )
    }

    /// The same for a question at the end of a turn that brought nothing, once in each turn.
    pub fn send_on_alone(&mut self, answer: &str) -> Option<String> {
        let is_asking = !self.changed && answer.len() < SHORT_ANSWER && asks_person(answer);
        if !is_asking || self.request.is_empty() || std::mem::replace(&mut self.asked_nobody, true)
        {
            return None;
        }
        Some(self.answer_for_nobody())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_question_to_nobody_brings_the_request_back() {
        let question = "Which bug do you want me to fix?";
        let mut steer = Steer::default();
        steer.asked("The last page is missing. Fix it.");
        assert_eq!(steer.send_on_alone("It is fixed."), None);
        let note = steer.send_on_alone(question).unwrap();
        assert!(note.contains("The last page is missing."), "{note}");
        assert_eq!(steer.send_on_alone(question), None);

        // Now it only offers more.
        let mut steer = Steer::default();
        steer.asked("The last page is missing. Fix it.");
        steer.follow("edit_file", &json!({"path": "a.js"}));
        assert_eq!(steer.send_on_alone("Fixed. Do you want a test?"), None);
    }
}
