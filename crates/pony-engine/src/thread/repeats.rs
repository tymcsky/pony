//! Notices when a model writes the same text over and over. Small models can get into this, and would
//! go on until the reply has its full length, which takes minutes on the user's own computer.

/// Text that is repeated has to be this long. Shorter repetition can be a line or a table.
const MIN_CHARS: usize = 3_000;
/// How often it has to be there.
const MIN_TIMES: usize = 6;
/// The longest part whose repetition is noticed.
const MAX_PART: usize = 800;
/// After how many new characters the text is looked at again.
const STEP: usize = 500;
/// How much of the text is kept.
const KEPT: usize = MAX_PART * MIN_TIMES;

/// Follows one reply while it arrives.
#[derive(Default)]
pub struct Repeats {
    /// The end of what the model wrote.
    last: Vec<char>,
    /// How much came since the last look.
    new: usize,
}

impl Repeats {
    /// Takes in more text. Returns whether the model now only repeats itself.
    pub fn add(&mut self, text: &str) -> bool {
        let before = self.last.len();
        self.last.extend(text.chars());
        self.new += self.last.len() - before;
        if self.new < STEP {
            return false;
        }
        self.new = 0;
        let extra = self.last.len().saturating_sub(KEPT);
        self.last.drain(..extra);
        self.is_repeating()
    }

    /// Something else follows, such as an answer after thoughts.
    pub fn start_again(&mut self) {
        *self = Self::default();
    }

    fn is_repeating(&self) -> bool {
        (1..=MAX_PART).any(|part| {
            let length = MIN_CHARS.max(part * MIN_TIMES);
            let Some(start) = self.last.len().checked_sub(length) else {
                return false;
            };
            let end = &self.last[start..];
            end[part..] == end[..length - part]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sends the text in small parts, as a server does.
    fn notices(text: &str) -> bool {
        let mut repeats = Repeats::default();
        let chars: Vec<char> = text.chars().collect();
        chars
            .chunks(7)
            .any(|part| repeats.add(&part.iter().collect::<String>()))
    }

    #[test]
    fn repeated_text_is_noticed() {
        let start = "First I look at the parser. ";
        let line = "Wait, let me check the naïve parser again.\n";
        assert!(notices(&format!("{start}{}", line.repeat(100))));
        let paragraph = (0..100).map(|n| format!("word{n} ")).collect::<String>();
        assert!(paragraph.len() < MAX_PART);
        assert!(notices(&paragraph.repeat(9)));
    }

    #[test]
    fn long_and_similar_text_is_fine() {
        let list: String = (0..500)
            .map(|n| format!("- src/file{n}.rs is fine\n"))
            .collect();
        assert!(!notices(&list));
        let line = "The same line again.\n";
        assert!(!notices(&line.repeat(50)));
        assert!(!notices(&format!("| a | b |\n|{}|\n", "-".repeat(400))));
    }
}
