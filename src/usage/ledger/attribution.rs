use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use chrono::{DateTime, Utc};

use crate::store::Registry;
use crate::usage::tokens::{GrokCall, Kind, Tokens, Turn};

use super::scan::FileState;

fn unique<T: Copy + Ord>(choices: &BTreeSet<T>) -> Option<T> {
    (choices.len() == 1).then(|| *choices.first().unwrap())
}

struct Call<'a> {
    data: &'a GrokCall,
    account: Option<&'a str>,
}

pub(super) struct Evidence<'a> {
    codex_accounts: BTreeMap<&'a str, BTreeSet<String>>,
    agy: BTreeMap<&'a str, BTreeSet<&'a str>>,
    grok: BTreeMap<&'a str, Vec<Call<'a>>>,
    grok_ends: BTreeMap<String, BTreeMap<DateTime<Utc>, BTreeSet<String>>>,
}

impl<'a> Evidence<'a> {
    pub fn collect(registry: &'a Registry, files: &'a [FileState]) -> Result<Self> {
        let mut evidence = Self {
            codex_accounts: BTreeMap::new(),
            agy: BTreeMap::new(),
            grok: BTreeMap::new(),
            grok_ends: BTreeMap::new(),
        };
        for account in registry.of(crate::harness::Harness::Codex) {
            if let Some(id) = &account.meta.identity.account_id {
                evidence
                    .codex_accounts
                    .entry(id)
                    .or_default()
                    .insert(account.key());
            }
        }
        // An account-scoped rollout identifies a vendor account. With a
        // single saved profile for that identity, use the profile even if
        // the native login is a second alias for it.
        for accounts in evidence.codex_accounts.values_mut() {
            if accounts.len() > 1 {
                accounts.remove("codex-0");
            }
        }
        for file in files {
            let account = file.source.account();
            for workspace in &file.parsed.workspaces {
                // Each local cache can contain the entire shared brain.
                // It can identify a workspace, but not the account.
                evidence
                    .agy
                    .entry(&workspace.session)
                    .or_default()
                    .extend(workspace.cwd.as_deref());
            }
            for data in &file.parsed.grok.calls {
                evidence
                    .grok
                    .entry(&data.session)
                    .or_default()
                    .push(Call { data, account });
            }
            if file.kind == Kind::GrokUsage {
                for turn in file.turns() {
                    let turn = turn?;
                    evidence
                        .grok_ends
                        .entry(turn.session_id)
                        .or_default()
                        .entry(turn.time)
                        .or_default()
                        .insert(turn.model);
                }
            }
        }
        for session in evidence.grok.values_mut() {
            session.sort_by_key(|call| call.data.time);
        }
        Ok(evidence)
    }

    fn grok_calls(&self, turn: &Turn) -> (Option<&str>, Option<Vec<Tokens>>) {
        let Some(calls) = self.grok.get(turn.session_id.as_str()) else {
            return (None, None);
        };
        let ends = &self.grok_ends[turn.session_id.as_str()];
        let previous = ends.range(..turn.time).next_back().map(|(time, _)| time);
        let start = previous.map_or(0, |time| {
            calls.partition_point(|call| call.data.time <= *time)
        });
        let end = calls.partition_point(|call| call.data.time <= turn.time);
        let calls = &calls[start..end];

        // Match the request count and each token component before pricing
        // call-by-call. Logs without model IDs cannot split a mixed-model turn.
        let who = calls
            .first()
            .and_then(|call| call.account)
            .filter(|account| calls.iter().all(|call| call.account == Some(*account)));
        if turn.requests != Some(calls.len() as u64)
            || calls.is_empty()
            || ends[&turn.time].len() > 1
        {
            return (who, None);
        }
        let mut sum = Tokens::default();
        for call in calls {
            sum += call.data.tokens;
        }
        if sum != turn.tokens {
            return (who, None);
        }
        (
            who,
            Some(calls.iter().map(|call| call.data.tokens).collect()),
        )
    }

    pub fn for_turn(
        &self,
        file: &'a FileState,
        turn: &Turn,
        history: &sightings::History<'_>,
    ) -> Resolved {
        if file.kind == Kind::Claude {
            return claude::resolve(history, file, turn);
        }
        let spaces = history.locations;
        let mut account = turn.account.as_deref().or_else(|| file.source.account());
        let mut cwd = turn.cwd.as_deref();
        let mut requests = None;
        match turn.agent.as_str() {
            "codex" => {
                let creator = file
                    .parsed
                    .codex_account()
                    .and_then(|id| self.codex_accounts.get(id))
                    .filter(|matches| matches.len() == 1)
                    .and_then(BTreeSet::first)
                    .map(String::as_str);
                account = creator.or(account);
            }
            "agy" => {
                if let Some(metadata) = self.agy.get(turn.session_id.as_str()) {
                    cwd = cwd.or_else(|| unique(metadata));
                }
            }
            "grok" => {
                let (observed, calls) = self.grok_calls(turn);
                account = observed.or(account);
                requests = calls;
            }
            _ => {}
        }
        let time = turn.time.timestamp();
        // A direct per-request record takes precedence over sightings.
        // Otherwise recorded herdr sightings can establish the account.
        let account = account.or_else(|| history.account(&turn.agent, &turn.session_id, time));
        let space = spaces.space(&turn.agent, &turn.session_id, time);
        Resolved {
            account: account.map(str::to_owned),
            cwd: cwd.map(str::to_owned),
            space: space.map(str::to_owned),
            requests,
        }
    }
}

pub(super) struct Resolved {
    pub account: Option<String>,
    pub cwd: Option<String>,
    pub space: Option<String>,
    pub requests: Option<Vec<Tokens>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        harness::Harness,
        store::{Account, AccountMeta},
    };

    fn codex(id: u32, identity: &str) -> Account {
        let mut meta = AccountMeta {
            id,
            ..AccountMeta::default()
        };
        meta.identity.account_id = Some(identity.into());
        Account {
            harness: Harness::Codex,
            meta,
        }
    }

    #[test]
    fn a_root_alias_does_not_make_an_account_scoped_rollout_unknown() {
        let mut registry = Registry::from_accounts(vec![
            codex(0, "business"),
            codex(1, "business"),
            codex(2, "personal"),
        ]);
        let evidence = Evidence::collect(&registry, &[]).unwrap();
        assert_eq!(
            unique(
                &evidence.codex_accounts["business"]
                    .iter()
                    .map(String::as_str)
                    .collect()
            ),
            Some("codex-1")
        );
        assert_eq!(
            evidence.codex_accounts["personal"],
            BTreeSet::from(["codex-2".to_string()])
        );

        registry.accounts.push(codex(3, "business"));
        let evidence = Evidence::collect(&registry, &[]).unwrap();
        assert_eq!(evidence.codex_accounts["business"].len(), 2);
    }
}
pub(super) mod claude;
pub(super) mod sightings;
