//! One instruction file for every agent.
//!
//! The main file is `~/.cswap/instructions.md`. Each agent that shares it
//! reads it through a link at its own instruction file: `~/.claude/CLAUDE.md`,
//! `~/.codex/AGENTS.md`, `~/.gemini/AGENTS.md`. Accounts already link to
//! those files through sync, so they follow without anything of their own.
//! Grok has no file to link: it reads Claude's through its Claude support.
//!
//! This is the one place cswap writes into an agent's own folder, and only
//! that one file, only for an agent that shares the main file. Rules:
//! - A file in the way of a link is never deleted. It moves to
//!   `~/.cswap/parked/instructions/<time>/`, even when its text is the same
//!   as the main file's, so the original is always kept.
//! - cswap writes the main file only when it is set up, when you make an
//!   agent's copy the main one, and when it is restored from the backup.
//!   Each of those first parks the main file it replaces.
//! - A second copy, `instructions.backup.md`, follows the main file, so the
//!   agents can be given their instructions back if the main file is lost.

use anyhow::{bail, Context, Result};
use chrono::Utc;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::harness::Harness;
use crate::store::{Account, HarnessSettings, Registry};
use crate::{fsx, paths};

/// Codex's default instruction budget (`project_doc_max_bytes`). Its global
/// AGENTS.md counts against it; only project AGENTS.md files are cut to fit.
pub const CODEX_LIMIT: u64 = 32 * 1024;
/// Warn this close to the limit.
pub const CODEX_NEAR: u64 = 28 * 1024;

pub fn main_file() -> PathBuf {
    paths::root().join("instructions.md")
}

pub fn backup_file() -> PathBuf {
    paths::root().join("instructions.backup.md")
}

/// The agents that have an instruction file of their own, in menu order.
pub const AGENTS: [Harness; 3] = [Harness::Claude, Harness::Codex, Harness::Agy];

/// The instruction file an agent reads from its own folder, if it has one.
pub fn file_name(h: Harness) -> Option<&'static str> {
    match h {
        Harness::Claude => Some("CLAUDE.md"),
        Harness::Codex | Harness::Agy => Some("AGENTS.md"),
        Harness::Grok => None,
    }
}

pub fn agent_file(h: Harness) -> Option<PathBuf> {
    file_name(h).map(|name| h.native_dir().join(name))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// A link that reaches the main file. For an agent, a link straight to
    /// it; an account reaches it through its agent's file.
    Linked,
    /// An agent's link that reaches the main file through another file.
    Indirect,
    /// A file of its own, or a link that goes somewhere else.
    Copy {
        /// Its text is the same as the main file's.
        same: bool,
        /// It changed after the main file did.
        newer: bool,
    },
    /// No file at all.
    Missing,
    /// A link to the main file, but the main file is gone.
    Broken,
    /// The agent's folder does not exist: it is not set up here.
    NoAgent,
    /// Grok: it reads Claude's file.
    FollowsClaude,
}

impl State {
    /// A few words for a list column.
    pub fn short(self) -> &'static str {
        match self {
            State::Indirect => "via another file",
            State::Copy { same: true, .. } => "copy, same text",
            State::Copy { newer: true, .. } => "copy, newer",
            State::Copy { .. } => "copy, differs",
            State::FollowsClaude => "follows Claude",
            other => other.word(),
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            State::Linked => "linked",
            State::Indirect => "linked through another file",
            State::Copy { same: true, .. } => "own copy, same text",
            State::Copy { newer: true, .. } => "own copy, newer",
            State::Copy { .. } => "own copy, differs",
            State::Missing => "missing",
            State::Broken => "broken link",
            State::NoAgent => "not set up",
            State::FollowsClaude => "reads Claude's file",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Agent {
    pub harness: Harness,
    pub path: Option<PathBuf>,
    pub state: State,
    /// It is meant to share the main file.
    pub share: bool,
}

impl Agent {
    /// It shares the main file but does not read it.
    pub fn drifted(&self) -> bool {
        self.share
            && !matches!(
                self.state,
                State::Linked | State::NoAgent | State::FollowsClaude
            )
    }
}

#[derive(Debug, Clone)]
pub struct AccountLink {
    pub key: String,
    pub title: String,
    pub harness: Harness,
    pub state: State,
}

#[derive(Debug, Clone)]
pub struct Main {
    pub size: u64,
    pub modified: Option<SystemTime>,
}

#[derive(Debug, Clone, Default)]
pub struct Status {
    pub main: Option<Main>,
    pub backup: bool,
    pub agents: Vec<Agent>,
    pub accounts: Vec<AccountLink>,
}

impl Status {
    pub fn agent(&self, h: Harness) -> Option<&Agent> {
        self.agents.iter().find(|a| a.harness == h)
    }

    /// Some agent is meant to read the main file.
    pub fn in_use(&self) -> bool {
        self.agents.iter().any(|a| a.share)
    }
}

/// `20.0 KiB`, `812 B`.
pub fn size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    }
}

/// How much of Codex's instruction budget the main file leaves for project
/// AGENTS.md files, and whether that needs a look.
pub fn codex_budget(bytes: u64) -> (bool, String) {
    if bytes >= CODEX_LIMIT {
        (
            true,
            format!(
                "It fills Codex's whole {} instruction budget, so Codex reads no project AGENTS.md files (project_doc_max_bytes).",
                size(CODEX_LIMIT)
            ),
        )
    } else {
        (
            bytes >= CODEX_NEAR,
            format!(
                "Codex counts it against its {} instruction budget: {} is left for project AGENTS.md files.",
                size(CODEX_LIMIT),
                size(CODEX_LIMIT - bytes)
            ),
        )
    }
}

fn modified(p: &Path) -> Option<SystemTime> {
    fs::metadata(p).and_then(|m| m.modified()).ok()
}

fn is_link(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

fn same_text(a: &Path, b: &Path) -> bool {
    match (fs::read(a), fs::read(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// Where a path ends up after every link, if it ends up anywhere.
fn resolved(p: &Path) -> Option<PathBuf> {
    fs::canonicalize(p).ok()
}

/// The state of one instruction file, compared with the main file.
pub fn state_of(path: &Path) -> State {
    let main = main_file();
    let target = resolved(path);
    match target {
        Some(t) if resolved(&main).is_some_and(|m| m == t) => State::Linked,
        Some(_) => State::Copy {
            same: same_text(path, &main),
            newer: match (modified(path), modified(&main)) {
                (Some(a), Some(b)) => a > b,
                (Some(_), None) => true,
                _ => false,
            },
        },
        // A link that leads nowhere: to the main file when it is gone, or
        // somewhere else that is gone.
        None if is_link(path) => match fs::read_link(path) {
            Ok(t) if t == main => State::Broken,
            _ => State::Missing,
        },
        None => State::Missing,
    }
}

/// An agent's file counts as linked only when it points straight at the
/// main file, so it does not follow another agent's file if that one stops
/// sharing.
fn agent_state(path: &Path) -> State {
    let main = main_file();
    if is_link(path) && fs::read_link(path).is_ok_and(|t| t == main) {
        return if main.is_file() {
            State::Linked
        } else {
            State::Broken
        };
    }
    match state_of(path) {
        State::Linked => State::Indirect,
        other => other,
    }
}

fn agent_status(h: Harness) -> Agent {
    let share = HarnessSettings::load(h)
        .map(|s| s.share_instructions)
        .unwrap_or(false);
    let path = agent_file(h);
    let state = match &path {
        None => State::FollowsClaude,
        Some(_) if !h.native_dir().is_dir() => State::NoAgent,
        Some(p) => agent_state(p),
    };
    Agent {
        harness: h,
        path,
        state,
        share,
    }
}

fn account_status(acc: &Account) -> Option<AccountLink> {
    let name = file_name(acc.harness)?;
    if acc.is_native() {
        return None;
    }
    Some(AccountLink {
        key: acc.key(),
        title: acc.title(),
        harness: acc.harness,
        state: state_of(&acc.config_dir().join(name)),
    })
}

/// Read everything. Changes nothing.
pub fn status(reg: &Registry) -> Status {
    let main = main_file();
    Status {
        main: fs::metadata(&main)
            .ok()
            .filter(|m| m.is_file())
            .map(|m| Main {
                size: m.len(),
                modified: m.modified().ok(),
            }),
        backup: backup_file().is_file(),
        agents: Harness::ALL.into_iter().map(agent_status).collect(),
        accounts: reg.accounts.iter().filter_map(account_status).collect(),
    }
}

/// The main file's text, or `None` before it is set up.
pub fn read_main() -> Option<String> {
    fs::read_to_string(main_file()).ok()
}

/// Keep the backup copy in step with the main file. Returns whether it wrote.
pub fn refresh_backup() -> Result<bool> {
    let (main, backup) = (main_file(), backup_file());
    let Ok(text) = fs::read(&main) else {
        return Ok(false);
    };
    if fs::read(&backup).is_ok_and(|b| b == text) {
        return Ok(false);
    }
    fsx::write_private(&backup, &text)?;
    Ok(true)
}

fn stamp() -> String {
    Utc::now().format("%Y%m%d-%H%M%S").to_string()
}

/// Where this run puts the files it moves aside.
fn park_dir(stamp: &str) -> PathBuf {
    paths::parked_dir("instructions").join(stamp)
}

/// Move `path` aside into `park`, as `<agent>-<name>`. A link is moved as a
/// link; nothing is deleted.
fn park(path: &Path, h: Option<Harness>, park: &Path) -> Result<PathBuf> {
    fsx::private_dir(park)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let to = park.join(match h {
        Some(h) => format!("{}-{name}", h.id()),
        None => name.to_string(),
    });
    fs::rename(path, &to)
        .or_else(|_| {
            // Another filesystem: copy, then remove.
            fs::copy(path, &to)?;
            fs::remove_file(path)
        })
        .with_context(|| format!("cannot move {} aside", path.display()))?;
    Ok(to)
}

/// What one change did.
#[derive(Debug, Default)]
pub struct Done {
    /// Agents now linked to the main file.
    pub linked: Vec<Harness>,
    /// Files moved aside, and where to.
    pub parked: Vec<(PathBuf, PathBuf)>,
}

impl Done {
    pub fn park_dir(&self) -> Option<&Path> {
        self.parked.first().and_then(|(_, to)| to.parent())
    }
}

/// Point one agent's file straight at the main file. A real file there is
/// parked first, even one with the same text, so the original is always
/// kept. A link is only replaced: it holds no text of its own.
fn link_agent(h: Harness, stamp: &str, done: &mut Done) -> Result<()> {
    let Some(path) = agent_file(h) else {
        return Ok(());
    };
    if !h.native_dir().is_dir() {
        return Ok(());
    }
    match agent_state(&path) {
        State::Linked => {}
        State::NoAgent | State::FollowsClaude => return Ok(()),
        _ => {
            let real = fs::symlink_metadata(&path).is_ok_and(|m| !m.file_type().is_symlink());
            if real {
                let to = park(&path, Some(h), &park_dir(stamp))?;
                done.parked.push((path.clone(), to));
            }
            fsx::link_atomic(&main_file(), &path)?;
        }
    }
    done.linked.push(h);
    Ok(())
}

fn set_share(h: Harness, on: bool) -> Result<()> {
    HarnessSettings::update(h, |s| s.share_instructions = on)?;
    Ok(())
}

fn need_main() -> Result<()> {
    if !main_file().is_file() {
        bail!("there is no main instructions file yet. Set it up first: cswap instructions setup");
    }
    Ok(())
}

/// The file a first setup copies from, when none is named: the first agent
/// file that exists, Claude's first.
pub fn default_source() -> Option<PathBuf> {
    AGENTS
        .into_iter()
        .filter_map(agent_file)
        .find(|p| p.is_file())
}

/// Make the main file from `from`, keep a backup, and link every agent that
/// is set up here. Fails when a main file already exists.
pub fn setup(from: &Path) -> Result<Done> {
    fsx::with_lock(&paths::root(), || {
        let main = main_file();
        if main.exists() {
            bail!(
                "{} already exists. Use `cswap instructions take <agent>` to replace it with an agent's copy.",
                paths::tilde(&main)
            );
        }
        let text = fs::read(from).with_context(|| format!("cannot read {}", from.display()))?;
        fsx::write_private(&main, &text)?;
        fsx::write_private(&backup_file(), &text)?;
        let stamp = stamp();
        let mut done = Done::default();
        for h in AGENTS {
            if h.native_dir().is_dir() {
                link_agent(h, &stamp, &mut done)?;
                set_share(h, true)?;
            }
        }
        Ok(done)
    })
}

/// Share the main file with one agent: park its own file and link it.
pub fn share(h: Harness) -> Result<Done> {
    fsx::with_lock(&paths::root(), || {
        need_main()?;
        if agent_file(h).is_none() {
            bail!(
                "{} has no instruction file of its own: it reads Claude Code's.",
                h.name()
            );
        }
        if !h.native_dir().is_dir() {
            bail!(
                "{} is not set up here: {} does not exist.",
                h.name(),
                paths::tilde(&h.native_dir())
            );
        }
        let mut done = Done::default();
        link_agent(h, &stamp(), &mut done)?;
        set_share(h, true)?;
        Ok(done)
    })
}

/// Link every sharing agent whose file drifted. Copies are parked.
pub fn repair(only: Option<Harness>) -> Result<Done> {
    fsx::with_lock(&paths::root(), || {
        need_main()?;
        let stamp = stamp();
        let mut done = Done::default();
        for h in AGENTS {
            if only.is_some_and(|o| o != h) {
                continue;
            }
            let a = agent_status(h);
            if a.drifted() {
                link_agent(h, &stamp, &mut done)?;
            }
        }
        Ok(done)
    })
}

/// Stop sharing: the agent keeps a plain copy of the main file's current
/// text, so it reads the same instructions until you change them.
pub fn unshare(h: Harness) -> Result<()> {
    fsx::with_lock(&paths::root(), || {
        if let Some(path) = agent_file(h) {
            if matches!(agent_state(&path), State::Linked | State::Indirect) {
                let text = fs::read(main_file())?;
                // Written beside the link and renamed over it: the link goes,
                // the main file stays as it is.
                fsx::write_private(&path, &text)?;
            }
        }
        set_share(h, false)
    })
}

/// Make an agent's own copy the main file, then link it back. The old main
/// file is parked first.
pub fn take(h: Harness) -> Result<Done> {
    fsx::with_lock(&paths::root(), || {
        need_main()?;
        let path = agent_file(h)
            .with_context(|| format!("{} has no instruction file of its own", h.name()))?;
        if !matches!(agent_state(&path), State::Copy { .. }) {
            bail!(
                "{} is not a copy of its own, so there is nothing to take.",
                paths::tilde(&path)
            );
        }
        let text = fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
        let stamp = stamp();
        let mut done = Done::default();
        let main = main_file();
        let dir = park_dir(&stamp);
        fsx::private_dir(&dir)?;
        let kept = dir.join("instructions.md");
        fs::copy(&main, &kept)?;
        done.parked.push((main.clone(), kept));
        fsx::write_private(&main, &text)?;
        fsx::write_private(&backup_file(), &text)?;
        link_agent(h, &stamp, &mut done)?;
        set_share(h, true)?;
        Ok(done)
    })
}

/// Put the backup copy back as the main file, when the main file is gone.
pub fn restore() -> Result<()> {
    fsx::with_lock(&paths::root(), || {
        let main = main_file();
        if main.is_file() {
            bail!(
                "{} is still there; nothing to restore.",
                paths::tilde(&main)
            );
        }
        let text = fs::read(backup_file()).context("there is no backup copy to restore from")?;
        fsx::write_private(&main, &text)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform;
    use crate::testutil::Sandbox;

    fn write(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    #[test]
    fn setup_links_each_agent_and_parks_what_differs() {
        let sb = Sandbox::new();
        let claude = sb.native(Harness::Claude).join("CLAUDE.md");
        let codex = sb.native(Harness::Codex).join("AGENTS.md");
        let agy = sb.native(Harness::Agy).join("AGENTS.md");
        write(&claude, "# Rules\n");
        write(&codex, "# Old codex rules\n");
        // Antigravity reads Claude's file through a hand-made link.
        fs::create_dir_all(agy.parent().unwrap()).unwrap();
        platform::symlink(&claude, &agy).unwrap();

        let done = setup(&claude).unwrap();
        assert_eq!(read_main().as_deref(), Some("# Rules\n"));
        assert_eq!(fs::read_to_string(backup_file()).unwrap(), "# Rules\n");
        for p in [&claude, &codex, &agy] {
            assert!(is_link(p), "{} should be a link", p.display());
            assert_eq!(fs::read_link(p).unwrap(), main_file());
        }
        // Every real file is kept, the same text or not; a link is only
        // replaced, by one straight to the main file.
        assert_eq!(done.parked.len(), 2, "{:?}", done.parked);
        let codex_kept = done
            .parked
            .iter()
            .find(|(from, _)| from == &codex)
            .map(|(_, to)| to.clone())
            .unwrap();
        assert_eq!(
            fs::read_to_string(codex_kept).unwrap(),
            "# Old codex rules\n"
        );
        assert!(
            HarnessSettings::load(Harness::Codex)
                .unwrap()
                .share_instructions
        );
        // Setting up twice is refused rather than overwriting the main file.
        assert!(setup(&claude).is_err());
    }

    #[test]
    fn a_saved_over_link_shows_as_a_newer_copy_and_can_become_the_main_file() {
        let sb = Sandbox::new();
        let codex = sb.native(Harness::Codex).join("AGENTS.md");
        write(&codex, "v1\n");
        setup(&codex).unwrap();
        // An editor saves over the link instead of through it.
        std::thread::sleep(std::time::Duration::from_millis(20));
        platform::remove_link(&codex).unwrap();
        write(&codex, "v2\n");
        let reg = Registry::load().unwrap();
        let a = status(&reg).agent(Harness::Codex).cloned().unwrap();
        assert_eq!(
            a.state,
            State::Copy {
                same: false,
                newer: true
            }
        );
        assert!(a.drifted());

        let done = take(Harness::Codex).unwrap();
        assert_eq!(read_main().as_deref(), Some("v2\n"));
        assert!(is_link(&codex));
        let old = done
            .parked
            .iter()
            .map(|(_, to)| to)
            .find(|to| to.ends_with("instructions.md"));
        assert_eq!(fs::read_to_string(old.unwrap()).unwrap(), "v1\n");
    }

    #[test]
    fn unsharing_leaves_a_copy_and_repair_only_touches_sharing_agents() {
        let sb = Sandbox::new();
        let claude = sb.native(Harness::Claude).join("CLAUDE.md");
        let codex = sb.native(Harness::Codex).join("AGENTS.md");
        write(&claude, "rules\n");
        fs::create_dir_all(sb.native(Harness::Codex)).unwrap();
        setup(&claude).unwrap();
        assert!(is_link(&codex));

        unshare(Harness::Codex).unwrap();
        assert!(!is_link(&codex));
        assert_eq!(fs::read_to_string(&codex).unwrap(), "rules\n");
        assert!(
            !HarnessSettings::load(Harness::Codex)
                .unwrap()
                .share_instructions
        );
        assert!(is_link(&claude), "the main file and Claude's link stay");

        // Claude drifts; codex keeps its own copy on purpose.
        platform::remove_link(&claude).unwrap();
        write(&claude, "changed\n");
        let done = repair(None).unwrap();
        assert_eq!(done.linked, vec![Harness::Claude]);
        assert!(is_link(&claude));
        assert!(!is_link(&codex));
    }

    #[test]
    fn a_lost_main_file_breaks_the_links_until_the_backup_is_restored() {
        let sb = Sandbox::new();
        let claude = sb.native(Harness::Claude).join("CLAUDE.md");
        write(&claude, "rules\n");
        setup(&claude).unwrap();
        fs::remove_file(main_file()).unwrap();
        assert_eq!(agent_state(&claude), State::Broken);
        restore().unwrap();
        assert_eq!(agent_state(&claude), State::Linked);
        assert_eq!(fs::read_to_string(&claude).unwrap(), "rules\n");
    }

    #[test]
    fn grok_follows_claude_and_accounts_reach_the_main_file_through_their_agent() {
        let sb = Sandbox::new();
        let claude = sb.native(Harness::Claude).join("CLAUDE.md");
        write(&claude, "rules\n");
        let work = crate::manage::create(Harness::Claude, "work").unwrap();
        setup(&claude).unwrap();
        crate::sync::apply(Harness::Claude, &work.config_dir(), &[]).unwrap();
        let reg = Registry::load().unwrap();
        let s = status(&reg);
        assert_eq!(s.agent(Harness::Grok).unwrap().state, State::FollowsClaude);
        let acc = s.accounts.iter().find(|a| a.key == work.key()).unwrap();
        assert_eq!(acc.state, State::Linked);
    }
}
