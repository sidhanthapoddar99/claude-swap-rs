//! `cswap setup`: the guided part of an install. Both installers run it once
//! the binary is in place, so the steps live here, in one place.
//!
//! It asks a few questions, each with a recommended answer, and changes only
//! what was agreed to:
//! 1. the shells: one line in each rc file, so typed agents go through cswap;
//! 2. agents that are missing: each vendor's own installer;
//! 3. PATH shims, recommended when herdr is on the machine;
//! 4. the cswap skill, linked into each installed agent's skills folder;
//! 5. the background quota sampler.
//!
//! It ends with what changed and the one command that undoes it.
//! `--yes` takes every recommended answer; `--server` does the same and
//! leaves out what only makes sense with a screen.

use anyhow::{bail, Result};
use std::io::{IsTerminal, Write};
use std::path::PathBuf;

use crate::agent_install::{self, Outcome, Plan};
use crate::harness::Harness;
use crate::store::Settings;
use crate::text::Paint;
use crate::{manage, paths, shell, shim, skill};

#[derive(Debug, Default)]
pub struct Options {
    /// Take every recommended answer without asking.
    pub yes: bool,
    /// `yes`, for a machine with no screen: no dashboard hints.
    pub server: bool,
    /// Leave the shells' rc files alone.
    pub no_shell: bool,
    /// Agents to install when missing, named on the command line.
    pub agents: Vec<String>,
    /// PowerShell's profile, from the Windows installer.
    pub profile: Option<PathBuf>,
}

/// How questions are answered: by the person, or by taking the default.
struct Asker {
    auto: bool,
}

impl Asker {
    fn yes_no(&self, question: &str, default: bool) -> Result<bool> {
        let hint = if default { "[Y/n]" } else { "[y/N]" };
        if self.auto {
            eprintln!("{question} {hint} {}", if default { "yes" } else { "no" });
            return Ok(default);
        }
        let reply = self.line(&format!("{question} {hint}"))?;
        Ok(match reply.to_lowercase().as_str() {
            "" => default,
            r => r.starts_with('y'),
        })
    }

    fn line(&self, question: &str) -> Result<String> {
        eprint!("{question} ");
        std::io::stderr().flush().ok();
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        Ok(line.trim().to_string())
    }
}

pub fn run(o: Options) -> Result<()> {
    let auto = o.yes || o.server;
    if !auto && !std::io::stdin().is_terminal() {
        bail!(
            "cswap setup asks a few questions, and there is no terminal to ask in. Run it in a terminal, or add --yes to take every recommended answer"
        );
    }
    let ask = Asker { auto };
    let p = Paint::stdout();
    let mut wanted: Vec<Harness> = Vec::new();
    for raw in o
        .agents
        .iter()
        .flat_map(|list| list.split(','))
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let h = crate::cli::harness(raw)?;
        if !wanted.contains(&h) {
            wanted.push(h);
        }
    }
    if let Some(profile) = &o.profile {
        let profile = profile.clone();
        Settings::update(|s| s.powershell_profile = Some(profile))?;
    }
    println!(
        "{}",
        p.bold(&format!("cswap {} setup", env!("CARGO_PKG_VERSION")))
    );

    let mut changed: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut wired = false;
    if !o.no_shell {
        wired = shells(&ask, &p, &mut changed)?;
    }
    let installed = agents(&ask, &p, &wanted, &mut changed)?;
    shims(&ask, &p, &mut changed)?;
    skills(&ask, &p, &mut changed, &mut notes)?;
    usage_service(&ask, &p, &mut changed, &mut notes)?;
    summary(&p, &o, &changed, &notes, wired, installed);
    Ok(())
}

/// The shells to offer: the login shell, and every shell whose rc file is
/// there. PowerShell only when its profile is known.
fn shell_offers() -> Vec<(&'static str, PathBuf)> {
    let mine = shell::canon(&shell::current());
    shell::KNOWN
        .into_iter()
        .filter(|name| !(cfg!(windows) && *name != "powershell"))
        .filter_map(|name| {
            let rc = shell::rc_file(name)?;
            let offered = name == "powershell" || rc.is_file() || mine == Some(name);
            offered.then_some((name, rc))
        })
        .collect()
}

fn shells(ask: &Asker, p: &Paint, changed: &mut Vec<String>) -> Result<bool> {
    println!();
    println!("{}", p.bold("Shells"));
    let offers = shell_offers();
    if offers.is_empty() {
        if cfg!(windows) {
            println!("  No PowerShell profile path is known yet. Add this line to your PowerShell profile:");
            println!("    {}", shell::line("powershell"));
        } else {
            println!("  No shell rc file found. Start agents as `cswap claude` and so on.");
        }
        return Ok(false);
    }
    let mut todo = Vec::new();
    for (name, rc) in offers {
        if shell::loaded(name) == Some(true) {
            println!(
                "  {} {name} loads cswap already ({})",
                p.ok("✓"),
                paths::tilde(&rc)
            );
        } else {
            todo.push((name, rc));
        }
    }
    if todo.is_empty() {
        return Ok(false);
    }
    println!("  With it, `claude`, `codex`, `agy` and `grok` typed in a shell run through cswap.");
    let names: Vec<&str> = todo.iter().map(|(n, _)| *n).collect();
    let files: Vec<String> = todo.iter().map(|(_, rc)| paths::tilde(rc)).collect();
    println!("  One line goes at the end of {}.", files.join(", "));
    if !ask.yes_no(&format!("Wire {}?", names.join(" and ")), true)? {
        println!("  Left alone. Add it later in the dashboard: Settings > Shell.");
        return Ok(false);
    }
    let mut wired = false;
    for (name, _) in todo {
        let saved = shell::wire(name)?;
        if let Some(rc) = saved.added_to {
            println!(
                "  {} {name}: added the cswap line to {}",
                p.ok("✓"),
                paths::tilde(&rc)
            );
            changed.push(format!("added the cswap line to {}", paths::tilde(&rc)));
            wired = true;
        }
        if let Some(line) = saved.by_hand {
            println!("  {} {name}: add this line yourself: {line}", p.warn("▲"));
        }
    }
    Ok(wired)
}

/// Offer the missing agents. Returns whether any was installed.
fn agents(ask: &Asker, p: &Paint, wanted: &[Harness], changed: &mut Vec<String>) -> Result<bool> {
    println!();
    println!("{}", p.bold("Agents"));
    let missing: Vec<Harness> = Harness::ALL
        .into_iter()
        .filter(|h| !manage::installed(*h))
        .collect();
    for h in Harness::ALL {
        if !missing.contains(&h) {
            println!("  {} {} is installed", p.ok("✓"), h.name());
        }
    }
    for h in wanted {
        if !missing.contains(h) {
            println!(
                "  {} is installed already; update it with: cswap install-agent {}",
                h.name(),
                h.id()
            );
        }
    }
    if missing.is_empty() {
        return Ok(false);
    }
    println!("  Not installed, with the vendor's own installer for each:");
    for h in &missing {
        println!(
            "    {} {}",
            p.bold(&crate::text::fit(h.id(), 7)),
            agent_install::command_text(*h, &Plan::Install)
        );
    }
    let chosen: Vec<Harness> = if !wanted.is_empty() {
        missing
            .iter()
            .copied()
            .filter(|h| wanted.contains(h))
            .collect()
    } else if ask.auto {
        let ids: Vec<&str> = missing.iter().map(|h| h.id()).collect();
        println!(
            "  None is installed without being named. Name them with: --agents {}",
            ids.join(",")
        );
        Vec::new()
    } else {
        let reply = ask.line(
            "Install any? Type their names (such as: claude codex), or press Enter for none:",
        )?;
        let mut out = Vec::new();
        for word in reply.split([' ', ',']).filter(|w| !w.is_empty()) {
            match Harness::from_id(word) {
                Some(h) if missing.contains(&h) => {
                    if !out.contains(&h) {
                        out.push(h);
                    }
                }
                Some(h) => println!("  {} is installed already.", h.name()),
                None => println!("  '{word}' is not an agent; skipped."),
            }
        }
        out
    };
    let mut any = false;
    for h in chosen {
        let cmd = agent_install::command_text(h, &Plan::Install);
        println!();
        if !wanted.is_empty() && !ask.auto {
            println!("  {}'s official installer: {cmd}", h.name());
            if !ask.yes_no(&format!("Install {} now?", h.name()), true)? {
                println!("  Skipped {}.", h.name());
                continue;
            }
        } else {
            println!("  Installing {}: {cmd}", h.name());
        }
        let outcome = agent_install::check(h, agent_install::run(h, &Plan::Install));
        let line = agent_install::outcome_text(h, &outcome);
        match outcome {
            Outcome::Ready(v) => {
                println!("  {} {line}", p.ok("✓"));
                changed.push(format!("installed {} ({v})", h.name()));
                any = true;
            }
            Outcome::NotOnPath => {
                println!("  {} {line}", p.warn("▲"));
                changed.push(format!("installed {}", h.name()));
                any = true;
            }
            Outcome::Failed(_) => println!("  {} {line}", p.bad("✗")),
        }
    }
    Ok(any)
}

fn shims(ask: &Asker, p: &Paint, changed: &mut Vec<String>) -> Result<()> {
    if !shim::supported() {
        return Ok(());
    }
    println!();
    println!("{}", p.bold("PATH shims"));
    let settings = Settings::load()?;
    let on = shim::chosen(&settings);
    if !on.is_empty() {
        if !shim::needs_setup(&on) {
            println!("  {} PATH shims are on", p.ok("✓"));
            return Ok(());
        }
        if !ask.yes_no("Repair the existing PATH shims?", true)? {
            return Ok(());
        }
        shim::set(&on)?;
        changed.push("repaired PATH shims".into());
        return Ok(());
    }
    let installed: Vec<Harness> = Harness::ALL
        .into_iter()
        .filter(|h| manage::installed(*h))
        .collect();
    if installed.is_empty() {
        println!("  No agent is installed yet. Turn them on later with: cswap shims on");
        return Ok(());
    }
    let herdr = crate::integration::herdr_found();
    println!(
        "  Agents that other programs start (herdr, scripts) go through cswap only with shims."
    );
    if herdr {
        println!("  herdr is here, so they are recommended.");
    }
    if !ask.yes_no("Turn them on?", herdr)? {
        println!("  Left off. Turn them on later with: cswap shims on");
        return Ok(());
    }
    let saved = shim::set(&installed)?;
    let bins: Vec<&str> = installed.iter().map(|h| h.spec().bins[0]).collect();
    println!(
        "  {} shims for {} in {}",
        p.ok("✓"),
        bins.join(", "),
        paths::tilde(&shim::dir())
    );
    changed.push(format!(
        "made PATH shims for {} in {}",
        bins.join(", "),
        paths::tilde(&shim::dir())
    ));
    for file in saved.added_to {
        changed.push(format!("added the PATH line to {}", paths::tilde(&file)));
    }
    Ok(())
}

fn skills(
    ask: &Asker,
    p: &Paint,
    changed: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Result<()> {
    println!();
    println!("{}", p.bold("cswap skill"));
    let free: Vec<skill::Target> = skill::targets()
        .into_iter()
        .filter(|t| skill::state(t) == skill::State::Free)
        .collect();
    if free.is_empty() {
        let linked = skill::targets()
            .iter()
            .any(|t| skill::state(t) == skill::State::Linked);
        if linked {
            match skill::refresh_copy() {
                Ok(_) => println!("  {} linked already", p.ok("✓")),
                Err(err) => {
                    println!(
                        "  {} could not refresh the cswap skill: {err:#}",
                        p.bad("✗")
                    );
                    notes.push(format!("cswap skill was not refreshed: {err:#}"));
                }
            }
        } else {
            println!("  No agent is installed to give it to. Later: cswap skill install");
        }
        return Ok(());
    }
    println!("  It teaches your agents when and how to use cswap. A link in each skills folder:");
    for t in &free {
        println!("    {}  for {}", paths::tilde(&t.link()), t.names());
    }
    if !ask.yes_no("Link it?", true)? {
        println!("  Left alone. Later: cswap skill install");
        return Ok(());
    }
    match skill::install() {
        Ok(done) => {
            for l in done.linked {
                println!("  {} linked {}", p.ok("✓"), paths::tilde(&l));
                changed.push(format!("linked the cswap skill at {}", paths::tilde(&l)));
            }
            for (l, s) in done.left {
                println!("  {} {}: {}", p.warn("▲"), paths::tilde(&l), s.word());
            }
        }
        Err(err) => {
            println!("  {} could not link the cswap skill: {err:#}", p.bad("✗"));
            notes.push(format!(
                "cswap skill was not linked: {err:#} (retry later with: cswap skill install)"
            ));
        }
    }
    Ok(())
}

fn usage_service(
    ask: &Asker,
    p: &Paint,
    changed: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Result<()> {
    use crate::usage::service;

    println!();
    println!("{}", p.bold("Background usage"));
    let enabled = service::enabled().unwrap_or(false);
    if enabled && service::extension_changed().is_ok_and(|changed| changed.is_some()) {
        println!("  {} already enabled", p.ok("✓"));
        return Ok(());
    }
    println!("  Collects quota samples even with the dashboard closed.");
    let prompt = if enabled { "Repair it?" } else { "Turn it on?" };
    if ask.yes_no(prompt, true)? {
        match service::on() {
            Ok(()) => {
                println!("  {} background usage enabled", p.ok("✓"));
                changed.push("enabled background usage sampling".into());
            }
            Err(e) => notes.push(format!("Could not enable background usage sampling: {e:#}")),
        }
    }
    Ok(())
}

fn summary(
    p: &Paint,
    o: &Options,
    changed: &[String],
    notes: &[String],
    wired: bool,
    installed: bool,
) {
    println!();
    if changed.is_empty() {
        println!("{}", p.bold("Nothing needed changing."));
    } else {
        println!("{}", p.bold("What changed"));
        for c in changed {
            println!("  {c}");
        }
        println!();
        println!("Undo all of it, except installed agents, with: cswap uninstall");
        if installed {
            println!(
                "{}",
                p.dim("Agents stay installed; remove one with its vendor's own steps.")
            );
        }
    }
    if !notes.is_empty() {
        println!();
        println!("{}", p.warn("Needs attention"));
        for n in notes {
            println!("  {n}");
        }
    }
    if wired {
        println!("Open a new terminal to pick up the shell changes.");
    }
    println!();
    println!("{}", p.bold("Next"));
    if !o.server {
        println!("  cswap                   open the dashboard");
    }
    println!("  cswap add claude work   add a second Claude account named work");
    println!("  cswap list              every account and its state");
    println!("  cswap -h                every command");
}
