//! What the Analytics page shows, read off the UI thread: this computer's
//! tokens and their list-price value from the agents' logs, and each
//! account's cycles, from reset to reset, from its quota samples. Drawing a frame only
//! regroups what is here; it never touches a file.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, NaiveDate, Utc};

use crate::model::{Snapshot, Window};
use crate::store::{Account, Registry, Settings};
use crate::usage::ledger::{CycleTotals, Entry, KindTotals, Totals};
use crate::usage::resets;
use crate::usage::samples::{Sample, WindowId};
use crate::usage::{cycles, cycles::Cycle};

use super::rows;

#[cfg(test)]
pub use crate::usage::resets::ResetKind;
pub use crate::usage::resets::{Cause, Event, Point};
use crate::usage::tokens::{ByKind, TokenKind, Tokens};

/// Everything one load read.
#[derive(Debug, Clone)]
pub struct Data {
    pub loaded_at: DateTime<Utc>,
    /// The local day the load ran on: the last day of every chart.
    pub today: NaiveDate,
    /// This computer's usage, or why the logs could not be read.
    pub usage: Result<Usage, String>,
    /// Why an account's readings could not be read, by account key.
    pub unread: HashMap<String, String>,
    /// The readings of every other account, and its cycles.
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

/// A cycle: from one reset to the next of any kind, or from the last one to
/// now.
#[derive(Debug, Clone, PartialEq)]
pub struct CycleRow {
    pub start: DateTime<Utc>,
    /// `None` for the open one.
    pub end: Option<DateTime<Utc>>,
    /// The reset that ended it, `None` for the open one.
    pub cause: Option<Cause>,
    #[cfg(test)]
    pub end_kind: Option<ResetKind>,
    pub used_at_end: Option<f64>,
    pub peak: Option<f64>,
    /// What was used already when it began: what a partial reset left.
    pub left_over: f64,
    /// Every rise in it added up, from there.
    pub gained: f64,
    pub readings: usize,
    pub longest_gap: Duration,
    pub tokens: Option<Sum>,
    pub models: Vec<ModelShare>,
}

impl CycleRow {
    /// Does it hold this moment?
    pub fn holds(&self, time: DateTime<Utc>) -> bool {
        self.start <= time && self.end.is_none_or(|end| time < end)
    }
}

/// A row of the cycle table: a cycle, and the key of the account it is of.
#[derive(Debug, Clone, Copy)]
pub struct Listed<'a> {
    pub account: &'a str,
    pub row: &'a CycleRow,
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

impl Data {
    pub fn cycle_rows(&self, account: &str) -> &[CycleRow] {
        self.history
            .get(account)
            .map_or(&[], |h| h.cycles.as_slice())
    }

    /// The cycle in progress: the newest, while nothing has ended it.
    pub fn open_cycle(&self, account: &str) -> Option<&CycleRow> {
        self.cycle_rows(account).first().filter(|c| c.end.is_none())
    }

    /// The cycles of these accounts in one list, the newest start first.
    pub fn listed(&self, accounts: impl Iterator<Item = String>) -> Vec<Listed<'_>> {
        let mut out: Vec<Listed> = accounts
            .filter_map(|key| self.history.get_key_value(&key))
            .flat_map(|(account, h)| h.cycles.iter().map(move |row| Listed { account, row }))
            .collect();
        out.sort_by_key(|l| std::cmp::Reverse(l.row.start));
        out
    }

    /// Does an account have any cycle on record, or, for none, any account
    /// but the ones in `left_out`?
    pub fn has_cycles(&self, account: Option<&str>, left_out: &HashSet<String>) -> bool {
        match account {
            Some(key) => !self.cycle_rows(key).is_empty(),
            None => self
                .history
                .iter()
                .any(|(key, h)| !left_out.contains(key) && !h.cycles.is_empty()),
        }
    }

    /// The first reading of an account's limit, or, for none, of any
    /// account's but the ones in `left_out`.
    pub fn first_reading(
        &self,
        account: Option<&str>,
        left_out: &HashSet<String>,
    ) -> Option<DateTime<Utc>> {
        self.history
            .iter()
            .filter(|(key, _)| match account {
                Some(a) => a == key.as_str(),
                None => !left_out.contains(key.as_str()),
            })
            .filter_map(|(_, h)| h.series.points.first().map(|p| p.t))
            .min()
    }

    /// The first day this computer used anything `keep` accepts.
    pub fn first_day(&self, keep: impl Fn(&Entry) -> bool) -> Option<NaiveDate> {
        let usage = self.usage.as_ref().ok()?;
        usage
            .entries
            .iter()
            .filter(|e| keep(e))
            .map(|e| e.day)
            .min()
    }
}

/// Min, max and last reading by time bucket, including the right endpoint.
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
        unread: HashMap::new(),
        history: HashMap::new(),
    }
}

/// Read everything. Slow: it brings the token ledger up to date, which can
/// mean reading the agents' new logs. Run it on its own thread.
pub fn load(now: DateTime<Utc>) -> Data {
    let today = now.with_timezone(&chrono::Local).date_naive();
    let registry = match Registry::load() {
        Ok(r) => r,
        Err(e) => return failed(now, format!("{e:#}")),
    };
    let settings = Settings::load().unwrap_or_default();
    let globals = match crate::global::Book::load() {
        Ok(book) => book,
        Err(e) => return failed(now, format!("{e:#}")),
    };
    let dir = crate::paths::usage_dir();
    let mut unread = HashMap::new();
    let mut read = Vec::new();
    let mut totals = CycleTotals::new(now);
    for acc in &registry.accounts {
        let key = acc.key();
        match quota_history(acc, &settings, now, &globals.entries) {
            Ok((series, cycles)) => {
                rows::track(&mut totals, &key, &cycles);
                read.push((key, series, cycles));
            }
            Err(error) => {
                unread.insert(key, format!("{error:#}"));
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
    let history = read
        .into_iter()
        .map(|(key, series, cycles)| {
            let cycles = rows::rows(&cycles, &series.points, &key, usage.as_ref().ok(), now);
            (key, QuotaHistory { series, cycles })
        })
        .collect();
    // Prices go stale; the same quiet check `cswap usage report` makes.
    // A model with no price starts a search of its own.
    let entries = usage.iter().flat_map(|u| &u.entries);
    let unpriced: BTreeSet<&String> = entries.flat_map(|e| &e.totals.unpriced_models).collect();
    crate::usage::prices::maybe_update(&dir, unpriced);
    Data {
        loaded_at: now,
        today,
        usage,
        unread,
        history,
    }
}

/// The readings of the limit an account is followed by, and its cycles,
/// oldest first.
fn quota_history(
    account: &Account,
    settings: &Settings,
    now: DateTime<Utc>,
    entries: &[crate::global::Entry],
) -> Result<(Series, Vec<Cycle>)> {
    let samples = crate::usage::readings(account, now)?;
    let snapshot = account.snapshot().filter(|s| s.fetched_at <= now);
    let window = snapshot
        .and_then(|s| followed(s).map(|w| WindowId::of(s, w)))
        .map(|window| resets::identity(&window))
        .or_else(|| historical_window(&samples))
        .context("no recorded quota window")?;
    let mut trend = resets::trend(&samples, &window, settings);
    trend.announce(account.harness.id(), entries);
    let live = crate::usage::live_start(account, &window, now);
    let cycles = cycles::cycles(&window, &trend, live);
    let current = snapshot.and_then(|_| current_window(account, now));
    let start = live.and_then(|live| cycles::current_cycle_start(&cycles, live));
    let series = Series {
        window,
        points: trend.points,
        gaps: trend.gaps,
        events: trend.events,
        deadline: current.and_then(|w| w.resets_at),
        projection: current
            .zip(start)
            .and_then(|(w, start)| start.lands(w, snapshot?.fetched_at)),
    };
    Ok((series, cycles))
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

// ------------------------------------------------------------------ sums

/// Tokens and dollars added up. The dollars are known only when every
/// model in the sum has a price: a partial figure is never shown as whole.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sum {
    pub tokens: u64,
    pub detail: Tokens,
    pub by_kind: ByKind<KindTotals>,
    pub priced: f64,
    pub unpriced: BTreeSet<String>,
    /// The models valued at models.dev's price.
    pub models_dev: BTreeSet<String>,
}

impl Sum {
    pub fn of(totals: &Totals) -> Sum {
        let mut sum = Sum::default();
        sum.add_totals(totals);
        sum
    }

    pub fn add(&mut self, e: &Entry) {
        self.add_totals(&e.totals);
    }

    fn add_totals(&mut self, totals: &Totals) {
        self.tokens = self.tokens.saturating_add(totals.total_tokens);
        self.detail += totals.tokens;
        self.add_kinds(&totals.by_kind);
        self.priced += totals.priced_dollars;
        self.unpriced
            .extend(totals.unpriced_models.iter().map(|model| {
                if model == "unknown" {
                    "requests with no model".to_owned()
                } else {
                    model.clone()
                }
            }));
        self.models_dev
            .extend(totals.models_dev_models.iter().cloned());
    }

    fn add_kinds(&mut self, more: &ByKind<KindTotals>) {
        let so_far = self.by_kind;
        self.by_kind = ByKind::of(|kind| {
            let mut sum = so_far.get(kind);
            sum += more.get(kind);
            sum
        });
    }

    /// One kind of token alone. It has no whole value when a model without a
    /// price used some of it.
    pub fn kind(&self, kind: TokenKind) -> Sum {
        let part = self.by_kind.get(kind);
        let models =
            |of: &BTreeSet<String>, has: bool| if has { of.clone() } else { BTreeSet::new() };
        Sum {
            tokens: part.tokens,
            detail: self.detail.only(kind),
            by_kind: ByKind::of(|k| {
                if k == kind {
                    part
                } else {
                    KindTotals::default()
                }
            }),
            priced: part.priced_dollars,
            unpriced: models(&self.unpriced, part.dollars.is_none()),
            models_dev: models(&self.models_dev, part.tokens > 0),
        }
    }

    pub fn merge(&mut self, other: &Sum) {
        self.tokens = self.tokens.saturating_add(other.tokens);
        self.detail += other.detail;
        self.add_kinds(&other.by_kind);
        self.priced += other.priced;
        self.unpriced.extend(other.unpriced.iter().cloned());
        self.models_dev.extend(other.models_dev.iter().cloned());
    }

    /// `k` times the sum, for an average. The split by kind of token is
    /// left out: no average shows it.
    pub fn scaled(&self, k: f64) -> Sum {
        Sum {
            tokens: (self.tokens as f64 * k).round() as u64,
            detail: Tokens::default(),
            by_kind: ByKind::default(),
            priced: self.priced * k,
            unpriced: self.unpriced.clone(),
            models_dev: self.models_dev.clone(),
        }
    }

    /// The whole value, or `None` when part of it has no price.
    pub fn dollars(&self) -> Option<f64> {
        self.unpriced.is_empty().then_some(self.priced)
    }

    /// Is there more to say of the value than the list prices?
    pub fn has_price_note(&self) -> bool {
        !self.unpriced.is_empty() || !self.models_dev.is_empty()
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

/// The day with the most tokens among the entries `keep` accepts.
pub fn busiest_day(entries: &[Entry], keep: impl Fn(&Entry) -> bool) -> Option<(NaiveDate, u64)> {
    let mut days: BTreeMap<NaiveDate, u64> = BTreeMap::new();
    for e in entries.iter().filter(|e| keep(e)) {
        let day = days.entry(e.day).or_default();
        *day = day.saturating_add(e.totals.total_tokens);
    }
    days.into_iter()
        .filter(|(_, tokens)| *tokens > 0)
        .max_by_key(|(_, tokens)| *tokens)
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
    /// The kind of token. A request has tokens of several.
    Kind,
}

impl GroupBy {
    pub const ALL: [GroupBy; 5] = [
        GroupBy::Model,
        GroupBy::Account,
        GroupBy::Agent,
        GroupBy::Space,
        GroupBy::Kind,
    ];

    pub fn word(self) -> &'static str {
        match self {
            GroupBy::Model => "model",
            GroupBy::Account => "account",
            GroupBy::Agent => "agent",
            GroupBy::Space => "space",
            GroupBy::Kind => "kind",
        }
    }

    /// What an entry is grouped by. `None` for the kind of token: an entry
    /// is in every group of it.
    fn key(self) -> Option<fn(&Entry) -> &str> {
        match self {
            GroupBy::Model => Some(|e| &e.model),
            GroupBy::Account => Some(|e| &e.account),
            GroupBy::Agent => Some(|e| &e.agent),
            GroupBy::Space => Some(|e| &e.space),
            GroupBy::Kind => None,
        }
    }
}

/// One group's share of a range: its label and its sum.
pub type Group = (String, Sum);

/// Every group in the entries `keep` accepts, the largest by tokens first.
/// The kinds of token keep their own order.
pub fn groups(entries: &[Entry], by: GroupBy, keep: impl Fn(&Entry) -> bool) -> Vec<Group> {
    let Some(key) = by.key() else {
        return kinds(&sum(entries, keep));
    };
    let mut map: BTreeMap<&str, Sum> = BTreeMap::new();
    for e in entries.iter().filter(|e| keep(e)) {
        map.entry(key(e)).or_default().add(e);
    }
    let mut out: Vec<Group> = map.into_iter().map(|(k, s)| (k.to_string(), s)).collect();
    out.sort_by(|a, b| b.1.tokens.cmp(&a.1.tokens).then(a.0.cmp(&b.0)));
    out
}

/// The kinds of token a sum has any of, by their names.
fn kinds(sum: &Sum) -> Vec<Group> {
    TokenKind::ALL
        .into_iter()
        .map(|kind| (kind.name().to_string(), sum.kind(kind)))
        .filter(|(_, s)| s.tokens > 0)
        .collect()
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
    Some(Sum::of(&usage.cycles.get(account, start, end)?))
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
    fn a_monthly_cycle_starts_thirty_days_before_its_deadline() {
        let now = DateTime::parse_from_rfc3339("2026-06-08T12:00:00Z")
            .unwrap()
            .to_utc();
        let mut w = window(now + Duration::days(28));
        w.kind = WindowKind::Monthly;
        w.window_secs = Some(30 * 86_400);
        assert_eq!(w.began(now), Some(now - Duration::days(2)));
        w.resets_at = Some(now);
        assert_eq!(w.began(now), None);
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
            totals: Totals::made_up(
                model,
                Tokens {
                    input: tokens,
                    ..Tokens::default()
                },
                dollars,
            ),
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
    fn by_kind_every_group_has_its_part_and_together_they_are_the_sum() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let mut opus = entry(d, "opus", 0, Some(0.0));
        let tokens = Tokens {
            input: 20,
            output: 40,
            cache_read: 900,
            cache_write_5m: 30,
            cache_write_1h: 10,
            reasoning: 5,
            ..Tokens::default()
        };
        opus.totals = Totals::made_up("opus", tokens, Some(3.45));
        let entries = [opus, entry(d, "mystery", 50, None)];
        let g = groups(&entries, GroupBy::Kind, |_| true);
        let brief: Vec<_> = g.iter().map(|(k, s)| (k.as_str(), s.tokens)).collect();
        assert_eq!(
            brief,
            [
                ("cache read", 900),
                ("cache write", 40),
                ("new input", 70),
                ("output", 40)
            ]
        );
        // Only new input has tokens of the model with no price.
        let whole: Vec<_> = g.iter().map(|(_, s)| s.dollars().is_some()).collect();
        assert_eq!(whole, [true, true, false, true]);
        assert_eq!(g[2].1.unpriced, BTreeSet::from(["mystery".to_owned()]));
        let mut together = Sum::default();
        g.iter().for_each(|(_, s)| together.merge(s));
        let all = sum(&entries, |_| true);
        assert_eq!(together.detail, all.detail);
        assert_eq!(
            (together.tokens, &together.unpriced),
            (all.tokens, &all.unpriced)
        );
        assert!((together.priced - all.priced).abs() < 1e-9);
        // A kind nothing used is no group.
        let none = groups(&entries, GroupBy::Kind, |e| e.model == "mystery");
        assert_eq!(none.len(), 1);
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
