//! Fetch one account's usage and store the outcome in its settings.
//!
//! The dashboard, explicit refresh, and background sampler use the same
//! fetch and account state. A wrapped launch reads the stored state.
//!
//! The dashboard asks in rounds, one per refresh interval, and asks each
//! login once: a root login that an account also holds takes that account's
//! answer. Two dashboards open at once share the rounds, because a fetch is
//! claimed on disk before it is made.

use chrono::{DateTime, Duration, Utc};
use std::time::SystemTime;

use crate::harness::{Harness, Local};
use crate::http::FetchError;
use crate::manage;
use crate::model::Source;
use crate::store::{Account, AccountMeta, Identity, Registry, Settings};
use crate::usage::samples::{self, SampleSource};

/// Record the login from one observation. Missing membership fields cannot
/// complete a pair with values from an earlier login.
pub fn merge_identity(meta: &mut AccountMeta, observed: &Identity) {
    let id = &mut meta.identity;
    let conflict = |before: &Option<String>, now: &Option<String>| {
        before
            .as_deref()
            .zip(now.as_deref())
            .is_some_and(|(a, b)| a != b)
    };
    if conflict(&id.email, &observed.email)
        || conflict(&id.account_id, &observed.account_id)
        || conflict(&id.user_id, &observed.user_id)
        || conflict(&id.org_id, &observed.org_id)
    {
        meta.refresh.data = None;
        *id = observed.clone();
        return;
    }
    if observed.email.is_some() {
        id.email = observed.email.clone();
    }
    // An observation without any id (no login file, a keyring or API-key
    // login, a file caught mid-write) keeps what was stored. One with an id
    // replaces the whole pair, so a stale half cannot outlive its login.
    if has_id(observed) {
        id.account_id = observed.account_id.clone();
        id.user_id = observed.user_id.clone();
        id.org_id = observed.org_id.clone();
    }
    if observed.org.is_some() {
        id.org = observed.org.clone();
    }
    if observed.name.is_some() {
        id.name = observed.name.clone();
    }
}

/// Does an observation name any id of a login?
fn has_id(observed: &Identity) -> bool {
    observed.account_id.is_some() || observed.user_id.is_some() || observed.org_id.is_some()
}

/// Does a login read from disk now say who it is, as far as telling two
/// logins apart needs? A Claude or Codex login is told by its ids, so one
/// that names none (signed out, an API key, a keyring) holds no login cswap
/// can pair, whatever the settings remember of the last one. Grok and
/// Antigravity are told by fields an empty read keeps, as before.
pub fn names_itself(harness: Harness, observed: &Identity) -> bool {
    !matches!(harness, Harness::Claude | Harness::Codex) || has_id(observed)
}

/// Fold what a login says about itself into the stored account. Keep plan
/// and billing details entered by hand.
pub fn merge(meta: &mut AccountMeta, local: &Local) {
    merge_identity(meta, &local.identity);
    if local.plan.is_some() && (meta.plan_source == Source::Api || meta.plan.is_none()) {
        meta.plan = local.plan.clone();
        meta.plan_source = Source::Api;
    }
    if let Some(b) = &local.billing {
        if meta.billing.source == Source::Api || meta.billing.renews_on.is_none() {
            // A hint that names only the cycle must not wipe a known date.
            let date = b.renews_on.or(meta.billing.renews_on);
            meta.billing = b.clone();
            meta.billing.renews_on = date;
        }
    }
}

/// Apply what a login on disk says now to an account in memory only. The
/// agent's own login takes all of it, because it can change outside cswap.
/// A Claude or Codex account takes its identity, so accounts saved before
/// cswap kept both halves of a login compare by the login they hold now.
pub fn observe(acc: &mut Account, local: &Local) {
    if acc.is_native() {
        merge(&mut acc.meta, local);
    } else if matches!(acc.harness, Harness::Claude | Harness::Codex) {
        merge_identity(&mut acc.meta, &local.identity);
    }
}

/// [`observe`], to compare the agent's own login with the accounts as it is
/// now: a root login that does not [name itself](names_itself) drops the ids
/// its settings remember, in memory, so it pairs with no account and takes
/// no account's usage. An account cswap made keeps them: its login cannot
/// change outside cswap, and its last one still tells duplicates apart.
pub fn observe_now(acc: &mut Account, local: &Local) {
    observe(acc, local);
    if acc.is_native() && !names_itself(acc.harness, &local.identity) {
        let id = &mut acc.meta.identity;
        id.account_id = None;
        id.user_id = None;
        id.org_id = None;
    }
}

/// [`observe`] every account of one agent, reading each login from disk.
/// Nothing is saved.
pub fn observe_logins(reg: &mut Registry, harness: Harness) {
    for acc in reg.accounts.iter_mut().filter(|a| a.harness == harness) {
        let local = acc.harness.local(&acc.config_dir(), acc.is_native());
        observe(acc, &local);
    }
}

/// Update who the account is from disk alone. No network.
pub fn refresh_local(acc: &mut Account) -> anyhow::Result<()> {
    let local = acc.harness.local(&acc.config_dir(), acc.is_native());
    let logged_in = acc.harness.logged_in(&acc.config_dir());
    // Nothing on disk yet for a native login nobody has stored anything about:
    // do not create its settings file just to say so.
    if acc.is_native() && !logged_in && !acc.dir().exists() {
        return Ok(());
    }
    acc.update(|m| merge(m, &local))
}

fn update_fetch(acc: &mut Account, f: impl FnOnce(&mut AccountMeta)) -> anyhow::Result<()> {
    if acc.is_native() {
        acc.update(f)
    } else {
        // Only protect the disk mutation. A slow fetch must not block
        // account removal, and its result must not reach a reused ID.
        let observed = acc.clone();
        samples::with_account(&observed, || acc.update(f))
    }
}

/// Fetch usage for one account and record the outcome, success or not.
fn refresh_account(acc: &mut Account) -> Result<(), FetchError> {
    let native = acc.is_native();
    let dir = acc.config_dir();
    let result = acc.harness.fetch(&dir, native, acc.snapshot());
    let now = Utc::now();
    let stored = match &result {
        Ok(fetched) => update_fetch(acc, |m| {
            merge(m, &fetched.local);
            m.refresh.last_attempt = Some(now);
            m.refresh.last_success = Some(now);
            m.refresh.error = None;
            m.refresh.needs_user = false;
            m.refresh.retry_at = None;
            m.refresh.data = Some(fetched.snapshot.clone());
        }),
        Err(e) => {
            let local = acc.harness.local(&dir, native);
            update_fetch(acc, |m| {
                merge(m, &local);
                m.refresh.last_attempt = Some(now);
                m.refresh.error = Some(e.text.clone());
                m.refresh.needs_user = e.needs_user();
                // The vendors' own clients wait five minutes to an hour after
                // a rate limit. Half an hour sits inside that.
                m.refresh.retry_at =
                    (e.why == crate::http::Why::RateLimited).then(|| now + Duration::minutes(30));
            })
        }
    };
    acc.harness.harden(&dir);
    match (result, stored) {
        (Err(e), _) => Err(e),
        (Ok(_), Err(e)) => Err(FetchError::new(
            crate::http::Why::Shape,
            format!("fetched, but could not save: {e:#}"),
        )),
        (Ok(_), Ok(())) => Ok(()),
    }
}

fn cred_mtime(acc: &Account) -> Option<DateTime<Utc>> {
    let path = acc.config_dir().join(acc.harness.spec().cred_file);
    let t: SystemTime = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(t.into())
}

/// Should the dashboard fetch this account now?
///
/// Yes when the last attempt is older than the refresh interval. An account
/// whose last attempt needed the user (expired or rejected login) is asked
/// again only once its credentials file has changed, so a dead login is not
/// polled every ten minutes for ever.
pub fn due(acc: &Account, settings: &Settings, now: DateTime<Utc>) -> bool {
    eligible(acc, Schedule::Dashboard(settings), now, false)
}

/// May this account be fetched at all now, whatever its last fetch was? Not
/// without a login, not while a dead login waits for the user, and not while
/// a rate limit asks for quiet.
fn askable(acc: &Account, now: DateTime<Utc>) -> bool {
    if !crate::access::may_refresh_unasked(acc) || !acc.harness.logged_in(&acc.config_dir()) {
        return false;
    }
    let Some(last) = acc.meta.refresh.last_attempt else {
        return true;
    };
    if acc.meta.refresh.needs_user {
        return cred_mtime(acc).is_some_and(|m| m > last);
    }
    !acc.meta.refresh.retry_at.is_some_and(|t| t > now)
}

#[derive(Clone, Copy)]
pub enum Schedule<'a> {
    Dashboard(&'a Settings),
    Background(&'a Settings),
}

impl Schedule<'_> {
    fn wait(self, acc: &Account, now: DateTime<Utc>, joining: bool) -> Duration {
        match self {
            Self::Dashboard(settings) => {
                let seconds = if joining { 30 } else { 60 };
                Duration::seconds(settings.refresh_minutes as i64 * seconds)
            }
            Self::Background(settings) => {
                crate::usage::sampler::account_interval(settings, acc, now)
            }
        }
    }
}

fn eligible(acc: &Account, schedule: Schedule<'_>, now: DateTime<Utc>, joining: bool) -> bool {
    askable(acc, now)
        && acc
            .meta
            .refresh
            .last_attempt
            .is_none_or(|last| now - last >= schedule.wait(acc, now, joining))
}

/// The account whose answer a root login takes instead of asking itself: an
/// account that holds the same login, signed in and working. One login has
/// one usage, so asking twice only doubles the requests against it.
pub fn carrier<'a>(all: &'a [Account], root: &Account) -> Option<&'a Account> {
    carrier_if(all, root, Account::signed_in)
}

/// Allow callers with an existing login snapshot to avoid reopening each login.
pub(crate) fn carrier_if<'a>(
    all: &'a [Account],
    root: &Account,
    signed_in: impl Fn(&Account) -> bool,
) -> Option<&'a Account> {
    if !root.is_native() {
        return None;
    }
    all.iter().find(|o| {
        !o.is_native()
            && o.harness == root.harness
            && same_usage(root, o)
            && !o.meta.refresh.needs_user
            && crate::access::may_refresh_unasked(o)
            && signed_in(o)
    })
}

pub(crate) fn same_usage(a: &Account, b: &Account) -> bool {
    manage::same_login(a, b)
        && (matches!(a.harness, Harness::Claude | Harness::Codex)
            || match (&a.meta.identity.org, &b.meta.identity.org) {
                (Some(x), Some(y)) => x == y,
                _ => true,
            })
}

/// Choose this round's accounts. The dashboard groups nearby fetches once
/// one account is due. The sampler waits the full interval for each account.
/// `skip` leaves out accounts already being fetched locally.
pub fn round(
    all: &[Account],
    schedule: Schedule<'_>,
    now: DateTime<Utc>,
    skip: impl Fn(&Account) -> bool,
) -> Vec<String> {
    let mine = |a: &&Account| !skip(a) && carrier(all, a).is_none();
    let accounts = all.iter().filter(mine);
    if matches!(schedule, Schedule::Dashboard(settings) if !accounts.clone().any(|a| due(a, settings, now)))
    {
        return Vec::new();
    }
    accounts
        .filter(|a| eligible(a, schedule, now, true))
        .map(Account::key)
        .collect()
}

/// Claim a scheduled fetch under the account's lock using the current state.
fn claim(acc: &mut Account, schedule: Schedule<'_>, now: DateTime<Utc>) -> anyhow::Result<bool> {
    let mut current = acc.clone();
    let mut mine = false;
    update_fetch(acc, |m| {
        current.meta = m.clone();
        if eligible(&current, schedule, now, true) {
            m.refresh.last_attempt = Some(now);
            mine = true;
        }
    })?;
    Ok(mine)
}

/// Fetch the account and apply the result to any equivalent root login.
pub fn fetch(
    key: &str,
    schedule: Option<Schedule<'_>>,
    source: SampleSource,
) -> Result<bool, String> {
    let mut reg = Registry::load().map_err(|e| format!("{e:#}"))?;
    let days = Settings::load().map_err(|e| format!("{e:#}"))?.history_days;
    let acc = reg
        .get_mut(key)
        .ok_or_else(|| "the account is gone".to_string())?;
    if let Some(schedule) = schedule {
        if !claim(acc, schedule, Utc::now()).map_err(|e| format!("{e:#}"))? {
            return Ok(false);
        }
    }

    let fetched = refresh_account(acc).map_err(|e| e.text);
    let done = acc.clone();
    let snap = done.snapshot().filter(|_| fetched.is_ok());
    let mut saved = snap.map_or(Ok(()), |s| samples::record(&done, s, source, days));
    // A dead login says nothing about the root login's own.
    if !done.is_native() && !done.meta.refresh.needs_user {
        for root in reg
            .accounts
            .iter_mut()
            .filter(|r| r.is_native() && r.harness == done.harness)
        {
            // A root login that is signed out, or signed in without ids (an
            // API key), holds no login to share now, whatever its settings
            // remember of the last one.
            let local = root.harness.local(&root.config_dir(), true);
            if !root.harness.logged_in(&root.config_dir())
                || !names_itself(root.harness, &local.identity)
            {
                continue;
            }
            merge(&mut root.meta, &local);
            if !same_usage(root, &done) {
                continue;
            }
            let refresh = done.meta.refresh.clone();
            let mirrored = root
                .update(|m| {
                    merge(m, &local);
                    m.refresh = refresh;
                })
                .and_then(|()| snap.map_or(Ok(()), |s| samples::record(root, s, source, days)));
            saved = saved.and(mirrored);
        }
    }
    fetched?;
    saved.map_err(|e| format!("fetched, but could not save usage history: {e:#}"))?;
    Ok(true)
}

/// Fetch several accounts at once. `done` gets each one's result as it comes
/// in, so a slow vendor holds up no other account's.
pub fn fetch_each(
    keys: &[String],
    schedule: Option<Schedule<'_>>,
    source: SampleSource,
    mut done: impl FnMut(&str, Result<bool, String>),
) {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        for key in keys {
            let tx = tx.clone();
            scope.spawn(move || {
                let result = std::panic::catch_unwind(|| fetch(key, schedule, source))
                    .unwrap_or_else(|_| Err("the fetch crashed".into()));
                let _ = tx.send((key, result));
            });
        }
        drop(tx);
        for (key, result) in rx {
            done(key, result);
        }
    });
}

/// [`fetch_each`], waiting for all of them. The results are in the order of
/// `keys`.
pub fn fetch_many(
    keys: &[String],
    schedule: Option<Schedule<'_>>,
    source: SampleSource,
) -> Vec<(String, Result<bool, String>)> {
    let mut results = Vec::with_capacity(keys.len());
    fetch_each(keys, schedule, source, |key, result| {
        results.push((key.to_string(), result));
    });
    results.sort_by_key(|(key, _)| keys.iter().position(|k| k == key));
    results
}

/// When the dashboard will next fetch this account, for the header countdown.
pub fn next_due(acc: &Account, settings: &Settings) -> Option<DateTime<Utc>> {
    if acc.meta.refresh.needs_user
        || !crate::access::may_refresh_unasked(acc)
        || !acc.harness.logged_in(&acc.config_dir())
    {
        return None;
    }
    let last = acc.meta.refresh.last_attempt?;
    let next = last + Duration::minutes(settings.refresh_minutes as i64);
    Some(acc.meta.refresh.retry_at.map_or(next, |t| t.max(next)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Harness;
    use crate::store::{AccountMeta, Billing, Identity};
    use crate::testutil::Sandbox;

    fn acc(id: u32) -> Account {
        Account {
            harness: Harness::Claude,
            meta: AccountMeta {
                harness: "claude".into(),
                id,
                ..AccountMeta::default()
            },
        }
    }

    #[test]
    fn a_different_login_drops_the_usage_of_the_one_before() {
        let who = |email: &str| Local {
            identity: Identity {
                email: Some(email.into()),
                ..Identity::default()
            },
            ..Local::default()
        };
        let mut meta = AccountMeta::default();
        merge(&mut meta, &who("a@example.com"));
        meta.refresh.data = Some(crate::testutil::week(10.0, 20.0, 48));
        // The same login again keeps it.
        merge(&mut meta, &who("a@example.com"));
        assert!(meta.refresh.data.is_some());
        merge(&mut meta, &who("b@example.com"));
        assert!(meta.refresh.data.is_none());
        assert_eq!(meta.identity.email.as_deref(), Some("b@example.com"));
    }

    #[test]
    fn local_refresh_saves_claude_organization_and_replaces_it_on_relogin() {
        let sb = Sandbox::new();
        sb.native(Harness::Claude);
        let mut account = manage::create(Harness::Claude, "work").unwrap();
        sb.login(&account);
        account
            .update(|m| m.identity.account_id = Some("person".into()))
            .unwrap();
        let file = account.config_dir().join(".claude.json");
        let profile = |org: &str| {
            serde_json::json!({"oauthAccount": {
                "accountUuid":"person", "emailAddress":"me@example.com", "organizationUuid":org
            }})
        };
        crate::fsx::write_json(&file, &profile("org-a")).unwrap();
        refresh_local(&mut account).unwrap();
        let stored = Registry::load().unwrap();
        assert_eq!(
            stored
                .get("claude-1")
                .unwrap()
                .meta
                .identity
                .org_id
                .as_deref(),
            Some("org-a")
        );

        account
            .update(|m| m.refresh.data = Some(crate::testutil::week(10.0, 20.0, 48)))
            .unwrap();
        crate::fsx::write_json(&file, &profile("org-b")).unwrap();
        refresh_local(&mut account).unwrap();
        assert!(account.snapshot().is_none());
        assert_eq!(account.meta.identity.account_id.as_deref(), Some("person"));
        assert_eq!(account.meta.identity.org_id.as_deref(), Some("org-b"));

        crate::fsx::write_json(
            &file,
            &serde_json::json!({"oauthAccount": {"accountUuid":"person"}}),
        )
        .unwrap();
        refresh_local(&mut account).unwrap();
        assert_eq!(account.meta.identity.account_id.as_deref(), Some("person"));
        assert!(account.meta.identity.org_id.is_none());
    }

    #[test]
    fn codex_usage_requires_the_same_person_and_workspace() {
        let mut root = acc(0);
        root.harness = Harness::Codex;
        root.meta.identity = Identity {
            email: Some("me@example.com".into()),
            account_id: Some("space-a".into()),
            user_id: Some("person-a".into()),
            ..Identity::default()
        };
        let mut other = root.clone();
        assert!(same_usage(&root, &other));
        other.meta.identity.user_id = Some("person-b".into());
        assert!(!same_usage(&root, &other));
        other.meta.identity.user_id = None;
        assert!(!same_usage(&root, &other));
        other
            .meta
            .identity
            .user_id
            .clone_from(&root.meta.identity.user_id);
        other.meta.identity.account_id = Some("space-b".into());
        assert!(!same_usage(&root, &other));
    }

    fn codex_login_of(person: &str) -> Identity {
        Identity {
            email: Some("me@example.com".into()),
            account_id: Some("space-a".into()),
            user_id: Some(person.into()),
            ..Identity::default()
        }
    }

    #[test]
    fn an_empty_observation_keeps_the_stored_login() {
        for stored in [
            codex_login_of("person-a"),
            Identity {
                account_id: Some("person".into()),
                org_id: Some("org-a".into()),
                ..Identity::default()
            },
        ] {
            let mut meta = AccountMeta {
                identity: stored.clone(),
                ..AccountMeta::default()
            };
            meta.refresh.data = Some(crate::testutil::week(10.0, 20.0, 48));
            // No login file, a keyring login, or one caught mid-write.
            merge(&mut meta, &Local::default());
            assert_eq!(meta.identity, stored);
            assert!(meta.refresh.data.is_some());
        }
        // A login that names its workspace but not its person clears the
        // person, so a stale half cannot pair with the new workspace.
        let mut meta = AccountMeta {
            identity: codex_login_of("person-a"),
            ..AccountMeta::default()
        };
        let partial = Identity {
            account_id: Some("space-a".into()),
            ..Identity::default()
        };
        merge_identity(&mut meta, &partial);
        assert!(meta.identity.user_id.is_none());
        assert_eq!(meta.identity.email.as_deref(), Some("me@example.com"));
    }

    #[test]
    fn a_signed_out_account_keeps_its_login_and_is_still_a_duplicate() {
        let sb = Sandbox::new();
        sb.native(Harness::Codex);
        let mut work = manage::create(Harness::Codex, "work").unwrap();
        let home = manage::create(Harness::Codex, "home").unwrap();
        for acc in [&work, &home] {
            acc.clone()
                .update(|m| m.identity = codex_login_of("person-a"))
                .unwrap();
        }
        crate::testutil::codex_login(&home.config_dir(), "space-a", "person-a", "me@example.com");
        // `work` has no login file now: refreshing it from disk keeps what
        // was saved, and the two accounts are still seen as one login.
        refresh_local(&mut work).unwrap();
        let mut reg = Registry::load().unwrap();
        assert_eq!(
            reg.get("codex-1").unwrap().meta.identity,
            codex_login_of("person-a")
        );
        crate::view::facts(&mut reg);
        let home = reg.get("codex-2").unwrap();
        assert_eq!(
            manage::duplicate_of(&reg, home)
                .map(Account::key)
                .as_deref(),
            Some("codex-1")
        );
    }

    #[test]
    fn a_signed_out_root_login_does_not_take_another_accounts_usage() {
        let sb = Sandbox::new();
        let native = sb.native(Harness::Codex);
        let work = manage::create(Harness::Codex, "work").unwrap();
        crate::testutil::codex_login(&work.config_dir(), "space-a", "person-a", "me@example.com");
        let mut reg = Registry::load().unwrap();
        for acc in &mut reg.accounts {
            acc.update(|m| m.identity = codex_login_of("person-a"))
                .unwrap();
        }
        let root_error = || {
            Registry::load()
                .unwrap()
                .get("codex-0")
                .unwrap()
                .meta
                .refresh
                .error
                .clone()
        };
        // The root login is signed out: its settings remember the same
        // login, but it holds none now.
        assert!(fetch("codex-1", None, SampleSource::Refresh).is_err());
        let work = Registry::load().unwrap().get("codex-1").unwrap().clone();
        assert!(!work.meta.refresh.needs_user, "the fetch failed offline");
        assert!(work.meta.refresh.error.is_some());
        assert_eq!(root_error(), None);
        // Signed in with an API key, it holds no ChatGPT login: the IDs its
        // settings remember from the last one do not pair it with `work`.
        std::fs::write(native.join("auth.json"), r#"{"OPENAI_API_KEY":"sk-fake"}"#).unwrap();
        assert!(crate::harness::Harness::Codex.logged_in(&native));
        assert!(fetch("codex-1", None, SampleSource::Refresh).is_err());
        assert_eq!(root_error(), None);
        let stored = Registry::load().unwrap();
        assert_eq!(
            stored.get("codex-0").unwrap().meta.identity,
            codex_login_of("person-a"),
            "the IDs stay saved for when the login comes back"
        );
        let mut now = stored;
        crate::view::facts(&mut now);
        let root = now.get("codex-0").unwrap();
        assert!(carrier(&now.accounts, root).is_none());
        assert!(manage::duplicate_of(&now, root).is_none());
        // Signed in to the same login, it takes the answer.
        crate::testutil::codex_login(&native, "space-a", "person-a", "me@example.com");
        assert!(fetch("codex-1", None, SampleSource::Refresh).is_err());
        assert_eq!(root_error(), work.meta.refresh.error);
        let mut now = Registry::load().unwrap();
        crate::view::facts(&mut now);
        let root = now.get("codex-0").unwrap();
        assert_eq!(
            carrier(&now.accounts, root).map(Account::key).as_deref(),
            Some("codex-1")
        );
    }

    #[test]
    fn hand_entered_plan_and_billing_survive_a_merge() {
        let mut meta = AccountMeta {
            plan: Some("My plan".into()),
            plan_source: Source::Manual,
            ..AccountMeta::default()
        };
        meta.billing = Billing {
            renews_on: chrono::NaiveDate::from_ymd_opt(2026, 12, 1),
            source: Source::Manual,
            ..Billing::default()
        };
        let local = Local {
            identity: Identity {
                email: Some("a@b.c".into()),
                ..Identity::default()
            },
            plan: Some("Max 20x".into()),
            billing: Some(Billing {
                renews_on: chrono::NaiveDate::from_ymd_opt(2027, 1, 1),
                source: Source::Api,
                ..Billing::default()
            }),
            ..Local::default()
        };
        merge(&mut meta, &local);
        assert_eq!(meta.identity.email.as_deref(), Some("a@b.c"));
        assert_eq!(meta.plan.as_deref(), Some("My plan"));
        assert_eq!(meta.billing.renews_on.unwrap().to_string(), "2026-12-01");
    }

    #[test]
    fn an_account_is_due_when_never_fetched_or_stale_but_not_when_logged_out() {
        let sb = Sandbox::new();
        let mut a = acc(1);
        let s = Settings::default();
        let now = Utc::now();
        assert!(!due(&a, &s, now), "no login, nothing to fetch");
        sb.login(&a);
        assert!(due(&a, &s, now));
        a.meta.refresh.last_attempt = Some(now - Duration::minutes(3));
        assert!(!due(&a, &s, now));
        a.meta.refresh.last_attempt = Some(now - Duration::minutes(11));
        assert!(due(&a, &s, now));
    }

    #[test]
    fn a_login_that_needs_the_user_waits_for_new_credentials() {
        let sb = Sandbox::new();
        let mut a = acc(1);
        sb.login(&a);
        let s = Settings::default();
        a.meta.refresh.needs_user = true;
        // Attempted after the credentials were written: stay quiet.
        a.meta.refresh.last_attempt = Some(Utc::now() + Duration::seconds(5));
        assert!(!due(&a, &s, Utc::now() + Duration::hours(5)));
        // Credentials newer than the attempt: ask again.
        a.meta.refresh.last_attempt = Some(Utc::now() - Duration::hours(1));
        assert!(due(&a, &s, Utc::now()));
    }

    fn fetched(id: u32, minutes_ago: i64, now: DateTime<Utc>) -> Account {
        let mut a = acc(id);
        a.meta.refresh.last_attempt = Some(now - Duration::minutes(minutes_ago));
        a
    }

    #[test]
    fn a_round_waits_for_one_due_account_then_takes_the_ones_past_half_their_wait() {
        let sb = Sandbox::new();
        let s = Settings::default();
        assert_eq!(s.refresh_minutes, 10);
        let now = Utc::now();
        // Fetched 9, 6 and 2 minutes ago: nobody is due, so nothing is asked.
        let mut all = vec![fetched(1, 9, now), fetched(2, 6, now), fetched(3, 2, now)];
        for a in &all {
            sb.login(a);
        }
        assert!(round(&all, Schedule::Dashboard(&s), now, |_| false).is_empty());
        // The first comes due. The second is past half its wait and joins, so
        // the two are in step from now on. The third was asked too recently.
        all[0].meta.refresh.last_attempt = Some(now - Duration::minutes(10));
        assert_eq!(
            round(&all, Schedule::Dashboard(&s), now, |_| false),
            ["claude-1", "claude-2"]
        );
        // One that is being fetched already is left out.
        assert_eq!(
            round(&all, Schedule::Dashboard(&s), now, |a| a.meta.id == 1),
            [] as [&str; 0]
        );
        // A rate limit keeps an account out of the round it would have joined.
        all[1].meta.refresh.retry_at = Some(now + Duration::minutes(20));
        assert_eq!(
            round(&all, Schedule::Dashboard(&s), now, |_| false),
            ["claude-1"]
        );
    }

    #[test]
    fn a_root_login_takes_the_answer_of_the_account_with_the_same_login() {
        let sb = Sandbox::new();
        let s = Settings::default();
        let now = Utc::now();
        let who = |org: &str| Identity {
            email: Some("me@example.com".into()),
            account_id: Some("person".into()),
            org_id: Some(org.into()),
            ..Identity::default()
        };
        let mut root = acc(0);
        root.meta.identity = who("org-a");
        let mut same = acc(1);
        same.meta.identity = who("org-a");
        let mut other = acc(2);
        other.meta.identity = who("org-b");
        for a in [&root, &same, &other] {
            sb.login(a);
        }
        let mut all = vec![root, same, other];
        // Never fetched: all are due, and the root login is asked through
        // the account that holds its login.
        assert_eq!(
            round(&all, Schedule::Dashboard(&s), now, |_| false),
            ["claude-1", "claude-2"]
        );
        assert_eq!(
            carrier(&all, &all[0]).map(Account::key).as_deref(),
            Some("claude-1")
        );
        assert!(carrier(&all, &all[2]).is_none());
        // That account's login died: the root login asks for itself again.
        all[1].meta.refresh.needs_user = true;
        all[1].meta.refresh.last_attempt = Some(now + Duration::seconds(5));
        assert_eq!(
            round(&all, Schedule::Dashboard(&s), now, |_| false),
            ["claude-0", "claude-2"]
        );
    }

    #[test]
    fn a_fetch_another_dashboard_just_made_is_not_made_again() {
        let sb = Sandbox::new();
        sb.demo();
        let s = Settings::default();
        let now = Utc::now();
        let mut reg = Registry::load().unwrap();
        let acc = reg.accounts.iter_mut().find(|a| !a.is_native()).unwrap();
        acc.update(|m| m.refresh.last_attempt = Some(now - Duration::minutes(30)))
            .unwrap();
        assert!(
            claim(acc, Schedule::Dashboard(&s), now).unwrap(),
            "stale: this process takes it"
        );
        assert!(
            !claim(acc, Schedule::Dashboard(&s), now).unwrap(),
            "taken a moment ago"
        );
        assert!(claim(acc, Schedule::Dashboard(&s), now + Duration::minutes(6)).unwrap());
    }

    #[test]
    fn a_disabled_account_is_left_out_of_every_round_but_a_hidden_one_is_not() {
        let sb = Sandbox::new();
        let mut off = crate::manage::create(Harness::Claude, "off").unwrap();
        let mut hidden = crate::manage::create(Harness::Claude, "hidden").unwrap();
        sb.login(&off);
        sb.login(&hidden);
        crate::manage::set_enabled(&mut off, false).unwrap();
        crate::manage::set_shown(&mut hidden, &crate::access::Tab::ALL, false).unwrap();
        let settings = Settings::default();
        let now = Utc::now();
        let all = [off.clone(), hidden.clone()];
        for schedule in [
            Schedule::Dashboard(&settings),
            Schedule::Background(&settings),
        ] {
            assert_eq!(round(&all, schedule, now, |_| false), [hidden.key()]);
        }
        let mut stale = off.clone();
        stale.meta.refresh.last_attempt = Some(now - Duration::hours(3));
        assert!(!due(&stale, &settings, now));
        assert!(next_due(&stale, &settings).is_none());
        stale.meta.enabled = true;
        assert!(due(&stale, &settings, now));
    }
}
