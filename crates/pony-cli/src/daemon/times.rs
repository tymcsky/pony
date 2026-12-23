//! When a scheduled task runs next, in the time of this computer.

use jiff::{
    Timestamp, ToSpan, ZonedDateTime,
    civil::{DateTime, Time, Weekday},
    tz::TimeZone,
};
use pony_protocol::daemon::{Day, When};

/// More often would only be work that never ends.
pub const MIN_MINUTES: u32 = 5;
const MAX_MINUTES: u32 = 60 * 24 * 366;

fn weekday(day: Day) -> Weekday {
    match day {
        Day::Mon => Weekday::Monday,
        Day::Tue => Weekday::Tuesday,
        Day::Wed => Weekday::Wednesday,
        Day::Thu => Weekday::Thursday,
        Day::Fri => Weekday::Friday,
        Day::Sat => Weekday::Saturday,
        Day::Sun => Weekday::Sunday,
    }
}

fn read_time(text: &str) -> Result<Time, String> {
    let time = Time::strptime("%H:%M", text);
    time.map_err(|_| format!("{text} is not a time of day, such as 09:00."))
}

fn read_moment(text: &str) -> Result<DateTime, String> {
    let moment = DateTime::strptime("%Y-%m-%dT%H:%M", text);
    moment.map_err(|_| format!("{text} is not a day and a time, such as 2026-12-24T09:00."))
}

pub fn check(when: &When) -> Result<(), String> {
    match when {
        When::Once { at } => read_moment(at).map(drop),
        When::Daily { time, .. } => read_time(time).map(drop),
        When::Every { minutes } if (MIN_MINUTES..=MAX_MINUTES).contains(minutes) => Ok(()),
        When::Every { .. } => Err(format!(
            "A task can run every {MIN_MINUTES} minutes at most, and once a year at least."
        )),
    }
}

/// The first time after `after`. `start_ms` is from when on the minutes of [`When::Every`] count.
pub fn next(when: &When, start_ms: u64, after_ms: u64, zone: &TimeZone) -> Option<u64> {
    let after = Timestamp::from_millisecond(after_ms.try_into().ok()?).ok()?;
    // The clock leaves out an hour once a year. A time in it moves to after the gap.
    let at = |moment: DateTime| moment.to_zoned_datetime(zone.clone()).ok();
    let later = |moment: &ZonedDateTime| moment.timestamp() > after;
    let found = match when {
        When::Once { at: moment } => at(read_moment(moment).ok()?).filter(later),
        When::Daily { time, days } => {
            let time = read_time(time).ok()?;
            let today = after.to_zoned_datetime(zone.clone()).date();
            let dates = (0..=7).filter_map(|days| today.checked_add(days.days()).ok());
            let mut dates = dates.filter(|date| {
                days.is_empty() || days.iter().any(|day| weekday(*day) == date.weekday())
            });
            dates.find_map(|date| at(date.to_datetime(time)).filter(later))
        }
        When::Every { minutes } => {
            let step = u64::from(*minutes) * 60_000;
            let passed = after_ms.saturating_sub(start_ms) / step.max(1);
            return Some(start_ms + (passed + 1) * step);
        }
    };
    found?.timestamp().as_millisecond().try_into().ok()
}

/// A time, as a person says it: `today 09:00`, `tomorrow 09:00`, or with the day.
pub fn describe(at_ms: u64) -> String {
    let zone = TimeZone::system();
    let read = |ms: u64| Timestamp::from_millisecond(ms.try_into().ok()?).ok();
    let Some(at) = read(at_ms).map(|at| at.to_zoned_datetime(zone.clone())) else {
        return String::new();
    };
    let today = Timestamp::now().to_zoned_datetime(zone).date();
    let days = at
        .date()
        .since(today)
        .map_or(i32::MAX, |span| span.get_days());
    match days {
        -1 => at.strftime("yesterday %H:%M"),
        0 => at.strftime("today %H:%M"),
        1 => at.strftime("tomorrow %H:%M"),
        _ => at.strftime("%a %Y-%m-%d %H:%M"),
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(text: &str) -> u64 {
        let at: ZonedDateTime = text.parse().unwrap();
        at.timestamp().as_millisecond().try_into().unwrap()
    }

    fn after(when: &When, text: &str) -> Option<String> {
        let zone = TimeZone::get("Europe/Berlin").unwrap();
        let next = next(when, ms(text), ms(text), &zone)?;
        let next = Timestamp::from_millisecond(next.try_into().unwrap()).unwrap();
        let next = next.to_zoned_datetime(zone);
        Some(next.strftime("%a %Y-%m-%d %H:%M").to_string())
    }

    #[test]
    fn a_task_runs_at_its_time_of_day() {
        let mut daily = When::Daily {
            time: "09:00".into(),
            days: Vec::new(),
        };
        let next = |when: &When, text: &str| after(when, &format!("{text}[Europe/Berlin]"));
        let found = next(&daily, "2026-12-23T08:59");
        assert_eq!(found.unwrap(), "Wed 2026-12-23 09:00");
        let found = next(&daily, "2026-12-23T09:00");
        assert_eq!(found.unwrap(), "Thu 2026-12-24 09:00");
        daily = When::Daily {
            time: "09:00".into(),
            days: vec![Day::Mon, Day::Wed],
        };
        let found = next(&daily, "2026-12-23T10:00");
        assert_eq!(found.unwrap(), "Mon 2026-12-28 09:00");
        // The same day a week later.
        daily = When::Daily {
            time: "09:00".into(),
            days: vec![Day::Wed],
        };
        let found = next(&daily, "2026-12-23T10:00");
        assert_eq!(found.unwrap(), "Wed 2026-12-30 09:00");
    }

    #[test]
    fn a_change_of_the_clock_does_not_lose_a_run() {
        let next = |text: &str| {
            let when = When::Daily {
                time: "02:30".into(),
                days: Vec::new(),
            };
            after(&when, &format!("{text}[Europe/Berlin]")).unwrap()
        };
        assert_eq!(next("2026-03-28T12:00"), "Sun 2026-03-29 03:30");
        assert_eq!(next("2026-03-29T12:00"), "Mon 2026-03-30 02:30");
        // This hour comes twice, and the task runs in the first one.
        assert_eq!(next("2026-10-24T12:00"), "Sun 2026-10-25 02:30");
        assert_eq!(next("2026-10-25T12:00"), "Mon 2026-10-26 02:30");
    }

    #[test]
    fn once_and_every_so_often() {
        let once = When::Once {
            at: "2026-12-24T09:00".into(),
        };
        let found = after(&once, "2026-12-23T08:00[Europe/Berlin]");
        assert_eq!(found.unwrap(), "Thu 2026-12-24 09:00");
        assert_eq!(after(&once, "2026-12-24T09:00[Europe/Berlin]"), None);
        let every = When::Every { minutes: 30 };
        let minutes = |count: u64| count * 60_000;
        let next = |after| next(&every, minutes(10), after, &TimeZone::UTC).unwrap();
        assert_eq!(next(minutes(10)), minutes(40));
        assert_eq!(next(minutes(39)), minutes(40));
        assert_eq!(next(minutes(40)), minutes(70));
        assert_eq!(next(minutes(200)), minutes(220));
    }

    #[test]
    fn wrong_times_are_refused() {
        let daily = |time: &str| When::Daily {
            time: time.into(),
            days: Vec::new(),
        };
        assert!(check(&daily("09:00")).is_ok());
        for wrong in ["", "9", "25:00", "09:00:00x"] {
            assert!(check(&daily(wrong)).is_err(), "{wrong}");
        }
        let at = "2026-02-30T09:00".into();
        assert!(check(&When::Once { at }).is_err());
        for minutes in [0, 1, u32::MAX] {
            assert!(check(&When::Every { minutes }).is_err());
        }
    }
}
