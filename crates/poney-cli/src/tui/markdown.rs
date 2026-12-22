//! Markdown for the terminal.

use crossterm::style::{Attribute, Color, ContentStyle, Stylize};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use super::screen::{Line, color, dim, plain};
use crate::text;

/// Splits off the part of a growing text that later text can no longer change: everything up to the
/// last empty line that is not inside a code block or a list.
pub fn finished_part(text: &str) -> (&str, &str) {
    let mut fence: Option<&str> = None;
    let mut end = 0;
    let mut at = 0;
    let mut after_empty = false;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        let marker = ["```", "~~~"].into_iter().find(|m| trimmed.starts_with(m));
        let indented = line.starts_with([' ', '\t']);
        if fence.is_none() && after_empty && !trimmed.is_empty() && !indented {
            end = at;
        }
        match (fence, marker) {
            (None, Some(_)) => fence = marker,
            (Some(open), Some(close)) if open == close => fence = None,
            _ => {}
        }
        after_empty = trimmed.is_empty();
        at += line.len();
    }
    text.split_at(end)
}

pub fn render(source: &str, width: usize) -> Vec<Line> {
    let source = text::printable(source);
    let mut writer = Writer {
        width,
        ..Writer::default()
    };
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    for event in Parser::new_ext(&source, options) {
        writer.event(event);
    }
    writer.end_line();
    writer.lines
}

#[derive(Default)]
struct Writer {
    width: usize,
    lines: Vec<Line>,
    line: Line,
    /// What starts the next line, such as a bullet, and what starts the lines after it.
    first: Vec<String>,
    rest: Vec<String>,
    styles: Vec<ContentStyle>,
    lists: Vec<Option<u64>>,
    code: bool,
    link: Option<String>,
    table: Option<Vec<Vec<String>>>,
    needs_gap: bool,
}

impl Writer {
    fn style(&self) -> ContentStyle {
        self.styles.last().copied().unwrap_or_else(plain)
    }

    fn push_style(&mut self, change: impl Fn(ContentStyle) -> ContentStyle) {
        self.styles.push(change(self.style()));
    }

    fn add(&mut self, text: &str, style: ContentStyle) {
        if let Some(row) = self.table.as_mut().and_then(|table| table.last_mut()) {
            if let Some(cell) = row.last_mut() {
                cell.push_str(text);
            }
            return;
        }
        self.line = std::mem::take(&mut self.line).add(text, style);
    }

    fn end_line(&mut self) {
        if !self.line.0.is_empty() {
            self.write_line(true);
        }
    }

    fn write_line(&mut self, wrap: bool) {
        let first = std::mem::replace(&mut self.first, self.rest.clone());
        let mut line = Line::new(first.concat(), dim());
        line.0.append(&mut self.line.0);
        let mut rest = self.rest.concat();
        if !wrap {
            rest.push_str("  ");
        }
        self.lines
            .extend(line.wrap(self.width, &Line::new(rest, dim())));
    }

    /// Leaves an empty line between blocks, but not at the start.
    fn gap(&mut self) {
        self.end_line();
        if std::mem::take(&mut self.needs_gap) && !self.lines.is_empty() {
            let prefix = self.rest.concat();
            self.lines.push(Line::new(prefix.trim_end(), dim()));
        }
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) if self.code => {
                for line in text.split_inclusive('\n') {
                    self.line = Line::new(line.trim_end_matches('\n'), color(Color::Cyan));
                    self.write_line(false);
                }
            }
            Event::Text(text) => self.add(&text, self.style()),
            Event::Code(code) => self.add(&code, color(Color::Cyan)),
            Event::Html(html) | Event::InlineHtml(html) => {
                self.add(html.trim_end_matches('\n'), self.style());
            }
            Event::SoftBreak => self.add(" ", self.style()),
            Event::HardBreak => self.end_line(),
            Event::Rule => {
                self.gap();
                self.line = Line::new("─".repeat(self.width.min(40)), dim());
                self.end_line();
                self.needs_gap = true;
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph => self.gap(),
            Tag::Heading { .. } => {
                self.gap();
                self.push_style(|style| style.attribute(Attribute::Bold));
            }
            Tag::CodeBlock(_) => {
                self.gap();
                self.code = true;
                self.first.push("  ".into());
                self.rest.push("  ".into());
            }
            Tag::BlockQuote(_) => {
                self.gap();
                self.first.push("│ ".into());
                self.rest.push("│ ".into());
            }
            Tag::List(start) => {
                match self.lists.is_empty() {
                    true => self.gap(),
                    false => self.end_line(),
                }
                self.needs_gap = false;
                self.lists.push(start);
            }
            Tag::Item => {
                self.end_line();
                self.needs_gap = false;
                let bullet = match self.lists.last_mut() {
                    Some(Some(number)) => {
                        *number += 1;
                        format!("{}. ", *number - 1)
                    }
                    _ => "• ".into(),
                };
                self.rest.push(" ".repeat(text::width(&bullet)));
                self.first.push(bullet);
            }
            Tag::Emphasis => self.push_style(|style| style.attribute(Attribute::Italic)),
            Tag::Strong => self.push_style(|style| style.attribute(Attribute::Bold)),
            Tag::Strikethrough => self.push_style(|style| style.attribute(Attribute::CrossedOut)),
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                self.link = Some(dest_url.into_string());
            }
            Tag::Table(_) => {
                self.gap();
                self.table = Some(Vec::new());
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(table) = &mut self.table {
                    table.push(Vec::new());
                }
            }
            Tag::TableCell => {
                if let Some(row) = self.table.as_mut().and_then(|table| table.last_mut()) {
                    row.push(String::new());
                }
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => {
                self.end_line();
                self.needs_gap = true;
            }
            TagEnd::Heading(_) => {
                self.styles.pop();
                self.end_line();
                self.needs_gap = true;
            }
            TagEnd::CodeBlock => {
                self.code = false;
                self.leave_block();
                self.needs_gap = true;
            }
            TagEnd::BlockQuote(_) => {
                self.end_line();
                self.leave_block();
                self.needs_gap = true;
            }
            TagEnd::Item => {
                self.end_line();
                self.leave_block();
            }
            TagEnd::List(_) => {
                self.lists.pop();
                self.needs_gap = true;
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                self.styles.pop();
            }
            TagEnd::Link | TagEnd::Image => {
                // The address is always shown, so that a link cannot pretend to be another one.
                if let Some(url) = self.link.take() {
                    let shown: String = self.line.0.iter().map(|span| &*span.text).collect();
                    if !shown.ends_with(&url) {
                        self.add(&format!(" ({url})"), dim());
                    }
                }
            }
            TagEnd::Table => {
                self.write_table();
                self.needs_gap = true;
            }
            _ => {}
        }
    }

    fn leave_block(&mut self) {
        self.rest.pop();
        self.first = self.rest.clone();
    }

    fn write_table(&mut self) {
        let table = self.table.take().unwrap_or_default();
        let columns = table.iter().map(Vec::len).max().unwrap_or(0);
        let widths: Vec<usize> = (0..columns)
            .map(|column| {
                let cells = table.iter().filter_map(|row| row.get(column));
                cells.map(|cell| text::width(cell)).max().unwrap_or(0)
            })
            .collect();
        for (index, row) in table.iter().enumerate() {
            let style = match index {
                0 => plain().bold(),
                _ => plain(),
            };
            for (column, cell) in row.iter().enumerate() {
                let padding = widths[column] - text::width(cell);
                let line = std::mem::take(&mut self.line).add(cell, style);
                self.line = line.add(" ".repeat(padding + 2), plain());
            }
            self.write_line(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(source: &str) -> Vec<String> {
        let lines = render(source, 40);
        lines
            .iter()
            .map(|l| l.text().trim_end().to_owned())
            .collect()
    }

    #[test]
    fn blocks_are_laid_out() {
        let source = "# Title\nSome *text*\nand `code`.\n\n- one\n- two\n  1. a\n  2. b\n\n\
                      > quote\n\n```rust\nfn x() {\n    y\n}\n```\nEnd [here](https://a.b).";
        assert_eq!(
            text(source),
            [
                "Title",
                "",
                "Some text and code.",
                "",
                "• one",
                "• two",
                "  1. a",
                "  2. b",
                "",
                "│ quote",
                "",
                "  fn x() {",
                "      y",
                "  }",
                "",
                "End here (https://a.b).",
            ]
        );
    }

    #[test]
    fn tables_are_aligned() {
        assert_eq!(
            text("| a | long |\n|---|---|\n| wide | b |"),
            ["a     long", "wide  b"]
        );
    }

    #[test]
    fn long_items_are_indented() {
        assert_eq!(
            text("- aaaaaaaaaa bbbbbbbbbb cccccccccc dddddddddd"),
            ["• aaaaaaaaaa bbbbbbbbbb cccccccccc", "  dddddddddd"]
        );
    }

    #[test]
    fn only_complete_blocks_are_finished() {
        assert_eq!(finished_part("one\n\ntwo"), ("one\n\n", "two"));
        assert_eq!(finished_part("one\ntwo\n\n"), ("", "one\ntwo\n\n"));
        let code = "```\na\n\nb\n";
        assert_eq!(finished_part(code), ("", code));
        assert_eq!(finished_part("- a\n\n  b"), ("", "- a\n\n  b"));
    }
}
