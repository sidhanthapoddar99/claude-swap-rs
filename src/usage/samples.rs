//! Daily JSONL files keep writes bounded even with a year of observations.

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::model::{Credits, Snapshot, WindowKind};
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_quota_group: Option<String>,
    pub windows: Vec<SampleWindow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credits: Option<Credits>,
}

impl Sample {
    pub fn from_snapshot(snap: &Snapshot, source: SampleSource) -> Self {
        Self {
            t: snap.fetched_at,
            source,
            preferred_quota_group: snap.preferred_quota_group().map(str::to_owned),
            windows: snap
                .windows
                .iter()
                .map(|w| SampleWindow {
                    id: WindowId {
                        kind: w.kind,
                        label: w.label.clone(),
                        quota_group: snap
                            .quota_groups
                            .iter()
                            .find(|group| group.label == w.label)
                            .map(|group| group.label.clone()),
                    },
                    used_pct: w.used_pct,
                    resets_at: w.resets_at,
                    window_secs: w.window_secs,
                })
                .collect(),
            credits: snap.credits.clone(),
        }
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

fn account_dir(key: &str) -> Result<PathBuf> {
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

fn read_day(path: &Path) -> Result<Vec<Sample>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    text.lines()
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

fn write_day(path: &Path, samples: &[Sample]) -> Result<()> {
    let mut data = Vec::new();
    for sample in samples {
        serde_json::to_writer(&mut data, sample)?;
        data.push(b'\n');
    }
    fsx::write_private(path, &data)
}

pub fn record(key: &str, snap: &Snapshot, source: SampleSource, days: u32) -> Result<()> {
    write(key, [Sample::from_snapshot(snap, source)], Utc::now(), days)?;
    Ok(())
}

/// Persist batches under the same lock for API and log observations. A
/// replay after an interrupted import can only add previously unseen times.
pub fn write(
    key: &str,
    samples: impl IntoIterator<Item = Sample>,
    now: DateTime<Utc>,
    days: u32,
) -> Result<usize> {
    let dir = account_dir(key)?;
    let cutoff = now - Duration::days(i64::from(days));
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
    let added = fsx::with_lock(&dir, || {
        let (_, id) = store::parse_key(key).expect("validated account key");
        anyhow::ensure!(
            id == 0 || paths::account_dir(key).join("settings.json").is_file(),
            "{key} no longer exists"
        );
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
            let mut existing = read_day(&file)?;
            let before = existing.len();
            existing.retain(|sample| sample.t >= cutoff);
            let retained = existing.len();
            let mut codex_times: HashMap<_, _> = existing
                .iter()
                .enumerate()
                .filter(|(_, s)| s.source == SampleSource::CodexLog)
                .map(|(i, s)| (s.t, i))
                .collect();
            let mut changed = false;
            for mut sample in batch {
                if sample.source == SampleSource::CodexLog {
                    if let Some(index) = codex_times.get(&sample.t) {
                        let previous = &mut existing[*index];
                        // Coincident copies count once. Preserve any additional
                        // windows carried by a separate event at that instant.
                        for window in sample.windows {
                            if !previous.windows.iter().any(|w| w.id == window.id) {
                                previous.windows.push(window);
                                changed = true;
                            }
                        }
                        if previous.credits.is_none() && sample.credits.is_some() {
                            previous.credits = sample.credits.take();
                            changed = true;
                        }
                        continue;
                    }
                    codex_times.insert(sample.t, existing.len());
                }
                existing.push(sample);
                added += 1;
                changed = true;
            }
            if changed || retained != before {
                write_day(&file, &existing)?;
            }
        }
        history::prune(key, cutoff)?;
        Ok(added)
    })?;
    Ok(added)
}

pub(super) fn forget(key: &str, finish: impl FnOnce() -> Result<()>) -> Result<()> {
    let dir = account_dir(key)?;
    fsx::with_lock(&dir, || {
        for file in files(&dir)?.into_values() {
            fs::remove_file(file)?;
        }
        finish()
    })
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
        preferred_quota_group: sample.quota_group,
        windows,
        credits: None,
    }
}

/// All known observations for an account, in time order. `since` is inclusive.
pub fn samples(key: &str, since: Option<DateTime<Utc>>) -> Result<Vec<Sample>> {
    let dir = account_dir(key)?;
    let mut out: Vec<_> = history::read(key)?.into_iter().map(from_legacy).collect();
    for (day, path) in files(&dir)? {
        if since.is_none_or(|time| day >= time.date_naive()) {
            out.extend(read_day(&path)?);
        }
    }
    out.retain(|s| since.is_none_or(|time| s.t >= time));
    out.sort_by_key(|s| s.t);
    Ok(out)
}

fn last_in(dir: &Path, matches: impl Fn(&Sample) -> bool) -> Result<Option<Sample>> {
    for path in files(dir)?.values().rev() {
        if let Some(sample) = read_day(path)?
            .into_iter()
            .filter(&matches)
            .max_by_key(|s| s.t)
        {
            return Ok(Some(sample));
        }
    }
    Ok(None)
}

pub fn latest(key: &str) -> Result<Option<Sample>> {
    let current = last_in(&account_dir(key)?, |_| true)?;
    let legacy = history::read(key)?
        .into_iter()
        .max_by_key(|s| s.t)
        .map(from_legacy);
    Ok(legacy.into_iter().chain(current).max_by_key(|s| s.t))
}

pub fn last_background(accounts: &[store::Account]) -> Result<Option<DateTime<Utc>>> {
    let mut latest = None;
    for account in accounts {
        if let Some(sample) = last_in(&account_dir(&account.key())?, |s| {
            s.source == SampleSource::Background
        })? {
            latest = latest.max(Some(sample.t));
        }
    }
    Ok(latest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Sandbox;

    #[test]
    fn usage_history_reads_legacy_and_prunes_by_exact_cutoff() {
        let _sandbox = Sandbox::new();
        let key = "claude-0";
        let at = DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
        let old = at - Duration::days(365);
        let new = at + Duration::seconds(1);
        let mut snapshot = crate::testutil::week(6.0, 26.0, 10);
        snapshot.fetched_at = old;
        assert_eq!(
            write(
                key,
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
                key,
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
    fn usage_removed_account_history_does_not_leak_to_a_reused_id() {
        let _sandbox = Sandbox::new();
        let agent = crate::harness::Harness::Claude;
        let first = crate::manage::create(agent, "first").unwrap();
        let key = first.key();
        let snap = crate::testutil::week(10.0, 20.0, 1);
        record(&key, &snap, SampleSource::Dashboard, 365).unwrap();
        crate::manage::remove(&first, &crate::sessions::Live::new()).unwrap();
        assert!(record(&key, &snap, SampleSource::Dashboard, 365).is_err());
        let second = crate::manage::create(agent, "second").unwrap();
        assert_eq!(second.key(), key);
        assert!(samples(&key, None).unwrap().is_empty());
    }
}
