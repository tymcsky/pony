//! Waits for a command that the model wants the result of. One that takes too long is not stopped, but
//! handed over, because a build would otherwise lose all of its work.

use std::{io, time::Duration};

use tokio::{process::Command, time::sleep};
use tokio_util::sync::CancellationToken;

use crate::{
    Running,
    process::{self, End, Live},
};

/// Output beyond this is not even kept in memory.
const MAX_KEPT_BYTES: usize = 8 * 1024 * 1024;

pub enum Waited {
    Ended(End),
    /// The time is up. The command goes on until the token of [`wait`] ends it.
    StillRuns(Live),
}

/// What a command printed while somebody waited for it.
#[derive(Default)]
pub struct Printed {
    pub kept: Vec<u8>,
    pub dropped: usize,
}

impl Printed {
    fn add(&mut self, chunk: &[u8], running: &Running) {
        if self.kept.len() + chunk.len() > MAX_KEPT_BYTES {
            self.dropped += chunk.len();
            return;
        }
        self.kept.extend_from_slice(chunk);
        // Nobody may be listening any more.
        let _ = running
            .output
            .send(String::from_utf8_lossy(chunk).into_owned());
    }
}

/// Runs a command for at most `limit`. It ends with `cancel`, and also if nobody waits for this any
/// more.
pub async fn wait(
    command: Command,
    limit: Duration,
    cancel: &CancellationToken,
    running: &Running,
) -> io::Result<(Waited, Printed)> {
    let guard = cancel.clone().drop_guard();
    let mut live = process::start(command, cancel.clone());
    let mut printed = Printed::default();
    let time_is_up = sleep(limit);
    tokio::pin!(time_is_up);
    loop {
        tokio::select! {
            biased;
            () = running.cancel.cancelled(), if !cancel.is_cancelled() => cancel.cancel(),
            () = &mut time_is_up, if !cancel.is_cancelled() => {
                guard.disarm();
                return Ok((Waited::StillRuns(live), printed));
            }
            chunk = live.output.recv() => match chunk {
                Some(chunk) => printed.add(&chunk, running),
                None => break,
            },
        }
    }
    let end = live.end.await.map_err(io::Error::from)??;
    Ok((Waited::Ended(end), printed))
}
