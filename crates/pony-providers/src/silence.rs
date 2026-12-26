//! Notices when llama-server keeps back the rest of a call. It passes the input on while the model writes it, but
//! only as far as it can read it. After a stray quote it can read no more, and says nothing until the model ends,
//! which can take thousands of tokens.

use std::time::Duration;

use tokio::time::Instant;

use crate::{ErrorKind, ProviderError};

/// After so many pieces it is clear that the server passes the input on in pieces. Others send it whole, and
/// then it is normal that they say nothing for long.
const MIN_PIECES: u32 = 10;
const MIN_WAIT: Duration = Duration::from_secs(30);
/// How much longer than the longest pause so far one has to be. A slow model also has slow pieces.
const TIMES_LONGER: u32 = 20;

#[derive(Default)]
pub struct Silence {
    pieces: u32,
    longest: Duration,
    last: Option<Instant>,
}

impl Silence {
    /// A piece of a call's input came.
    pub fn piece(&mut self) {
        let now = Instant::now();
        if let Some(last) = self.last.replace(now) {
            self.longest = self.longest.max(now - last);
        }
        self.pieces += 1;
    }

    /// The input is complete.
    pub fn end(&mut self) {
        *self = Self::default();
    }

    /// Waits for what comes next, but not for longer than a server that still passes the input on would take.
    pub async fn wait<T>(&self, next: impl Future<Output = T>) -> Result<T, ProviderError> {
        let Some(last) = self.last.filter(|_| self.pieces >= MIN_PIECES) else {
            return Ok(next.await);
        };
        let until = last + MIN_WAIT.max(self.longest * TIMES_LONGER);
        tokio::time::timeout_at(until, next)
            .await
            .map_err(|_| ProviderError {
                kind: ErrorKind::Connection,
                message: "the server stopped in the middle of a call".into(),
                too_long: false,
                retryable: true,
            })
    }
}

#[cfg(test)]
mod tests {
    use tokio::time::sleep;

    use super::*;

    /// Whether the next piece is still waited for if it takes so long, after pieces that each took one second.
    async fn waits(pieces: u32, seconds: u64) -> bool {
        let mut silence = Silence::default();
        for _ in 0..pieces {
            sleep(Duration::from_secs(1)).await;
            silence.piece();
        }
        let next = sleep(Duration::from_secs(seconds));
        silence.wait(next).await.is_ok()
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_that_stops_in_the_middle_is_noticed() {
        assert!(waits(12, 29).await);
        assert!(!waits(12, 31).await);
        // This server may send the input whole.
        assert!(waits(2, 500).await);
    }

    #[tokio::test(start_paused = true)]
    async fn other_signs_of_life_do_not_count() {
        let mut silence = Silence::default();
        for _ in 0..MIN_PIECES {
            silence.piece();
        }
        let beat = || sleep(Duration::from_secs(20));
        assert!(silence.wait(beat()).await.is_ok());
        assert!(silence.wait(beat()).await.is_err());
        silence.end();
        assert!(silence.wait(sleep(Duration::from_secs(500))).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_model_gets_more_time() {
        let mut silence = Silence::default();
        for _ in 0..MIN_PIECES {
            sleep(Duration::from_secs(5)).await;
            silence.piece();
        }
        let next = |seconds| silence.wait(sleep(Duration::from_secs(seconds)));
        assert!(next(90).await.is_ok());
        assert!(next(20).await.is_err());
    }
}
