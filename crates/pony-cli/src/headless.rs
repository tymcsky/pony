//! `pony -p`: one prompt, one answer, for scripts.

use std::{
    io::{self, IsTerminal, Read, Write},
    process::ExitCode,
};

use anyhow::bail;
use clap::ValueEnum;
use pony_engine::Approvals;
use pony_protocol::{Command, Event, EventEnvelope, ItemKind, NoticeLevel, TurnStatus};
use pony_tools::Attached;
use serde_json::json;

use crate::{setup::Session, text};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    /// The answer
    #[default]
    Text,
    /// One JSON object with the answer, the usage and the cost
    Json,
    /// Every event as a line of JSON
    StreamJson,
}

/// Joins the prompt with what is piped in.
pub fn read_prompt(prompt: &str) -> anyhow::Result<String> {
    let mut piped = String::new();
    if !io::stdin().is_terminal() {
        io::stdin().read_to_string(&mut piped)?;
    }
    let parts = [prompt.trim(), piped.trim()];
    let parts: Vec<_> = parts.into_iter().filter(|part| !part.is_empty()).collect();
    if parts.is_empty() {
        bail!("the prompt is empty");
    }
    Ok(parts.join("\n\n"))
}

pub async fn run(
    session: Session,
    prompt: String,
    attached: Attached,
    output: OutputFormat,
) -> anyhow::Result<ExitCode> {
    let thread = session.start(Approvals::Decline)?;
    for warning in &session.settings.warnings {
        eprintln!("warning: {warning}");
    }
    let (mut missed, mut events) = thread.subscribe(0);
    // The older events of a resumed session were already reported.
    let start = |envelope: &EventEnvelope| matches!(envelope.event, Event::ThreadStarted { .. });
    missed.drain(..missed.iter().rposition(start).unwrap_or(0));
    thread.send(Command::SendMessage {
        text: prompt,
        images: attached.images,
        files: attached.files,
    });

    let mut missed = missed.into_iter();
    let mut answer = String::new();
    let mut interrupted = false;
    let (status, usage, cost_usd) = loop {
        let envelope = match missed.next() {
            Some(envelope) => envelope,
            None => tokio::select! {
                Some(envelope) = events.recv() => envelope,
                _ = tokio::signal::ctrl_c() => {
                    if interrupted {
                        return Ok(ExitCode::from(130));
                    }
                    interrupted = true;
                    thread.send(Command::Interrupt);
                    continue;
                }
            },
        };
        if output == OutputFormat::StreamJson {
            print_line(&serde_json::to_string(&envelope)?)?;
        }
        match envelope.event {
            Event::Notice { level, message } if level != NoticeLevel::Info => {
                eprintln!("{}", text::printable(&message));
            }
            Event::ItemCompleted { item } => {
                if let ItemKind::AgentMessage { text } = item.kind {
                    answer = text;
                }
            }
            Event::TurnCompleted {
                status,
                usage,
                cost_usd,
                ..
            } => break (status, usage, cost_usd),
            _ => {}
        }
    };
    match output {
        OutputFormat::Text if answer.is_empty() => {}
        OutputFormat::Text if io::stdout().is_terminal() => print_line(&text::printable(&answer))?,
        OutputFormat::Text => print_line(&answer)?,
        OutputFormat::Json => print_line(&serde_json::to_string(&json!({
            "session_id": thread.id(),
            "status": status,
            "answer": answer,
            "usage": usage,
            "cost_usd": cost_usd,
        }))?)?,
        OutputFormat::StreamJson => {}
    }
    let id = thread.id().to_owned();
    thread.close().await;
    if session.leave_copy(&id).await {
        eprintln!(
            "The changes are in {}. To bring them into the project, use /merge in: pony --resume {id}",
            session.root().display()
        );
    }
    session.mcp.close().await;
    Ok(match status {
        TurnStatus::Completed => ExitCode::SUCCESS,
        TurnStatus::Interrupted => ExitCode::from(130),
        TurnStatus::Failed { .. } => ExitCode::FAILURE,
    })
}

fn print_line(line: &str) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{line}")?;
    stdout.flush()
}
