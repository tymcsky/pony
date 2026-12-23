//! The finish check: before a turn ends that changed files, the model looks at the request and at what
//! was done with fresh eyes. In the conversation itself it tends to believe what it said before.

use std::time::Duration;

use pony_protocol::{
    Event, NoticeLevel,
    model::{Block, Message},
};
use pony_tools::clip;
use tokio_util::sync::CancellationToken;

use super::{asker::Question, auto::said, transcript::whole, turn::Worker};
use crate::prompt;

const MAX_THINKING: u64 = 2_048;
/// The turn ends without the check if there is no answer after this time.
const TIME_LIMIT: Duration = Duration::from_secs(240);
/// How often it looks in one request. After the last time, the answer has to say what is open.
const MAX_LOOKS: u32 = 2;
/// How much of the work it reads if the model's limit is not known, and at most.
const WORK_BYTES: usize = 60_000;
const MIN_WORK_BYTES: usize = 6_000;
const MAX_POINTS: usize = 8;
const POINT_BYTES: usize = 400;

/// What is known about the request that the model works on.
#[derive(Default)]
pub struct Looks {
    /// The message with which the work begins.
    from: usize,
    count: u32,
    /// Whether something was open the last time.
    is_open: bool,
}

impl Looks {
    pub fn starting_at(from: usize) -> Self {
        Looks {
            from,
            ..Looks::default()
        }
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
        let is_possible = self.config.finish_check
            && self.config.parent.is_none()
            && self.looks.count < MAX_LOOKS
            && !self.steer.is_small()
            // It may be waiting for the person.
            && !answer.is_empty()
            && !answer.ends_with('?');
        is_possible && (self.steer.take_changed() || self.looks.is_open)
    }

    pub async fn look_at_result(&mut self, cancel: &CancellationToken) -> Finish {
        self.looks.count += 1;
        self.looks.is_open = false;
        let is_last = self.looks.count == MAX_LOOKS;
        let message = "Comparing the result with your request".to_owned();
        self.shared.emit(Event::Activity { message });
        let answer = tokio::time::timeout(TIME_LIMIT, self.ask_what_is_open(is_last, cancel));
        let points = match answer.await {
            Ok(Ok(Some(answer))) => open_points(&answer),
            Ok(Ok(None)) => return Finish::Stopped,
            Ok(Err(why)) => Err(why),
            Err(_) => Err("it took too long".into()),
        };
        let points = match points {
            Ok(points) if points.is_empty() => return Finish::Done,
            Ok(points) => points,
            Err(why) => {
                let message =
                    format!("Pony could not compare the result with your request: {why}.");
                self.shared.hub.notice(NoticeLevel::Warning, message);
                return Finish::Done;
            }
        };
        self.looks.is_open = true;
        let message = format!(
            "Not done or not shown to work yet:\n- {}",
            points.join("\n- ")
        );
        self.shared.hub.notice(NoticeLevel::Info, message);
        Finish::Open(prompt::open_points(&points, is_last))
    }

    async fn ask_what_is_open(
        &self,
        is_last: bool,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, String> {
        let limit = *self.shared.limit.lock().unwrap();
        // This takes about half of the room.
        let room = limit.map_or(WORK_BYTES, |tokens| {
            usize::try_from(tokens / 2 * 3).unwrap_or(usize::MAX)
        });
        let from = self.looks.from.min(self.messages.len());
        let work = whole(
            &self.messages[from..],
            room.clamp(MIN_WORK_BYTES, WORK_BYTES),
        );
        let text = format!(
            "What the person wrote in this session, the oldest first:\n<person>\n{}\n</person>\n\n\
             This is the request to check:\n<request>\n{}\n</request>\n\n\
             The work on it:\n<work>\n{work}\n</work>\n\n{}",
            said(&self.shared),
            self.steer.request_text(),
            prompt::check_result(is_last)
        );
        let (model, effort) = self.shared.model();
        let messages = [Message::user(vec![Block::Text { text }])];
        let question = Question {
            // It takes the place in front of the server that the thread has.
            name: &self.session_id,
            model: &model,
            effort,
            system: prompt::FINISH,
            tools: &[],
            messages: &messages,
            max_thinking: MAX_THINKING,
            last_thought: prompt::ANSWER_FINISH,
            gives_way: false,
            comes_back: true,
        };
        let asked = self
            .asker
            .ask(&self.shared, question, |_| {}, || {}, cancel);
        Ok(asked.await?.map(|reply| reply.message.text()))
    }
}

/// Takes the open points out of an answer. Small models put marks around the lines.
fn open_points(answer: &str) -> Result<Vec<String>, String> {
    // Some servers leave the thoughts in the text.
    let answer = answer.rsplit("</think>").next().unwrap_or_default();
    let (mut open, mut fine) = (Vec::new(), 0);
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
            _ => {}
        }
    }
    if open.is_empty() && fine == 0 {
        return Err("the model gave no clear answer".into());
    }
    open.truncate(MAX_POINTS);
    Ok(open)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_points_are_read_in_the_forms_that_models_write() {
        let answer = "Here is the list:\n\n- **OK:** Save button | it was clicked\n\
                      2. OPEN: Undo | nobody pressed it\n**OPEN**: Print: colours | no code\nOPEN:";
        assert_eq!(
            open_points(answer).unwrap(),
            ["Undo: nobody pressed it", "Print: colours: no code"]
        );
        assert!(
            open_points("OPEN: x</think>OK: all | seen")
                .unwrap()
                .is_empty()
        );
        assert!(open_points("It all looks good to me.").is_err());
        assert!(open_points("").is_err());
        let many = "OPEN: a | b\n".repeat(30);
        assert_eq!(open_points(&many).unwrap().len(), MAX_POINTS);
    }
}
