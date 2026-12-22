//! Keeps the model on course: notices when it repeats itself, or stops before it is done. Large
//! models rarely need this, but small ones that run locally do.

use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
};

use pony_protocol::model::Message;
use serde_json::Value;

/// How often in a row the model is asked to go on after it stopped too early.
const MAX_NUDGES: u32 = 2;
/// After how many replies in a row with nothing but repeated calls the model is told.
const REPEATS_BEFORE_NOTE: u32 = 2;
/// After how many of them the turn ends.
const MAX_REPEATS: u32 = 8;
/// After how many replies the model is reminded of a task list that it left alone.
const TASKS_ARE_STALE: u32 = 10;
/// After how many replies in a turn the model is reminded of the whole request. In a long turn, small
/// models lose themselves in one detail while other parts are not even begun.
const STEPS_BETWEEN_REMINDERS: u32 = 12;
/// After how many files that the model read in one turn it is reminded of its agents. If it reads all
/// of a project by itself, its conversation has to be summarized again and again.
const FILES_FOR_AGENTS: usize = 8;
/// The same for the open tasks in a list.
const TASKS_FOR_AGENTS: usize = 3;
/// How much of the request a reminder repeats.
const MAX_REQUEST_CHARS: usize = 400;
/// A result that is shorter than this is not worth replacing.
const SHORT_BYTES: usize = 300;

/// How many of the files that the model read are named after a summary.
const MAX_FILES: usize = 80;

const SAME_RESULT: &str = "[The result is exactly the same as when you made this call before. It is \
                           still in the conversation above, so use that one and go on.]";

/// What the next step is after a reply with calls.
#[derive(Debug, PartialEq, Eq)]
pub enum Course {
    Fine,
    Note(String),
    Stuck,
}

#[derive(Default)]
pub struct Steer {
    /// A hash of the last result of each call that is still in the conversation.
    results: HashMap<u64, u64>,
    repeated: u32,
    nudges: u32,
    /// How many replies with calls this turn had.
    steps: u32,
    /// What the user asked for first and last in this turn.
    requests: Vec<String>,
    tasks: Option<Tasks>,
    /// The files that it read in this turn. `None` if it has no agents, or knows about them.
    alone: Option<HashSet<String>>,
    /// How many tasks are open.
    open: usize,
    /// The files that the model read, the latest last.
    files: Vec<String>,
}

struct Tasks {
    list: String,
    is_open: bool,
    /// How many replies came since the last update.
    age: u32,
    /// Whether the model stopped with open tasks in this turn and was asked about them.
    asked: bool,
}

impl Steer {
    /// Takes up the task list of a saved conversation.
    pub fn resume(messages: &[Message]) -> Self {
        let mut steer = Self::default();
        for call in messages.iter().flat_map(Message::tool_uses) {
            if call.name == "read_file" {
                steer.add_file(call.input);
            }
        }
        let calls = messages.iter().flat_map(Message::tool_uses);
        if let Some(call) = calls.filter(|call| call.name == "update_tasks").last() {
            steer.update_tasks(call.input);
        }
        steer
    }

    pub fn start_turn(&mut self, has_agents: bool) {
        self.alone = has_agents.then(HashSet::new);
        (self.repeated, self.nudges, self.steps) = (0, 0, 0);
        self.requests.clear();
        if let Some(tasks) = &mut self.tasks {
            (tasks.age, tasks.asked) = (0, false);
        }
    }

    /// Remembers what the user wrote, for reminders in a long turn.
    pub fn asked(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.requests.truncate(1);
        self.requests.push(text.into());
    }

    /// What the user asked for at the start of this turn, if they wrote something else since.
    pub fn first_request(&self) -> Option<&str> {
        match &self.requests[..] {
            [first, _] => Some(first),
            _ => None,
        }
    }

    /// Earlier results are no longer in the conversation.
    pub fn forget_results(&mut self) {
        self.results.clear();
    }

    fn add_file(&mut self, input: &Value) {
        if let Some(path) = input["path"].as_str() {
            let path = path.replace('\\', "/");
            self.files.retain(|file| *file != path);
            self.files.push(path);
        }
    }

    /// What a summary must not lose, whatever the model writes.
    pub fn state(&self) -> String {
        let mut text = String::new();
        if !self.files.is_empty() {
            let start = self.files.len().saturating_sub(MAX_FILES);
            let files = self.files[start..].join(", ");
            text.push_str(&format!(
                "\nYou already read these files, at least in part: {files}\nGo on with what is \
                 left, and read one of them again only if you need its exact text.\n"
            ));
        }
        if let Some(tasks) = self.tasks.as_ref().filter(|tasks| tasks.is_open) {
            text.push_str(&format!("\nYour task list:\n{}", tasks.list));
        }
        text
    }

    fn update_tasks(&mut self, input: &Value) {
        let Some(entries) = input["tasks"].as_array() else {
            return;
        };
        let (mut list, mut open) = (String::new(), 0);
        for entry in entries {
            let status = entry["status"].as_str().unwrap_or("pending");
            open += usize::from(!matches!(status, "done" | "completed"));
            let title = entry["title"].as_str().unwrap_or_default();
            let agent = match entry["agent"].as_str().map(str::trim) {
                None | Some("") => String::new(),
                Some(name) => format!(" (agent {name})"),
            };
            let line = format!("{title}{agent}").replace('\n', " ");
            list.push_str(&format!("- [{status}] {line}\n"));
        }
        self.open = open;
        self.tasks = Some(Tasks {
            list,
            is_open: open > 0,
            age: 0,
            asked: false,
        });
    }

    /// Looks at the result of a call that succeeded. If the call gave the same before, the result
    /// becomes a note, which saves room and tells the model that there is nothing new. Returns
    /// whether it was the same.
    pub fn check_result(&mut self, name: &str, input: &Value, text: &mut String) -> bool {
        if name == "update_tasks" {
            self.update_tasks(input);
        }
        if name == "read_file" {
            self.add_file(input);
            if let (Some(alone), Some(file)) = (&mut self.alone, self.files.last()) {
                alone.insert(file.clone());
            }
        }
        if name == "agent" {
            self.alone = None;
        }
        // The other tools change something, or tell only what is new.
        if !matches!(
            name,
            "read_file" | "glob" | "grep" | "shell" | "web_fetch" | "web_search"
        ) {
            return false;
        }
        let call = hash(&(name, input.to_string()));
        let result = hash(text);
        if self.results.insert(call, result) != Some(result) {
            return false;
        }
        if text.len() > SHORT_BYTES {
            *text = SAME_RESULT.into();
        }
        true
    }

    /// Follows a reply with calls. `all_same` says that none of them brought anything new.
    pub fn after_calls(&mut self, all_same: bool) -> Course {
        self.nudges = 0;
        self.steps += 1;
        self.repeated = if all_same { self.repeated + 1 } else { 0 };
        if self.repeated >= MAX_REPEATS {
            return Course::Stuck;
        }
        if self.repeated >= REPEATS_BEFORE_NOTE {
            return Course::Note(
                "You are repeating calls whose results you already have. Decide now with what you \
                 know: take a step that you have not taken yet, or give your answer."
                    .into(),
            );
        }
        if self.alone.is_some() && self.open >= TASKS_FOR_AGENTS {
            self.alone = None;
            return Course::Note(format!(
                "Your list has {} open tasks. If you are building something new, such as an app or a \
                 game, split it into parts in different files, even if it would fit into one file. \
                 Settle how the parts fit together, and give them to agents of the kind work, all \
                 in one reply. Do the same with other tasks that can be done apart from each other. \
                 Go on yourself only with small changes, or with steps that each need the one \
                 before.",
                self.open
            ));
        }
        let read = self.alone.as_ref().map_or(0, HashSet::len);
        if read >= FILES_FOR_AGENTS {
            self.alone = None;
            return Course::Note(format!(
                "You have read {read} files by yourself. If much is still to be read or done, split \
                 the rest into parts now, and give each part to an agent, all in one reply. If you \
                 know enough, go on yourself."
            ));
        }
        if let Some(tasks) = self.tasks.as_mut().filter(|tasks| tasks.is_open) {
            tasks.age += 1;
            if tasks.age.is_multiple_of(TASKS_ARE_STALE) {
                return Course::Note(format!(
                    "Your task list has not changed for a while. Update it if it is out of date, \
                     and go on with the next open task:\n{}",
                    tasks.list
                ));
            }
            return Course::Fine;
        }
        if self.steps.is_multiple_of(STEPS_BETWEEN_REMINDERS) && !self.requests.is_empty() {
            let short = |text: &String| match text.char_indices().nth(MAX_REQUEST_CHARS) {
                Some((end, _)) => format!("{} [...]", &text[..end]),
                None => text.clone(),
            };
            let requests: Vec<String> = self.requests.iter().map(short).collect();
            return Course::Note(format!(
                "You have taken {} steps. The request was:\n{}\nLook at it as a whole. If it needs \
                 parts that do not exist yet, write a simple version of them next, before you \
                 improve, tune or examine anything else. If several parts are left, list them with \
                 update_tasks. If you know enough to answer, answer now.",
                self.steps,
                requests.join("\n")
            ));
        }
        Course::Fine
    }

    /// What to tell a model that stopped without a call although it does not seem to be done.
    pub fn nudge(&mut self, text: &str, cut_off: bool) -> Option<String> {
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
        } else if announces(text) {
            "You said what you would do next, but did not do it. Do it now by calling the tool. If \
             you are done, give your final answer instead."
        } else {
            let tasks = self.tasks.as_mut()?;
            // The model may be waiting for the person.
            if !tasks.is_open || tasks.asked || tasks.age == 0 || text.ends_with('?') {
                return None;
            }
            tasks.asked = true;
            self.nudges += 1;
            return Some(format!(
                "You stopped, but your task list still has open tasks:\n{}\nGo on with the next \
                 one. If they are done, or you cannot go on without the person, update the list \
                 and say so.",
                tasks.list
            ));
        };
        self.nudges += 1;
        Some(note.into())
    }
}

fn hash(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Whether an answer ends by saying what comes next, such as "Now let me read the parser:".
fn announces(text: &str) -> bool {
    const STARTS: [&str; 7] = [
        "let me ",
        "let's ",
        "i'll ",
        "i will ",
        "i'm going to ",
        "i am going to ",
        "i need to ",
    ];
    const LEAD_INS: [&str; 7] = ["now", "next", "first", "then", "so", "ok", "okay"];
    /// These offer something, or leave the next step to the person.
    const OFFERS: [&str; 8] = [
        "let me know",
        " if you",
        " when you",
        " once you",
        " after you",
        " until you",
        " wait ",
        " you to ",
    ];

    let line = text.lines().rev().find(|line| !line.trim().is_empty());
    let line = line.unwrap_or_default().trim().to_lowercase();
    let line = line.replace('’', "'");
    let ends = [". ", "! ", "? "].iter().filter_map(|end| line.rfind(end));
    let mut last = line[ends.max().map_or(0, |end| end + 2)..].trim();
    if last.ends_with('?') || OFFERS.iter().any(|offer| last.contains(offer)) {
        return false;
    }
    while let Some((word, rest)) = last.split_once(' ') {
        if !LEAD_INS.contains(&word.trim_end_matches(',')) {
            break;
        }
        last = rest;
    }
    STARTS.iter().any(|start| last.starts_with(start))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn an_announced_step_is_told_from_an_answer() {
        for text in [
            "Let me look at the parser:",
            "The gate is fine. Now let me check the sandbox.",
            "I found two files.\n\nNext, I’ll read `turn.rs`.",
            "OK, I need to see the tests first.",
        ] {
            assert!(announces(text), "{text}");
        }
        for text in [
            "The bug is in `turn.rs`:12.",
            "Fixed. Let me know what you think.",
            "I'll wait for your answer.",
            "I will change it if you agree.",
            "Should I go on? Let me ask: do you want both?",
            "Let me explain. The parser reads one line at a time.",
            "These files changed:\n- a.rs\n- b.rs",
            "",
        ] {
            assert!(!announces(text), "{text}");
        }
    }

    #[test]
    fn a_result_that_came_before_is_replaced() {
        let mut steer = Steer::default();
        let input = json!({"path": "a.rs"});
        let long = "x".repeat(1000);
        let mut check = |text: &str| {
            let mut text = text.to_owned();
            (
                steer.check_result("read_file", &input, &mut text),
                text.len(),
            )
        };
        assert_eq!(check(&long), (false, 1000));
        assert_eq!(check(&long), (true, SAME_RESULT.len()));
        assert_eq!(check("changed"), (false, 7));
        assert_eq!(check("changed"), (true, 7));
        assert_eq!(check(&long), (false, 1000));
        steer.forget_results();
        let mut text = long.clone();
        assert!(!steer.check_result("read_file", &input, &mut text));
        // Asking a background command again is not a repetition.
        for _ in 0..2 {
            assert!(!steer.check_result("background_output", &input, &mut text));
        }
    }

    #[test]
    fn repetition_leads_to_a_note_and_then_to_an_end() {
        let mut steer = Steer::default();
        assert_eq!(steer.after_calls(true), Course::Fine);
        assert!(matches!(steer.after_calls(true), Course::Note(_)));
        assert_eq!(steer.after_calls(false), Course::Fine);
        let last = (0..MAX_REPEATS).map(|_| steer.after_calls(true)).last();
        assert_eq!(last, Some(Course::Stuck));
    }

    #[test]
    fn a_long_turn_is_reminded_of_the_request() {
        let mut steer = Steer::default();
        steer.asked("Finish the game");
        steer.asked("Be quick");
        steer.asked("Add sound");
        for _ in 1..STEPS_BETWEEN_REMINDERS {
            assert_eq!(steer.after_calls(false), Course::Fine);
        }
        let Course::Note(note) = steer.after_calls(false) else {
            panic!("no reminder");
        };
        assert!(note.contains("Finish the game\nAdd sound\n"), "{note}");
        assert_eq!(steer.after_calls(false), Course::Fine);
        // A task list has its own reminder.
        steer.update_tasks(&json!({"tasks": [{"title": "Sound", "status": "pending"}]}));
        steer.steps = STEPS_BETWEEN_REMINDERS - 1;
        assert_eq!(steer.after_calls(false), Course::Fine);
        steer.start_turn(false);
        assert!(steer.requests.is_empty());
        steer.asked(&"x".repeat(MAX_REQUEST_CHARS + 1));
        assert_eq!(steer.first_request(), None);
        steer.update_tasks(&json!({"tasks": []}));
        steer.steps = STEPS_BETWEEN_REMINDERS - 1;
        assert!(matches!(steer.after_calls(false), Course::Note(note) if note.contains("x [...]")));
    }

    #[test]
    fn a_model_that_reads_everything_itself_is_reminded_of_its_agents() {
        let mut steer = Steer::default();
        let read = |steer: &mut Steer, count: usize| {
            for file in 0..count {
                let input = json!({"path": format!("{file}.rs")});
                steer.check_result("read_file", &input, &mut file.to_string());
            }
            steer.after_calls(false)
        };
        steer.start_turn(true);
        assert_eq!(read(&mut steer, FILES_FOR_AGENTS - 1), Course::Fine);
        assert!(matches!(
            read(&mut steer, FILES_FOR_AGENTS),
            Course::Note(_)
        ));
        assert_eq!(read(&mut steer, FILES_FOR_AGENTS), Course::Fine);
        // Not if it uses them, and not if it has none.
        steer.start_turn(true);
        steer.check_result("agent", &json!({}), &mut String::new());
        assert_eq!(read(&mut steer, FILES_FOR_AGENTS), Course::Fine);
        let task = json!({"title": "x", "status": "pending"});
        let tasks = json!({"tasks": vec![task; TASKS_FOR_AGENTS]});
        steer.start_turn(true);
        steer.update_tasks(&tasks);
        assert!(matches!(steer.after_calls(false), Course::Note(note) if note.contains("agent")));
        assert_eq!(steer.after_calls(false), Course::Fine);
        steer.start_turn(false);
        assert_eq!(read(&mut steer, FILES_FOR_AGENTS), Course::Fine);
    }

    #[test]
    fn open_tasks_are_brought_up() {
        let mut steer = Steer::default();
        let list = |status| json!({"tasks": [{"title": "Fix it", "status": status}]});
        steer.update_tasks(&list("in_progress"));
        // The list alone does not mean that the work began.
        assert_eq!(steer.nudge("Here is my plan.", false), None);
        for _ in 1..TASKS_ARE_STALE {
            assert_eq!(steer.after_calls(false), Course::Fine);
        }
        assert!(matches!(steer.after_calls(false), Course::Note(note) if note.contains("Fix it")));
        assert_eq!(steer.nudge("Which one do you want?", false), None);
        assert!(steer.nudge("Halfway there.", false).is_some());
        assert_eq!(steer.nudge("Halfway there.", false), None);
        steer.update_tasks(&list("done"));
        steer.after_calls(false);
        assert_eq!(steer.nudge("All done.", false), None);
        assert_eq!(steer.state(), "");
    }
}
