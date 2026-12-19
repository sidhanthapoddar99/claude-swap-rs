//! Incremental quota observations from Codex rollout logs.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use super::samples::{self, Sample, SampleSource};
use crate::harness::{codex, Harness};
use crate::model::Snapshot;
use crate::store::{Account, Registry};
use crate::{fsx, paths};

#[derive(Default)]
pub struct Import {
    pub samples: usize,
    pub shared_dirs: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Cursor {
    offset: u64,
    /// Detect replacement even when the replacement is longer.
    head: String,
    /// Detect truncation and regrowth with the same first line.
    tail: String,
}

#[derive(Deserialize)]
struct Event {
    #[serde(rename = "type")]
    kind: String,
    timestamp: DateTime<Utc>,
    payload: Payload,
}

#[derive(Deserialize)]
struct Payload {
    #[serde(rename = "type")]
    kind: Option<String>,
    rate_limits: Option<RateLimits>,
}

#[derive(Deserialize)]
struct RateLimits {
    primary: Option<LogWindow>,
    secondary: Option<LogWindow>,
    limit_id: Option<String>,
    limit_name: Option<String>,
    credits: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct LogWindow {
    used_percent: f64,
    window_minutes: Option<i64>,
    resets_at: Option<i64>,
}

fn sample(line: &[u8]) -> Option<Sample> {
    let event: Event = serde_json::from_slice(line).ok()?;
    if event.kind != "event_msg" || event.payload.kind.as_deref() != Some("token_count") {
        return None;
    }
    let limits = event.payload.rate_limits?;
    let scope = limits
        .limit_id
        .as_deref()
        .filter(|id| !id.eq_ignore_ascii_case("codex"))
        .map(|id| limits.limit_name.as_deref().unwrap_or(id));
    let windows = [limits.primary, limits.secondary]
        .into_iter()
        .flatten()
        .map(|w| {
            let secs = w
                .window_minutes
                .and_then(|m| m.checked_mul(60))
                .unwrap_or(0);
            codex::quota_window(w.used_percent, secs, w.resets_at, scope)
        })
        .collect();
    let mut snap = Snapshot::new(windows);
    snap.fetched_at = event.timestamp;
    snap.credits = limits.credits.as_ref().and_then(codex::quota_credits);
    if snap.windows.is_empty() && snap.credits.is_none() {
        return None;
    }
    Some(Sample::from_snapshot(&snap, SampleSource::CodexLog))
}

fn rollouts(dir: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("cannot list {}", dir.display()))? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            rollouts(&entry.path(), files)?;
        } else if file_type.is_file()
            && entry
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with("rollout-") && n.ends_with(".jsonl"))
        {
            files.push(entry.path());
        }
    }
    Ok(())
}

fn fingerprint(file: &mut File, end: u64) -> Result<(String, String)> {
    use sha2::{Digest, Sha256};

    let length = end.min(128) as usize;
    let mut bytes = [0; 128];
    file.seek(SeekFrom::Start(0))?;
    file.read_exact(&mut bytes[..length])?;
    let head = format!("{:x}", Sha256::digest(&bytes[..length]));
    file.seek(SeekFrom::Start(end - length as u64))?;
    file.read_exact(&mut bytes[..length])?;
    let tail = format!("{:x}", Sha256::digest(&bytes[..length]));
    Ok((head, tail))
}

fn read_new(
    path: &Path,
    previous: Option<&Cursor>,
    mut take: impl FnMut(Sample),
) -> Result<Cursor> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut offset = 0;
    if let Some(cursor) = previous.filter(|c| c.offset <= length) {
        let (head, tail) = fingerprint(&mut file, cursor.offset)?;
        if head == cursor.head && tail == cursor.tail {
            offset = cursor.offset;
        }
    }
    file.seek(SeekFrom::Start(offset))?;
    // Read only what existed at open time. Keep a partial final line for the next pass.
    let mut reader = BufReader::new((&mut file).take(length - offset));
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line)?;
        if !line.ends_with(b"\n") {
            break;
        }
        offset += read as u64;
        if let Some(sample) = sample(&line) {
            take(sample);
        }
    }
    let (head, tail) = fingerprint(&mut file, offset)?;
    Ok(Cursor { offset, head, tail })
}

fn cursor_file(key: &str) -> PathBuf {
    paths::usage_dir()
        .join("codex-cursors")
        .join(format!("{key}.json"))
}

pub(super) fn forget(key: &str) -> Result<()> {
    match fs::remove_file(cursor_file(key)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn import_dir(
    account: &Account,
    dir: &Path,
    now: DateTime<Utc>,
    days: u32,
    report: &mut Import,
) -> Result<()> {
    let key = account.key();
    let cursor_file = cursor_file(&key);
    let old: BTreeMap<PathBuf, Cursor> = fsx::read_json(&cursor_file)?.unwrap_or_default();
    let mut updated = BTreeMap::new();
    let mut files = Vec::new();
    let cutoff = samples::cutoff(now, days);
    rollouts(dir, &mut files)?;
    files.sort();
    let mut batch = Vec::new();
    for file in files {
        let previous = old.get(&file);
        match read_new(&file, previous, |s| {
            if s.t >= cutoff {
                batch.push(s);
            }
        }) {
            Ok(cursor) => {
                updated.insert(file, cursor);
            }
            Err(e) => {
                if let Some(previous) = previous {
                    updated.insert(file.clone(), previous.clone());
                }
                report.errors.push(format!(
                    "{key}: could not read rollout {}: {e:#}",
                    file.display()
                ));
            }
        }
        if batch.len() >= 1024 {
            report.samples += samples::write(account, std::mem::take(&mut batch), now, days)?;
        }
    }
    if !batch.is_empty() {
        report.samples += samples::write(account, batch, now, days)?;
    }
    // Advance only after storing samples; timestamp deduplication makes retries safe.
    if updated.len() != old.len()
        || updated.iter().any(|(path, cursor)| {
            old.get(path).is_none_or(|before| {
                before.offset != cursor.offset
                    || before.head != cursor.head
                    || before.tail != cursor.tail
            })
        })
    {
        samples::with_account(account, || fsx::write_json(&cursor_file, &updated))?;
    }
    Ok(())
}

pub fn import(registry: &Registry, now: DateTime<Utc>, days: u32) -> Result<Import> {
    let mut dirs = BTreeMap::<PathBuf, BTreeSet<String>>::new();
    let ownership_file = paths::usage_dir().join("shared-codex-sessions.json");
    let mut shared: BTreeSet<PathBuf> = fsx::read_json(&ownership_file)?.unwrap_or_default();
    let previous = shared.len();
    let mut report = Import::default();
    let known = registry
        .of(Harness::Codex)
        .map(|a| (a.key(), a.config_dir(), true));
    let unreadable = registry.unreadable_keys(Harness::Codex).map(|key| {
        let dir = if key == "codex-0" {
            Harness::Codex.native_dir()
        } else {
            paths::account_dir(&key).join("config_dir")
        };
        (key, dir, false)
    });
    for (key, config, readable) in known.chain(unreadable) {
        match config.join("sessions").canonicalize() {
            Ok(dir) if !readable => {
                shared.insert(dir);
            }
            Ok(dir) => {
                dirs.entry(dir).or_default().insert(key);
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => report
                .errors
                .push(format!("{key}: cannot locate Codex sessions: {e}")),
        }
    }
    // A directory remains ambiguous after a profile is removed or stops
    // linking it. The older events still have no login attribution.
    shared.extend(
        dirs.iter()
            .filter(|(_, keys)| keys.len() > 1)
            .map(|(dir, _)| dir.clone()),
    );
    if shared.len() != previous {
        fsx::write_json(&ownership_file, &shared)?;
    }
    for (dir, keys) in dirs {
        if shared.contains(&dir) {
            report.shared_dirs += 1;
            continue;
        }
        let key = keys.first().expect("session directory has an account");
        let account = registry.get(key).expect("session owner is in the registry");
        if let Err(e) = import_dir(account, &dir, now, days, &mut report) {
            report.errors.push(format!("{key}: {e:#}"));
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Sandbox;
    use std::io::Write;

    fn line(time: DateTime<Utc>) -> String {
        serde_json::json!({
            "timestamp": time,
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "rate_limits": {
                    "primary": {"used_percent": 24.5, "window_minutes": 300, "resets_at": 1_800_000_000_i64},
                    "secondary": {"used_percent": 48, "window_minutes": 10080, "resets_at": 1_800_604_800_i64},
                    "credits": {"has_credits": true, "balance": "10.5"}
                }
            }
        }).to_string()
    }

    #[test]
    fn codex_log_and_api_series_attribute_only_supported_spends() {
        use crate::model::WindowKind;
        use crate::usage::resets::{trends, Cause, ResetKind};
        use serde_json::json;
        let at = |s: i64| DateTime::from_timestamp(1_800_000_000 + s, 0).unwrap();
        let deadlines = |s| {
            if s < 100 {
                (6000, 10000)
            } else {
                (18100, 604901)
            }
        };
        let api = |s, pct, spares| {
            let (short, week) = deadlines(s);
            let window = |secs, due| {
                json!({
                    "used_percent": pct, "limit_window_seconds": secs, "reset_at": at(due).timestamp()
                })
            };
            let mut snap = codex::parse(&json!({
                "rate_limit": {
                    "primary_window": window(18000, short),
                    "secondary_window": window(604800, week)
                },
                "code_review_rate_limit": {"primary_window": window(604800, 10000)},
                "rate_limit_reset_credits": {"available_count": spares},
            }));
            snap.fetched_at = at(s);
            if spares == 1 {
                snap.grants = codex::parse_grants(
                    &json!({"credits":[{"status":"available","expires_at":null}]}),
                    at(s),
                );
            }
            Sample::from_snapshot(&snap, SampleSource::Background)
        };
        let log = |s, pct| {
            let (short, week) = deadlines(s);
            let window = |minutes, due| {
                json!({
                    "used_percent": pct, "window_minutes": minutes, "resets_at": at(due).timestamp()
                })
            };
            let record = json!({
                "timestamp": at(s), "type": "event_msg",
                "payload": {"type": "token_count", "rate_limits": {
                    "primary": window(300, short), "secondary": window(10080, week)
                }}
            });
            sample(&serde_json::to_vec(&record).unwrap()).unwrap()
        };
        let readings = [
            // One non-expiring spare cleared two jittered limits and an
            // API-only code review window with an unchanged deadline.
            api(0, 80, 1),
            log(90, 90),
            log(110, 0),
            api(180, 1, 0),
            // Two more resets between confirmed zero balances.
            log(240, 90),
            log(300, 0),
            log(360, 90),
            log(420, 0),
            api(500, 1, 0),
            // The last API balance before this log drop is over 12h old.
            log(43800, 90),
            log(43900, 0),
            api(44000, 1, 0),
        ];
        let all = trends(&readings, &Default::default());
        assert_eq!(all.len(), 3);
        for (window, t) in all {
            let first = &t.resets[0];
            assert_eq!(first.cause, Cause::Banked);
            assert!(!first.candidate());
            assert_eq!(t.events[0].cause, Cause::Banked);
            if window.kind == WindowKind::WeeklyScoped {
                assert_eq!((first.kind, first.by), (ResetKind::Restored, at(180)));
            } else {
                assert_eq!((first.kind, first.by), (ResetKind::Early, at(110)));
                assert!(t.resets[1..3].iter().all(|r| r.cause == Cause::Global));
            }
            if window.kind == WindowKind::Weekly {
                let last = t.resets.last().unwrap();
                assert_eq!((last.by, last.cause), (at(43900), Cause::Banked));
                assert!(last.candidate(), "only the legacy shape suggests banked");
            }
        }
    }

    #[test]
    fn usage_codex_ignores_inactive_zero_credit_events() {
        let mut record: serde_json::Value = serde_json::from_str(&line(Utc::now())).unwrap();
        let limits = &mut record["payload"]["rate_limits"];
        limits["credits"] =
            serde_json::json!({"has_credits": false, "unlimited": false, "balance": "0"});
        let with_windows = sample(&serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(with_windows.credits.is_none());
        let limits = &mut record["payload"]["rate_limits"];
        limits["primary"] = serde_json::Value::Null;
        limits["secondary"] = serde_json::Value::Null;
        assert!(sample(&serde_json::to_vec(&record).unwrap()).is_none());
        record["payload"]["rate_limits"]["credits"]["has_credits"] = true.into();
        assert!(
            sample(&serde_json::to_vec(&record).unwrap())
                .unwrap()
                .credits
                .unwrap()
                .enabled
        );
    }

    #[test]
    fn usage_import_is_incremental_dedupes_and_retries_a_partial_line() {
        let sandbox = Sandbox::new();
        let dir = sandbox.native(Harness::Codex).join("sessions/2026/12/08");
        let registry = Registry::load().unwrap();
        fs::create_dir_all(&dir).unwrap();
        let now = Utc::now();
        let path = dir.join("rollout-test.jsonl");
        let first = line(now);
        let second = line(now + chrono::Duration::seconds(1));
        fs::write(&path, format!("{first}\n{}", &second[..40])).unwrap();
        fs::write(dir.join("rollout-copy.jsonl"), format!("{first}\n")).unwrap();
        assert_eq!(import(&registry, now, 365).unwrap().samples, 1);
        let saved = samples::samples("codex-0", None).unwrap();
        assert_eq!(saved[0].windows.len(), 2);
        assert_eq!(saved[0].windows[0].window_secs, Some(18_000));
        assert_eq!(saved[0].windows[1].used_pct, 48.0);
        assert_eq!(saved[0].credits.as_ref().unwrap().balance, Some(10.5));

        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(file, "{}", &second[40..]).unwrap();
        assert_eq!(import(&registry, now, 365).unwrap().samples, 1);
        assert_eq!(import(&registry, now, 365).unwrap().samples, 0);

        fs::write(
            &path,
            format!("{}\n", line(now + chrono::Duration::seconds(2))),
        )
        .unwrap();
        assert_eq!(import(&registry, now, 365).unwrap().samples, 1);
    }

    #[cfg(unix)]
    #[test]
    fn usage_shared_rollouts_are_never_credited_to_every_account() {
        let sandbox = Sandbox::new();
        let dir = sandbox.native(Harness::Codex).join("sessions");
        fs::create_dir(&dir).unwrap();
        let account = crate::manage::create(Harness::Codex, "work").unwrap();
        let shared = account.config_dir().join("sessions");
        if !shared.exists() {
            std::os::unix::fs::symlink(&dir, &shared).unwrap();
        }
        let now = Utc::now();
        fs::write(dir.join("rollout-test.jsonl"), format!("{}\n", line(now))).unwrap();
        let result = import(&Registry::load().unwrap(), now, 365).unwrap();
        assert_eq!(result.shared_dirs, 1);
        assert_eq!(result.samples, 0);

        crate::manage::remove(&account, &crate::sessions::Live::new()).unwrap();
        let result = import(&Registry::load().unwrap(), now, 365).unwrap();
        assert_eq!(result.shared_dirs, 1);
        assert_eq!(result.samples, 0);
    }
}
