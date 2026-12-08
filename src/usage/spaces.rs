//! Conversation accounts and locations observed in running agents.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::{fsx, platform};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sighting {
    pub agent: String,
    pub session_id: String,
    pub account: String,
    pub space: Option<String>,
    pub tab: Option<String>,
    /// A process sighting cannot say whether a herdr location changed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub account_only: bool,
    pub first_seen: i64,
    pub last_seen: i64,
}

#[derive(Default)]
pub(super) struct Locations {
    by_session: BTreeMap<(String, String), Vec<Sighting>>,
}

fn parse(path: &Path, bytes: &[u8]) -> (Locations, usize) {
    let mut map = Locations::default();
    let mut skipped = 0;
    for line in bytes.split_inclusive(|&b| b == b'\n') {
        if let Some(entry) = line
            .ends_with(b"\n")
            .then(|| serde_json::from_slice(line).ok())
            .flatten()
        {
            map.observe(&entry);
        } else {
            skipped += 1;
        }
    }
    if skipped > 0 {
        eprintln!(
            "cswap: skipped {skipped} invalid usage sightings in {}",
            path.display()
        );
    }
    for history in map.by_session.values_mut() {
        history.sort_by_key(|entry| (entry.first_seen, entry.last_seen));
    }
    (map, skipped)
}

fn read(path: &Path) -> Result<Vec<u8>> {
    match fs::read(path) {
        Ok(bytes) => Ok(bytes),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e).context("cannot read usage sightings"),
    }
}

impl Locations {
    fn observe(&mut self, entry: &Sighting) -> bool {
        let key = (entry.agent.clone(), entry.session_id.clone());
        let history = self.by_session.entry(key).or_default();
        // Process samples and herdr saves have separate location histories.
        // Neither can extend an account's range past another account.
        let previous = history
            .iter_mut()
            .rev()
            .take_while(|last| last.account == entry.account)
            .find(|last| last.account_only == entry.account_only);
        if let Some(last) =
            previous.filter(|last| last.space == entry.space && last.tab == entry.tab)
        {
            let first = last.first_seen.min(entry.first_seen);
            let end = last.last_seen.max(entry.last_seen);
            let changed = (first, end) != (last.first_seen, last.last_seen);
            last.first_seen = first;
            last.last_seen = end;
            changed
        } else {
            history.push(entry.clone());
            true
        }
    }

    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join("spaces.jsonl");
        Ok(parse(&path, &read(&path)?).0)
    }

    pub fn history(&self, agent: &str, session: &str) -> &[Sighting] {
        self.by_session
            .get(&(agent.to_owned(), session.to_owned()))
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub fn space(&self, agent: &str, session: &str, time: i64) -> Option<&str> {
        let history = self.history(agent, session);
        let locations = history.iter().filter(|s| !s.account_only);
        let nearest = locations
            .clone()
            .rev()
            .find(|s| s.first_seen <= time)
            .or_else(|| locations.clone().next())?;
        let space = nearest.space.as_deref()?;
        let start = history.partition_point(|s| s.first_seen < nearest.first_seen);
        history[start..]
            .iter()
            .take_while(|s| s.first_seen == nearest.first_seen)
            .filter(|s| !s.account_only)
            .all(|s| s.space.as_deref() == Some(space))
            .then_some(space)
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
        let (mut map, skipped) = parse(&path, &bytes);
        let mut append = Vec::new();
        for entry in sightings {
            if map.observe(&entry) {
                serde_json::to_writer(&mut append, &entry)?;
                append.push(b'\n');
            }
        }
        if append.is_empty() && skipped == 0 {
            return Ok(());
        }
        let lines = bytes.iter().filter(|&&byte| byte == b'\n').count();
        let episodes = map.by_session.values().map(Vec::len).sum::<usize>();
        if skipped > 0 || lines > episodes * 2 + 128 {
            let mut data = Vec::new();
            for history in map.by_session.into_values() {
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
            account_only: false,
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
        let sighting = &map.history("claude", "session")[0];
        assert_eq!((sighting.first_seen, sighting.last_seen), (10, 400));
        assert_eq!(sighting.account, "claude-1");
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
            account_only: false,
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
        assert_eq!(history[0].account, "claude-1");
        assert_eq!(history[1].account, "claude-2");
    }

    #[test]
    fn process_sightings_compact_without_erasing_locations_or_bridging_switches() {
        let dir = tempfile::tempdir().unwrap();
        let sighting = |time, account: &str, space: Option<&str>| Sighting {
            agent: "claude".into(),
            session_id: "thread".into(),
            account: account.into(),
            space: space.map(str::to_owned),
            tab: None,
            account_only: space.is_none(),
            first_seen: time,
            last_seen: time,
        };
        record(
            dir.path(),
            [
                sighting(10, "claude-1", Some("One")),
                sighting(11, "claude-1", None),
                sighting(12, "claude-2", None),
                sighting(13, "claude-1", None),
                sighting(14, "claude-1", Some("Two")),
            ]
            .into_iter(),
        )
        .unwrap();
        for time in 15..=170 {
            let space = (time % 2 == 0).then_some("Two");
            record(
                dir.path(),
                std::iter::once(sighting(time, "claude-1", space)),
            )
            .unwrap();
        }
        let locations = Locations::load(dir.path()).unwrap();
        assert_eq!(locations.space("claude", "thread", 12), Some("One"));
        assert_eq!(locations.space("claude", "thread", 170), Some("Two"));
        let history = locations.history("claude", "thread");
        let account_ranges: Vec<_> = history
            .iter()
            .filter(|s| s.account_only)
            .map(|s| (s.account.as_str(), s.first_seen, s.last_seen))
            .collect();
        assert_eq!(
            account_ranges,
            [
                ("claude-1", 11, 11),
                ("claude-2", 12, 12),
                ("claude-1", 13, 169)
            ]
        );
        assert_eq!(history.len(), 5);
        let bytes = fs::read(dir.path().join("spaces.jsonl")).unwrap();
        assert!(bytes.split(|&b| b == b'\n').count() < 60);
    }
}
