//! Notices when llama-server keeps back the rest of a reply. It passes a call on while the model writes it, but
//! only as far as it can read it. After a stray quote it can read no more, and says nothing until the model ends,
//! which can take thousands of tokens. The quote can also be in front of the first field.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use tokio::time::Instant;

use crate::{ErrorKind, ProviderError};

/// After so many pieces it is clear that the server passes something on in pieces. Others send a call whole, and
/// then it is normal that they say nothing for long.
const MIN_PIECES: u32 = 10;
const MIN_WAIT: Duration = Duration::from_secs(30);
/// How much longer than the longest pause so far one has to be. A slow model also has slow pieces.
const TIMES_LONGER: u32 = 20;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Piece {
    /// Of an answer or of thoughts.
    Text,
    /// Of the input of a call.
    Call,
}

pub struct Silence<'a> {
    /// Whether this server is known to pass calls on in pieces. It stays so for later replies.
    passes_calls: &'a AtomicBool,
    pieces: u32,
    of_call: u32,
    longest: Duration,
    last: Option<Instant>,
}

impl<'a> Silence<'a> {
    pub fn new(passes_calls: &'a AtomicBool) -> Self {
        Silence {
            passes_calls,
            pieces: 0,
            of_call: 0,
            longest: Duration::ZERO,
            last: None,
        }
    }

    pub fn piece(&mut self, piece: Piece) {
        let now = Instant::now();
        if let Some(last) = self.last.replace(now) {
            self.longest = self.longest.max(now - last);
        }
        self.pieces += 1;
        self.of_call = match piece {
            Piece::Call => self.of_call + 1,
            Piece::Text => 0,
        };
        if self.of_call == MIN_PIECES {
            self.passes_calls.store(true, Ordering::Relaxed);
        }
    }

    /// Waits for what comes next, but not for longer than a server that still passes the input on would take.
    pub async fn wait<T>(&self, next: impl Future<Output = T>) -> Result<T, ProviderError> {
        let is_known = self.passes_calls.load(Ordering::Relaxed);
        let Some(last) = self.last.filter(|_| is_known && self.pieces >= MIN_PIECES) else {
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
    async fn waits(passes_calls: bool, piece: Piece, pieces: u32, seconds: u64) -> bool {
        let passes_calls = AtomicBool::new(passes_calls);
        let mut silence = Silence::new(&passes_calls);
        for _ in 0..pieces {
            sleep(Duration::from_secs(1)).await;
            silence.piece(piece);
        }
        let next = sleep(Duration::from_secs(seconds));
        silence.wait(next).await.is_ok()
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_that_stops_in_the_middle_is_noticed() {
        assert!(waits(false, Piece::Call, 12, 29).await);
        assert!(!waits(false, Piece::Call, 12, 31).await);
        // This server may send the input whole.
        assert!(waits(false, Piece::Call, 2, 500).await);
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_that_never_begins_is_noticed_if_others_did() {
        assert!(waits(true, Piece::Text, 12, 29).await);
        assert!(!waits(true, Piece::Text, 12, 31).await);
        assert!(waits(false, Piece::Text, 12, 500).await);
        // It may still read the conversation.
        assert!(waits(true, Piece::Text, 0, 500).await);
    }

    #[tokio::test(start_paused = true)]
    async fn other_signs_of_life_do_not_count() {
        let passes_calls = AtomicBool::new(false);
        let mut silence = Silence::new(&passes_calls);
        for _ in 0..MIN_PIECES {
            silence.piece(Piece::Call);
        }
        let beat = || sleep(Duration::from_secs(20));
        assert!(silence.wait(beat()).await.is_ok());
        assert!(silence.wait(beat()).await.is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_model_gets_more_time() {
        let passes_calls = AtomicBool::new(false);
        let mut silence = Silence::new(&passes_calls);
        for _ in 0..MIN_PIECES {
            sleep(Duration::from_secs(5)).await;
            silence.piece(Piece::Call);
        }
        let next = |seconds| silence.wait(sleep(Duration::from_secs(seconds)));
        assert!(next(90).await.is_ok());
        assert!(next(20).await.is_err());
    }
}
