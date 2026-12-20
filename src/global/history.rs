//! Local evidence for announcements. Never replace a saved observation with
//! a guess from a shorter series of readings.
use super::*;
use std::collections::HashSet;
use usage::resets::Reset;

const RANGE: Duration = Duration::hours(24);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Member {
    #[serde(flatten)]
    pub target: Target,
    pub name: String,
}

impl Member {
    fn of(account: &Account) -> Self {
        Self {
            target: Target::of(account),
            name: account.title(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Arrival {
    #[serde(flatten)]
    pub member: Member,
    pub at: DateTime<Utc>,
    pub after: DateTime<Utc>,
    pub by: DateTime<Utc>,
    pub exact: bool,
}

impl Arrival {
    /// Two limits can report the same event at different instants within
    /// overlapping (after, by] intervals. Adjacent intervals are distinct.
    pub(crate) fn matches(&self, reset: &Reset) -> bool {
        self.at == reset.t || (self.after < reset.by && reset.after < self.by)
    }

    // Labelling a chart can use overlapping readings. Reserving a drop
    // against a second promise needs stronger evidence of the same event.
    fn claims(&self, r: &Reset) -> bool {
        self.at == r.t
            || (self.after == r.after && self.by == r.by)
            || ((self.exact || r.exact) && (self.at - r.t).abs() <= usage::resets::CLOSE)
    }

    pub fn mark(&self) -> &'static str {
        if self.exact {
            ""
        } else {
            "~"
        }
    }

    pub fn difference(&self, expected: DateTime<Utc>) -> String {
        format!("{}{}", self.mark(), difference(self.at - expected))
    }

    pub fn time(&self) -> String {
        format!("{}{}", self.mark(), Zone::System.show(self.at))
    }
}

pub fn difference(delta: Duration) -> String {
    if delta.is_zero() {
        return "on time".into();
    }
    let when = if delta < Duration::zero() {
        "early"
    } else {
        "late"
    };
    let distance = if delta.abs() < Duration::minutes(1) {
        "<1m".into()
    } else {
        let zero = DateTime::UNIX_EPOCH;
        model::until(zero + delta.abs(), zero)
    };
    format!("{distance} {when}")
}

impl Entry {
    pub fn arrival(&self, account: &Account) -> Option<&Arrival> {
        self.arrivals
            .iter()
            .find(|a| a.member.target.matches(account))
    }

    fn needs_match(&self, account: &Account) -> bool {
        self.covers(account) && self.arrival(account).is_none() && self.missed.is_none()
    }

    pub(crate) fn nearest<'a>(&self, resets: impl Iterator<Item = &'a Reset>) -> Option<&'a Reset> {
        // Once closed, a later import must not turn a missed account into
        // an arrival in the usage chart. Saved matches still apply.
        if self.missed.is_some() {
            return None;
        }
        resets
            .filter(|r| r.candidate() && (r.t - self.expected).abs() <= RANGE)
            .min_by_key(|r| ((r.t - self.expected).abs(), r.t, !r.exact, r.by - r.after))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    #[serde(flatten)]
    pub entry: Entry,
    /// Eligible accounts still awaiting a reading that shows the reset.
    pub waiting: Vec<Member>,
    /// Visible before the first reading, without holding up delivery.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub no_data: Vec<Member>,
}

impl Status {
    pub fn new(entry: Entry) -> Self {
        Self {
            entry,
            waiting: vec![],
            no_data: vec![],
        }
    }

    pub fn pending_for(&self, account: &Account) -> bool {
        self.entry.needs_match(account)
    }

    /// The tree and CLI use the same membership that determined this outcome.
    pub fn accounts<'a>(&'a self, reg: &'a Registry) -> impl Iterator<Item = &'a Account> {
        reg.accounts.iter().filter(|a| {
            self.entry.arrival(a).is_some()
                || self
                    .outstanding()
                    .iter()
                    .chain(&self.entry.unseen)
                    .chain(&self.no_data)
                    .any(|m| m.target.matches(a))
        })
    }

    pub fn outstanding(&self) -> &[Member] {
        self.entry.missed.as_deref().unwrap_or(&self.waiting)
    }

    /// A promise to several accounts is fulfilled at the last arrival.
    pub fn latest(&self) -> Option<&Arrival> {
        self.entry.arrivals.iter().max_by_key(|a| a.at)
    }

    pub fn complete(&self) -> bool {
        !self.entry.arrivals.is_empty() && self.outstanding().is_empty()
    }

    pub fn expired(&self, now: DateTime<Utc>) -> bool {
        now - self.entry.expected >= RANGE
    }

    pub fn visible(&self, now: DateTime<Utc>) -> bool {
        !self.complete() && !self.expired(now)
    }

    pub fn state(&self, now: DateTime<Utc>) -> &'static str {
        if self.complete() {
            "arrived"
        } else if !self.entry.arrivals.is_empty() {
            "partial"
        } else if self.expired(now)
            && self.outstanding().is_empty()
            && !self.entry.unseen.is_empty()
        {
            "not_seen"
        } else if self.expired(now) {
            "missed"
        } else if self.entry.expected < now {
            "overdue"
        } else {
            "expected"
        }
    }

    pub fn account_lines(&self, now: DateTime<Utc>) -> Vec<String> {
        let mut lines = vec![];
        for a in &self.entry.arrivals {
            lines.push(format!(
                "{} · {} · {}",
                crate::text::replace_controls(&a.member.name),
                a.time(),
                a.difference(self.entry.expected)
            ));
            if !a.exact {
                lines.push(format!(
                    "  Between {} and {}",
                    Zone::System.show(a.after),
                    Zone::System.show(a.by)
                ));
            }
        }
        let state = if self.expired(now) {
            "never came"
        } else {
            "waiting"
        };
        for m in self.outstanding() {
            lines.push(format!(
                "{} · {state}",
                crate::text::replace_controls(&m.name)
            ));
        }
        for m in &self.no_data {
            lines.push(format!(
                "{} · no data",
                crate::text::replace_controls(&m.name)
            ));
        }
        for m in &self.entry.unseen {
            lines.push(format!(
                "{} · not seen · its login needs renewing",
                crate::text::replace_controls(&m.name)
            ));
        }
        lines
    }
}

/// Identity is independent of which account is currently able to refresh.
pub(crate) fn eligible(reg: &Registry, signed_in: &HashSet<String>, account: &Account) -> bool {
    crate::access::enabled(account)
        && signed_in.contains(&account.key())
        && !(account.is_native()
            && reg
                .profiles()
                .any(|a| signed_in.contains(&a.key()) && crate::refresh::same_usage(account, a)))
}

fn match_account(
    rows: &mut [Status],
    account: &Account,
    settings: &Settings,
    now: DateTime<Utc>,
) -> Result<()> {
    let mut claimed: Vec<_> = rows
        .iter()
        .filter_map(|r| r.entry.arrival(account).cloned())
        .collect();
    let mut open: Vec<_> = rows
        .iter_mut()
        .filter(|r| {
            r.entry.needs_match(account)
                && account
                    .meta
                    .created_at
                    .is_none_or(|t| t - r.entry.expected <= RANGE)
        })
        .collect();
    if open.is_empty() {
        return Ok(());
    }
    let samples = usage::readings(account, now)?;
    let first = samples.iter().find(|s| !s.windows.is_empty());
    let trends = std::cell::LazyCell::new(|| usage::resets::trends(&samples, settings));

    // Compare across promises, not just within each promise. If a nearer
    // match wins a drop, a promise can still take its next closest one.
    let mut pairs = vec![];
    for (i, row) in open.iter().enumerate() {
        if row.entry.expected - now > RANGE {
            continue;
        }
        for r in trends.iter().flat_map(|(_, t)| &t.resets) {
            if r.candidate() && (r.t - row.entry.expected).abs() <= RANGE {
                pairs.push((i, r));
            }
        }
    }
    pairs.sort_by_key(|&(i, r)| {
        let e = &open[i].entry;
        (
            (r.t - e.expected).abs(),
            e.expected,
            e.id,
            r.t,
            !r.exact,
            r.by - r.after,
        )
    });
    for (i, r) in pairs {
        let e = &mut open[i].entry;
        if e.arrival(account).is_some() || claimed.iter().any(|a| a.claims(r)) {
            continue;
        }
        let arrival = Arrival {
            member: Member::of(account),
            at: r.t,
            after: r.after,
            by: r.by,
            exact: r.exact && r.by - r.after <= usage::resets::CLOSE,
        };
        claimed.push(arrival.clone());
        e.arrivals.push(arrival);
    }
    for row in open {
        let e = &mut row.entry;
        if e.arrival(account).is_some() {
            continue;
        }
        if account.meta.refresh.needs_user {
            e.unseen.push(Member::of(account));
        } else if first.is_some_and(|s| s.t - e.expected <= RANGE) {
            row.waiting.push(Member::of(account));
        } else {
            row.no_data.push(Member::of(account));
        }
    }
    Ok(())
}

impl Book {
    /// Do the potentially long reads outside the settings lock. If an edit,
    /// removal or another observer won the race, start from its version.
    pub fn statuses(
        mut self,
        reg: &Registry,
        signed_in: &HashSet<String>,
        settings: &Settings,
        now: DateTime<Utc>,
    ) -> Result<Vec<Status>> {
        loop {
            let mut rows: Vec<_> = self.entries.iter().cloned().map(Status::new).collect();
            for row in &mut rows {
                if row.entry.missed.is_none() {
                    row.entry.unseen.clear();
                }
            }
            for account in reg.accounts.iter().filter(|a| eligible(reg, signed_in, a)) {
                match_account(&mut rows, account, settings, now)?;
            }
            for row in &mut rows {
                if (row.complete() || row.expired(now)) && row.entry.missed.is_none() {
                    row.entry.missed = Some(std::mem::take(&mut row.waiting));
                    row.no_data.clear();
                }
            }
            if self.entries.iter().eq(rows.iter().map(|r| &r.entry)) {
                return Ok(rows);
            }
            let changed = fsx::with_lock(&paths::root(), || -> Result<_> {
                let mut current = Self::load()?;
                if current != self {
                    return Ok(Some(current));
                }
                current.entries = rows.iter().map(|r| r.entry.clone()).collect();
                fsx::write_json(&paths::global_resets(), &current)?;
                Ok(None)
            })?;
            match changed {
                None => return Ok(rows),
                Some(newer) => self = newer,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        testutil::{week, Sandbox},
        usage::samples::{self, SampleSource},
    };

    fn observe(reg: &Registry, now: DateTime<Utc>) -> Status {
        let keys = reg.accounts.iter().map(Account::key).collect();
        Book::load()
            .unwrap()
            .statuses(reg, &keys, &Settings::default(), now)
            .unwrap()
            .remove(0)
    }

    fn pair(now: DateTime<Utc>) -> (Sandbox, Registry, Entry) {
        let sb = Sandbox::new();
        sb.native(Harness::Codex);

        for name in ["amber", "violet"] {
            let mut acc = crate::manage::create(Harness::Codex, name).unwrap();
            sb.login(&acc);
            let mut snap = week(60., 81., 120);
            snap.fetched_at = now - Duration::hours(4);
            samples::record(&acc, &snap, SampleSource::Background, 30).unwrap();
            snap.fetched_at = now - Duration::hours(1);
            if name == "amber" {
                snap.windows[1].used_pct = 2.;
            }
            acc.update(|m| {
                m.refresh.data = Some(snap);
                m.refresh.last_attempt = Some(now);
            })
            .unwrap();
        }
        let e = Book::save(
            None,
            Harness::Codex,
            &(now + Duration::hours(1)).format(zone::FORMAT).to_string(),
            "UTC",
            None,
            Audience::All,
        )
        .unwrap();
        let reg = Registry::load().unwrap();
        assert!(reg.get("codex-0").is_some());
        (sb, reg, e)
    }

    #[test]
    fn legacy_file_backfills_once_and_only_the_waiting_account_keeps_the_estimate() {
        let now = Utc::now();
        let (_sb, mut reg, e) = pair(now);
        let path = paths::global_resets();
        let stored = || fsx::read_json::<serde_json::Value>(&path).unwrap().unwrap();
        assert!(stored()["entries"][0].get("arrivals").is_none());
        let row = observe(&reg, now);
        assert!(row.visible(now));
        assert_eq!(row.state(now), "partial");
        assert_eq!(row.waiting[0].name, "violet");
        let a = row.latest().unwrap();
        assert_eq!(a.by - a.after, Duration::hours(3));
        assert_eq!(a.mark(), "~");
        assert!(row.account_lines(now).join(" ").contains("Between"));
        for acc in reg.profiles() {
            let rows = std::slice::from_ref(&row);
            for w in &acc.snapshot().unwrap().windows {
                let forecast = end(pending(rows), acc, w, now).unwrap().expected;
                assert_eq!(forecast.is_some(), acc.title() == "violet");
            }
        }
        let saved = stored();
        assert_eq!(saved["schema"], 1);
        assert_eq!(saved["entries"][0]["arrivals"][0]["name"], "amber");
        let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        std::fs::File::open(&path)
            .unwrap()
            .set_modified(stamp)
            .unwrap();
        reg.get_mut("codex-1").unwrap().meta.label = "renamed".into();
        assert_eq!(observe(&reg, now).latest(), Some(a));
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), stamp);
        reg.accounts.retain(|a| a.key() != "codex-1");
        let late = e.expected + RANGE;
        assert!(observe(&reg, late - Duration::seconds(1)).visible(late - Duration::seconds(1)));
        let final_row = observe(&reg, late);
        assert!(!final_row.visible(late));
        assert_eq!(final_row.outstanding()[0].name, "violet");
        let empty = Registry::default();
        assert_eq!(
            observe(&empty, late).account_lines(late),
            final_row.account_lines(late)
        );
        assert!(final_row
            .account_lines(late)
            .join(" ")
            .contains("violet · never came"));
    }

    #[test]
    fn completion_survives_pruning_and_edits_but_changing_the_date_rechecks() {
        let now = Utc::now();
        let (_sb, mut reg, e) = pair(now);
        let stale = Book::load().unwrap();
        assert!(!observe(&reg, now).complete());
        reg.get_mut("codex-2")
            .unwrap()
            .meta
            .refresh
            .data
            .as_mut()
            .unwrap()
            .windows[1]
            .used_pct = 0.;
        let row = observe(&reg, now);
        assert!(row.complete() && !row.visible(now));
        assert_eq!(row.entry.arrivals.len(), 2);
        assert_eq!(pending(&[row]).count(), 0);
        let edit = |date: DateTime<Utc>| {
            Book::save(
                Some(e.id),
                Harness::Codex,
                &date.format(zone::FORMAT).to_string(),
                "UTC",
                Some("edited".into()),
                Audience::Keep,
            )
            .unwrap()
        };
        let saved = edit(e.expected).arrivals;
        assert_eq!(saved.len(), 2);
        for acc in reg.profiles() {
            usage::forget_account(&acc.key()).unwrap();
            assert!(usage::samples(&acc.key(), None).unwrap().is_empty());
        }
        let pruned = observe(&reg, now);
        assert_eq!(pruned.entry.arrivals, saved);
        assert!(pruned.complete());
        // Restore the earlier samples for the date change below.
        for acc in reg.profiles() {
            let mut before = acc.snapshot().unwrap().clone();
            before.fetched_at = now - Duration::hours(4);
            before.windows[1].used_pct = 81.;
            samples::record(acc, &before, SampleSource::Background, 30).unwrap();
        }
        let changed = edit(e.expected + Duration::days(5));
        assert!(changed.arrivals.is_empty());
        let keys = reg.accounts.iter().map(Account::key).collect();
        // A dashboard holding the pre-edit book cannot put the old time back.
        stale
            .statuses(&reg, &keys, &Settings::default(), now)
            .unwrap();
        assert_eq!(observe(&reg, now).entry, changed);
        edit(e.expected);
        assert_eq!(observe(&reg, now).entry.arrivals.len(), 2);
        Book::remove(e.id).unwrap();
        assert!(Book::load().unwrap().entries.is_empty());
    }

    #[test]
    fn signed_out_disabled_and_unread_accounts_do_not_hold_an_arrival_open() {
        for excluded in ["signed out", "disabled", "unread"] {
            let now = Utc::now();
            let (_sb, mut reg, _) = pair(now);
            let mut keys: HashSet<_> = reg.accounts.iter().map(Account::key).collect();
            let other = reg.get_mut("codex-2").unwrap();
            match excluded {
                "signed out" => {
                    keys.remove(&other.key());
                }
                "disabled" => {
                    other.meta.enabled = false;
                }
                _ => {
                    other.meta.id = 8;
                    other.meta.refresh.data = None;
                    keys.insert(other.key());
                }
            }
            let rows = Book::load()
                .unwrap()
                .statuses(&reg, &keys, &Settings::default(), now)
                .unwrap();
            assert!(rows[0].complete(), "{excluded}");
        }
    }

    #[test]
    fn sampler_can_save_an_arrival_without_a_fetch() {
        let now = Utc::now();
        let (_sb, _reg, _) = pair(now);
        let round = usage::sampler::run().unwrap();
        assert!(round.fetched.is_empty());
        assert!(round.errors.is_empty(), "{:?}", round.errors);
        assert_eq!(Book::load().unwrap().entries[0].arrivals.len(), 1);
    }

    #[test]
    fn only_expired_logins_stay_open_and_a_renewed_login_counts_again() {
        let now = Utc::now();
        let (_sb, mut reg, e) = pair(now);
        reg.accounts.retain(|a| a.key() == "codex-2");
        reg.accounts[0].meta.refresh.needs_user = true;
        let unseen = observe(&reg, now);
        assert!(unseen.visible(now) && unseen.waiting.is_empty());
        assert!(unseen
            .account_lines(now)
            .join(" ")
            .contains("not seen · its login needs renewing"));
        reg.accounts[0].meta.refresh.needs_user = false;
        reg.accounts[0].meta.refresh.error = Some("network timeout".into());
        let renewed = observe(&reg, now);
        assert_eq!(renewed.waiting.len(), 1);
        assert!(!renewed.account_lines(now).join(" ").contains("not seen"));
        reg.accounts[0].meta.refresh.needs_user = true;
        let end = e.expected + RANGE;
        assert!(observe(&reg, end - Duration::seconds(1)).visible(end - Duration::seconds(1)));
        let closed = observe(&reg, end);
        assert!(!closed.visible(end));
        assert!(closed.outstanding().is_empty());
        assert!(closed.account_lines(end).join(" ").contains("not seen"));
    }

    fn promise(at: DateTime<Utc>) {
        Book::save(
            None,
            Harness::Codex,
            &at.format(zone::FORMAT).to_string(),
            "UTC",
            None,
            Audience::All,
        )
        .unwrap();
    }

    fn outcomes(reg: &Registry, now: DateTime<Utc>) -> Vec<Status> {
        let signed_in = reg.accounts.iter().map(Account::key).collect();
        Book::load()
            .unwrap()
            .statuses(reg, &signed_in, &Settings::default(), now)
            .unwrap()
    }

    #[test]
    fn a_missed_promise_cannot_take_a_reset_thirty_minutes_before_the_next() {
        let now = DateTime::from_timestamp(Utc::now().timestamp() / 60 * 60, 0).unwrap();
        let (_sb, reg, e) = pair(now);
        Book::remove(e.id).unwrap();
        let reset = now - Duration::hours(1);
        promise(reset - Duration::hours(19));
        promise(reset + Duration::minutes(30));
        let rows = outcomes(&reg, now);
        assert_eq!(rows[0].state(now), "overdue");
        let a = rows[1].latest().unwrap();
        assert_eq!(a.at, reset);
        assert_eq!(rows[1].entry.expected - a.at, Duration::minutes(30));
        // A later edit cannot steal a match already saved on another row.
        Book::save(
            Some(rows[0].entry.id),
            Harness::Codex,
            &reset.format(zone::FORMAT).to_string(),
            "UTC",
            None,
            Audience::Keep,
        )
        .unwrap();
        assert!(outcomes(&reg, now)[0].latest().is_none());
    }

    fn short_reading(acc: &Account, at: DateTime<Utc>, used: f64, deadline: DateTime<Utc>) {
        let mut s = week(used, 0., 120);
        s.windows.truncate(1);
        s.windows[0].resets_at = Some(deadline);
        s.fetched_at = at;
        samples::record(acc, &s, SampleSource::Background, 30).unwrap();
    }

    #[test]
    fn a_wide_saved_gap_does_not_block_a_distinct_later_reset_inside_it() {
        let now = Utc::now();
        let (_sb, mut reg, e) = pair(now);
        Book::remove(e.id).unwrap();
        let acc = reg.get_mut("codex-1").unwrap();
        usage::forget_account(&acc.key()).unwrap();
        let snap = acc.meta.refresh.data.as_mut().unwrap();
        snap.windows.remove(0); // only the weekly limit spans the long gap
        snap.fetched_at = now;
        let mut before = snap.clone();
        before.windows[0].used_pct = 90.;
        before.fetched_at = now - Duration::hours(10);
        samples::record(acc, &before, SampleSource::Background, 30).unwrap();
        promise(now - Duration::hours(7));
        let first = observe(&reg, now);
        let a = first.latest().unwrap();
        assert_eq!(a.by - a.after, Duration::hours(10));
        let acc = reg.get("codex-1").unwrap();
        let second = now - Duration::hours(2);
        for (minutes, used) in [(430, 90.), (420, 3.), (130, 80.), (120, 1.)] {
            short_reading(
                acc,
                now - Duration::minutes(minutes),
                used,
                now + Duration::hours(1),
            );
        }
        let samples = usage::readings(acc, now).unwrap();
        let trends = usage::resets::trends(&samples, &Settings::default());
        let short = trends
            .iter()
            .find(|(id, _)| id.kind == model::WindowKind::Session)
            .unwrap();
        assert_eq!(short.1.resets.len(), 2);
        promise(second);
        let rows = outcomes(&reg, now);
        assert_eq!(rows[0].latest(), Some(a));
        assert_eq!(rows[1].latest().map(|a| a.at), Some(second));
    }

    #[test]
    fn two_windows_of_one_drop_cannot_fulfil_two_promises() {
        let now = DateTime::from_timestamp(Utc::now().timestamp() / 60 * 60, 0).unwrap();
        let (_sb, mut reg, e) = pair(now);
        Book::remove(e.id).unwrap();
        let acc = reg.get_mut("codex-1").unwrap();
        usage::forget_account(&acc.key()).unwrap();
        let anchor = now - Duration::minutes(25);
        short_reading(
            acc,
            anchor - Duration::minutes(5),
            90.,
            now + Duration::hours(1),
        );
        short_reading(
            acc,
            anchor + Duration::minutes(3),
            1.,
            anchor + Duration::hours(5),
        );
        // A different feed reports the weekly drop ten minutes later.
        let snap = acc.meta.refresh.data.as_mut().unwrap();
        snap.windows.remove(0);
        snap.fetched_at = now - Duration::minutes(15);
        let mut before = snap.clone();
        before.windows[0].used_pct = 80.;
        before.fetched_at = now - Duration::minutes(20);
        samples::record(acc, &before, SampleSource::Background, 30).unwrap();
        promise(anchor);
        promise(now - Duration::minutes(15));
        let rows = outcomes(&reg, now);
        assert_eq!(rows[0].latest().unwrap().at, anchor);
        assert!(rows[1].latest().is_none());
        assert!(outcomes(&reg, now)[1].latest().is_none());
    }

    fn shared_login(now: DateTime<Utc>) -> (Sandbox, Registry) {
        let (sb, mut reg, _) = pair(now);
        for key in ["codex-0", "codex-2"] {
            let acc = reg.get_mut(key).unwrap();
            acc.meta.identity.user_id = Some("same-person".into());
            acc.meta.identity.account_id = Some("same-workspace".into());
        }
        let mut old = week(60., 81., 120);
        old.fetched_at = now - Duration::days(3);
        reg.get_mut("codex-0").unwrap().meta.refresh.data = Some(old);
        (sb, reg)
    }

    #[test]
    fn a_just_expired_shared_login_does_not_resurrect_the_root() {
        let now = Utc::now();
        let (_sb, mut reg) = shared_login(now);
        assert!(!observe(&reg, now).complete());
        // After a rejected refresh the native snapshot is still stale.
        reg.get_mut("codex-2").unwrap().meta.refresh.needs_user = true;
        let row = observe(&reg, now);
        assert!(row.complete(), "{:?}", row.waiting);
        assert_eq!(row.entry.unseen.len(), 1);
        assert_eq!(row.entry.unseen[0].name, "violet");
        assert!(crate::refresh::carrier(&reg.accounts, reg.get("codex-0").unwrap()).is_none());
    }

    #[test]
    fn a_disabled_shared_login_is_not_a_standalone_root() {
        let now = Utc::now();
        let (_sb, mut reg) = shared_login(now);
        reg.get_mut("codex-2").unwrap().meta.enabled = false;
        let row = observe(&reg, now);
        assert!(row.complete(), "{:?}", row.waiting);
        assert_eq!(
            row.accounts(&reg).map(Account::title).collect::<Vec<_>>(),
            ["amber"]
        );
        assert!(crate::refresh::carrier(&reg.accounts, reg.get("codex-0").unwrap()).is_none());
    }

    #[test]
    fn follow_up_promises_do_not_reuse_a_drop_or_its_nearby_exact_anchor() {
        let now = Utc::now();
        let (_sb, reg, e) = pair(now);
        let second = Book::save(
            None,
            Harness::Codex,
            &(e.expected + Duration::hours(20))
                .format(zone::FORMAT)
                .to_string(),
            "UTC",
            None,
            Audience::All,
        )
        .unwrap();
        let all = || {
            Book::load()
                .unwrap()
                .statuses(
                    &reg,
                    &reg.accounts.iter().map(Account::key).collect(),
                    &Settings::default(),
                    now,
                )
                .unwrap()
        };
        let first = all();
        assert_eq!(first[0].entry.arrivals.len(), 1);
        assert!(first[1].entry.arrivals.is_empty());
        assert!(all()[1].entry.arrivals.is_empty());
        let a = reg.get("codex-1").unwrap();
        // A later import locates the short window's exact anchor ten
        // minutes before the first weekly reading that showed the drop.
        let anchor = now - Duration::minutes(70);
        short_reading(a, anchor, 1., anchor + Duration::hours(5));
        assert!(all()[1].entry.arrivals.is_empty());
        let mut later = a.snapshot().unwrap().clone();
        later.fetched_at = now - Duration::minutes(30);
        later.windows[1].used_pct = 80.;
        samples::record(a, &later, SampleSource::Background, 30).unwrap();
        later.fetched_at = now;
        later.windows[1].used_pct = 3.;
        samples::record(a, &later, SampleSource::Background, 30).unwrap();
        let final_rows = all();
        assert_eq!(final_rows[1].entry.id, second.id);
        assert_eq!(final_rows[1].entry.arrival(a).unwrap().at, now);
    }

    #[test]
    fn reordering_an_explicit_audience_preserves_who_missed_the_reset() {
        let now = Utc::now();
        let (_sb, mut reg, e) = pair(now);
        let mut ids: Vec<_> = reg.profiles().map(Target::of).collect();
        let edit = |ids| {
            Book::save(
                Some(e.id),
                Harness::Codex,
                &e.expected.format(zone::FORMAT).to_string(),
                "UTC",
                Some("updated".into()),
                Audience::Only(ids),
            )
            .unwrap()
        };
        edit(ids.clone());
        let end = e.expected + RANGE;
        let first = observe(&reg, end);
        assert_eq!(first.state(end), "partial");
        reg.accounts.retain(|a| a.key() != "codex-2");
        ids.reverse();
        edit(ids);
        let after = observe(&reg, end);
        assert_eq!(after.state(end), "partial");
        assert_eq!(first.outstanding(), after.outstanding());
    }

    #[test]
    fn partial_arrival_keeps_the_estimate_for_other_covered_accounts() {
        let now = Utc::now();
        let (_sb, reg, _) = pair(now);
        let mut other = reg.get("codex-2").unwrap().clone();
        other.meta.id = 3;
        other.meta.enabled = false;
        let row = observe(&reg, now);
        assert_eq!(row.state(now), "partial");
        assert!(row.pending_for(&other));
    }
}
