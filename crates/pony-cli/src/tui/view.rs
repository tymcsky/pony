//! How finished things look in the terminal's history.

use std::time::Duration;

use crossterm::style::{Color, Stylize};
use pony_protocol::{
    AgentInfo, AgentState, Approval, NoticeLevel, ToolStatus, daemon::ContextUse, replace_github,
};
use pony_tools::JobOutput;

use super::{
    markdown,
    screen::{Line, color, dim, plain},
};
use crate::text;

/// How many lines of output and of a diff are shown. The model sees more.
const OUTPUT_LINES: usize = 6;
const DIFF_LINES: usize = 60;
/// How many lines of a background command are shown when the user asks for them.
const BACKGROUND_LINES: usize = 40;

pub fn wrap_all(lines: Vec<Line>, width: usize, indent: &str) -> Vec<Line> {
    let indent = Line::new(indent, plain());
    lines.iter().flat_map(|l| l.wrap(width, &indent)).collect()
}

pub fn user(message: &str, images: usize, files: &[String], width: usize) -> Vec<Line> {
    // The agent gets all of it, and the user can look on GitHub.
    let message = replace_github(message, |text| {
        let title = text.lines().next().unwrap_or_default();
        format!("[from GitHub: {title}, {} lines]", text.lines().count())
    });
    let mut lines: Vec<_> = text::printable(&message)
        .split('\n')
        .enumerate()
        .map(|(index, line)| {
            let mark = if index == 0 { "> " } else { "  " };
            Line::new(mark, color(Color::Cyan)).add(line, plain().bold())
        })
        .collect();
    for file in files {
        lines.push(Line::new(format!("  [{}]", text::printable(file)), dim()));
    }
    if images > 0 {
        lines.push(Line::new(format!("  [{images} image(s)]"), dim()));
    }
    wrap_all(lines, width, "  ")
}

pub fn agent(source: &str, width: usize) -> Vec<Line> {
    markdown::render(source, width)
}

/// The end of what a background command printed.
pub fn output(output: &JobOutput) -> String {
    let lines: Vec<_> = output.text.trim_end().lines().collect();
    let shown = &lines[lines.len().saturating_sub(BACKGROUND_LINES)..];
    let mut text = String::new();
    if output.is_cut || shown.len() < lines.len() {
        text.push_str("(only the end)\n");
    }
    text.push_str(&match shown {
        [] => "It has printed nothing yet.".into(),
        shown => shown.join("\n"),
    });
    let state = output.end.as_deref().unwrap_or("still running");
    format!("{text}\n({state})")
}

/// What fills the context, with a bar for each part.
pub fn context(context: &ContextUse) -> String {
    const WIDTH: u64 = 20;
    // Without a limit, the bars show the shares of what is used.
    let whole = context.limit.unwrap_or(context.used).max(1);
    let line = |name: &str, tokens: u64| {
        let filled = (tokens * WIDTH).div_ceil(whole).min(WIDTH) as usize;
        let bar = "█".repeat(filled) + &"░".repeat(WIDTH as usize - filled);
        format!("{bar} {:>7}  {name}", tokens_text(tokens))
    };
    let mut lines = vec![match context.limit {
        Some(limit) => format!(
            "{} of {} tokens are used ({}%). The parts are estimates.",
            tokens_text(context.used),
            tokens_text(limit),
            context.used * 100 / limit.max(1)
        ),
        None => format!(
            "{} tokens are used. The parts are estimates.",
            tokens_text(context.used)
        ),
    }];
    let parts = context.parts.iter();
    lines.extend(parts.map(|part| line(&part.name, part.tokens)));
    if let Some(limit) = context.limit {
        lines.push(line("Free", limit.saturating_sub(context.used)));
    }
    lines.push("/compact replaces the conversation with a summary.".into());
    lines.join("\n")
}

fn tokens_text(tokens: u64) -> String {
    match tokens {
        0..1_000 => tokens.to_string(),
        1_000..10_000 => format!("{:.1}K", tokens as f64 / 1_000.0),
        10_000..1_000_000 => format!("{}K", tokens / 1_000),
        _ => format!("{:.1}M", tokens as f64 / 1_000_000.0),
    }
}

/// Marks lines that are not part of the conversation.
pub fn beside(lines: Vec<Line>) -> Vec<Line> {
    let mark = |mut line: Line| {
        let mut marked = Line::new("│ ", color(Color::Magenta));
        marked.0.append(&mut line.0);
        marked
    };
    let mut lines: Vec<_> = lines.into_iter().map(mark).collect();
    lines.push(Line::default());
    lines
}

pub fn notice(level: NoticeLevel, message: &str, width: usize) -> Vec<Line> {
    let (mark, style) = match level {
        NoticeLevel::Info => ("", dim()),
        NoticeLevel::Warning => ("Warning: ", color(Color::Yellow)),
        NoticeLevel::Error => ("Error: ", color(Color::Red)),
    };
    let message = format!("{mark}{}", text::printable(message));
    let lines = message.split('\n').map(|line| Line::new(line, style));
    wrap_all(lines.collect(), width, "  ")
}

fn title(tool: &str, title: &str) -> String {
    let title = match title.is_empty() {
        true => tool,
        false => title,
    };
    text::printable(title)
}

pub fn running(tool: &str, name: &str, output: &str, width: usize) -> Vec<Line> {
    let name = text::shorten(&title(tool, name), width.saturating_sub(2));
    let mut lines = vec![Line::new("○ ", color(Color::Yellow)).add(name, plain())];
    let output = text::plain_output(output);
    let last: Vec<_> = output.trim_end().lines().rev().take(3).collect();
    let last = last.into_iter().rev();
    lines.extend(last.map(|line| Line::new(format!("  {line}"), dim())));
    lines
}

/// The line about an agent that works now.
pub fn working_agent(
    agent: &AgentInfo,
    activity: &str,
    asks: bool,
    elapsed: Duration,
    width: usize,
) -> Line {
    let doing = match (asks, agent.state, activity) {
        (true, ..) => "waits for your answer",
        (_, AgentState::Waiting, _) => "waits for its turn",
        (.., "") => "starting",
        (.., activity) => activity,
    };
    let doing = format!("{doing}, {}", text::duration(elapsed));
    let name = text::printable(&agent.name);
    let room = width.saturating_sub(text::width(&name) + 6);
    Line::new("◆ ", color(Color::Magenta))
        .add(name, plain())
        .add(
            format!("  {}", text::shorten(&text::printable(&doing), room)),
            dim(),
        )
}

/// One entry of the list of agents.
pub fn agent_summary(agent: &AgentInfo) -> String {
    let more = if agent.cost_incomplete { "+" } else { "" };
    let model = agent.model.as_ref();
    let model = model.map_or(String::new(), |model| format!(" on {model}"));
    format!(
        "{} ({}{model}, {})  ${:.2}{more}, {} tokens out\n    {}",
        agent.name,
        agent.kind,
        agent.state.as_str(),
        agent.cost_usd,
        agent.usage.output,
        text::shorten(&agent.task, 100)
    )
}

pub struct ToolCall<'a> {
    pub tool: &'a str,
    pub title: &'a str,
    pub status: ToolStatus,
    pub output: &'a str,
    pub diff: Option<&'a str>,
    /// Whether the user has already seen the whole command or diff.
    pub was_shown: bool,
}

pub fn tool(call: &ToolCall, width: usize) -> Vec<Line> {
    let (shade, note) = match call.status {
        ToolStatus::Running | ToolStatus::Succeeded => (Color::Green, ""),
        ToolStatus::Failed => (Color::Red, " (failed)"),
        ToolStatus::Denied => (Color::Red, " (not allowed)"),
        ToolStatus::Cancelled => (Color::Yellow, " (stopped)"),
    };
    let name = title(call.tool, call.title);
    let name = match call.was_shown {
        true => text::shorten(&name, width.saturating_sub(16)),
        false => name,
    };
    let mut lines: Vec<_> = name
        .split('\n')
        .enumerate()
        .map(|(index, line)| {
            let mark = if index == 0 { "● " } else { "  " };
            Line::new(mark, color(shade)).add(line, plain())
        })
        .collect();
    if let Some(last) = lines.last_mut() {
        *last = std::mem::take(last).add(note, color(shade));
    }
    let mut lines = wrap_all(lines, width, "  ");
    let succeeded = call.status == ToolStatus::Succeeded;
    match call.diff.filter(|_| succeeded) {
        Some(_) if call.was_shown => {}
        Some(changes) => lines.extend(cut(diff(changes, width), DIFF_LINES)),
        None if succeeded && call.tool == "update_tasks" => {
            let list = text::printable(call.output);
            let list = list.lines().map(|line| {
                let style = if line.starts_with('✓') {
                    dim()
                } else {
                    plain()
                };
                Line::new(format!("  {line}"), style)
            });
            lines.extend(wrap_all(list.collect(), width, "    "));
        }
        None if succeeded && call.tool == "report_findings" => {
            let list = text::printable(call.output);
            let list = list.lines().map(|line| {
                let style = if line.starts_with(' ') {
                    dim()
                } else {
                    plain()
                };
                Line::new(format!("  {line}"), style)
            });
            lines.extend(wrap_all(list.collect(), width, "     "));
        }
        // What was read is not interesting, unlike what a command printed.
        None if succeeded && !matches!(call.tool, "shell" | "background_output") => {}
        None => {
            let output = text::plain_output(call.output);
            let output: Vec<_> = output
                .trim_end()
                .lines()
                .map(|line| Line::new(format!("  {line}"), dim()))
                .collect();
            let hidden = output.len().saturating_sub(OUTPUT_LINES);
            if hidden > 0 {
                lines.push(Line::new(format!("  … {hidden} more lines"), dim()));
            }
            // The end of the output usually says how it went.
            lines.extend(wrap_all(output[hidden..].to_vec(), width, "  "));
        }
    }
    lines
}

fn cut(mut lines: Vec<Line>, max: usize) -> Vec<Line> {
    let hidden = lines.len().saturating_sub(max);
    if hidden > 0 {
        lines.truncate(max);
        lines.push(Line::new(format!("  … {hidden} more lines"), dim()));
    }
    lines
}

fn diff(changes: &str, width: usize) -> Vec<Line> {
    let changes = text::printable(changes);
    let lines = changes.lines().map(|line| {
        let style = match line.as_bytes().first() {
            Some(b'+') => color(Color::Green),
            Some(b'-') => color(Color::Red),
            Some(b'@') => color(Color::Cyan),
            _ => dim(),
        };
        Line::new(format!("  {line}"), style)
    });
    wrap_all(lines.collect(), width, "    ")
}

/// Everything that the user has to see before they can answer. It is never shortened.
pub fn approval(approval: &Approval, width: usize) -> Vec<Line> {
    let mark = Line::new("? ", color(Color::Yellow));
    if approval.detail == approval.title {
        let lines = mark.add(text::printable(&approval.title), plain().bold());
        return wrap_all(vec![lines], width, "  ");
    }
    if approval.tool == "present_plan" {
        let mut lines = vec![mark.add("The plan:", plain().bold()), Line::default()];
        lines.extend(markdown::render(&approval.detail, width));
        return lines;
    }
    if !approval.choices.is_empty() {
        let detail = text::printable(&approval.detail);
        let mut lines = detail.split('\n');
        let mut shown = vec![mark.add(lines.next().unwrap_or_default(), plain().bold())];
        shown.extend(lines.map(|line| Line::new(format!("  {line}"), plain())));
        return wrap_all(shown, width, "  ");
    }
    if approval.tool == "shell" {
        let detail = text::printable(&approval.detail);
        let mut lines = vec![mark.add("Run this command:", plain())];
        let style = plain().bold();
        lines.extend(
            detail
                .split('\n')
                .map(|l| Line::new(format!("  {l}"), style)),
        );
        return wrap_all(lines, width, "  ");
    }
    let mut lines = wrap_all(
        vec![mark.add(text::printable(&approval.title), plain().bold())],
        width,
        "  ",
    );
    lines.extend(diff(&approval.detail, width));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use pony_protocol::daemon::ContextPart;

    fn text(lines: &[Line]) -> Vec<String> {
        lines.iter().map(Line::text).collect()
    }

    #[test]
    fn long_output_is_cut_and_a_failure_is_named() {
        let output: String = (1..=9).map(|n| format!("line {n}\n")).collect();
        let call = ToolCall {
            tool: "shell",
            title: "make",
            status: ToolStatus::Failed,
            output: &output,
            diff: None,
            was_shown: false,
        };
        let lines = text(&tool(&call, 80));
        assert_eq!(lines[0], "● make (failed)");
        assert_eq!(lines[1], "  … 3 more lines");
        assert_eq!(lines.last().unwrap(), "  line 9");
    }

    #[test]
    fn the_end_of_a_background_command_is_shown() {
        let mut job = JobOutput {
            text: (1..=50).map(|n| format!("line {n}\n")).collect(),
            printed: 400,
            is_cut: false,
            end: None,
        };
        let shown = output(&job);
        assert!(shown.starts_with("(only the end)\nline 11\n"), "{shown}");
        assert!(shown.ends_with("line 50\n(still running)"));
        job.text.clear();
        job.end = Some("exit code 1".into());
        assert_eq!(output(&job), "It has printed nothing yet.\n(exit code 1)");
    }

    #[test]
    fn the_parts_of_the_context_have_bars() {
        let shown = context(&ContextUse {
            used: 8_000,
            limit: Some(32_000),
            parts: vec![ContextPart {
                name: "Tools".into(),
                tokens: 8_000,
            }],
        });
        let lines: Vec<_> = shown.lines().collect();
        assert!(lines[0].starts_with("8.0K of 32K tokens are used (25%)"));
        assert_eq!(lines[1], "█████░░░░░░░░░░░░░░░    8.0K  Tools");
        assert_eq!(lines[2], "███████████████░░░░░     24K  Free");
    }

    #[test]
    fn an_approval_shows_everything_and_hides_nothing() {
        let command = format!("echo {}\nrm\u{202e} -rf x\u{1b}[8m", "long ".repeat(50));
        let request = Approval {
            id: String::new(),
            item_id: String::new(),
            tool: "shell".into(),
            title: "echo".into(),
            detail: command,
            reason: String::new(),
            session_scope: None,
            choices: Vec::new(),
            agent: None,
        };
        let shown = text(&approval(&request, 40)).join(" ");
        assert_eq!(shown.matches("long").count(), 50);
        assert!(shown.contains("rm\\u{202e} -rf x\\u{1b}[8m"));
    }
}
