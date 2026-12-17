//! `cswap models`: which models each agent can run, and the newest of each
//! family, read live from the agent itself.
//!
//! - Codex: `codex debug models`, its live catalog as JSON. Codex prints its
//!   bundled list when it cannot fetch, so the run only counts when the
//!   `fetched_at` Codex writes beside its catalog on every fetch is recent.
//! - Antigravity: `agy models`. agy refuses when signed out.
//! - Grok Build: `grok models`. Signed out it prints a built-in list after
//!   "You are not authenticated.", which counts as a failure.
//! - Claude Code has no command that lists models. Its aliases (`opus`,
//!   `fable`, `sonnet`, `haiku`) always mean the newest model of the family,
//!   and Claude Code resolves them itself, so the aliases are the answer.
//!
//! Each agent runs on the account a plain `cswap <agent>` would start on, with
//! no terminal and a time limit, and nothing about the accounts changes. The
//! agents are read at the same time, one thread each. Lists that worked are
//! kept (see `cache`); `--refresh` reads again. A list that cannot be read is
//! an error for that agent: an old list is never shown in its place.
//!
//! The output is JSON for a program or an agent, text for a person: see
//! `wants_json`.

pub mod cache;
pub mod catalog;

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::harness::Harness;
use crate::platform::RunError;
use crate::store::{Account, HarnessSettings, Registry, Settings};
use crate::text::{fit, Paint};
use crate::{agent_install, fsx, manage, model, paths, platform, wrap};
use cache::{Cache, Freshness};
use catalog::{Entry, Latest, Model, Skipped};

/// How long one agent may take to list its models.
const LIMIT_SECS: u64 = 20;

/// Claude Code's model aliases. Each means the newest model of its family.
const CLAUDE_ALIASES: [&str; 4] = ["opus", "fable", "sonnet", "haiku"];

/// How one agent lists its models and is started on one.
struct Source {
    /// The arguments that print the list.
    args: &'static [&'static str],
    /// The start of a launch: `codex --no-daemon`.
    prefix: &'static str,
    /// The flag that picks the model.
    flag: &'static str,
    parse: fn(&str) -> std::result::Result<Vec<Entry>, String>,
}

fn source(h: Harness) -> Option<Source> {
    match h {
        Harness::Claude => None,
        // `--no-daemon` keeps Codex's commands in the terminal it was started
        // in, which an agent started in herdr needs; harmless elsewhere.
        Harness::Codex => Some(Source {
            args: &["debug", "models"],
            prefix: "codex --no-daemon",
            flag: "-m",
            parse: catalog::parse_codex,
        }),
        Harness::Agy => Some(Source {
            args: &["models"],
            prefix: "agy",
            flag: "--model",
            parse: catalog::parse_agy,
        }),
        Harness::Grok => Some(Source {
            args: &["models"],
            prefix: "grok",
            flag: "--model",
            parse: catalog::parse_grok,
        }),
    }
}

/// Where a listing comes from, as text.
fn source_text(h: Harness) -> String {
    match source(h) {
        Some(s) => format!("{} {}", h.spec().bins[0], s.args.join(" ")),
        None => "Claude Code's aliases (claude has no command that lists models)".to_string(),
    }
}

/// One agent's models, as read now or from the cache.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Listing {
    pub harness: String,
    pub name: String,
    /// The account the list was read on: `codex-3`, or `codex-0` for root.
    pub account: Option<String>,
    pub source: String,
    pub note: Option<String>,
    pub read_at: Option<DateTime<Utc>>,
    /// Shown from cswap's cache rather than read just now.
    #[serde(default)]
    pub cached: bool,
    /// A cached list older than ten minutes: a background refresh is reading
    /// it again for the next call.
    #[serde(default)]
    pub refreshing: bool,
    pub age_seconds: Option<i64>,
    pub error: Option<String>,
    pub models: Vec<Model>,
    pub skipped: Vec<Skipped>,
}

impl Listing {
    pub(crate) fn new(h: Harness, account: Option<String>) -> Listing {
        Listing {
            harness: h.id().to_string(),
            name: h.name().to_string(),
            account,
            source: source_text(h),
            note: None,
            read_at: None,
            cached: false,
            refreshing: false,
            age_seconds: None,
            error: None,
            models: Vec::new(),
            skipped: Vec::new(),
        }
    }

    pub(crate) fn failed(mut self, error: impl Into<String>) -> Listing {
        self.error = Some(error.into());
        self.models.clear();
        self.skipped.clear();
        self
    }

    pub fn latest(&self) -> Vec<Latest> {
        catalog::latest(&self.models)
    }
}

// ---------------------------------------------------------------- reading

/// Read one agent's list now.
fn read(h: Harness, acc: &Account, now: DateTime<Utc>) -> Listing {
    let listing = Listing::new(h, Some(acc.key()));
    let bin = match HarnessSettings::load(h).and_then(|hs| manage::find_bin(h, &hs)) {
        Ok(bin) => bin,
        Err(e) => return listing.failed(format!("{e:#}")),
    };
    let Some(src) = source(h) else {
        return claude_aliases(listing, now);
    };
    let mut cmd = agent_install::bin_command(&bin);
    manage::apply_env(&mut cmd, acc);
    if h == Harness::Agy {
        // A fresh run must never replace the shared binary mid-listing.
        cmd.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    }
    cmd.args(src.args);
    // A neutral working dir, so listing never registers a project.
    let cwd = paths::cache_dir().join("models-cwd");
    let _ = fsx::private_dir(&cwd);
    cmd.current_dir(&cwd);
    let started = Utc::now();
    let entries = run(cmd, &listing.source).and_then(|stdout| {
        let entries = (src.parse)(&stdout)?;
        // The time the list is from: Codex says when it fetched it.
        let read_at = match h {
            Harness::Codex => codex_refreshed(&codex_home(acc), started, acc)?.min(now),
            _ => now,
        };
        Ok((entries, read_at))
    });
    match entries {
        Ok((entries, read_at)) => {
            let (models, skipped) = catalog::build(&entries, src.prefix, src.flag);
            Listing {
                read_at: Some(read_at),
                age_seconds: Some((now - read_at).num_seconds().max(0)),
                models,
                skipped,
                ..listing
            }
        }
        Err(e) => listing.failed(e),
    }
}

/// Run a listing command; its standard output, or what went wrong.
fn run(cmd: Command, what: &str) -> std::result::Result<String, String> {
    match platform::run_unattended(cmd, std::time::Duration::from_secs(LIMIT_SECS)) {
        Ok(ran) if ran.ok => Ok(ran.stdout),
        Ok(ran) => Err(format!(
            "`{what}` failed: {}",
            last_line(&ran.stderr)
                .or_else(|| last_line(&ran.stdout))
                .unwrap_or("no message")
        )),
        Err(RunError::TimedOut) => Err(format!("`{what}` did not answer within {LIMIT_SECS} s")),
        Err(RunError::Start(e) | RunError::Wait(e)) => Err(format!("cannot run `{what}`: {e}")),
    }
}

/// The last line with text in it, shortened.
fn last_line(text: &str) -> Option<&str> {
    let line = text.lines().rev().map(str::trim).find(|l| !l.is_empty())?;
    Some(match line.char_indices().nth(160) {
        Some((i, _)) => &line[..i],
        None => line,
    })
}

/// The directory Codex runs in for this account.
fn codex_home(acc: &Account) -> PathBuf {
    if acc.is_native() {
        manage::root_launch_config_dir(acc.harness)
    } else {
        acc.config_dir()
    }
}

/// How old Codex's own last fetch may be. Codex fetches its catalog again
/// only every couple of minutes (seen: about two) and prints the fetched
/// copy in between, which is still its live list.
const CODEX_FETCH_SECS: i64 = 300;

/// When Codex last fetched its live catalog, if that is recent enough for
/// this run to count as live. Codex writes `fetched_at` into
/// `models_cache.json` on each fetch. Without a recent fetch it prints its
/// bundled list, which must not pass for the live one.
fn codex_refreshed(
    codex_home: &Path,
    started: DateTime<Utc>,
    acc: &Account,
) -> std::result::Result<DateTime<Utc>, String> {
    let fetched = fsx::read_value(&codex_home.join("models_cache.json"))
        .and_then(|v| v.get("fetched_at")?.as_str().map(str::to_string))
        .and_then(|t| crate::harness::rfc3339(&t));
    match fetched {
        Some(t) if t >= started - Duration::seconds(CODEX_FETCH_SECS) => Ok(t),
        Some(t) => Err(format!(
            "Codex did not fetch its live catalog (last fetched {}), so it printed its bundled list. Is {} signed in? Try: cswap login {}",
            model::ago(t, Utc::now()),
            acc.key(),
            acc.key()
        )),
        None => Err(format!(
            "Codex did not fetch its live catalog, so it printed its bundled list. Is {} signed in? Try: cswap login {}",
            acc.key(),
            acc.key()
        )),
    }
}

/// Claude Code's answer: its aliases, which it resolves to the newest model
/// of each family itself.
fn claude_aliases(listing: Listing, now: DateTime<Utc>) -> Listing {
    let models = CLAUDE_ALIASES
        .iter()
        .map(|alias| Model {
            model: alias.to_string(),
            family: alias.to_string(),
            version: None,
            variant: None,
            hidden: false,
            flag: format!("--model {alias}"),
            start: format!("claude --model {alias}"),
        })
        .collect();
    Listing {
        note: Some(
            "each alias is resolved to the newest model of its family by Claude Code itself"
                .to_string(),
        ),
        read_at: Some(now),
        age_seconds: Some(0),
        models,
        ..listing
    }
}

/// What to do for one agent: a list ready to show, or a live read on an
/// account.
enum Job {
    Ready(Box<Listing>),
    Live(Harness, Box<Account>),
}

/// Run the jobs, every live read on its own thread at once, so the whole
/// takes as long as the slowest agent. One agent failing never stops the
/// others. The lists come back in the order of the jobs.
fn read_all(jobs: Vec<Job>, read: impl Fn(Harness, &Account) -> Listing + Sync) -> Vec<Listing> {
    let read = &read;
    std::thread::scope(|scope| {
        let mut done: Vec<Option<Listing>> = Vec::new();
        let mut running = Vec::new();
        for (i, job) in jobs.into_iter().enumerate() {
            match job {
                Job::Ready(l) => done.push(Some(*l)),
                Job::Live(h, acc) => {
                    done.push(None);
                    running.push((i, h, scope.spawn(move || read(h, &acc))));
                }
            }
        }
        for (i, h, thread) in running {
            done[i] = Some(thread.join().unwrap_or_else(|_| {
                Listing::new(h, None).failed("reading its list crashed cswap's reader")
            }));
        }
        done.into_iter().flatten().collect()
    })
}

/// What to do for one agent, and whether a background refresh is due: a
/// fresh kept list is shown, a stale one is shown and marked as refreshing,
/// and an expired or missing one is read live.
fn plan(h: Harness, acc: Result<Account>, kept: &Cache, now: DateTime<Utc>) -> (Job, bool) {
    match acc {
        Err(e) => (
            Job::Ready(Box::new(Listing::new(h, None).failed(format!("{e:#}")))),
            false,
        ),
        Ok(acc) => match kept.lookup(h, &acc.key(), now) {
            Some((l, Freshness::Fresh)) => (Job::Ready(Box::new(l)), false),
            Some((l, _)) => (
                Job::Ready(Box::new(Listing {
                    refreshing: true,
                    ..l
                })),
                true,
            ),
            None => (Job::Live(h, Box::new(acc)), false),
        },
    }
}

/// Every requested agent's listing: from the cache when fresh or stale and
/// allowed, else read live. True as well when a stale list was shown, so a
/// background refresh is due.
fn gather(harnesses: &[Harness], refresh: bool) -> Result<(Vec<Listing>, bool)> {
    let reg = Registry::load()?;
    let settings = Settings::load()?;
    let now = Utc::now();
    let dir = cache::dir();
    let kept = if refresh {
        Cache::default()
    } else {
        Cache::load(&dir)
    };
    let mut stale = false;
    let jobs = harnesses
        .iter()
        .map(|&h| {
            let (job, refresh_due) = plan(h, wrap::unasked_account(&reg, h, &settings), &kept, now);
            stale |= refresh_due;
            job
        })
        .collect();
    let listings = read_all(jobs, |h, acc| read(h, acc, now));
    cache::store(&dir, &listings);
    Ok((listings, stale))
}

// ---------------------------------------------------------------- output

/// Variables an agent sets in the shell it runs commands in, as seen in
/// each agent's own shell tool on 2026-12-14: Claude Code (`CLAUDECODE`,
/// and `AI_AGENT`), Codex (`CODEX_CI`, `CODEX_THREAD_ID`) and Antigravity
/// (`ANTIGRAVITY_AGENT`). Grok's is not known: it could not be checked.
pub const AGENT_VARS: [&str; 5] = [
    "CLAUDECODE",
    "AI_AGENT",
    "CODEX_CI",
    "CODEX_THREAD_ID",
    "ANTIGRAVITY_AGENT",
];

/// JSON or text? `--json` and `--text` decide when given. Otherwise JSON
/// when the output goes to a program (not a terminal) or an agent runs the
/// command (one of `AGENT_VARS` is set and not empty), text for a person.
pub fn wants_json(json: bool, text: bool, terminal: bool, var: impl Fn(&str) -> bool) -> bool {
    if json || text {
        return json;
    }
    !terminal || AGENT_VARS.iter().any(|v| var(v))
}

/// Is this variable set to something?
fn env_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

/// How `cswap models` was asked to run.
pub struct Ask<'a> {
    pub agent: Option<&'a str>,
    pub latest: bool,
    pub refresh: bool,
    pub json: bool,
    pub text: bool,
    /// The silent background refresh a stale list starts.
    pub background: bool,
}

/// `cswap models`. True when at least one agent's list was read.
pub fn command(ask: Ask) -> Result<bool> {
    if ask.background {
        // One refresh at a time; the lock is held until this one ends.
        let Some(_lock) = cache::try_refresh_lock(&cache::dir()) else {
            return Ok(true);
        };
        let (listings, _) = gather(&Harness::ALL, true)?;
        return Ok(listings.iter().any(|l| l.error.is_none()));
    }
    let harnesses = match ask.agent {
        Some(a) => vec![Harness::from_id(a)
            .with_context(|| format!("'{a}' is not an agent. Use claude, codex, agy or grok"))?],
        None => Harness::ALL.to_vec(),
    };
    let (listings, stale) = gather(&harnesses, ask.refresh)?;
    if stale {
        cache::spawn_refresh();
    }
    use std::io::IsTerminal;
    let json = wants_json(ask.json, ask.text, std::io::stdout().is_terminal(), env_set);
    let out = if json {
        let value = if ask.latest {
            latest_json(&listings)
        } else {
            json!({ "harnesses": listings })
        };
        serde_json::to_string_pretty(&value)? + "\n"
    } else {
        text(&listings, ask.latest, &Paint::stdout())
    };
    print!("{out}");
    Ok(listings.iter().any(|l| l.error.is_none()))
}

/// `--latest --json`: one flat row per family, and one row with `error` set
/// for each agent whose list could not be read.
fn latest_json(listings: &[Listing]) -> serde_json::Value {
    let mut rows = Vec::new();
    for l in listings {
        let base = |family: Option<&str>| {
            json!({
                "harness": l.harness,
                "family": family,
                "account": l.account,
                "source": l.source,
                "read_at": l.read_at,
                "cached": l.cached,
                "refreshing": l.refreshing,
                "age_seconds": l.age_seconds,
                "note": l.note,
                "error": l.error,
            })
        };
        if l.error.is_some() {
            let mut row = base(None);
            for key in ["model", "version", "flag", "start"] {
                row[key] = serde_json::Value::Null;
            }
            row["variants"] = json!([]);
            rows.push(row);
            continue;
        }
        for newest in l.latest() {
            let mut row = base(Some(&newest.family));
            row["model"] = json!(newest.model.model);
            row["version"] = json!(newest.model.version);
            row["flag"] = json!(newest.model.flag);
            row["start"] = json!(newest.model.start);
            row["variants"] = json!(newest.variants);
            rows.push(row);
        }
    }
    json!({ "latest": rows })
}

/// The header of one agent: its name, where the list came from and its age.
fn header(l: &Listing, p: &Paint) -> String {
    let mut bits = Vec::new();
    if let Some(a) = &l.account {
        bits.push(format!("on {a}"));
    }
    bits.push(format!("from {}", l.source));
    if let (Some(t), None) = (l.read_at, &l.error) {
        let cached = match (l.cached, l.refreshing) {
            (true, true) => " (cswap's cache; refreshing in the background)",
            (true, false) => " (cswap's cache; --refresh reads again)",
            _ => "",
        };
        bits.push(format!("read {}{cached}", model::ago(t, Utc::now())));
    }
    format!(
        "{}  {}\n",
        p.bold(&fit(&l.name, 12)),
        p.dim(&bits.join(" · "))
    )
}

fn text(listings: &[Listing], latest: bool, p: &Paint) -> String {
    let mut out = String::new();
    for (i, l) in listings.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&header(l, p));
        if let Some(e) = &l.error {
            out.push_str(&format!("  {} {e}\n", p.bad("cannot read its list:")));
            continue;
        }
        if let Some(note) = &l.note {
            out.push_str(&format!("  {}\n", p.dim(note)));
        }
        let newest = l.latest();
        if latest {
            for n in &newest {
                let others: Vec<&str> = n
                    .variants
                    .iter()
                    .filter(|v| **v != n.model.model)
                    .map(|v| {
                        l.models
                            .iter()
                            .find(|m| &m.model == v)
                            .and_then(|m| m.variant.as_deref())
                            .unwrap_or(v)
                    })
                    .collect();
                let also = if others.is_empty() {
                    String::new()
                } else {
                    format!("  {}", p.dim(&format!("also {}", others.join(", "))))
                };
                out.push_str(&format!(
                    "  {}{}{}{also}\n",
                    fit(&n.family, 11),
                    p.info(&fit(&n.model.model, 26)),
                    n.model.start
                ));
            }
            continue;
        }
        for m in &l.models {
            let is_newest = newest.iter().any(|n| n.variants.contains(&m.model));
            let mark = if m.hidden {
                p.dim("hidden by the agent")
            } else if is_newest {
                p.ok("newest")
            } else {
                String::new()
            };
            let row = format!(
                "  {}{}{}{mark}",
                p.info(&fit(&m.model, 28)),
                fit(&m.family, 11),
                fit(m.version.as_deref().unwrap_or("alias"), 7),
            );
            out.push_str(row.trim_end());
            out.push('\n');
        }
        if !l.skipped.is_empty() {
            let names: Vec<&str> = l.skipped.iter().map(|s| s.model.as_str()).collect();
            out.push_str(&format!(
                "  {}\n",
                p.dim(&format!(
                    "skipped, no version in the name: {}",
                    names.join(", ")
                ))
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::AccountMeta;

    fn listing(h: Harness, account: &str, read_at: DateTime<Utc>) -> Listing {
        let (models, skipped) = catalog::build(
            &catalog::parse_codex(include_str!("../tests/fixtures/codex-debug-models.json"))
                .unwrap(),
            "codex --no-daemon",
            "-m",
        );
        Listing {
            read_at: Some(read_at),
            models,
            skipped,
            ..Listing::new(h, Some(account.to_string()))
        }
    }

    fn account(h: Harness, id: u32) -> Account {
        Account {
            harness: h,
            meta: AccountMeta {
                harness: h.id().to_string(),
                id,
                label: format!("a{id}"),
                ..AccountMeta::default()
            },
        }
    }

    #[test]
    fn fresh_is_shown_stale_is_shown_and_refreshed_expired_is_read_live() {
        let now = Utc::now();
        let kept_at = |secs: i64| {
            let mut c = Cache::default();
            c.listings.insert(
                "codex".into(),
                listing(Harness::Codex, "codex-3", now - Duration::seconds(secs)),
            );
            c
        };
        let acc = || Ok(account(Harness::Codex, 3));
        match plan(Harness::Codex, acc(), &kept_at(60), now) {
            (Job::Ready(l), false) => assert!(l.cached && !l.refreshing),
            _ => panic!("a fresh list is shown, with no refresh"),
        }
        match plan(Harness::Codex, acc(), &kept_at(2 * 3600), now) {
            (Job::Ready(l), true) => assert!(l.cached && l.refreshing),
            _ => panic!("a stale list is shown, and a refresh is due"),
        }
        assert!(matches!(
            plan(Harness::Codex, acc(), &kept_at(13 * 3600), now),
            (Job::Live(..), false)
        ));
        assert!(matches!(
            plan(Harness::Codex, acc(), &Cache::default(), now),
            (Job::Live(..), false)
        ));
        match plan(
            Harness::Codex,
            Err(anyhow::anyhow!("no such account")),
            &kept_at(60),
            now,
        ) {
            (Job::Ready(l), false) => assert_eq!(l.error.as_deref(), Some("no such account")),
            _ => panic!("an account that cannot be found is an error"),
        }
    }

    #[test]
    fn json_for_programs_and_agents_text_for_people() {
        let none = |_: &str| false;
        let claude = |v: &str| v == "CLAUDECODE";
        let codex = |v: &str| v == "CODEX_THREAD_ID";
        let agy = |v: &str| v == "ANTIGRAVITY_AGENT";
        // A person at a terminal.
        assert!(!wants_json(false, false, true, none));
        // A pipe or a file.
        assert!(wants_json(false, false, false, none));
        // An agent, even with a terminal.
        assert!(wants_json(false, false, true, claude));
        assert!(wants_json(false, false, true, codex));
        assert!(wants_json(false, false, true, agy));
        // The flags win both ways.
        assert!(!wants_json(false, true, false, claude));
        assert!(wants_json(true, false, true, none));
    }

    #[test]
    fn agents_are_read_at_once_and_one_failure_spares_the_others() {
        let now = Utc::now();
        let jobs = vec![
            Job::Ready(Box::new(listing(Harness::Claude, "claude-1", now))),
            Job::Live(Harness::Codex, Box::new(account(Harness::Codex, 3))),
            Job::Live(Harness::Agy, Box::new(account(Harness::Agy, 2))),
            Job::Live(Harness::Grok, Box::new(account(Harness::Grok, 1))),
        ];
        let started = std::time::Instant::now();
        let listings = read_all(jobs, |h, acc| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            match h {
                Harness::Agy => Listing::new(h, Some(acc.key())).failed("agy refused"),
                Harness::Grok => panic!("a reader that crashes"),
                _ => listing(h, &acc.key(), now),
            }
        });
        // Three reads of 0.3 s each, at once: well under their 0.9 s sum.
        assert!(started.elapsed() < std::time::Duration::from_millis(800));
        let order: Vec<&str> = listings.iter().map(|l| l.harness.as_str()).collect();
        assert_eq!(order, ["claude", "codex", "agy", "grok"]);
        assert!(listings[0].error.is_none());
        assert!(listings[1].error.is_none() && !listings[1].models.is_empty());
        assert_eq!(listings[2].error.as_deref(), Some("agy refused"));
        assert!(listings[3].error.is_some());
    }

    #[test]
    fn an_error_is_said_plainly_in_text_and_json() {
        let now = Utc::now();
        let ok = listing(Harness::Codex, "codex-3", now);
        let bad = Listing::new(Harness::Grok, Some("grok-1".into()))
            .failed("grok says it is not signed in");
        let p = Paint::new(false);
        let out = text(&[ok.clone(), bad.clone()], true, &p);
        assert!(out.contains("codex --no-daemon -m gpt-6.3-astra"), "{out}");
        assert!(
            out.contains("cannot read its list: grok says it is not signed in"),
            "{out}"
        );
        let v = latest_json(&[ok, bad]);
        let rows = v["latest"].as_array().unwrap();
        let astra = rows.iter().find(|r| r["family"] == "astra").unwrap();
        assert_eq!(astra["model"], "gpt-6.3-astra");
        assert_eq!(astra["start"], "codex --no-daemon -m gpt-6.3-astra");
        assert_eq!(astra["harness"], "codex");
        assert!(astra["error"].is_null());
        let grok = rows.iter().find(|r| r["harness"] == "grok").unwrap();
        assert_eq!(grok["error"], "grok says it is not signed in");
        assert!(grok["model"].is_null());
    }

    #[test]
    fn the_full_list_marks_newest_hidden_and_skipped() {
        let out = text(
            &[listing(Harness::Codex, "codex-3", Utc::now())],
            false,
            &Paint::new(false),
        );
        let line = |m: &str| {
            out.lines()
                .find(|l| l.trim_start().starts_with(&format!("{m} ")))
                .unwrap_or_else(|| panic!("{m} in {out}"))
                .to_string()
        };
        assert!(line("gpt-6.3-astra").ends_with("newest"));
        assert!(
            line("gpt-6.2-astra").ends_with("6.2"),
            "no mark, no trailing space"
        );
        assert!(line("gpt-5.6-sol").contains("hidden"));
        assert!(out.contains("skipped, no version in the name: gpt-reserve, codex-auto-review"));
    }

    #[test]
    fn claude_answers_with_its_aliases() {
        let l = claude_aliases(
            Listing::new(Harness::Claude, Some("claude-1".into())),
            Utc::now(),
        );
        let newest: Vec<String> = l.latest().into_iter().map(|n| n.model.start).collect();
        assert_eq!(
            newest,
            [
                "claude --model opus",
                "claude --model fable",
                "claude --model sonnet",
                "claude --model haiku"
            ]
        );
        assert!(l.note.unwrap().contains("Claude Code itself"));
    }

    #[test]
    fn codex_without_a_fresh_fetch_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let acc = account(Harness::Codex, 3);
        let started = Utc::now();
        // No cache file at all.
        assert!(codex_refreshed(dir.path(), started, &acc).is_err());
        let write = |t: DateTime<Utc>| {
            std::fs::write(
                dir.path().join("models_cache.json"),
                json!({ "fetched_at": t.to_rfc3339() }).to_string(),
            )
            .unwrap()
        };
        write(started - Duration::hours(3));
        let e = codex_refreshed(dir.path(), started, &acc).unwrap_err();
        assert!(e.contains("bundled list"), "{e}");
        // Codex's own fetch of a minute ago is still its live list.
        let recent = started - Duration::seconds(60);
        write(recent);
        assert_eq!(
            codex_refreshed(dir.path(), started, &acc)
                .unwrap()
                .timestamp(),
            recent.timestamp()
        );
        write(started - Duration::seconds(CODEX_FETCH_SECS + 1));
        assert!(codex_refreshed(dir.path(), started, &acc).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn listing_models_on_a_dead_login_opens_no_browser_for_any_agent() {
        let sb = crate::testutil::Sandbox::new();
        let log = sb.fake_signed_out_agents();
        let now = Utc::now();
        for h in [Harness::Codex, Harness::Agy, Harness::Grok] {
            let acc = account(h, 1);
            let listing = read(h, &acc, now);
            assert!(listing.error.is_some(), "{h:?} listed models signed out");
            // The version check on the settings page runs the same way.
            assert_eq!(crate::agent_install::version(h), None);
        }
        let log = std::fs::read_to_string(log).unwrap();
        for bin in ["codex", "agy", "grok"] {
            assert!(
                log.contains(&format!("argv: {bin}")),
                "{bin} never ran: {log}"
            );
        }
        assert!(!log.contains("reached a person"), "{log}");
        assert!(!log.contains("opened"), "{log}");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_command_says_its_last_line() {
        let cmd = |script: &str| {
            let mut c = Command::new("sh");
            c.args(["-c", script]);
            c
        };
        assert_eq!(run(cmd("echo hi"), "x").unwrap(), "hi\n");
        let e = run(
            cmd("echo 'Fetching...' >&2; echo 'Error: Please sign in' >&2; exit 1"),
            "agy models",
        )
        .unwrap_err();
        assert_eq!(e, "`agy models` failed: Error: Please sign in");
    }
}
