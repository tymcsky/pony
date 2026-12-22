//! The box in which the user writes.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;

use crate::text;

#[derive(Default)]
pub struct Editor {
    text: String,
    /// A byte position on a character boundary.
    cursor: usize,
    /// Earlier messages, oldest first.
    history: Vec<String>,
    /// The place in the history, and the draft that was left for it.
    recalled: Option<(usize, String)>,
}

impl Editor {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.cursor = self.text.len();
        self.recalled = None;
    }

    /// Empties the box and returns what was in it.
    pub fn take(&mut self) -> String {
        self.cursor = 0;
        self.recalled = None;
        std::mem::take(&mut self.text)
    }

    pub fn remember(&mut self, text: &str) {
        if self.history.last().is_none_or(|last| last != text) {
            self.history.push(text.into());
        }
    }

    pub fn insert(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        self.text.insert_str(self.cursor, &text);
        self.cursor += text.len();
    }

    /// Handles an editing key. Returns whether it was one.
    pub fn key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            // AltGr is reported as both, and it types ordinary characters.
            KeyCode::Char(c) if ctrl == alt => self.insert(c.encode_utf8(&mut [0; 4])),
            KeyCode::Char('j') if ctrl => self.insert("\n"),
            KeyCode::Char('a') if ctrl => self.cursor = self.line_start(),
            KeyCode::Char('e') if ctrl => self.cursor = self.line_end(),
            KeyCode::Char('u') if ctrl => self.delete(self.line_start(), self.cursor),
            KeyCode::Char('k') if ctrl => self.delete(self.cursor, self.line_end()),
            KeyCode::Char('w') if ctrl => self.delete(self.word_left(), self.cursor),
            KeyCode::Char('b') if alt => self.cursor = self.word_left(),
            KeyCode::Char('f') if alt => self.cursor = self.word_right(),
            KeyCode::Backspace if ctrl || alt => self.delete(self.word_left(), self.cursor),
            KeyCode::Backspace => self.delete(self.left(), self.cursor),
            KeyCode::Delete => self.delete(self.cursor, self.right()),
            KeyCode::Left if ctrl || alt => self.cursor = self.word_left(),
            KeyCode::Right if ctrl || alt => self.cursor = self.word_right(),
            KeyCode::Left => self.cursor = self.left(),
            KeyCode::Right => self.cursor = self.right(),
            KeyCode::Home => self.cursor = self.line_start(),
            KeyCode::End => self.cursor = self.line_end(),
            KeyCode::Up => self.up(),
            KeyCode::Down => self.down(),
            _ => return false,
        }
        true
    }

    fn delete(&mut self, from: usize, to: usize) {
        self.text.replace_range(from..to, "");
        self.cursor = from;
    }

    fn left(&self) -> usize {
        let before = self.text[..self.cursor].graphemes(true).next_back();
        self.cursor - before.map_or(0, str::len)
    }

    fn right(&self) -> usize {
        let after = self.text[self.cursor..].graphemes(true).next();
        self.cursor + after.map_or(0, str::len)
    }

    fn word_left(&self) -> usize {
        let before = self.text[..self.cursor].trim_end();
        before.rfind(char::is_whitespace).map_or(0, |at| {
            at + before[at..].chars().next().map_or(0, char::len_utf8)
        })
    }

    fn word_right(&self) -> usize {
        let after = &self.text[self.cursor..];
        let start = after.len() - after.trim_start().len();
        let length = after[start..].find(char::is_whitespace);
        self.cursor + length.map_or(after.len(), |length| start + length)
    }

    fn line_start(&self) -> usize {
        self.text[..self.cursor].rfind('\n').map_or(0, |at| at + 1)
    }

    fn line_end(&self) -> usize {
        let end = self.text[self.cursor..].find('\n');
        end.map_or(self.text.len(), |at| self.cursor + at)
    }

    fn column(&self) -> usize {
        self.text[self.line_start()..self.cursor]
            .graphemes(true)
            .count()
    }

    fn move_to_column(&mut self, column: usize) {
        let line = &self.text[self.cursor..self.line_end()];
        let length: usize = line.graphemes(true).take(column).map(str::len).sum();
        self.cursor += length;
    }

    fn up(&mut self) {
        let start = self.line_start();
        if start > 0 {
            let column = self.column();
            self.cursor = start - 1;
            self.cursor = self.line_start();
            self.move_to_column(column);
            return;
        }
        let (index, draft) = match self.recalled.take() {
            Some((index, draft)) => (index, draft),
            None => (self.history.len(), self.text.clone()),
        };
        let index = match index.checked_sub(1) {
            Some(older) => {
                self.set(self.history[older].clone());
                older
            }
            None => index,
        };
        self.recalled = Some((index, draft));
    }

    fn down(&mut self) {
        let end = self.line_end();
        if end < self.text.len() {
            let column = self.column();
            self.cursor = end + 1;
            self.move_to_column(column);
            return;
        }
        let Some((index, draft)) = self.recalled.take() else {
            return;
        };
        match self.history.get(index + 1) {
            Some(newer) => {
                self.set(newer.clone());
                self.recalled = Some((index + 1, draft));
            }
            None => self.set(draft),
        }
    }

    /// The text broken into rows of at most `width` cells, and the row and column of the cursor.
    pub fn rows(&self, width: usize) -> (Vec<String>, (usize, usize)) {
        let mut rows = vec![String::new()];
        let mut used = 0;
        let mut cursor = None;
        for (at, grapheme) in self.text.grapheme_indices(true) {
            let here = at == self.cursor;
            if grapheme == "\n" {
                if here {
                    cursor = Some((rows.len() - 1, used));
                }
                rows.push(String::new());
                used = 0;
                continue;
            }
            let shown = text::printable(grapheme);
            let cells = text::width(&shown);
            if used + cells > width && used > 0 {
                rows.push(String::new());
                used = 0;
            }
            if here {
                cursor = Some((rows.len() - 1, used));
            }
            rows.last_mut().unwrap().push_str(&shown);
            used += cells;
        }
        let cursor = cursor.unwrap_or((rows.len() - 1, used));
        (rows, cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(editor: &mut Editor, code: KeyCode, modifiers: KeyModifiers) {
        assert!(editor.key(KeyEvent::new(code, modifiers)));
    }

    #[test]
    fn keys_edit_whole_characters() {
        let mut editor = Editor::default();
        editor.insert("ae\u{301} 日本 end");
        press(&mut editor, KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert_eq!(editor.text(), "ae\u{301} 日本 ");
        press(&mut editor, KeyCode::Backspace, KeyModifiers::NONE);
        press(&mut editor, KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(editor.text(), "ae\u{301} 日");
        press(&mut editor, KeyCode::Left, KeyModifiers::CONTROL);
        press(&mut editor, KeyCode::Left, KeyModifiers::NONE);
        press(&mut editor, KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(editor.text(), "a 日");
        press(
            &mut editor,
            KeyCode::Char('€'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        );
        assert_eq!(editor.text(), "a€ 日");
    }

    #[test]
    fn up_and_down_move_through_lines_and_then_history() {
        let mut editor = Editor::default();
        editor.remember("first");
        editor.remember("second");
        editor.insert("ab\ncdef");
        press(&mut editor, KeyCode::Up, KeyModifiers::NONE);
        editor.insert("|");
        assert_eq!(editor.text(), "ab|\ncdef");
        press(&mut editor, KeyCode::Up, KeyModifiers::NONE);
        press(&mut editor, KeyCode::Up, KeyModifiers::NONE);
        press(&mut editor, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(editor.text(), "first");
        press(&mut editor, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(editor.text(), "second");
        press(&mut editor, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(editor.text(), "ab|\ncdef");
    }

    #[test]
    fn long_text_is_broken_into_rows() {
        let mut editor = Editor::default();
        editor.insert("abcdef\n日本");
        assert_eq!(
            editor.rows(4),
            (vec!["abcd".into(), "ef".into(), "日本".into()], (2, 4))
        );
        press(&mut editor, KeyCode::Home, KeyModifiers::NONE);
        assert_eq!(editor.rows(4).1, (2, 0));
        press(&mut editor, KeyCode::Up, KeyModifiers::NONE);
        for _ in 0..4 {
            press(&mut editor, KeyCode::Right, KeyModifiers::NONE);
        }
        assert_eq!(editor.rows(4).1, (1, 0));
    }
}
