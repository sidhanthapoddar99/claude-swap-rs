//! The conversation locations observed during herdr saves.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{fsx, platform};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sighting {
    pub agent: String,
    pub session_id: String,
    pub account: String,
    pub space: Option<String>,
    pub tab: Option<String>,
    pub first_seen: i64,
    pub last_seen: i64,
}

#[derive(Default)]
pub(super) struct Locations {
    by_session: BTreeMap<(String, String), Vec<Sighting>>,
}

fn parse(bytes: &[u8]) -> Result<Locations> {
    let mut map = Locations::default();
    for line in bytes
        .split_inclusive(|&b| b == b'\n')
        .filter(|line| line.ends_with(b"\n"))
    {
        let entry: Sighting =
            serde_json::from_slice(line).context("invalid herdr usage sighting")?;
        let key = (entry.agent.clone(), entry.session_id.clone());
        let history = map.by_session.entry(key).or_default();
        if let Some(last) = history.last_mut().filter(|last| same_place(last, &entry)) {
            last.first_seen = last.first_seen.min(entry.first_seen);
            last.last_seen = last.last_seen.max(entry.last_seen);
        } else {
            history.push(entry);
        }
    }
    for history in map.by_session.values_mut() {
        history.sort_by_key(|entry| (entry.first_seen, entry.last_seen));
    }
    Ok(map)
}

fn same_place(a: &Sighting, b: &Sighting) -> bool {
    a.account == b.account && a.space == b.space && a.tab == b.tab
}

fn read(path: &Path) -> Result<Vec<u8>> {
    match fs::read(path) {
        Ok(bytes) => Ok(bytes),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e).context("cannot read herdr usage sightings"),
    }
}

impl Locations {
    pub fn load(dir: &Path) -> Result<Self> {
        parse(&read(&dir.join("spaces.jsonl"))?)
    }

    pub(super) fn fingerprint(&self, sessions: &[(String, String, i64)]) -> Result<[u8; 32]> {
        let mut digest = Sha256::new();
        for ((agent, id), history) in &self.by_session {
            let index = sessions.binary_search_by(|(a, s, _)| (a, s).cmp(&(agent, id)));
            let Ok(index) = index else { continue };
            let (_, _, last_use) = sessions[index];
            for sighting in history {
                let mut relevant = sighting.clone();
                relevant.last_seen = relevant.last_seen.min(last_use);
                digest.update(serde_json::to_vec(&relevant)?);
            }
        }
        Ok(digest.finalize().into())
    }

    pub fn history(&self, agent: &str, session: &str) -> &[Sighting] {
        self.by_session
            .get(&(agent.to_owned(), session.to_owned()))
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub fn space(&self, agent: &str, session: &str, time: i64) -> Option<&str> {
        let history = self.history(agent, session);
        let at = history
            .iter()
            .rev()
            .find(|s| s.first_seen <= time)
            .or_else(|| history.first())?
            .first_seen;
        let start = history.partition_point(|s| s.first_seen < at);
        let mut same_time = history[start..].iter().take_while(|s| s.first_seen == at);
        let space = history[start].space.as_deref()?;
        same_time
            .all(|s| s.space.as_deref() == Some(space))
            .then_some(space)
    }

    pub fn account(&self, agent: &str, session: &str, time: i64) -> Option<&str> {
        let history = self.history(agent, session);
        let mut covering = history
            .iter()
            .filter(|s| (s.first_seen..=s.last_seen).contains(&time));
        let account = &covering.next()?.account;
        covering.all(|s| s.account == *account).then_some(account)
    }
}

pub fn record(dir: &Path, sightings: impl Iterator<Item = Sighting>) -> Result<()> {
    let mut sightings = sightings.peekable();
    if sightings.peek().is_none() {
        return Ok(());
    }
    fsx::with_lock(&dir.join("space-lock"), || {
        let path = dir.join("spaces.jsonl");
        let bytes = read(&path)?;
        let mut map = parse(&bytes)?;
        let mut append = Vec::new();
        for mut entry in sightings {
            let key = (entry.agent.clone(), entry.session_id.clone());
            let history = map.by_session.entry(key).or_default();
            if let Some(last) = history.last().filter(|last| same_place(last, &entry)) {
                if last.last_seen >= entry.last_seen {
                    continue;
                }
                entry.first_seen = last.first_seen;
            }
            serde_json::to_writer(&mut append, &entry)?;
            append.push(b'\n');
            history.push(entry);
        }
        if append.is_empty() {
            return Ok(());
        }
        let lines = bytes.iter().filter(|&&byte| byte == b'\n').count();
        let episodes = map.by_session.values().map(Vec::len).sum::<usize>();
        if lines > episodes * 2 + 128 {
            let mut joined = bytes;
            if !joined.ends_with(b"\n") {
                joined.truncate(
                    joined
                        .iter()
                        .rposition(|&b| b == b'\n')
                        .map_or(0, |i| i + 1),
                );
            }
            joined.extend_from_slice(&append);
            let compacted = parse(&joined)?;
            let mut data = Vec::new();
            for history in compacted.by_session.into_values() {
                for sighting in history {
                    serde_json::to_writer(&mut data, &sighting)?;
                    data.push(b'\n');
                }
            }
            return fsx::write_private(&path, &data);
        }
        let mut options = OpenOptions::new();
        options.append(true).create(true);
        let mut file = platform::private_open(&mut options).open(path)?;
        if !bytes.is_empty() && !bytes.ends_with(b"\n") {
            // The last writer died partway through an append. Keep the
            // complete observations and replace the interrupted tail.
            let end = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
            file.set_len(end as u64)?;
        }
        file.write_all(&append)?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_heartbeats_compact_without_losing_the_observed_range() {
        let dir = tempfile::tempdir().unwrap();
        let first = Sighting {
            agent: "claude".into(),
            session_id: "session".into(),
            account: "claude-1".into(),
            space: Some("Dev".into()),
            tab: None,
            first_seen: 10,
            last_seen: 10,
        };
        for time in 10..=400 {
            record(
                dir.path(),
                std::iter::once(Sighting {
                    first_seen: time,
                    last_seen: time,
                    ..first.clone()
                }),
            )
            .unwrap();
        }
        let map = Locations::load(dir.path()).unwrap();
        assert_eq!(map.history("claude", "session").len(), 1);
        assert_eq!(map.history("claude", "session")[0].last_seen, 400);
        assert_eq!(map.account("claude", "session", 9), None);
        assert_eq!(map.account("claude", "session", 10), Some("claude-1"));
        assert_eq!(map.account("claude", "session", 401), None);
        assert!(
            fs::read(dir.path().join("spaces.jsonl"))
                .unwrap()
                .split(|&b| b == b'\n')
                .count()
                < 140
        );
    }

    #[test]
    fn usage_space_sightings_follow_moves_and_extend_last_seen() {
        let dir = tempfile::tempdir().unwrap();
        let first = Sighting {
            agent: "claude".into(),
            session_id: "thread".into(),
            account: "claude-1".into(),
            space: Some("One".into()),
            tab: Some("Work".into()),
            first_seen: 10,
            last_seen: 10,
        };
        record(dir.path(), std::iter::once(first.clone())).unwrap();
        let path = dir.path().join("spaces.jsonl");
        let bytes = fs::metadata(&path).unwrap().len();
        record(dir.path(), std::iter::once(first.clone())).unwrap();
        assert_eq!(fs::metadata(path).unwrap().len(), bytes);
        record(
            dir.path(),
            std::iter::once(Sighting {
                first_seen: 20,
                last_seen: 20,
                ..first.clone()
            }),
        )
        .unwrap();
        record(
            dir.path(),
            std::iter::once(Sighting {
                account: "claude-2".into(),
                space: Some("Two".into()),
                first_seen: 30,
                last_seen: 30,
                ..first
            }),
        )
        .unwrap();

        let locations = Locations::load(dir.path()).unwrap();
        let history = locations.history("claude", "thread");
        assert_eq!((history[0].first_seen, history[0].last_seen), (10, 20));
        assert_eq!(locations.space("claude", "thread", 0), Some("One"));
        assert_eq!(locations.space("claude", "thread", 30), Some("Two"));
        assert_eq!(locations.account("claude", "thread", 15), Some("claude-1"));
        assert_eq!(locations.account("claude", "thread", 25), None);
    }
}
