//! The names of keys, and what they mean to browsers, terminals and Windows.

/// Keys that are pressed together, such as `Ctrl+S` or `w+Shift`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Chord {
    pub alt: bool,
    pub ctrl: bool,
    pub meta: bool,
    pub shift: bool,
    pub keys: Vec<Key>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Named(&'static Named),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Named {
    /// As browsers call it.
    pub key: &'static str,
    pub code: &'static str,
    /// The number on Windows, which browsers use too.
    pub number: u16,
    /// What a terminal sends. Empty if there is nothing.
    pub sequence: &'static str,
    /// Other names, in small letters.
    others: &'static [&'static str],
}

const fn named(
    key: &'static str,
    code: &'static str,
    number: u16,
    sequence: &'static str,
    others: &'static [&'static str],
) -> Named {
    Named {
        key,
        code,
        number,
        sequence,
        others,
    }
}

static NAMED: [Named; 31] = [
    named("Enter", "Enter", 13, "\r", &["return"]),
    named("Tab", "Tab", 9, "\t", &[]),
    named("Escape", "Escape", 27, "\x1b", &["esc"]),
    named("Backspace", "Backspace", 8, "\x7f", &[]),
    named("Delete", "Delete", 46, "\x1b[3~", &["del"]),
    named("Insert", "Insert", 45, "\x1b[2~", &["ins"]),
    named(" ", "Space", 32, " ", &["space", "spacebar"]),
    named("ArrowUp", "ArrowUp", 38, "\x1b[A", &["up"]),
    named("ArrowDown", "ArrowDown", 40, "\x1b[B", &["down"]),
    named("ArrowRight", "ArrowRight", 39, "\x1b[C", &["right"]),
    named("ArrowLeft", "ArrowLeft", 37, "\x1b[D", &["left"]),
    named("Home", "Home", 36, "\x1b[H", &[]),
    named("End", "End", 35, "\x1b[F", &[]),
    named("PageUp", "PageUp", 33, "\x1b[5~", &["pgup"]),
    named("PageDown", "PageDown", 34, "\x1b[6~", &["pgdn", "pgdown"]),
    named("Shift", "ShiftLeft", 16, "", &["shiftleft"]),
    named("Control", "ControlLeft", 17, "", &["ctrl", "controlleft"]),
    named("Alt", "AltLeft", 18, "", &["option", "altleft"]),
    named(
        "Meta",
        "MetaLeft",
        91,
        "",
        &["cmd", "command", "win", "super"],
    ),
    named("F1", "F1", 112, "\x1bOP", &[]),
    named("F2", "F2", 113, "\x1bOQ", &[]),
    named("F3", "F3", 114, "\x1bOR", &[]),
    named("F4", "F4", 115, "\x1bOS", &[]),
    named("F5", "F5", 116, "\x1b[15~", &[]),
    named("F6", "F6", 117, "\x1b[17~", &[]),
    named("F7", "F7", 118, "\x1b[18~", &[]),
    named("F8", "F8", 119, "\x1b[19~", &[]),
    named("F9", "F9", 120, "\x1b[20~", &[]),
    named("F10", "F10", 121, "\x1b[21~", &[]),
    named("F11", "F11", 122, "\x1b[23~", &[]),
    named("F12", "F12", 123, "\x1b[24~", &[]),
];

impl Chord {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut chord = Chord::default();
        // The plus itself is a key too.
        let parts = match text {
            "+" => vec!["+"],
            _ => match text.strip_suffix("++") {
                Some(rest) => rest.split('+').chain(["+"]).collect(),
                None => text.split('+').collect(),
            },
        };
        for part in parts {
            let key = Key::parse(part)?;
            if let Key::Named(named) = key {
                match named.key {
                    "Shift" => chord.shift = true,
                    "Control" => chord.ctrl = true,
                    "Alt" => chord.alt = true,
                    "Meta" => chord.meta = true,
                    _ => {}
                }
            }
            chord.keys.push(key);
        }
        Ok(chord)
    }

    /// What a terminal sends for it.
    pub fn sequence(&self) -> Result<String, String> {
        let mut text = String::new();
        for key in &self.keys {
            match key {
                Key::Named(named) if named.key == "Tab" && self.shift => text.push_str("\x1b[Z"),
                Key::Named(named) => text.push_str(named.sequence),
                Key::Char(c) if self.ctrl => match c.to_ascii_lowercase() {
                    c @ 'a'..='z' => text.push((c as u8 - b'a' + 1) as char),
                    _ => return Err(format!("A terminal cannot get Ctrl with `{c}`.")),
                },
                Key::Char(c) if self.shift => text.extend(c.to_uppercase()),
                Key::Char(c) => text.push(*c),
            }
        }
        match self.alt {
            true => Ok(format!("\x1b{text}")),
            false => Ok(text),
        }
    }
}

impl Key {
    fn parse(text: &str) -> Result<Self, String> {
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(' '), None) => return Self::parse("Space"),
            (Some(c), None) => return Ok(Key::Char(c)),
            _ => {}
        }
        let lower = text.trim().to_lowercase();
        // Such as KeyW and Digit1, as browsers call them.
        for start in ["key", "digit"] {
            if let Some(rest) = lower.strip_prefix(start)
                && rest.len() == 1
            {
                return Self::parse(rest);
            }
        }
        let is = |named: &&Named| {
            named.key.eq_ignore_ascii_case(&lower) || named.others.contains(&lower.as_str())
        };
        let found = NAMED.iter().find(is).map(Key::Named);
        found.ok_or_else(|| {
            format!("There is no key `{text}`. Use names such as w, Enter, ArrowUp or Ctrl+S.")
        })
    }

    /// The number that Windows and browsers have for it.
    pub fn number(self) -> u16 {
        match self {
            Key::Named(named) => named.number,
            Key::Char(c @ ('a'..='z' | 'A'..='Z' | '0'..='9')) => c.to_ascii_uppercase() as u16,
            Key::Char(c) => match c {
                ';' | ':' => 186,
                '=' | '+' => 187,
                ',' | '<' => 188,
                '-' | '_' => 189,
                '.' | '>' => 190,
                '/' | '?' => 191,
                '`' | '~' => 192,
                '[' | '{' => 219,
                '\\' | '|' => 220,
                ']' | '}' => 221,
                '\'' | '"' => 222,
                _ => 0,
            },
        }
    }

    /// The place on the keyboard, as browsers call it.
    pub fn code(self) -> String {
        match self {
            Key::Named(named) => named.code.into(),
            Key::Char(c) if c.is_ascii_alphabetic() => format!("Key{}", c.to_ascii_uppercase()),
            Key::Char(c) if c.is_ascii_digit() => format!("Digit{c}"),
            Key::Char(_) => match self.number() {
                186 => "Semicolon",
                187 => "Equal",
                188 => "Comma",
                189 => "Minus",
                190 => "Period",
                191 => "Slash",
                192 => "Backquote",
                219 => "BracketLeft",
                220 => "Backslash",
                221 => "BracketRight",
                222 => "Quote",
                _ => "",
            }
            .into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_many_names() {
        let codes = |text: &str| -> Vec<String> {
            let chord = Chord::parse(text).unwrap();
            chord.keys.iter().map(|key| key.code()).collect()
        };
        assert_eq!(codes("w"), ["KeyW"]);
        assert_eq!(codes("KeyW"), ["KeyW"]);
        assert_eq!(codes("up"), ["ArrowUp"]);
        assert_eq!(codes("space"), ["Space"]);
        assert_eq!(codes(" "), ["Space"]);
        assert_eq!(codes("w+d"), ["KeyW", "KeyD"]);
        assert_eq!(codes("Ctrl++"), ["ControlLeft", "Equal"]);
        assert_eq!(codes("+"), ["Equal"]);
        assert!(Chord::parse("Ctrl+S").unwrap().ctrl);
        assert!(Chord::parse("jump").is_err() && Chord::parse("").is_err());
    }

    #[test]
    fn terminals_get_their_codes() {
        let code = |text: &str| Chord::parse(text).unwrap().sequence().unwrap();
        assert_eq!(code("Ctrl+C"), "\u{3}");
        assert_eq!(code("down"), "\x1b[B");
        assert_eq!(code("Alt+x"), "\x1bx");
        assert_eq!(code("Shift+Tab"), "\x1b[Z");
        assert_eq!(code("q"), "q");
    }
}
