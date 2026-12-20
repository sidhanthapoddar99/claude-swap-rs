//! The pace of a limit: where the use since the latest reset lands at the
//! next one. Every page and command counts it from the start of the cycle in
//! progress, and so agree on it.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::Path;
use std::time::SystemTime;

use chrono::{DateTime, Duration, Utc};

use super::cycles::{self, CycleStart};
use super::resets;
use super::samples::{self, WindowId};
use crate::model::Window;
use crate::store::{Account, Settings};

/// The least of a cycle that says anything of its pace, however near its reset
/// is: one burst of use right after a restore is no pace.
const LEAST: Duration = Duration::minutes(15);
/// A limit that runs out closer than this to its reset lasts to it.
const CLOSE: Duration = Duration::minutes(1);

fn secs(d: Duration) -> f64 {
    d.as_seconds_f64()
}

impl CycleStart {
    /// Where the use lands at the window's reset if it goes on as it has since
    /// the cycle began. Worked out as of the reading, and not before a tenth of
    /// the way to the reset and a day have passed, or a quarter of a way
    /// shorter than four days, and never before [`LEAST`]. Over 100 only when
    /// the limit runs out clearly before its reset.
    pub fn lands(self, w: &Window, read_at: DateTime<Utc>) -> Option<f64> {
        let (since, whole) = (read_at - self.at, w.resets_at? - self.at);
        let wait = (whole / 4).min(Duration::days(1)).max(whole / 10);
        if read_at >= w.resets_at? || since < wait.max(LEAST) {
            return None;
        }
        let lands = self.left_over + self.gained(w, read_at) * secs(whole) / secs(since);
        let lasts = self
            .reaches_full(w, read_at)
            .is_none_or(|full| whole - full < CLOSE);
        Some(if lasts { lands.min(100.0) } else { lands })
    }

    /// The use at `now` that would reach 100% just at the window's reset.
    pub fn even(self, w: &Window, now: DateTime<Utc>) -> Option<f64> {
        let (since, whole) = (now - self.at, w.resets_at? - self.at);
        if now >= w.resets_at? || since < Duration::zero() {
            return None;
        }
        Some(self.left_over + (100.0 - self.left_over) * secs(since) / secs(whole))
    }

    /// The use since the cycle began. A vendor rounds its percents, so one can
    /// read a little under what was there at the start: that is none.
    fn gained(self, w: &Window, read_at: DateTime<Utc>) -> f64 {
        (w.used_now(read_at) - self.left_over).max(0.0)
    }

    /// How long after its start the cycle reaches 100%. `None` when it never
    /// does.
    fn reaches_full(self, w: &Window, read_at: DateTime<Utc>) -> Option<Duration> {
        let gained = Some(self.gained(w, read_at)).filter(|gained| *gained > 0.0)?;
        let way = (100.0 - self.left_over) / gained * secs(read_at - self.at);
        Duration::try_seconds(way as i64)
    }

    /// When the limit runs out, if that is before its reset.
    pub fn runs_out(self, w: &Window, read_at: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.lands(w, read_at).filter(|lands| *lands > 100.0)?;
        Some(self.at + self.reaches_full(w, read_at)?)
    }
}

/// Where the cycle in progress of every limit began, kept so that drawing a
/// frame reads no file.
#[derive(Default)]
pub struct Starts(HashMap<String, Kept>);

struct Kept {
    from: Stamp,
    starts: Vec<(WindowId, CycleStart)>,
}

/// What the starts were read from. They are worked out again when it changes.
/// It has the length of every file and not its time alone: two writes can come
/// within one tick of a file system's clock, which is two seconds on some.
#[derive(PartialEq)]
struct Stamp {
    files: Vec<(OsString, FileStamp)>,
    history: Option<FileStamp>,
    snapshot: Option<DateTime<Utc>>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
}

impl FileStamp {
    fn of(path: &Path) -> Option<FileStamp> {
        let meta = std::fs::metadata(path).ok()?;
        Some(FileStamp {
            len: meta.len(),
            modified: meta.modified().ok(),
        })
    }
}

impl Stamp {
    fn of(account: &Account) -> Stamp {
        let key = account.key();
        let dir = samples::account_dir(&key).and_then(|dir| Ok(std::fs::read_dir(dir)?));
        let mut files: Vec<_> = dir
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "jsonl"))
            .filter_map(|entry| Some((entry.file_name(), FileStamp::of(&entry.path())?)))
            .collect();
        files.sort();
        Stamp {
            files,
            history: FileStamp::of(&crate::paths::history_file(&key)),
            snapshot: account.snapshot().map(|s| s.fetched_at),
        }
    }
}

impl Starts {
    pub fn read<'a>(accounts: impl IntoIterator<Item = &'a Account>, now: DateTime<Utc>) -> Starts {
        let mut starts = Starts::default();
        starts.refresh(accounts, now);
        starts
    }

    /// Read the samples of each account again whose samples or snapshot
    /// changed since the last time, and forget the accounts that are gone.
    pub fn refresh<'a>(
        &mut self,
        accounts: impl IntoIterator<Item = &'a Account>,
        now: DateTime<Utc>,
    ) {
        let mut old = std::mem::take(&mut self.0);
        for account in accounts {
            let key = account.key();
            // Taken before the read, so a write during it is read next time.
            let from = Stamp::of(account);
            let kept = match old.remove(&key).filter(|kept| kept.from == from) {
                Some(kept) => Ok(kept),
                None => current_starts(account, now).map(|starts| Kept { from, starts }),
            };
            // With samples that cannot be read no start is known, and no pace
            // is shown. Nothing is kept, so the next time they are read again.
            if let Ok(kept) = kept {
                self.0.insert(key, kept);
            }
        }
    }

    /// Where the cycle in progress of `w`, a limit of `account`, began.
    pub fn of(&self, account: &Account, w: &Window, now: DateTime<Utc>) -> Option<CycleStart> {
        if w.rolled_over(now) {
            return None;
        }
        let id = resets::identity(&WindowId::of(account.snapshot()?, w));
        let kept = self.0.get(&account.key())?;
        kept.starts
            .iter()
            .find(|(window, _)| *window == id)
            .map(|(_, start)| *start)
    }
}

/// The start of the cycle in progress of every limit of an account. It stands
/// by the last snapshot also when the fetch after it failed.
fn current_starts(
    account: &Account,
    now: DateTime<Utc>,
) -> anyhow::Result<Vec<(WindowId, CycleStart)>> {
    let Some(snapshot) = account.snapshot() else {
        return Ok(Vec::new());
    };
    // Its intervals say which readings came late, which moves no start.
    let settings = Settings::default();
    let readings = super::readings(account, now)?;
    Ok(resets::trends(&readings, &settings)
        .into_iter()
        .filter_map(|(id, trend)| {
            let w = snapshot
                .windows
                .iter()
                .find(|w| resets::identity(&WindowId::of(snapshot, w)) == id)?;
            let live = super::window_start(snapshot, w, now)?;
            let cycles = cycles::cycles(&id, &trend, Some(live));
            Some((id, cycles::current_cycle_start(&cycles, live)?))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Snapshot, WindowKind};
    use crate::testutil::Sandbox;
    use crate::usage::samples::{Sample, SampleSource};

    fn time(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text).unwrap().to_utc()
    }

    fn week(used_pct: f64, resets_at: DateTime<Utc>) -> Window {
        Window {
            kind: WindowKind::Weekly,
            label: "week".into(),
            used_pct,
            resets_at: Some(resets_at),
            window_secs: Some(7 * 86_400),
        }
    }

    fn start(at: DateTime<Utc>, left_over: f64) -> CycleStart {
        CycleStart {
            at,
            left_over,
            reset: None,
        }
    }

    fn close(a: Option<f64>, b: f64) -> bool {
        (a.unwrap() - b).abs() < 1e-9
    }

    #[test]
    fn the_pace_waits_for_a_day_and_uses_the_time_of_the_reading() {
        let began = time("2026-06-08T12:00:00Z");
        let w = week(40.0, began + Duration::days(7));
        let at = |hour| start(began, 0.0).lands(&w, began + Duration::hours(hour));
        assert_eq!(at(16), None);
        assert!((at(62).unwrap() - 108.39).abs() < 0.01);
    }

    #[test]
    fn the_pace_counts_from_the_latest_reset_of_any_kind() {
        // The week began on Friday; on Monday its use was given back, and by
        // Wednesday 20% is used again, with two days to go to Friday.
        let friday = time("2026-12-04T12:00:00Z");
        let (monday, wednesday) = (friday + Duration::days(3), friday + Duration::days(5));
        let mut w = week(20.0, friday + Duration::days(7));
        // 10% a day since Monday, so 40% on Friday. From the Friday before it
        // would be 28%.
        let restored = start(monday, 0.0);
        assert!(close(restored.lands(&w, wednesday), 40.0));
        assert!(close(restored.even(&w, wednesday), 50.0));
        assert_eq!(restored.runs_out(&w, wednesday), None);
        // Given back a part, down to 40%, and at 50% now: 5% a day.
        w.used_pct = 50.0;
        let partial = start(monday, 40.0);
        assert!(close(partial.lands(&w, wednesday), 60.0));
        assert!(close(partial.even(&w, wednesday), 70.0));
        // It waits for a day of the cycle, not of the week, and for a quarter
        // of one that is shorter than four days.
        let after = |hours| monday + Duration::hours(hours);
        assert_eq!(restored.lands(&w, after(23)), None);
        assert!(restored.lands(&w, after(24)).is_some());
        let thursday = friday + Duration::days(6);
        let after = |hours| thursday + Duration::hours(hours);
        assert_eq!(start(thursday, 0.0).lands(&w, after(5)), None);
        assert!(start(thursday, 0.0).lands(&w, after(6)).is_some());
    }

    #[test]
    fn a_limit_runs_out_by_the_use_since_the_latest_reset() {
        let friday = time("2026-12-04T12:00:00Z");
        let (monday, wednesday) = (friday + Duration::days(3), friday + Duration::days(5));
        let w = week(60.0, friday + Duration::days(7));
        // 30% a day since Monday: the 40% left last 32 hours. Counted from
        // Friday it would be 12% a day, and last to the reset.
        assert_eq!(
            start(monday, 0.0).runs_out(&w, wednesday),
            Some(wednesday + Duration::hours(32))
        );
        assert_eq!(start(friday, 0.0).runs_out(&w, wednesday), None);
        // With 40% left over it is 10% a day, and lasts.
        assert_eq!(start(monday, 40.0).runs_out(&w, wednesday), None);
    }

    #[test]
    fn a_limit_that_lasts_to_within_a_minute_of_its_reset_does_not_run_out() {
        let began = time("2026-12-04T12:00:00Z");
        let w = |used| week(used, began + Duration::days(7));
        let half = began + Duration::hours(84);
        let at = |used| {
            let (start, w) = (start(began, 0.0), w(used));
            (start.lands(&w, half), start.runs_out(&w, half))
        };
        // Half of it at half the week is 100% just at the reset.
        assert_eq!(at(50.0), (Some(100.0), None));
        // Half a minute early is as good as at it, and reads 100% too. An hour
        // early is not.
        assert_eq!(at(50.0025), (Some(100.0), None));
        let (lands, runs_out) = at(50.3);
        assert!(lands.unwrap() > 100.0);
        let early = began + Duration::days(7) - runs_out.unwrap();
        assert!(early > Duration::minutes(55) && early < Duration::minutes(65));
    }

    #[test]
    fn a_reading_under_what_was_left_is_no_use_at_all() {
        // 20% was left, and a rounded 16% is read later: it lands where it is.
        let began = time("2026-12-04T12:00:00Z");
        let w = week(16.0, began + Duration::days(7));
        let read_at = began + Duration::days(3);
        assert_eq!(start(began, 20.0).lands(&w, read_at), Some(20.0));
        assert_eq!(start(began, 20.0).runs_out(&w, read_at), None);
    }

    #[test]
    fn a_restore_just_before_the_reset_has_no_pace_for_a_quarter_of_an_hour() {
        let reset = time("2026-12-11T12:00:00Z");
        let w = week(30.0, reset);
        let lands = |began: Duration, read: Duration| {
            start(reset - began, 0.0).lands(&w, reset - began + read)
        };
        // One burst in the first five of twenty minutes is no pace.
        let twenty = Duration::minutes(20);
        assert_eq!(lands(twenty, Duration::minutes(5)), None);
        assert_eq!(lands(twenty, Duration::seconds(899)), None);
        assert!(close(lands(twenty, Duration::minutes(15)), 40.0));
        // Shorter than that it never has one, down to no time at all.
        for (began, read) in [(2_000, 600), (3, 2), (1, 0)] {
            let (began, read) = (Duration::microseconds(began), Duration::microseconds(read));
            assert_eq!(lands(began, read), None);
            let even = start(reset - began, 0.0).even(&w, reset - began + read);
            assert!(even.unwrap().is_finite());
        }
    }

    /// The start of the cycle in progress of an account's week, read as (hours
    /// since the first deadline or the first week began, percent, hour of the
    /// deadline). The last reading is now. Also hour 0, and the limit as it is.
    fn start_of(readings: &[(i64, f64, Option<i64>)]) -> (CycleStart, DateTime<Utc>, Window) {
        let _sb = Sandbox::new();
        let mut account = crate::manage::create(crate::harness::Harness::Claude, "work").unwrap();
        let now = Utc::now();
        let zero = now - Duration::hours(readings.last().unwrap().0);
        let at = |hour| zero + Duration::hours(hour);
        let snapshots: Vec<Snapshot> = readings
            .iter()
            .map(|&(hour, used, due)| {
                let mut w = week(used, at(0));
                w.resets_at = due.map(at);
                let mut snap = Snapshot::new(vec![w]);
                snap.fetched_at = at(hour);
                snap
            })
            .collect();
        let samples = snapshots
            .iter()
            .map(|s| Sample::from_snapshot(s, SampleSource::Background));
        samples::write(&account, samples, now, 365).unwrap();
        account.meta.refresh.data = snapshots.last().cloned();
        let w = weekly(&account).clone();
        let start = Starts::read([&account], now).of(&account, &w, now).unwrap();
        (start, zero, w)
    }

    #[test]
    fn idle_time_after_a_reset_is_no_part_of_the_pace() {
        // Reset as planned, then three weeks idle. The new week began at the
        // first use, an hour ago.
        let idle = [
            (-1, 80.0, Some(0)),
            (1, 0.0, None),
            (400, 0.0, None),
            (505, 60.0, Some(504 + 168)),
        ];
        let (start, zero, w) = start_of(&idle);
        assert_eq!(
            (start.at, start.left_over),
            (zero + Duration::hours(504), 0.0)
        );
        // The cycle itself is since the reset.
        assert_eq!(start.reset, Some(zero));
        let now = zero + Duration::hours(505);
        assert!(close(start.even(&w, now), 100.0 / 168.0));
        assert_eq!(start.lands(&w, now), None);
        // A day into it, the pace is that of the day.
        let day = [idle[0], idle[1], idle[2], (528, 60.0, Some(504 + 168))];
        let (start, zero, w) = start_of(&day);
        let now = zero + Duration::hours(528);
        assert!(close(start.lands(&w, now), 60.0 * 7.0));
        assert!(start.runs_out(&w, now).is_some());
    }

    #[test]
    fn a_restore_that_leaves_no_deadline_stays_in_its_own_week() {
        // Antigravity gives no deadline for a limit with nothing used.
        let (start, zero, _) = start_of(&[
            (10, 80.0, Some(168)),
            (11, 0.0, None),
            (100, 0.0, None),
            (201, 5.0, Some(368)),
        ]);
        assert_eq!(start.at, zero + Duration::hours(200));
        assert_eq!(start.reset, Some(zero + Duration::hours(168)));
    }

    #[test]
    fn a_week_whose_reset_is_rounded_up_has_begun() {
        // It began five minutes ago, and its reset is given at the full hour.
        let _sb = Sandbox::new();
        let mut account = crate::manage::create(crate::harness::Harness::Claude, "work").unwrap();
        let now = Utc::now();
        let due = now + Duration::days(7) + Duration::minutes(55);
        let mut snap = Snapshot::new(vec![week(1.0, due)]);
        snap.fetched_at = now - Duration::minutes(5);
        let read_at = snap.fetched_at;
        account.meta.refresh.data = Some(snap);
        let w = weekly(&account);
        let starts = Starts::read([&account], now);
        assert_eq!(starts.of(&account, w, now), Some(start(read_at, 0.0)));
        // Its reading is in the cycle.
        let readings = crate::usage::readings(&account, now).unwrap();
        let (id, trend) = resets::trends(&readings, &Settings::default()).remove(0);
        let live = crate::usage::live_start(&account, &id, now);
        let cycles = cycles::cycles(&id, &trend, live);
        assert_eq!((cycles.len(), cycles[0].samples), (1, 1));
        // One further ahead than any rounding is not known.
        assert_eq!(week(1.0, due + Duration::hours(1)).began(now), None);
    }

    /// An account whose week began three days ago, read every half hour, with
    /// the percent each reading gives by its hour.
    fn read_by_the_half_hour(used: impl Fn(f64) -> f64) -> (Sandbox, Account, DateTime<Utc>) {
        let sb = Sandbox::new();
        let mut account = crate::manage::create(crate::harness::Harness::Claude, "work").unwrap();
        let began = Utc::now() - Duration::days(3);
        let readings = (0..=144).map(|half| {
            let hour = f64::from(half) / 2.0;
            let mut snap = Snapshot::new(vec![week(used(hour), began + Duration::days(7))]);
            snap.fetched_at = began + Duration::minutes(30 * i64::from(half));
            snap
        });
        let readings: Vec<Snapshot> = readings.collect();
        let samples = readings
            .iter()
            .map(|s| Sample::from_snapshot(s, SampleSource::Background));
        samples::write(&account, samples, Utc::now(), 30).unwrap();
        account.meta.refresh.data = readings.last().cloned();
        (sb, account, began)
    }

    fn weekly(account: &Account) -> &Window {
        account.snapshot().unwrap().weekly().unwrap()
    }

    #[test]
    fn global_reminders_change_only_display_pace_and_keep_vendor_selection_and_cycles() {
        use crate::global::{zone::FORMAT, Book};
        let (sb, account, began) = read_by_the_half_hour(|h| if h < 24. { h } else { h - 24. });
        sb.login(&account);
        let now = Utc::now();
        let settings = Settings::default();
        let measure = || {
            let picks = crate::suggest::rank(&[&account], &settings, now);
            let w = weekly(&account);
            let start = Starts::read([&account], now).of(&account, w, now).unwrap();
            let readings = crate::usage::readings(&account, now).unwrap();
            let (id, mut trend) = resets::trends(&readings, &settings).remove(0);
            trend.announce(&account, &Book::load().unwrap().entries);
            let boundaries = cycles::cycles(&id, &trend, Some(began))
                .into_iter()
                .map(|c| (c.start, c.end, c.ended, c.left_over))
                .collect::<Vec<_>>();
            (
                (
                    picks[0].key.clone(),
                    picks[0].score,
                    picks[0].usable,
                    start,
                    start.lands(w, now),
                    boundaries,
                ),
                trend.events[0].cause,
            )
        };
        let (before, cause) = measure();
        assert_eq!(cause, resets::Cause::Banked);
        assert!(before.4.is_some());
        for t in [began + Duration::hours(24), now + Duration::hours(30)] {
            Book::save(
                None,
                account.harness,
                &t.format(FORMAT).to_string(),
                "UTC",
                None,
                crate::global::Audience::All,
            )
            .unwrap();
        }
        let (after, cause) = measure();
        assert_eq!(cause, resets::Cause::Global);
        assert_eq!(before, after);
        let entries: Vec<_> = Book::load()
            .unwrap()
            .entries
            .into_iter()
            .map(crate::global::Status::new)
            .collect();
        let w = weekly(&account);
        let effective = crate::global::end(&entries, &account, w, now).unwrap();
        let display = effective.for_pace(w);
        assert_eq!(effective.expected.unwrap().id, 2);
        assert!(before.4.unwrap() > 100.);
        let estimate = before.3.lands(&display, now).unwrap();
        assert!((77.9..78.1).contains(&estimate), "{estimate}");
        assert!(crate::view::pace_warning(w, before.3, now, effective).is_none());
        let elapsed = (now - before.3.at).num_seconds() as f64;
        let total = (effective.at - before.3.at).num_seconds() as f64;
        assert!((before.3.even(&display, now).unwrap() - 100. * elapsed / total).abs() < 0.01);
        let expired = crate::global::end(&entries, &account, w, effective.at).unwrap();
        assert!(expired.expected.is_none());
        assert_eq!(Some(expired.at), w.resets_at);
        assert!(crate::view::pace_warning(w, before.3, now, expired).is_some());
    }

    #[test]
    fn the_start_is_read_from_the_samples_and_again_only_when_they_change() {
        let given_back = |hour: f64| if hour < 24.0 { hour } else { hour - 24.0 };
        let (_sb, mut account, began) = read_by_the_half_hour(given_back);
        let now = Utc::now();
        let mut starts = Starts::read([&account], now);
        let restored = CycleStart {
            reset: Some(began + Duration::hours(24)),
            ..start(began + Duration::hours(24), 0.0)
        };
        assert_eq!(starts.of(&account, weekly(&account), now), Some(restored));
        // A failed fetch leaves the last snapshot, and the pace it had.
        account.meta.refresh.error = Some("offline".into());
        starts.refresh([&account], now);
        assert_eq!(starts.of(&account, weekly(&account), now), Some(restored));
        // Past its reset there is no cycle that is known.
        let over = began + Duration::days(8);
        assert_eq!(starts.of(&account, weekly(&account), over), None);

        // Nothing changed: what is kept stands, and is not read again.
        let kept = start(began, 12.0);
        starts.0.get_mut(&account.key()).unwrap().starts[0].1 = kept;
        starts.refresh([&account], now);
        assert_eq!(starts.of(&account, weekly(&account), now), Some(kept));
        // A new sample: read again.
        let mut snap = account.snapshot().unwrap().clone();
        snap.fetched_at = now - Duration::minutes(1);
        samples::record(&account, &snap, SampleSource::Background, 30).unwrap();
        starts.refresh([&account], now);
        assert_eq!(starts.of(&account, weekly(&account), now), Some(restored));
        // A write within the same tick of the clock, to the same file: the
        // length tells.
        let days = samples::account_dir(&account.key()).unwrap();
        let day = days.join(format!("{}.jsonl", snap.fetched_at.date_naive()));
        let ticked = std::fs::metadata(&day).unwrap().modified().unwrap();
        let untick = |text: &str| {
            std::fs::write(&day, text).unwrap();
            let file = std::fs::File::options().write(true).open(&day).unwrap();
            file.set_modified(ticked).unwrap();
        };
        let text = std::fs::read_to_string(&day).unwrap();
        starts.0.get_mut(&account.key()).unwrap().starts[0].1 = kept;
        untick(&format!("{text}{}\n", text.lines().last().unwrap()));
        starts.refresh([&account], now);
        assert_eq!(starts.of(&account, weekly(&account), now), Some(restored));
        // With a file that cannot be read nothing is known, and it is read
        // again the next time though nothing about it looks changed.
        untick(&"x".repeat(text.len()));
        starts.refresh([&account], now);
        assert_eq!(starts.of(&account, weekly(&account), now), None);
        untick(&text);
        starts.refresh([&account], now);
        assert_eq!(starts.of(&account, weekly(&account), now), Some(restored));
        // An account that is gone is not kept.
        starts.refresh([], now);
        assert!(starts.0.is_empty());
    }

    #[test]
    fn with_no_samples_the_start_is_the_one_the_vendor_gives() {
        let _sb = Sandbox::new();
        let mut account = crate::manage::create(crate::harness::Harness::Claude, "work").unwrap();
        let now = Utc::now();
        let due = now + Duration::days(3);
        account.meta.refresh.data = Some(Snapshot::new(vec![week(50.0, due)]));
        let starts = Starts::read([&account], Utc::now());
        assert_eq!(
            starts.of(&account, weekly(&account), now),
            Some(start(due - Duration::days(7), 0.0))
        );
    }
}
