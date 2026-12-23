use std::sync::{Mutex, MutexGuard};

use pony_protocol::{Event, EventEnvelope, NoticeLevel, model::Message, now_ms};
use pony_store::{SessionWriter, StoreError};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// Some events are not saved, and nobody knows how many there were when a session is loaded again.
/// A client that has seen them would take events with the same numbers for old ones.
const UNSAVED: u64 = 1_000_000;

/// Numbers events, saves them, and hands them to every subscriber.
pub struct Hub {
    thread_id: String,
    state: Mutex<State>,
}

struct State {
    last_seq: u64,
    log: Vec<EventEnvelope>,
    subscribers: Vec<UnboundedSender<EventEnvelope>>,
    writer: SessionWriter,
    write_failed: bool,
}

impl Hub {
    pub fn new(thread_id: String, log: Vec<EventEnvelope>, writer: SessionWriter) -> Self {
        Hub {
            thread_id,
            state: Mutex::new(State {
                last_seq: log.last().map_or(0, |event| event.seq + UNSAVED),
                log,
                subscribers: Vec::new(),
                writer,
                write_failed: false,
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    pub fn emit(&self, event: Event) {
        let mut state = self.state();
        self.publish(&mut state, event);
    }

    fn publish(&self, state: &mut State, event: Event) {
        state.last_seq += 1;
        let envelope = EventEnvelope {
            thread_id: self.thread_id.clone(),
            seq: state.last_seq,
            at_ms: now_ms(),
            event,
        };
        let failure = match envelope.event.is_durable() {
            true => state.writer.event(&envelope).err(),
            false => None,
        };
        if envelope.event.is_durable() {
            state.log.push(envelope.clone());
        }
        let deliver = |to: &UnboundedSender<_>| to.send(envelope.clone()).is_ok();
        state.subscribers.retain(deliver);
        if let Some(error) = failure
            && !std::mem::replace(&mut state.write_failed, true)
        {
            let message = format!("This session is no longer being saved: {error}");
            let level = NoticeLevel::Error;
            self.publish(state, Event::Notice { level, message });
        }
    }

    pub fn notice(&self, level: NoticeLevel, message: impl Into<String>) {
        let message = message.into();
        self.emit(Event::Notice { level, message });
    }

    pub fn save(&self, message: &Message) -> Result<(), StoreError> {
        self.state().writer.message(message)
    }

    /// Returns the messages from before the turn.
    pub fn go_back(&self, turn_id: &str) -> Result<Vec<Message>, StoreError> {
        self.state().writer.go_back(turn_id)
    }

    pub fn compact(&self, message: &Message) -> Result<(), StoreError> {
        self.state().writer.compact(message)
    }

    pub fn for_each(&self, mut visit: impl FnMut(&Event)) {
        for envelope in &self.state().log {
            visit(&envelope.event);
        }
    }

    /// How many follow the events now.
    pub fn subscribers(&self) -> usize {
        let state = self.state();
        let open = state.subscribers.iter().filter(|to| !to.is_closed());
        open.count()
    }

    pub fn subscribe(&self, after: u64) -> (Vec<EventEnvelope>, UnboundedReceiver<EventEnvelope>) {
        let mut state = self.state();
        let (sender, receiver) = unbounded_channel();
        state.subscribers.push(sender);
        let missed = state.log.iter().filter(|event| event.seq > after);
        (missed.cloned().collect(), receiver)
    }
}
