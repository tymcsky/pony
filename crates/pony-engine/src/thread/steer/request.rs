//! What the person asked for. It stays the same request until they write something new after its turn,
//! also while Pony goes on by itself in further turns.

use pony_tools::clip;

use crate::prompt::without_notes;

/// How much of each message a reminder repeats. What a person writes by hand fits. Something long that
/// they pasted does not have to come again and again.
const MESSAGE_BYTES: usize = 4_000;
/// A request that is longer than this probably has several points.
const LONG_BYTES: usize = 200;
/// How many earlier requests are remembered, and how much of each.
const MAX_BEFORE: usize = 6;
const BEFORE_BYTES: usize = 400;

#[derive(Default)]
pub struct Request {
    messages: Vec<String>,
    /// The start and the end of the requests before it, the latest last. What the person said there
    /// for all the work still holds.
    before: Vec<String>,
    /// Whether its turn is over, so that the next message begins a new request.
    is_over: bool,
}

impl Request {
    pub fn end_turn(&mut self) {
        self.is_over = true;
    }

    /// Adds what the person wrote. Returns whether that begins a new request.
    pub fn add(&mut self, text: &str) -> bool {
        let is_new = self.is_over || self.messages.is_empty();
        if is_new {
            if !self.is_empty() {
                let text = clip(&self.text(), BEFORE_BYTES);
                let words: Vec<_> = text.split_whitespace().collect();
                self.before.push(words.join(" "));
                let extra = self.before.len().saturating_sub(MAX_BEFORE);
                self.before.drain(..extra);
            }
            self.messages.clear();
            self.is_over = false;
        }
        self.messages.push(text.into());
        is_new
    }

    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    /// All messages but the last one.
    pub fn earlier(&self) -> &[String] {
        self.messages
            .split_last()
            .map_or(&[], |(_, earlier)| earlier)
    }

    /// Reminds of what the person wrote before this request. Empty if there is nothing.
    pub fn before(&self) -> String {
        match self.before.is_empty() {
            true => String::new(),
            false => format!(
                "\nBefore that, the person wrote:\n- {}\nThat is no work to do now. But a rule in it \
                 that is meant for all your work, such as \"always\" or \"until I say stop\", still \
                 holds, unless the person ended it.\n",
                self.before.join("\n- ")
            ),
        }
    }

    pub fn has_several_points(&self) -> bool {
        let len = |text: &String| without_notes(text).len();
        self.messages.iter().map(len).sum::<usize>() > LONG_BYTES
    }

    pub fn text(&self) -> String {
        let messages = self.messages.iter();
        let messages = messages.map(|text| clip(without_notes(text), MESSAGE_BYTES));
        messages.collect::<Vec<_>>().join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_goes_on_until_a_message_after_its_turn() {
        let mut request = Request::default();
        assert!(request.add("Build it"));
        assert!(!request.add("With sound"));
        assert!(!request.add("Be quick"));
        assert_eq!(request.text(), "Build it\nWith sound\nBe quick");
        assert_eq!(request.earlier(), ["Build it", "With sound"]);
        // Pony goes on by itself, for example because an agent is done.
        request.end_turn();
        assert_eq!(request.text(), "Build it\nWith sound\nBe quick");
        assert!(request.add("Now fix it"));
        assert_eq!(request.text(), "Now fix it");
        assert!(request.earlier().is_empty());
        assert!(
            request
                .before()
                .contains("- Build it With sound Be quick\n")
        );
    }

    #[test]
    fn earlier_requests_are_remembered_in_short() {
        let mut request = Request::default();
        request.add("Never touch the tests");
        assert_eq!(request.before(), "");
        for number in 1..=MAX_BEFORE {
            request.end_turn();
            request.add(&format!("{number} {}", "long ".repeat(500)));
        }
        assert!(request.before().contains("- Never touch the tests\n"));
        assert!(request.before().len() < (MAX_BEFORE + 1) * (BEFORE_BYTES + 100));
        request.end_turn();
        request.add("More");
        assert!(!request.before().contains("Never"));
    }

    #[test]
    fn what_a_person_writes_stays_whole() {
        let mut request = Request::default();
        let text = format!("{} and the last point", "a point, ".repeat(200));
        request.add(&text);
        assert_eq!(request.text(), text);
        assert!(request.has_several_points());
        request.end_turn();
        request.add("Fix the typo");
        assert!(!request.has_several_points());
        request.end_turn();
        request.add(&"pasted ".repeat(2_000));
        assert!(request.text().len() < MESSAGE_BYTES + 200);
    }
}
