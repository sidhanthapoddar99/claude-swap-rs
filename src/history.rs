//! Usage samples over time, one JSON line per successful fetch. This is what
//! the analytics page draws from.

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::fs;

use crate::model::{Snapshot, WindowKind};
use crate::paths;
use crate::usage::samples::{self, SampleWindow};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sample {
    pub t: DateTime<Utc>,
    /// The group behind the sample for accounts with separate quota pools.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_group: Option<String>,
    /// Weekly usage, 0–100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub week: Option<f64>,
    /// Session-window usage, 0–100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<f64>,
    /// When the weekly window this sample belongs to resets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub week_reset: Option<DateTime<Utc>>,
}

/// Read the old history format. Older cswap versions appended directly, so
/// one interrupted or malformed line must not hide the rest.
pub fn read(key: &str) -> Result<Vec<Sample>> {
    let path = paths::history_file(key);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    Ok(text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect())
}

/// Project the full observations into the headline series used by the
/// existing chart. Keep its selected quota group even when another is fuller.
pub fn for_snapshot(key: &str, snap: Option<&Snapshot>) -> Result<Vec<Sample>> {
    let group = snap.and_then(Snapshot::preferred_quota_group);
    let output = samples::samples(key, None)?
        .into_iter()
        .filter_map(|sample| {
            let group = if snap.is_some() {
                group
            } else {
                sample.preferred_quota_group.as_deref()
            };
            let matches = |w: &&SampleWindow| w.id.quota_group.as_deref() == group;
            let find = |kinds: &[WindowKind]| {
                kinds.iter().find_map(|kind| {
                    sample
                        .windows
                        .iter()
                        .filter(matches)
                        .find(|w| &w.id.kind == kind)
                })
            };
            use WindowKind::*;
            let weekly = if group.is_some() {
                &[Weekly, WeeklyScoped, Monthly, Daily][..]
            } else {
                &[Weekly, Monthly, Daily][..]
            };
            let short = if group.is_some() {
                &[Session, SessionScoped][..]
            } else {
                &[Session][..]
            };
            let week = find(weekly);
            let session = find(short);
            if week.is_none() && session.is_none() {
                return None;
            }
            Some(Sample {
                t: sample.t,
                quota_group: group.map(str::to_owned),
                week: week.map(|w| w.used_pct),
                session: session.map(|w| w.used_pct),
                week_reset: week.and_then(|w| w.resets_at),
            })
        })
        .collect();
    Ok(output)
}

/// Retain legacy observations within the same cutoff as current samples.
pub fn prune(key: &str, cutoff: DateTime<Utc>) -> Result<()> {
    let path = paths::history_file(key);
    if !path.is_file() {
        return Ok(());
    }
    crate::fsx::with_lock(&crate::paths::root().join("history"), || {
        let samples = read(key)?;
        if samples.iter().any(|s| s.t < cutoff) {
            let mut data = Vec::new();
            for sample in samples.iter().filter(|s| s.t >= cutoff) {
                serde_json::to_writer(&mut data, sample)?;
                data.push(b'\n');
            }
            crate::fsx::write_private(&path, &data)?;
        }
        Ok(())
    })
}

/// Weekly usage gained per day over the last `hours`, from the samples of the
/// current weekly window only (a reset in between would read as negative).
pub fn burn_per_day(samples: &[Sample], hours: i64, now: DateTime<Utc>) -> Option<f64> {
    let last = samples.last()?;
    let reset = last.week_reset?;
    let since = now - Duration::hours(hours);
    let window: Vec<&Sample> = samples
        .iter()
        .filter(|s| s.week_reset == Some(reset) && s.t >= since && s.week.is_some())
        .collect();
    let (first, last) = (window.first()?, window.last()?);
    let span = (last.t - first.t).num_minutes() as f64 / 1440.0;
    if span < 1.0 / 24.0 {
        return None;
    }
    Some(((last.week? - first.week?) / span).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(hours_ago: i64, week: f64, reset: DateTime<Utc>) -> Sample {
        Sample {
            t: Utc::now() - Duration::hours(hours_ago),
            quota_group: None,
            week: Some(week),
            session: None,
            week_reset: Some(reset),
        }
    }

    #[test]
    fn burn_rate_uses_only_the_current_week() {
        let now = Utc::now();
        let (old, cur) = (now - Duration::days(1), now + Duration::days(3));
        let samples = vec![s(60, 90.0, old), s(24, 10.0, cur), s(0, 30.0, cur)];
        let rate = burn_per_day(&samples, 72, now).unwrap();
        assert!((rate - 20.0).abs() < 0.5, "{rate}");
    }

    #[test]
    fn too_little_history_gives_no_rate() {
        let now = Utc::now();
        let cur = now + Duration::days(3);
        assert!(burn_per_day(&[s(0, 30.0, cur)], 72, now).is_none());
        assert!(burn_per_day(&[], 72, now).is_none());
    }
}
