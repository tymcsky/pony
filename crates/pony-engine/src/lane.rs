//! Takes turns at a model's server.
//!
//! A server on the user's own computer often works on one request at a time, and has to read a
//! conversation again when it changes to another one. So the agents that share such a server wait
//! for each other here. After a reply with tool calls, the server is kept free for the same agent
//! for a moment, because most calls take less time than changing to another conversation. During a
//! longer call, such as a build, somebody else gets it.

use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use tokio::{
    sync::{Notify, OwnedMutexGuard},
    time::Instant,
};

/// How long the server is kept free for the agent that used it last.
const KEEP: Duration = Duration::from_millis(1500);
/// How many requests in a row one agent can make while others wait.
const MAX_IN_A_ROW: u32 = 12;

/// The way to one server. Everyone who uses the server has to share it.
#[derive(Debug, Default)]
pub struct Lane {
    state: Mutex<State>,
    changed: Notify,
    checks: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Debug, Default)]
struct State {
    /// The number of requests at the same time that the user set.
    fixed: Option<usize>,
    /// `None` if there is no limit.
    limit: Option<usize>,
    running: usize,
    /// How many agents work with this server.
    agents: usize,
    kept: Vec<Kept>,
    waiting: Vec<Waiting>,
    next: u64,
}

/// A place that is kept free for `thread`.
#[derive(Debug)]
struct Kept {
    thread: String,
    until: Instant,
    in_a_row: u32,
}

#[derive(Debug)]
struct Waiting {
    number: u64,
    thread: String,
    first: bool,
}

/// The right to make one request. Dropping it lets the next one go.
#[derive(Debug)]
pub struct Permit {
    lane: Arc<Lane>,
    thread: String,
    in_a_row: u32,
    counted: bool,
}

/// The right of an agent to work with the server. Dropping it lets the next one begin.
#[derive(Debug)]
pub struct Place(Arc<Lane>);

/// Takes its place in the queue back when it is dropped.
struct Ticket<'a> {
    lane: &'a Lane,
    number: u64,
}

impl Lane {
    /// `limit` wins over what the server says about itself.
    pub fn new(limit: Option<usize>) -> Self {
        Lane {
            state: Mutex::new(State {
                fixed: limit,
                limit,
                ..State::default()
            }),
            ..Lane::default()
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Takes in how many requests the server works on at once.
    pub fn set_limit(&self, limit: Option<usize>) {
        {
            let mut state = self.state();
            state.limit = state.fixed.or(limit).map(|limit| limit.max(1));
        }
        self.changed.notify_waiters();
    }

    /// How many requests the server works on at once. `None` if that is not known, or has no limit.
    pub fn limit(&self) -> Option<usize> {
        self.state().limit
    }

    /// Takes in what the user set, after the settings have changed.
    pub fn fix_limit(&self, limit: Option<usize>) {
        let changed = std::mem::replace(&mut self.state().fixed, limit) != limit;
        // What the server said about itself stays.
        if changed {
            self.set_limit(limit);
        }
    }

    /// Waits until no other check of a call uses the server. A server keeps as many conversations at
    /// hand as it works on at once, and each check takes the place of one. One after the other, they
    /// all fit in the same place. There is no need to wait if the server has no limit.
    pub async fn check(&self) -> Option<OwnedMutexGuard<()>> {
        self.limit()?;
        Some(self.checks.clone().lock_owned().await)
    }

    /// Waits until fewer agents work than the server takes requests. If more of them took turns, each
    /// would stand still in the middle of its work, and the server would read conversations again.
    pub async fn work(self: &Arc<Self>) -> Place {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            {
                let mut state = self.state();
                if state.limit.is_none_or(|limit| state.agents < limit) {
                    state.agents += 1;
                    return Place(self.clone());
                }
            }
            changed.await;
        }
    }

    /// Waits until `thread` may make a request. The thread that talks with the user goes `first`.
    /// `on_wait` is called once if there is a wait.
    pub async fn enter(
        self: &Arc<Self>,
        thread: &str,
        first: bool,
        on_wait: impl FnOnce(),
    ) -> Permit {
        let number = {
            let mut state = self.state();
            state.next += 1;
            let number = state.next;
            state.waiting.push(Waiting {
                number,
                thread: thread.into(),
                first,
            });
            number
        };
        let ticket = Ticket { lane: self, number };
        let mut on_wait = Some(on_wait);
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let taken = self.state().take(number);
            let until = match taken {
                Ok((in_a_row, counted)) => {
                    drop(ticket);
                    return Permit {
                        lane: self.clone(),
                        thread: thread.into(),
                        in_a_row,
                        counted,
                    };
                }
                Err(until) => until,
            };
            if let Some(on_wait) = on_wait.take() {
                on_wait();
            }
            match until {
                None => changed.await,
                Some(until) => tokio::select! {
                    () = changed => {}
                    () = tokio::time::sleep_until(until) => {}
                },
            }
        }
    }

    /// Waits until nobody uses the server or wants to, for a request that nobody waits for. Whoever
    /// makes it should end it as soon as the server is [`needed`](Lane::needed).
    pub async fn enter_idle(self: &Arc<Self>, thread: &str) -> Permit {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let until = {
                let mut state = self.state();
                let now = Instant::now();
                state.kept.retain(|kept| kept.until > now);
                let counted = state.limit.is_some();
                let busy = state.running + state.waiting.len() + state.kept.len() > 0;
                if !counted || !busy {
                    state.running += usize::from(counted);
                    return Permit {
                        lane: self.clone(),
                        thread: thread.into(),
                        in_a_row: 1,
                        counted,
                    };
                }
                state.kept.iter().map(|kept| kept.until).min()
            };
            match until {
                None => changed.await,
                Some(until) => tokio::select! {
                    () = changed => {}
                    () = tokio::time::sleep_until(until) => {}
                },
            }
        }
    }

    /// Waits until somebody uses the server besides the one that asks, or wants to. This also counts
    /// if there is a place for both, because they would slow each other down. It never happens with
    /// a server that has no limit.
    pub async fn needed(&self) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            {
                let state = self.state();
                if state.limit.is_some() && (state.running > 1 || !state.waiting.is_empty()) {
                    return;
                }
            }
            changed.await;
        }
    }
}

impl State {
    /// Lets the one with this number go if it is its turn. Returns how many requests in a row this
    /// is, and whether it counts. The error says when to look again, if nothing changes before.
    fn take(&mut self, number: u64) -> Result<(u32, bool), Option<Instant>> {
        let Some(limit) = self.limit else {
            return Ok((1, false));
        };
        let now = Instant::now();
        self.kept.retain(|kept| kept.until > now);
        let Some(me) = self.waiting.iter().find(|one| one.number == number) else {
            return Err(None);
        };
        let free = limit.saturating_sub(self.running);
        // The user should not have to wait for a place that is only kept.
        let own = self.kept.iter().position(|kept| kept.thread == me.thread);
        let kept_for_others = self.kept.len() - usize::from(own.is_some());
        let before_me = |one: &&Waiting| {
            let has_place = self.kept.iter().any(|kept| kept.thread == one.thread);
            let earlier = (!one.first, one.number) < (!me.first, me.number);
            earlier && (one.first || !has_place)
        };
        let ahead = match own {
            Some(_) if !me.first => self.waiting.iter().filter(|one| one.first).count(),
            _ => self.waiting.iter().filter(before_me).count(),
        };
        let reserved = match me.first || own.is_some() {
            true => 0,
            false => kept_for_others,
        };
        if ahead + reserved >= free {
            return Err(self.kept.iter().map(|kept| kept.until).min());
        }
        let in_a_row = own.map_or(1, |index| self.kept.remove(index).in_a_row + 1);
        // Somebody who goes first can take a place that was kept.
        while self.running + 1 + self.kept.len() > limit && !self.kept.is_empty() {
            self.kept.remove(0);
        }
        self.running += 1;
        Ok((in_a_row, true))
    }
}

impl Permit {
    /// Ends the request, and keeps the place for the next one of the same thread for a moment.
    pub fn keep(self) {
        if !self.counted {
            return;
        }
        let mut state = self.lane.state();
        if self.in_a_row < MAX_IN_A_ROW || state.waiting.is_empty() {
            state.kept.push(Kept {
                thread: self.thread.clone(),
                until: Instant::now() + KEEP,
                in_a_row: self.in_a_row,
            });
        }
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        if self.counted {
            self.lane.state().running -= 1;
            self.lane.changed.notify_waiters();
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.state().agents -= 1;
        self.0.changed.notify_waiters();
    }
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        self.lane
            .state()
            .waiting
            .retain(|w| w.number != self.number);
        self.lane.changed.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn no_more_agents_work_than_the_server_takes() {
        let lane = Arc::new(Lane::new(Some(2)));
        let first = lane.work().await;
        let _second = lane.work().await;
        let wait = Duration::from_secs(1);
        assert!(tokio::time::timeout(wait, lane.work()).await.is_err());
        drop(first);
        lane.work().await;
        // Another server has no such limit.
        let lane = Arc::new(Lane::new(None));
        let _places = [lane.work().await, lane.work().await, lane.work().await];
    }
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    /// Lets the threads ask in this order, and reports who gets a place.
    async fn ask(
        lane: &Arc<Lane>,
        threads: &[(&'static str, bool)],
    ) -> UnboundedReceiver<(&'static str, Permit)> {
        let (sender, receiver) = unbounded_channel();
        for &(thread, first) in threads {
            let (lane, sender) = (lane.clone(), sender.clone());
            tokio::spawn(async move {
                let permit = lane.enter(thread, first, || {}).await;
                let _ = sender.send((thread, permit));
            });
            tokio::task::yield_now().await;
        }
        receiver
    }

    #[tokio::test(start_paused = true)]
    async fn the_user_goes_first_and_the_others_in_order() {
        let lane = Arc::new(Lane::new(Some(1)));
        let busy = lane.enter("a", false, || panic!("it is free")).await;
        let mut next = ask(&lane, &[("b", false), ("c", false), ("main", true)]).await;
        assert!(next.try_recv().is_err());
        drop(busy);
        for expected in ["main", "b", "c"] {
            assert_eq!(next.recv().await.unwrap().0, expected);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_server_stays_with_an_agent_for_a_moment() {
        let lane = Arc::new(Lane::new(Some(1)));
        let start = Instant::now();
        let first = lane.enter("a", false, || {}).await;
        let mut others = ask(&lane, &[("b", false)]).await;
        first.keep();
        // The same agent comes back quickly, so it does not lose its place.
        lane.enter("a", false, || {}).await.keep();
        assert_eq!(start.elapsed(), Duration::ZERO);
        // Then it is busy with something else.
        let (_, b) = others.recv().await.unwrap();
        assert!(start.elapsed() >= KEEP);
        b.keep();
        // The user does not wait for that.
        let now = Instant::now();
        drop(lane.enter("main", true, || {}).await);
        assert_eq!(now.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn nobody_keeps_the_server_for_ever() {
        let lane = Arc::new(Lane::new(Some(1)));
        let mut permit = lane.enter("a", false, || {}).await;
        let mut others = ask(&lane, &[("b", false)]).await;
        for _ in 1..MAX_IN_A_ROW {
            permit.keep();
            permit = lane.enter("a", false, || {}).await;
        }
        permit.keep();
        let again = ask(&lane, &[("a", false)]).await;
        assert_eq!(others.recv().await.unwrap().0, "b");
        drop(again);
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_that_nobody_waits_for_gives_way() {
        let lane = Arc::new(Lane::new(Some(2)));
        let start = Instant::now();
        let busy = lane.enter("a", true, || {}).await;
        let idle = lane.enter_idle("b");
        tokio::pin!(idle);
        // There is a place, but the two would slow each other down.
        assert!(tokio::time::timeout(KEEP, &mut idle).await.is_err());
        busy.keep();
        let idle = idle.await;
        assert!(start.elapsed() >= KEEP * 2);
        assert!(tokio::time::timeout(KEEP, lane.needed()).await.is_err());
        let now = Instant::now();
        let _a = lane.enter("a", true, || panic!("there is a place")).await;
        lane.needed().await;
        drop(idle);
        assert_eq!(now.elapsed(), Duration::ZERO);

        let lane = Arc::new(Lane::new(Some(1)));
        let idle = lane.enter_idle("b").await;
        let mut next = ask(&lane, &[("a", false)]).await;
        lane.needed().await;
        drop(idle);
        assert_eq!(next.recv().await.unwrap().0, "a");
    }

    #[tokio::test(start_paused = true)]
    async fn who_gives_up_does_not_block_the_queue() {
        let lane = Arc::new(Lane::new(None));
        // Without a limit nobody waits.
        let _one = lane.enter("a", false, || panic!()).await;
        let _two = lane.enter("b", false, || panic!()).await;
        lane.set_limit(Some(2));
        let one = lane.enter("a", false, || panic!()).await;
        let two = lane.enter("b", false, || panic!()).await;
        let gone = tokio::time::timeout(KEEP, lane.enter("c", false, || {})).await;
        assert!(gone.is_err());
        let mut next = ask(&lane, &[("d", false)]).await;
        drop(one);
        assert_eq!(next.recv().await.unwrap().0, "d");
        drop(two);
    }
}
