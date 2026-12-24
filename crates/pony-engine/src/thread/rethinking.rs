//! Notices when a model goes round in its thoughts: "Let me do it. Wait, let me reconsider." The words are
//! never quite the same, but most of them come in an order that was there before. Thoughts that get
//! somewhere are about something new, however long they are.

use std::{
    collections::{HashSet, VecDeque, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
};

/// How many words in a row are looked for in the earlier thoughts.
const WORDS: usize = 3;
/// How many of the last places in the text count.
const LAST: usize = 300;
/// How many of them have to be known. In about a thousand replies of local models, loops had from 43% to
/// all of them, and other thoughts of this length at most 38%.
const MAX_KNOWN: usize = LAST * 2 / 5;
/// How many of the last words can be new to these thoughts. A list, such as of files that are checked one
/// after the other, has the same words around a new one each time.
const MAX_NEW: usize = LAST / 10;
/// Shorter thoughts are left alone. This is about a minute on the user's own computer.
const MIN_WORDS: usize = 1_000;

/// Follows the thoughts of one reply while they arrive.
#[derive(Default)]
pub struct Rethinking {
    /// The word that is still arriving.
    word: String,
    /// The last words, as hashes.
    words: VecDeque<u64>,
    count: usize,
    seen_words: HashSet<u64>,
    seen: HashSet<u64>,
    last: VecDeque<Place>,
    known: usize,
    new: usize,
}

/// One place in the text, with the word there.
struct Place {
    /// Whether the last few words were there before in this order.
    is_known: bool,
    /// Whether the word was not there before.
    is_new: bool,
}

impl Rethinking {
    /// Takes in more text. Returns whether the model now goes round in circles.
    pub fn add(&mut self, text: &str) -> bool {
        text.chars().any(|c| {
            if c.is_alphanumeric() {
                self.word.extend(c.to_lowercase());
                return false;
            }
            self.end_word()
        })
    }

    fn end_word(&mut self) -> bool {
        let word = std::mem::take(&mut self.word);
        // Single letters and digits are mostly from formulas, where the same ones come again and again.
        if word.chars().nth(1).is_none() {
            return false;
        }
        self.count += 1;
        let word = hash(&word);
        self.words.push_back(word);
        if self.words.len() > WORDS {
            self.words.pop_front();
        }
        let place = Place {
            is_known: !self.seen.insert(hash(&self.words)),
            is_new: self.seen_words.insert(word),
        };
        self.add_place(place);
        self.count >= MIN_WORDS && self.known >= MAX_KNOWN && self.new <= MAX_NEW
    }

    fn add_place(&mut self, place: Place) {
        self.known += usize::from(place.is_known);
        self.new += usize::from(place.is_new);
        self.last.push_back(place);
        if self.last.len() > LAST
            && let Some(old) = self.last.pop_front()
        {
            self.known -= usize::from(old.is_known);
            self.new -= usize::from(old.is_new);
        }
    }
}

fn hash(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Thoughts that weigh up the same few choices, in another order and with other words each time.
    pub fn circles() -> String {
        let starts = ["Wait,", "Hmm, actually", "OK,", "No,", "But then again,"];
        let choices = [
            "let me delete the broken blocks from the scene file and run it.",
            "let me reconsider, because the person only asked for the main key.",
            "I could write the whole scene file again, which is more reliable.",
            "let me read the file first to get the exact text of the blocks.",
            "I should stop here and tell the person what is still broken.",
            "the simplest way is to move the materials to the top of the file.",
            "let me make a decision and execute it now.",
        ];
        (0..300)
            .map(|n| {
                let start = starts[n * n % starts.len()];
                let choice = choices[(n * n + n / 3) % choices.len()];
                format!("{start} {choice} That makes {n}.\n")
            })
            .collect()
    }

    /// Sends the text in small parts, as a server does. Returns after how many words it is noticed.
    fn notices(text: &str) -> Option<usize> {
        let mut thoughts = Rethinking::default();
        let chars: Vec<char> = text.chars().collect();
        let mut parts = chars.chunks(7);
        parts
            .any(|part| thoughts.add(&part.iter().collect::<String>()))
            .then_some(thoughts.count)
    }

    #[test]
    fn circles_in_other_words_are_noticed_early() {
        assert_eq!(notices(&circles()), Some(MIN_WORDS));
    }

    #[test]
    fn short_circles_are_fine() {
        let words = circles();
        let short: Vec<_> = words.split_whitespace().take(MIN_WORDS / 2).collect();
        assert_eq!(notices(&short.join(" ")), None);
    }

    #[test]
    fn long_thoughts_about_new_things_are_fine() {
        let name = |n: usize| {
            let letter = |n: usize| char::from(b'a' + u8::try_from(n % 26).unwrap());
            format!("{}{}{}", letter(n), letter(n / 26), letter(n / 676))
        };
        let text: String = (0..600)
            .map(|n| {
                let (a, b, c) = (name(n * 3), name(n * 3 + 1), name(n * 3 + 2));
                format!("Let me look at {a}. It calls {b} and then {c}, so that is fine.\n- src/{n}.rs is fine\n")
            })
            .collect();
        assert_eq!(notices(&text), None);
    }

    #[test]
    fn formulas_are_fine() {
        let text = "x = (a.y * b.z - a.z * b.y, a.z * b.x - a.x * b.z) = 0.0\n".repeat(300);
        assert_eq!(notices(&text), None);
    }
}
