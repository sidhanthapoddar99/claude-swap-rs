//! Account evidence from a saved conversation in herdr.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::weeks::Weeks;
use crate::usage::spaces::Locations;
use crate::{
    harness::Harness,
    store::{self, Registry},
};

pub(in crate::usage::ledger) type SavedSightings = BTreeMap<String, BTreeSet<(i64, String)>>;
pub(in crate::usage::ledger) type SavedByAgent = BTreeMap<String, SavedSightings>;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
struct Observation<'a> {
    first: i64,
    last: i64,
    account: &'a str,
}

#[derive(Deserialize)]
struct Saved {
    saved_at: i64,
    terminals: Vec<SavedTerminal>,
}

#[derive(Deserialize)]
struct SavedTerminal {
    agent: String,
    account: String,
    session: Option<String>,
    #[serde(default)]
    asleep: bool,
    /// When it was last seen running, for one that waits for a restore.
    #[serde(default)]
    waiting_since: Option<i64>,
}

pub(in crate::usage::ledger) struct History<'a> {
    pub locations: &'a Locations,
    saved: SavedByAgent,
    registry: &'a Registry,
    /// The weeks of the Codex accounts' limits.
    pub weeks: Weeks,
}

impl<'a> History<'a> {
    pub fn load(
        locations: &'a Locations,
        registry: &'a Registry,
        usage: &Path,
        claude: Option<&SavedSightings>,
        others: &SavedByAgent,
    ) -> Self {
        let mut history = Self {
            locations,
            saved: others.clone(),
            registry,
            weeks: Weeks::load(&super::codex_logins(registry)),
        };
        if let Some(claude) = claude {
            history.saved.insert("claude".to_owned(), claude.clone());
        }
        let Some(root) = usage.parent() else {
            return history;
        };
        for name in ["herdr-saved.json", "herdr-saved.prev.json"] {
            let path = root.join(name);
            let saved = match crate::fsx::read_json::<Saved>(&path) {
                Ok(Some(saved)) => saved,
                Ok(None) => continue,
                Err(error) => {
                    eprintln!("cswap: skipped {}: {error:#}", path.display());
                    continue;
                }
            };
            for terminal in saved.terminals {
                // A restore entry for a sleeping process reflects its old
                // login. Saving it again does not observe that login running.
                let seen_at = terminal.waiting_since.unwrap_or(saved.saved_at);
                if !terminal.asleep && Harness::ALL.iter().any(|h| h.id() == terminal.agent) {
                    if let Some(session) = terminal.session.filter(|id| !id.is_empty()) {
                        let covered =
                            locations
                                .history(&terminal.agent, &session)
                                .iter()
                                .any(|s| {
                                    s.account == terminal.account
                                        && (s.first_seen..=s.last_seen).contains(&seen_at)
                                });
                        if !covered {
                            history
                                .saved
                                .entry(terminal.agent)
                                .or_default()
                                .entry(session)
                                .or_default()
                                .insert((seen_at, terminal.account));
                        }
                    }
                }
            }
        }
        history
    }

    fn observations<'b>(
        &'b self,
        agent: &str,
        session: &str,
    ) -> impl Iterator<Item = Observation<'b>> + Clone {
        let live = self
            .locations
            .history(agent, session)
            .iter()
            .map(|s| Observation {
                first: s.first_seen,
                last: s.last_seen,
                account: &s.account,
            });
        let saved = self
            .saved
            .get(agent)
            .and_then(|sessions| sessions.get(session))
            .into_iter()
            .flatten()
            .map(|(time, account)| Observation {
                first: *time,
                last: *time,
                account,
            });
        let harness = Harness::from_id(agent);
        live.chain(saved)
            .filter(move |s| {
                s.first <= s.last
                    && store::parse_key(s.account).is_some_and(|(h, _)| Some(h) == harness)
            })
            .map(|mut s| {
                if !self.registry.get(s.account).is_some_and(|account| {
                    account
                        .meta
                        .created_at
                        .is_none_or(|created| s.first >= created.timestamp())
                }) {
                    // An old or deleted account still marks a possible
                    // switch, but it cannot credit the current profile.
                    s.account = "";
                }
                s
            })
    }

    pub fn account(&self, agent: &str, session: &str, time: i64) -> Option<&str> {
        let account = owner(self.observations(agent, session), time)?;
        (!account.is_empty()).then_some(account)
    }

    pub fn claude_saved(&self) -> SavedSightings {
        self.saved.get("claude").cloned().unwrap_or_default()
    }

    pub fn other_saved(&self) -> SavedByAgent {
        self.saved
            .iter()
            .filter(|(agent, _)| *agent != "claude")
            .map(|(agent, sessions)| (agent.clone(), sessions.clone()))
            .collect()
    }

    pub fn other_fingerprint(&self, sessions: &[(String, String, i64)]) -> Result<[u8; 32]> {
        let mut digest = Sha256::new();
        digest.update(serde_json::to_vec(&self.weeks.evidence())?);
        for (agent, session, _) in sessions.iter().filter(|(agent, _, _)| agent != "claude") {
            let evidence = self.fingerprint(agent, session)?;
            if evidence != [0; 32] {
                digest.update(serde_json::to_vec(&(agent, session, evidence))?);
            }
        }
        Ok(digest.finalize().into())
    }

    pub fn fingerprint(&self, agent: &str, session: &str) -> Result<[u8; 32]> {
        let observations: BTreeSet<_> = self.observations(agent, session).collect();
        let accounts: BTreeSet<_> = observations.iter().map(|s| s.account).collect();
        let locations: BTreeSet<_> = self
            .locations
            .history(agent, session)
            .iter()
            .filter(|s| !s.account_only)
            .map(|s| (s.first_seen, s.space.as_deref()))
            .collect();
        if accounts.is_empty() && locations.is_empty() {
            return Ok([0; 32]);
        }
        let mut digest = Sha256::new();
        // More sightings of the same owner cannot change ownership. Include
        // timing only for conversations observed on different accounts.
        if accounts.len() > 1 {
            digest.update(serde_json::to_vec(&observations)?);
        }
        digest.update(serde_json::to_vec(&(accounts, locations))?);
        Ok(digest.finalize().into())
    }
}

#[derive(Default)]
struct Nearest<'a> {
    at: Option<i64>,
    account: Option<&'a str>,
}

impl<'a> Nearest<'a> {
    fn observe(&mut self, time: i64, account: &'a str, closer: impl Fn(i64, i64) -> bool) {
        match self.at {
            Some(old) if old == time && self.account != Some(account) => self.account = None,
            Some(old) if !closer(time, old) => {}
            _ => {
                self.at = Some(time);
                self.account = Some(account);
            }
        }
    }
}

fn owner<'a>(sightings: impl Iterator<Item = Observation<'a>>, time: i64) -> Option<&'a str> {
    let (mut before, mut after) = (Nearest::default(), Nearest::default());
    let mut covering = None;
    for sighting in sightings {
        if time < sighting.first {
            after.observe(sighting.first, sighting.account, |new, old| new < old);
        } else if time > sighting.last {
            before.observe(sighting.last, sighting.account, |new, old| new > old);
        } else if covering.is_none_or(|a| a == sighting.account) {
            covering = Some(sighting.account);
        } else {
            return None;
        }
    }
    covering.or_else(|| match (before.at, after.at) {
        (Some(left), Some(right)) => {
            let (before, after) = (before.account?, after.account?);
            let (left, right, time) = (i128::from(left), i128::from(right), i128::from(time));
            Some(if time - left < right - time {
                before
            } else {
                after
            })
        }
        (Some(_), None) => before.account,
        (None, Some(_)) => after.account,
        (None, None) => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observation(first: i64, last: i64, account: &str) -> Observation<'_> {
        Observation {
            first,
            last,
            account,
        }
    }

    #[test]
    fn extends_to_both_ends_of_a_sighted_conversation() {
        let history = [observation(12, 31, "claude-1")];
        for time in [2, 12, 20, 31, 40] {
            assert_eq!(owner(history.into_iter(), time), Some("claude-1"));
        }
        assert_eq!(owner(std::iter::empty(), 20), None);
    }

    #[test]
    fn splits_an_unobserved_switch_at_the_midpoint() {
        let history = [
            observation(10, 30, "claude-1"),
            observation(50, 60, "claude-2"),
            observation(80, 90, "claude-1"),
        ];
        for (time, expected) in [
            (1, "claude-1"),
            (39, "claude-1"),
            (40, "claude-2"),
            (69, "claude-2"),
            (70, "claude-1"),
            (100, "claude-1"),
        ] {
            assert_eq!(owner(history.into_iter(), time), Some(expected));
        }
    }

    #[test]
    fn leaves_concurrent_or_tied_conflicting_sightings_unknown() {
        let history = [
            observation(10, 30, "claude-1"),
            observation(20, 30, "claude-2"),
            observation(50, 60, "claude-3"),
        ];
        assert_eq!(owner(history.into_iter(), 19), Some("claude-1"));
        for time in [25, 30, 40] {
            assert_eq!(owner(history.into_iter(), time), None);
        }
        assert_eq!(owner(history.into_iter(), 50), Some("claude-3"));
    }

    #[test]
    fn a_previous_save_cannot_credit_a_reused_account_key() {
        let registry = Registry::from_accounts(vec![store::Account {
            harness: crate::harness::Harness::Claude,
            meta: store::AccountMeta {
                id: 1,
                created_at: chrono::DateTime::from_timestamp(50, 0),
                ..store::AccountMeta::default()
            },
        }]);
        let locations = Locations::default();
        let history = History {
            locations: &locations,
            saved: BTreeMap::from([(
                "claude".into(),
                BTreeMap::from([("old".into(), BTreeSet::from([(10, "claude-1".into())]))]),
            )]),
            registry: &registry,
            weeks: Weeks::default(),
        };
        assert_eq!(history.account("claude", "old", 20), None);
    }
}
