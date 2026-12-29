use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use chrono::{DateTime, Utc};

use crate::harness::Harness;
use crate::store::{Account, Registry};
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
    codex: CodexLogins<'a>,
    /// Each Codex conversation's log, by its ID.
    codex_files: BTreeMap<&'a str, &'a FileState>,
    agy: BTreeMap<&'a str, BTreeSet<&'a str>>,
    grok: BTreeMap<&'a str, Vec<Call<'a>>>,
    grok_ends: BTreeMap<String, BTreeMap<DateTime<Utc>, BTreeSet<String>>>,
}

/// Where the ledger places each Codex account. A rollout names its
/// workspace, and every member of a shared workspace names the same one.
#[derive(Default)]
pub(super) struct CodexLogins<'a> {
    /// The accounts in each workspace. A root login that is a second alias
    /// of a saved profile is left out, so the profile takes its rollouts.
    pub workspaces: BTreeMap<&'a str, BTreeSet<String>>,
    /// Accounts whose workspace is not known. Such an account may be in any
    /// workspace, so its own rollouts are never moved to another account.
    pub unknown: BTreeSet<String>,
}

impl CodexLogins<'_> {
    /// May an account whose workspace is not known have made the rollout in
    /// `file`: is the file seen through such an account? Codex's `sessions`
    /// folder is usually one folder linked into every account, so a rollout
    /// is seen through all of them. Then a workspace with one known member
    /// cannot name the creator, because an unknown account may be in it too.
    fn may_be_unknown(&self, file: &FileState, account: Option<&str>) -> bool {
        account
            .into_iter()
            .chain(file.source.accounts())
            .any(|a| self.unknown.contains(a))
    }
}

fn known(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|s| !s.is_empty())
}

/// Is the root login `root` a second alias of the saved profile `saved`: the
/// same person in the same workspace? Settings saved before cswap kept the
/// person fall back to the email, which one person holds in a workspace.
fn alias_of(root: &Account, saved: &Account) -> bool {
    let (r, s) = (&root.meta.identity, &saved.meta.identity);
    if known(&r.account_id).is_none() || known(&r.account_id) != known(&s.account_id) {
        return false;
    }
    match (known(&r.user_id), known(&s.user_id)) {
        (Some(a), Some(b)) => a == b,
        _ => known(&r.email).is_some() && known(&r.email) == known(&s.email),
    }
}

/// Place the Codex accounts of `registry`, which must hold each login as it
/// is now (the ledger reads it through `current`).
pub(super) fn codex_logins(registry: &Registry) -> CodexLogins<'_> {
    let mut logins = CodexLogins::default();
    let saved: Vec<&Account> = registry
        .of(Harness::Codex)
        .filter(|a| !a.is_native())
        .collect();
    for account in registry.of(Harness::Codex) {
        if account.is_native() && saved.iter().any(|s| alias_of(account, s)) {
            continue;
        }
        match known(&account.meta.identity.account_id) {
            Some(id) => {
                logins
                    .workspaces
                    .entry(id)
                    .or_default()
                    .insert(account.key());
            }
            None => {
                logins.unknown.insert(account.key());
            }
        }
    }
    logins
}

impl<'a> Evidence<'a> {
    pub fn collect(registry: &'a Registry, files: &'a [FileState]) -> Result<Self> {
        let mut evidence = Self {
            codex: codex_logins(registry),
            codex_files: files
                .iter()
                .filter(|file| file.kind == Kind::Codex)
                .map(|file| (file.parsed.codex_session(), file))
                .collect(),
            agy: BTreeMap::new(),
            grok: BTreeMap::new(),
            grok_ends: BTreeMap::new(),
        };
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

    /// The conversations that led to a Codex subagent, the nearest first.
    fn parents(&self, file: &'a FileState) -> impl Iterator<Item = &'a FileState> + '_ {
        std::iter::successors(Some(file), |file| {
            self.codex_files.get(file.parsed.codex_parent()?).copied()
        })
        .skip(1)
        .take(32)
    }

    /// The account that paid for a Codex request, by the best evidence there
    /// is: the end of its week, which the log keeps with the request; for a
    /// subagent, which runs inside its parent's Codex, the parent's account at
    /// that time; then who made the conversation and where herdr saw it.
    fn codex_account<'b>(
        &'b self,
        file: &'a FileState,
        turn: &Turn,
        folder: Option<&'b str>,
        history: &'b sightings::History<'_>,
    ) -> Option<&'b str> {
        let fit = |file: &FileState| {
            let end = file.parsed.codex_week_end(turn.time);
            end.map_or_else(BTreeSet::new, |end| history.weeks.fit(end))
        };
        // Two accounts whose weeks end together both fit. The nearer one is
        // only a guess, so other evidence must name one of the two.
        let fits = fit(file);
        if let Some(account) = unique(&fits) {
            return Some(account);
        }
        let seen = |session: &str| history.account("codex", session, turn.time.timestamp());
        let parent = || {
            self.parents(file).find_map(|parent| {
                unique(&fit(parent)).or_else(|| seen(parent.parsed.codex_session()))
            })
        };
        let creator = || {
            if self.codex.may_be_unknown(file, folder) {
                return None;
            }
            file.parsed
                .codex_account()
                .and_then(|id| self.codex.workspaces.get(id))
                .filter(|matches| matches.len() == 1)
                .and_then(BTreeSet::first)
                .map(String::as_str)
        };
        [parent(), creator(), folder, seen(&turn.session_id)]
            .into_iter()
            .flatten()
            .find(|account| fits.is_empty() || fits.contains(account))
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
            "codex" => account = self.codex_account(file, turn, account, history),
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
        // Codex has its own order (codex_account).
        let account = match file.kind {
            Kind::Codex => account,
            _ => account.or_else(|| history.account(&turn.agent, &turn.session_id, time)),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{harness::Harness, store::AccountMeta, testutil::Sandbox};

    fn codex(id: u32, workspace: &str, person: &str) -> Account {
        let mut meta = AccountMeta {
            id,
            ..AccountMeta::default()
        };
        meta.identity.account_id = Some(workspace.into());
        meta.identity.user_id = Some(person.into());
        Account {
            harness: Harness::Codex,
            meta,
        }
    }

    #[test]
    fn a_root_alias_does_not_make_an_account_scoped_rollout_unknown() {
        let mut registry = Registry::from_accounts(vec![
            codex(0, "business", "me"),
            codex(1, "business", "me"),
            codex(2, "personal", "me"),
        ]);
        let evidence = Evidence::collect(&registry, &[]).unwrap();
        assert_eq!(
            unique(
                &evidence.codex.workspaces["business"]
                    .iter()
                    .map(String::as_str)
                    .collect()
            ),
            Some("codex-1")
        );
        assert_eq!(
            evidence.codex.workspaces["personal"],
            BTreeSet::from(["codex-2".to_string()])
        );

        registry.accounts.push(codex(3, "business", "coworker"));
        let evidence = Evidence::collect(&registry, &[]).unwrap();
        assert_eq!(evidence.codex.workspaces["business"].len(), 2);
    }

    #[test]
    fn a_shared_workspace_does_not_make_the_root_someone_elses_alias() {
        let mut registry = Registry::from_accounts(vec![
            codex(0, "business", "me"),
            codex(1, "business", "coworker"),
        ]);
        let candidates = BTreeSet::from(["codex-0".to_owned(), "codex-1".to_owned()]);
        assert_eq!(codex_logins(&registry).workspaces["business"], candidates);
        registry.accounts[0].meta.identity.user_id = None;
        assert_eq!(codex_logins(&registry).workspaces["business"], candidates);
    }

    #[test]
    fn a_saved_profile_without_the_person_still_takes_its_root_alias() {
        let mut root = codex(0, "business", "me");
        root.meta.identity.email = Some("me@example.com".into());
        // Saved before cswap kept the person.
        let mut alias = codex(1, "business", "");
        alias.meta.identity.user_id = None;
        alias.meta.identity.email = Some("me@example.com".into());
        let mut coworker = codex(2, "business", "");
        coworker.meta.identity.user_id = None;
        coworker.meta.identity.email = Some("coworker@example.com".into());
        let registry = Registry::from_accounts(vec![root.clone(), alias, coworker]);
        let logins = codex_logins(&registry);
        assert_eq!(
            logins.workspaces["business"],
            BTreeSet::from(["codex-1".to_owned(), "codex-2".to_owned()])
        );
        // Both people known and different: no alias, whatever the email says.
        let mut other = codex(1, "business", "coworker");
        other.meta.identity.email = Some("me@example.com".into());
        let registry = Registry::from_accounts(vec![root, other]);
        assert_eq!(codex_logins(&registry).workspaces["business"].len(), 2);
    }

    /// A Codex conversation the given folder holds, made in `workspace`.
    fn rollout(config_dir: &std::path::Path, name: &str, workspace: &str) {
        let dir = config_dir.join("sessions/2026/12/13");
        std::fs::create_dir_all(&dir).unwrap();
        let today = chrono::Utc::now().date_naive();
        let lines = [
            serde_json::json!({"type":"session_meta","payload":{
                "id":name, "cwd":"/work", "account_scoped":true, "creator_account_id":workspace
            }}),
            serde_json::json!({"type":"turn_context","payload":{"model":"gpt-6.2-sol"}}),
            serde_json::json!({"type":"event_msg","timestamp":format!("{today}T00:00:01Z"),"payload":{
                "type":"token_count","info":{
                    "total_token_usage":{"input_tokens":100,"output_tokens":50,"cached_input_tokens":0},
                    "last_token_usage":{"input_tokens":100,"output_tokens":50,"cached_input_tokens":0}
                }
            }}),
        ];
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(dir.join(format!("rollout-{name}.jsonl")), text).unwrap();
    }

    /// The account the ledger credits each Codex conversation to.
    fn credited(sb: &Sandbox) -> Vec<String> {
        let registry = Registry::load().unwrap();
        let mut cycles = super::super::CycleTotals::new(chrono::Utc::now());
        let (entries, _) =
            super::super::entries(&sb.root().join("ledger"), &registry, &mut cycles).unwrap();
        entries
            .into_iter()
            .filter(|e| e.agent == "codex")
            .map(|e| e.account)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    fn save(account: &Account, f: impl FnOnce(&mut crate::store::Identity)) {
        account.clone().update(|m| f(&mut m.identity)).unwrap();
    }

    #[test]
    fn the_ledger_places_each_codex_login_as_it_is_signed_in_now() {
        // The root login is me in a shared workspace and has no settings
        // yet. A coworker's profile is in the same workspace. My rollout
        // stays mine, read from the root's own folder.
        let sb = Sandbox::new();
        let native = sb.native(Harness::Codex);
        crate::testutil::codex_login(&native, "business", "me", "me@example.com");
        let coworker = crate::manage::create(Harness::Codex, "coworker").unwrap();
        crate::testutil::codex_login(
            &coworker.config_dir(),
            "business",
            "coworker",
            "coworker@example.com",
        );
        save(&coworker, |id| {
            id.account_id = Some("business".into());
            id.user_id = Some("coworker".into());
        });
        rollout(&native, "mine", "business");
        assert_eq!(credited(&sb), ["codex-0"]);
        // The root's settings remember an older login in another workspace.
        // The login on disk now decides, as it does for the account list.
        let root = Registry::load().unwrap().get("codex-0").unwrap().clone();
        save(&root, |id| {
            id.account_id = Some("personal".into());
            id.user_id = Some("me".into());
        });
        std::fs::remove_dir_all(sb.root().join("ledger")).unwrap();
        assert_eq!(credited(&sb), ["codex-0"]);
    }

    #[test]
    fn a_legacy_profile_of_the_root_login_still_takes_its_rollouts() {
        // The profile was saved before cswap kept the person, and is signed
        // out, so nothing on disk fills it in. Its email in the workspace
        // still makes the root login its alias.
        let sb = Sandbox::new();
        let native = sb.native(Harness::Codex);
        crate::testutil::codex_login(&native, "business", "me", "me@example.com");
        let profile = crate::manage::create(Harness::Codex, "work").unwrap();
        save(&profile, |id| {
            id.account_id = Some("business".into());
            id.email = Some("me@example.com".into());
        });
        rollout(&native, "mine", "business");
        assert_eq!(credited(&sb), ["codex-1"]);
    }

    #[test]
    fn a_login_nobody_can_place_keeps_its_own_rollouts() {
        // The root login is signed out and cswap never saw it. A coworker's
        // profile is the only one known in the workspace, but the rollout in
        // the root's own folder may be the root's.
        let sb = Sandbox::new();
        let native = sb.native(Harness::Codex);
        let coworker = crate::manage::create(Harness::Codex, "coworker").unwrap();
        save(&coworker, |id| {
            id.account_id = Some("business".into());
            id.user_id = Some("coworker".into());
        });
        rollout(&native, "mine", "business");
        rollout(&coworker.config_dir(), "theirs", "business");
        assert_eq!(credited(&sb), ["codex-0", "codex-1"]);
    }

    #[test]
    fn a_shared_sessions_folder_seen_by_a_login_nobody_can_place_names_nobody() {
        // As a real install has it: the coworker's `sessions` is the root's,
        // linked, so every rollout is seen through both accounts. The root
        // is signed out and cswap never saw it, so it may be in the
        // coworker's workspace: the one known member does not take it.
        let sb = Sandbox::new();
        let native = sb.native(Harness::Codex);
        let coworker = crate::manage::create(Harness::Codex, "coworker").unwrap();
        save(&coworker, |id| {
            id.account_id = Some("business".into());
            id.user_id = Some("coworker".into());
        });
        rollout(&native, "mine", "business");
        let linked = coworker.config_dir().join("sessions");
        let _ = std::fs::remove_dir_all(&linked);
        std::os::unix::fs::symlink(native.join("sessions"), &linked).unwrap();
        assert_eq!(credited(&sb), ["codex (account unknown)"]);
        // Once the root's workspace is known to be another, the coworker is
        // the one member of `business`, and takes it.
        crate::testutil::codex_login(&native, "personal", "me", "me@example.com");
        std::fs::remove_dir_all(sb.root().join("ledger")).unwrap();
        assert_eq!(credited(&sb), ["codex-1"]);
    }
}

pub(super) mod claude;
pub(super) mod sightings;
pub(super) mod weeks;
