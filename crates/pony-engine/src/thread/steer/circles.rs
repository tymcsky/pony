//! Notices when a model goes in circles over several steps: it makes calls that it made before, and they
//! give what they gave before. A new step in between does not hide that.

use std::collections::{HashMap, VecDeque};

use pony_protocol::model::ImageData;
use serde_json::Value;

use super::{Course, hash};

/// How many of the last replies count.
const REPLIES: usize = 12;
/// After how many replies with nothing but repeated calls the model is told.
const BEFORE_NOTE: usize = 2;
/// After how many of them the turn ends. In real sessions that went well there were at most three.
const MAX: usize = 6;

const NOTE: &str = "You are repeating calls whose results you already have. Decide now with what you \
                    know: take a step that you have not taken yet, or give your answer. If only the \
                    person can decide, ask them.";

#[derive(Default)]
pub struct Circles {
    /// What each call gave the last time, and how many changes there were before it.
    seen: HashMap<u64, (u64, u32)>,
    changes: u32,
    /// What the current reply did so far: whether all of its calls were repeated.
    current: Option<bool>,
    /// The same for the last replies.
    last: VecDeque<bool>,
}

/// A call that ran or failed, with what it gave.
pub struct Done<'a> {
    pub name: &'a str,
    pub input: &'a Value,
    pub text: &'a str,
    pub image: Option<&'a ImageData>,
    pub failed: bool,
}

impl Circles {
    /// Follows a call of the current reply.
    pub fn follow(&mut self, call: &Done) {
        let key = hash(&(call.name, call.input.to_string()));
        let result = hash(&(
            without_times(call.text),
            call.image.map(|image| &image.data),
        ));
        let is_edit = pony_tools::CHANGING_FILES.contains(&call.name);
        // The same command after a change is a new check, also if it still finds the same. But a change
        // that was made before is no progress, whatever changed in between.
        let state = |changes| (result, if is_edit { 0 } else { changes });
        let before = self.seen.insert(key, state(self.changes));
        let is_repeated = before == Some(state(self.changes)) && !waits(call);
        if !is_repeated && changes_files(call) {
            self.changes += 1;
            self.seen.insert(key, state(self.changes));
        }
        self.add(is_repeated);
    }

    /// Follows a call that did not run, such as one that was not allowed.
    pub fn follow_other(&mut self) {
        self.add(false);
    }

    fn add(&mut self, is_repeated: bool) {
        self.current = Some(self.current.unwrap_or(true) && is_repeated);
    }

    /// The reply is over. Returns what the next step is.
    pub fn end_reply(&mut self) -> Course {
        let is_repeated = self.current.take().unwrap_or(false);
        self.last.push_back(is_repeated);
        if self.last.len() > REPLIES {
            self.last.pop_front();
        }
        let count = self.last.iter().filter(|repeated| **repeated).count();
        match count {
            _ if !is_repeated => Course::Fine,
            MAX.. => Course::Stuck,
            BEFORE_NOTE.. => Course::Note(NOTE.into()),
            _ => Course::Fine,
        }
    }
}

pub(super) fn changes_files(call: &Done) -> bool {
    match call.name {
        "agent" => !call.failed,
        name if pony_tools::CHANGING_FILES.contains(&name) => !call.failed,
        "shell" => call.text.contains(super::COMMAND_CHANGED),
        _ => false,
    }
}

/// Whether the call is there to wait, for a command or for the person. That may take many calls.
fn waits(call: &Done) -> bool {
    match call.name {
        "background_output" => call.input["wait_seconds"].as_u64().unwrap_or(0) > 0,
        "ask_user" => true,
        _ => false,
    }
}

/// A text without how long something took, which is different each time.
fn without_times(text: &str) -> String {
    let words = text.split_whitespace().filter(|word| !is_time(word));
    words.collect::<Vec<_>>().join(" ")
}

/// Whether a word is a time, such as `0.32s`, `(12ms)` or `10:42:07`.
pub(super) fn is_time(word: &str) -> bool {
    let word = word.trim_matches(|c: char| !c.is_alphanumeric());
    let is_number = |text: &str| text.parse::<f64>().is_ok();
    let units = ["ms", "s", "m"].iter();
    let is_length = |number: Option<&str>| number.is_some_and(is_number);
    units.map(|unit| word.strip_suffix(unit)).any(is_length)
        || word.contains(':') && word.split(':').all(is_number)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// A reply with one call.
    fn step(circles: &mut Circles, name: &str, input: &Value, text: &str) -> Course {
        circles.follow(&Done {
            name,
            input,
            text,
            image: None,
            failed: false,
        });
        circles.end_reply()
    }

    fn is_note(course: &Course) -> bool {
        matches!(course, Course::Note(_))
    }

    #[test]
    fn repetition_leads_to_a_note_and_then_to_an_end() {
        let mut circles = Circles::default();
        let courses: Vec<_> = (0..=MAX)
            .map(|_| step(&mut circles, "use_app", &json!({}), "a picture"))
            .collect();
        assert_eq!(courses[..2], [Course::Fine, Course::Fine]);
        assert!(courses[2..MAX].iter().all(is_note));
        assert_eq!(courses[MAX], Course::Stuck);
    }

    #[test]
    fn a_new_step_in_between_does_not_hide_circles() {
        let mut circles = Circles::default();
        let last = (0..20).map(|n| match n % 3 {
            0 => step(&mut circles, "grep", &json!({"pattern": n}), "nothing"),
            n => step(&mut circles, "read_file", &json!({"path": n}), "text"),
        });
        assert!(last.into_iter().any(|course| course == Course::Stuck));
    }

    #[test]
    fn a_change_that_is_made_and_taken_back_again_and_again_is_noticed() {
        let mut circles = Circles::default();
        let last = (0..20).map(|n| match n % 3 {
            2 => step(
                &mut circles,
                "shell",
                &json!({"command": "test"}),
                "failed in 0.3s",
            ),
            n => step(
                &mut circles,
                "edit_file",
                &json!({"new_text": n}),
                "Changed.",
            ),
        });
        assert!(last.into_iter().any(|course| course == Course::Stuck));
    }

    #[test]
    fn the_same_check_after_each_new_change_is_fine() {
        let mut circles = Circles::default();
        for n in 0..20 {
            let edit = json!({"new_text": n});
            assert_eq!(
                step(&mut circles, "edit_file", &edit, "Changed."),
                Course::Fine
            );
            let test = json!({"command": "test"});
            assert_eq!(step(&mut circles, "shell", &test, "1 failed"), Course::Fine);
        }
    }

    #[test]
    fn waiting_for_a_command_is_fine() {
        let mut circles = Circles::default();
        let running = "(no new output)\n[still running]";
        for _ in 0..20 {
            let wait = json!({"id": 1, "wait_seconds": 60});
            let course = step(&mut circles, "background_output", &wait, running);
            assert_eq!(course, Course::Fine);
        }
        let look = json!({"id": 1});
        let mut looks = (0..20).map(|_| step(&mut circles, "background_output", &look, running));
        assert!(looks.any(|course| course == Course::Stuck));
    }

    #[test]
    fn a_reply_with_something_new_is_not_a_repetition() {
        let mut circles = Circles::default();
        for n in 0..20 {
            for input in [json!({"path": "a"}), json!({"path": n})] {
                circles.follow(&Done {
                    name: "read_file",
                    input: &input,
                    text: "text",
                    image: None,
                    failed: false,
                });
            }
            assert_eq!(circles.end_reply(), Course::Fine);
        }
    }

    #[test]
    fn only_times_are_left_out() {
        assert_eq!(
            without_times("2 failed in 0.32s (15ms) at 10:42:07"),
            without_times("2 failed in 1.4s (9ms) at 10:43:11")
        );
        assert_ne!(without_times("2 failed"), without_times("1 failed"));
        assert_ne!(without_times("a.rs:12:5"), without_times("a.rs:14:5"));
    }
}
