//! Keeps the model on course: notices when it repeats itself, or stops before it is done. Large
//! models rarely need this, but small ones that run locally do.

mod request;
mod shown;

use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
};

use pony_protocol::model::Message;
use serde_json::Value;

pub use shown::App;

use request::Request;
use shown::Shown;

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
/// Less work than this is a small change, which the model has in view anyway.
const FEW_STEPS: u32 = 3;
/// A result that is shorter than this is not worth replacing.
const SHORT_BYTES: usize = 300;

/// After how many edits of the same file that failed in a row the model is told to do it differently.
const MAX_FAILED_EDITS: u32 = 3;

/// How many of the files that the model read are named after a summary.
const MAX_FILES: usize = 80;

const SAME_RESULT: &str = "[The result is exactly the same as when you made this call before. It is \
                           still in the conversation above, so use that one and go on.]";

/// What a model hears that changes something for a request with several points without a list.
const NOT_LISTED: &str = "The request seems to have several points. Before you go on, put each of them \
                          into your list with update_tasks, also small ones and conditions, as the \
                          person said it. A point is done once you have seen it work, not when its \
                          code is written.";

/// The tool for the findings of a review. The prompt of `/review` names it.
pub const REPORT: &str = "report_findings";

const NOT_REPORTED: &str = "You have not called report_findings yet. Call it now with everything \
                            that you found, so that the person gets it as a list, or with an empty \
                            list if there is nothing. Then answer in a sentence or two.";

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
    /// How many replies with calls there were for this request.
    steps: u32,
    request: Request,
    /// Whether agents changed something for this request.
    delegated: bool,
    /// Whether files changed since somebody looked at the result as a whole.
    changed: bool,
    /// Whether the model wrote a task list since the last message of the person.
    listed: bool,
    /// Whether the model keeps a task list for the whole request.
    pub can_list: bool,
    tasks: Option<Tasks>,
    /// The files that it read in this turn. `None` if it has no agents, or knows about them.
    alone: Option<HashSet<String>>,
    /// How many tasks are open.
    open: usize,
    shown: Shown,
    /// Whether the model has the tool for the findings of a review.
    pub can_report: bool,
    /// Whether the user asked for a review whose findings the model has not reported yet.
    owes_findings: bool,
    /// Whether the last open task of a list was finished, and nobody looked at the result yet.
    round_done: bool,
    /// The files that the model read, the latest last.
    files: Vec<String>,
    /// The file whose edits fail, and how many did in a row.
    failed_edits: Option<(String, u32)>,
}

struct Tasks {
    list: String,
    is_open: bool,
    /// How many replies came since the last update.
    age: u32,
    /// Whether the model stopped with open tasks in this turn and was asked about them.
    asked: bool,
    /// Whether it is from an earlier request, and the model did not take it up again. Then nothing
    /// pushes the model to work on it.
    is_old: bool,
}

impl Tasks {
    fn is_current(&self) -> bool {
        self.is_open && !self.is_old
    }

    /// What is left to do. The model does not need to hear again what is done.
    fn left(&self) -> String {
        let lines = self.list.split_inclusive('\n');
        lines.filter(|line| !is_done(line)).collect()
    }
}

/// Whether a line of a task list is about a task that is done.
fn is_done(line: &str) -> bool {
    line.starts_with("- [done]") || line.starts_with("- [completed]")
}

impl Steer {
    /// Takes up the task list of a saved conversation.
    pub fn resume(messages: &[Message]) -> Self {
        let mut steer = Self::default();
        for call in messages.iter().flat_map(Message::tool_uses) {
            match call.name {
                "read_file" => steer.add_file(call.input),
                // What the project makes is still known.
                "open_app" => steer.shown.follow(call.name, call.input),
                _ => {}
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
        (self.repeated, self.nudges) = (0, 0);
        self.failed_edits = None;
        self.request.end_turn();
        if let Some(tasks) = &mut self.tasks {
            (tasks.age, tasks.asked) = (0, false);
        }
    }

    /// Agents are no longer there in the middle of a turn.
    pub fn works_alone(&mut self) {
        self.alone = None;
    }

    /// Remembers what the user wrote. Returns whether it begins a new request.
    pub fn asked(&mut self, text: &str) -> bool {
        let text = text.trim();
        if text.is_empty() {
            return false;
        }
        let is_new = self.request.add(text);
        if is_new {
            (self.steps, self.changed, self.delegated) = (0, false, false);
            (self.open, self.round_done) = (0, false);
            if let Some(tasks) = &mut self.tasks {
                tasks.is_old = true;
            }
            self.shown.start();
        }
        self.listed = false;
        // More about the same request does not end the review.
        self.owes_findings &= !is_new;
        self.owes_findings |= text.contains(REPORT);
        is_new
    }

    /// What to tell the model at the beginning of a request about tasks from the one before.
    pub fn old_tasks(&self) -> Option<String> {
        let tasks = self.tasks.as_ref();
        let tasks = tasks.filter(|tasks| tasks.is_open && tasks.is_old)?;
        Some(format!(
            "Your task list from the earlier request still has open tasks:\n{}\nDo what the person \
             asks for now. Go on with these tasks only if the person wants that, now or by an \
             earlier word that still holds, such as to keep going. Then write the list again with \
             update_tasks. Otherwise leave them.",
            tasks.left()
        ))
    }

    /// What the person wrote before this request.
    pub fn before(&self) -> String {
        self.request.before()
    }

    pub fn has_steps(&self) -> bool {
        self.steps > 0
    }

    pub fn has_changed(&self) -> bool {
        self.changed
    }

    /// Whether the last open task of a list was finished since the last time that this was asked.
    pub fn take_round_done(&mut self) -> bool {
        std::mem::take(&mut self.round_done)
    }

    /// What the user wrote for this request before their last message.
    pub fn earlier_messages(&self) -> &[String] {
        self.request.earlier()
    }

    pub fn request_text(&self) -> String {
        self.request.text()
    }

    pub fn is_small(&self) -> bool {
        self.steps < FEW_STEPS && !self.delegated
    }

    /// Whether files changed since the last time that this was asked.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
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
            let whose = match tasks.is_old {
                true => " from an earlier request, which is not what to do now",
                false => "",
            };
            text.push_str(&format!("\nYour task list{whose}:\n{}", tasks.list));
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
        let was_open = self.tasks.as_ref().is_some_and(Tasks::is_current);
        self.round_done = was_open && open == 0;
        self.tasks = Some(Tasks {
            list,
            is_open: open > 0,
            age: 0,
            asked: false,
            is_old: false,
        });
    }

    /// Notes what a call that succeeded did.
    pub fn follow(&mut self, name: &str, input: &Value) {
        self.shown.follow(name, input);
        match name {
            "edit_file" | "write_file" => self.changed = true,
            // Without a kind, an agent only looks.
            "agent" if input["kind"].as_str().is_some_and(|kind| kind != "explore") => {
                (self.changed, self.delegated) = (true, true);
            }
            REPORT => self.owes_findings = false,
            _ => {}
        }
    }

    /// Counts the edits of one file that fail. Reading in between does not start the count again.
    fn follow_edit(&mut self, input: &Value, failed: bool) {
        let path = input["path"]
            .as_str()
            .unwrap_or_default()
            .replace('\\', "/");
        let before = self.failed_edits.take().filter(|(known, _)| *known == path);
        if failed {
            self.failed_edits = Some((path, before.map_or(1, |(_, count)| count + 1)));
        }
    }

    /// Looks at the result of a call that ran or failed. If the call gave the same before, the result
    /// becomes a note, which saves room and tells the model that there is nothing new. Returns
    /// whether it was the same.
    pub fn check_result(
        &mut self,
        name: &str,
        input: &Value,
        text: &mut String,
        failed: bool,
    ) -> bool {
        if name == "edit_file" {
            self.follow_edit(input, failed);
        }
        if name == "update_tasks" {
            self.update_tasks(input);
            self.listed = true;
        }
        // The shell tool says so itself.
        self.changed |= name == "shell" && text.contains("[The command changed ");
        if name == "read_file" {
            self.add_file(input);
            if let (Some(alone), Some(file)) = (&mut self.alone, self.files.last()) {
                alone.insert(file.clone());
            }
        }
        if name == "agent" {
            self.alone = None;
        }
        // The other tools change something, or tell only what is new. But a call that fails in the
        // same way again brings nothing, whatever the tool.
        let only_looks = matches!(
            name,
            "read_file" | "glob" | "grep" | "shell" | "web_fetch" | "web_search"
        );
        if !only_looks && !failed {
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
        if let Some((path, _)) =
            (self.failed_edits.as_ref()).filter(|(_, count)| *count >= MAX_FAILED_EDITS)
        {
            let note = format!(
                "{MAX_FAILED_EDITS} edits of {path} failed in a row. Do not guess again. Read the \
                 lines that you want to change once more, and copy a few of them exactly as \
                 old_text. If the file is short, write all of it with write_file instead."
            );
            self.failed_edits = None;
            return Course::Note(note);
        }
        if self.can_list && self.changed && !self.listed && self.request.has_several_points() {
            // Once is enough.
            self.listed = true;
            return Course::Note(NOT_LISTED.into());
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
        if let Some(tasks) = self.tasks.as_mut().filter(|tasks| tasks.is_current()) {
            tasks.age += 1;
            if tasks.age.is_multiple_of(TASKS_ARE_STALE) {
                return Course::Note(format!(
                    "Your task list has not changed for a while. Update it if it is out of date, \
                     and go on with the next open task:\n{}",
                    tasks.left()
                ));
            }
        }
        if self.steps.is_multiple_of(STEPS_BETWEEN_REMINDERS) && !self.request.is_empty() {
            let left = match self.tasks.as_ref().filter(|tasks| tasks.is_current()) {
                Some(tasks) => format!("\nThese tasks are open in your list:\n{}", tasks.left()),
                None => String::new(),
            };
            return Course::Note(format!(
                "You have taken {} steps. The request was:\n{}\n{}{left}\nLook at it as a whole. If \
                 it needs parts that do not exist yet, write a simple version of them next, before \
                 you improve, tune or examine anything else. If several parts are left that are not \
                 in your list, add them with update_tasks. If all of it is done and you have seen \
                 it work, answer now.",
                self.steps,
                self.request.text(),
                self.request.before()
            ));
        }
        Course::Fine
    }

    /// What to tell a model that stopped without a call although it does not seem to be done.
    /// `app` is what the model could open.
    pub fn nudge(&mut self, text: &str, cut_off: bool, app: App) -> Option<String> {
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
            // The model may be waiting for the person.
            if text.ends_with('?') {
                return None;
            }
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
                steer.check_result("read_file", &input, &mut text, false),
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
        assert!(!steer.check_result("read_file", &input, &mut text, false));
        // Asking a background command again is not a repetition.
        for _ in 0..2 {
            assert!(!steer.check_result("background_output", &input, &mut text, false));
        }
    }

    #[test]
    fn a_call_that_fails_in_the_same_way_is_a_repetition() {
        let mut steer = Steer::default();
        let mut check = |old: &str, failed: bool| {
            let input = json!({"path": "a.rs", "old_text": old});
            steer.check_result("edit_file", &input, &mut "not found".into(), failed)
        };
        assert!(!check("x", true));
        assert!(check("x", true));
        assert!(!check("y", true));
        // An edit that works can be made again.
        assert!(!check("z", false));
        assert!(!check("z", false));
    }

    #[test]
    fn edits_that_keep_failing_lead_to_a_note() {
        let mut steer = Steer::default();
        let edit = |steer: &mut Steer, number: u32, failed: bool| {
            let input = json!({"path": "src\\a.rs", "old_text": number.to_string()});
            steer.check_result("edit_file", &input, &mut "not found".into(), failed);
            // It reads in between.
            let read = json!({"path": "src/a.rs", "offset": number});
            steer.check_result("read_file", &read, &mut number.to_string(), false);
            steer.after_calls(false)
        };
        assert_eq!(edit(&mut steer, 1, true), Course::Fine);
        assert_eq!(edit(&mut steer, 2, true), Course::Fine);
        let course = edit(&mut steer, 3, true);
        assert!(matches!(course, Course::Note(note) if note.contains("edits of src/a.rs failed")));
        assert_eq!(edit(&mut steer, 4, true), Course::Fine);
        assert_eq!(edit(&mut steer, 5, false), Course::Fine);
        assert_eq!(edit(&mut steer, 6, true), Course::Fine);
        assert_eq!(edit(&mut steer, 7, true), Course::Fine);
    }

    #[test]
    fn a_reminder_leaves_out_what_is_done() {
        let mut steer = Steer::default();
        steer.update_tasks(&json!({"tasks": [
            {"title": "Old", "status": "done"},
            {"title": "New", "status": "pending"},
        ]}));
        let last = (0..TASKS_ARE_STALE)
            .map(|_| steer.after_calls(false))
            .last();
        let Some(Course::Note(note)) = last else {
            panic!("no reminder");
        };
        assert!(note.contains("New") && !note.contains("Old"), "{note}");
        // A summary has to say what is done.
        assert!(steer.state().contains("Old"));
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
        assert!(
            note.contains("Finish the game\nBe quick\nAdd sound\n"),
            "{note}"
        );
        assert_eq!(steer.after_calls(false), Course::Fine);
        // Open tasks come with it.
        steer.update_tasks(&json!({"tasks": [{"title": "Sound", "status": "pending"}]}));
        steer.steps = STEPS_BETWEEN_REMINDERS - 1;
        let Course::Note(note) = steer.after_calls(false) else {
            panic!("no reminder");
        };
        assert!(
            note.contains("Add sound") && note.contains("- [pending] Sound"),
            "{note}"
        );
    }

    #[test]
    fn a_model_that_reads_everything_itself_is_reminded_of_its_agents() {
        let mut steer = Steer::default();
        let read = |steer: &mut Steer, count: usize| {
            for file in 0..count {
                let input = json!({"path": format!("{file}.rs")});
                steer.check_result("read_file", &input, &mut file.to_string(), false);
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
        steer.check_result("agent", &json!({}), &mut String::new(), false);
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
        assert_eq!(steer.nudge("Here is my plan.", false, App::None), None);
        for _ in 1..TASKS_ARE_STALE {
            assert_eq!(steer.after_calls(false), Course::Fine);
        }
        assert!(matches!(steer.after_calls(false), Course::Note(note) if note.contains("Fix it")));
        assert_eq!(
            steer.nudge("Which one do you want?", false, App::None),
            None
        );
        assert!(steer.nudge("Halfway there.", false, App::None).is_some());
        assert_eq!(steer.nudge("Halfway there.", false, App::None), None);
        steer.update_tasks(&list("done"));
        steer.after_calls(false);
        assert_eq!(steer.nudge("All done.", false, App::None), None);
        assert_eq!(steer.state(), "");
    }

    #[test]
    fn tasks_of_an_earlier_request_do_not_interrupt() {
        let mut steer = Steer::default();
        let list = |status| json!({"tasks": [{"title": "Add sound", "status": status}]});
        steer.asked("Improve the game");
        assert_eq!(steer.old_tasks(), None);
        steer.update_tasks(&list("pending"));
        steer.after_calls(false);
        steer.start_turn(false);
        assert!(steer.asked("Run the game for me"));
        assert!(steer.old_tasks().unwrap().contains("Add sound"));
        for _ in 1..STEPS_BETWEEN_REMINDERS {
            assert_eq!(steer.after_calls(false), Course::Fine);
        }
        let Course::Note(note) = steer.after_calls(false) else {
            panic!("no reminder");
        };
        assert!(!note.contains("Add sound") && note.contains("- Improve the game"));
        assert_eq!(steer.nudge("It is open.", false, App::None), None);
        assert!(steer.state().contains("from an earlier request"));
        // The model takes it up again.
        steer.update_tasks(&list("in_progress"));
        steer.after_calls(false);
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

    #[test]
    fn a_request_with_several_points_needs_a_list() {
        let mut steer = Steer {
            can_list: true,
            ..Steer::default()
        };
        let list = json!({"tasks": [{"title": "All", "status": "done"}]});
        let edit = |steer: &mut Steer| {
            steer.follow("edit_file", &json!({"path": "a.rs"}));
            steer.after_calls(false)
        };
        let is_note = |course| matches!(course, Course::Note(note) if note == NOT_LISTED);
        steer.asked("Fix the typo");
        assert_eq!(edit(&mut steer), Course::Fine);
        steer.check_result("update_tasks", &list, &mut String::new(), false);
        // The list of the request before does not count.
        steer.start_turn(true);
        steer.asked(&"Another point. ".repeat(20));
        assert_eq!(steer.after_calls(false), Course::Fine);
        assert!(is_note(edit(&mut steer)));
        assert_eq!(edit(&mut steer), Course::Fine);
        steer.asked("One more thing");
        steer.check_result("update_tasks", &list, &mut String::new(), false);
        assert_eq!(edit(&mut steer), Course::Fine);
        steer.asked("And another one");
        assert!(is_note(edit(&mut steer)));
    }
}
