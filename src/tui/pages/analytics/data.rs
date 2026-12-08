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

/// The cycles of one window, oldest first, each with how its reset came.
/// Without a snapshot to name the window, the account-wide week is used.
pub fn weekly_cycles(
    window: Option<&WindowId>,
    resets: &[resets::Reset],
    cycles: &[resets::Cycle],
) -> Vec<Cycle> {
    use crate::model::WindowKind;
    let wanted = match window {
        Some(w) => resets::identity(w),
        None => match cycles
            .iter()
            .map(|c| resets::identity(&c.window))
            .find(|w| w.kind == WindowKind::Weekly)
        {
            Some(w) => w,
            None => return Vec::new(),
        },
    };
    let mut out: Vec<Cycle> = cycles
        .iter()
        .filter(|c| resets::identity(&c.window) == wanted)
        .map(|c| Cycle {
            start: c.start,
            end: c.end,
            used: c.used_at_end,
            peak: c.peak_used,
            // A cycle ends at the reset that bounds it.
            kind: resets
                .iter()
                .filter(|r| resets::identity(&r.window) == wanted)
                .find(|r| c.end > r.after && c.end <= r.by)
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
        self.tokens += e.totals.total_tokens;
        self.detail += e.totals.tokens;
        self.priced += e.totals.priced_dollars;
        self.unpriced
            .extend(e.totals.unpriced_models.iter().cloned());
    }

    pub fn merge(&mut self, other: &Sum) {
        self.tokens += other.tokens;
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
/// cycle it starts, since the ledger keeps whole days.
pub fn cycle_days(start: DateTime<Utc>, end: Option<DateTime<Utc>>) -> impl Fn(&Entry) -> bool {
    let local = |t: DateTime<Utc>| t.with_timezone(&chrono::Local).date_naive();
    let from = local(start);
    let to = end.map(local);
    move |e: &Entry| e.day >= from && to.is_none_or(|to| e.day < to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::ledger::Totals;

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
