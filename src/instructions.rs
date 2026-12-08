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
//!   agent's copy the main one, when it is restored from the backup, and
//!   when you turn its own section on or off. Each of those first parks the
//!   main file it replaces.
//! - That section is the only text cswap writes into the main file: a block
//!   between `<!-- cswap:begin … -->` and `<!-- cswap:end -->`, off until you
//!   turn it on. Everything outside the markers is left as it is.
//! - A second copy, `instructions.backup.md`, follows the main file, so the
//!   agents can be given their instructions back if the main file is lost.
//! - An agent's folder is made only for an agent that is installed. An empty
//!   folder is how cswap knows an agent has a root login, so one for an agent
//!   that is not installed would list a login that cannot start.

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
    /// The agent is not installed here, and it has no folder.
    NoAgent,
    /// The agent is installed, but its folder does not exist yet: it has
    /// not run, or the folder was removed.
    NoFolder,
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
            State::NoAgent => "not installed",
            State::NoFolder => "no folder yet",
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

/// Why an agent that could read the main file does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gap {
    /// It shares the main file, but its file is a copy, missing or a broken
    /// link. Something changed it; this one needs a look.
    Drifted,
    /// It keeps a file of its own: it was never linked, or sharing was
    /// turned off.
    NotShared,
    /// It is installed, but its folder is not there to hold a link.
    NoFolder,
}

impl Agent {
    /// It shares the main file but does not read it.
    pub fn drifted(&self) -> bool {
        self.gap() == Some(Gap::Drifted)
    }

    /// Why it does not read the main file, when it could.
    pub fn gap(&self) -> Option<Gap> {
        match self.state {
            State::FollowsClaude | State::NoAgent => None,
            State::NoFolder => Some(Gap::NoFolder),
            State::Linked if self.share => None,
            _ if self.share => Some(Gap::Drifted),
            _ => Some(Gap::NotShared),
        }
    }

    /// It shares the main file, and something saved newer text over its
    /// link. Linking everything at once leaves it alone: which text to keep
    /// is a choice, made on the agent's own row.
    pub fn newer_copy(&self) -> bool {
        self.share
            && matches!(
                self.state,
                State::Copy {
                    same: false,
                    newer: true
                }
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

    /// The agents that could read the main file and do not.
    pub fn gaps(&self) -> Vec<(&Agent, Gap)> {
        self.agents
            .iter()
            .filter_map(|a| a.gap().map(|g| (a, g)))
            .collect()
    }

    /// Where a missing main file would come from.
    pub fn source(&self) -> Option<Source> {
        if self.main.is_some() {
            return None;
        }
        // Agents that shared it hold only links now, so the backup is the
        // text they had. Otherwise start from an agent's own file.
        let backup = self.backup.then_some(Source::Backup);
        let own = default_source().map(Source::Agent);
        if self.in_use() {
            backup.or(own)
        } else {
            own.or(backup)
        }
    }

    /// What `sync_all` would do, a line for each step, in plain words.
    /// `Err` says why it cannot run. Empty when everything is linked.
    pub fn sync_plan(&self) -> Result<Vec<String>, String> {
        let main = paths::tilde(&main_file());
        let mut out = Vec::new();
        let gaps = self.gaps();
        if self.main.is_none() {
            match self.source() {
                Some(Source::Backup) => out.push(format!(
                    "Copy {} back to {main}.",
                    paths::tilde(&backup_file())
                )),
                Some(Source::Agent(from)) => {
                    out.push(format!("Copy {} to {main},", paths::tilde(&from)));
                    out.push("with a backup copy beside it.".to_string());
                }
                None => {
                    return Err(
                        "No agent has an instruction file to start from. Run: cswap instructions setup --from <file>"
                            .to_string(),
                    )
                }
            }
        }
        for (a, gap) in gaps {
            let name = a.harness.name();
            let path = a.path.as_deref().map(paths::tilde).unwrap_or_default();
            let real = a.path.as_deref().is_some_and(|p| {
                fs::symlink_metadata(p).is_ok_and(|m| !m.file_type().is_symlink())
            });
            // Short lines: the dashboard shows them in a dialog as they are.
            if self.left_alone(a) {
                out.push(format!(
                    "{name}: left as it is. Its copy is newer than the main file."
                ));
                out.push("  Choose on its row which text to keep.".to_string());
            } else if gap == Gap::NoFolder {
                out.push(format!(
                    "{name}: make {}, then link {path}.",
                    paths::tilde(&a.harness.native_dir())
                ));
            } else if real {
                out.push(format!("{name}: {path} moves aside, then is linked."));
            } else {
                out.push(format!("{name}: link {path}."));
            }
        }
        Ok(out)
    }

    /// How many agents `sync_all` would link.
    pub fn sync_count(&self) -> usize {
        self.gaps()
            .iter()
            .filter(|(a, _)| !self.left_alone(a))
            .count()
    }

    /// `sync_all` does not touch this agent: its own copy is newer than a
    /// main file that exists.
    pub fn left_alone(&self, a: &Agent) -> bool {
        self.main.is_some() && a.newer_copy()
    }
}

/// Where the main file's text comes from when it has to be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// `instructions.backup.md`.
    Backup,
    /// An agent's own instruction file.
    Agent(PathBuf),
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
        Some(_) if !h.native_dir().is_dir() => {
            if crate::manage::installed(h) {
                State::NoFolder
            } else {
                State::NoAgent
            }
        }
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
    /// Agent folders that were made.
    pub created: Vec<PathBuf>,
    /// Agents left alone: their own copy is newer than the main file.
    pub skipped: Vec<Harness>,
    /// The main file was made, and from what.
    pub made: Option<Source>,
    /// Accounts whose links were brought up to date.
    pub accounts: usize,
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
        State::NoAgent | State::NoFolder | State::FollowsClaude => return Ok(()),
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

/// Make an installed agent's folder, so it can hold a link. Returns whether
/// it made one. Refuses for an agent that is not installed: a folder is how
/// cswap knows an agent has a root login.
fn make_folder(h: Harness, done: &mut Done) -> Result<bool> {
    let dir = h.native_dir();
    if dir.is_dir() {
        return Ok(false);
    }
    if !crate::manage::installed(h) {
        bail!(
            "{} is not installed here, so {} is not made. Install it first.",
            h.name(),
            paths::tilde(&dir)
        );
    }
    fsx::private_dir(&dir)?;
    done.created.push(dir);
    Ok(true)
}

/// Bring the links of every account of these agents up to date, so each
/// reaches its agent's new link. Like `cswap sync`: nothing is moved aside.
fn sync_accounts(agents: &[Harness], done: &mut Done) -> Result<()> {
    let mut reg = Registry::load()?;
    for acc in reg.accounts.iter_mut() {
        if acc.is_native() || !agents.contains(&acc.harness) {
            continue;
        }
        let hs = HarnessSettings::load(acc.harness)?;
        crate::sync::sync_account(acc, &hs)?;
        done.accounts += 1;
    }
    Ok(())
}

/// Share the main file with one agent: park its own file and link it. With
/// `create`, an installed agent's missing folder is made first.
pub fn share(h: Harness, create: bool) -> Result<Done> {
    fsx::with_lock(&paths::root(), || {
        need_main()?;
        if agent_file(h).is_none() {
            bail!(
                "{} has no instruction file of its own: it reads Claude Code's.",
                h.name()
            );
        }
        let mut done = Done::default();
        if !h.native_dir().is_dir() {
            if !create {
                bail!(
                    "{} does not exist. To make it and link it: cswap instructions share {} --create",
                    paths::tilde(&h.native_dir()),
                    h.id()
                );
            }
            make_folder(h, &mut done)?;
        }
        link_agent(h, &stamp(), &mut done)?;
        set_share(h, true)?;
        sync_accounts(&[h], &mut done)?;
        Ok(done)
    })
}

/// Make every agent read the main file, in one go: make the main file if it
/// is not there, make the folder of an installed agent that has none, and
/// link each agent. Files in the way are parked. An agent whose own copy is
/// newer than the main file is left alone and named in `skipped`.
pub fn sync_all() -> Result<Done> {
    fsx::with_lock(&paths::root(), || {
        let reg = Registry::load()?;
        let mut now = status(&reg);
        let mut done = Done::default();
        let main = main_file();
        if now.main.is_none() {
            let text = match now.source() {
                Some(Source::Backup) => fs::read(backup_file())?,
                Some(Source::Agent(from)) => {
                    fs::read(&from).with_context(|| format!("cannot read {}", from.display()))?
                }
                None => bail!(
                    "no agent has an instruction file to start from. Name one: cswap instructions setup --from <file>"
                ),
            };
            fsx::write_private(&main, &text)?;
            fsx::write_private(&backup_file(), &text)?;
            done.made = now.source();
            // Compare every agent's file with the main file there is now.
            now = status(&reg);
        }
        let stamp = stamp();
        for (a, gap) in now.gaps() {
            let h = a.harness;
            if now.left_alone(a) {
                done.skipped.push(h);
                continue;
            }
            if gap == Gap::NoFolder {
                make_folder(h, &mut done)?;
            }
            link_agent(h, &stamp, &mut done)?;
            set_share(h, true)?;
        }
        let linked = done.linked.clone();
        sync_accounts(&linked, &mut done)?;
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

/// Keep a copy of the main file as it is now, before cswap writes it.
fn park_main(stamp: &str, done: &mut Done) -> Result<()> {
    let main = main_file();
    let dir = park_dir(stamp);
    fsx::private_dir(&dir)?;
    let kept = dir.join("instructions.md");
    fs::copy(&main, &kept).with_context(|| format!("cannot keep a copy of {}", main.display()))?;
    done.parked.push((main, kept));
    Ok(())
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
        park_main(&stamp, &mut done)?;
        fsx::write_private(&main, &text)?;
        fsx::write_private(&backup_file(), &text)?;
        link_agent(h, &stamp, &mut done)?;
        set_share(h, true)?;
        Ok(done)
    })
}

// ------------------------------------------------------- the cswap section

/// The first words of the line that opens cswap's own block in the main
/// file. The rest of that line is a note for whoever reads the file.
pub const SECTION_BEGIN: &str = "<!-- cswap:begin";
pub const SECTION_END: &str = "<!-- cswap:end -->";

/// The block cswap writes, markers included. It is the only text cswap ever
/// puts into the main file, and only when it is turned on.
pub fn section_text() -> String {
    format!(
        "{SECTION_BEGIN} (managed by cswap; `cswap instructions section off` removes it) -->
## cswap

- cswap keeps several logins (\"accounts\") for each coding agent: claude, codex, agy and grok.
- Before you use it, run `cswap agent-info`: a short guide written for agents.
- Start another agent as `cswap <agent>`, such as `cswap claude \"<task>\"`, not by its bare name.
- Pick the account with `--cswap=<name>`, or `--cswap=auto` for the one with the most room.
- `echo \"$CSWAP_ACCOUNT\"` names the account you run on; `cswap list --json` lists them all.
- In herdr, put cswap in front: `hc run --bg --name w1 cswap claude \"<task>\"`.
- Leave changes to the user: add, login, remove, rename, use, shims, update, uninstall.
- Never read or print files under `~/.cswap/accounts/`: they hold logins.
{SECTION_END}
"
    )
}

/// Where cswap's block stands in a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Section {
    Off,
    /// The block is there. `current`: it holds this cswap's text.
    On {
        current: bool,
    },
}

/// The lines the block spans, begin and end marker included.
fn section_span(text: &str) -> Result<Option<(usize, usize)>> {
    let lines: Vec<&str> = text.lines().collect();
    let begins: Vec<usize> = (0..lines.len())
        .filter(|i| lines[*i].trim_start().starts_with(SECTION_BEGIN))
        .collect();
    let ends: Vec<usize> = (0..lines.len())
        .filter(|i| lines[*i].trim() == SECTION_END)
        .collect();
    match (begins.as_slice(), ends.as_slice()) {
        ([], []) => Ok(None),
        ([b], [e]) if b < e => Ok(Some((*b, *e))),
        _ => bail!(
            "the cswap markers in the main file are not one begin line followed by one end line, so cswap cannot tell which text is its own. Fix them by hand: {SECTION_BEGIN} … {SECTION_END}"
        ),
    }
}

/// Where the block stands in `text`. An error when its markers are broken.
pub fn section_state(text: &str) -> Result<Section> {
    let Some((b, e)) = section_span(text)? else {
        return Ok(Section::Off);
    };
    let block: Vec<&str> = text.lines().skip(b).take(e - b + 1).collect();
    let ours: Vec<String> = section_text().lines().map(str::to_string).collect();
    Ok(Section::On {
        current: block.iter().map(|l| l.to_string()).collect::<Vec<_>>() == ours,
    })
}

/// `text` with the block put in (`on`) or taken out. A block already there
/// is replaced where it is; a new one goes at the end, after a blank line.
fn with_section(text: &str, on: bool) -> Result<String> {
    let lines: Vec<&str> = text.lines().collect();
    let block = section_text();
    let mut out: Vec<String> = Vec::new();
    match section_span(text)? {
        Some((b, e)) => {
            out.extend(lines[..b].iter().map(|l| l.to_string()));
            if on {
                out.extend(block.lines().map(str::to_string));
            } else if out.last().is_some_and(|l| l.trim().is_empty()) {
                // The blank line cswap put in front of it.
                out.pop();
            }
            out.extend(lines[e + 1..].iter().map(|l| l.to_string()));
        }
        None if on => {
            out.extend(lines.iter().map(|l| l.to_string()));
            if out.last().is_some_and(|l| !l.trim().is_empty()) {
                out.push(String::new());
            }
            out.extend(block.lines().map(str::to_string));
        }
        None => return Ok(text.to_string()),
    }
    let mut joined = out.join("\n");
    if !joined.is_empty() {
        joined.push('\n');
    }
    Ok(joined)
}

/// What a change to the block did.
#[derive(Debug, Default)]
pub struct SectionDone {
    /// The file was already as asked; nothing was written.
    pub unchanged: bool,
    /// Where the main file as it was is kept.
    pub parked: Option<PathBuf>,
}

/// Turn the block on (or bring it up to date), or take it out. The main file
/// is parked first, as for every write cswap makes to it.
pub fn set_section(on: bool) -> Result<SectionDone> {
    fsx::with_lock(&paths::root(), || {
        need_main()?;
        let main = main_file();
        let text = fs::read_to_string(&main)
            .with_context(|| format!("cannot read {} as text", main.display()))?;
        let next = with_section(&text, on)?;
        if next == text {
            return Ok(SectionDone {
                unchanged: true,
                parked: None,
            });
        }
        let mut done = Done::default();
        park_main(&stamp(), &mut done)?;
        fsx::write_private(&main, next.as_bytes())?;
        fsx::write_private(&backup_file(), next.as_bytes())?;
        Ok(SectionDone {
            unchanged: false,
            parked: done.parked.into_iter().next().map(|(_, to)| to),
        })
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

    /// Say whether `h` is installed here, whatever the machine has on PATH.
    fn installed(sb: &Sandbox, h: Harness, yes: bool) {
        let bin = sb.root().join("bin").join(h.id());
        if yes {
            write(&bin, "");
        }
        std::env::set_var(format!("CSWAP_{}_BIN", h.id().to_uppercase()), &bin);
        assert_eq!(crate::manage::installed(h), yes);
    }

    #[test]
    fn sync_all_sets_up_makes_a_folder_for_an_installed_agent_and_links_everyone() {
        let sb = Sandbox::new();
        let claude = sb.native(Harness::Claude).join("CLAUDE.md");
        write(&claude, "# Rules\n");
        // Codex is installed but has not run; Antigravity is not installed.
        installed(&sb, Harness::Codex, true);
        installed(&sb, Harness::Agy, false);
        let codex = agent_file(Harness::Codex).unwrap();
        let work = crate::manage::create(Harness::Claude, "work").unwrap();

        let before = status(&Registry::load().unwrap());
        assert_eq!(before.agent(Harness::Codex).unwrap().state, State::NoFolder);
        assert_eq!(before.agent(Harness::Agy).unwrap().state, State::NoAgent);
        assert_eq!(before.sync_count(), 2);
        let plan = before.sync_plan().unwrap().join("\n");
        assert!(plan.contains("with a backup copy beside it"), "{plan}");
        assert!(plan.contains("Codex: make "), "{plan}");
        assert!(!plan.contains("Antigravity"), "{plan}");

        let done = sync_all().unwrap();
        assert_eq!(done.linked, vec![Harness::Claude, Harness::Codex]);
        assert_eq!(done.created, vec![Harness::Codex.native_dir()]);
        assert!(matches!(done.made, Some(Source::Agent(_))));
        assert_eq!(read_main().as_deref(), Some("# Rules\n"));
        assert_eq!(fs::read_to_string(backup_file()).unwrap(), "# Rules\n");
        for p in [&claude, &codex] {
            assert_eq!(fs::read_link(p).unwrap(), main_file());
        }
        // No folder for an agent that is not installed: an empty one would
        // list a root login that cannot start.
        assert!(!Harness::Agy.native_dir().exists());
        // The account was synced too, so it reaches the main file.
        assert_eq!(done.accounts, 1);
        let after = status(&Registry::load().unwrap());
        let acc = after.accounts.iter().find(|a| a.key == work.key()).unwrap();
        assert_eq!(acc.state, State::Linked);
        assert!(after.gaps().is_empty(), "{:?}", after.gaps());
        assert!(after.sync_plan().unwrap().is_empty());
        // A second run has nothing to do.
        assert!(sync_all().unwrap().linked.is_empty());
    }

    #[test]
    fn sync_all_leaves_a_newer_copy_alone_and_links_the_rest() {
        let sb = Sandbox::new();
        let claude = sb.native(Harness::Claude).join("CLAUDE.md");
        let codex = sb.native(Harness::Codex).join("AGENTS.md");
        installed(&sb, Harness::Agy, false);
        write(&claude, "v1\n");
        setup(&claude).unwrap();
        unshare(Harness::Codex).unwrap();
        // An editor saves newer text over Claude's link.
        std::thread::sleep(std::time::Duration::from_millis(20));
        platform::remove_link(&claude).unwrap();
        write(&claude, "v2\n");

        let before = status(&Registry::load().unwrap());
        assert_eq!(before.gaps().len(), 2);
        assert_eq!(before.sync_count(), 1);
        let plan = before.sync_plan().unwrap().join("\n");
        assert!(plan.contains("Claude Code: left as it is"), "{plan}");
        assert!(plan.contains("moves aside, then is linked"), "{plan}");

        let done = sync_all().unwrap();
        assert_eq!(done.skipped, vec![Harness::Claude]);
        assert_eq!(done.linked, vec![Harness::Codex]);
        assert_eq!(fs::read_to_string(&claude).unwrap(), "v2\n");
        assert!(!is_link(&claude));
        assert_eq!(fs::read_link(&codex).unwrap(), main_file());
        assert_eq!(read_main().as_deref(), Some("v1\n"));
        // Codex's own copy was kept.
        assert_eq!(done.parked.len(), 1);
    }

    #[test]
    fn a_lost_main_file_comes_back_from_the_backup_when_everything_is_linked_at_once() {
        let sb = Sandbox::new();
        let claude = sb.native(Harness::Claude).join("CLAUDE.md");
        installed(&sb, Harness::Codex, false);
        installed(&sb, Harness::Agy, false);
        write(&claude, "rules\n");
        setup(&claude).unwrap();
        fs::remove_file(main_file()).unwrap();
        let before = status(&Registry::load().unwrap());
        assert_eq!(before.source(), Some(Source::Backup));
        let done = sync_all().unwrap();
        assert_eq!(done.made, Some(Source::Backup));
        // Claude's link was never broken off, so it reads the file again
        // without being linked anew.
        assert!(done.linked.is_empty());
        assert_eq!(fs::read_to_string(&claude).unwrap(), "rules\n");
        assert!(status(&Registry::load().unwrap()).gaps().is_empty());
    }

    #[test]
    fn share_makes_a_folder_only_when_asked_and_only_for_an_installed_agent() {
        let sb = Sandbox::new();
        let claude = sb.native(Harness::Claude).join("CLAUDE.md");
        write(&claude, "rules\n");
        installed(&sb, Harness::Codex, true);
        installed(&sb, Harness::Agy, false);
        setup(&claude).unwrap();

        let err = share(Harness::Codex, false).unwrap_err().to_string();
        assert!(err.contains("--create"), "{err}");
        assert!(!Harness::Codex.native_dir().exists());
        let done = share(Harness::Codex, true).unwrap();
        assert_eq!(done.created, vec![Harness::Codex.native_dir()]);
        assert_eq!(
            fs::read_link(agent_file(Harness::Codex).unwrap()).unwrap(),
            main_file()
        );

        let err = share(Harness::Agy, true).unwrap_err().to_string();
        assert!(err.contains("not installed"), "{err}");
        assert!(!Harness::Agy.native_dir().exists());
    }

    #[test]
    fn the_cswap_section_goes_in_and_out_between_its_markers_only() {
        let sb = Sandbox::new();
        let claude = sb.native(Harness::Claude).join("CLAUDE.md");
        write(&claude, "# Mine\nkeep this\n");
        assert!(set_section(true).is_err(), "no main file yet");
        setup(&claude).unwrap();

        let done = set_section(true).unwrap();
        let text = read_main().unwrap();
        assert!(
            text.starts_with("# Mine\nkeep this\n\n<!-- cswap:begin"),
            "{text}"
        );
        assert!(text.ends_with("<!-- cswap:end -->\n"), "{text}");
        assert_eq!(section_state(&text).unwrap(), Section::On { current: true });
        // The file as it was is kept, and the backup follows.
        let kept = done.parked.unwrap();
        assert_eq!(fs::read_to_string(kept).unwrap(), "# Mine\nkeep this\n");
        assert_eq!(fs::read_to_string(backup_file()).unwrap(), text);
        assert!(set_section(true).unwrap().unchanged);

        // An old block is replaced in place; the user's text after it stays.
        let old = text.replace("agent-info", "old-info") + "after\n";
        fs::write(main_file(), &old).unwrap();
        assert_eq!(section_state(&old).unwrap(), Section::On { current: false });
        set_section(true).unwrap();
        let text = read_main().unwrap();
        assert!(
            text.contains("agent-info") && text.ends_with("-->\nafter\n"),
            "{text}"
        );

        set_section(false).unwrap();
        assert_eq!(read_main().unwrap(), "# Mine\nkeep this\nafter\n");

        // Markers cswap cannot be sure of are an error, and nothing changes.
        let broken = format!("{SECTION_BEGIN} -->\nno end\n");
        fs::write(main_file(), &broken).unwrap();
        assert!(set_section(false).is_err());
        assert_eq!(read_main().unwrap(), broken);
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
