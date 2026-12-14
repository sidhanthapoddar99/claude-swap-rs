//! When to ask models.dev again: weekly, sooner for a model with no price,
//! and after a failure.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Result;
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};

use crate::fsx;

pub const REFRESH: TimeDelta = TimeDelta::days(7);
/// A model not found for this long is no longer searched for on its own.
const GIVE_UP: TimeDelta = TimeDelta::days(7);
/// The wait after the first, second, third and every later miss.
const WAITS: [TimeDelta; 4] = [
    TimeDelta::hours(3),
    TimeDelta::hours(6),
    TimeDelta::hours(12),
    TimeDelta::hours(24),
];
/// The same after a download that failed, which says nothing about a model.
const RETRIES: [TimeDelta; 4] = [
    TimeDelta::minutes(10),
    TimeDelta::minutes(30),
    TimeDelta::hours(1),
    TimeDelta::hours(3),
];

/// The searches that did not find one model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Miss {
    pub first_miss: DateTime<Utc>,
    pub misses: u32,
    pub last_try: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub times: u32,
    pub at: DateTime<Utc>,
    pub error: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Now,
    At(DateTime<Utc>),
    /// Only the weekly refresh can still find it.
    Stopped,
}

/// When to search again for a model that was not found.
pub fn next_search(miss: &Miss, now: DateTime<Utc>) -> Next {
    let stop = miss.first_miss + GIVE_UP;
    let wait = step(&WAITS, miss.misses);
    if now >= stop || miss.last_try + wait >= stop {
        Next::Stopped
    } else {
        after(miss.last_try, wait, now)
    }
}

fn next_retry(failure: &Failure, now: DateTime<Utc>) -> Next {
    after(failure.at, step(&RETRIES, failure.times), now)
}

/// The wait after `count` tries; the last one repeats.
fn step(waits: &[TimeDelta], count: u32) -> TimeDelta {
    waits[(count.max(1) as usize - 1).min(waits.len() - 1)]
}

/// Is the wait since `last` over? A last try in the future means the clock
/// went back: do not wait for it.
pub fn passed(last: DateTime<Utc>, wait: TimeDelta, now: DateTime<Utc>) -> bool {
    now < last || now - last >= wait
}

fn after(last: DateTime<Utc>, wait: TimeDelta, now: DateTime<Utc>) -> Next {
    if passed(last, wait, now) {
        Next::Now
    } else {
        Next::At(last + wait)
    }
}

/// What the past downloads of models.dev found.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub failure: Option<Failure>,
    pub unknown: BTreeMap<String, Miss>,
}

impl State {
    pub fn load(dir: &Path) -> Self {
        fsx::read_json(&path(dir))
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        fsx::write_json(&path(dir), self)
    }

    /// When the failed download is tried again; `None` when the last worked.
    pub fn retry(&self, now: DateTime<Utc>) -> Option<Next> {
        self.failure.as_ref().map(|f| next_retry(f, now))
    }

    pub fn search(&self, model: &str, now: DateTime<Utc>) -> Next {
        self.unknown
            .get(model)
            .map_or(Next::Now, |miss| next_search(miss, now))
    }

    /// When the next search for `model` can run. A failed download holds it
    /// back until it is tried again, which can be after the searches stop.
    pub fn next(&self, model: &str, now: DateTime<Utc>) -> Next {
        let search = self.search(model, now);
        let Some(Next::At(retry)) = self.retry(now) else {
            return search;
        };
        let at = match search {
            Next::Stopped => return Next::Stopped,
            Next::Now => retry,
            Next::At(at) => at.max(retry),
        };
        match self.unknown.get(model) {
            Some(miss) if at >= miss.first_miss + GIVE_UP => Next::Stopped,
            _ => Next::At(at),
        }
    }

    /// Should models.dev be read now, given the last time it was and the
    /// models with no price?
    pub fn due(
        &self,
        fetched: Option<DateTime<Utc>>,
        unpriced: &[String],
        now: DateTime<Utc>,
    ) -> bool {
        if matches!(self.retry(now), Some(Next::At(_))) {
            return false;
        }
        fetched.is_none_or(|at| passed(at, REFRESH, now))
            || unpriced.iter().any(|m| self.search(m, now) == Next::Now)
    }

    /// A download that worked and looked for `models`. One searched for
    /// before its wait was over does not count as another miss.
    pub fn read(&mut self, models: &[String], priced: impl Fn(&str) -> bool, now: DateTime<Utc>) {
        self.failure = None;
        self.unknown.retain(|model, _| !priced(model));
        for model in models {
            if priced(model) || self.search(model, now) != Next::Now {
                continue;
            }
            let miss = self.unknown.entry(model.clone()).or_insert(Miss {
                first_miss: now,
                misses: 0,
                last_try: now,
            });
            miss.misses += 1;
            miss.last_try = now;
        }
    }

    /// A download that failed. No model was looked for, so none was missed.
    pub fn failed(&mut self, error: String, now: DateTime<Utc>) {
        self.failure = Some(Failure {
            times: self
                .failure
                .as_ref()
                .map_or(0, |f| f.times)
                .saturating_add(1),
            at: now,
            error,
        });
    }
}

fn path(dir: &Path) -> std::path::PathBuf {
    dir.join("models-dev-state.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: TimeDelta = TimeDelta::seconds(1);

    fn start() -> DateTime<Utc> {
        "2026-12-01T00:00:00Z".parse().unwrap()
    }

    #[test]
    fn each_miss_waits_longer_up_to_a_day() {
        for (misses, hours) in [(1, 3), (2, 6), (3, 12), (4, 24), (5, 24), (6, 24)] {
            let last_try = start() + TimeDelta::hours(30);
            let miss = Miss {
                first_miss: start(),
                misses,
                last_try,
            };
            let next = last_try + TimeDelta::hours(hours);
            assert_eq!(next_search(&miss, last_try), Next::At(next), "{misses}");
            assert_eq!(
                next_search(&miss, next - SECOND),
                Next::At(next),
                "{misses}"
            );
            assert_eq!(next_search(&miss, next), Next::Now, "{misses}");
        }
    }

    #[test]
    fn the_search_stops_seven_days_after_the_first_miss() {
        let stop = start() + TimeDelta::days(7);
        let mut miss = Miss {
            first_miss: start(),
            misses: 9,
            last_try: stop - TimeDelta::hours(24) - SECOND,
        };
        assert_eq!(next_search(&miss, stop - SECOND), Next::Now);
        assert_eq!(next_search(&miss, stop), Next::Stopped);
        // The next search would fall on the stop: there is none.
        miss.last_try += SECOND;
        assert_eq!(next_search(&miss, stop - SECOND), Next::Stopped);
    }

    #[test]
    fn a_model_never_found_is_searched_ten_times() {
        let names = ["mystery".to_owned()];
        let mut state = State::default();
        let mut tries = Vec::new();
        for minutes in 0..14 * 24 * 60 {
            let now = start() + TimeDelta::minutes(minutes);
            if state.due(Some(now), &names, now) {
                state.read(&names, |_| false, now);
                tries.push(minutes / 60);
            }
        }
        assert_eq!(tries, [0, 3, 9, 21, 45, 69, 93, 117, 141, 165]);
        assert_eq!(
            state.search("mystery", start() + TimeDelta::days(14)),
            Next::Stopped
        );
    }

    #[test]
    fn a_clock_that_went_back_does_not_hold_a_search() {
        let miss = Miss {
            first_miss: start(),
            misses: 4,
            last_try: start() + TimeDelta::days(2),
        };
        assert_eq!(next_search(&miss, start() + TimeDelta::days(1)), Next::Now);
    }

    #[test]
    fn a_found_model_is_forgotten_and_an_early_search_is_no_miss() {
        let names = ["a".to_owned(), "b".to_owned()];
        let mut state = State::default();
        state.read(&names, |_| false, start());
        let early = start() + TimeDelta::hours(1);
        state.read(&names, |m| m == "a", early);
        assert!(!state.unknown.contains_key("a"));
        assert_eq!(state.unknown["b"].misses, 1);
        assert_eq!(state.unknown["b"].last_try, start());
    }

    #[test]
    fn a_failed_download_waits_on_its_own_and_misses_nothing() {
        let names = ["a".to_owned()];
        let mut state = State::default();
        let mut now = start();
        for minutes in [10, 30, 60, 180, 180] {
            assert!(state.due(None, &names, now));
            state.failed("no network".into(), now);
            assert!(state.unknown.is_empty());
            let next = now + TimeDelta::minutes(minutes);
            assert!(!state.due(None, &names, next - SECOND));
            assert_eq!(state.retry(now), Some(Next::At(next)));
            now = next;
        }
        state.read(&names, |_| false, now);
        assert_eq!(state.failure, None);
        assert_eq!(state.unknown["a"].misses, 1);
    }

    #[test]
    fn a_retry_holds_a_search_back_and_can_end_it() {
        let hours = |h: i64| start() + TimeDelta::hours(h);
        let mut state = State::default();
        // Searched last on day 5 at 22:00, so next on day 6 at 22:00.
        state.unknown.insert(
            "a".into(),
            Miss {
                first_miss: start(),
                misses: 8,
                last_try: hours(5 * 24 + 22),
            },
        );
        let due = hours(6 * 24 + 22);
        let now = hours(6 * 24 + 18);
        assert_eq!(state.next("a", now), Next::At(due));
        let mut failed_at = |times, at| {
            state.failure = Some(Failure {
                times,
                at,
                error: String::new(),
            });
            (state.next("a", at), state.next("new", at))
        };
        // Tried again before the search is due: the search decides.
        let retry = now + TimeDelta::hours(3);
        assert_eq!(failed_at(4, now), (Next::At(due), Next::At(retry)));
        // Tried again after it, and before the stop: the retry decides.
        let late = hours(6 * 24 + 20);
        let retry = late + TimeDelta::hours(3);
        assert_eq!(failed_at(4, late), (Next::At(retry), Next::At(retry)));
        // Tried again at the stop: no search will run any more.
        let later = hours(6 * 24 + 21);
        let retry = later + TimeDelta::hours(3);
        assert_eq!(failed_at(4, later), (Next::Stopped, Next::At(retry)));
    }

    #[test]
    fn models_dev_is_read_weekly_and_at_once_for_a_new_unknown_model() {
        let state = State::default();
        let week = start() + TimeDelta::days(7);
        assert!(state.due(None, &[], start()));
        assert!(!state.due(Some(start()), &[], week - SECOND));
        assert!(state.due(Some(start()), &[], week));
        assert!(state.due(Some(start()), &["new".into()], start()));
    }
}
