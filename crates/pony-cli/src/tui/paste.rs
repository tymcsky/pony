//! Tells an Enter that was pasted from one that sends the message.
//!
//! Windows sends pasted text as key presses.

use std::{io, time::Duration};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind};
use futures_util::{Stream, StreamExt};
use tokio::time::timeout;

/// Keys that arrive faster than this were pasted.
const GAP: Duration = Duration::from_millis(8);

/// Looks at what directly follows an Enter. If that is more text, the Enter belongs to a paste, and
/// must not send half of it. The answer is then how many lines were ended, and the key after them.
pub async fn after_enter(
    input: &mut (impl Stream<Item = io::Result<Event>> + Unpin),
) -> io::Result<Option<(usize, KeyEvent)>> {
    let mut lines = 1;
    while let Ok(Some(next)) = timeout(GAP, input.next()).await {
        match next? {
            Event::Key(key) if key.kind == KeyEventKind::Release => {}
            // An empty line in the text, or the end of it.
            Event::Key(key) if key.code == KeyCode::Enter => lines += 1,
            Event::Key(key) => return Ok(Some((lines, key))),
            _ => break,
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use crossterm::event::KeyModifiers;
    use futures_util::stream;

    use super::*;

    async fn follows(codes: &[KeyCode]) -> Option<(usize, KeyCode)> {
        let keys = codes.iter().flat_map(|code| {
            [KeyEventKind::Press, KeyEventKind::Release].map(|kind| {
                let key = KeyEvent::new_with_kind(*code, KeyModifiers::NONE, kind);
                Ok(Event::Key(key))
            })
        });
        // Nothing more comes, but the keyboard is still there.
        let mut input = stream::iter(keys).chain(stream::pending());
        let found = after_enter(&mut input).await.unwrap();
        found.map(|(lines, key)| (lines, key.code))
    }

    #[tokio::test]
    async fn an_empty_line_in_a_paste_does_not_send_it() {
        let a = KeyCode::Char('a');
        assert_eq!(follows(&[a]).await, Some((1, a)));
        assert_eq!(follows(&[KeyCode::Enter, a]).await, Some((2, a)));
        assert_eq!(follows(&[]).await, None);
        assert_eq!(follows(&[KeyCode::Enter]).await, None);
    }
}
