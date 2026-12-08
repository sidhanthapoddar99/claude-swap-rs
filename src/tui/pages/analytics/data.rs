//! What the Analytics page shows, read off the UI thread: this computer's
//! tokens and their list-price value from the agents' logs, and each
//! account's weekly cycles from its quota samples. Drawing a frame only
//! regroups what is here; it never touches a file.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, NaiveDate, Utc};

use crate::model::{Snapshot, Window};
use crate::store::{Account, Registry, Settings};
use crate::usage::ledger::{CycleTotals, Entry, Totals};
use crate::usage::resets::{self, ResetKind as ClosedKind};
use crate::usage::samples::{Sample, SampleSource, WindowId};

pub use crate::usage::resets::{Event, EventKind as ResetKind, Point};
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
    /// Quota trends loaded alongside the rest of the Analytics page.
    pub history: HashMap<String, QuotaHistory>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    pub window: WindowId,
    pub points: Vec<Point>,
    pub gaps: Vec<(DateTime<Utc>, DateTime<Utc>)>,
    pub events: Vec<Event>,
    pub deadline: Option<DateTime<Utc>>,
    pub projection: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CycleRow {
    pub start: DateTime<Utc>,
    pub end: Option<DateTime<Utc>>,
    pub end_kind: Option<ResetKind>,
    pub used_at_end: Option<f64>,
    pub peak: Option<f64>,
    pub gained: f64,
    pub restores: usize,
    pub restored_points: f64,
    pub(super) restore_times: Vec<DateTime<Utc>>,
    pub readings: usize,
    pub longest_gap: Duration,
    pub tokens: Option<Sum>,
    pub models: Vec<ModelShare>,
}

impl CycleRow {
    pub fn restores_so_far(&self, time: DateTime<Utc>) -> usize {
        self.restore_times
            .partition_point(|&restored| restored <= time)
    }
}

/// Use the existing value formatting and priced floor for a model share.
pub type Amount = Sum;

#[derive(Debug, Clone, PartialEq)]
pub struct ModelShare {
    pub model: String,
    pub tokens: u64,
    pub value: Amount,
}

#[derive(Debug, Clone)]
pub struct QuotaHistory {
    pub series: Series,
    /// Newest first, with the active cycle first when its start is known.
    pub cycles: Vec<CycleRow>,
}

#[allow(dead_code)] // Used by the v3 renderer.
impl Data {
    pub fn series(&self, account: &str, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<Series> {
        let history = self
            .history
            .get(account)
            .context("no quota history for this account")?;
        history.series.in_range(from, to)
    }

    pub fn cycle_rows(&self, account: &str) -> &[CycleRow] {
        self.history
            .get(account)
            .map_or(&[], |h| h.cycles.as_slice())
    }
}

impl Series {
    fn in_range(&self, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<Self> {
        anyhow::ensure!(from <= to, "quota range start must be at or before its end");
        let includes = |time| (from..=to).contains(&time);
        Ok(Self {
            window: self.window.clone(),
            points: self
                .points
                .iter()
                .filter(|p| includes(p.t))
                .cloned()
                .collect(),
            gaps: self
                .gaps
                .iter()
                .filter_map(|&(a, b)| (a < to && b > from).then_some((a.max(from), b.min(to))))
                .collect(),
            events: self
                .events
                .iter()
                .filter(|e| includes(e.t))
                .cloned()
                .collect(),
            deadline: self.deadline,
            projection: self.projection,
        })
    }
}

/// Min, max and last reading by time bucket, including the right endpoint.
#[allow(dead_code)] // Used by the v3 renderer.
pub fn bucket(
    points: &[Point],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    buckets: usize,
) -> Vec<Option<(f64, f64, f64)>> {
    let mut out = vec![None; buckets];
    if buckets == 0 || from > to {
        return out;
    }
    let nanos =
        |d: Duration| i128::from(d.num_seconds()) * 1_000_000_000 + i128::from(d.subsec_nanos());
    let span = nanos(to - from);
    for point in points.iter().filter(|p| (from..=to).contains(&p.t)) {
        let at = if span == 0 {
            0
        } else {
            (nanos(point.t - from) * buckets as i128 / span).min(buckets as i128 - 1) as usize
        };
        let used = point.used;
        out[at] = Some(
            out[at].map_or((used, used, used), |(lo, hi, _): (f64, f64, f64)| {
                (lo.min(used), hi.max(used), used)
            }),
        );
    }
    out
}

#[derive(Debug, Clone, Default)]
pub struct Usage {
    pub entries: Vec<Entry>,
    /// Log lines that could not be read, so the totals may be short.
    pub skipped: u64,
    pub cycles: CycleTotals,
}

/// The followed quota window of one account, cycle by cycle.
#[derive(Debug, Clone, Default)]
pub struct Quota {
    /// The closed cycles of the followed window, oldest first.
    pub cycles: Vec<Cycle>,
    /// Why the samples could not be read.
    pub error: Option<String>,
}

impl Quota {
    fn track_cycles(
        &mut self,
        totals: &mut CycleTotals,
        account: &str,
        active_start: Option<DateTime<Utc>>,
    ) {
        if let Some(start) = active_start {
            if let Some(last) = self.cycles.last_mut() {
                // Share one boundary when scheduled readings vary within
                // the reset detector's tolerance, or when an early reset's
                // first post-reset poll is later than the live anchor.
                if last.start < start && same_boundary(last.kind, last.end, start) {
                    last.end = start;
                }
            }
            totals.track(account, start, None);
        }
        for cycle in &self.cycles {
            if active_start.is_none_or(|start| cycle.end <= start) {
                totals.track(account, cycle.start, Some(cycle.end));
            }
        }
    }
}

/// One quota cycle that has reset.
#[derive(Debug, Clone, PartialEq)]
pub struct Cycle {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    points: std::ops::Range<usize>,
    /// Scheduled or early; `None` when there was no reset time to compare.
    pub kind: Option<ClosedKind>,
}

fn same_boundary(kind: Option<ClosedKind>, measured: DateTime<Utc>, vendor: DateTime<Utc>) -> bool {
    match kind {
        Some(ClosedKind::Scheduled) => (measured - vendor).abs() <= resets::JITTER,
        Some(ClosedKind::Early) => vendor <= measured,
        None => false,
    }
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

/// A saved reading can describe the live cycle only while the fetch is
/// healthy and its deadline has not passed.
pub fn current_window(acc: &Account, now: DateTime<Utc>) -> Option<&Window> {
    if acc.meta.refresh.error.is_some() {
        return None;
    }
    followed(acc.snapshot()?).filter(|w| !w.rolled_over(now))
}

/// Start of the vendor-reported window, including monthly and daily limits.
pub fn cycle_start(w: &Window, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let len = Duration::try_seconds(w.window_secs?)?;
    let start = w.resets_at?.checked_sub_signed(len)?;
    (len > Duration::zero() && start <= now && !w.rolled_over(now)).then_some(start)
}

/// Whole-cycle extrapolation based on the time of the reading. Wait for
/// both 10% of the window and a day (a quarter of shorter windows).
pub fn projection(w: &Window, fetched_at: DateTime<Utc>) -> Option<f64> {
    let elapsed = w.elapsed_pct(fetched_at)?;
    let since = fetched_at - cycle_start(w, fetched_at)?;
    let minimum = (Duration::try_seconds(w.window_secs?)? / 4).min(Duration::days(1));
    if elapsed < 10.0 || since < minimum {
        return None;
    }
    w.projected_pct(fetched_at)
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
        history: HashMap::new(),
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
                history: HashMap::new(),
            }
        }
    };
    let settings = Settings::load().unwrap_or_default();
    let dir = crate::paths::usage_dir();
    let mut quotas = HashMap::new();
    let mut history = HashMap::new();
    let mut totals = CycleTotals::new(now);
    for acc in &registry.accounts {
        let key = acc.key();
        let start = current_window(acc, now).and_then(|w| cycle_start(w, now));
        match quota_history(acc, &settings, now, start) {
            Ok((mut quota, series, cycles)) => {
                quota.track_cycles(&mut totals, &key, start);
                history.insert(key.clone(), QuotaHistory { series, cycles });
                quotas.insert(key, quota);
            }
            Err(error) => {
                quotas.insert(
                    key,
                    Quota {
                        error: Some(format!("{error:#}")),
                        ..Quota::default()
                    },
                );
            }
        }
    }
    let usage = crate::usage::ledger::entries(&dir, &registry, &mut totals)
        .map(|(entries, skipped)| Usage {
            entries,
            skipped,
            cycles: totals,
        })
        .map_err(|e| format!("{e:#}"));
    if let Ok(usage) = &usage {
        for (key, history) in &mut history {
            let active = registry
                .get(key)
                .and_then(|acc| cycle_start(current_window(acc, now)?, now));
            let mut closed = quotas[key].cycles.iter().rev();
            for cycle in &mut history.cycles {
                // The vendor anchor is shared by the adjacent request
                // intervals. Quota readings stay with the detector's cycle.
                let (start, end) = if cycle.end.is_none() {
                    (active.unwrap_or(cycle.start), None)
                } else {
                    let cut = closed.next().expect("one token cutoff per closed cycle");
                    (cut.start, Some(cut.end))
                };
                cycle.tokens = cycle_sum(usage, key, start, end);
                if let Some(models) = usage.cycles.models(key, start, end) {
                    cycle.models = models
                        .into_iter()
                        .map(|(model, totals)| {
                            let mut value = Sum::default();
                            value.add_totals(&totals);
                            ModelShare {
                                model: model.to_owned(),
                                tokens: totals.total_tokens,
                                value,
                            }
                        })
                        .collect();
                }
            }
        }
    }
    // Prices go stale; the same quiet check `cswap usage report` makes.
    crate::usage::prices::maybe_update(&dir);
    Data {
        loaded_at: now,
        today,
        usage,
        quotas,
        history,
    }
}

fn cycle_rows(
    series: &Series,
    closed: &[Cycle],
    active: Option<(DateTime<Utc>, std::ops::Range<usize>)>,
    now: DateTime<Utc>,
) -> Vec<CycleRow> {
    active
        .into_iter()
        .map(|(start, points)| {
            cycle_row(
                &series.points[points],
                &series.events,
                start,
                None,
                None,
                now,
            )
        })
        .chain(closed.iter().rev().map(|cycle| {
            cycle_row(
                &series.points[cycle.points.clone()],
                &series.events,
                cycle.start,
                Some(cycle.end),
                cycle.kind,
                now,
            )
        }))
        .collect()
}

fn cycle_row(
    readings: &[Point],
    events: &[Event],
    start: DateTime<Utc>,
    end: Option<DateTime<Utc>>,
    kind: Option<ClosedKind>,
    now: DateTime<Utc>,
) -> CycleRow {
    let mut previous = start;
    let mut longest_gap = Duration::zero();
    let mut gained = 0.0;
    let mut used = 0.0_f64;
    for point in readings {
        longest_gap = longest_gap.max(point.t - previous);
        previous = point.t;
        gained += (point.used - used).max(0.0);
        used = point.used;
    }
    longest_gap = longest_gap.max(end.unwrap_or(now) - previous);
    let mut restore_times = Vec::new();
    let mut restored_points = 0.0;
    if let Some((first, last)) = readings.first().zip(readings.last()) {
        for event in events.iter().filter(|event| {
            event.kind == ResetKind::Restored && (first.t..=last.t).contains(&event.t)
        }) {
            restore_times.push(event.t);
            restored_points += event.before - event.after;
        }
    }
    CycleRow {
        start,
        end,
        end_kind: kind.map(|kind| match kind {
            ClosedKind::Scheduled => ResetKind::Planned,
            ClosedKind::Early => ResetKind::Early,
        }),
        used_at_end: readings.last().map(|p| p.used),
        peak: readings.iter().map(|p| p.used).reduce(f64::max),
        gained,
        restores: restore_times.len(),
        restored_points,
        restore_times,
        readings: readings.len(),
        longest_gap,
        tokens: None,
        models: Vec::new(),
    }
}

fn quota_history(
    account: &Account,
    settings: &Settings,
    now: DateTime<Utc>,
    active_start: Option<DateTime<Utc>>,
) -> Result<(Quota, Series, Vec<CycleRow>)> {
    let mut samples = crate::usage::samples(&account.key(), None)?;
    samples.retain(|s| s.t <= now);
    let snapshot = account.snapshot().filter(|s| s.fetched_at <= now);
    if let Some(snapshot) = snapshot {
        let at = samples.partition_point(|s| s.t < snapshot.fetched_at);
        if samples.get(at).is_none_or(|s| s.t != snapshot.fetched_at) {
            samples.insert(at, Sample::from_snapshot(snapshot, SampleSource::Dashboard));
        }
    }
    let window = snapshot
        .and_then(|s| followed(s).map(|w| window_id(s, w)))
        .map(|window| resets::identity(&window))
        .or_else(|| historical_window(&samples))
        .context("no recorded quota window")?;
    let trend = resets::trend(&samples, &window, settings);
    let quota = Quota {
        cycles: weekly_cycles(Some(&window), &trend.resets, &trend.cycles),
        error: None,
    };
    let active = active_start.map(|vendor| {
        let points = trend.active_points;
        if let Some(at) = trend.resets.last().and_then(|r| {
            let at = r.estimated_time();
            same_boundary(r.kind, at, vendor).then_some(at)
        }) {
            (at, points)
        } else {
            let from = trend.points[points.clone()].partition_point(|p| p.t < vendor);
            (vendor, points.start + from..points.end)
        }
    });
    let current = snapshot.and_then(|_| current_window(account, now));
    let graph = Series {
        window,
        points: trend.points,
        gaps: trend.gaps,
        events: trend.events,
        deadline: current.and_then(|w| w.resets_at),
        projection: current.and_then(|w| projection(w, snapshot?.fetched_at)),
    };
    let cycles = cycle_rows(&graph, &quota.cycles, active, now);
    Ok((quota, graph, cycles))
}

fn historical_window(samples: &[Sample]) -> Option<WindowId> {
    use crate::model::WindowKind;
    [
        WindowKind::Weekly,
        WindowKind::WeeklyScoped,
        WindowKind::Monthly,
        WindowKind::Daily,
    ]
    .into_iter()
    .find_map(|kind| {
        samples.iter().rev().find_map(|sample| {
            sample
                .windows
                .iter()
                .map(|w| resets::identity(&w.id))
                .find(|id| {
                    id.kind == kind
                        && sample
                            .preferred_quota_group
                            .as_ref()
                            .is_none_or(|group| id.quota_group.as_ref() == Some(group))
                })
        })
    })
}

fn cycle_window(window: Option<&WindowId>, resets: &[resets::Reset]) -> Option<WindowId> {
    use crate::model::WindowKind;
    if let Some(window) = window {
        return Some(resets::identity(window));
    }
    [
        WindowKind::Weekly,
        WindowKind::WeeklyScoped,
        WindowKind::Monthly,
        WindowKind::Daily,
    ]
    .into_iter()
    .find_map(|kind| {
        resets
            .iter()
            .rev()
            .map(|r| resets::identity(&r.window))
            .find(|w| w.kind == kind)
    })
}

/// The cycles of one window, oldest first, each with how its reset came.
/// Without a snapshot to name the window, the account's longest-lived
/// window that has cycles is used: weekly, a weekly quota group, monthly.
pub fn weekly_cycles(
    window: Option<&WindowId>,
    resets: &[resets::Reset],
    cycles: &[resets::Cycle],
) -> Vec<Cycle> {
    let Some(wanted) = cycle_window(window, resets) else {
        return Vec::new();
    };
    let mut out: Vec<Cycle> = cycles
        .iter()
        .filter(|c| resets::identity(&c.window) == wanted)
        .map(|c| Cycle {
            start: c.start,
            end: c.end,
            points: c.points.clone(),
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
        self.add_totals(&e.totals);
    }

    fn add_totals(&mut self, totals: &Totals) {
        self.tokens = self.tokens.saturating_add(totals.total_tokens);
        self.detail += totals.tokens;
        self.priced += totals.priced_dollars;
        self.unpriced
            .extend(totals.unpriced_models.iter().map(|model| {
                if model == "unknown" {
                    "requests with no model".to_owned()
                } else {
                    model.clone()
                }
            }));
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
            Range::Quarter => 90,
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
        ((self.days() + self.slot_days() - 1) / self.slot_days()) as usize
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
        let end = today - Duration::days((self.slots() as i64 - 1 - i as i64) * self.slot_days());
        ((end - Duration::days(self.slot_days() - 1)).max(from), end)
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

/// Local requests inside the supplied quota cycle. `None` means the
/// boundaries were unavailable at load time. A tracked empty cycle has zero.
pub fn cycle_sum(
    usage: &Usage,
    account: &str,
    start: DateTime<Utc>,
    end: Option<DateTime<Utc>>,
) -> Option<Sum> {
    let mut sum = Sum::default();
    sum.add_totals(&usage.cycles.get(account, start, end)?);
    Some(sum)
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

    #[test]
    fn buckets_keep_the_minimum_maximum_and_last_reading() {
        let start = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let points = [(0, 10.0), (1, 99.0), (2, 40.0), (12, 60.0)]
            .into_iter()
            .map(|(second, used)| Point {
                t: start + Duration::seconds(second),
                used,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            bucket(&points, start, start + Duration::seconds(12), 3),
            vec![Some((10.0, 99.0, 40.0)), None, Some((60.0, 60.0, 60.0))]
        );
    }

    #[test]
    fn five_restores_share_one_cycle_and_gain_more_than_100_points() {
        use crate::usage::samples::SampleWindow;

        let start = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let end = start + Duration::weeks(1);
        let id = wid(WindowKind::Weekly, None);
        let readings = [
            (-1, 92.0),
            (1, 100.0),
            (2, 10.0),
            (24, 65.0),
            (25, 31.0),
            (48, 99.0),
            (49, 3.0),
            (120, 100.0),
            (121, 63.0),
            (122, 99.0),
            (123, 58.0),
            (167, 100.0),
            (169, 0.0),
        ];
        let samples: Vec<_> = readings
            .into_iter()
            .map(|(hour, used_pct)| {
                let resets_at = match hour {
                    ..=0 => start,
                    168.. => end + Duration::weeks(1),
                    _ => end,
                };
                Sample {
                    t: start + Duration::hours(hour),
                    source: SampleSource::Background,
                    also_observed_by: Vec::new(),
                    preferred_quota_group: None,
                    windows: vec![SampleWindow {
                        id: id.clone(),
                        used_pct,
                        resets_at: Some(resets_at),
                        window_secs: Some(7 * 86_400),
                    }],
                    credits: None,
                }
            })
            .collect();
        let trend = resets::trend(&samples, &id, &Settings::default());
        assert_eq!(trend.cycles.len(), 1);
        assert_eq!(
            trend.events.iter().map(|e| e.kind).collect::<Vec<_>>(),
            [vec![ResetKind::Restored; 5], vec![ResetKind::Planned]].concat()
        );
        assert_eq!(trend.events.last().unwrap().t, end);
        let series = Series {
            window: id.clone(),
            points: trend.points,
            gaps: trend.gaps,
            events: trend.events,
            deadline: None,
            projection: None,
        };
        let closed = weekly_cycles(Some(&id), &trend.resets, &trend.cycles);
        let rows = cycle_rows(&series, &closed, None, end + Duration::hours(1));
        let row = &rows[0];
        assert_eq!((row.start, row.end), (start, Some(end)));
        assert_eq!(row.end_kind, Some(ResetKind::Planned));
        assert_eq!(
            (row.gained, row.restores, row.restored_points),
            (398.0, 5, 298.0)
        );
        assert_eq!((row.peak, row.used_at_end), (Some(100.0), Some(100.0)));
        assert_eq!(row.readings, 11);
        assert_eq!(row.longest_gap, Duration::hours(71));
    }

    #[test]
    fn a_monthly_cycle_starts_thirty_days_before_its_deadline() {
        let now = DateTime::parse_from_rfc3339("2026-06-08T12:00:00Z")
            .unwrap()
            .to_utc();
        let mut w = window(now + Duration::days(28));
        w.kind = WindowKind::Monthly;
        w.window_secs = Some(30 * 86_400);
        assert_eq!(cycle_start(&w, now), Some(now - Duration::days(2)));
        w.resets_at = Some(now);
        assert_eq!(cycle_start(&w, now), None);
    }

    #[test]
    fn quota_readings_stay_in_their_cycles_across_jitter_in_both_directions() {
        use crate::{harness::Harness, testutil::Sandbox, usage::samples::SampleWindow};

        let deadline = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let previous = deadline - Duration::weeks(1);
        let now = deadline + Duration::minutes(3);
        let id = wid(WindowKind::Weekly, None);
        for offset in [-60, 60] {
            let sb = Sandbox::new();
            sb.native(Harness::Claude);
            let mut account = Registry::load().unwrap().get("claude-0").unwrap().clone();
            let vendor = deadline + Duration::seconds(offset);
            let due = vendor + Duration::weeks(1);
            let sample = |t, resets_at, used_pct| Sample {
                t,
                source: SampleSource::Background,
                also_observed_by: Vec::new(),
                preferred_quota_group: None,
                windows: vec![SampleWindow {
                    id: id.clone(),
                    used_pct,
                    resets_at: Some(resets_at),
                    window_secs: Some(604_800),
                }],
                credits: None,
            };
            let restore = previous + Duration::seconds(60);
            crate::usage::samples::write(
                &account,
                [
                    sample(previous - Duration::seconds(10), previous, 80.0),
                    sample(previous + Duration::seconds(10), deadline, 38.0),
                    sample(restore, deadline, 10.0),
                    sample(deadline - Duration::seconds(40), deadline, 95.0),
                    sample(deadline + Duration::seconds(30), due, 2.0),
                ],
                now,
                30,
            )
            .unwrap();
            let mut current = window(due);
            current.used_pct = 3.0;
            let mut snapshot = Snapshot::new(vec![current]);
            snapshot.fetched_at = deadline + Duration::seconds(110);
            account.meta.refresh.data = Some(snapshot);
            let (mut quota, series, rows) =
                quota_history(&account, &Settings::default(), now, Some(vendor)).unwrap();
            let [active, closed] = rows.as_slice() else {
                panic!("expected two cycles: {rows:?}");
            };
            assert_eq!((closed.end, active.start), (Some(deadline), deadline));
            assert_eq!(
                (
                    closed.used_at_end,
                    closed.peak,
                    closed.gained,
                    closed.readings
                ),
                (Some(95.0), Some(95.0), 123.0, 3)
            );
            assert_eq!(
                (
                    active.used_at_end,
                    active.peak,
                    active.gained,
                    active.readings
                ),
                (Some(3.0), Some(3.0), 3.0, 2)
            );
            assert_eq!(
                (closed.restores, closed.restored_points, active.restores),
                (1, 28.0, 0)
            );

            let clipped = series
                .in_range(restore + Duration::seconds(1), now)
                .unwrap();
            assert!(!clipped.events.iter().any(|e| e.kind == ResetKind::Restored));
            assert_eq!(closed.restores_so_far(restore - Duration::seconds(1)), 0);
            assert_eq!(closed.restores_so_far(deadline - Duration::seconds(40)), 1);
            let mut totals = CycleTotals::new(now);
            quota.track_cycles(&mut totals, &account.key(), Some(vendor));
            assert!(totals.get(&account.key(), previous, Some(vendor)).is_some());
            assert!(totals.get(&account.key(), vendor, None).is_some());
        }
    }

    #[test]
    fn a_scheduled_reset_with_deadline_jitter_keeps_the_closed_cycle_total() {
        use crate::{harness::Harness, testutil::Sandbox};
        use serde_json::json;
        use std::fs;

        let sandbox = Sandbox::new();
        let project = sandbox.native(Harness::Claude).join("projects/test");
        fs::create_dir_all(&project).unwrap();
        let active = DateTime::parse_from_rfc3339("2026-06-07T12:00:00Z")
            .unwrap()
            .to_utc();
        let now = active + Duration::hours(1);
        let prior = active - Duration::weeks(1);
        let transcript: String = [(active - Duration::milliseconds(300), 300), (active, 100)]
            .into_iter()
            .enumerate()
            .map(|(i, (time, tokens))| {
                let record = json!({
                    "type": "assistant",
                    "timestamp": time,
                    "sessionId": "test",
                    "message": {
                        "id": i.to_string(),
                        "model": "claude-opus-5-5",
                        "usage": { "output_tokens": tokens }
                    }
                });
                format!("{record}\n")
            })
            .collect();
        fs::write(project.join("test.jsonl"), transcript).unwrap();
        let registry = Registry::load().unwrap();
        let dir = crate::paths::usage_dir();
        for jitter in [600, -600] {
            let mut quota = Quota {
                cycles: vec![Cycle {
                    start: prior,
                    end: active + Duration::milliseconds(jitter),
                    points: 0..0,
                    kind: Some(ClosedKind::Scheduled),
                }],
                ..Quota::default()
            };
            let mut cycles = CycleTotals::new(now);
            quota.track_cycles(&mut cycles, "claude-0", Some(active));
            let (entries, skipped) =
                crate::usage::ledger::entries(&dir, &registry, &mut cycles).unwrap();
            let usage = Usage {
                entries,
                skipped,
                cycles,
            };
            let closed = &quota.cycles[0];
            let total = cycle_sum(&usage, "claude-0", closed.start, Some(closed.end)).unwrap();
            assert_eq!(closed.end, active);
            assert_eq!(total.tokens, 300);
            assert_eq!(total.dollars(), Some(0.006));
            assert_eq!(
                cycle_sum(&usage, "claude-0", active, None).unwrap().tokens,
                100
            );
        }
    }

    #[test]
    fn a_failed_fetch_or_an_expired_deadline_has_no_live_cycle() {
        let now = Utc::now();
        let mut acc = Account {
            harness: crate::harness::Harness::Grok,
            meta: crate::store::AccountMeta::default(),
        };
        acc.meta.refresh.data = Some(Snapshot::new(vec![window(now + Duration::hours(1))]));
        assert!(current_window(&acc, now).is_some());
        acc.meta.refresh.error = Some("unavailable".to_string());
        assert!(current_window(&acc, now).is_none());
        acc.meta.refresh.error = None;
        assert!(current_window(&acc, now + Duration::hours(2)).is_none());
    }

    #[test]
    fn projection_waits_for_a_day_and_uses_the_time_of_the_reading() {
        let start = DateTime::parse_from_rfc3339("2026-06-08T12:00:00Z")
            .unwrap()
            .to_utc();
        let w = window(start + Duration::days(7));
        assert_eq!(projection(&w, start + Duration::hours(16)), None);
        let projected = projection(&w, start + Duration::hours(62)).unwrap();
        assert!((projected - 108.39).abs() < 0.01);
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
            points: 0..0,
        }
    }

    fn reset(
        window: WindowId,
        after: DateTime<Utc>,
        by: DateTime<Utc>,
        expected: Option<DateTime<Utc>>,
        kind: Option<ClosedKind>,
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
            observed_at: None,
        }
    }

    #[test]
    fn an_account_without_a_snapshot_keeps_its_quota_group_history() {
        let now = Utc::now();
        let id = wid(WindowKind::WeeklyScoped, Some("Gemini"));
        let c = raw_cycle(
            id.clone(),
            now - Duration::weeks(2),
            now - Duration::weeks(1),
        );
        let r = reset(id, c.end, c.end, None, None);
        assert_eq!(weekly_cycles(None, &[r], &[c]).len(), 1);
        let m = wid(WindowKind::Monthly, None);
        let c = raw_cycle(
            m.clone(),
            now - Duration::days(60),
            now - Duration::days(30),
        );
        let r = reset(m, c.end, c.end, None, None);
        assert_eq!(weekly_cycles(None, &[r], &[c]).len(), 1);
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
            reset(id.clone(), after, by, Some(t1), Some(ClosedKind::Scheduled)),
            reset(id.clone(), after, by, None, Some(ClosedKind::Early)),
        ];
        let cycles = [
            raw_cycle(id.clone(), now - Duration::weeks(4), t1),
            raw_cycle(id.clone(), t1, by),
        ];
        let out = weekly_cycles(Some(&id), &resets, &cycles);
        let kinds: Vec<_> = out.iter().map(|c| c.kind).collect();
        assert_eq!(
            kinds,
            vec![Some(ClosedKind::Scheduled), Some(ClosedKind::Early)]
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
    fn the_unpriced_list_names_requests_with_no_recorded_model() {
        let d = NaiveDate::from_ymd_opt(2026, 6, 7).unwrap();
        let entries = [
            entry(d, "unknown", 20, None),
            entry(d, "example-model", 30, None),
            entry(d, "opus", 100, Some(1.5)),
        ];
        let total = sum(&entries, |_| true);
        assert_eq!(
            total.unpriced,
            BTreeSet::from([
                "example-model".to_owned(),
                "requests with no model".to_owned()
            ])
        );
        assert_eq!(total.tokens, 150);
        assert_eq!(total.dollars(), None);
        assert_eq!(total.priced, 1.5);
    }

    #[test]
    fn the_ninety_day_range_has_no_extra_day_or_gap() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
        assert_eq!(Range::Quarter.slots(), 13);
        assert_eq!(Range::Quarter.slot(today, 12).1, today);
        let (first, last) = Range::Quarter.bounds(today);
        assert_eq!((last - first).num_days() + 1, 90);
        assert_eq!(
            Range::Quarter.slot(today, 0),
            (first, first + Duration::days(5))
        );
        assert_eq!(Range::Quarter.slot(today, 1).0, first + Duration::days(6));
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
