//! What the Analytics page shows, read off the UI thread: this computer's
//! tokens and their list-price value from the agents' logs, and each
//! account's weekly cycles from its quota samples. Drawing a frame only
//! regroups what is here; it never touches a file.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, Duration, NaiveDate, Utc};

use crate::model::{Snapshot, Window};
use crate::store::{Registry, Settings};
use crate::usage::ledger::Entry;
use crate::usage::resets::{self, ResetKind};
use crate::usage::samples::WindowId;
use crate::usage::tokens::Tokens;

/// Everything one load read.
#[derive(Debug, Clone)]
pub struct Data {
    pub loaded_at: DateTime<Utc>,
    /// The local day the load ran on: the last day of every chart.
    pub today: NaiveDate,
    /// This computer's usage, or why the logs could not be read.
    pub usage: Result<Usage, String>,
    /// Each account's weekly cycles, by account key.
    pub quotas: HashMap<String, Quota>,
}

#[derive(Debug, Clone, Default)]
pub struct Usage {
    pub entries: Vec<Entry>,
    /// Log lines that could not be read, so the totals may be short.
    pub skipped: u64,
}

/// The weekly limit of one account, cycle by cycle, from its samples.
#[derive(Debug, Clone, Default)]
pub struct Quota {
    /// The closed cycles of the weekly window, oldest first.
    pub cycles: Vec<Cycle>,
    /// How many samples there are, and when the first was taken.
    pub samples: usize,
    pub first: Option<DateTime<Utc>>,
    pub error: Option<String>,
}

/// One weekly cycle that has reset.
#[derive(Debug, Clone, PartialEq)]
pub struct Cycle {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    /// The last reading before the reset: how much was used.
    pub used: Option<f64>,
    pub peak: Option<f64>,
    /// Scheduled or early; `None` when there was no reset time to compare.
    pub kind: Option<ResetKind>,
}

/// The window the page follows for an account: the weekly limit of the
/// group auto-pick uses, else the account's main window.
pub fn followed(snap: &Snapshot) -> Option<&Window> {
    if snap.preferred_quota_group().is_some() {
        snap.selection_weekly()
    } else {
        crate::view::main_window(snap)
    }
}

/// The samples' name for a snapshot's window.
fn window_id(snap: &Snapshot, w: &Window) -> WindowId {
    WindowId {
        kind: w.kind,
        label: w.label.clone(),
        quota_group: snap
            .quota_groups
            .iter()
            .find(|g| g.label == w.label)
            .map(|g| g.label.clone()),
    }
}

/// [`load`], with a panic turned into a load that failed, so the page
/// always hears back and never waits on a read that died.
pub fn load_caught(now: DateTime<Utc>) -> Data {
    caught(now, || load(now))
}

fn caught(now: DateTime<Utc>, read: impl FnOnce() -> Data + std::panic::UnwindSafe) -> Data {
    std::panic::catch_unwind(read).unwrap_or_else(|p| {
        let why = p
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_else(|| "the read stopped unexpectedly".to_string());
        failed(now, format!("cswap failed while reading: {why}"))
    })
}

/// A load that read nothing, and why.
pub fn failed(now: DateTime<Utc>, why: String) -> Data {
    Data {
        loaded_at: now,
        today: now.with_timezone(&chrono::Local).date_naive(),
        usage: Err(why),
        quotas: HashMap::new(),
    }
}

/// Read everything. Slow: it brings the token ledger up to date, which can
/// mean reading the agents' new logs. Run it on its own thread.
pub fn load(now: DateTime<Utc>) -> Data {
    let today = now.with_timezone(&chrono::Local).date_naive();
    let registry = match Registry::load() {
        Ok(r) => r,
        Err(e) => {
            return Data {
                loaded_at: now,
                today,
                usage: Err(format!("{e:#}")),
                quotas: HashMap::new(),
            }
        }
    };
    let settings = Settings::load().unwrap_or_default();
    let dir = crate::paths::usage_dir();
    let usage = crate::usage::ledger::entries(&dir, &registry)
        .map(|(entries, skipped)| Usage { entries, skipped })
        .map_err(|e| format!("{e:#}"));
    // Prices go stale; the same quiet check `cswap usage report` makes.
    crate::usage::prices::maybe_update(&dir);
    let quotas = registry
        .accounts
        .iter()
        .map(|acc| (acc.key(), quota(&acc.key(), acc.snapshot(), &settings)))
        .collect();
    Data {
        loaded_at: now,
        today,
        usage,
        quotas,
    }
}

fn quota(key: &str, snap: Option<&Snapshot>, settings: &Settings) -> Quota {
    match crate::usage::samples(key, None) {
        Ok(samples) => {
            let window = snap.and_then(|s| followed(s).map(|w| window_id(s, w)));
            let (resets, cycles) = resets::summarize(&samples, Some(settings));
            Quota {
                cycles: weekly_cycles(window.as_ref(), &resets, &cycles),
                samples: samples.len(),
                first: samples.first().map(|s| s.t),
                error: None,
            }
        }
        Err(e) => Quota {
            error: Some(format!("{e:#}")),
            ..Quota::default()
        },
    }
}

/// When an account's current week began, or `None` when that is not
/// known. From the followed window: before its reset time, one length
/// before it; after it (a snapshot older than the reset), at that reset if
/// it was less than one length ago. Without a window, the end of the last
/// cycle seen, if that cycle could still be running. Never before the last
/// reset seen, so a week does not reach back into a closed cycle.
pub fn week_start(
    w: Option<&Window>,
    last: Option<&Cycle>,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let from_window = match w.and_then(|w| Some((w.resets_at?, w.window_secs?))) {
        Some((at, secs)) => {
            let len = Duration::seconds(secs);
            if at > now {
                Some(at - len)
            } else if now - at < len {
                Some(at)
            } else {
                // Rolled over more than a week ago: the week is unknown.
                return None;
            }
        }
        None => None,
    };
    let last_end = last.map(|c| c.end);
    match (from_window, last) {
        (Some(s), _) => Some(last_end.map_or(s, |e| s.max(e))),
        (None, Some(c)) if now - c.end < (c.end - c.start).max(Duration::days(1)) => Some(c.end),
        _ => None,
    }
}

/// The cycles of one window, oldest first, each with how its reset came.
/// Without a snapshot to name the window, the account's longest-lived
/// window that has cycles is used: weekly, a weekly quota group, monthly.
pub fn weekly_cycles(
    window: Option<&WindowId>,
    resets: &[resets::Reset],
    cycles: &[resets::Cycle],
) -> Vec<Cycle> {
    use crate::model::WindowKind;
    let wanted = match window {
        Some(w) => resets::identity(w),
        None => {
            let ids: Vec<WindowId> = cycles.iter().map(|c| resets::identity(&c.window)).collect();
            let pick = [
                WindowKind::Weekly,
                WindowKind::WeeklyScoped,
                WindowKind::Monthly,
            ]
            .into_iter()
            .find_map(|k| ids.iter().find(|w| w.kind == k));
            match pick {
                Some(w) => w.clone(),
                None => return Vec::new(),
            }
        }
    };
    let mut out: Vec<Cycle> = cycles
        .iter()
        .filter(|c| resets::identity(&c.window) == wanted)
        .map(|c| Cycle {
            start: c.start,
            end: c.end,
            used: c.used_at_end,
            peak: c.peak_used,
            // A cycle ends exactly when the reset that closes it is put;
            // several resets inferred in one gap share their bracket.
            kind: resets
                .iter()
                .filter(|r| resets::identity(&r.window) == wanted)
                .find(|r| r.estimated_time() == c.end)
                .and_then(|r| r.kind),
        })
        .collect();
    out.sort_by_key(|c| c.start);
    out
}

// ------------------------------------------------------------------ sums

/// Tokens and dollars added up. The dollars are known only when every
/// model in the sum has a price: a partial figure is never shown as whole.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sum {
    pub tokens: u64,
    pub detail: Tokens,
    pub priced: f64,
    pub unpriced: BTreeSet<String>,
}

impl Sum {
    pub fn add(&mut self, e: &Entry) {
        self.tokens = self.tokens.saturating_add(e.totals.total_tokens);
        self.detail += e.totals.tokens;
        self.priced += e.totals.priced_dollars;
        self.unpriced
            .extend(e.totals.unpriced_models.iter().cloned());
    }

    pub fn merge(&mut self, other: &Sum) {
        self.tokens = self.tokens.saturating_add(other.tokens);
        self.detail += other.detail;
        self.priced += other.priced;
        self.unpriced.extend(other.unpriced.iter().cloned());
    }

    /// The whole value, or `None` when part of it has no price.
    pub fn dollars(&self) -> Option<f64> {
        self.unpriced.is_empty().then_some(self.priced)
    }

    /// For sorting by value: the priced part, then tokens.
    fn rank(&self) -> (i64, u64) {
        ((self.priced * 100.0) as i64, self.tokens)
    }
}

/// Add up the entries `keep` accepts.
pub fn sum<'a>(entries: impl IntoIterator<Item = &'a Entry>, keep: impl Fn(&Entry) -> bool) -> Sum {
    let mut out = Sum::default();
    for e in entries.into_iter().filter(|e| keep(e)) {
        out.add(e);
    }
    out
}

/// The entries of the days `from` to `to`, both included.
pub fn days(e: &Entry, from: NaiveDate, to: NaiveDate) -> bool {
    e.day >= from && e.day <= to
}

/// How the Tokens chart splits each day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GroupBy {
    #[default]
    Model,
    Account,
    Agent,
    Space,
}

impl GroupBy {
    pub const ALL: [GroupBy; 4] = [
        GroupBy::Model,
        GroupBy::Account,
        GroupBy::Agent,
        GroupBy::Space,
    ];

    pub fn word(self) -> &'static str {
        match self {
            GroupBy::Model => "model",
            GroupBy::Account => "account",
            GroupBy::Agent => "agent",
            GroupBy::Space => "space",
        }
    }

    pub fn key(self, e: &Entry) -> &str {
        match self {
            GroupBy::Model => &e.model,
            GroupBy::Account => &e.account,
            GroupBy::Agent => &e.agent,
            GroupBy::Space => &e.space,
        }
    }

    pub fn next(self) -> GroupBy {
        let i = GroupBy::ALL.iter().position(|g| *g == self).unwrap_or(0);
        GroupBy::ALL[(i + 1) % GroupBy::ALL.len()]
    }
}

/// How far back the Tokens and Spaces tabs look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Range {
    Week,
    #[default]
    Month,
    Quarter,
}

impl Range {
    pub const ALL: [Range; 3] = [Range::Week, Range::Month, Range::Quarter];

    pub fn days(self) -> i64 {
        match self {
            Range::Week => 7,
            Range::Month => 30,
            // Thirteen whole weeks, so every bar of the chart is a week.
            Range::Quarter => 91,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Range::Week => "7d",
            Range::Month => "30d",
            Range::Quarter => "90d",
        }
    }

    /// Days a bar of the chart stands for: one, or a week over 90 days.
    pub fn slot_days(self) -> i64 {
        match self {
            Range::Quarter => 7,
            _ => 1,
        }
    }

    /// How many bars the chart has.
    pub fn slots(self) -> usize {
        (self.days() / self.slot_days()) as usize
    }

    pub fn next(self) -> Range {
        let i = Range::ALL.iter().position(|r| *r == self).unwrap_or(0);
        Range::ALL[(i + 1) % Range::ALL.len()]
    }

    /// The first and last day of the range, ending today.
    pub fn bounds(self, today: NaiveDate) -> (NaiveDate, NaiveDate) {
        (today - Duration::days(self.days() - 1), today)
    }

    /// The days of bar `i`, counted from the oldest.
    pub fn slot(self, today: NaiveDate, i: usize) -> (NaiveDate, NaiveDate) {
        let (from, _) = self.bounds(today);
        let start = from + Duration::days(i as i64 * self.slot_days());
        (start, start + Duration::days(self.slot_days() - 1))
    }
}

/// One group's share of a range: its label and its sum.
pub type Group = (String, Sum);

/// Every group in the entries `keep` accepts, the largest by tokens first.
pub fn groups(entries: &[Entry], by: GroupBy, keep: impl Fn(&Entry) -> bool) -> Vec<Group> {
    let mut map: BTreeMap<&str, Sum> = BTreeMap::new();
    for e in entries.iter().filter(|e| keep(e)) {
        map.entry(by.key(e)).or_default().add(e);
    }
    let mut out: Vec<Group> = map.into_iter().map(|(k, s)| (k.to_string(), s)).collect();
    out.sort_by(|a, b| b.1.tokens.cmp(&a.1.tokens).then(a.0.cmp(&b.0)));
    out
}

/// The same, the most valuable first: the Spaces tab's order.
pub fn groups_by_value(
    entries: &[Entry],
    keep: impl Fn(&Entry) -> bool,
    key: impl Fn(&Entry) -> &str,
) -> Vec<Group> {
    let mut map: BTreeMap<&str, Sum> = BTreeMap::new();
    for e in entries.iter().filter(|e| keep(e)) {
        map.entry(key(e)).or_default().add(e);
    }
    let mut out: Vec<Group> = map.into_iter().map(|(k, s)| (k.to_string(), s)).collect();
    out.sort_by(|a, b| b.1.rank().cmp(&a.1.rank()).then(a.0.cmp(&b.0)));
    out
}

/// What the ledger writes when it does not know a space or a folder.
pub const NONE: &str = "—";

/// The days of a cycle as the ledger counts them: from the local day it
/// started up to the day it reset. The day of a reset counts toward the
/// cycle it starts, since the ledger keeps whole days. `None` for a cycle
/// that started and ended on one day: its share of that day is unknown.
pub fn cycle_days(
    start: DateTime<Utc>,
    end: Option<DateTime<Utc>>,
) -> Option<impl Fn(&Entry) -> bool> {
    let local = |t: DateTime<Utc>| t.with_timezone(&chrono::Local).date_naive();
    let from = local(start);
    let to = end.map(local);
    if to.is_some_and(|to| to <= from) {
        return None;
    }
    Some(move |e: &Entry| e.day >= from && to.is_none_or(|to| e.day < to))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::WindowKind;
    use crate::usage::ledger::Totals;

    fn window(resets_at: DateTime<Utc>) -> Window {
        Window {
            kind: WindowKind::Weekly,
            label: "week".into(),
            used_pct: 40.0,
            resets_at: Some(resets_at),
            window_secs: Some(7 * 86_400),
        }
    }

    fn closed(start: DateTime<Utc>, end: DateTime<Utc>) -> Cycle {
        Cycle {
            start,
            end,
            used: Some(50.0),
            peak: None,
            kind: None,
        }
    }

    #[test]
    fn the_week_starts_where_the_reset_put_it() {
        let now = Utc::now();
        let h = Duration::hours;
        // Before the reset: one week before it.
        let w = window(now + h(24));
        assert_eq!(
            week_start(Some(&w), None, now),
            Some(now + h(24) - Duration::weeks(1))
        );
        // A snapshot from before a reset two hours ago: the week began then,
        // not a week earlier.
        let w = window(now - h(2));
        assert_eq!(week_start(Some(&w), None, now), Some(now - h(2)));
        // Rolled over more than a week ago: unknown, never a month of days.
        let w = window(now - Duration::days(9));
        assert_eq!(week_start(Some(&w), None, now), None);
        // An early reset seen after the window's start moves the start up.
        let w = window(now + h(24));
        let c = closed(now - Duration::days(10), now - h(30));
        assert_eq!(week_start(Some(&w), Some(&c), now), Some(now - h(30)));
        // No window: the last reset, while its cycle could still be running.
        let c = closed(now - Duration::days(9), now - Duration::days(2));
        assert_eq!(week_start(None, Some(&c), now), Some(c.end));
        let c = closed(now - Duration::days(30), now - Duration::days(23));
        assert_eq!(week_start(None, Some(&c), now), None);
    }

    #[test]
    fn a_cycle_within_one_day_has_no_days_of_its_own() {
        let local = |d: NaiveDate, h: u32| {
            d.and_hms_opt(h, 0, 0)
                .unwrap()
                .and_local_timezone(chrono::Local)
                .unwrap()
                .with_timezone(&Utc)
        };
        let d = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        assert!(cycle_days(local(d, 9), Some(local(d, 18))).is_none());
        let within = cycle_days(local(d, 9), Some(local(d + Duration::days(7), 9))).unwrap();
        assert!(within(&entry(d, "m", 1, Some(0.0))));
        assert!(!within(&entry(d + Duration::days(7), "m", 1, Some(0.0))));
    }

    fn wid(kind: WindowKind, group: Option<&str>) -> WindowId {
        WindowId {
            kind,
            label: "week".into(),
            quota_group: group.map(str::to_string),
        }
    }

    fn raw_cycle(window: WindowId, start: DateTime<Utc>, end: DateTime<Utc>) -> resets::Cycle {
        resets::Cycle {
            window,
            start,
            end,
            peak_used: Some(60.0),
            used_at_end: Some(55.0),
            samples: 10,
            complete: true,
        }
    }

    fn reset(
        window: WindowId,
        after: DateTime<Utc>,
        by: DateTime<Utc>,
        expected: Option<DateTime<Utc>>,
        kind: Option<ResetKind>,
    ) -> resets::Reset {
        resets::Reset {
            window,
            after,
            by,
            expected_reset: expected,
            kind,
            gap_secs: (by - after).num_seconds(),
            used_before: Some(55.0),
            peak_used: Some(60.0),
        }
    }

    #[test]
    fn an_account_without_a_snapshot_keeps_its_quota_group_history() {
        let now = Utc::now();
        let id = wid(WindowKind::WeeklyScoped, Some("Gemini"));
        let c = raw_cycle(id, now - Duration::weeks(2), now - Duration::weeks(1));
        assert_eq!(weekly_cycles(None, &[], &[c]).len(), 1);
        let m = wid(WindowKind::Monthly, None);
        let c = raw_cycle(m, now - Duration::days(60), now - Duration::days(30));
        assert_eq!(weekly_cycles(None, &[], &[c]).len(), 1);
    }

    #[test]
    fn resets_inferred_in_one_gap_tag_their_own_cycles() {
        // The computer slept for three weeks: two resets inferred in one
        // gap share its bracket, and the second came early.
        let now = Utc::now();
        let id = wid(WindowKind::Weekly, None);
        let (after, by) = (now - Duration::weeks(3), now);
        let t1 = now - Duration::weeks(2);
        let resets = [
            reset(id.clone(), after, by, Some(t1), Some(ResetKind::Scheduled)),
            reset(id.clone(), after, by, None, Some(ResetKind::Early)),
        ];
        let cycles = [
            raw_cycle(id.clone(), now - Duration::weeks(4), t1),
            raw_cycle(id.clone(), t1, by),
        ];
        let out = weekly_cycles(Some(&id), &resets, &cycles);
        let kinds: Vec<_> = out.iter().map(|c| c.kind).collect();
        assert_eq!(
            kinds,
            vec![Some(ResetKind::Scheduled), Some(ResetKind::Early)]
        );
    }

    #[test]
    fn a_read_that_panics_still_answers() {
        let now = Utc::now();
        let d = caught(now, || panic!("boom"));
        assert_eq!(
            d.usage.err().as_deref(),
            Some("cswap failed while reading: boom")
        );
    }

    #[test]
    fn sums_saturate_instead_of_wrapping() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        let e = entry(d, "m", u64::MAX - 1, Some(1.0));
        let s = sum(&[e.clone(), e], |_| true);
        assert_eq!(s.tokens, u64::MAX);
    }

    pub fn entry(day: NaiveDate, model: &str, tokens: u64, dollars: Option<f64>) -> Entry {
        Entry {
            day,
            agent: "claude".into(),
            account: "claude-1".into(),
            model: model.into(),
            project: "/home/me/app".into(),
            space: "Dev".into(),
            totals: Totals {
                tokens: Tokens {
                    input: tokens,
                    ..Tokens::default()
                },
                total_tokens: tokens,
                dollars,
                priced_dollars: dollars.unwrap_or(0.0),
                unpriced_models: if dollars.is_none() {
                    vec![model.to_string()]
                } else {
                    Vec::new()
                },
            },
        }
    }

    #[test]
    fn an_unpriced_model_makes_the_whole_sum_unknown() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let entries = [
            entry(d, "opus", 100, Some(1.5)),
            entry(d, "mystery", 50, None),
        ];
        let all = sum(&entries, |_| true);
        assert_eq!(all.tokens, 150);
        assert_eq!(all.dollars(), None);
        assert_eq!(all.priced, 1.5);
        let priced = sum(&entries, |e| e.model == "opus");
        assert_eq!(priced.dollars(), Some(1.5));
    }

    #[test]
    fn a_quarter_has_thirteen_weekly_bars_ending_today() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
        assert_eq!(Range::Quarter.slots(), 13);
        assert_eq!(Range::Quarter.slot(today, 12).1, today);
        let (from, to) = Range::Week.bounds(today);
        assert_eq!((to - from).num_days(), 6);
        assert_eq!(Range::Week.slot(today, 6), (today, today));
        assert_eq!(Range::Month.slots(), 30);
    }

    #[test]
    fn groups_are_largest_first_and_value_order_puts_dollars_first() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let mut cheap = entry(d, "haiku", 1000, Some(0.1));
        cheap.space = "Big".into();
        let mut dear = entry(d, "opus", 10, Some(5.0));
        dear.space = "Small".into();
        let entries = [cheap, dear];
        let g = groups(&entries, GroupBy::Model, |_| true);
        assert_eq!(g[0].0, "haiku");
        let v = groups_by_value(&entries, |_| true, |e| &e.space);
        assert_eq!(v[0].0, "Small");
    }
}
