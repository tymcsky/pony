//! The finish check: before a turn ends that changed files, the model looks at the request and at what
//! was done with fresh eyes. In the conversation itself it tends to believe what it said before.
//!
//! It gets what changed in the files as a patch. The calls alone show pieces that were often changed again
//! later, and in long work they are cut so short that nobody could find a mistake in them.

mod patch;

use std::time::Duration;

use pony_protocol::{
    Effort, Event, ItemKind, NoticeLevel, TurnStatus,
    model::{Block, Message},
    replace_github,
};
use pony_tools::clip;
use tokio_util::sync::CancellationToken;

use super::{Shared, asker::Question, question::asks_person, transcript::whole, turn::Worker};
use crate::prompt;
use patch::Patch;

const MAX_THINKING: u64 = 2_048;
/// The turn ends without the check if there is no answer after this time.
const TIME_LIMIT: Duration = Duration::from_secs(240);
/// The advisor has less, so that the model of the session can still answer.
const ADVISOR_TIME_LIMIT: Duration = Duration::from_secs(120);
/// How often it looks in one request. After the last time, the answer has to say what is open.
const MAX_LOOKS: u32 = 2;
/// How often it looks in one request because the model finished a task list.
const MAX_LOOKS_IN_BETWEEN: u32 = 4;
/// How often the model goes on for a person who wants it to work until they stop it. The person may
/// have forgotten it by then, and every round can cost money.
const MAX_ROUNDS: u32 = 50;
/// How much of the work it reads if the model's limit is not known, and at most.
const WORK_BYTES: usize = 60_000;
const MIN_WORK_BYTES: usize = 6_000;
/// How many of the person's messages it reads beside the first one, and at most how much of each.
const MESSAGES: usize = 12;
const MESSAGE_BYTES: usize = 2_000;
const MIN_MESSAGE_BYTES: usize = 200;
const MAX_POINTS: usize = 8;
const POINT_BYTES: usize = 400;

/// What is known about the request that the model works on.
#[derive(Default)]
pub struct Looks {
    /// The message with which the work begins.
    from: usize,
    /// The turn in which it began. The files are compared with how they were before that.
    turn_id: String,
    count: u32,
    /// Whether something was open the last time.
    is_open: bool,
    /// How often it looked because a task list was finished.
    in_between: u32,
    /// Whether the person wants the model to go on until they stop it.
    goes_on: bool,
    /// Whether the last turn ended early. Then nobody looked yet at what the person wrote for it.
    cut_short: bool,
    /// Whether the model was told to go on, and what it did since then was not looked at.
    was_sent_on: bool,
    /// How often it was, since the person wrote something.
    rounds: u32,
    /// What was open the last time that it looked at this request.
    open: Option<Vec<String>>,
    /// The same when the work on the request before ended.
    left: Vec<String>,
}

impl Looks {
    /// Begins a new request, whose work starts at this message.
    pub fn begin_request(&mut self, from: usize, turn_id: &str) {
        // What was cut short was not looked at, and the request may be to go on with it.
        let (from, turn_id) = match self.cut_short {
            true => (self.from, std::mem::take(&mut self.turn_id)),
            false => (from, turn_id.to_owned()),
        };
        *self = Looks {
            from,
            turn_id,
            goes_on: self.goes_on,
            cut_short: self.cut_short,
            left: (self.open.take()).unwrap_or_else(|| std::mem::take(&mut self.left)),
            ..Looks::default()
        };
    }

    pub fn begin_turn(&mut self) {
        self.was_sent_on = false;
    }

    /// The conversation begins with a summary now.
    pub fn summarized(&mut self) {
        self.from = 0;
    }
}

pub enum Finish {
    Done,
    /// The model has to go on with this note.
    Open(String),
    /// The user stopped the turn.
    Stopped,
}

impl Worker {
    /// Whether the result has to be looked at. `answer` is what the model wants to end with.
    pub fn wants_look(&mut self, answer: &str) -> bool {
        let is_possible = self.may_look()
            // It may be waiting for the person.
            && !answer.is_empty()
            && !asks_person(answer);
        if !is_possible {
            return false;
        }
        if self.looks.was_sent_on && !self.steer.has_changed() {
            // Asking again would only bring the same answer.
            self.looks.goes_on = false;
            let message = "You asked Pony to keep going, but it found nothing more to change. Write \
                           what it should do next.";
            self.shared.hub.notice(NoticeLevel::Info, message);
            return false;
        }
        if self.looks.count >= MAX_LOOKS {
            return false;
        }
        let is_due = !self.steer.is_small() && (self.steer.has_changed() || self.looks.is_open);
        // A question that was answered without any work does not start the work again.
        let may_go_on = (self.looks.goes_on || self.looks.cut_short) && self.steer.has_steps();
        if !is_due && !may_go_on {
            return false;
        }
        self.steer.take_changed();
        true
    }

    /// The same when the model has finished a task list, and could go on.
    pub fn wants_look_in_between(&mut self) -> bool {
        self.may_look()
            && self.looks.in_between < MAX_LOOKS_IN_BETWEEN
            && !self.steer.is_small()
            // The work of its agents is not done yet.
            && !self.agents().is_some_and(|agents| agents.any_active())
            && self.steer.take_changed()
    }

    fn may_look(&self) -> bool {
        self.config.finish_check && self.config.parent.is_none()
    }

    /// The turn is over.
    pub async fn end_work(&mut self, completed: bool) {
        // What was only a question in between did not change that.
        self.looks.cut_short = !completed || (self.looks.cut_short && !self.steer.has_steps());
        if self.config.parent.is_none() {
            self.config.context.leave_apps_open().await;
        }
    }

    pub async fn look_at_result(&mut self, in_between: bool, cancel: &CancellationToken) -> Finish {
        match in_between {
            true => self.looks.in_between += 1,
            false => self.looks.count += 1,
        }
        self.looks.is_open = false;
        self.looks.was_sent_on = false;
        let is_last = !in_between && self.looks.count == MAX_LOOKS;
        let message = "Comparing the result with your request".to_owned();
        self.shared.emit(Event::Activity { message });
        let answer = tokio::time::timeout(
            TIME_LIMIT,
            self.ask_what_is_open(is_last, in_between, cancel),
        );
        let found = match answer.await {
            Ok(Ok(Some(answer))) => read_answer(&answer),
            Ok(Ok(None)) => return Finish::Stopped,
            Ok(Err(why)) => Err(why),
            Err(_) => Err("it took too long".into()),
        };
        let Found { open, goes_on } = match found {
            Ok(found) => found,
            Err(why) => {
                let message =
                    format!("Pony could not compare the result with your request: {why}.");
                self.shared.hub.notice(NoticeLevel::Warning, message);
                return Finish::Done;
            }
        };
        self.looks.cut_short = false;
        // A small model may take words from the example, or make them up.
        let goes_on = goes_on.filter(|words| is_from_person(&self.shared, words));
        self.looks.goes_on = goes_on.is_some();
        self.looks.open = Some(open.clone());
        if !open.is_empty() {
            let message = format!(
                "Not done or not shown to work yet:\n- {}",
                open.join("\n- ")
            );
            self.shared.hub.notice(NoticeLevel::Info, message);
        }
        if !open.is_empty() && !(is_last && goes_on.is_some()) {
            self.looks.is_open = true;
            return Finish::Open(prompt::open_points(&open, is_last, in_between));
        }
        match goes_on {
            Some(words) => self.send_on(&words, &open).await,
            None => Finish::Done,
        }
    }

    /// Lets the model begin the next round of its work.
    async fn send_on(&mut self, words: &str, open: &[String]) -> Finish {
        if self.looks.rounds >= MAX_ROUNDS {
            let message = format!(
                "Pony went on {MAX_ROUNDS} times because you asked it to keep going. It waits for \
                 you now. Write something to let it go on."
            );
            self.shared.hub.notice(NoticeLevel::Warning, message);
            return Finish::Done;
        }
        self.looks.rounds += 1;
        (self.looks.count, self.looks.in_between) = (0, 0);
        self.looks.was_sent_on = true;
        let message = format!("Going on, because you wrote: {words}");
        self.shared.hub.notice(NoticeLevel::Info, message);
        self.config.context.leave_apps_open().await;
        Finish::Open(prompt::keep_going(words, open))
    }

    /// What changed in the files since the request. Empty if that is not known, because nobody kept a
    /// copy from before. The calls have to do then.
    async fn patch(&self) -> String {
        let Some(checkpoints) = &self.config.checkpoints else {
            return String::new();
        };
        let turn = self.history.find(&self.looks.turn_id);
        let before = turn.and_then(|turn| self.history.turns[turn].files.as_ref());
        let Some(before) = before else {
            return String::new();
        };
        let Ok(after) = checkpoints.save().await else {
            return String::new();
        };
        checkpoints.diff(before, &after).await.unwrap_or_default()
    }

    async fn ask_what_is_open(
        &self,
        is_last: bool,
        in_between: bool,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, String> {
        let limit = *self.shared.limit.lock().unwrap();
        // This takes about half of the room.
        let room = limit.map_or(WORK_BYTES, |tokens| {
            usize::try_from(tokens / 2 * 3).unwrap_or(usize::MAX)
        });
        let from = self.looks.from.min(self.messages.len());
        let room = room.clamp(MIN_WORK_BYTES, WORK_BYTES);
        let patch = self.patch().await;
        let patch = Patch::new(&patch);
        let changes = match patch.is_empty() {
            true => String::new(),
            false => format!(
                "What changed in the files since the request:\n<changes>\n{}\n</changes>\n\n",
                patch.fit(room / 2)
            ),
        };
        let room = room - changes.len().min(room / 2);
        let work = whole(&self.messages[from..], room, |path| patch.has(path));
        let text = format!(
            "What the person wrote in this session, the oldest first:\n<person>\n{}\n</person>\n\n\
             This is the request to check:\n<request>\n{}\n</request>\n\n\
             {}{changes}The work on it:\n<work>\n{work}\n</work>\n\n{}",
            said(&self.shared, room / 3),
            self.steer.request_text(),
            prompt::left_open(&self.looks.left),
            prompt::check_result(is_last, in_between)
        );
        self.ask_reader(&[Message::user(vec![Block::Text { text }])], cancel)
            .await
    }

    /// Asks the advisor, or the model of the session if there is none or it cannot answer. A server
    /// far away may be out of reach, and its key may have run out of money.
    async fn ask_reader(
        &self,
        messages: &[Message],
        cancel: &CancellationToken,
    ) -> Result<Option<String>, String> {
        let (own, effort) = self.shared.model();
        if let Some(advisor) = self.config.advisor.as_ref().filter(|name| **name != own) {
            let answer = tokio::time::timeout(
                ADVISOR_TIME_LIMIT,
                self.ask_model(advisor, effort, messages, cancel),
            );
            let why = match answer.await {
                Ok(Ok(answer)) => return Ok(answer),
                Ok(Err(why)) => why,
                Err(_) => "it took too long".into(),
            };
            let message = format!("{advisor} could not check the work, so {own} does it: {why}");
            self.shared.hub.notice(NoticeLevel::Warning, message);
        }
        self.ask_model(&own, effort, messages, cancel).await
    }

    async fn ask_model(
        &self,
        model: &str,
        effort: Effort,
        messages: &[Message],
        cancel: &CancellationToken,
    ) -> Result<Option<String>, String> {
        let question = Question {
            // It takes the place in front of the server that the thread has.
            name: &self.session_id,
            model,
            effort,
            system: prompt::FINISH,
            tools: &[],
            messages,
            max_thinking: MAX_THINKING,
            last_thought: prompt::ANSWER_FINISH,
            gives_way: false,
            // The work goes on with the model of the session.
            comes_back: model == self.shared.model().0,
            fixed_word: false,
        };
        let asked = self
            .asker
            .ask(&self.shared, question, |_| {}, || {}, cancel);
        Ok(asked.await?.map(|reply| reply.message.text()))
    }
}

/// What the person wrote, and where they stopped the agent: the first message and the last ones.
fn said(shared: &Shared, max_bytes: usize) -> String {
    const STOPPED: &str = "[Here the person pressed stop.]";
    let bytes = (max_bytes / (MESSAGES + 1)).clamp(MIN_MESSAGE_BYTES, MESSAGE_BYTES);
    let mut all = Vec::new();
    shared.hub.for_each(|event| match event {
        Event::ItemCompleted { item } => {
            if let ItemKind::UserMessage { text, .. } = &item.kind {
                // Pony writes such messages for the person, but not what is in there.
                let text = replace_github(text, |_| "[text from GitHub]".into());
                all.push(clip(&text, bytes));
            }
        }
        Event::TurnCompleted {
            status: TurnStatus::Interrupted,
            ..
        } => {
            if let Some(last) = all.last_mut().filter(|last| !last.ends_with(STOPPED)) {
                last.push_str(&format!("\n{STOPPED}"));
            }
        }
        _ => {}
    });
    if all.len() > MESSAGES + 1 {
        all.drain(1..all.len() - MESSAGES);
    }
    all.join("\n\n")
}

/// Whether the person wrote these words.
fn is_from_person(shared: &Shared, words: &str) -> bool {
    let mut found = false;
    shared.hub.for_each(|event| {
        if let Event::ItemCompleted { item } = event
            && let ItemKind::UserMessage { text, .. } = &item.kind
        {
            found |= has_words(&replace_github(text, |_| String::new()), words);
        }
    });
    found
}

/// Whether a text has these words in a row. Signs and capital letters do not matter, and something
/// may be left out where the words have dots.
fn has_words(text: &str, words: &str) -> bool {
    let plain = |text: &str| {
        let words = text.split(|c: char| !c.is_alphanumeric());
        let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
        format!(" {} ", words.join(" ").to_lowercase())
    };
    let text = plain(text);
    let words = words.replace('…', "...");
    let parts: Vec<_> = words.split("...").map(plain).collect();
    let mut parts = parts
        .iter()
        .filter(|part| !part.trim().is_empty())
        .peekable();
    parts.peek().is_some() && parts.all(|part| text.contains(part.as_str()))
}

/// What the check found.
#[derive(Debug, Default)]
struct Found {
    open: Vec<String>,
    /// The words with which the person told the model to go on until they stop it.
    goes_on: Option<String>,
}

/// Takes the open points out of an answer. Small models put marks around the lines.
fn read_answer(answer: &str) -> Result<Found, String> {
    // Some servers leave the thoughts in the text.
    let answer = answer.rsplit("</think>").next().unwrap_or_default();
    let (mut open, mut fine, mut goes_on) = (Vec::new(), 0, None);
    for line in answer.lines() {
        let line = line.trim_start_matches(|c: char| !c.is_alphabetic());
        let Some((mark, point)) = line.split_once(':') else {
            continue;
        };
        let point = point.trim_matches([' ', '*', '`']);
        match mark.trim_matches([' ', '*', '`']) {
            "OK" => fine += 1,
            "OPEN" if !point.is_empty() => {
                let point = point.replacen(" | ", ": ", 1);
                open.push(clip(&point, POINT_BYTES).replace('\n', " "));
            }
            "GOES ON" => {
                let words = point.trim_matches(['"', '“', '”', '<', '>', '.', ' ']);
                let is_none = matches!(words.to_lowercase().as_str(), "" | "none" | "no");
                goes_on = (!is_none).then(|| clip(words, POINT_BYTES).replace('\n', " "));
            }
            _ => {}
        }
    }
    if open.is_empty() && fine == 0 && goes_on.is_none() {
        return Err("the model gave no clear answer".into());
    }
    open.truncate(MAX_POINTS);
    Ok(Found { open, goes_on })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_points_are_read_in_the_forms_that_models_write() {
        let answer = "Here is the list:\n\n- **OK:** Save button | it was clicked\n\
                      2. OPEN: Undo | nobody pressed it\n**OPEN**: Print: colours | no code\nOPEN:";
        assert_eq!(
            read_answer(answer).unwrap().open,
            ["Undo: nobody pressed it", "Print: colours: no code"]
        );
        assert!(
            read_answer("OPEN: x</think>OK: all | seen")
                .unwrap()
                .open
                .is_empty()
        );
        assert!(read_answer("It all looks good to me.").is_err());
        assert!(read_answer("").is_err());
        let many = "OPEN: a | b\n".repeat(30);
        assert_eq!(read_answer(&many).unwrap().open.len(), MAX_POINTS);
    }

    #[test]
    fn the_wish_to_go_on_is_only_taken_from_the_person() {
        let goes_on = |answer: &str| read_answer(answer).unwrap().goes_on;
        let answer = "OK: a | b\n**GOES ON:** \"until I say stop\"";
        assert_eq!(goes_on(answer).as_deref(), Some("until I say stop"));
        assert_eq!(goes_on("OK: a | b\nGOES ON: none"), None);
        assert_eq!(goes_on("OK: a | b"), None);

        let text = "Improve it, and keep going\nuntil I say STOP.";
        assert!(has_words(text, "keep going until i say stop"));
        assert!(has_words(text, "Improve it … I say stop"));
        assert!(!has_words(text, "keep working until I say stop"));
        assert!(!has_words(text, "prove it"));
        assert!(!has_words(text, " ... "));
    }
}
