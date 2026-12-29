//! Creating, signing in, relabelling and removing accounts. The dashboard and
//! the command line both go through here, so the rules live in one place.

use anyhow::{bail, Context, Result};
use chrono::Utc;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use crate::harness::Harness;
use crate::sessions::Live;
use crate::store::{self, Account, AccountMeta, HarnessSettings, Registry};
use crate::sync::{self, Report};
use crate::{fsx, paths, refresh};

/// The real binary for `h`, honouring a path set in its settings.
pub fn find_bin(h: Harness, hs: &HarnessSettings) -> Result<PathBuf> {
    h.binary(hs.binary.as_deref())
}

/// Is the real binary for `h` installed?
pub fn installed(h: Harness) -> bool {
    HarnessSettings::load(h)
        .ok()
        .is_some_and(|hs| find_bin(h, &hs).is_ok())
}

/// Why `name` cannot be an account's name or alias, if it cannot.
fn check_name(reg: &Registry, h: Harness, name: &str, except: Option<u32>) -> Result<()> {
    if name.is_empty() {
        bail!("an account needs a name");
    }
    if !store::valid_label(name) {
        bail!(
            "'{name}' cannot be a name: use letters, digits, '-', '_' or '.', \
             not only digits, and not a reserved word"
        );
    }
    if !reg.label_free(h, name, except) {
        bail!("{} already has an account called '{name}'", h.name());
    }
    Ok(())
}

/// A name to offer for an account that signs in as `email`: the part before
/// the @, with a number after it when that name is taken. Empty when the
/// email gives nothing usable.
pub fn suggest_name(reg: &Registry, h: Harness, email: &str) -> String {
    let base: String = email
        .split('@')
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(24)
        .collect();
    if base.is_empty() {
        return String::new();
    }
    std::iter::once(base.clone())
        .chain((2..100).map(|n| format!("{base}-{n}")))
        .find(|name| store::valid_label(name) && reg.label_free(h, name, None))
        .unwrap_or_default()
}

/// Can a new account of `h` be called `name`? Says why not.
pub fn check_new_name(h: Harness, name: &str) -> Result<()> {
    check_name(&Registry::load()?, h, name.trim(), None)
}

/// Register a new, empty account for `h`, called `name`. It has a directory
/// and its links, and no login yet.
pub fn create(h: Harness, name: &str) -> Result<Account> {
    if !h.wrappable() {
        bail!(
            "{} cannot be pointed at another config dir, so cswap cannot hold a second account for it",
            h.name()
        );
    }
    let name = name.trim();
    fsx::private_dir(&paths::accounts_dir())?;
    let mut acc = fsx::with_lock(&paths::accounts_dir(), || {
        let reg = Registry::load()?;
        check_name(&reg, h, name, None)?;
        let id = reg.next_id(h);
        let mut acc = Account {
            harness: h,
            meta: AccountMeta {
                harness: h.id().to_string(),
                id,
                label: name.to_string(),
                created_at: Some(Utc::now()),
                ..AccountMeta::default()
            },
        };
        fsx::private_dir(&acc.dir())?;
        acc.update(|_| {})?;
        Ok(acc)
    })?;
    let hs = HarnessSettings::load(h)?;
    prepare(&mut acc, &hs)?;
    Ok(acc)
}

/// Make an account's `config_dir` ready for the agent: create it, seed it the
/// first time, and bring its links in line with the native dir. The links have
/// to exist before the agent runs, or it creates real directories that then
/// hide the shared ones.
pub fn prepare(acc: &mut Account, hs: &HarnessSettings) -> Result<Report> {
    if acc.is_native() {
        return Ok(Report::default());
    }
    let dir = acc.config_dir();
    let fresh = !dir.exists();
    fsx::private_dir(&dir)?;
    if fresh {
        acc.harness.seed(&dir)?;
    }
    if hs.sync.enabled {
        sync::sync_account(acc, hs)
    } else {
        Ok(sync::check(acc.harness, &dir, &hs.sync.exclude))
    }
}

/// A redirect inherited from the shell, and whether cswap supplied it.
fn root_redirect(h: Harness) -> Option<(&'static str, PathBuf, bool)> {
    let name = h.spec().home_env?;
    let path = PathBuf::from(std::env::var_os(name)?);
    let ours = path.starts_with(paths::root());
    Some((name, path, ours))
}

/// The root launch keeps a redirect set by the user.
pub fn root_launch_config_dir(h: Harness) -> PathBuf {
    match root_redirect(h) {
        Some((_, path, false)) if !path.as_os_str().is_empty() => path,
        _ => h.native_dir(),
    }
}

/// Point the agent at this account: the environment, and for an agent moved
/// by a flag, that flag. Call this BEFORE adding the user's own arguments.
pub fn apply_env(cmd: &mut Command, acc: &Account) {
    let spec = acc.harness.spec();
    let var = format!("CSWAP_{}", acc.harness.id().to_uppercase());
    // Children of this session stay on the same account.
    cmd.env(&var, acc.meta.id.to_string());
    cmd.env("CSWAP_ACCOUNT", acc.key());
    if acc.is_native() {
        // Only undo a redirect cswap itself made. A config dir the user set
        // on purpose is theirs.
        if let Some((home_env, _, true)) = root_redirect(acc.harness) {
            cmd.env_remove(home_env);
            for (name, _) in acc.harness.launch_env() {
                cmd.env_remove(name);
            }
        }
        return;
    }
    // An agent moved by a flag gets it in front of the user's arguments.
    cmd.args(acc.harness.launch_args(&acc.config_dir()));
    if let Some(home_env) = spec.home_env {
        cmd.env(home_env, acc.config_dir());
    }
    for (name, value) in acc.harness.launch_env() {
        cmd.env(name, value);
    }
    for name in spec.scrub_env {
        cmd.env_remove(name);
    }
}

/// Where the browser of a sign-in is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignIn {
    /// On this device: the agent opens it.
    Here,
    /// On another device: the agent shows a link, and a code goes one way or
    /// the other.
    Remote,
}

impl SignIn {
    pub const ALL: [SignIn; 2] = [SignIn::Here, SignIn::Remote];

    pub fn label(self) -> &'static str {
        match self {
            SignIn::Here => "On this device",
            SignIn::Remote => "Remotely",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            SignIn::Here => "opens the browser here",
            SignIn::Remote => "shows a link to open on another device",
        }
    }

    /// The one to offer first: remotely over SSH, or on Linux with no desktop.
    pub fn likely() -> SignIn {
        let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
        let over_ssh = set("SSH_CONNECTION") || set("SSH_TTY");
        let no_desktop = cfg!(target_os = "linux") && !set("DISPLAY") && !set("WAYLAND_DISPLAY");
        if over_ssh || no_desktop {
            SignIn::Remote
        } else {
            SignIn::Here
        }
    }
}

/// The command that runs the agent's own sign-in on this account.
pub fn login_command(acc: &mut Account, how: SignIn) -> Result<Command> {
    let hs = HarnessSettings::load(acc.harness)?;
    let bin = find_bin(acc.harness, &hs)?;
    prepare(acc, &hs)?;
    let mut cmd = Command::new(bin);
    apply_env(&mut cmd, acc);
    let spec = acc.harness.spec();
    match how {
        SignIn::Here => cmd.args(spec.login_args),
        SignIn::Remote => {
            // Claude Code has no option for it: it always shows the link too.
            #[cfg(unix)]
            cmd.env("BROWSER", crate::platform::NO_BROWSER);
            cmd.args(spec.remote_login_args)
        }
    };
    Ok(cmd)
}

/// After the sign-in command exits: did a login arrive? Records who it is.
pub fn finish_login(acc: &mut Account) -> Result<bool> {
    let dir = acc.config_dir();
    acc.harness.harden(&dir);
    if !acc.harness.logged_in(&dir) {
        return Ok(false);
    }
    refresh::refresh_local(acc)?;
    // A new login makes any stored "needs the user" state obsolete.
    acc.update(|m| {
        m.refresh.needs_user = false;
        m.refresh.error = None;
        m.refresh.last_attempt = None;
    })?;
    Ok(true)
}

/// Run the agent's own sign-in on this account, in the foreground. True when
/// a login was saved.
pub fn sign_in(acc: &mut Account, how: SignIn) -> Result<bool> {
    let mut cmd = login_command(acc, how)?;
    crate::platform::run_foreground(&mut cmd)
        .with_context(|| format!("cannot start {}", acc.harness.spec().bins[0]))?;
    finish_login(acc)
}

/// The lines said before an agent's sign-in takes over the terminal.
pub fn sign_in_banner(acc: &Account, how: SignIn) -> String {
    let h = acc.harness;
    let mut text = format!(
        "cswap · signing in {} with {}'s own sign-in\n",
        acc.key(),
        h.name()
    );
    if how == SignIn::Remote {
        text.push_str(&format!(
            "  {}\n  Ctrl-C cancels.\n",
            h.spec().remote_login_how
        ));
    } else if h.spec().login_args.is_empty() {
        text.push_str(&format!(
            "  {} has no sign-in command, so this is the agent itself.\n  Sign in, then quit it to come back.\n",
            h.name()
        ));
    } else {
        text.push_str("  Ctrl-C cancels.\n");
    }
    text
}

/// Does another cswap account of the same harness already hold this login?
pub fn duplicate_of<'a>(reg: &'a Registry, acc: &Account) -> Option<&'a Account> {
    reg.of(acc.harness)
        .filter(|o| !o.is_native() && o.meta.id != acc.meta.id)
        .find(|o| same_login(acc, o))
}

/// Do two accounts of one agent hold the same login?
pub fn same_login(a: &Account, b: &Account) -> bool {
    if a.harness != b.harness {
        return false;
    }
    let (ia, ib) = (&a.meta.identity, &b.meta.identity);
    let known_match = |x: &Option<String>, y: &Option<String>| {
        x.as_deref().is_some_and(|v| !v.is_empty()) && x == y
    };
    // A partial scoped identity does not establish a duplicate, including
    // older settings that only recorded account_id or email.
    match a.harness {
        Harness::Codex => {
            known_match(&ia.user_id, &ib.user_id) && known_match(&ia.account_id, &ib.account_id)
        }
        Harness::Claude => {
            known_match(&ia.account_id, &ib.account_id) && known_match(&ia.org_id, &ib.org_id)
        }
        Harness::Grok | Harness::Agy => {
            match (ia.account_id.as_deref(), ib.account_id.as_deref()) {
                (Some(x), Some(y)) if !x.is_empty() && !y.is_empty() => x == y,
                _ => known_match(&ia.email, &ib.email),
            }
        }
    }
}

/// Remove an account the user asked to remove. Refused while an agent runs on
/// it, or may run on it.
pub fn remove(acc: &Account, live: &Live) -> Result<()> {
    may_forget(acc)?;
    if let Some(pids) = live.get(&acc.key()).filter(|p| !p.is_empty()) {
        bail!(
            "{} has {} running session(s) (pid {}). Close them first",
            acc.key(),
            pids.len(),
            pids.iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    let untold = crate::sessions::untold(&Registry::load()?, acc.harness);
    if let Some(pid) = untold.first() {
        bail!(
            "{} is running (pid {pid}), and cswap cannot tell on which account. Close it first",
            acc.harness.name()
        );
    }
    forget(acc)
}

/// Take back an account that was made a moment ago, when its sign-in did not
/// work out. No agent can run on it yet, so whatever runs does not matter.
pub fn take_back(acc: &Account) -> Result<()> {
    may_forget(acc)?;
    forget(acc)
}

fn may_forget(acc: &Account) -> Result<()> {
    if acc.is_native() {
        bail!(
            "account 0 is {}'s own login in {}; cswap does not own it and cannot remove it",
            acc.harness.name(),
            paths::tilde(&acc.harness.native_dir())
        );
    }
    Ok(())
}

/// Forget an account: its directory, credentials included. The links inside
/// are removed without being followed, so the native dir is untouched.
fn forget(acc: &Account) -> Result<()> {
    let key = acc.key();
    fsx::with_lock(&paths::accounts_dir(), || {
        crate::usage::forget_account(&key)?;
        let dir = acc.dir();
        if dir.exists() {
            fs::remove_dir_all(&dir).with_context(|| format!("cannot remove {}", dir.display()))?;
        }
        Ok(())
    })?;
    // A bare launch that started here falls back to the agent's own login.
    let id = acc.meta.id.to_string();
    let hs = HarnessSettings::load(acc.harness)?;
    if hs.start == id {
        HarnessSettings::update(acc.harness, |s| s.start = "root".to_string())?;
    }
    Ok(())
}

/// Give an account another name. The agent's own login has none.
pub fn rename(acc: &mut Account, name: &str) -> Result<()> {
    if acc.is_native() {
        bail!(
            "{}'s own login is called root and cannot be renamed",
            acc.harness.name()
        );
    }
    let name = name.trim();
    check_name(&Registry::load()?, acc.harness, name, Some(acc.meta.id))?;
    acc.update(|m| m.label = name.to_string())
}

/// Replace the extra names an account answers to. An empty list clears them.
pub fn set_aliases(acc: &mut Account, aliases: &[String]) -> Result<()> {
    if acc.is_native() {
        bail!(
            "{}'s own login is called root and takes no alias",
            acc.harness.name()
        );
    }
    let reg = Registry::load()?;
    let mut clean: Vec<String> = Vec::new();
    for a in aliases.iter().map(|a| a.trim()).filter(|a| !a.is_empty()) {
        if a.eq_ignore_ascii_case(&acc.meta.label)
            || clean.iter().any(|c| c.eq_ignore_ascii_case(a))
        {
            continue;
        }
        check_name(&reg, acc.harness, a, Some(acc.meta.id))?;
        clean.push(a.to_string());
    }
    acc.update(|m| m.aliases = clean)
}

/// Make `sel` the default of `h`: the account a bare launch starts on. `sel`
/// is `root` (the agent's own login), `auto`, or anything that names one
/// account. Under the agent's settings lock, as every other move of the
/// default is, so a disable in between cannot leave it on a disabled
/// account.
pub fn set_start(h: Harness, sel: &str) -> Result<String> {
    HarnessSettings::locked(h, |s| {
        let value = match sel.trim().to_lowercase().as_str() {
            "auto" => "auto".to_string(),
            "root" | "native" | "default" | "0" => "root".to_string(),
            other => {
                let reg = Registry::load()?;
                let acc = reg.find(h, other)?;
                crate::access::check_launch(acc)?;
                if acc.is_native() {
                    "root".to_string()
                } else {
                    acc.meta.id.to_string()
                }
            }
        };
        s.start = value.clone();
        Ok(value)
    })
}

/// Where an agent's default went when its account was disabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefaultMoved {
    /// To this account, the next enabled one.
    To(String),
    /// To the agent's root login: no enabled account is left.
    Root,
}

impl DefaultMoved {
    /// One sentence about the default, for a toast or a line of output.
    pub fn note(&self, h: Harness) -> String {
        let bin = h.spec().bins[0];
        match self {
            DefaultMoved::To(title) => format!("`{bin}` now starts on {title}."),
            DefaultMoved::Root => {
                format!("`{bin}` now starts on its root login: no enabled account is left.")
            }
        }
    }
}

/// What `set_enabled` did beyond the switch itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Enabled {
    /// The account was already as asked.
    pub unchanged: bool,
    pub moved: Option<DefaultMoved>,
}

impl Enabled {
    /// One sentence about the default, for a toast or a line of output.
    pub fn note(&self, h: Harness) -> Option<String> {
        self.moved.as_ref().map(|m| m.note(h))
    }
}

/// Switch an account on or off. Disabling the agent's default moves the
/// default to the next enabled account after it (by number, round to the
/// first), or to the root login when none is left. Agents running on it
/// are left alone, and its usage history stays.
///
/// All of it happens under the agent's settings lock, the one `set_start`
/// takes, reading the account and the default afresh there: two disables at
/// once, or a disable beside a change of default, cannot leave the default
/// on a disabled account.
pub fn set_enabled(acc: &mut Account, on: bool) -> Result<Enabled> {
    crate::access::check_changeable(acc)?;
    let h = acc.harness;
    HarnessSettings::locked(h, |s| {
        let reg = Registry::load()?;
        let now = reg
            .get(&acc.key())
            .with_context(|| format!("{} no longer exists", acc.key()))?;
        if now.meta.enabled == on {
            acc.meta = now.meta.clone();
            return Ok(Enabled {
                unchanged: true,
                moved: None,
            });
        }
        acc.update(|m| m.enabled = on)?;
        let key = acc.key();
        let moved = if on {
            None
        } else {
            move_off(&reg, h, s, |a| a.key() == key || !crate::access::enabled(a))
        };
        Ok(Enabled {
            unchanged: false,
            moved,
        })
    })
}

/// The account `start` names for `h`, when it names one of cswap's: by
/// number, key, name or alias, as a launch reads it.
fn named_default<'a>(reg: &'a Registry, h: Harness, start: &str) -> Option<&'a Account> {
    match start {
        "root" | "auto" => None,
        sel => reg.find(h, sel).ok().filter(|a| !a.is_native()),
    }
}

/// When `s` names an account that is `off`, move it to the next enabled
/// account after it, or to root.
fn move_off(
    reg: &Registry,
    h: Harness,
    s: &mut HarnessSettings,
    off: impl Fn(&Account) -> bool,
) -> Option<DefaultMoved> {
    let from = named_default(reg, h, &s.start).filter(|a| off(a))?;
    let next = next_enabled(reg, from, &off);
    s.start = next.map_or("root".to_string(), |a| a.meta.id.to_string());
    Some(match next {
        Some(a) => DefaultMoved::To(a.title()),
        None => DefaultMoved::Root,
    })
}

/// The default of `h` names a disabled account (an older cswap, a copied
/// file or an edit by hand did it): move it as a disable would have, save
/// it, and say so. `None`, without a lock or a write, when all is well.
/// `hs` becomes the settings as they are now.
pub fn heal_default(
    reg: &Registry,
    h: Harness,
    hs: &mut HarnessSettings,
) -> Result<Option<String>> {
    let off = |a: &Account| !crate::access::enabled(a);
    if named_default(reg, h, &hs.start)
        .filter(|a| off(a))
        .is_none()
    {
        return Ok(None);
    }
    let healed = HarnessSettings::locked(h, |s| {
        let reg = Registry::load()?;
        let was = named_default(&reg, h, &s.start).map(Account::title);
        let moved = move_off(&reg, h, s, off);
        Ok((s.clone(), was.zip(moved)))
    })?;
    *hs = healed.0;
    Ok(healed
        .1
        .map(|(was, moved)| format!("{was}, the default, is disabled: {}", moved.note(h))))
}

/// The settings of `h` as a launch or a listing reads them: a default on a
/// disabled account is moved first. The note is for a person, said once,
/// since the move is saved.
pub fn settings_healed(reg: &Registry, h: Harness) -> Result<(HarnessSettings, Option<String>)> {
    let mut hs = HarnessSettings::load(h)?;
    let note = heal_default(reg, h, &mut hs).unwrap_or_else(|e| {
        Some(format!(
            "the default of `{}` is a disabled account and could not be moved: {e:#}",
            h.spec().bins[0]
        ))
    });
    Ok((hs, note))
}

/// The enabled account of the same agent that comes after `acc` by number,
/// starting again from the first. `off` leaves out more.
fn next_enabled<'a>(
    reg: &'a Registry,
    acc: &Account,
    off: impl Fn(&Account) -> bool,
) -> Option<&'a Account> {
    let others: Vec<&Account> = reg
        .of(acc.harness)
        .filter(|a| !a.is_native() && a.meta.id != acc.meta.id)
        .filter(|a| crate::access::may_auto_pick(a) && !off(a))
        .collect();
    others
        .iter()
        .find(|a| a.meta.id > acc.meta.id)
        .or_else(|| others.first())
        .copied()
}

/// Show the account on these pages, or leave it out of them.
pub fn set_shown(acc: &mut Account, tabs: &[crate::access::Tab], shown: bool) -> Result<()> {
    crate::access::check_changeable(acc)?;
    acc.update(|m| {
        for tab in tabs {
            if shown {
                m.hidden_in.remove(tab);
            } else {
                m.hidden_in.insert(*tab);
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Sandbox;

    #[test]
    fn create_numbers_accounts_and_links_them() {
        let sb = Sandbox::new();
        let native = sb.native(Harness::Claude);
        fs::write(native.join("settings.json"), "{}").unwrap();

        let a = create(Harness::Claude, "work").unwrap();
        let b = create(Harness::Claude, " home ").unwrap();
        assert_eq!(b.meta.label, "home");
        assert_eq!((a.key(), b.key()), ("claude-1".into(), "claude-2".into()));
        assert!(a.dir().join("settings.json").is_file());
        assert!(fs::symlink_metadata(a.config_dir().join("settings.json"))
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(a.meta.sync.linked, 1);

        // The name is taken now, within this agent only.
        assert!(create(Harness::Claude, "work").is_err());
        assert!(create(Harness::Claude, "WORK").is_err());
        sb.native(Harness::Codex);
        assert!(create(Harness::Codex, "work").is_ok());
    }

    #[test]
    fn an_account_needs_a_name_that_is_not_a_number_or_a_reserved_word() {
        let sb = Sandbox::new();
        sb.native(Harness::Claude);
        for bad in ["", "  ", "3", "default", "native", "auto", "has space"] {
            let err = create(Harness::Claude, bad);
            assert!(err.is_err(), "'{bad}' was taken as a name");
        }
        assert!(Registry::load().unwrap().profiles().next().is_none());
    }

    #[test]
    fn renaming_and_aliases_keep_every_name_of_an_agent_apart() {
        let sb = Sandbox::new();
        sb.native(Harness::Claude);
        let mut work = create(Harness::Claude, "work").unwrap();
        let mut home = create(Harness::Claude, "home").unwrap();

        set_aliases(&mut work, &["w".into(), "office".into(), "W".into()]).unwrap();
        assert_eq!(work.meta.aliases, ["w", "office"]);
        // Another account can take neither a name nor an alias in use.
        assert!(rename(&mut home, "office").is_err());
        assert!(set_aliases(&mut home, &["work".into()]).is_err());
        // An account's own names are not in its own way.
        rename(&mut work, "office").unwrap();
        assert_eq!(work.meta.label, "office");
        // A name cannot be taken away, only replaced.
        assert!(rename(&mut work, "").is_err());
        set_aliases(&mut work, &[]).unwrap();
        assert!(work.meta.aliases.is_empty());

        let reg = Registry::load().unwrap();
        assert_eq!(
            reg.find(Harness::Claude, "office").unwrap().key(),
            work.key()
        );
        let mut own = reg.find(Harness::Claude, "root").unwrap().clone();
        assert!(rename(&mut own, "mine").is_err());
        assert!(set_aliases(&mut own, &["mine".into()]).is_err());
    }

    #[test]
    fn a_name_is_offered_from_the_email_and_numbered_when_taken() {
        let sb = Sandbox::new();
        sb.native(Harness::Claude);
        let reg = Registry::load().unwrap();
        assert_eq!(
            suggest_name(&reg, Harness::Claude, "dev@corp.example"),
            "dev"
        );
        assert_eq!(suggest_name(&reg, Harness::Claude, ""), "");
        create(Harness::Claude, "dev").unwrap();
        let reg = Registry::load().unwrap();
        assert_eq!(
            suggest_name(&reg, Harness::Claude, "dev@corp.example"),
            "dev-2"
        );
        // A name that reads as a number or a reserved word is not offered bare.
        assert_eq!(suggest_name(&reg, Harness::Claude, "auto@x.io"), "auto-2");
    }

    #[test]
    fn only_another_account_counts_as_holding_the_same_login() {
        let sb = Sandbox::new();
        sb.native(Harness::Claude);
        let mut work = create(Harness::Claude, "work").unwrap();
        let mut home = create(Harness::Claude, "home").unwrap();
        let login = store::Identity {
            email: Some("me@x.io".into()),
            account_id: Some("person-a".into()),
            org_id: Some("org-a".into()),
            ..store::Identity::default()
        };
        work.update(|m| m.identity = login.clone()).unwrap();
        home.update(|m| m.identity = login.clone()).unwrap();
        let mut reg = Registry::load().unwrap();
        // The agent's default may hold the same login as an account.
        reg.get_mut("claude-0").unwrap().meta.identity = login;
        let own = reg.get("claude-0").unwrap();
        assert_eq!(duplicate_of(&reg, own).unwrap().key(), work.key());
        assert_eq!(duplicate_of(&reg, &home).unwrap().key(), work.key());
        assert_eq!(duplicate_of(&reg, &work).unwrap().key(), home.key());
        home.update(|m| m.identity.org_id = Some("org-b".into()))
            .unwrap();
        let reg = Registry::load().unwrap();
        assert!(duplicate_of(&reg, &work).is_none());
    }

    #[test]
    fn an_old_scoped_identity_does_not_establish_a_duplicate() {
        for (harness, field) in [(Harness::Claude, "org_id"), (Harness::Codex, "user_id")] {
            let old = serde_json::json!({"identity": {"email": "me@example.com", "account_id": "old-id"}});
            let mut current = old.clone();
            current["identity"][field] = "new-id".into();
            let old = Account {
                harness,
                meta: serde_json::from_value(old).unwrap(),
            };
            let current = Account {
                harness,
                meta: serde_json::from_value(current).unwrap(),
            };
            assert!(!same_login(&old, &current));
            assert!(!same_login(&old, &old));
            assert!(same_login(&current, &current));
        }
    }

    #[test]
    fn remove_keeps_the_native_dir_and_resets_a_default_that_pointed_here() {
        let sb = Sandbox::new();
        let native = sb.native(Harness::Claude);
        fs::create_dir_all(native.join("projects")).unwrap();
        fs::write(native.join("projects/keep.jsonl"), "x").unwrap();
        let a = create(Harness::Claude, "work").unwrap();
        set_start(Harness::Claude, "1").unwrap();

        remove(&a, &Live::new()).unwrap();
        assert!(!a.dir().exists());
        assert!(native.join("projects/keep.jsonl").is_file());
        assert_eq!(
            HarnessSettings::load(Harness::Claude).unwrap().start,
            "root"
        );
    }

    #[test]
    fn a_late_write_does_not_bring_a_removed_account_back() {
        let sb = Sandbox::new();
        sb.native(Harness::Claude);
        let a = create(Harness::Claude, "gone").unwrap();
        // A fetch that started before the removal still holds the account.
        let mut in_flight = a.clone();
        remove(&a, &Live::new()).unwrap();
        assert!(in_flight
            .update(|m| m.refresh.error = Some("late".into()))
            .is_err());
        assert!(!a.dir().exists());
        assert!(Registry::load().unwrap().get(&a.key()).is_none());
    }

    /// A running agent that hides its account may be on this one.
    #[cfg(target_os = "linux")]
    #[test]
    fn remove_refuses_while_an_agent_hides_its_account() {
        let sb = Sandbox::new();
        sb.native(Harness::Codex);
        sb.native(Harness::Claude);
        let codex = create(Harness::Codex, "work").unwrap();
        let claude = create(Harness::Claude, "work").unwrap();
        let proc = sb.hidden_agent(42, "codex");
        let refused = remove(&codex, &Live::new()).unwrap_err().to_string();
        assert!(refused.contains("pid 42"), "{refused}");
        assert!(codex.dir().exists());
        remove(&claude, &Live::new()).unwrap();
        // One made a moment ago is taken back whatever runs.
        let fresh = create(Harness::Codex, "fresh").unwrap();
        take_back(&fresh).unwrap();
        assert!(!fresh.dir().exists());
        let root = Registry::load().unwrap();
        assert!(take_back(root.get("codex-0").unwrap()).is_err());
        // Another user's agent is in nobody's way.
        crate::testutil::proc_status(&proc, "S", 1);
        let other = create(Harness::Codex, "other").unwrap();
        remove(&other, &Live::new()).unwrap();
        crate::testutil::proc_status(&proc, "S", 0);
        assert!(remove(&codex, &Live::new()).is_err());
        fs::remove_dir_all(&proc).unwrap();
        remove(&codex, &Live::new()).unwrap();
    }

    #[test]
    fn remove_refuses_the_default_login_and_live_accounts() {
        let sb = Sandbox::new();
        sb.native(Harness::Claude);
        let a = create(Harness::Claude, "work").unwrap();
        let mut live = Live::new();
        live.insert(a.key(), vec![42]);
        assert!(remove(&a, &live).is_err());
        let reg = Registry::load().unwrap();
        let native = reg.find(Harness::Claude, "root").unwrap();
        assert!(remove(native, &Live::new()).is_err());
    }

    #[test]
    fn a_bare_launch_can_start_on_a_word_a_number_or_a_name() {
        let sb = Sandbox::new();
        sb.native(Harness::Claude);
        create(Harness::Claude, "work").unwrap();
        assert_eq!(set_start(Harness::Claude, "work").unwrap(), "1");
        assert_eq!(set_start(Harness::Claude, "AUTO").unwrap(), "auto");
        assert_eq!(set_start(Harness::Claude, "0").unwrap(), "root");
        assert_eq!(set_start(Harness::Claude, "1").unwrap(), "1");
        assert_eq!(set_start(Harness::Claude, "root").unwrap(), "root");
        // The words earlier builds used for the agent's own login still work.
        assert_eq!(set_start(Harness::Claude, "default").unwrap(), "root");
        assert_eq!(set_start(Harness::Claude, "native").unwrap(), "root");
        assert!(set_start(Harness::Claude, "nobody").is_err());
    }

    #[test]
    fn a_default_left_on_a_disabled_account_is_moved_once_and_never_shown() {
        let sb = Sandbox::new();
        sb.native(Harness::Claude);
        create(Harness::Claude, "a").unwrap();
        let mut b = create(Harness::Claude, "b").unwrap();
        // An older cswap, or an edit by hand, names b by its name, then b
        // is switched off behind cswap's back.
        HarnessSettings::update(Harness::Claude, |s| s.start = "b".into()).unwrap();
        b.update(|m| m.enabled = false).unwrap();
        let reg = Registry::load().unwrap();
        let hs = HarnessSettings::load(Harness::Claude).unwrap();
        assert!(!crate::view::is_default(reg.get("claude-2").unwrap(), &hs));
        let (hs, note) = settings_healed(&reg, Harness::Claude).unwrap();
        assert_eq!(
            note.as_deref(),
            Some("b, the default, is disabled: `claude` now starts on a.")
        );
        assert_eq!(hs.start, "1");
        assert_eq!(HarnessSettings::load(Harness::Claude).unwrap().start, "1");
        // Said once: it is saved.
        let (_, again) = settings_healed(&Registry::load().unwrap(), Harness::Claude).unwrap();
        assert_eq!(again, None);
    }

    /// A disable reads the account and the default afresh under the lock: a
    /// stale copy that thinks it is on changes nothing, and a default named
    /// by name moves as one named by number does.
    #[test]
    fn a_disable_reads_the_account_and_the_default_afresh() {
        let sb = Sandbox::new();
        sb.native(Harness::Claude);
        let mut a = create(Harness::Claude, "a").unwrap();
        let b = create(Harness::Claude, "b").unwrap();
        HarnessSettings::update(Harness::Claude, |s| s.start = "claude-1".into()).unwrap();
        let mut stale = a.clone();
        let done = set_enabled(&mut a, false).unwrap();
        assert_eq!(done.moved, Some(DefaultMoved::To(b.title())));
        assert!(set_enabled(&mut stale, false).unwrap().unchanged);
        assert!(!stale.meta.enabled, "the copy is brought up to date");
        // A default that is `auto` is left as it is.
        HarnessSettings::update(Harness::Claude, |s| s.start = "auto".into()).unwrap();
        let mut b = b;
        assert_eq!(set_enabled(&mut b, false).unwrap().moved, None);
        assert_eq!(
            HarnessSettings::load(Harness::Claude).unwrap().start,
            "auto"
        );
    }

    #[test]
    fn disabling_the_default_moves_it_to_the_next_enabled_account_then_root() {
        let sb = Sandbox::new();
        sb.native(Harness::Claude);
        let mut a = create(Harness::Claude, "a").unwrap();
        let mut b = create(Harness::Claude, "b").unwrap();
        let mut c = create(Harness::Claude, "c").unwrap();
        let start = || HarnessSettings::load(Harness::Claude).unwrap().start;
        set_start(Harness::Claude, "b").unwrap();
        // The next one after it.
        let done = set_enabled(&mut b, false).unwrap();
        assert_eq!(done.moved, Some(DefaultMoved::To("c".into())));
        assert_eq!(start(), "3");
        assert_eq!(
            done.note(Harness::Claude).unwrap(),
            "`claude` now starts on c."
        );
        // Round to the first; a disabled one is skipped.
        assert_eq!(
            set_enabled(&mut c, false).unwrap().moved,
            Some(DefaultMoved::To("a".into()))
        );
        assert_eq!(start(), "1");
        // None left: root.
        assert_eq!(
            set_enabled(&mut a, false).unwrap().moved,
            Some(DefaultMoved::Root)
        );
        assert_eq!(start(), "root");
        // A disabled account cannot become the default.
        let err = set_start(Harness::Claude, "a").unwrap_err().to_string();
        assert!(err.contains("is disabled"), "{err}");
        // Enabling changes no default, and saying it twice is no change.
        let done = set_enabled(&mut a, true).unwrap();
        assert_eq!(done, Enabled::default());
        assert!(set_enabled(&mut a, true).unwrap().unchanged);
        assert_eq!(start(), "root");
        // Disabling an account that is not the default moves nothing.
        set_start(Harness::Claude, "a").unwrap();
        assert_eq!(set_enabled(&mut b, true).unwrap().moved, None);
        assert_eq!(set_enabled(&mut b, false).unwrap().moved, None);
        assert_eq!(start(), "1");
        assert!(
            !Registry::load()
                .unwrap()
                .get("claude-2")
                .unwrap()
                .meta
                .enabled
        );
    }

    #[test]
    fn root_is_never_disabled_or_hidden_and_pages_are_saved() {
        use crate::access::Tab;
        let sb = Sandbox::new();
        sb.native(Harness::Claude);
        let mut a = create(Harness::Claude, "a").unwrap();
        let reg = Registry::load().unwrap();
        let mut root = reg.find(Harness::Claude, "root").unwrap().clone();
        assert!(set_enabled(&mut root, false).is_err());
        assert!(set_shown(&mut root, &[Tab::Usage], false).is_err());
        set_shown(&mut a, &[Tab::Usage, Tab::Resets], false).unwrap();
        set_shown(&mut a, &[Tab::Resets], true).unwrap();
        let saved = Registry::load().unwrap().get("claude-1").unwrap().clone();
        assert_eq!(
            saved.meta.hidden_in.into_iter().collect::<Vec<_>>(),
            vec![Tab::Usage]
        );
        assert!(saved.meta.enabled);
    }
}
