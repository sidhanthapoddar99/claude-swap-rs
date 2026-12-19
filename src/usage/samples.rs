//! Daily JSONL files keep writes bounded even with a year of observations.

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::model::{Credits, Snapshot, Window, WindowKind};
use crate::{fsx, history, paths, store};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SampleSource {
    Dashboard,
    Refresh,
    Background,
    CodexLog,
    Herdr,
    Legacy,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct WindowId {
    pub kind: WindowKind,
    pub label: String,
    pub quota_group: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SampleWindow {
    #[serde(flatten)]
    pub id: WindowId,
    pub used_pct: f64,
    pub resets_at: Option<DateTime<Utc>>,
    pub window_secs: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sample {
    pub t: DateTime<Utc>,
    pub source: SampleSource,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_observed_by: Vec<SampleSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_quota_group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spare_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spare_expiries: Vec<(DateTime<Utc>, u32)>,
    /// Only grants actually listed by the vendor with no expiry.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub spare_no_expiry: u64,
    pub windows: Vec<SampleWindow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credits: Option<Credits>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl WindowId {
    /// The name of a window of a snapshot.
    pub fn of(snap: &Snapshot, w: &Window) -> Self {
        Self {
            kind: w.kind,
            label: w.label.clone(),
            quota_group: snap
                .quota_groups
                .iter()
                .find(|group| group.label == w.label)
                .map(|group| group.label.clone()),
        }
    }
}

impl Sample {
    pub fn from_snapshot(snap: &Snapshot, source: SampleSource) -> Self {
        let mut spare_expiries = Vec::new();
        let mut spare_no_expiry = 0;
        if snap.spare_count.is_some() && !snap.grant_list_unavailable {
            for grant in &snap.grants {
                match grant.expires_at {
                    Some(at) => spare_expiries.push((at, grant.count)),
                    None => spare_no_expiry += u64::from(grant.count),
                }
            }
        }
        Self {
            t: snap.fetched_at,
            source,
            also_observed_by: Vec::new(),
            preferred_quota_group: snap.preferred_quota_group().map(str::to_owned),
            spare_count: snap.spare_count,
            spare_expiries,
            spare_no_expiry,
            windows: snap
                .windows
                .iter()
                .map(|w| SampleWindow {
                    id: WindowId::of(snap, w),
                    used_pct: w.used_pct,
                    resets_at: w.resets_at,
                    window_secs: w.window_secs,
                })
                .collect(),
            credits: snap.credits.clone(),
        }
    }

    fn observed_by(&self, source: SampleSource) -> bool {
        self.source == source || self.also_observed_by.contains(&source)
    }

    fn merge(&mut self, other: Self) -> bool {
        let mut changed = false;
        for source in std::iter::once(other.source).chain(other.also_observed_by) {
            if !self.observed_by(source) {
                self.also_observed_by.push(source);
                changed = true;
            }
        }
        if other.source != SampleSource::Legacy {
            if self.spare_count.is_none() && other.spare_count.is_some() {
                self.spare_count = other.spare_count;
                self.spare_expiries = other.spare_expiries;
                self.spare_no_expiry = other.spare_no_expiry;
                changed = true;
            }
            if self.preferred_quota_group.is_none() && other.preferred_quota_group.is_some() {
                self.preferred_quota_group = other.preferred_quota_group;
                changed = true;
            }
            for window in other.windows {
                if !self.windows.iter().any(|w| w.id == window.id) {
                    self.windows.push(window);
                    changed = true;
                }
            }
            if self.credits.is_none() && other.credits.is_some() {
                self.credits = other.credits;
                changed = true;
            }
        }
        changed
    }

    pub(super) fn weekly_reset(&self) -> Option<DateTime<Utc>> {
        let group = self.preferred_quota_group.as_deref();
        self.windows
            .iter()
            .find(|w| {
                w.id.quota_group.as_deref() == group
                    && (w.id.kind == WindowKind::Weekly
                        || group.is_some() && w.id.kind == WindowKind::WeeklyScoped)
            })
            .and_then(|w| w.resets_at)
    }
}

fn root() -> PathBuf {
    paths::usage_dir().join("samples")
}

pub(super) fn account_dir(key: &str) -> Result<PathBuf> {
    anyhow::ensure!(
        store::parse_key(key).is_some(),
        "invalid account key: {key}"
    );
    Ok(root().join(key))
}

fn files(dir: &Path) -> Result<BTreeMap<NaiveDate, PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", dir.display())),
    };
    let mut out = BTreeMap::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "jsonl") {
            if let Some(day) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
            {
                out.insert(day, path);
            }
        }
    }
    Ok(out)
}

fn read_text(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

fn read_day(path: &Path) -> Result<Vec<Sample>> {
    read_text(path)?
        .lines()
        .enumerate()
        .map(|(i, line)| {
            serde_json::from_str(line).with_context(|| {
                format!(
                    "invalid quota sample in {} at line {}",
                    path.display(),
                    i + 1
                )
            })
        })
        .collect()
}

#[derive(Default)]
struct Observations {
    samples: Vec<Sample>,
    times: HashMap<DateTime<Utc>, usize>,
}

impl Observations {
    fn add(&mut self, sample: Sample) -> bool {
        if let Some(&index) = self.times.get(&sample.t) {
            return self.samples[index].merge(sample);
        }
        self.times.insert(sample.t, self.samples.len());
        self.samples.push(sample);
        true
    }

    fn from_samples(samples: impl IntoIterator<Item = Sample>) -> Self {
        let mut out = Self::default();
        for sample in samples {
            out.add(sample);
        }
        out
    }
}

fn write_day(path: &Path, samples: &[Sample]) -> Result<()> {
    let mut data = Vec::new();
    for sample in samples {
        serde_json::to_writer(&mut data, sample)?;
        data.push(b'\n');
    }
    fsx::write_private(path, &data)
}

pub(super) fn cutoff(now: DateTime<Utc>, days: u32) -> DateTime<Utc> {
    now.checked_sub_signed(Duration::days(i64::from(days)))
        .unwrap_or(DateTime::<Utc>::MIN_UTC)
}

pub fn record(
    account: &store::Account,
    snap: &Snapshot,
    source: SampleSource,
    days: u32,
) -> Result<()> {
    write(
        account,
        [Sample::from_snapshot(snap, source)],
        Utc::now(),
        days,
    )?;
    Ok(())
}

/// Persist batches under the same lock for API and log observations. A
/// replay after an interrupted import can only add previously unseen times.
pub fn write(
    account: &store::Account,
    samples: impl IntoIterator<Item = Sample>,
    now: DateTime<Utc>,
    days: u32,
) -> Result<usize> {
    let key = account.key();
    let dir = account_dir(&key)?;
    let cutoff = cutoff(now, days);
    let mut batches = BTreeMap::<_, Vec<_>>::new();
    for sample in samples {
        if sample.t >= cutoff {
            batches
                .entry(sample.t.date_naive())
                .or_default()
                .push(sample);
        }
    }
    if batches.is_empty() && !dir.is_dir() {
        return Ok(0);
    }
    let added = with_account(account, || {
        for (day, path) in files(&dir)? {
            if day < cutoff.date_naive() {
                fs::remove_file(path)?;
            } else if day == cutoff.date_naive() && !batches.contains_key(&day) {
                let mut existing = read_day(&path)?;
                let before = existing.len();
                existing.retain(|sample| sample.t >= cutoff);
                if existing.len() != before {
                    write_day(&path, &existing)?;
                }
            }
        }
        let mut added = 0;
        for (day, batch) in batches {
            let file = dir.join(format!("{day}.jsonl"));
            let existing = read_day(&file)?;
            let before = existing.len();
            let mut observations =
                Observations::from_samples(existing.into_iter().filter(|s| s.t >= cutoff));
            let retained = observations.samples.len();
            let mut changed = before != retained;
            for sample in batch {
                changed |= observations.add(sample);
            }
            added += observations.samples.len() - retained;
            if changed {
                write_day(&file, &observations.samples)?;
            }
        }
        history::prune(&key, cutoff)?;
        Ok(added)
    })?;
    Ok(added)
}

/// A managed account can be deleted and its numeric ID reused. Protect
/// writes with the same short registry lock that creates and removes IDs.
pub(crate) fn with_account<T>(
    account: &store::Account,
    f: impl FnOnce() -> Result<T>,
) -> Result<T> {
    if account.is_native() {
        return fsx::with_lock(&account_dir(&account.key())?, f);
    }
    fsx::with_lock(&paths::accounts_dir(), || {
        let current: Option<store::AccountMeta> =
            fsx::read_json(&account.dir().join("settings.json"))?;
        anyhow::ensure!(
            current.is_some_and(|m| m.created_at == account.meta.created_at),
            "{} no longer exists or has been replaced",
            account.key()
        );
        f()
    })
}

/// Called with the registry lock held. An account with no observations
/// leaves no empty sample or sampler directories when it is removed.
pub(super) fn forget(key: &str) -> Result<()> {
    let dir = account_dir(key)?;
    for file in files(&dir)?.into_values() {
        fs::remove_file(file)?;
    }
    Ok(())
}

fn from_legacy(sample: history::Sample) -> Sample {
    let mut windows = Vec::new();
    for (kind, label, used, resets_at) in [
        (WindowKind::Weekly, "week", sample.week, sample.week_reset),
        (WindowKind::Session, "5h", sample.session, None),
    ] {
        if let Some(used_pct) = used {
            let scoped = match (kind, sample.quota_group.is_some()) {
                (WindowKind::Weekly, true) => WindowKind::WeeklyScoped,
                (WindowKind::Session, true) => WindowKind::SessionScoped,
                _ => kind,
            };
            windows.push(SampleWindow {
                id: WindowId {
                    kind: scoped,
                    label: sample.quota_group.clone().unwrap_or_else(|| label.into()),
                    quota_group: sample.quota_group.clone(),
                },
                used_pct,
                resets_at,
                window_secs: None,
            });
        }
    }
    Sample {
        t: sample.t,
        source: SampleSource::Legacy,
        spare_count: None,
        spare_expiries: vec![],
        spare_no_expiry: 0,
        also_observed_by: Vec::new(),
        preferred_quota_group: sample.quota_group,
        windows,
        credits: None,
    }
}

/// All known observations for an account, in time order. `since` is inclusive.
pub fn samples(key: &str, since: Option<DateTime<Utc>>) -> Result<Vec<Sample>> {
    let dir = account_dir(key)?;
    let mut out = Observations::default();
    for (day, path) in files(&dir)? {
        if since.is_none_or(|time| day >= time.date_naive()) {
            for sample in read_day(&path)? {
                out.add(sample);
            }
        }
    }
    for sample in history::read(key)? {
        out.add(from_legacy(sample));
    }
    out.samples.retain(|s| since.is_none_or(|time| s.t >= time));
    out.samples.sort_by_key(|s| s.t);
    Ok(out.samples)
}

pub fn latest(key: &str) -> Result<Option<Sample>> {
    let mut current = None;
    for path in files(&account_dir(key)?)?.values().rev() {
        let observations = Observations::from_samples(read_day(path)?);
        current = observations.samples.into_iter().max_by_key(|s| s.t);
        if current.is_some() {
            break;
        }
    }
    let legacy = history::read(key)?
        .into_iter()
        .max_by_key(|s| s.t)
        .map(from_legacy);
    Ok(legacy.into_iter().chain(current).max_by_key(|s| s.t))
}

pub fn last_background(accounts: &[store::Account]) -> Result<(Option<DateTime<Utc>>, usize)> {
    let mut latest = None;
    let mut invalid = 0;
    for account in accounts {
        for path in files(&account_dir(&account.key())?)?.values().rev() {
            let mut day_latest = None;
            for line in read_text(path)?.lines() {
                match serde_json::from_str::<Sample>(line) {
                    Ok(s) if s.observed_by(SampleSource::Background) => {
                        day_latest = day_latest.max(Some(s.t));
                    }
                    Ok(_) => {}
                    Err(_) => invalid += 1,
                }
            }
            if day_latest.is_some() {
                latest = latest.max(day_latest);
                break;
            }
        }
    }
    Ok((latest, invalid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Sandbox;

    #[test]
    fn usage_history_reads_legacy_and_prunes_by_exact_cutoff() {
        let _sandbox = Sandbox::new();
        let key = "claude-0";
        let account = store::Account {
            harness: crate::harness::Harness::Claude,
            meta: Default::default(),
        };
        let at = DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
        let old = at - Duration::days(365);
        let new = at + Duration::seconds(1);
        let mut snapshot = crate::testutil::week(6.0, 26.0, 10);
        snapshot.fetched_at = old;
        assert_eq!(
            write(
                &account,
                [Sample::from_snapshot(&snapshot, SampleSource::Dashboard)],
                at,
                365
            )
            .unwrap(),
            1
        );
        snapshot.fetched_at = at;
        let legacy = history::Sample {
            t: at - Duration::minutes(10),
            quota_group: None,
            week: Some(19.0),
            session: Some(2.0),
            week_reset: Some(at + Duration::days(4)),
        };
        let path = paths::history_file(key);
        let expired_legacy = history::Sample {
            t: old,
            ..legacy.clone()
        };
        fsx::write_private(
            &path,
            format!(
                "{}\n{}\n",
                serde_json::to_string(&expired_legacy).unwrap(),
                serde_json::to_string(&legacy).unwrap()
            )
            .as_bytes(),
        )
        .unwrap();
        assert_eq!(
            write(
                &account,
                [Sample::from_snapshot(&snapshot, SampleSource::Refresh)],
                new,
                365
            )
            .unwrap(),
            1
        );
        let result = samples(key, None).unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].source, SampleSource::Legacy);
        assert_eq!(result[0].windows[0].resets_at, legacy.week_reset);
        assert_eq!(result[0].windows[1].window_secs, None);
        assert_eq!(result[1].source, SampleSource::Refresh);
        assert_eq!(samples(key, Some(at)).unwrap().len(), 1);
        assert_eq!(latest(key).unwrap().unwrap().t, at);
    }

    #[test]
    fn usage_shared_claude_cache_is_one_observation_with_all_sources() {
        let _sandbox = Sandbox::new();
        let account = crate::manage::create(crate::harness::Harness::Claude, "work").unwrap();
        let snap = crate::testutil::week(10.0, 20.0, 1);
        for source in [
            SampleSource::Dashboard,
            SampleSource::Refresh,
            SampleSource::Dashboard,
            SampleSource::Background,
        ] {
            record(&account, &snap, source, 365).unwrap();
        }
        let saved = samples(&account.key(), None).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].source, SampleSource::Dashboard);
        assert_eq!(
            saved[0].also_observed_by,
            [SampleSource::Refresh, SampleSource::Background]
        );
        assert_eq!(
            last_background(std::slice::from_ref(&account)).unwrap(),
            (Some(snap.fetched_at), 0)
        );
        let path = account_dir(&account.key())
            .unwrap()
            .join(format!("{}.jsonl", snap.fetched_at.date_naive()));
        assert_eq!(read_day(&path).unwrap().len(), 1);
        write_day(
            &path,
            &[
                Sample::from_snapshot(&snap, SampleSource::Dashboard),
                Sample::from_snapshot(&snap, SampleSource::Background),
            ],
        )
        .unwrap();
        // Older builds already wrote some repeated snapshots. Reads also
        // deduplicate so the chart does not change until the next fetch.
        assert_eq!(samples(&account.key(), None).unwrap().len(), 1);
        assert!(latest(&account.key())
            .unwrap()
            .unwrap()
            .observed_by(SampleSource::Background));
    }

    #[test]
    fn usage_saved_longer_retention_and_sampling_intervals_are_preserved() {
        let _sandbox = Sandbox::new();
        fsx::write_json(
            &paths::settings_file(),
            &serde_json::json!({
                "history_days": 730,
                "usage_sample_minutes": 120,
                "usage_near_reset_minutes": 40,
                "usage_near_reset_hours": 48,
            }),
        )
        .unwrap();
        let settings = store::Settings::update(|s| s.mouse = false).unwrap();
        assert_eq!(settings.history_days, 730);
        assert_eq!(settings.usage_sample_minutes, 120);
        assert_eq!(settings.usage_near_reset_minutes, 40);
        assert_eq!(settings.usage_near_reset_hours, 48);
        let account = crate::manage::create(crate::harness::Harness::Claude, "work").unwrap();
        let mut snap = crate::testutil::week(10.0, 20.0, 1);
        snap.fetched_at -= Duration::days(400);
        record(
            &account,
            &snap,
            SampleSource::Dashboard,
            settings.history_days,
        )
        .unwrap();
        record(
            &account,
            &crate::testutil::week(12.0, 25.0, 1),
            SampleSource::Refresh,
            settings.history_days,
        )
        .unwrap();
        assert_eq!(samples(&account.key(), None).unwrap().len(), 2);
    }

    #[test]
    fn usage_account_removal_does_not_wait_for_the_sampler_or_create_storage() {
        let _sandbox = Sandbox::new();
        let agent = crate::harness::Harness::Codex;
        let abandoned = crate::manage::create(agent, "abandoned").unwrap();
        crate::manage::remove(&abandoned, &crate::sessions::Live::new()).unwrap();
        assert!(!paths::usage_dir().exists());

        let account = crate::manage::create(agent, "remove").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            let result = fsx::with_lock(&paths::usage_dir().join("sampler"), || {
                scope.spawn(move || {
                    tx.send(crate::manage::remove(
                        &account,
                        &crate::sessions::Live::new(),
                    ))
                    .ok();
                });
                Ok(rx.recv_timeout(std::time::Duration::from_secs(2)))
            })
            .unwrap();
            result.expect("removal blocked on the sampler").unwrap();
        });
    }

    #[test]
    fn usage_removed_account_history_does_not_leak_to_a_reused_id() {
        let _sandbox = Sandbox::new();
        let agent = crate::harness::Harness::Claude;
        let first = crate::manage::create(agent, "first").unwrap();
        let key = first.key();
        let snap = crate::testutil::week(10.0, 20.0, 1);
        record(&first, &snap, SampleSource::Dashboard, 365).unwrap();
        crate::manage::remove(&first, &crate::sessions::Live::new()).unwrap();
        assert!(record(&first, &snap, SampleSource::Dashboard, 365).is_err());
        let second = crate::manage::create(agent, "second").unwrap();
        assert_eq!(second.key(), key);
        assert!(record(&first, &snap, SampleSource::Dashboard, 365).is_err());
        assert!(samples(&key, None).unwrap().is_empty());
    }
}
