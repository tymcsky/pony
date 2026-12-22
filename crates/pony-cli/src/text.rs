//! Making text from files, commands and models safe to print, and measuring it.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub fn width(text: &str) -> usize {
    // Terminals give an empty cluster no cell and no cluster more than two.
    text.graphemes(true).map(|g| g.width().min(2)).sum()
}

/// Characters that change the direction of the text around them, so that it reads differently from
/// what it is.
fn is_misleading(c: char) -> bool {
    matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Shows every character that could control the terminal or mislead the reader as an escape.
pub fn printable(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.replace("\r\n", "\n").chars() {
        match c {
            '\n' => shown.push(c),
            '\t' => shown.push_str("    "),
            c if c.is_control() || is_misleading(c) => shown.extend(c.escape_unicode()),
            c => shown.push(c),
        }
    }
    shown
}

/// Prepares the output of a program: drops colours and other terminal sequences.
pub fn plain_output(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            plain.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                chars.by_ref().find(|c| ('@'..='~').contains(c));
            }
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == '\u{1b}' {
                        chars.next_if_eq(&'\\');
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    // A single carriage return starts the line again, as progress bars do.
    let plain = plain.replace("\r\n", "\n");
    let lines = plain.split('\n').map(|line| {
        let line = line.trim_end_matches('\r');
        line.rsplit('\r').next().unwrap_or(line)
    });
    printable(&lines.collect::<Vec<_>>().join("\n"))
}

/// Cuts text to one line of at most `max` cells.
pub fn shorten(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if width(&line) <= max {
        return line;
    }
    let mut short = String::new();
    let mut used = 1;
    for grapheme in line.graphemes(true) {
        used += width(grapheme);
        if used > max {
            break;
        }
        short.push_str(grapheme);
    }
    short + "…"
}

/// A time as a person would say it.
pub fn duration(time: std::time::Duration) -> String {
    match time.as_secs() {
        seconds @ 0..60 => format!("{seconds} s"),
        seconds => format!("{} min {} s", seconds / 60, seconds % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_can_control_the_terminal() {
        assert_eq!(printable("a\u{1b}[2Jb\r\nc\td"), "a\\u{1b}[2Jb\nc    d");
        assert_eq!(printable("x\u{202e}y"), "x\\u{202e}y");
        assert_eq!(plain_output("\u{1b}[31mred\u{1b}[0m\u{7}"), "red\\u{7}");
        assert_eq!(
            plain_output("\u{1b}]0;title\u{7}ok\u{1b}]8;;u\u{1b}\\x"),
            "okx"
        );
        assert_eq!(plain_output("10%\r90%\r\ndone"), "90%\ndone");
    }

    #[test]
    fn text_is_cut_to_its_width() {
        assert_eq!(shorten("a  b\nc", 10), "a b c");
        assert_eq!(shorten("日本語日本語", 6), "日本…");
    }
}
