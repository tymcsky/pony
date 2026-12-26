//! Shows the model the request again after its first look around. By then it has read a lot, and small models no
//! longer know what they were looking for.

use super::Steer;

/// After how many replies without a change this happens.
const STEPS_ONLY_LOOKING: u32 = 4;

impl Steer {
    pub fn request_again(&self) -> Option<String> {
        if self.steps != STEPS_ONLY_LOOKING || self.changed || self.request.is_empty() {
            return None;
        }
        Some(format!(
            "This is what the person wants:\n{}\nIf you know enough for it by now, do it. Otherwise look only at \
             what is missing for it.",
            self.request.text()
        ))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{super::Course, *};

    #[test]
    fn a_model_that_only_looks_sees_the_request_again() {
        let steps = |changes: bool| {
            let mut steer = Steer::default();
            steer.asked("The last page is missing. Fix it.");
            if changes {
                steer.follow("edit_file", &json!({"path": "a.js"}));
            }
            let steps = (0..STEPS_ONLY_LOOKING + 1).map(|_| steer.after_calls());
            steps.collect::<Vec<_>>()
        };
        let noted = steps(false);
        let place = noted.iter().position(|step| *step != Course::Fine);
        assert_eq!(place, Some(STEPS_ONLY_LOOKING as usize - 1));
        assert!(matches!(&noted[3], Course::Note(note) if note.contains("The last page")));
        assert!(steps(true).iter().all(|step| *step == Course::Fine));
    }
}
