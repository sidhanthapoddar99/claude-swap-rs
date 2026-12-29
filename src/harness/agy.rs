//! Google Antigravity CLI (`agy`).
//!
//! Checked against agy 1.5.
//!
//! - There is no env var that moves agy's state. The undocumented flag
//!   `--gemini_dir=<absolute path>` moves the whole `~/.gemini` tree, so a
//!   cswap account is launched with that flag in front of the user's arguments.
//! - agy keeps its login in one fixed OS keyring entry that does not depend on
//!   that flag, so two accounts would overwrite each other. A cswap account is
//!   therefore launched with no session bus address, which makes agy fall back
//!   to a token file inside the account's own dir. The cost: programs that need
//!   the session bus (desktop notifications, for one) fail inside that agent's
//!   shells. Loading from the file is verified; saving a fresh login to it is
//!   the documented fallback but UNVERIFIED here.
//! - Usage is asked of agy itself (`agy -p "/usage" --output-format json`),
//!   which the vendor says spends no quota. So cswap never reads or renews an
//!   Antigravity token for usage. The JSON lists model groups and their quota
//!   buckets under `command.data.groups`. Older bucket shapes are also read.
//! - Print mode signs in by itself when its login is missing or dead: it
//!   tries a silent renewal, then opens the Google sign-in page in the
//!   browser, unless it has no controlling terminal. So cswap runs it with
//!   none (`platform::run_unattended`), and agy answers "not logged in and no
//!   controlling terminal; cannot complete interactive login" instead, which
//!   reads as a sign-in the user must do.
//!
//! A fresh config dir makes agy run its self-updater, which replaces the shared
//! binary, so every cswap launch sets `AGY_CLI_DISABLE_AUTO_UPDATE=true`
//! (`1` does not work).

use chrono::{DateTime, Duration, Utc};
use serde_json::Value;
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

use super::{rfc3339, unix, Fetched, Harness, Local, Spec};
use crate::http::{Fetch, FetchError, Why};
use crate::model::{Credits, QuotaGroup, Snapshot, Window, WindowKind};
use crate::store::{HarnessSettings, Identity};
use crate::{fsx, paths};

const TOKEN_FILE: &str = "antigravity-cli/antigravity-oauth-token";

pub const SPEC: Spec = Spec {
    id: "agy",
    name: "Antigravity",
    bins: &["agy"],
    home_env: None,
    home_flag: Some("--gemini_dir="),
    nested: &["antigravity-cli", "antigravity-cli/cache"],
    native: ".gemini",
    private: &[
        "antigravity-cli/antigravity-oauth-token",
        // Per-install and per-account markers.
        "antigravity-cli/jetski_state.pbtxt",
        "antigravity-cli/installation_id",
        "antigravity-cli/cache/onboarding.json",
        "antigravity-cli/cache/default_project_id.txt",
        // Logs, crash dumps, scratch space and the updater's own files.
        "antigravity-cli/log",
        "antigravity-cli/cli.log",
        "antigravity-cli/crashes",
        "antigravity-cli/scratch",
        "antigravity-cli/updater",
        "antigravity-cli/last_check.timestamp",
    ],
    cred_file: TOKEN_FILE,
    login_life: "Access token lasts 1 hour and agy renews it by itself. Google publishes no fixed lifetime for the login; it ends on sign-out or when access is revoked in your Google account.",
    scrub_env: &["GEMINI_API_KEY", "AGY_ADC_AUTH"],
    // Started on an empty dir, agy walks its own sign-in, and the user quits
    // when done. That works on older versions too, which have no `agy login`.
    own_args: &[],
    login_args: &[],
    remote_login_args: &["login", "--no-browser"],
    remote_login_how: "Open the link on any device, sign in there, and paste the code you get here.",
    rgb: (76, 141, 246),
};

/// What a launch on a cswap account needs in its environment.
pub fn account_env() -> Vec<(&'static str, OsString)> {
    vec![
        ("AGY_CLI_DISABLE_AUTO_UPDATE", "true".into()),
        // No reachable session bus: agy stores the login in the account's own
        // token file instead of the one shared keyring entry.
        (
            "DBUS_SESSION_BUS_ADDRESS",
            "unix:path=/nonexistent/cswap-no-session-bus".into(),
        ),
    ]
}

fn token(config_dir: &Path) -> Option<Value> {
    fsx::read_value(&config_dir.join(TOKEN_FILE))
}

/// A cswap account is signed in when its token file holds a token. The native
/// login lives in the OS keyring, which cswap does not read: it counts as
/// present when agy has been set up, and a fetch says otherwise if it is not.
pub fn logged_in(config_dir: &Path, native: bool) -> bool {
    if native {
        return config_dir.join("antigravity-cli").is_dir();
    }
    token(config_dir).is_some_and(|t| {
        t.pointer("/token/refresh_token")
            .or_else(|| t.pointer("/token/access_token"))
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    })
}

pub fn local(config_dir: &Path, _native: bool) -> Local {
    let Some(t) = token(config_dir) else {
        return Local::default();
    };
    Local {
        identity: Identity {
            email: t
                .get("id_token_email")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(String::from),
            ..Identity::default()
        },
        plan: None,
        token_expires: t
            .pointer("/token/expiry")
            .and_then(Value::as_str)
            .and_then(rfc3339),
        login_expires: None,
        billing: None,
    }
}

/// Run a command with nobody watching, to completion or killed after `secs`.
/// Returns the exit success flag, stdout and stderr.
fn run(cmd: Command, secs: u64) -> Fetch<(bool, String, String)> {
    use crate::platform::RunError;
    match crate::platform::run_unattended(cmd, std::time::Duration::from_secs(secs)) {
        Ok(ran) => Ok((ran.ok, ran.stdout, ran.stderr)),
        Err(RunError::Start(e)) => Err(FetchError::new(
            Why::Unsupported,
            format!("cannot run agy ({e})"),
        )),
        Err(RunError::TimedOut) => Err(FetchError::new(
            Why::Network,
            format!("agy did not answer within {secs}s"),
        )),
        Err(RunError::Wait(e)) => Err(FetchError::new(Why::Shape, format!("agy failed ({e})"))),
    }
}

pub fn fetch(config_dir: &Path, native: bool) -> Fetch<Fetched> {
    if !logged_in(config_dir, native) {
        return Err(FetchError::new(Why::NoLogin, "not signed in"));
    }
    let configured = HarnessSettings::load(Harness::Agy)
        .ok()
        .and_then(|h| h.binary);
    let bin = Harness::Agy
        .binary(configured.as_deref())
        .map_err(|e| FetchError::new(Why::Unsupported, format!("{e:#}")))?;
    // A neutral working dir, so asking for usage never registers a project.
    let cwd = paths::cache_dir().join("agy-usage");
    let _ = fsx::private_dir(&cwd);

    let mut cmd = Command::new(bin);
    if !native {
        cmd.args(Harness::Agy.launch_args(config_dir));
        for (k, v) in account_env() {
            cmd.env(k, v);
        }
    }
    cmd.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    cmd.args(["-p", "/usage", "--output-format", "json"]);
    cmd.current_dir(&cwd);

    let (ok, stdout, stderr) = run(cmd, 30)?;
    let mut local = local(config_dir, native);
    match parse(&stdout, Utc::now()) {
        Ok((snapshot, seen)) => {
            if seen.identity.email.is_some() {
                local.identity.email = seen.identity.email;
            }
            if seen.plan.is_some() {
                local.plan = seen.plan;
            }
            Ok(Fetched { snapshot, local })
        }
        Err(e) => {
            if refused_sign_in(ok, &stdout, &stderr) {
                return Err(FetchError::new(
                    Why::Rejected,
                    "agy says it is not signed in: run agy once on this account",
                ));
            }
            if !ok {
                let line = stderr
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("no message");
                let short: String = line.trim().chars().take(100).collect();
                return Err(FetchError::new(
                    Why::Shape,
                    format!("agy /usage failed ({short})"),
                ));
            }
            Err(e)
        }
    }
}

/// Did agy refuse to answer for want of a login? Only an answer that is not
/// one counts: a failed run, or one that printed no JSON. An exit 0 with JSON
/// of a shape cswap does not know is a shape error, even when a field such as
/// `loginUrl` happens to hold one of the words.
fn refused_sign_in(ok: bool, stdout: &str, stderr: &str) -> bool {
    let answered = serde_json::from_str::<Value>(stdout.trim()).is_ok();
    (!ok || !answered) && says_signed_out(&format!("{stdout}\n{stderr}"))
}

/// Does agy's answer say the login is missing or dead? Print mode with no
/// terminal says "Error: authentication failed: ... not logged in and no
/// controlling terminal; cannot complete interactive login".
fn says_signed_out(said: &str) -> bool {
    let said = said.to_lowercase();
    [
        "sign in",
        "signed in",
        "log in",
        "logged in",
        "login",
        "unauthenticated",
        "not authenticated",
        "authentication failed",
    ]
    .iter()
    .any(|w| said.contains(w))
}

fn get<'a>(v: &'a Value, names: &[&str]) -> Option<&'a Value> {
    names.iter().find_map(|n| v.get(n))
}

fn text(v: &Value, names: &[&str]) -> Option<String> {
    get(v, names)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
}

/// A timestamp as RFC 3339 text, as unix seconds, or as protobuf
/// `{seconds, nanos}`.
fn time(v: &Value) -> Option<DateTime<Utc>> {
    match v {
        Value::String(s) => rfc3339(s).or_else(|| s.parse::<i64>().ok().and_then(unix)),
        Value::Number(n) => n.as_i64().and_then(unix),
        Value::Object(_) => v
            .get("seconds")
            .and_then(|s| s.as_i64().or_else(|| s.as_str()?.parse().ok()))
            .and_then(unix),
        _ => None,
    }
}

fn is_unused(reset: Option<DateTime<Utc>>) -> bool {
    reset == unix(0)
}

/// Versions that stored the epoch as a date can still have it in their cache.
pub(crate) fn clear_unused_windows(snapshot: &mut Snapshot) {
    for window in &mut snapshot.windows {
        if is_unused(window.resets_at) {
            window.resets_at = None;
            window.used_pct = 0.0;
        }
    }
}

struct Bucket {
    label: String,
    window: String,
    used_pct: f64,
    resets_at: Option<DateTime<Utc>>,
}

#[derive(Default)]
struct Quota {
    buckets: Vec<Bucket>,
    groups: Vec<QuotaGroup>,
    legacy_models: Vec<String>,
}

/// A group's name as a short label: `Gemini Models` is `Gemini`, and
/// `Claude and GPT models` is `Claude & GPT`.
fn tidy(name: &str) -> String {
    let name = name.trim();
    let cut = name.len().saturating_sub(7);
    let name = match name.get(cut..) {
        Some(tail) if tail.eq_ignore_ascii_case(" models") => &name[..cut],
        _ => name,
    };
    name.replace(" and ", " & ")
}

/// A quota bucket, if `v` is one. A bucket inside a group is named after the
/// group (`owner`): its own name only says which window it is, such as
/// "Weekly Limit Remaining".
fn bucket(v: &Value, owner: Option<&str>, fallback: Option<&str>) -> Option<Bucket> {
    let quota = get(v, &["quotaInfo", "quota_info"]).unwrap_or(v);
    let fraction = get(quota, &["remainingFraction", "remaining_fraction"])
        .and_then(|f| f.as_f64().or_else(|| f.as_str()?.parse().ok()))
        .filter(|f| f.is_finite())?;
    if get(v, &["disabled"]).and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let label = owner
        .map(String::from)
        .or_else(|| text(v, &["displayName", "display_name"]))
        .or_else(|| text(v, &["modelId", "model_id", "bucketId", "bucket_id", "name"]))
        .or_else(|| fallback.map(String::from))
        .unwrap_or_else(|| "quota".to_string());
    // agy uses Unix epoch for a window that has not started.
    let reset = get(quota, &["resetTime", "reset_time"]).and_then(time);
    let unused = is_unused(reset);
    Some(Bucket {
        label,
        window: text(v, &["window", "refreshWindowLabel", "refresh_window_label"])
            .unwrap_or_default(),
        used_pct: if unused {
            0.0
        } else {
            ((1.0 - fraction) * 100.0).clamp(0.0, 100.0)
        },
        resets_at: reset.filter(|_| !unused),
    })
}

fn group_models(v: &Value) -> Vec<String> {
    let Some((heading, models)) = v
        .get("description")
        .and_then(Value::as_str)
        .and_then(|s| s.split_once(':'))
    else {
        return Vec::new();
    };
    if !heading
        .trim()
        .eq_ignore_ascii_case("Models within this group")
    {
        return Vec::new();
    }
    models
        .split(',')
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(String::from)
        .collect()
}

/// Collect every object that looks like a quota bucket, wherever it sits.
fn walk(v: &Value, group: Option<&str>, out: &mut Quota) {
    match v {
        Value::Array(items) => items.iter().for_each(|i| walk(i, group, out)),
        Value::Object(map) => {
            // What agy 1.5 prints: groups of models, each with its buckets.
            if let Some(Value::Array(items)) = get(v, &["buckets"]) {
                let owner = text(v, &["displayName", "display_name", "name"]).map(|n| tidy(&n));
                let start = out.buckets.len();
                for item in items {
                    if let Some(b) = bucket(item, owner.as_deref(), group) {
                        out.buckets.push(b);
                    } else {
                        walk(item, owner.as_deref().or(group), out);
                    }
                }
                if let Some(label) = owner.filter(|label| {
                    out.buckets[start..].iter().any(|b| b.label == *label)
                        && !out.groups.iter().any(|g| g.label == *label)
                }) {
                    out.groups.push(QuotaGroup {
                        label,
                        models: group_models(v),
                    });
                }
                return;
            }
            if let Some(b) = bucket(v, None, group) {
                out.buckets.push(b);
                return;
            }
            let name = text(v, &["displayName", "display_name"]);
            let group = name.as_deref().or(group);
            for (key, child) in map {
                // A map of models keyed by id: the key is the best name.
                let g = if matches!(key.as_str(), "models") {
                    None
                } else {
                    group
                };
                match child {
                    Value::Object(inner) if key == "models" => {
                        for (id, m) in inner {
                            let start = out.buckets.len();
                            walk(m, Some(id), out);
                            out.legacy_models
                                .extend(out.buckets[start..].iter().map(|b| b.label.clone()));
                        }
                    }
                    _ => walk(child, g, out),
                }
            }
        }
        _ => {}
    }
}

/// Work out what a bucket measures from the vendor's window text, or failing
/// that from how far away its reset is.
fn classify(b: &Bucket, now: DateTime<Utc>) -> (WindowKind, Option<i64>) {
    let w = b.window.to_lowercase();
    let by_text = if w.contains("week") || w.contains("7d") || w.contains("7 d") {
        Some(WindowKind::Weekly)
    } else if w.contains("month") {
        Some(WindowKind::Monthly)
    } else if w.contains("hour") || w.ends_with('h') {
        Some(WindowKind::Session)
    } else if w.contains("day") || w.contains("daily") {
        Some(WindowKind::Daily)
    } else {
        None
    };
    let kind = by_text.unwrap_or_else(|| match b.resets_at {
        Some(t) if t - now <= Duration::hours(6) => WindowKind::Session,
        Some(t) if t - now <= Duration::hours(36) => WindowKind::Daily,
        Some(t) if t - now <= Duration::days(8) => WindowKind::Weekly,
        Some(_) => WindowKind::Monthly,
        None => WindowKind::Other,
    });
    let secs = match kind {
        WindowKind::Session => Some(5 * 3600),
        WindowKind::Daily => Some(86400),
        WindowKind::Weekly => Some(7 * 86400),
        _ => None,
    };
    (kind, secs)
}

/// The first string found under any of `names`, anywhere in the document.
fn find_text(v: &Value, names: &[&str]) -> Option<String> {
    match v {
        Value::Object(map) => {
            text(v, names).or_else(|| map.values().find_map(|c| find_text(c, names)))
        }
        Value::Array(items) => items.iter().find_map(|c| find_text(c, names)),
        _ => None,
    }
}

fn find_number(v: &Value, names: &[&str]) -> Option<f64> {
    match v {
        Value::Object(map) => get(v, names)
            .and_then(|n| n.as_f64().or_else(|| n.as_str()?.parse().ok()))
            .or_else(|| map.values().find_map(|c| find_number(c, names))),
        Value::Array(items) => items.iter().find_map(|c| find_number(c, names)),
        _ => None,
    }
}

/// Read agy's `/usage` answer: one JSON document, or one per line.
pub(crate) fn parse(stdout: &str, now: DateTime<Utc>) -> Fetch<(Snapshot, Local)> {
    let docs: Vec<Value> = match serde_json::from_str::<Value>(stdout.trim()) {
        Ok(v) => vec![v],
        Err(_) => stdout
            .lines()
            .filter_map(|l| serde_json::from_str(l.trim()).ok())
            .collect(),
    };
    if docs.is_empty() {
        return Err(FetchError::new(
            Why::Shape,
            "agy /usage did not answer in JSON; this agy version may not support it",
        ));
    }
    let doc = Value::Array(docs);
    let mut quota = Quota::default();
    walk(&doc, None, &mut quota);
    let Quota {
        buckets,
        mut groups,
        mut legacy_models,
    } = quota;
    if buckets.is_empty() {
        return Err(FetchError::new(
            Why::Shape,
            "agy /usage answered, but with no quota cswap can read",
        ));
    }

    // Gemini is agy's own pool. A different group's limit doesn't stop it.
    let gemini = |label: &str| label.to_ascii_lowercase().contains("gemini");
    // The older models map has per-model quotas without group descriptions.
    // Keep the models separate so an exhausted non-Gemini quota can't block
    // Gemini or take over its history.
    if groups.is_empty() && legacy_models.iter().any(|label| gemini(label)) {
        legacy_models.sort();
        legacy_models.dedup();
        groups.extend(legacy_models.into_iter().map(|label| QuotaGroup {
            label,
            models: Vec::new(),
        }));
    }
    // Keep the vendor's order when it doesn't name a Gemini group.
    groups.sort_by_key(|g| !gemini(&g.label));

    let mut windows: Vec<Window> = buckets
        .iter()
        .map(|b| {
            let (kind, window_secs) = classify(b, now);
            Window {
                kind,
                label: b.label.clone(),
                used_pct: b.used_pct,
                resets_at: b.resets_at,
                window_secs,
            }
        })
        .collect();
    // Antigravity meters each group of models on its own. The fullest weekly
    // bucket stands for the account and the others are shown as scoped
    // limits, each under its group's name. Every short bucket is kept too.
    for (kind, scoped, short) in [
        (WindowKind::Weekly, WindowKind::WeeklyScoped, "week"),
        (WindowKind::Session, WindowKind::SessionScoped, "5h"),
    ] {
        let of_kind: Vec<usize> = (0..windows.len())
            .filter(|i| windows[*i].kind == kind)
            .collect();
        let Some(lead) = of_kind.iter().copied().max_by(|&a, &b| {
            let (a, b) = (&windows[a], &windows[b]);
            let active = |w: &Window| w.resets_at.is_some_and(|at| at > now);
            let preferred = |w: &Window| groups.first().is_some_and(|g| g.label == w.label);
            a.used_now(now)
                .total_cmp(&b.used_now(now))
                .then_with(|| active(a).cmp(&active(b)))
                .then_with(|| preferred(a).cmp(&preferred(b)))
        }) else {
            continue;
        };
        if of_kind.len() == 1 && groups.is_empty() {
            windows[lead].label = short.to_string();
        }
        for i in of_kind {
            if i != lead || (kind == WindowKind::Session && !groups.is_empty()) {
                windows[i].kind = scoped;
            }
        }
    }
    windows.sort_by_key(|w| match w.kind {
        WindowKind::Session | WindowKind::SessionScoped => 0,
        WindowKind::Daily => 1,
        WindowKind::Weekly => 2,
        WindowKind::Monthly => 3,
        WindowKind::WeeklyScoped => 4,
        WindowKind::Other => 5,
    });

    let mut snapshot = Snapshot::new(windows);
    snapshot.fetched_at = now;
    snapshot.quota_groups = groups;
    if let Some(balance) = find_number(
        &doc,
        &[
            "creditAmount",
            "credit_amount",
            "remainingCredits",
            "remaining_credits",
        ],
    ) {
        if balance > 0.0 {
            snapshot.credits = Some(Credits {
                enabled: true,
                balance: Some(balance),
                unit: "AI credits".to_string(),
                ..Credits::default()
            });
        }
    }
    let local = Local {
        identity: Identity {
            email: find_text(
                &doc,
                &["email", "id_token_email", "accountEmail", "account_email"],
            ),
            ..Identity::default()
        },
        plan: find_text(
            &doc,
            &[
                "tierDisplayName",
                "tier_display_name",
                "tierName",
                "tier_name",
                "plan",
            ],
        ),
        ..Local::default()
    };
    Ok((snapshot, local))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_summary_buckets_in_either_naming_style() {
        let now = Utc::now();
        let week = (now + Duration::days(4)).to_rfc3339();
        let soon = (now + Duration::hours(3)).to_rfc3339();
        let doc = json!({
            "tier_display_name": "Google AI Pro",
            "groups": [{
                "displayName": "Gemini Pro",
                "buckets": [
                    {"bucketId": "a", "window": "5 hours", "remainingFraction": 0.75, "resetTime": soon},
                    {"bucketId": "b", "window": "weekly", "remaining_fraction": 0.4, "reset_time": week}
                ]
            }]
        });
        let (snap, local) = parse(&doc.to_string(), now).unwrap();
        assert_eq!(local.plan.as_deref(), Some("Google AI Pro"));
        assert_eq!(snap.session().unwrap().used_pct, 25.0);
        let w = snap.weekly().unwrap();
        assert_eq!((w.label.as_str(), w.used_pct.round()), ("Gemini Pro", 60.0));
        assert_eq!(w.window_secs, Some(604800));
    }

    #[test]
    fn several_weekly_buckets_keep_the_fullest_as_the_account_window() {
        let now = Utc::now();
        let week = (now + Duration::days(5)).to_rfc3339();
        let doc = json!({"buckets": [
            {"displayName": "Flash", "window": "weekly", "remainingFraction": 0.9, "resetTime": week},
            {"displayName": "Pro", "window": "weekly", "remainingFraction": 0.2, "resetTime": week}
        ]});
        let (snap, _) = parse(&doc.to_string(), now).unwrap();
        let lead = snap.weekly().unwrap();
        assert_eq!(lead.label, "Pro");
        assert_eq!(lead.used_pct.round(), 80.0);
        assert!(snap
            .windows
            .iter()
            .any(|w| w.kind == WindowKind::WeeklyScoped && w.label == "Flash"));
    }

    #[test]
    fn groups_of_models_as_agy_prints_them() {
        let now = rfc3339("2026-12-01T08:55:00Z").unwrap();
        let raw = include_str!("../../tests/fixtures/agy-usage.json");
        let (snap, local) = parse(raw, now).unwrap();
        let seen: Vec<_> = snap
            .windows
            .iter()
            .map(|w| {
                (
                    w.kind,
                    w.label.as_str(),
                    (w.used_pct * 100.0).round() as u32,
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                (WindowKind::SessionScoped, "Gemini", 207),
                (WindowKind::SessionScoped, "Claude & GPT", 0),
                (WindowKind::Weekly, "Gemini", 52),
                (WindowKind::WeeklyScoped, "Claude & GPT", 0),
            ]
        );
        for w in snap.windows.iter().filter(|w| w.label == "Claude & GPT") {
            assert_eq!(w.resets_at, None);
            assert!(!w.rolled_over(now));
        }
        assert_eq!(snap.quota_groups[0].models.len(), 4);
        assert_eq!(
            snap.quota_groups[1].models,
            ["Claude Opus 5.5", "Claude Sonnet 5.5"]
        );
        assert!(local.plan.is_none());
        assert!(snap.grants.is_empty());
        assert_eq!(tidy("Gemini Models"), "Gemini");
        assert_eq!(tidy("models"), "models");
    }

    #[test]
    fn model_descriptions_are_optional() {
        assert!(group_models(&json!({"description": "See quota for each model"})).is_empty());
        assert!(group_models(&json!({"description": 4})).is_empty());
        assert_eq!(
            group_models(&json!({"description": " models within this group : Opus,  , Sonnet "})),
            ["Opus", "Sonnet"]
        );
    }

    #[test]
    fn models_keyed_by_id_and_windows_inferred_from_the_reset_time() {
        let now = Utc::now();
        let doc = json!({"models": {
            "gemini-3-pro": {"quotaInfo": {"remainingFraction": 0.5,
                              "resetTime": {"seconds": (now + Duration::days(6)).timestamp()}}}
        }});
        let (snap, _) = parse(&doc.to_string(), now).unwrap();
        let w = snap.weekly().unwrap();
        assert_eq!(w.used_pct, 50.0);
        assert!(w.resets_at.is_some());
    }

    #[test]
    fn legacy_claude_quota_can_be_the_headline_without_blocking_gemini() {
        let now = Utc::now();
        let reset = (now + Duration::days(6)).timestamp();
        let raw = json!({"models": {
            "gemini-3-pro": {"quotaInfo": {"remainingFraction": 0.5, "resetTime": {"seconds": reset}}},
            "claude-sonnet": {"quotaInfo": {"remainingFraction": 0, "resetTime": {"seconds": reset}}}
        }});
        let (snap, _) = parse(&raw.to_string(), now).unwrap();
        assert_eq!(snap.weekly().unwrap().label, "claude-sonnet");
        let gemini = snap.selection_weekly().unwrap();
        assert_eq!(
            (gemini.label.as_str(), gemini.used_pct),
            ("gemini-3-pro", 50.0)
        );
        assert!(snap.blocking(now).is_none());

        let sb = crate::testutil::Sandbox::new();
        let mut account = crate::store::Account {
            harness: Harness::Agy,
            meta: crate::store::AccountMeta {
                id: 1,
                ..Default::default()
            },
        };
        sb.login(&account);
        account.meta.refresh.data = Some(snap);
        let pick =
            crate::suggest::best(&[&account], &crate::store::Settings::default(), now).unwrap();
        assert_eq!(pick.key, "agy-1");
    }

    #[test]
    fn output_without_quota_is_a_shape_error_not_a_guess() {
        let now = Utc::now();
        assert_eq!(parse("plain text", now).unwrap_err().why, Why::Shape);
        assert_eq!(parse(r#"{"hello": 1}"#, now).unwrap_err().why, Why::Shape);
    }

    /// What the dashboard's usage fetch did with a dead login: the error it
    /// gave, and the fake agy's log.
    fn fetch_signed_out(sb: &crate::testutil::Sandbox, dir: &Path, native: bool) -> (Why, String) {
        let log = sb.fake_signed_out_agents();
        let e = fetch(dir, native).unwrap_err();
        (e.why, std::fs::read_to_string(log).unwrap_or_default())
    }

    fn assert_no_browser(log: &str) {
        assert!(log.contains("argv: agy"), "agy never ran: {log}");
        assert!(!log.contains("reached a person"), "{log}");
        assert!(!log.contains("opened"), "{log}");
    }

    #[test]
    fn a_root_login_that_never_signed_in_asks_the_user_and_opens_no_browser() {
        // agy installed and run once, or signed out: its dir is there, so
        // cswap counts the root login as present, but the keyring is empty.
        let sb = crate::testutil::Sandbox::new();
        let native = sb.native(Harness::Agy);
        std::fs::create_dir_all(native.join("antigravity-cli")).unwrap();
        assert!(logged_in(&native, true));
        let (why, log) = fetch_signed_out(&sb, &native, true);
        assert_no_browser(&log);
        assert_eq!(why, Why::Rejected);
    }

    #[test]
    fn an_account_with_a_dead_token_asks_the_user_and_opens_no_browser() {
        // The token file holds a refresh token Google no longer accepts.
        let sb = crate::testutil::Sandbox::new();
        let acc = crate::store::Account {
            harness: Harness::Agy,
            meta: crate::store::AccountMeta {
                id: 2,
                ..Default::default()
            },
        };
        sb.login(&acc);
        let dir = acc.config_dir();
        assert!(logged_in(&dir, false));
        let (why, log) = fetch_signed_out(&sb, &dir, false);
        assert_no_browser(&log);
        assert_eq!(why, Why::Rejected);
    }

    #[test]
    fn the_dashboard_stops_asking_a_dead_login_until_it_changes() {
        use crate::refresh;
        use crate::store::{Registry, Settings};
        let sb = crate::testutil::Sandbox::new();
        let acc = crate::manage::create(Harness::Agy, "work").unwrap();
        sb.login(&acc);
        let log = sb.fake_signed_out_agents();
        let key = acc.key();
        assert!(refresh::fetch(&key, None, crate::usage::samples::SampleSource::Refresh).is_err());
        let stored = Registry::load().unwrap().get(&key).unwrap().clone();
        assert!(stored.meta.refresh.needs_user, "{:?}", stored.meta.refresh);
        assert!(!refresh::due(
            &stored,
            &Settings::default(),
            Utc::now() + Duration::days(1)
        ));
        assert_no_browser(&std::fs::read_to_string(log).unwrap());
    }

    #[test]
    fn only_a_failed_or_non_json_answer_counts_as_signed_out() {
        let refusal = "Error: authentication failed: not logged in and no controlling terminal; cannot complete interactive login";
        assert!(refused_sign_in(false, "", refusal));
        // Exit 0 in plain text is still no answer.
        assert!(refused_sign_in(
            true,
            "You are not logged into Antigravity.",
            ""
        ));
        // Exit 0 with JSON cswap cannot read is a new shape, not a sign-out.
        let changed = r#"{"command":{"data":{"loginUrl":"https://x","plan":"pro"}}}"#;
        assert!(!refused_sign_in(true, changed, ""));
        assert!(!refused_sign_in(
            true,
            changed,
            "please sign in to sync settings"
        ));
        assert!(!refused_sign_in(
            false,
            "",
            "agy: unknown flag --output-format"
        ));
    }

    #[test]
    fn a_new_json_shape_on_exit_0_is_a_shape_error_not_a_sign_out() {
        use std::os::unix::fs::PermissionsExt;
        let sb = crate::testutil::Sandbox::new();
        let acc = crate::store::Account {
            harness: Harness::Agy,
            meta: crate::store::AccountMeta {
                id: 3,
                ..Default::default()
            },
        };
        sb.login(&acc);
        let bin = sb.root().join("agy");
        std::fs::write(
            &bin,
            "#!/bin/sh\necho '{\"command\":{\"data\":{\"loginUrl\":\"https://x\"}}}'\n",
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("CSWAP_AGY_BIN", &bin);
        let e = fetch(&acc.config_dir(), false).unwrap_err();
        assert_eq!(e.why, Why::Shape, "{}", e.text);
        assert!(!e.needs_user());
    }

    #[test]
    fn agy_print_mode_refusals_read_as_signed_out() {
        assert!(says_signed_out(
            "Error: authentication failed: not logged in and no controlling terminal; cannot complete interactive login"
        ));
        assert!(says_signed_out(
            "authentication expired; please sign in again"
        ));
        assert!(says_signed_out("You are not logged into Antigravity."));
        assert!(!says_signed_out("agy: unknown flag --output-format"));
    }

    #[test]
    fn a_cswap_account_needs_a_token_file() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!logged_in(dir.path(), false));
        std::fs::create_dir_all(dir.path().join("antigravity-cli")).unwrap();
        std::fs::write(
            dir.path().join(TOKEN_FILE),
            r#"{"token":{"refresh_token":"r","expiry":"2026-11-08T06:34:51+05:30"},"id_token_email":"a@b.c"}"#,
        )
        .unwrap();
        assert!(logged_in(dir.path(), false));
        let l = local(dir.path(), false);
        assert_eq!(l.identity.email.as_deref(), Some("a@b.c"));
        assert!(l.token_expires.is_some());
    }
}

pub(super) mod launch;
