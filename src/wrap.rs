//! The wrapper: `cswap claude …`, `cswap codex …`, and so on.
//!
//! Everything the user types goes to the agent untouched, except the flags
//! cswap keeps for itself and removes:
//!
//! - `--cswap` alone opens a picker.
//! - `--cswap=<account>` picks the account: a name, a number, an email,
//!   `root` (also `native`), or `auto`. A comma-separated list is an order of
//!   preference: the first one that can start a session now is used.
//!
//! `cswap --native <agent> [args…]` is `cswap <agent> --cswap=root [args…]`.
//!
//! Without a flag the account is, in order: `$CSWAP_<HARNESS>` (set for
//! everything started inside a wrapped session, or by hand for one terminal),
//! then the harness's default from the settings. A sub-agent that herdr
//! starts gets the login environment, so it starts on the default too,
//! whatever account the agent that asked for it runs on.
//!
//! A Claude launch that resumes a conversation Claude binds to another
//! account goes to that account instead, unless the account was named with
//! `--cswap=` or picked: Claude would otherwise stop to ask, and answering
//! makes a copy. `claude --resume <id>` typed by a script, through cswap's
//! PATH shim, is such a launch.
//!
//! cswap then `exec`s the real binary, so signals, exit codes and the terminal
//! are the agent's own. Nothing here touches the network.

use anyhow::{bail, Context, Result};
use chrono::Utc;
use std::io::IsTerminal;
use std::process::Command;

use crate::harness::Harness;
use crate::store::{Account, HarnessSettings, Registry, Settings};
use crate::sync::State;
use crate::{manage, model, picker, platform, sessions, suggest};

/// cswap's own launch flags and what each does. The command-line help and
/// the dashboard's Help page both print this list.
pub const FLAGS: [(&str, &str); 3] = [
    ("--cswap", "pick the account from a list"),
    (
        "--cswap=<account>",
        "run on this account: a name, an alias, a number, root or auto",
    ),
    ("--cswap=a,b,c", "the first of these that is free right now"),
];

/// The plain-word spellings of the root login, for the command-line help
/// only: the dashboard calls it root and nothing else.
pub const NATIVE_FLAGS: [(&str, &str); 1] = [("--cswap=native", "the same as --cswap=root")];

/// `cswap --native <agent> [args…]`: the agent on its own login. None when
/// the words do not start with `--native`; an error when no agent follows.
pub fn native_form(args: &[String]) -> Option<Result<(Harness, Vec<String>)>> {
    let (first, rest) = args.split_first()?;
    if first != "--native" {
        return None;
    }
    let found = rest
        .split_first()
        .and_then(|(agent, rest)| Some((Harness::from_id(agent)?, rest)));
    Some(match found {
        // The flag goes first, so a `--cswap=` typed after it still wins, as
        // the last flag always does.
        Some((h, rest)) => Ok((
            h,
            std::iter::once("--cswap=root".to_string())
                .chain(rest.iter().cloned())
                .collect(),
        )),
        None => Err(anyhow::anyhow!(
            "`--native` needs an agent: cswap --native <agent> [args…], where <agent> is one of {}",
            Harness::ALL.map(|h| h.spec().bins[0]).join(", ")
        )),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selector {
    /// One or more accounts, in order of preference.
    Named(Vec<String>),
    Auto,
    Select,
}

fn selector(value: &str) -> Selector {
    match value.trim().to_lowercase().as_str() {
        "auto" => Selector::Auto,
        "select" | "" => Selector::Select,
        _ => Selector::Named(
            value
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
        ),
    }
}

/// Take cswap's own flags out of the argument list. Everything after a bare
/// `--` belongs to the agent, whatever it looks like. The last flag wins.
pub fn split_args(args: Vec<String>) -> (Option<Selector>, Vec<String>) {
    let mut sel = None;
    let mut rest = Vec::with_capacity(args.len());
    let mut literal = false;
    for arg in args {
        if literal {
            rest.push(arg);
        } else if arg == "--" {
            literal = true;
            rest.push(arg);
        } else if arg == "--cswap" {
            sel = Some(Selector::Select);
        } else if let Some(value) = arg.strip_prefix("--cswap=") {
            sel = Some(selector(value));
        } else {
            rest.push(arg);
        }
    }
    (sel, rest)
}

/// How the account for this launch was decided, for the one-line notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Via {
    Flag,
    Env,
    Default,
    Auto,
    Picker,
    /// The account that owns the conversation the launch resumes.
    Owner,
}

fn usable(acc: &Account, settings: &Settings) -> bool {
    suggest::rank(&[acc], settings, Utc::now())
        .first()
        .is_some_and(|p| p.usable)
}

fn pick_auto<'a>(
    reg: &'a Registry,
    h: Harness,
    settings: &Settings,
) -> Result<(&'a Account, String)> {
    // A disabled account is never picked, not even as the least bad.
    let accounts: Vec<&Account> = reg
        .of(h)
        .filter(|a| crate::access::may_auto_pick(a))
        .collect();
    if accounts.is_empty() {
        bail!("no enabled {} account to pick from", h.name());
    }
    let ranked = suggest::rank(&accounts, settings, Utc::now());
    let top = ranked.first().expect("not empty");
    let acc = reg.get(&top.key).expect("ranked from the registry");
    let note = if top.usable {
        top.headline.clone()
    } else {
        format!("nothing is free right now; least bad: {}", top.headline)
    };
    Ok((acc, note))
}

fn resolve<'a>(
    reg: &'a Registry,
    h: Harness,
    sel: &Selector,
    settings: &Settings,
) -> Result<(&'a Account, Option<String>)> {
    match sel {
        Selector::Auto => pick_auto(reg, h, settings).map(|(a, n)| (a, Some(n))),
        Selector::Select => {
            let key = picker::pick(reg, h, settings)?.context("nothing selected")?;
            let acc = reg.get(&key).context("picked account vanished")?;
            crate::access::check_launch(acc)?;
            Ok((acc, None))
        }
        Selector::Named(names) => {
            let mut found = Vec::new();
            let mut unreadable = None;
            for name in names {
                match reg.find(h, name) {
                    Ok(account) => found.push(account),
                    Err(error) if error.is::<crate::store::UnreadableAccount>() => {
                        unreadable.get_or_insert(error);
                    }
                    Err(error) => return Err(error),
                }
            }
            let Some(&first) = found.first() else {
                return Err(
                    unreadable.unwrap_or_else(|| anyhow::anyhow!("`--cswap=` needs an account"))
                );
            };
            // A disabled account in a list is passed over. Named alone, or
            // with only disabled ones, the launch is refused.
            let found: Vec<&Account> = found
                .into_iter()
                .filter(|a| crate::access::may_auto_pick(a))
                .collect();
            let Some(&first) = found.first() else {
                return Err(anyhow::anyhow!("{}", crate::access::refusal(first)));
            };
            if found.len() == 1 {
                return Ok((first, None));
            }
            match found.iter().find(|a| usable(a, settings)) {
                Some(a) => Ok((a, None)),
                None => Ok((
                    first,
                    Some("none of the listed accounts is free; using the first".to_string()),
                )),
            }
        }
    }
}

/// Dim one-line notice on stderr: which account this launch runs on.
fn announce(acc: &Account, via: Via, note: Option<&str>, settings: &Settings) {
    let now = Utc::now();
    let mut parts = vec![format!("{} #{}", acc.harness.id(), acc.meta.id)];
    let title = acc.title();
    if title != acc.key() {
        parts.push(title.clone());
    }
    if !acc.email().is_empty() && acc.email() != title {
        parts.push(acc.email().to_string());
    }
    if let Some(w) = acc.snapshot().and_then(|s| s.weekly()) {
        let mut text = format!("{} {:.0}%", w.period(), w.used_now(now));
        if let Some(t) = w.resets_at.filter(|t| *t > now) {
            text.push_str(&format!(
                ", resets {}",
                model::landing(t, settings.clock_24h)
            ));
        }
        parts.push(text);
    }
    let how = match via {
        Via::Flag => "",
        Via::Env => " (this terminal)",
        Via::Default => " (default)",
        Via::Auto => " (auto)",
        Via::Picker => "",
        Via::Owner => " (its conversation's account)",
    };
    let line = format!("cswap ▸ {}{how}", parts.join(" · "));
    let color = std::env::var_os("NO_COLOR").is_none();
    let (dim, reset) = if color {
        ("\x1b[2m", "\x1b[0m")
    } else {
        ("", "")
    };
    eprintln!("{dim}{line}{reset}");
    if let Some(note) = note {
        eprintln!("{dim}        {note}{reset}");
    }
}

/// What a launch does on a cswap account that is not signed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignedOut {
    /// Start the agent anyway: its own sign-in runs and writes the login into
    /// the account's config dir, as `cswap login` does.
    SignIn,
    /// Stop and say what to run.
    Refuse,
}

/// Start a signed-out account only when a person is there to answer its
/// sign-in: stdin and stderr are both terminals. An agent, a script or a
/// resume path gets the refusal.
pub fn on_signed_out(stdin_tty: bool, stderr_tty: bool) -> SignedOut {
    if stdin_tty && stderr_tty {
        SignedOut::SignIn
    } else {
        SignedOut::Refuse
    }
}

/// `cswap <harness> [args…]`: decide the account and become the agent.
pub fn run(h: Harness, args: Vec<String>) -> Result<()> {
    let (flag, mut rest) = split_args(args);
    let mut hs = HarnessSettings::load(h)?;
    crate::harness::launch::restore_defaults(&mut hs, &mut rest);
    let env_var = format!("CSWAP_{}", h.id().to_uppercase());
    let from_env = std::env::var(&env_var)
        .ok()
        .filter(|v| !v.trim().is_empty());

    let (sel, via) = match (flag, from_env) {
        (Some(Selector::Auto), _) => (Selector::Auto, Via::Auto),
        (Some(Selector::Select), _) => (Selector::Select, Via::Picker),
        (Some(s), _) => (s, Via::Flag),
        (None, Some(v)) => (selector(&v), Via::Env),
        (None, None) => (Selector::Select, Via::Default),
    };

    let settings = Settings::load()?;
    let reg = Registry::load()?;
    if let Ok((healed, Some(note))) = manage::settings_healed(&reg, h) {
        eprintln!("cswap: {note}");
        hs.start = healed.start;
    }
    // A command about the program itself, such as `codex update`: no account
    // is involved, and the program looks for its installation in its own
    // home. So it runs there, whatever account was named.
    if let Some(native) = rest
        .first()
        .filter(|first| h.spec().own_args.contains(&first.as_str()))
        .and_then(|_| reg.of(h).find(|a| a.is_native()))
    {
        return launch(
            native.clone(),
            &hs,
            &rest,
            Via::Default,
            None,
            &settings,
            SignedOut::Refuse,
        )
        .map(|never| match never {});
    }
    // Nothing named an account: not a flag, not the picker, not a pin.
    let unnamed = via == Via::Default;
    // Nothing was named: the agent's default.
    let (sel, via) = match (sel, via) {
        (_, Via::Default) => default_selector(&hs),
        named => named,
    };
    let (acc, note) = resolve_or_root(&reg, h, &sel, via, &settings)?;
    // A conversation Claude binds to another account resumes there, unless
    // something named the account (`--cswap=`, the picker, `CSWAP_CLAUDE`):
    // only the default or an automatic start gives way. The native login is
    // read as it is now, as every other owner check reads it.
    let mut owners = reg.clone();
    let (acc, via, note) = match resumed(h, &rest).filter(|_| unnamed) {
        Some(id) => {
            crate::view::native_claude_ids(&mut owners);
            // The account chosen, as it is signed in now too.
            let wanted = owners.get(&acc.key()).unwrap_or(acc);
            match crate::claude_owner::owner_instead(&owners, id, wanted, Account::signed_in) {
                Some(owner) => (
                    owner,
                    Via::Owner,
                    Some(format!(
                        "the conversation belongs to {}, so it resumes there",
                        owner.title()
                    )),
                ),
                None => (acc, via, note),
            }
        }
        None => (acc, via, note),
    };
    let signed_out = on_signed_out(
        std::io::stdin().is_terminal(),
        std::io::stderr().is_terminal(),
    );
    launch(
        acc.clone(),
        &hs,
        &rest,
        via,
        note.as_deref(),
        &settings,
        signed_out,
    )
    .map(|never| match never {})
}

/// The agent's default from its settings: `auto`, or the account it names.
fn default_selector(hs: &HarnessSettings) -> (Selector, Via) {
    match hs.start.as_str() {
        "auto" => (Selector::Auto, Via::Auto),
        other => (Selector::Named(vec![other.to_string()]), Via::Default),
    }
}

/// Resolve `sel`. A stored default or pin that no longer resolves (the
/// account was removed by hand) must not lock the user out of the agent, so
/// it falls back to the agent's root login, with a line on stderr.
fn resolve_or_root<'a>(
    reg: &'a Registry,
    h: Harness,
    sel: &Selector,
    via: Via,
    settings: &Settings,
) -> Result<(&'a Account, Option<String>)> {
    match resolve(reg, h, sel, settings) {
        Ok(found) => Ok(found),
        Err(e)
            if matches!(via, Via::Default | Via::Env)
                && !e.is::<crate::store::UnreadableAccount>() =>
        {
            let native = reg
                .of(h)
                .find(|a| a.is_native())
                .with_context(|| format!("{e:#}"))?;
            eprintln!("cswap: {e:#}; using {}'s root login", h.spec().bins[0]);
            Ok((native, None))
        }
        Err(e) => Err(e),
    }
}

/// The account a plain `cswap <agent>` would start on, decided without asking
/// anyone and without changing anything: this terminal's pin
/// (`$CSWAP_<AGENT>`), else the agent's default, else its root login. A pin
/// that asks for the picker counts as no pin, since nobody is asked here.
pub fn unasked_account(reg: &Registry, h: Harness, settings: &Settings) -> Result<Account> {
    let hs = HarnessSettings::load(h)?;
    let pin = std::env::var(format!("CSWAP_{}", h.id().to_uppercase()))
        .ok()
        .map(|v| selector(&v))
        .filter(|s| *s != Selector::Select);
    let (sel, via) = match pin {
        Some(sel) => (sel, Via::Env),
        None => default_selector(&hs),
    };
    resolve_or_root(reg, h, &sel, via, settings).map(|(acc, _)| acc.clone())
}

/// The conversation a Claude launch resumes by id: `--resume <id>`,
/// `--resume=<id>` or `-r <id>`, before any bare `--`.
fn resumed(h: Harness, args: &[String]) -> Option<&str> {
    if h != Harness::Claude {
        return None;
    }
    let mut found = None;
    let mut words = args.iter().take_while(|a| *a != "--");
    while let Some(word) = words.next() {
        if let Some(id) = word.strip_prefix("--resume=") {
            found = Some(id);
        } else if word == "--resume" || word == "-r" {
            found = words.next().map(String::as_str);
        }
    }
    found.filter(|id| sessions::is_id(id))
}

/// Launch `acc` directly with `args` in-process, without re-parsing `--cswap`
/// flags. Used by `herdr_sleep` so every pre-exec check (binary, login, sync,
/// settings) fails inside the sleeper and preserves any queued wake message.
/// A signed-out account is refused: nobody waits at a sleeper's sign-in.
pub fn launch_account(acc: Account, mut args: Vec<String>) -> Result<std::convert::Infallible> {
    let mut hs = HarnessSettings::load(acc.harness)?;
    crate::harness::launch::restore_defaults(&mut hs, &mut args);
    let settings = Settings::load()?;
    launch(
        acc,
        &hs,
        &args,
        Via::Flag,
        None,
        &settings,
        SignedOut::Refuse,
    )
}

/// The one line said about a signed-out account: the warning when it starts,
/// the refusal when it does not. Both name `cswap login` and the agent's own
/// login.
fn signed_out_text(acc: &Account, signed_out: SignedOut) -> String {
    let (key, title, bin) = (acc.key(), acc.title(), acc.harness.spec().bins[0]);
    match signed_out {
        SignedOut::SignIn => format!(
            "{key} ({title}) is not signed in; starting it so you can sign in. \
             (cswap login {key} does the same; cswap --native {bin} uses {bin}'s own login.)"
        ),
        SignedOut::Refuse => format!(
            "{key} ({title}) is not signed in. Run: cswap login {key}, \
             or use {bin}'s own login: cswap --native {bin}"
        ),
    }
}

fn launch(
    mut acc: Account,
    hs: &HarnessSettings,
    args: &[String],
    via: Via,
    note: Option<&str>,
    settings: &Settings,
    signed_out: SignedOut,
) -> Result<std::convert::Infallible> {
    let h = acc.harness;
    // Every start goes through here, a sleeper's wake included: a disabled
    // account never starts, whatever ran on it before.
    crate::access::check_launch(&acc)?;
    let bin = manage::find_bin(h, hs)?;
    if !acc.is_native() {
        if !h.wrappable() {
            bail!("{} cannot run on a cswap account", h.name());
        }
        let report = manage::prepare(&mut acc, hs)?;
        let shadowed = report.names(State::Shadowed);
        if !shadowed.is_empty() {
            eprintln!(
                "cswap: {} keeps its own copy of: {}",
                acc.key(),
                shadowed.join(", ")
            );
            eprintln!(
                "cswap: what the agent writes there is not shared. See `cswap sync`, fix with `cswap sync --repair`."
            );
        }
        if !acc.signed_in() {
            // The agent's own sign-in writes into the account's config dir,
            // the same dir and environment `cswap login` gives it.
            match signed_out {
                SignedOut::SignIn => eprintln!("cswap: {}", signed_out_text(&acc, signed_out)),
                SignedOut::Refuse => bail!("{}", signed_out_text(&acc, signed_out)),
            }
        }
        h.harden(&acc.config_dir());
        // Best effort: a launch must not fail because a timestamp did not save.
        let _ = acc.update(|m| m.last_used = Some(Utc::now()));
    }
    // A notice only when a person is watching and cswap chose something other
    // than the agent's default login.
    let quiet = acc.is_native() && matches!(via, Via::Default);
    if hs.announce && !quiet && std::io::stderr().is_terminal() {
        announce(&acc, via, note, settings);
    }
    // With a PATH shim, `claude` on PATH is cswap. A wrapper of the user's
    // that runs `claude` from PATH would then come straight back here, for
    // ever. Count the returns and stop.
    let now = crate::shim::now_ms();
    let depth = crate::shim::guard_depth(now);
    if depth >= crate::shim::GUARD_LIMIT {
        bail!(
            "{} keeps starting cswap again, {} times in a row, so it is not the real {}: \
             it runs `{}` from PATH, which is cswap's shim. Point cswap at the real binary \
             (CSWAP_{}_BIN, or Settings > Harness), or turn the shims off: cswap shims off",
            bin.display(),
            depth,
            h.name(),
            h.spec().bins[0],
            h.id().to_uppercase()
        );
    }
    let mut cmd = Command::new(&bin);
    manage::apply_env(&mut cmd, &acc);
    cmd.env(crate::shim::GUARD, format!("{}:{now}", depth + 1));
    crate::harness::launch::apply(&mut cmd, &acc, hs, args)?;
    if let Some(id) = resumed(h, args) {
        // Best effort: Claude says itself when it does not find it.
        let _ = crate::claude_owner::reach(&acc.config_dir(), id, &std::env::current_dir()?);
    }
    sessions::register(&acc, &cmd);
    platform::become_program(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_resumed_conversation_is_read_from_claudes_own_flags() {
        let id = "8aed1181-175f-4ca4-a9a8-a9f192f76a2e";
        let other = "3ea5d3ba-3796-4dcd-8252-9b6e5a22568f";
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let of = |h, a: &[&str]| resumed(h, &args(a)).map(str::to_string);
        assert_eq!(
            of(Harness::Claude, &["--model", "opus", "--resume", id]),
            Some(id.into())
        );
        assert_eq!(
            of(Harness::Claude, &[&format!("--resume={id}")]),
            Some(id.into())
        );
        assert_eq!(
            of(Harness::Claude, &["-r", id, "--resume", other]),
            Some(other.into())
        );
        // A prompt after `--`, a search word, nothing to resume, another agent.
        assert_eq!(of(Harness::Claude, &["--", "--resume", id]), None);
        assert_eq!(of(Harness::Claude, &["--resume", "the bug"]), None);
        assert_eq!(of(Harness::Claude, &["--resume"]), None);
        assert_eq!(of(Harness::Codex, &["--resume", id]), None);
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn cswap_flags_are_removed_and_everything_else_is_kept_in_order() {
        let (sel, rest) = split_args(s(&["-r", "--cswap=2", "--model", "opus"]));
        assert_eq!(sel, Some(Selector::Named(s(&["2"]))));
        assert_eq!(rest, s(&["-r", "--model", "opus"]));
    }

    #[test]
    fn select_auto_and_preference_lists() {
        // The flag alone asks, and the rest still goes to the agent.
        let (sel, rest) = split_args(s(&["--cswap", "-r"]));
        assert_eq!((sel, rest), (Some(Selector::Select), s(&["-r"])));
        // After a bare `--` it is the agent's.
        assert_eq!(split_args(s(&["--", "--cswap"])).0, None);
        assert_eq!(split_args(s(&["--cswap=select"])).0, Some(Selector::Select));
        assert_eq!(split_args(s(&["--cswap=auto"])).0, Some(Selector::Auto));
        // Only the documented flags are cswap's. Anything else is the agent's.
        let (sel, rest) = split_args(s(&["--cswap-auto", "--cswapx=1"]));
        assert_eq!(sel, None);
        // The picker's old flag is gone: it goes to the agent like any other.
        assert_eq!(split_args(s(&["--cswap-select"])).0, None);
        assert_eq!(rest, s(&["--cswap-auto", "--cswapx=1"]));
        assert_eq!(
            split_args(s(&["--cswap=work, 3,default"])).0,
            Some(Selector::Named(s(&["work", "3", "default"])))
        );
    }

    #[test]
    fn nothing_after_a_bare_double_dash_is_ours() {
        let (sel, rest) = split_args(s(&["-p", "--", "--cswap=2"]));
        assert_eq!(sel, None);
        assert_eq!(rest, s(&["-p", "--", "--cswap=2"]));
    }

    #[test]
    fn a_signed_out_account_starts_only_when_a_person_is_at_the_terminal() {
        assert_eq!(on_signed_out(true, true), SignedOut::SignIn);
        // Piped input, or stderr captured by a program: nobody to sign in.
        assert_eq!(on_signed_out(false, true), SignedOut::Refuse);
        assert_eq!(on_signed_out(true, false), SignedOut::Refuse);
        assert_eq!(on_signed_out(false, false), SignedOut::Refuse);
    }

    #[test]
    fn a_refused_launch_names_the_sign_in_and_the_agents_own_login() {
        let sb = crate::testutil::Sandbox::new();
        sb.native(Harness::Grok);
        let bin = sb.root().join("grok");
        std::fs::write(&bin, "").unwrap();
        std::env::set_var("CSWAP_GROK_BIN", &bin);
        let acc = crate::manage::create(Harness::Grok, "sid").unwrap();
        // The sleeper's path refuses whatever the terminal is.
        let err = launch_account(acc.clone(), Vec::new()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "grok-1 (sid) is not signed in. Run: cswap login grok-1, \
             or use grok's own login: cswap --native grok"
        );
        assert_eq!(
            signed_out_text(&acc, SignedOut::SignIn),
            "grok-1 (sid) is not signed in; starting it so you can sign in. \
             (cswap login grok-1 does the same; cswap --native grok uses grok's own login.)"
        );
        std::env::remove_var("CSWAP_GROK_BIN");
    }

    #[test]
    fn native_is_a_plain_word_for_the_agents_own_login() {
        let sb = crate::testutil::Sandbox::new();
        sb.native(Harness::Grok);
        crate::manage::create(Harness::Grok, "sid").unwrap();
        let reg = Registry::load().unwrap();
        let settings = Settings::load().unwrap();
        for word in ["--cswap=native", "--cswap=NATIVE", "--cswap=root"] {
            let sel = split_args(s(&[word])).0.unwrap();
            let (acc, _) = resolve(&reg, Harness::Grok, &sel, &settings).unwrap();
            assert!(acc.is_native(), "{word}");
        }
    }

    #[test]
    fn cswap_native_agent_is_the_agent_with_the_root_flag() {
        let (h, args) = native_form(&s(&["--native", "grok", "-p", "hi"]))
            .unwrap()
            .unwrap();
        assert_eq!(h, Harness::Grok);
        assert_eq!(args, s(&["--cswap=root", "-p", "hi"]));
        assert_eq!(split_args(args).0, Some(Selector::Named(s(&["root"]))));
        // Any of the agent's names works.
        assert_eq!(
            native_form(&s(&["--native", "antigravity"]))
                .unwrap()
                .unwrap(),
            (Harness::Agy, s(&["--cswap=root"]))
        );
        // A flag typed after it still wins, as the last flag always does.
        let (_, args) = native_form(&s(&["--native", "claude", "--cswap=2"]))
            .unwrap()
            .unwrap();
        assert_eq!(split_args(args).0, Some(Selector::Named(s(&["2"]))));
        // No agent, or not an agent: an error that says the form.
        for words in [&["--native"][..], &["--native", "vim"]] {
            let err = native_form(&s(words)).unwrap().unwrap_err().to_string();
            assert!(err.contains("cswap --native <agent>"), "{err}");
        }
        // Not this form: left to the other parsers.
        assert!(native_form(&s(&["grok", "--native"])).is_none());
        assert!(native_form(&s(&["list"])).is_none());
        assert!(native_form(&[]).is_none());
    }

    #[test]
    fn the_last_flag_wins_and_lookalikes_pass_through() {
        let (sel, rest) = split_args(s(&["--cswap=1", "--cswapper", "--cswap=2"]));
        assert_eq!(sel, Some(Selector::Named(s(&["2"]))));
        assert_eq!(rest, s(&["--cswapper"]));
    }

    #[test]
    fn a_disabled_account_is_refused_by_name_and_never_picked() {
        let sb = crate::testutil::Sandbox::new();
        sb.native(Harness::Grok);
        let mut a = crate::manage::create(Harness::Grok, "a").unwrap();
        let b = crate::manage::create(Harness::Grok, "b").unwrap();
        sb.login(&a);
        sb.login(&b);
        crate::manage::set_enabled(&mut a, false).unwrap();
        let reg = Registry::load().unwrap();
        let settings = Settings::load().unwrap();
        let named = |words: &[&str]| Selector::Named(s(words));
        // By name: refused, with the way back.
        let err = resolve(&reg, Harness::Grok, &named(&["a"]), &settings)
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            "grok-1 (a) is disabled. Enable it in the dashboard or run: cswap enable grok-1"
        );
        // In a list: passed over, even when it comes first.
        let (acc, _) = resolve(&reg, Harness::Grok, &named(&["a", "b"]), &settings).unwrap();
        assert_eq!(acc.key(), "grok-2");
        // Auto never takes it, not even as the least bad.
        for _ in 0..3 {
            let (acc, _) = resolve(&reg, Harness::Grok, &Selector::Auto, &settings).unwrap();
            assert_ne!(acc.key(), "grok-1");
        }
        // A default or a pin that names it falls back to the root login.
        let (acc, _) =
            resolve_or_root(&reg, Harness::Grok, &named(&["a"]), Via::Default, &settings).unwrap();
        assert!(acc.is_native());
        let (acc, _) =
            resolve_or_root(&reg, Harness::Grok, &named(&["a"]), Via::Env, &settings).unwrap();
        assert!(acc.is_native());
        // Named with the flag: no fallback.
        assert!(
            resolve_or_root(&reg, Harness::Grok, &named(&["a"]), Via::Flag, &settings).is_err()
        );
        // Enabled again, it starts as before.
        let mut a = reg.get("grok-1").unwrap().clone();
        crate::manage::set_enabled(&mut a, true).unwrap();
        let reg = Registry::load().unwrap();
        let (acc, _) = resolve(&reg, Harness::Grok, &named(&["a"]), &settings).unwrap();
        assert_eq!(acc.key(), "grok-1");
    }

    #[test]
    fn a_hidden_account_still_launches_and_is_picked() {
        let sb = crate::testutil::Sandbox::new();
        sb.native(Harness::Grok);
        let mut a = crate::manage::create(Harness::Grok, "a").unwrap();
        sb.login(&a);
        crate::manage::set_shown(&mut a, &crate::access::Tab::ALL, false).unwrap();
        let reg = Registry::load().unwrap();
        let settings = Settings::load().unwrap();
        let (acc, _) =
            resolve(&reg, Harness::Grok, &Selector::Named(s(&["a"])), &settings).unwrap();
        assert_eq!(acc.key(), "grok-1");
    }

    #[test]
    fn a_direct_start_of_a_disabled_account_is_refused() {
        let sb = crate::testutil::Sandbox::new();
        sb.native(Harness::Grok);
        let mut acc = crate::manage::create(Harness::Grok, "sid").unwrap();
        sb.login(&acc);
        crate::manage::set_enabled(&mut acc, false).unwrap();
        // The path a sleeper and a restore take: no selector is read.
        let err = launch_account(acc, Vec::new()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "grok-1 (sid) is disabled. Enable it in the dashboard or run: cswap enable grok-1"
        );
    }
}
