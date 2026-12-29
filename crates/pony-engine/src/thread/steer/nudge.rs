//! What a model hears that stopped without a call although it does not seem to be done.

use pony_protocol::model::Message;
use pony_providers::set_text;

use super::{
    super::question::asks_person,
    App, MAX_NUDGES, NOT_REPORTED, Steer, Tasks,
    claims::claims_work,
    ending::{announces, is_finished_list, is_written_call},
};

/// Takes a call that is only text out of a reply. Models go on in the form that they see from themselves, so one
/// of these leads to the next.
pub fn forget_written_call(message: &mut Message) {
    let instead = match message.tool_uses().next() {
        Some(_) => "",
        None => "I did not call a tool.",
    };
    set_text(message, instead);
}

impl Steer {
    /// Whether the person may want such an answer.
    fn wants_json(&self) -> bool {
        self.request.text().to_lowercase().contains("json")
    }

    /// Whether the person asks about something, which can be work that was done before.
    pub(super) fn is_question(&self) -> bool {
        self.request.text().trim_end().ends_with('?')
    }

    /// Whether a text is only a call or a plan in the form of one, which nobody asked for.
    pub fn is_written_call(&self, text: &str) -> bool {
        is_written_call(text) && !self.wants_json()
    }

    /// What to tell a model that stopped without a call although it does not seem to be done.
    /// `app` is what the model could open.
    pub fn nudge(&mut self, text: &str, cut_off: bool, app: App) -> Option<String> {
        self.must_call = false;
        if self.nudges >= MAX_NUDGES {
            return None;
        }
        let text = text.trim();
        let note = if text.is_empty() && cut_off {
            "Your thinking took up all the room for this reply. Think only briefly now. Then make \
             the next call, or give your answer."
        } else if text.is_empty() {
            "Your reply had no answer and no call. Make the next call now, or give your answer."
        } else if cut_off {
            "Your answer was cut off because it was too long. Go on exactly where it stopped."
        } else if asks_person(text) {
            // It waits for the person.
            return None;
        } else if self.is_written_call(text) && self.steps > 0 && is_finished_list(text) {
            "The person cannot see your task list like that. If everything is done, say in a sentence or two \
             what you did or found. Otherwise go on by calling the tools."
        } else if self.is_written_call(text) {
            self.must_call = true;
            // Models take a word about the form for a wish to have it.
            match self.acted {
                false => {
                    "You only wrote about your next step, so nothing ran. Call the tool for it now."
                }
                // A small model took the words above for its work before, and began to doubt that.
                true => {
                    "What you did before is in place. But your last reply was only a plan, so none of it ran. \
                     Call the tool for its next step now."
                }
            }
        } else if !self.acted && self.nudges == 0 && claims_work(text) && !self.is_question() {
            "Your answer says that you changed something, but for this request nothing was changed, and no \
             command ran. If the work is still to do, do it now by calling the tools. If you meant \
             work from before, or of somebody else, give your answer again."
        } else if announces(text) {
            "You said what you would do next, but did not do it. Do it now by calling the tool. If \
             you are done, give your final answer instead."
        } else {
            if self.owes_findings && self.can_report {
                self.owes_findings = false;
                self.nudges += 1;
                return Some(NOT_REPORTED.into());
            }
            let open = |tasks: &&mut Tasks| tasks.is_current() && !tasks.asked && tasks.age > 0;
            let Some(tasks) = self.tasks.as_mut().filter(open) else {
                let note = self.shown.note(app)?;
                self.nudges += 1;
                return Some(note.into());
            };
            tasks.asked = true;
            self.nudges += 1;
            return Some(format!(
                "You stopped, but your task list still has open tasks:\n{}\nGo on with the next \
                 one. If they are done, or you cannot go on without the person, update the list \
                 and say so.",
                tasks.left()
            ));
        };
        self.nudges += 1;
        Some(note.into())
    }
}

#[cfg(test)]
mod tests {
    use pony_protocol::model::Block;
    use serde_json::json;

    use super::{
        super::{Course, REPORT, STEPS_BETWEEN_REMINDERS, TASKS_ARE_STALE},
        *,
    };

    #[test]
    fn a_call_written_as_text_leads_to_a_note() {
        let call = r#"{"commands": [{"action": "ls"}]}"#;
        let mut steer = Steer::default();
        steer.asked("Fix the bug");
        let note = steer.nudge(call, false, App::None);
        assert!(note.unwrap().contains("nothing ran"));
        assert!(steer.must_call);
        steer.follow("edit_file", &json!({"path": "a.js"}));
        steer.after_calls();
        assert!(!steer.must_call);
        let note = steer.nudge(call, false, App::None);
        assert!(note.unwrap().contains("before is in place"));
        // Now there is work behind it.
        let list = r#"{"tasks": [{"title": "Fix it", "status": "done"}]}"#;
        let note = steer.nudge(list, false, App::None);
        assert!(note.unwrap().contains("in a sentence"));
        assert!(!steer.must_call);
        let mut steer = Steer::default();
        steer.asked("Answer with JSON that lists the commands");
        assert_eq!(steer.nudge(call, false, App::None), None);
    }

    #[test]
    fn work_that_was_not_done_is_noticed() {
        let claim = "I have fixed the bug in `a.js`.";
        let nudge = |request: &str, tool: &str| {
            let mut steer = Steer::default();
            steer.asked(request);
            steer.follow(tool, &json!({"path": "a.js"}));
            steer.nudge(claim, false, App::None)
        };
        let note = nudge("Fix the bug", "read_file").unwrap();
        assert!(note.contains("nothing was changed"), "{note}");
        assert_eq!(nudge("Fix the bug", "edit_file"), None);
        assert_eq!(nudge("Fix the bug", "shell"), None);
        assert_eq!(nudge("What did you do?", "read_file"), None);
    }

    #[test]
    fn a_written_call_does_not_stay_in_the_conversation() {
        let text = Block::Text {
            text: r#"{"plan": "Look around"}"#.into(),
        };
        let call = Block::ToolUse {
            id: "1".into(),
            name: "glob".into(),
            input: json!({"pattern": "*"}),
        };
        let mut message = Message::user(vec![text.clone()]);
        forget_written_call(&mut message);
        assert_eq!(message.text(), "I did not call a tool.");
        let mut message = Message::user(vec![text, call.clone()]);
        forget_written_call(&mut message);
        assert_eq!(message.content, [call]);
    }

    #[test]
    fn open_tasks_are_brought_up() {
        let mut steer = Steer::default();
        let list = |status| json!({"tasks": [{"title": "Fix it", "status": status}]});
        steer.update_tasks(&list("in_progress"));
        // The list alone does not mean that the work began.
        assert_eq!(steer.nudge("Here is my plan.", false, App::None), None);
        for _ in 1..TASKS_ARE_STALE {
            assert_eq!(steer.after_calls(), Course::Fine);
        }
        assert!(matches!(steer.after_calls(), Course::Note(note) if note.contains("Fix it")));
        assert_eq!(
            steer.nudge("Which one do you want?", false, App::None),
            None
        );
        assert!(steer.nudge("Halfway there.", false, App::None).is_some());
        assert_eq!(steer.nudge("Halfway there.", false, App::None), None);
        steer.update_tasks(&list("done"));
        steer.after_calls();
        assert_eq!(steer.nudge("All done.", false, App::None), None);
        assert_eq!(steer.state(), "");
    }

    #[test]
    fn a_step_that_went_wrong_counts_as_work_on_the_tasks() {
        let mut steer = Steer::default();
        steer.update_tasks(&json!({"tasks": [{"title": "Fix it", "status": "pending"}]}));
        steer.is_wrong = true;
        assert_eq!(steer.after_calls(), Course::Fine);
        assert!(steer.nudge("I leave it.", false, App::None).is_some());
    }

    #[test]
    fn tasks_of_an_earlier_request_do_not_interrupt() {
        let mut steer = Steer::default();
        let list = |status| json!({"tasks": [{"title": "Add sound", "status": status}]});
        steer.asked("Improve the game");
        assert_eq!(steer.old_tasks(), None);
        steer.update_tasks(&list("pending"));
        steer.after_calls();
        steer.start_turn(false);
        assert!(steer.asked("Run the game for me"));
        assert!(steer.old_tasks().unwrap().contains("Add sound"));
        steer.follow("write_file", &json!({"path": "start.sh"}));
        for _ in 1..STEPS_BETWEEN_REMINDERS {
            assert_eq!(steer.after_calls(), Course::Fine);
        }
        let Course::Note(note) = steer.after_calls() else {
            panic!("no reminder");
        };
        assert!(!note.contains("Add sound") && note.contains("- Improve the game"));
        assert_eq!(steer.nudge("It is open.", false, App::None), None);
        assert!(steer.state().contains("from an earlier request"));
        // The model takes it up again.
        steer.update_tasks(&list("in_progress"));
        steer.after_calls();
        let note = steer.nudge("It is open.", false, App::None);
        assert!(note.unwrap().contains("Add sound"));
        assert!(!steer.take_round_done());
        steer.update_tasks(&list("done"));
        assert!(steer.take_round_done() && !steer.take_round_done());
        // It was finished before.
        steer.update_tasks(&list("done"));
        assert!(!steer.take_round_done());
    }

    #[test]
    fn the_findings_of_a_review_are_asked_for_once() {
        let mut steer = Steer::default();
        let nudge = |steer: &mut Steer| steer.nudge("I found two bugs.", false, App::None);
        steer.can_report = true;
        steer.asked("Review it. Use report_findings.");
        steer.asked("Also look at the tests.");
        // The answers of its agents start a new turn.
        steer.start_turn(false);
        assert_eq!(nudge(&mut steer).as_deref(), Some(NOT_REPORTED));
        assert_eq!(nudge(&mut steer), None);

        steer.asked("Review it. Use report_findings.");
        steer.follow(REPORT, &json!({}));
        assert_eq!(nudge(&mut steer), None);
        // Something else in a later turn.
        steer.asked("Review it. Use report_findings.");
        steer.start_turn(false);
        steer.asked("What is this?");
        assert_eq!(nudge(&mut steer), None);
        steer.can_report = false;
        steer.asked("Review it. Use report_findings.");
        assert_eq!(nudge(&mut steer), None);
    }

    #[test]
    fn what_was_changed_has_to_be_opened() {
        let mut steer = Steer::default();
        steer.asked("Change it");
        let nudge = |steer: &mut Steer| steer.nudge("All done.", false, App::Page).is_some();
        steer.follow("write_file", &json!({"path": "js/Game.js"}));
        assert_eq!(steer.nudge("Is that right?", false, App::Page), None);
        // It must not hear to go on right after it asked the person, whatever it says after that.
        let asks = "Do you want me to repair the scene file too? I left the rest as it was.";
        assert_eq!(steer.nudge(asks, false, App::Page), None);
        assert!(nudge(&mut steer));
        assert!(!nudge(&mut steer));
        // The work of agents counts too, also if their answers start a new turn.
        steer.start_turn(true);
        steer.asked("Go on");
        steer.follow("agent", &json!({"kind": "explore"}));
        assert!(!nudge(&mut steer));
        steer.follow("agent", &json!({"kind": "work"}));
        steer.start_turn(true);
        assert!(nudge(&mut steer));
        assert!(!steer.is_small());
        assert!(steer.take_changed());
        assert!(!steer.take_changed());
    }
}
