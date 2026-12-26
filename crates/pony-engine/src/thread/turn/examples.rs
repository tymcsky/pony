//! Tries the examples of the request after each change of the code, and tells the model what they give.

use pony_protocol::NoticeLevel;
use pony_tools::examples::{self, Example, Program, Tried, in_request};
use tokio_util::sync::CancellationToken;

use super::{Worker, difference};

/// After how many steps without a change the model hears again what is wrong.
const REMIND_AFTER: u32 = 3;

/// The examples in the request of the person.
#[derive(Default)]
pub struct Examples {
    all: Vec<Example>,
    /// What they gave the last time.
    tried: Vec<Tried>,
    /// Whether the code changed since.
    is_due: bool,
    /// How many steps the model took since it heard that one is wrong.
    steps: u32,
    /// Whether the model was sent back because of them.
    asked: bool,
}

impl Examples {
    pub fn of(request: &str) -> Self {
        Examples {
            all: in_request(request),
            ..Examples::default()
        }
    }

    pub fn code_changed(&mut self) {
        self.is_due = true;
    }

    /// The model wanted to change something, but nothing changed. It may believe that all is done.
    pub fn change_failed(&mut self) {
        self.steps = REMIND_AFTER - 1;
    }

    /// Whether to try them now. A model that looks around after its change can forget that this was not enough, so
    /// it hears that again.
    fn begin(&mut self) -> bool {
        if self.is_due {
            self.steps = 0;
            return true;
        }
        self.steps = if self.wrong().is_empty() {
            0
        } else {
            self.steps + 1
        };
        self.steps == REMIND_AFTER
    }

    /// Whether one of them gave something else the last time.
    pub fn are_wrong(&self) -> bool {
        !self.wrong().is_empty()
    }

    fn wrong(&self) -> Vec<Tried> {
        let wrong = self.tried.iter().filter(|tried| tried.wrong.is_some());
        wrong.cloned().collect()
    }
}

impl Worker {
    /// What the examples give now, for the model, if that is not what they gave before.
    pub(super) async fn try_examples(&mut self, cancel: &CancellationToken) -> Option<String> {
        if !self.examples.begin() || self.examples.all.is_empty() {
            return None;
        }
        let is_due = std::mem::take(&mut self.examples.is_due);
        self.examples.steps = 0;
        let tried = self.run_examples(&self.examples.all, cancel).await?;
        if tried == self.examples.tried {
            let wrong = self.examples.wrong();
            let start = match is_due {
                true => "Your last change made no difference to this, which is still wrong",
                false => "This is still wrong in the project",
            };
            return (!wrong.is_empty()).then(|| format!("{start}:\n{}", described(&wrong)));
        }
        self.examples.tried = tried;
        let tried = &self.examples.tried;
        let wrong = tried.iter().filter(|tried| tried.wrong.is_some()).count();
        if tried.is_empty() {
            return None;
        }
        if wrong > 0 {
            let message = format!(
                "{wrong} of {} examples in the request do not give what they should yet.",
                tried.len()
            );
            self.shared.hub.notice(NoticeLevel::Info, message);
        }
        let next = match wrong {
            0 => "\nSo these are tested, and there is no need to run them again.",
            _ => {
                "\nThis is what your code gives, so there is no need to try it again. Correct it now."
            }
        };
        Some(format!(
            "Pony tried the examples of the request with your last change in the code:\n{}{}{next}",
            described(tried),
            self.steps_of_wrong(tried, cancel).await
        ))
    }

    /// What the examples in a new message give before any change. A small model that works this out in its head
    /// is often wrong, and then corrects something else.
    pub(super) async fn examples_before(
        &self,
        message: &str,
        cancel: &CancellationToken,
    ) -> Option<String> {
        let tried = self.run_examples(&in_request(message), cancel).await?;
        if tried.is_empty() {
            return None;
        }
        Some(format!(
            "Pony tried the examples of the request with the code as it is now, before any change:\n{}{}",
            described(&tried),
            self.steps_of_wrong(&tried, cancel).await
        ))
    }

    /// The lines that ran for the first example that is wrong, or nothing.
    async fn steps_of_wrong(&self, tried: &[Tried], cancel: &CancellationToken) -> String {
        let Some(wrong) = tried.iter().find(|tried| tried.wrong.is_some()) else {
            return String::new();
        };
        let context = &self.config.context;
        let steps = examples::steps(context, &wrong.example, cancel.child_token()).await;
        steps.map_or(String::new(), |steps| {
            format!(
                "\nThese lines ran for {}, with the real values that they read:\n{steps}",
                wrong.example.call()
            )
        })
    }

    /// `None` if they cannot run.
    async fn run_examples(
        &self,
        examples: &[Example],
        cancel: &CancellationToken,
    ) -> Option<Vec<Tried>> {
        let context = &self.config.context;
        // The code cannot be loaded with a mistake in it, and is tried when it changed again.
        let can_run = self.config.finish_check && self.can_test() && context.mistakes().is_none();
        let program = Program::new(&context.root, examples).filter(|_| can_run)?;
        if !self.may_run_aside(program.command, cancel).await {
            return None;
        }
        Some(program.run(context, cancel.child_token()).await)
    }

    /// What to tell a model that wants to end although an example gives something else.
    pub(super) async fn wrong_examples(&mut self, cancel: &CancellationToken) -> Option<String> {
        // A command may have changed the code too.
        self.examples.is_due |= self.steer.has_acted();
        self.try_examples(cancel).await;
        let wrong = self.examples.wrong();
        if self.examples.asked || wrong.is_empty() || !self.steer.has_acted() {
            return None;
        }
        self.examples.asked = true;
        Some(format!(
            "The work is not done yet. Pony tried the examples of the request:\n{}\nCorrect the code, and \
             then answer the person again. If the code is right and the example is not, say why.",
            described(&wrong)
        ))
    }
}

fn described(tried: &[Tried]) -> String {
    let lines = tried.iter().map(|tried| {
        let (call, wanted) = (tried.example.call(), &tried.example.wanted);
        match &tried.wrong {
            None => format!("- {call} is right."),
            Some(wrong) => {
                // A special space looks the same, and is named below.
                let given = wrong
                    .strip_prefix(GIVES)
                    .filter(|_| special_space(tried).is_none());
                let difference = given.and_then(|given| difference::between(given, wanted));
                let difference = difference.map_or(String::new(), |what| format!(" So {what}."));
                format!("- {call} {wrong}, but it has to give {wanted}.{difference}")
            }
        }
    });
    let mut text = lines.collect::<Vec<_>>().join("\n");
    if let Some(space) = tried.iter().find_map(special_space) {
        text.push_str(&format!(
            "\n{space} is a special space, which is not equal to a normal one."
        ));
        if tried
            .iter()
            .all(|tried| tried.wrong.is_none() || is_only_the_space(tried))
        {
            text.push_str(&format!(
                " All else is right. So only add this to what the function gives back: .replace(\"{space}\", \" \")"
            ));
        }
    }
    text
}

/// How `Tried::wrong` starts if there was a value.
const GIVES: &str = "gives ";
const SPECIAL_SPACES: [&str; 3] = ["\\u00a0", "\\u202f", "\\u2009"];

fn special_space(tried: &Tried) -> Option<&'static str> {
    let wrong = tried.wrong.as_deref()?;
    SPECIAL_SPACES
        .into_iter()
        .find(|space| wrong.contains(space))
}

/// Whether the function gives the right text but for one such space.
fn is_only_the_space(tried: &Tried) -> bool {
    let quotes = ['"', '\'', '`'];
    let (Some(space), Some(wrong)) = (special_space(tried), &tried.wrong) else {
        return false;
    };
    let given = wrong.strip_prefix(GIVES).unwrap_or(wrong);
    let given = given.replacen(space, " ", 1);
    given.trim_matches(quotes) == tried.example.wanted.trim_matches(quotes)
}
