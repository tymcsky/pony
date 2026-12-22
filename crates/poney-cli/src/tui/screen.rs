//! Drawing below the shell's prompt, without taking over the terminal.
//!
//! Finished lines are printed once and then belong to the terminal, which can scroll, search and
//! copy them. Below them is a small live area that is cleared and printed again for every frame.

use std::io::{self, Write};

use crossterm::{
    cursor::{Hide, MoveToColumn, MoveUp, Show},
    event::{DisableBracketedPaste, EnableBracketedPaste},
    queue,
    style::{Attribute, Color, ContentStyle, Print, PrintStyledContent, StyledContent, Stylize},
    terminal::{
        BeginSynchronizedUpdate, Clear, ClearType, EndSynchronizedUpdate, disable_raw_mode,
        enable_raw_mode, size,
    },
};
use unicode_segmentation::UnicodeSegmentation;

use crate::text;

#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub text: String,
    pub style: ContentStyle,
}

/// One line of styled text. It must not hold control characters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line(pub Vec<Span>);

pub fn plain() -> ContentStyle {
    ContentStyle::new()
}

pub fn dim() -> ContentStyle {
    plain().attribute(Attribute::Dim)
}

pub fn color(color: Color) -> ContentStyle {
    plain().with(color)
}

impl Line {
    pub fn new(text: impl Into<String>, style: ContentStyle) -> Self {
        Line::default().add(text, style)
    }

    pub fn add(mut self, text: impl Into<String>, style: ContentStyle) -> Self {
        let text = text.into();
        if !text.is_empty() {
            self.0.push(Span { text, style });
        }
        self
    }

    pub fn width(&self) -> usize {
        self.0.iter().map(|span| text::width(&span.text)).sum()
    }

    #[cfg(test)]
    pub fn text(&self) -> String {
        self.0.iter().map(|span| span.text.as_str()).collect()
    }

    /// Breaks the line between words so that every part fits into `width` cells. All parts but the
    /// first start with `indent`.
    pub fn wrap(&self, width: usize, indent: &Line) -> Vec<Line> {
        let width = width.max(1);
        if self.width() <= width {
            return vec![self.clone()];
        }
        let indent = match indent.width() * 2 < width {
            true => indent.clone(),
            false => Line::default(),
        };
        let mut lines = Vec::new();
        let mut line = Line::default();
        let mut used = 0;
        let mut fresh = true;
        for span in &self.0 {
            for word in span.text.split_word_bounds() {
                let cells = text::width(word);
                if used + cells > width && !fresh {
                    lines.push(std::mem::replace(&mut line, indent.clone()));
                    used = indent.width();
                    fresh = true;
                    if word.trim().is_empty() {
                        continue;
                    }
                }
                if used + cells <= width {
                    line.push(word, span.style);
                    used += cells;
                    fresh = false;
                    continue;
                }
                // The word is longer than a whole line.
                for grapheme in word.graphemes(true) {
                    let cells = text::width(grapheme);
                    if used + cells > width && !fresh {
                        lines.push(std::mem::replace(&mut line, indent.clone()));
                        used = indent.width();
                    }
                    line.push(grapheme, span.style);
                    used += cells;
                    fresh = false;
                }
            }
        }
        lines.push(line);
        lines
    }

    fn push(&mut self, text: &str, style: ContentStyle) {
        match self.0.last_mut() {
            Some(last) if last.style == style => last.text.push_str(text),
            _ => self.0.push(Span {
                text: text.into(),
                style,
            }),
        }
    }

    /// Drops everything beyond `width` cells.
    fn cut(&self, width: usize) -> Line {
        let mut line = Line::default();
        let mut used = 0;
        for span in &self.0 {
            for grapheme in span.text.graphemes(true) {
                used += text::width(grapheme);
                if used > width {
                    return line;
                }
                line.push(grapheme, span.style);
            }
        }
        line
    }
}

/// What is shown below the finished lines.
#[derive(Default)]
pub struct Live {
    pub lines: Vec<Line>,
    /// The row and column of the cursor. It is hidden if this is `None`.
    pub cursor: Option<(usize, usize)>,
}

pub struct Screen {
    pub width: usize,
    pub height: usize,
    /// The widths of the live lines that are on the screen.
    drawn: Vec<usize>,
    cursor_row: usize,
}

impl Screen {
    pub fn open() -> io::Result<Self> {
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            hook(info);
        }));
        enable_raw_mode()?;
        let mut screen = Screen {
            width: 80,
            height: 24,
            drawn: Vec::new(),
            cursor_row: 0,
        };
        queue!(io::stdout(), EnableBracketedPaste)?;
        screen.measure()?;
        Ok(screen)
    }

    fn measure(&mut self) -> io::Result<()> {
        let (width, height) = size()?;
        // Some terminals wrap as soon as the last column is filled.
        self.width = usize::from(width).saturating_sub(1).max(1);
        self.height = usize::from(height).max(1);
        Ok(())
    }

    /// Takes in a new terminal size. Terminals break lines that no longer fit, so the live area can
    /// now take more rows.
    pub fn resize(&mut self) -> io::Result<()> {
        self.measure()?;
        let columns = self.width + 1;
        let rows = |width: &usize| width.div_ceil(columns).max(1);
        self.cursor_row = self.drawn.iter().take(self.cursor_row).map(rows).sum();
        Ok(())
    }

    /// Prints finished lines, and the live area below them. The live area must have fewer lines
    /// than the screen.
    pub fn draw(&mut self, finished: &[Line], live: &Live) -> io::Result<()> {
        let mut out = Vec::new();
        queue!(out, BeginSynchronizedUpdate, Hide)?;
        self.back_to_start(&mut out)?;
        for line in finished {
            print(&mut out, line)?;
            queue!(out, Print("\r\n"))?;
        }
        let lines: Vec<_> = live.lines.iter().map(|line| line.cut(self.width)).collect();
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                queue!(out, Print("\r\n"))?;
            }
            print(&mut out, line)?;
        }
        let last = lines.len().saturating_sub(1);
        self.cursor_row = last;
        if let Some((row, column)) = live.cursor {
            up(&mut out, last - row.min(last))?;
            queue!(out, MoveToColumn(column.min(self.width) as u16), Show)?;
            self.cursor_row = row.min(last);
        }
        self.drawn = lines.iter().map(Line::width).collect();
        queue!(out, EndSynchronizedUpdate)?;
        let mut stdout = io::stdout().lock();
        stdout.write_all(&out)?;
        stdout.flush()
    }

    fn back_to_start(&self, out: &mut Vec<u8>) -> io::Result<()> {
        up(out, self.cursor_row)?;
        queue!(out, MoveToColumn(0), Clear(ClearType::FromCursorDown))
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.draw(&[], &Live::default());
        restore();
    }
}

fn restore() {
    let mut stdout = io::stdout();
    let _ = queue!(stdout, DisableBracketedPaste, Show);
    let _ = stdout.flush();
    let _ = disable_raw_mode();
}

fn up(out: &mut Vec<u8>, rows: usize) -> io::Result<()> {
    match rows {
        // Terminals read a move by 0 as a move by 1.
        0 => Ok(()),
        rows => queue!(out, MoveUp(rows as u16)),
    }
}

fn print(out: &mut Vec<u8>, line: &Line) -> io::Result<()> {
    for span in &line.0 {
        let styled = StyledContent::new(span.style, &span.text);
        queue!(out, PrintStyledContent(styled))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrapped(text: &str, width: usize) -> Vec<String> {
        let lines = Line::new(text, plain()).wrap(width, &Line::new("  ", plain()));
        lines.iter().map(Line::text).collect()
    }

    #[test]
    fn lines_break_between_words() {
        assert_eq!(wrapped("one two three", 8), ["one two ", "  three"]);
        assert_eq!(wrapped("abcdefghijk", 6), ["abcdef", "  ghij", "  k"]);
        assert_eq!(wrapped("日本語", 4), ["日本", "語"]);
        assert_eq!(wrapped("short", 10), ["short"]);
    }

    #[test]
    fn every_part_fits() {
        let text = "a bb, ccc (dddd) eeeee/ffffff 日本語 g";
        for width in 1..30 {
            for line in Line::new(text, plain()).wrap(width, &Line::new("> ", plain())) {
                assert!(line.width() <= width.max(2), "{width}: {line:?}");
            }
        }
    }
}
