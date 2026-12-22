//! Running a command so that everything it started can be stopped.

use std::{io, process::ExitStatus, process::Stdio, time::Duration};

use pony_apps::Group;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::mpsc::{UnboundedSender, unbounded_channel},
    time::{Instant, sleep_until, timeout_at},
};
use tokio_util::sync::CancellationToken;

pub enum End {
    Exited(ExitStatus),
    TimedOut,
    Cancelled,
}

/// Runs a command and sends its output as it arrives. When it returns, no process that the command
/// started is left running, apart from ones that detached on purpose.
pub async fn run(
    command: Command,
    timeout: Duration,
    cancel: &CancellationToken,
    mut on_output: impl FnMut(&[u8]),
) -> io::Result<End> {
    run_with_input(command, None, timeout, cancel, |chunk, _| on_output(chunk)).await
}

/// Like [`run`], and gives the command an input. `on_output` also gets whether the output is error
/// output.
pub async fn run_with_input(
    mut command: Command,
    input: Option<Vec<u8>>,
    timeout: Duration,
    cancel: &CancellationToken,
    mut on_output: impl FnMut(&[u8], bool),
) -> io::Result<End> {
    command
        .stdin(match input {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn()?;
    // Dropping the group kills it, also when this future is dropped halfway.
    let group = Group::new(&child)?;

    let (sender, mut chunks) = unbounded_channel();
    tokio::spawn(forward(child.stdout.take(), false, sender.clone()));
    tokio::spawn(forward(child.stderr.take(), true, sender));
    if let (Some(input), Some(mut pipe)) = (input, child.stdin.take()) {
        // The command may end without reading it.
        tokio::spawn(async move { pipe.write_all(&input).await });
    }

    let deadline = Instant::now() + timeout;
    let end = loop {
        tokio::select! {
            biased;
            () = cancel.cancelled() => break End::Cancelled,
            () = sleep_until(deadline) => break End::TimedOut,
            Some((chunk, is_error)) = chunks.recv() => on_output(&chunk, is_error),
            status = child.wait() => break End::Exited(status?),
        }
    };
    drop(group);
    // Read what is left in the pipes. A detached process could hold them open, so don't wait long.
    let deadline = Instant::now() + Duration::from_millis(500);
    while let Ok(Some((chunk, is_error))) = timeout_at(deadline, chunks.recv()).await {
        on_output(&chunk, is_error);
    }
    if !matches!(end, End::Exited(_)) {
        let _ = child.wait().await;
    }
    Ok(end)
}

async fn forward(
    pipe: Option<impl AsyncRead + Unpin>,
    is_error: bool,
    sender: UnboundedSender<(Vec<u8>, bool)>,
) {
    let Some(mut pipe) = pipe else { return };
    let mut buffer = vec![0; 16 * 1024];
    while let Ok(len @ 1..) = pipe.read(&mut buffer).await {
        if sender.send((buffer[..len].to_vec(), is_error)).is_err() {
            break;
        }
    }
}
