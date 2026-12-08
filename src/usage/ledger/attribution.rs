use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use chrono::{DateTime, Utc};

use crate::store::Registry;
use crate::usage::spaces::Locations;
use crate::usage::tokens::{GrokCall, Kind, Tokens, Turn};

use super::scan::FileState;

#[derive(Default)]
struct Claims<'a> {
    accounts: BTreeSet<&'a str>,
    folders: BTreeSet<&'a str>,
}

fn unique<T: Copy + Ord>(choices: &BTreeSet<T>) -> Option<T> {
    (choices.len() == 1).then(|| *choices.first().unwrap())
}

struct Call<'a> {
    data: &'a GrokCall,
    account: Option<&'a str>,
}

pub(super) struct Evidence<'a> {
    codex_accounts: BTreeMap<&'a str, BTreeSet<String>>,
    agy: BTreeMap<&'a str, Claims<'a>>,
    grok: BTreeMap<&'a str, Vec<Call<'a>>>,
    grok_ends: BTreeMap<String, BTreeSet<DateTime<Utc>>>,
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
        for file in files {
            let account = file.source.account();
            for workspace in &file.parsed.workspaces {
                let entry = evidence.agy.entry(&workspace.session).or_default();
                entry.accounts.extend(account);
                entry.folders.extend(workspace.cwd.as_deref());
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
                        .insert(turn.time);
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
        let previous = self.grok_ends[turn.session_id.as_str()]
            .range(..turn.time)
            .next_back();
        let start = previous.map_or(0, |time| {
            calls.partition_point(|call| call.data.time <= *time)
        });
        let end = calls.partition_point(|call| call.data.time <= turn.time);
        let calls = &calls[start..end];

        // Match the request count and each token component before pricing
        // call-by-call. Logs without model IDs cannot split a mixed-model turn.
        if turn.requests != Some(calls.len() as u64) || calls.is_empty() {
            return (None, None);
        }
        let mut sum = Tokens::default();
        for call in calls {
            sum += call.data.tokens;
        }
        if sum != turn.tokens {
            return (None, None);
        }
        let first = calls[0].account;
        let who = first.filter(|first| calls.iter().all(|call| call.account == Some(*first)));
        (
            who,
            Some(calls.iter().map(|call| call.data.tokens).collect()),
        )
    }

    pub fn for_turn(&self, file: &'a FileState, turn: &Turn, spaces: &Locations) -> Resolved {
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
                    account = unique(&metadata.accounts).or(account);
                    cwd = cwd.or_else(|| unique(&metadata.folders));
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
        let seen_account = spaces.account(&turn.agent, &turn.session_id, time);
        let account = if turn.agent == "grok" && requests.is_some() && account.is_some() {
            account
        } else {
            seen_account.or(account)
        };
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
