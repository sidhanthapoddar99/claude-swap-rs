//! The plain commands: everything `cswap <command>` prints line by line.
//!
//! They read the same files the dashboard does. Only `refresh` (and `usage
//! --refresh`) reach the network; the rest work offline from what was last
//! stored.

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Write};

use crate::harness::{Harness, Local};
use crate::health::{self, Level};
use crate::manage::SignIn;
use crate::sessions::{self, Live};
use crate::store::{Account, HarnessSettings, Registry, Settings};
use crate::sync::{self, State};
use crate::text::{fit, fit_right, Paint};
use crate::usage::pace::Starts;
use crate::view::{self, Kind};
use crate::{instructions, manage, model, paths, picker, refresh, shell, suggest, wrap};
use std::fs;
use std::path::Path;

/// Everything a command needs, read once.
pub struct Ctx {
    upcoming: Vec<crate::global::Status>,
    pub reg: Registry,
    pub settings: Settings,
    pub hs: HashMap<Harness, HarnessSettings>,
    pub logged_in: HashSet<String>,
    pub local: HashMap<String, Local>,
    pub live: Live,
    pub now: DateTime<Utc>,
    pub p: Paint,
}

impl Ctx {
    pub fn load() -> Result<Ctx> {
        let mut reg = Registry::load()?;
        let (logged_in, local) = view::facts(&mut reg);
        let mut hs = HashMap::new();
        for h in Harness::ALL {
            let (s, note) = manage::settings_healed(&reg, h)?;
            if let Some(note) = note {
                eprintln!("cswap: {note}");
            }
            hs.insert(h, s);
        }
        Ok(Ctx {
            upcoming: Vec::new(),
            live: sessions::scan(&reg),
            settings: Settings::load()?,
            hs,
            logged_in,
            local,
            reg,
            now: Utc::now(),
            p: Paint::stdout(),
        })
    }

    fn with_resets() -> Result<Self> {
        let mut c = Self::load()?;
        let rows =
            crate::global::Book::load()?.statuses(&c.reg, &c.logged_in, &c.settings, c.now)?;
        c.upcoming = crate::global::pending(&rows)
            .filter(|r| r.entry.expected > c.now)
            .cloned()
            .collect();
        Ok(c)
    }

    pub fn signed_in(&self, acc: &Account) -> bool {
        self.logged_in.contains(&acc.key())
    }

    pub fn is_default(&self, acc: &Account) -> bool {
        view::is_default(acc, &self.hs[&acc.harness])
    }

    fn state(&self, acc: &Account) -> view::State {
        view::state(acc, self.signed_in(acc), false, self.now)
    }

    fn state_text(&self, acc: &Account) -> String {
        let s = self.state(acc);
        let text = s.label();
        match s {
            view::State::Ready => self.p.ok(&text),
            view::State::Blocked => self.p.bad(&text),
            view::State::Stale => self.p.warn(&text),
            _ => self.p.dim(&text),
        }
    }

    /// The registry without the disabled accounts: what every listing but
    /// `cswap list` shows.
    fn enabled(&self) -> Registry {
        Registry::from_accounts(
            self.reg
                .accounts
                .iter()
                .filter(|a| crate::access::enabled(a))
                .cloned()
                .collect(),
        )
    }

    /// The agents that have at least one cswap account, in their fixed order.
    fn agents(&self) -> Vec<Harness> {
        Harness::ALL
            .into_iter()
            .filter(|h| self.reg.profiles().any(|a| a.harness == *h))
            .collect()
    }

    /// The cswap account that holds the same login as `acc`, an agent's
    /// default.
    fn twin(&self, acc: &Account) -> Option<&Account> {
        manage::duplicate_of(&self.reg, acc)
    }

    fn agent_header(&self, h: Harness) -> String {
        let hs = &self.hs[&h];
        let default = match hs.start.as_str() {
            "root" => "its root login".to_string(),
            "auto" => "the best account (auto)".to_string(),
            id => self
                .reg
                .of(h)
                .find(|a| a.meta.id.to_string() == id)
                .map(|a| a.title())
                .unwrap_or_else(|| format!("{id} (missing)")),
        };
        let mut notes = vec![format!("`{}` starts on {default}", h.spec().bins[0])];
        if !manage::installed(h) {
            notes.push("not installed".to_string());
        }
        format!(
            "{}  {}",
            self.p.bold(h.name()),
            self.p.dim(&notes.join(" · "))
        )
    }
}

pub fn harness(text: &str) -> Result<Harness> {
    Harness::from_id(text)
        .with_context(|| format!("'{text}' is not an agent. Use one of: claude, codex, agy, grok"))
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

fn id_text(acc: &Account) -> String {
    if acc.is_native() {
        "0".to_string()
    } else {
        acc.meta.id.to_string()
    }
}

// ----------------------------------------------------------------------- list

pub fn account_json(c: &Ctx, acc: &Account) -> serde_json::Value {
    let snap = acc.snapshot();
    let (r, g, b) = acc.harness.spec().rgb;
    let color = format!("#{r:02x}{g:02x}{b:02x}");
    json!({
        "key": acc.key(),
        "agent": acc.harness.id(),
        // The agent's name and colour, as cswap's own screens show them, for
        // a reader with its own picture: herdr's bottom bar.
        "agent_name": acc.harness.name(),
        "color": color,
        "id": acc.meta.id,
        "name": acc.title(),
        "aliases": acc.meta.aliases,
        "email": acc.meta.identity.email,
        "plan": view::plan_text(acc, &c.local),
        "starts_here": c.is_default(acc),
        "signed_in": c.signed_in(acc),
        "state": c.state(acc).label(),
        "enabled": crate::access::enabled(acc),
        "hidden_in": crate::access::hidden_tabs(acc).iter().map(|t| t.id()).collect::<Vec<_>>(),
        "fetched_at": snap.map(|s| s.fetched_at),
        // The last try, whether it worked or not.
        "asked_at": acc.meta.refresh.last_attempt,
        "windows": snap.map(|s| view::all_windows(s).into_iter().map(|w| json!({
            "kind": w.kind,
            "label": w.label,
            "used_pct": w.used_now(c.now),
            "resets_at": w.resets_at,
            "expected_reset": crate::global::end(&c.upcoming,acc,w,c.now).and_then(|end|end.expected),
            "window_secs": w.window_secs,
        })).collect::<Vec<_>>()).unwrap_or_default(),
        "spare_resets": acc.grants(c.now).iter().map(|g| json!({
            "scope": g.scope,
            "count": g.count,
            "expires_at": g.expires_at,
        })).collect::<Vec<_>>(),
        "renews_on": acc.meta.billing.next(crate::store::today()),
        "launch": view::launch_hint(acc, c.is_default(acc)),
        "error": acc.meta.refresh.error,
    })
}

fn reset_text(end: Option<crate::global::End>, now: DateTime<Utc>) -> String {
    match end {
        Some(end) if end.at > now => format!("in {}", end.countdown(now)),
        Some(_) => "has reset".into(),
        None => String::new(),
    }
}

/// The usage of one account in a single cell: bar, percent and countdown.
fn usage_cell(c: &Ctx, acc: &Account) -> String {
    let p = &c.p;
    match acc
        .snapshot()
        .and_then(view::main_window)
        .filter(|_| c.signed_in(acc))
    {
        Some(w) => {
            let used = w.used_now(c.now);
            let reset = reset_text(crate::global::end(&c.upcoming, acc, w, c.now), c.now);
            format!(
                "{} {}  {}",
                p.bar(used, 12),
                p.severity(used, &format!("{used:>3.0}%")),
                p.dim(&fit(&reset, 12))
            )
        }
        None => {
            let text = if !c.signed_in(acc) {
                "not signed in".to_string()
            } else {
                match &acc.meta.refresh.error {
                    Some(e) => e.clone(),
                    None => "no usage yet: cswap refresh".to_string(),
                }
            };
            p.dim(&fit(&text, 31))
        }
    }
}

/// `  · not on usage, resets` after a listed account that chose to stay off
/// some dashboard pages; empty otherwise.
fn hidden_text(acc: &Account) -> String {
    let hidden = crate::access::hidden_tabs(acc);
    if hidden.is_empty() {
        return String::new();
    }
    let words: Vec<&str> = hidden.iter().map(|t| t.id()).collect();
    format!("  · not on {}", words.join(", "))
}

const NO_ACCOUNTS: &str = "No accounts yet. Add one with: cswap add <agent> <name>\n\
     Your agents' own logins are listed by: cswap defaults";

pub fn list(as_json: bool) -> Result<()> {
    let c = Ctx::with_resets()?;
    if as_json {
        let all: Vec<_> = c.reg.profiles().map(|a| account_json(&c, a)).collect();
        println!("{}", serde_json::to_string_pretty(&all)?);
        return Ok(());
    }
    if c.reg.profiles().next().is_none() {
        println!("{NO_ACCOUNTS}");
        return Ok(());
    }
    let p = &c.p;
    for (i, h) in c.agents().into_iter().enumerate() {
        if i > 0 {
            println!();
        }
        println!("{}", c.agent_header(h));
        for acc in c.reg.of(h).filter(|a| !a.is_native()) {
            let star = if c.is_default(acc) {
                p.accent("★")
            } else {
                " ".to_string()
            };
            let name = fit(&acc.title(), 18);
            println!(
                "  {star} {} {} {} {} {}  {}{}",
                p.dim(&fit_right(&id_text(acc), 2)),
                if crate::access::enabled(acc) {
                    p.bold(&name)
                } else {
                    p.dim(&name)
                },
                p.dim(&fit(acc.email(), 28)),
                fit(&view::plan_text(acc, &c.local), 10),
                usage_cell(&c, acc),
                c.state_text(acc),
                p.dim(&hidden_text(acc)),
            );
        }
    }
    println!();
    println!(
        "{}",
        p.dim("★ the default: where `cswap <agent>` starts · `cswap usage` for every limit · `cswap` alone opens the dashboard")
    );
    Ok(())
}

/// `cswap defaults`: each agent's own login.
pub fn root(as_json: bool) -> Result<()> {
    let c = Ctx::with_resets()?;
    if as_json {
        let all: Vec<_> = c
            .reg
            .roots()
            .map(|a| {
                let mut v = account_json(&c, a);
                v["same_login_as"] = json!(c.twin(a).map(|t| t.title()));
                v
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&all)?);
        return Ok(());
    }
    if c.reg.roots().next().is_none() {
        println!("No agent found. cswap looks for claude, codex, agy and grok.");
        return Ok(());
    }
    let p = &c.p;
    println!("{}", p.bold("Root logins"));
    println!(
        "  {}",
        p.dim("each agent's own login, the one it had before cswap")
    );
    for acc in c.reg.roots() {
        let h = acc.harness;
        let star = if c.is_default(acc) {
            p.accent("★")
        } else {
            " ".to_string()
        };
        let twin = match c.twin(acc) {
            Some(t) => format!("same login as {}", t.title()),
            None if c.signed_in(acc) => "no account holds this login".to_string(),
            None => String::new(),
        };
        println!(
            "  {star} {} {} {} {}  {}",
            p.bold(&fit(h.name(), 12)),
            p.dim(&fit(acc.email(), 28)),
            fit(&view::plan_text(acc, &c.local), 10),
            usage_cell(&c, acc),
            p.dim(&twin),
        );
    }
    println!();
    println!(
        "{}",
        p.dim("★ the default: where `cswap <agent>` starts · make an account from a login with: cswap add <agent> <name>")
    );
    Ok(())
}

// ------------------------------------------------------------------ local usage

pub fn usage_report(
    range: crate::usage::ledger::Range,
    by: crate::usage::ledger::Group,
    json: bool,
) -> Result<()> {
    use crate::usage::tokens::TokenKind;
    let dir = paths::usage_dir();
    let registry = Registry::load()?;
    let report = crate::usage::ledger::report(&dir, &registry, Utc::now(), range, by)?;
    crate::usage::prices::maybe_update(&dir, &report.ever_unpriced);
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    let cost = |whole: Option<f64>, priced: f64| match whole {
        Some(dollars) => format!("${dollars:.2}"),
        None if priced > 0.0 => format!("${priced:.2} priced"),
        None => "—".to_owned(),
    };
    announce_usage_gaps(report.skipped_records);
    let totals = &report.totals;
    let t = totals.tokens;
    println!("Local usage, {} through {}", report.since, report.through);
    println!(
        "{} tokens · {} API list value",
        totals.total_tokens,
        cost(totals.dollars, totals.priced_dollars)
    );
    for kind in TokenKind::ALL {
        let part = totals.by_kind.get(kind);
        let share = part.tokens as f64 / totals.total_tokens.max(1) as f64 * 100.0;
        let reasoning = match kind {
            TokenKind::Output => format!(" ({} reasoning)", t.reasoning),
            _ => String::new(),
        };
        println!(
            "{:>13} tokens   {:>14}   {share:>5.1}%  {}{reasoning}",
            part.tokens,
            cost(part.dollars, part.priced_dollars),
            kind.name(),
        );
    }
    println!(
        "Cache writes  {} (5m) · {} (1h) · {} (30m) · {} (12h) · {} (TTL unknown)",
        t.cache_write_5m,
        t.cache_write_1h,
        t.cache_write_30m,
        t.cache_write_12h,
        t.cache_write_unspecified
    );
    if !totals.unpriced_models.is_empty() {
        println!("Unpriced usage for {}", totals.unpriced_models.join(", "));
    }
    if !totals.models_dev_models.is_empty() {
        println!(
            "Priced from models.dev: {}",
            totals.models_dev_models.join(", ")
        );
    }
    if let Some(note) = crate::usage::prices::table::failure_note(&dir, Utc::now()) {
        println!("{note}");
    }
    for row in &report.rows {
        println!(
            "{:>13} tokens   {:>14}   {}",
            row.totals.total_tokens,
            cost(row.totals.dollars, row.totals.priced_dollars),
            row.label
        );
    }
    println!(
        "Activity streak  {} current / {} longest",
        report.streaks.current, report.streaks.longest
    );
    if let Some(day) = report.busiest_day {
        println!("Busiest day  {} · {} tokens", day.day, day.tokens);
    }
    Ok(())
}

fn announce_usage_gaps(skipped: u64) {
    if skipped != 0 {
        eprintln!("cswap: skipped {skipped} malformed usage records. Totals may be incomplete.");
    }
}

pub fn usage_scan() -> Result<()> {
    let scan = crate::usage::ledger::scan(&paths::usage_dir(), &Registry::load()?, true)?;
    println!(
        "Scanned {} files into {} daily rows.",
        scan.files_read, scan.daily_rows
    );
    announce_usage_gaps(scan.skipped_records);
    Ok(())
}

// ---------------------------------------------------------------------- usage

/// The keys to act on: one named account, or every signed-in login once. A
/// root login that an account also holds is answered by that account's fetch.
fn targets(c: &Ctx, account: Option<&str>) -> Result<Vec<String>> {
    match account {
        Some(sel) => Ok(vec![c.reg.find_any(sel)?.key()]),
        None => Ok(c
            .reg
            .accounts
            .iter()
            .filter(|a| c.signed_in(a) && crate::access::may_refresh_unasked(a))
            .filter(|a| refresh::carrier(&c.reg.accounts, a).is_none())
            .map(|a| a.key())
            .collect()),
    }
}

pub fn refresh_cmd(account: Option<&str>) -> Result<()> {
    let c = Ctx::load()?;
    let keys = targets(&c, account)?;
    if keys.is_empty() {
        println!("No signed-in account to refresh.");
        return Ok(());
    }
    let mut failed = 0;
    let mut broken = None;
    // herdr's bottom bar reads these lines to learn which accounts were
    // fetched (integrations/herdr/mods/cswap-status/usage.js refreshedKeys):
    // `✓` or `✗`, one space, the key, a space. Keep that start, or change
    // both; tests/cli.rs refresh_prints_a_mark_and_the_key_first holds it.
    // Each line comes as its account answers: Antigravity takes seconds, the
    // others well under one.
    let source = crate::usage::samples::SampleSource::Refresh;
    refresh::fetch_each(&keys, None, source, |key, result| {
        failed += usize::from(result.is_err());
        // Read again for each: the fetch has just saved its numbers.
        let c = match Ctx::with_resets() {
            Ok(c) => c,
            Err(e) => {
                broken = Some(e);
                return;
            }
        };
        let p = &c.p;
        let Some(acc) = c.reg.get(key) else { return };
        let name = format!("{} {}", fit(key, 10), fit(&acc.title(), 18));
        match result {
            Ok(_) => println!("{} {name} {}", p.ok("✓"), usage_cell(&c, acc)),
            Err(e) => println!("{} {name} {}", p.bad("✗"), p.warn(&e)),
        }
    });
    if let Some(e) = broken {
        return Err(e);
    }
    if failed > 0 && account.is_some() {
        bail!("the fetch failed");
    }
    Ok(())
}

pub fn usage(account: Option<&str>, refresh_first: bool) -> Result<()> {
    if refresh_first {
        let c = Ctx::load()?;
        refresh::fetch_many(
            &targets(&c, account)?,
            None,
            crate::usage::samples::SampleSource::Refresh,
        );
    }
    let c = Ctx::with_resets()?;
    let p = &c.p;
    let accounts: Vec<&Account> = match account {
        Some(sel) => vec![c.reg.find_any(sel)?],
        None => c
            .reg
            .profiles()
            .filter(|a| crate::access::enabled(a))
            .collect(),
    };
    if accounts.is_empty() {
        match c.reg.profiles().next() {
            Some(_) => println!(
                "Every account is disabled. Enable one with: cswap enable <account>\n\
                 `cswap usage <account>` still shows a disabled one."
            ),
            None => println!("{NO_ACCOUNTS}"),
        }
        return Ok(());
    }
    let starts = Starts::read(accounts.iter().copied(), c.now);
    for (i, acc) in accounts.iter().enumerate() {
        if i > 0 {
            println!();
        }
        let mut title = format!("{} · {}", acc.title(), acc.harness.name());
        let plan = view::plan_text(acc, &c.local);
        if !plan.is_empty() {
            title.push_str(&format!(" · {plan}"));
        }
        let fetched = acc
            .snapshot()
            .map(|s| format!("fetched {}", model::ago(s.fetched_at, c.now)))
            .unwrap_or_default();
        println!(
            "{}  {}  {}",
            p.bold(&title),
            c.state_text(acc),
            p.dim(&fetched)
        );

        let Some(snap) = acc.snapshot().filter(|_| c.signed_in(acc)) else {
            let text = if !c.signed_in(acc) {
                format!("not signed in: cswap login {}", acc.key())
            } else {
                match &acc.meta.refresh.error {
                    Some(e) => e.clone(),
                    None => "no usage yet: cswap refresh".to_string(),
                }
            };
            println!("  {}", p.dim(&text));
            continue;
        };
        // One line per limit, in one grid: name, bar, percent, time left.
        let label_w = if snap.quota_groups.is_empty() {
            12
        } else {
            view::GROUP_LABEL_W
        };
        for w in view::all_windows(snap) {
            let used = w.used_now(c.now);
            let end = crate::global::end(&c.upcoming, acc, w, c.now);
            let reset = reset_text(end, c.now);
            let warning = starts
                .of(acc, w, c.now)
                .and_then(|start| view::pace_warning(w, start, snap.fetched_at, end?))
                .unwrap_or_default();
            println!(
                "  {} {} {}  {} {}",
                fit(&view::limit_label(snap, w, label_w), label_w),
                p.bar(used, 24),
                p.severity(used, &format!("{used:>3.0}%")),
                fit(&reset, 11),
                p.warn(&warning)
            );
        }
        let columns = if std::io::stdout().is_terminal() {
            ratatui::crossterm::terminal::size().map_or(80, |(w, _)| usize::from(w))
        } else {
            usize::MAX
        };
        for group in snap.model_groups() {
            let text = format!("  {} · {}", group.label, group.models.join(", "));
            if crate::text::width(&text) <= columns {
                println!("{}", p.dim(&text));
            }
        }
        if let Some(text) = snap.credits.as_ref().and_then(view::credits_text) {
            println!("  {} {text}", fit("extra usage", 12));
        }
        if let Some(e) = &acc.meta.refresh.error {
            println!("  {} {}", fit("last fetch", 12), p.warn(e));
        }
    }
    Ok(())
}

// --------------------------------------------------------------------- resets

pub fn resets() -> Result<()> {
    let c = Ctx::load()?;
    let globals =
        crate::global::Book::load()?.statuses(&c.reg, &c.logged_in, &c.settings, c.now)?;
    for row in globals.iter().filter(|r| r.visible(c.now)) {
        println!("  Global reset · {}", row.line(c.now));
        if !row.entry.arrivals.is_empty() || !row.entry.unseen.is_empty() || !row.no_data.is_empty()
        {
            for line in row.account_lines(c.now) {
                println!("    {line}");
            }
        }
    }
    let p = &c.p;
    if c.reg.profiles().next().is_none() {
        println!("{NO_ACCOUNTS}");
        return Ok(());
    }
    let name = |key: &str| -> String {
        c.reg
            .get(key)
            .map(|a| format!("{} · {}", a.title(), a.harness.name()))
            .unwrap_or_else(|| key.to_string())
    };

    // One table shape for all three parts, so the columns line up. A
    // 12-hour clock needs three more cells for the date.
    let date_w = view::date_width(c.settings.clock_24h);
    // Only a spare reset has a count; the column keeps its place in all three.
    let table = |title: &str, count: bool, heads: [&str; 4], rows: &[view::Event], empty: &str| {
        println!("{}", p.bold(title));
        if rows.is_empty() {
            println!("  {}", p.dim(empty));
            return;
        }
        println!(
            "  {}",
            p.dim(&format!(
                "{} {:>5}  {} {} {} {}",
                fit("ACCOUNT", 28),
                if count { "COUNT" } else { "" },
                fit(heads[0], 12),
                fit(heads[1], 10),
                fit(heads[2], date_w),
                heads[3]
            ))
        );
        for e in rows {
            let (when, date) = match e.at {
                Some(_) => (e.countdown(c.now), e.date(c.now, c.settings.clock_24h)),
                None => ("–".to_string(), "does not expire".to_string()),
            };
            let soon = e.kind == Kind::Spare
                && e.at
                    .is_some_and(|at| at - c.now <= chrono::Duration::days(3));
            let ends = e.kind == Kind::PlanEnds;
            let when = fit(&when, 10);
            let what = fit(&e.what, 12);
            // How full the account's week is; for a renewal, its cycle.
            let last = match (e.kind, e.used) {
                (Kind::Renewal, _) => p.dim(&e.note),
                (Kind::PlanEnds, _) => p.warn(&e.note),
                (_, Some(used)) => format!(
                    "{} {}",
                    p.bar(used, 12),
                    p.severity(used, &format!("{used:>3.0}%"))
                ),
                (_, None) => p.dim("no usage yet"),
            };
            println!(
                "  {} {:>5}  {} {} {} {}",
                fit(&name(&e.key), 28),
                e.count.map(|n| n.to_string()).unwrap_or_default(),
                if e.kind == Kind::Spare {
                    p.info(&what)
                } else {
                    what
                },
                if soon || ends { p.warn(&when) } else { when },
                fit(&date, date_w),
                last
            );
        }
    };

    // A disabled account is listed by `cswap list` only.
    let on = c.enabled();
    let limits = view::limit_resets(&on, &c.logged_in, c.now, crate::global::pending(&globals));
    table(
        "Spare resets",
        true,
        ["RESET", "EXPIRES", "DATE", "USED"],
        &view::grants(&on, c.now),
        "none",
    );
    println!();
    table(
        if limits.iter().any(|e| e.what == "monthly") {
            "Weekly and monthly resets"
        } else {
            "Weekly resets"
        },
        false,
        ["RESET", "IN", "DATE", "USED"],
        &limits,
        "nothing yet: run `cswap refresh`",
    );
    println!();
    table(
        "Renewals",
        false,
        ["PLAN", "IN", "DATE", ""],
        &view::renewals(&on),
        "no renewal date is known",
    );
    println!();
    println!(
        "{}",
        p.dim(
            "cswap only shows resets. Spending one happens in the agent or on the vendor's site."
        )
    );
    Ok(())
}

// -------------------------------------------------------------------- suggest

pub fn suggest_cmd(agent: Option<&str>) -> Result<()> {
    let c = Ctx::load()?;
    let p = &c.p;
    let agents = match agent {
        Some(a) => vec![harness(a)?],
        None => c.agents(),
    };
    if agents.is_empty() {
        println!("{NO_ACCOUNTS}");
        return Ok(());
    }
    for (i, h) in agents.into_iter().enumerate() {
        if i > 0 {
            println!();
        }
        println!("{}", p.bold(h.name()));
        let accounts: Vec<&Account> = c
            .reg
            .of(h)
            .filter(|a| !a.is_native() && crate::access::may_auto_pick(a))
            .collect();
        if accounts.is_empty() {
            println!(
                "  {}",
                p.dim("no enabled account: cswap add <agent> <name>")
            );
            continue;
        }
        let ranked = suggest::rank(&accounts, &c.settings, c.now);
        let mut first = true;
        for (n, pick) in ranked.iter().enumerate() {
            let Some(acc) = c.reg.get(&pick.key) else {
                continue;
            };
            let best = pick.usable && first;
            if pick.usable {
                first = false;
            }
            // An arrow, not a star: the star marks an agent's default.
            let star = if best {
                p.accent("▸")
            } else {
                " ".to_string()
            };
            let name = fit(&acc.title(), 18);
            let why = pick.reasons.join(" · ");
            println!(
                "  {}. {star} {} {}",
                n + 1,
                if best { p.bold(&name) } else { name },
                if pick.usable { why } else { p.dim(&why) }
            );
            if best {
                println!(
                    "       {} {}",
                    p.dim("run:"),
                    p.info(&view::launch_hint(acc, c.is_default(acc)))
                );
            }
        }
    }
    Ok(())
}

// ------------------------------------------------------------------------- ps

pub fn ps(as_json: bool) -> Result<()> {
    let c = Ctx::load()?;
    let p = &c.p;
    let mut rows = Vec::new();
    for acc in &c.reg.accounts {
        for pid in c.live.get(&acc.key()).into_iter().flatten() {
            rows.push((acc, *pid, sessions::details(*pid)));
        }
    }
    if as_json {
        let all: Vec<_> = rows
            .iter()
            .map(|(acc, pid, d)| {
                json!({
                    "agent": acc.harness.id(),
                    "account": acc.key(),
                    "alias": acc.meta.label,
                    "pid": pid,
                    "cwd": d.cwd,
                    "started": d.started,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&all)?);
        return Ok(());
    }
    if rows.is_empty() {
        println!("No agent is running.");
        if !cfg!(target_os = "linux") {
            println!(
                "{}",
                p.dim("On this system only agents started through cswap are seen.")
            );
        }
        return Ok(());
    }
    println!(
        "{}",
        p.dim(&format!(
            "{} {} {} {} {}",
            fit("AGENT", 13),
            fit("ACCOUNT", 24),
            fit_right("PID", 8),
            fit("  SINCE", 11),
            "FOLDER"
        ))
    );
    for (acc, pid, d) in &rows {
        let account = format!("{} ({})", acc.title(), acc.key());
        let since = d
            .started
            .map(|t| model::ago(t, c.now))
            .unwrap_or_else(|| "–".to_string());
        let cwd = d
            .cwd
            .as_deref()
            .map(paths::tilde)
            .unwrap_or_else(|| "–".to_string());
        println!(
            "{} {} {}   {} {}",
            p.bold(&fit(acc.harness.name(), 13)),
            fit(&account, 24),
            fit_right(&pid.to_string(), 8),
            p.dim(&fit(&since, 8)),
            cwd
        );
    }
    println!();
    let agents: HashSet<Harness> = rows.iter().map(|(a, _, _)| a.harness).collect();
    println!(
        "{}",
        p.dim(&format!(
            "{} on {}",
            plural(rows.len(), "session"),
            plural(agents.len(), "agent")
        ))
    );
    Ok(())
}

// ------------------------------------------------------------------- accounts

pub fn confirm(question: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        bail!("this needs a yes: add -y to go ahead without asking");
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush().ok();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(matches!(line.trim().to_lowercase().as_str(), "y" | "yes"))
}

/// Ask for one line on the terminal.
fn ask(question: &str) -> Result<String> {
    if !std::io::stdin().is_terminal() {
        bail!("an account needs a name: cswap add <agent> <name>");
    }
    eprint!("{question} ");
    std::io::stderr().flush().ok();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

/// Check the current sign-ins, including accounts saved before cswap stored
/// both parts of a Claude or Codex login.
fn sign_in_registry(h: Harness) -> Result<Registry> {
    let mut reg = Registry::load()?;
    refresh::observe_logins(&mut reg, h);
    Ok(reg)
}

fn after_sign_in(reg: &Registry, acc: &Account) -> Result<()> {
    let p = Paint::stdout();
    let who = match acc.email() {
        "" => String::new(),
        e => format!(" as {e}"),
    };
    println!("{} {} is signed in{who}.", p.ok("✓"), acc.title());
    if let Some(other) = manage::duplicate_of(reg, acc) {
        println!(
            "{} {} holds the same login. Keep one of the two: they share one limit, \
             and one login in two places stops working when it renews.",
            p.warn("▲"),
            other.title()
        );
    }
    let hs = HarnessSettings::load(acc.harness)?;
    println!(
        "  Start it with: {}",
        p.info(&view::launch_hint(acc, view::is_default(acc, &hs)))
    );
    Ok(())
}

/// Ask where the browser of the sign-in is, unless an option said so. With
/// nobody to ask, it is this device.
fn ask_where(said: Option<SignIn>) -> Result<SignIn> {
    if let Some(how) = said {
        return Ok(how);
    }
    if !std::io::stdin().is_terminal() {
        return Ok(SignIn::Here);
    }
    let likely = SignIn::likely();
    eprintln!("Where do you want to sign in?");
    for (i, how) in SignIn::ALL.into_iter().enumerate() {
        eprintln!("  {}  {:<16}{}", i + 1, how.label(), how.detail());
    }
    let first = if likely == SignIn::Here { 1 } else { 2 };
    loop {
        eprint!("1 or 2 [{first}]: ");
        std::io::stderr().flush().ok();
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line)? == 0 {
            bail!("no answer, so nothing was changed");
        }
        match line.trim() {
            "" => return Ok(likely),
            "1" => return Ok(SignIn::Here),
            "2" => return Ok(SignIn::Remote),
            _ => {}
        }
    }
}

pub fn add(agent: &str, name: Option<&str>, how: Option<SignIn>) -> Result<()> {
    let h = harness(agent)?;
    manage::find_bin(h, &HarnessSettings::load(h)?)?;
    let name = match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => n.to_string(),
        None => ask(&format!("Name for the new {} account:", h.name()))?,
    };
    manage::check_new_name(h, &name)?;
    let how = ask_where(how)?;
    let mut acc = manage::create(h, &name)?;
    eprintln!("{}", manage::sign_in_banner(&acc, how));
    let undo = |acc: &Account| {
        let _ = manage::take_back(acc);
    };
    match manage::sign_in(&mut acc, how) {
        Ok(true) => {
            // One account per login. The agent's own default is the one
            // place the same login may also sit.
            let reg = sign_in_registry(h)?;
            let signed_in = reg.get(&acc.key()).context("the account is gone")?;
            if let Some(other) = manage::duplicate_of(&reg, signed_in) {
                let (other, who) = (other.title(), signed_in.email().to_string());
                undo(&acc);
                bail!(
                    "{other} already holds the login {who}, so '{name}' was not added. \
                     One account per login"
                );
            }
            after_sign_in(&reg, signed_in)
        }
        Ok(false) => {
            undo(&acc);
            bail!("the sign-in was not completed, so nothing was added");
        }
        Err(e) => {
            undo(&acc);
            Err(e)
        }
    }
}

pub fn login(account: &str, how: Option<SignIn>) -> Result<()> {
    let mut reg = Registry::load()?;
    let key = reg.find_any(account)?.key();
    let live = sessions::scan(&reg);
    let acc = reg.get_mut(&key).context("the account is gone")?;
    if acc.is_native() {
        bail!(
            "{key} is {}'s root login. Sign in by running `{}` itself",
            acc.harness.name(),
            acc.harness.spec().bins[0]
        );
    }
    if live.get(&key).is_some_and(|p| !p.is_empty()) {
        bail!("{key} has a session running. Close it first");
    }
    let how = ask_where(how)?;
    eprintln!("{}", manage::sign_in_banner(acc, how));
    if !manage::sign_in(acc, how)? {
        bail!("the sign-in was not completed. {key} is unchanged");
    }
    let reg = sign_in_registry(acc.harness)?;
    let acc = reg.get(&key).context("the account is gone")?;
    after_sign_in(&reg, acc)
}

pub fn remove(account: &str, yes: bool) -> Result<()> {
    let reg = Registry::load()?;
    let acc = reg.find_any(account)?;
    let live = sessions::scan(&reg);
    if acc.is_native() {
        // Let `manage::remove` say why.
        return manage::remove(acc, &live);
    }
    let who = match acc.email() {
        "" => String::new(),
        e => format!(" ({e})"),
    };
    if !yes
        && !confirm(&format!(
            "Remove {} · {}{who}? Its login is deleted; your {} data is not touched.",
            acc.key(),
            acc.title(),
            paths::tilde(&acc.harness.native_dir())
        ))?
    {
        println!("Nothing was removed.");
        return Ok(());
    }
    manage::remove(acc, &live)?;
    println!("{} removed.", acc.key());
    Ok(())
}

pub fn rename(account: &str, name: &str) -> Result<()> {
    let mut reg = Registry::load()?;
    let key = reg.find_any(account)?.key();
    let acc = reg.get_mut(&key).context("the account is gone")?;
    manage::rename(acc, name)?;
    println!(
        "{key} is now '{}'. Use it as: {} --cswap={}",
        acc.title(),
        acc.harness.spec().bins[0],
        acc.title()
    );
    Ok(())
}

/// Show an account's aliases, replace them, or clear them.
pub fn alias(account: &str, aliases: &[String], clear: bool) -> Result<()> {
    let mut reg = Registry::load()?;
    let key = reg.find_any(account)?.key();
    let acc = reg.get_mut(&key).context("the account is gone")?;
    if clear || !aliases.is_empty() {
        manage::set_aliases(acc, aliases)?;
    }
    match acc.meta.aliases.as_slice() {
        [] => println!(
            "{} has no alias. Its name is all it answers to.",
            acc.title()
        ),
        list => println!("{} also answers to: {}", acc.title(), list.join(", ")),
    }
    Ok(())
}

/// `cswap enable` and `cswap disable`.
pub fn enable_cmd(account: &str, on: bool) -> Result<()> {
    let mut reg = Registry::load()?;
    let key = reg.find_any(account)?.key();
    let acc = reg.get_mut(&key).context("the account is gone")?;
    let done = manage::set_enabled(acc, on)?;
    let who = format!("{key} ({})", acc.title());
    match (done.unchanged, on) {
        (true, true) => println!("{who} is already enabled."),
        (true, false) => println!("{who} is already disabled."),
        (false, true) => println!("{who} is enabled."),
        (false, false) => println!(
            "{who} is disabled: cswap never picks, launches or refreshes it by itself, \
             and the dashboard lists it on the Accounts page only. Agents running on it go on."
        ),
    }
    if let Some(note) = done.note(acc.harness) {
        println!("{note}");
    }
    Ok(())
}

/// The pages named on the command line: their names, or `all`.
fn tabs(words: &[String]) -> Result<Vec<crate::access::Tab>> {
    use crate::access::Tab;
    let mut out = Vec::new();
    let mut all = false;
    // Every word is checked, `all` or not, so a typo is never let through.
    for word in words {
        if word.trim().eq_ignore_ascii_case("all") {
            all = true;
            continue;
        }
        let tab = Tab::named(word).with_context(|| {
            format!("'{word}' is not a page: use overview, analytics, usage, resets or all")
        })?;
        if !out.contains(&tab) {
            out.push(tab);
        }
    }
    if all {
        return Ok(Tab::ALL.to_vec());
    }
    if out.is_empty() {
        bail!("name a page: overview, analytics, usage, resets or all");
    }
    Ok(out)
}

/// `cswap show` and `cswap hide`: which dashboard pages list an account.
pub fn show_cmd(account: &str, pages: &[String], show: bool) -> Result<()> {
    let tabs = tabs(pages)?;
    let mut reg = Registry::load()?;
    let key = reg.find_any(account)?.key();
    let acc = reg.get_mut(&key).context("the account is gone")?;
    manage::set_shown(acc, &tabs, show)?;
    let who = format!("{key} ({})", acc.title());
    let hidden = crate::access::hidden_tabs(acc);
    let shown: Vec<&str> = crate::access::Tab::ALL
        .iter()
        .filter(|t| !hidden.contains(t))
        .map(|t| t.id())
        .collect();
    match shown.as_slice() {
        [] => println!("{who} is on no dashboard page but Accounts."),
        s if s.len() == crate::access::Tab::ALL.len() => {
            println!("{who} is on every dashboard page.")
        }
        s => println!("{who} is on {} (and Accounts).", s.join(", ")),
    }
    if !crate::access::enabled(acc) {
        println!(
            "It is disabled, so only the Accounts page lists it until you run: cswap enable {key}"
        );
    }
    Ok(())
}

/// `cswap use`: an agent's default, the account a launch that names none starts on.
pub fn use_cmd(agent: &str, account: Option<&str>) -> Result<()> {
    let h = harness(agent)?;
    let bin = h.spec().bins[0];
    let describe = |value: &str| -> Result<String> {
        Ok(match value {
            "root" => format!("{}'s root login", h.name()),
            "auto" => "the best account at every launch (auto)".to_string(),
            id => {
                let reg = Registry::load()?;
                let found = reg.of(h).find(|a| a.meta.id.to_string() == id);
                let text = match found {
                    Some(a) => format!("{} ({})", a.title(), a.key()),
                    None => format!("account {id}, which no longer exists"),
                };
                text
            }
        })
    };
    match account {
        None => {
            let (hs, note) = manage::settings_healed(&Registry::load()?, h)?;
            if let Some(note) = note {
                println!("{note}");
            }
            println!("`{bin}` starts on {}.", describe(&hs.start)?);
            println!(
                "Change it with: cswap use {} <account | root | auto>",
                h.id()
            );
        }
        Some(sel) => {
            let value = manage::set_start(h, sel)?;
            println!("`{bin}` now starts on {}.", describe(&value)?);
        }
    }
    Ok(())
}

// ----------------------------------------------------------------------- sync

pub fn sync_cmd(account: Option<&str>, repair: bool, check_only: bool) -> Result<()> {
    let mut reg = Registry::load()?;
    let live = sessions::scan(&reg);
    let keys: Vec<String> = match account {
        Some(sel) => {
            let acc = reg.find_any(sel)?;
            if acc.is_native() {
                bail!(
                    "{} is {}'s own login: it uses {} directly and has nothing to sync",
                    acc.key(),
                    acc.harness.name(),
                    paths::tilde(&acc.harness.native_dir())
                );
            }
            vec![acc.key()]
        }
        // A disabled account is synced only when named, as the dashboard does.
        None => reg
            .accounts
            .iter()
            .filter(|a| !a.is_native() && crate::access::enabled(a))
            .map(|a| a.key())
            .collect(),
    };
    if keys.is_empty() {
        if reg.profiles().next().is_some() {
            println!("Every account is disabled, so nothing to sync. Name one to sync it anyway: cswap sync <account>");
        } else {
            println!("No cswap accounts yet, so nothing to sync. Add one with: cswap add <agent>");
        }
        return Ok(());
    }
    let p = Paint::stdout();
    let mut left_shadowed = 0;
    for key in keys {
        let acc = reg.get_mut(&key).context("the account is gone")?;
        let h = acc.harness;
        let hs = HarnessSettings::load(h)?;
        let mut parked = None;
        let report = if check_only {
            sync::check_account(acc, &hs)?
        } else {
            let mut report = sync::sync_account(acc, &hs)?;
            if repair && report.count(State::Shadowed) > 0 {
                if live.get(&key).is_some_and(|p| !p.is_empty()) {
                    println!(
                        "{} {key} has a session running; close it before a repair.",
                        p.warn("▲")
                    );
                } else {
                    parked = sync::repair(h, &key, &acc.config_dir(), &hs.sync.exclude)?;
                    report = sync::check_account(acc, &hs)?;
                }
            }
            HarnessSettings::update(h, |s| s.sync.last_synced = Some(Utc::now()))?;
            report
        };
        let shadowed = report.names(State::Shadowed);
        let mark = if report.clean() {
            p.ok("✓")
        } else if shadowed.is_empty() {
            p.info("○")
        } else {
            p.warn("▲")
        };
        let mut parts = vec![
            format!("{} linked", report.count(State::Linked)),
            format!("{} private", report.count(State::Private)),
        ];
        if report.pending() > 0 {
            parts.push(format!("{} to link", report.pending()));
        }
        println!(
            "{mark} {} {}  {}  {}",
            fit(&key, 10),
            fit(&acc.title(), 18),
            parts.join(" · "),
            p.dim(&format!("→ {}", paths::tilde(&h.native_dir())))
        );
        if let Some(dir) = parked {
            println!("    moved the shadowing files to {}", paths::tilde(&dir));
        }
        if !shadowed.is_empty() {
            left_shadowed += shadowed.len();
            println!(
                "    {} {}",
                p.warn("keeps its own copy of:"),
                shadowed.join(", ")
            );
        }
    }
    if left_shadowed > 0 {
        println!();
        println!(
            "A real file sits where a link belongs, so that part is not shared. `cswap sync --repair`\nmoves such files to ~/.cswap/parked/ and relinks. Nothing is deleted or merged."
        );
    }
    Ok(())
}

// --------------------------------------------------------------------- doctor

pub fn doctor() -> Result<bool> {
    let c = Ctx::load()?;
    let p = &c.p;
    let checks = health::run(&c.reg, &c.live);
    let mut group = String::new();
    for check in &checks {
        if check.group != group {
            if !group.is_empty() {
                println!();
            }
            println!("{}", p.bold(&check.group));
            group = check.group.clone();
        }
        let mark = match check.level {
            Level::Ok => p.ok("✓"),
            Level::Info => p.dim("·"),
            Level::Warn => p.warn("▲"),
            Level::Bad => p.bad("✗"),
        };
        println!("  {mark} {}", check.title);
        if !check.detail.is_empty() && check.level >= Level::Warn {
            println!("      {}", p.dim(&check.detail));
        }
    }
    println!();
    let worst = health::worst(&checks);
    let n = health::attention(&checks);
    match worst {
        Level::Bad => println!(
            "{}",
            p.bad(&format!("{} to fix or look at.", plural(n, "thing")))
        ),
        Level::Warn => println!("{}", p.warn(&format!("{} to look at.", plural(n, "thing")))),
        _ => println!("{}", p.ok("All clear.")),
    }
    Ok(worst != Level::Bad)
}

// ---------------------------------------------------------------------- start

/// `cswap start`: ask for the agent, then the account, then become it.
pub fn start(default_only: bool, agent: Option<&str>, args: Vec<String>) -> Result<()> {
    let reg = Registry::load()?;
    let h = match agent {
        Some(a) => harness(a)?,
        None => match picker::pick_harness(&reg)? {
            Some(h) => h,
            None => return Ok(()),
        },
    };
    let mut argv = Vec::new();
    if !default_only {
        // With a single account there is nothing to ask.
        let n = reg
            .of(h)
            .filter(|a| crate::access::may_auto_pick(a))
            .count();
        if n > 1 {
            let settings = Settings::load()?;
            match picker::pick(&reg, h, &settings)? {
                Some(key) => {
                    let acc = reg.get(&key).context("the account is gone")?;
                    argv.push(format!("--cswap={}", acc.key()));
                }
                None => return Ok(()),
            }
        }
    }
    argv.extend(args);
    wrap::run(h, argv)
}

// ----------------------------------------------------------------- shell-init

pub fn shell_init(shell: &str) -> Result<()> {
    let settings = Settings::load()?;
    // A function for every agent this shell wraps that is installed: the
    // ones on its list, and the ones with a PATH shim, which cover every
    // shell.
    let agents: Vec<Harness> = shell::wrapped(&settings, shell, |h| {
        HarnessSettings::load(h).map(|s| s.wrapped).unwrap_or(true)
    })
    .into_iter()
    .filter(|h| manage::installed(*h))
    .collect();
    print!("{}", shell::init_text(shell, &agents)?);
    // With shims on, their folder goes first again after the rc file's own
    // changes to PATH.
    print!("{}", crate::shim::init_text(shell, &settings));
    Ok(())
}

/// One line per agent: whether a bare launch reaches cswap from here.
fn shim_lines(p: &Paint, agents: &[Harness]) {
    use crate::shim::State;
    for h in agents {
        let bin = h.spec().bins[0];
        match crate::shim::state(*h) {
            State::Active => println!("  {} {bin} runs through cswap from here", p.ok("✓")),
            State::Broken => println!(
                "  {} {bin}: its shim is missing or leads to another cswap. Run: cswap shims on",
                p.warn("▲")
            ),
            State::Shadowed(first) => println!(
                "  {} {bin}: {} comes first on PATH here, so a bare `{bin}` skips cswap",
                p.warn("▲"),
                paths::tilde(&first)
            ),
            State::OffPath => println!(
                "  {} {bin}: {} is not on PATH here yet",
                p.warn("▲"),
                paths::tilde(&crate::shim::dir())
            ),
        }
    }
}

/// One line per agent: what herdr itself starts for its bare name. False when
/// herdr answers and any of them is not cswap. Silent when herdr is not here.
fn herdr_lines(p: &Paint, agents: &[Harness]) -> bool {
    let mut ok = true;
    for (h, first, ours) in crate::shim::seen_by_herdr(agents).unwrap_or_default() {
        let bin = h.spec().bins[0];
        if ours {
            println!("  {} herdr starts a bare {bin} through cswap", p.ok("✓"));
            continue;
        }
        ok = false;
        match first {
            Some(first) => println!(
                "  {} herdr still starts {} for a bare {bin}: it keeps the PATH it started with",
                p.warn("▲"),
                paths::tilde(&first)
            ),
            None => println!("  {} herdr finds no {bin} at all", p.warn("▲")),
        }
    }
    ok
}

/// What has to happen before a new PATH is seen, said once.
fn shim_when(p: &Paint) {
    println!(
        "{}",
        p.dim("A new terminal sees it at once when its shell loads cswap, and every program after your next login.")
    );
    println!(
        "{}",
        p.dim("herdr keeps the PATH it started with. To give it the new one now, with its programs kept running:")
    );
    println!("{}", p.dim("  cswap herdr path --fix"));
    println!(
        "{}",
        p.dim("or, in a terminal outside herdr: hc server restart --fresh")
    );
}

/// `cswap shims`: where the PATH shims stand.
pub fn shims_status() -> Result<bool> {
    let p = Paint::stdout();
    let settings = Settings::load()?;
    if !crate::shim::supported() {
        println!("PATH shims are for Linux and macOS. On Windows, use the shell integration.");
        return Ok(true);
    }
    let agents = crate::shim::chosen(&settings);
    if agents.is_empty() {
        println!("PATH shims are off.");
        println!(
            "{}",
            p.dim("With them on, an agent started by any program (herdr, a script) goes through cswap, not only one typed in a shell.")
        );
        println!("{}", p.dim("Turn them on with: cswap shims on"));
        return Ok(true);
    }
    println!(
        "PATH shims are on: {} in {}",
        agents
            .iter()
            .map(|h| h.spec().bins[0])
            .collect::<Vec<_>>()
            .join(", "),
        paths::tilde(&crate::shim::dir())
    );
    shim_lines(&p, &agents);
    let mut ok = agents
        .iter()
        .all(|h| crate::shim::state(*h) == crate::shim::State::Active);
    ok &= herdr_lines(&p, &agents);
    if !ok {
        shim_when(&p);
    }
    Ok(ok)
}

/// `cswap shims on [agents…]`: every installed agent when none is named.
pub fn shims_on(names: &[String]) -> Result<()> {
    let p = Paint::stdout();
    let agents: Vec<Harness> = if names.is_empty() {
        Harness::ALL
            .into_iter()
            .filter(|h| manage::installed(*h))
            .collect()
    } else {
        let mut out = Vec::new();
        for name in names {
            let h = harness(name)?;
            if !out.contains(&h) {
                out.push(h);
            }
        }
        out
    };
    if agents.is_empty() {
        bail!("no agent is installed, so there is nothing to make a shim for");
    }
    let saved = crate::shim::set(&agents)?;
    println!(
        "PATH shims are on for {}.",
        agents
            .iter()
            .map(|h| h.spec().bins[0])
            .collect::<Vec<_>>()
            .join(", ")
    );
    for file in &saved.added_to {
        println!("Added the PATH line to {}.", paths::tilde(file));
    }
    shim_lines(&p, &agents);
    herdr_lines(&p, &agents);
    shim_when(&p);
    println!(
        "{}",
        p.dim("These agents now run through cswap in every shell, so their per-shell choice in Settings > Shell is locked. The lists are kept.")
    );
    println!("{}", p.dim("Undo all of it with: cswap shims off"));
    Ok(())
}

/// `cswap shims off`: the links, the folder and the PATH lines go.
pub fn shims_off() -> Result<()> {
    let saved = crate::shim::set(&[])?;
    println!("PATH shims are off. The links are removed.");
    for file in &saved.removed_from {
        println!("Took the PATH line out of {}.", paths::tilde(file));
    }
    println!(
        "{}",
        Paint::stdout().dim("Programs that are already running keep the PATH they have; a shim that is gone is skipped, so the real agent starts.")
    );
    Ok(())
}

/// `cswap uninstall`: undo what cswap wrote outside its own folder, and say
/// what is left. The logins and the binary are the user's to delete.
pub fn uninstall(yes: bool) -> Result<()> {
    let p = Paint::stdout();
    if !yes
        && !confirm("Remove the background usage service, the herdr login service, cswap's PATH shims, shell and login lines, and skill links?")?
    {
        println!("Nothing was changed.");
        return Ok(());
    }
    let service_error = match crate::usage::service::off() {
        Ok(true) => {
            println!("Background usage service: removed.");
            None
        }
        Ok(false) => None,
        Err(e) => Some(e),
    };
    let herdr_service_error = match crate::herdr_service::unit::off() {
        Ok(true) => {
            println!("herdr login service: removed.");
            None
        }
        Ok(false) => None,
        Err(e) => Some(e),
    };
    if crate::shim::supported() {
        let saved = crate::shim::set(&[])?;
        println!("PATH shims: removed.");
        for file in &saved.removed_from {
            println!("  took the PATH line out of {}", paths::tilde(file));
        }
    }
    for name in shell::KNOWN {
        if shell::remove_line(name)? {
            if let Some(rc) = shell::rc_file(name) {
                println!(
                    "Shell integration: took the cswap line out of {}",
                    paths::tilde(&rc)
                );
            }
        }
    }
    Settings::update(|s| s.shells.clear())?;
    for link in crate::skill::remove()? {
        println!("cswap skill: removed the link {}", paths::tilde(&link));
    }

    println!();
    println!(
        "{}",
        p.bold("Left for you, because cswap cannot undo them:")
    );
    let exe = std::env::current_exe().ok();
    if let Some(exe) = &exe {
        println!("  the binary          rm {}", paths::tilde(exe));
    }
    println!(
        "  accounts and logins rm -rf {}",
        paths::tilde(&paths::root())
    );
    println!(
        "{}",
        p.dim("      That folder holds every account's login. Sign in to what you still need first, with the agent itself.")
    );
    if matches!(
        crate::integration::state(),
        crate::integration::State::Installed { .. }
    ) {
        let home = paths::tilde(&crate::integration::herdr_home());
        println!("  the herdr layout    switch herdr to another layout, then:");
        println!("                      rm -r {home}/layouts/cswap.* {home}/mods/cswap-*");
    }
    println!(
        "{}",
        p.dim("Open terminals keep the wrappers until they are closed. The agents' own folders were never changed.")
    );
    if let Some(error) = service_error {
        return Err(error.context("could not fully remove the background usage service"));
    }
    if let Some(error) = herdr_service_error {
        return Err(error.context("could not fully remove the herdr login service"));
    }
    Ok(())
}

// ---------------------------------------------------------------- instructions

fn instruction_agent(text: &str) -> Result<Harness> {
    let h = harness(text)?;
    if instructions::file_name(h).is_none() {
        bail!(
            "{} has no instruction file of its own: it reads Claude Code's ~/.claude/CLAUDE.md.",
            h.name()
        );
    }
    Ok(h)
}

fn instructions_done(done: &instructions::Done) {
    let p = Paint::stdout();
    for dir in &done.created {
        println!("  made {}", paths::tilde(dir));
    }
    for h in &done.linked {
        if let Some(path) = instructions::agent_file(*h) {
            println!(
                "{} {} reads the main file: {} → {}",
                p.ok("✓"),
                h.name(),
                paths::tilde(&path),
                paths::tilde(&instructions::main_file())
            );
        }
    }
    for (from, to) in &done.parked {
        println!("  kept {} as {}", paths::tilde(from), paths::tilde(to));
    }
    for h in &done.skipped {
        println!(
            "{} {} is left as it is: its own copy is newer than the main file. Keep that text with `cswap instructions take {}`, or drop it with `cswap instructions repair {}`.",
            p.warn("▲"),
            h.name(),
            h.id(),
            h.id()
        );
    }
    if done.accounts > 0 {
        println!(
            "  synced {} account{}",
            done.accounts,
            if done.accounts == 1 { "" } else { "s" }
        );
    }
}

/// Link every agent in one go: the main file, missing folders and links.
pub fn instructions_sync() -> Result<()> {
    let done = instructions::sync_all()?;
    match &done.made {
        Some(instructions::Source::Backup) => println!(
            "Restored {} from {}.",
            paths::tilde(&instructions::main_file()),
            paths::tilde(&instructions::backup_file())
        ),
        Some(instructions::Source::Agent(from)) => println!(
            "Made {} from {}, with a backup copy beside it.",
            paths::tilde(&instructions::main_file()),
            paths::tilde(from)
        ),
        None => {}
    }
    if done.made.is_none() && done.linked.is_empty() && done.skipped.is_empty() {
        println!("Every agent reads the main file. Nothing to do.");
    }
    instructions_done(&done);
    Ok(())
}

/// The main file and who reads it. Brings the backup copy up to date.
pub fn instructions_status() -> Result<()> {
    let reg = Registry::load()?;
    instructions::refresh_backup()?;
    let s = instructions::status(&reg);
    let p = Paint::stdout();
    let main = instructions::main_file();
    let Some(m) = &s.main else {
        println!("No main instructions file yet. Each agent reads its own:");
        for a in &s.agents {
            let Some(path) = &a.path else { continue };
            let what = match fs::symlink_metadata(path) {
                Ok(md) if md.file_type().is_symlink() => fs::read_link(path)
                    .map(|t| format!("→ {}", paths::tilde(&t)))
                    .unwrap_or_default(),
                Ok(md) => instructions::size(md.len()),
                Err(_) => "none".to_string(),
            };
            println!(
                "  {} {}  {}",
                fit(a.harness.name(), 12),
                paths::tilde(path),
                p.dim(&what)
            );
        }
        match instructions::default_source() {
            Some(from) => println!(
                "\nSet up with: cswap instructions sync   (starts from {}, and links every agent)",
                paths::tilde(&from)
            ),
            None => println!("\nSet up with: cswap instructions setup --from <file>"),
        }
        return Ok(());
    };
    let changed = m
        .modified
        .map(|t| format!(" · changed {}", model::ago(t.into(), Utc::now())))
        .unwrap_or_default();
    println!(
        "{} {}  {}{changed}",
        p.bold("Main instructions"),
        paths::tilde(&main),
        instructions::size(m.size)
    );
    let (near, budget) = instructions::codex_budget(m.size);
    println!(
        "  {}",
        if near {
            p.warn(&budget)
        } else {
            p.dim(&budget)
        }
    );
    if s.backup {
        println!(
            "  {}",
            p.dim(&format!(
                "backup copy {}",
                paths::tilde(&instructions::backup_file())
            ))
        );
    }
    println!();
    for a in &s.agents {
        let (mark, note) = match (a.state, a.share) {
            (instructions::State::FollowsClaude, _) => (p.dim("·"), String::new()),
            (instructions::State::NoAgent, _) => (p.dim("·"), String::new()),
            (instructions::State::NoFolder, _) => (
                p.dim("○"),
                p.dim(&format!(
                    "  make its folder and link it: cswap instructions share {} --create",
                    a.harness.id()
                )),
            ),
            (instructions::State::Linked, true) => (p.ok("✓"), String::new()),
            (_, false) => (p.dim("○"), p.dim("  keeps its own (share with: cswap instructions share ") + &p.dim(&format!("{})", a.harness.id()))),
            (instructions::State::Copy { newer: true, .. }, true) => (
                p.warn("▲"),
                format!(
                    "  newer than the main file: cswap instructions take {} keeps it, repair puts the link back",
                    a.harness.id()
                ),
            ),
            (_, true) => (
                p.warn("▲"),
                format!("  cswap instructions repair {}", a.harness.id()),
            ),
        };
        let path = a.path.as_deref().map(paths::tilde).unwrap_or_default();
        println!(
            "{mark} {} {}  {}{note}",
            fit(a.harness.name(), 12),
            fit(&path, 22),
            a.state.word()
        );
    }
    let linked = s
        .accounts
        .iter()
        .filter(|a| a.state == instructions::State::Linked)
        .count();
    if !s.accounts.is_empty() {
        println!(
            "\n{} of {} accounts read it through their agent's file.",
            linked,
            s.accounts.len()
        );
        for a in s
            .accounts
            .iter()
            .filter(|a| a.state != instructions::State::Linked)
        {
            println!(
                "  {} {} {}: {}  (cswap sync {} --repair)",
                p.warn("▲"),
                fit(&a.key, 10),
                a.title,
                a.state.word(),
                a.key
            );
        }
    }
    let n = s.sync_count();
    if n > 0 {
        println!(
            "\nLink {} at once with: cswap instructions sync",
            if n == 1 {
                "the one agent that does not read it".to_string()
            } else {
                format!("the {n} agents that do not read it")
            }
        );
    }
    Ok(())
}

pub fn instructions_setup(from: Option<&Path>) -> Result<()> {
    let from = match from {
        Some(f) => f.to_path_buf(),
        None => instructions::default_source().context(
            "no agent has an instruction file to start from. Name one: cswap instructions setup --from <file>",
        )?,
    };
    let done = instructions::setup(&from)?;
    println!(
        "Made {} from {}, with a backup copy beside it.",
        paths::tilde(&instructions::main_file()),
        paths::tilde(&from)
    );
    instructions_done(&done);
    Ok(())
}

pub fn instructions_share(agent: &str, create: bool) -> Result<()> {
    let done = instructions::share(instruction_agent(agent)?, create)?;
    instructions_done(&done);
    Ok(())
}

pub fn instructions_unshare(agent: &str) -> Result<()> {
    let h = instruction_agent(agent)?;
    instructions::unshare(h)?;
    if let Some(path) = instructions::agent_file(h) {
        println!(
            "{} keeps a copy of its own now: {}. Changes to the main file no longer reach it.",
            h.name(),
            paths::tilde(&path)
        );
    }
    Ok(())
}

pub fn instructions_repair(agent: Option<&str>) -> Result<()> {
    let only = agent.map(instruction_agent).transpose()?;
    let done = instructions::repair(only)?;
    if done.linked.is_empty() {
        println!("Every sharing agent reads the main file. Nothing to repair.");
    }
    instructions_done(&done);
    Ok(())
}

pub fn instructions_take(agent: &str) -> Result<()> {
    let h = instruction_agent(agent)?;
    let done = instructions::take(h)?;
    println!(
        "{}'s copy is the main file now. The old main file is kept.",
        h.name()
    );
    instructions_done(&done);
    Ok(())
}

/// `cswap instructions section`: where cswap's own block stands.
pub fn instructions_section_status() -> Result<()> {
    let Some(text) = instructions::try_read_main()? else {
        println!(
            "There is no main instructions file yet. Set it up first: cswap instructions sync"
        );
        return Ok(());
    };
    match instructions::section_state(&text)? {
        instructions::Section::Off => {
            println!("The cswap section is off: cswap writes nothing into the main file.");
            println!("Turning it on adds this block at the end of the main file:\n");
            print!("{}", instructions::section_text());
            println!("\nTurn it on with: cswap instructions section on");
        }
        instructions::Section::On { current: true } => {
            println!("The cswap section is on and up to date.");
            println!("Take it out with: cswap instructions section off");
        }
        instructions::Section::On { current: false } => {
            println!("The cswap section is on, from another cswap version.");
            println!("Bring it up to date with: cswap instructions section update");
        }
    }
    Ok(())
}

/// `cswap instructions section on|off|update`.
pub fn instructions_section(on: bool, update_only: bool) -> Result<()> {
    let done = if update_only {
        instructions::update_section()?
    } else {
        instructions::set_section(on)?
    };
    let main = paths::tilde(&instructions::main_file());
    match (done.unchanged, on) {
        (true, true) => println!("The cswap section in {main} is up to date. Nothing to do."),
        (true, false) => println!("{main} has no cswap section. Nothing to do."),
        (false, true) => println!("The cswap section is in {main}, between its markers."),
        (false, false) => println!("Took the cswap section out of {main}."),
    }
    if let Some(kept) = done.parked {
        println!("  kept the file as it was in {}", paths::tilde(&kept));
    }
    Ok(())
}

pub fn instructions_restore() -> Result<()> {
    instructions::restore()?;
    println!(
        "Restored {} from {}.",
        paths::tilde(&instructions::main_file()),
        paths::tilde(&instructions::backup_file())
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_are_named_by_id_binary_or_product() {
        assert_eq!(harness("claude").unwrap(), Harness::Claude);
        assert_eq!(harness("agy").unwrap(), Harness::Agy);
        assert_eq!(harness("antigravity").unwrap(), Harness::Agy);
        assert!(harness("vim").is_err());
    }

    /// A grok account with a plan and a stored 0% week, as a list shows it.
    fn grok_with_usage(sb: &crate::testutil::Sandbox) -> Account {
        use crate::model::{Snapshot, Window, WindowKind};
        sb.native(Harness::Grok);
        let mut acc = manage::create(Harness::Grok, "sid").unwrap();
        acc.update(|m| {
            m.plan = Some("SuperGrok".into());
            m.refresh.data = Some(Snapshot::new(vec![Window {
                kind: WindowKind::Weekly,
                label: "week".into(),
                used_pct: 0.0,
                resets_at: Some(Utc::now() + chrono::Duration::days(3)),
                window_secs: Some(604_800),
            }]));
        })
        .unwrap();
        acc
    }

    #[test]
    fn the_list_calls_an_account_signed_out_exactly_when_a_launch_does() {
        let sb = crate::testutil::Sandbox::new();
        let acc = grok_with_usage(&sb);
        // No login on disk: the launch check and the list agree, and the
        // stored usage and plan do not make it look ready.
        let c = Ctx::load().unwrap();
        let listed = c.reg.get(&acc.key()).unwrap();
        assert!(!listed.signed_in());
        assert_eq!(c.state(listed), view::State::SignedOut);
        assert_eq!(c.state_text(listed), "signed out");
        assert!(usage_cell(&c, listed).contains("not signed in"));
        // Signed in: ready, with its usage.
        sb.login(&acc);
        let c = Ctx::load().unwrap();
        let listed = c.reg.get(&acc.key()).unwrap();
        assert!(listed.signed_in());
        assert_eq!(c.state(listed), view::State::Ready);
        assert!(usage_cell(&c, listed).contains('%'));
    }

    #[test]
    fn plural_adds_an_s_only_when_needed() {
        assert_eq!(plural(1, "session"), "1 session");
        assert_eq!(plural(3, "session"), "3 sessions");
        assert_eq!(plural(0, "x"), "0 xs");
    }
}
