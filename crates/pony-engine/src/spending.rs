//! Limits for what the model costs.
//!
//! A limit pauses the work and asks. Whoever agrees allows the same amount once more.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use time::OffsetDateTime;

/// What may be spent.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CostLimits {
    /// By one session, in dollars.
    pub session: Option<f64>,
    /// By all sessions of a day together.
    pub day: Option<f64>,
}

impl CostLimits {
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }
}

/// What the user allowed on top of the limits, until the session is closed.
#[derive(Clone, Copy, Debug, Default)]
pub struct Raised {
    session: f64,
    /// The day for which the second amount counts.
    day: (Option<time::Date>, f64),
}

/// A limit that is reached.
#[derive(Debug)]
pub struct Reached {
    /// What was spent, and the limit, for the user.
    pub message: String,
    /// What the user can allow in addition.
    pub more: f64,
    is_day: bool,
}

impl Raised {
    pub fn check(&self, limits: &CostLimits, home: &Path, session: f64) -> Option<Reached> {
        if let Some(limit) = limits.session
            && session >= limit + self.session
        {
            let max = limit + self.session;
            return Some(Reached {
                message: format!("the session has cost ${session:.2} and the limit is ${max:.2}"),
                more: limit,
                is_day: false,
            });
        }
        let limit = limits.day?;
        let today = today();
        let raised = match self.day {
            (day, amount) if day == Some(today) => amount,
            _ => 0.0,
        };
        let (spent, max) = (spent(home, today), limit + raised);
        (spent >= max).then(|| Reached {
            message: format!("today has cost ${spent:.2} and the limit for a day is ${max:.2}"),
            more: limit,
            is_day: true,
        })
    }

    pub fn raise(&mut self, reached: &Reached) {
        if !reached.is_day {
            self.session += reached.more;
            return;
        }
        let today = Some(today());
        if self.day.0 != today {
            self.day = (today, 0.0);
        }
        self.day.1 += reached.more;
    }
}

fn today() -> time::Date {
    let now = OffsetDateTime::now_local();
    now.unwrap_or_else(|_| OffsetDateTime::now_utc()).date()
}

fn file(home: &Path, day: time::Date) -> PathBuf {
    home.join("spending").join(format!("{day}.txt"))
}

/// Writes down what a request cost. All of the user's sessions add lines to the same file.
pub fn record(home: &Path, cost: f64) {
    let file = file(home, today());
    let write = || {
        fs::create_dir_all(file.parent().unwrap_or(home))?;
        let mut options = OpenOptions::new();
        let mut open = options.create(true).append(true).open(&file)?;
        open.write_all(format!("{cost:.6}\n").as_bytes())
    };
    // The session's own limit still works without it.
    let _ = write();
}

fn spent(home: &Path, day: time::Date) -> f64 {
    let text = fs::read_to_string(file(home, day)).unwrap_or_default();
    text.lines()
        .filter_map(|line| line.parse::<f64>().ok())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_is_reached_and_can_be_raised() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let limits = CostLimits {
            session: Some(1.0),
            day: Some(2.0),
        };
        let mut raised = Raised::default();
        record(home, 1.5);
        assert!(raised.check(&limits, home, 0.9).is_none());
        let reached = raised.check(&limits, home, 1.5).unwrap();
        raised.raise(&reached);
        assert!(raised.check(&limits, home, 1.5).is_none());
        // Another session spends something too.
        record(home, 0.5);
        let reached = raised.check(&limits, home, 1.5).unwrap();
        assert!(reached.message.contains("today has cost $2.00"));
        raised.raise(&reached);
        assert!(raised.check(&limits, home, 1.5).is_none());
        assert!(raised.check(&limits, home, 2.0).is_some());
    }
}
