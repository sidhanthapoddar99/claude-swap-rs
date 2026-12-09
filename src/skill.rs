//! The cswap skill: a SKILL.md that teaches an agent when and how to use
//! cswap, and how to install it on a machine that has none.
//!
//! The text is built into the binary. cswap keeps a copy in its own folder,
//! `~/.cswap/skills/cswap/`, and each agent's skills folder gets a link to
//! that folder, so a newer cswap brings its newer text to every agent at
//! once. The copy is brought up to date whenever the dashboard opens and by
//! every `cswap skill` command.
//!
//! The folders each agent reads, from its vendor's docs:
//! - Claude Code: `~/.claude/skills/<name>/SKILL.md`.
//! - Codex and Grok: `~/.agents/skills/` (Codex reads no skills folder under
//!   `~/.codex`; Grok reads this one beside its own `~/.grok/skills`).
//! - Antigravity: `~/.gemini/config/skills/`, shared by its CLI, app and IDE.
//!
//! Only a link cswap made is ever removed. Anything else already called
//! `cswap` in a skills folder is someone's own and is left alone.

use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

use crate::harness::Harness;
use crate::{fsx, manage, paths, platform};

/// The skill's text, as this cswap knows it.
pub const TEXT: &str = include_str!("../integrations/skills/cswap/SKILL.md");

/// The folder that holds cswap's copy, the one every link points at.
pub fn copy_dir() -> PathBuf {
    paths::root().join("skills").join("cswap")
}

/// Marker file inside a fallback copied skill directory (used on Windows when
/// neither a junction nor a symlink can be created).
const MANAGED_MARKER: &str = ".cswap-managed";

fn copy_installed() -> Result<bool> {
    Ok(copy_dir().try_exists()?)
}

pub fn extension_changed() -> Result<Option<bool>> {
    if !copy_installed()? {
        return Ok(None);
    }
    Ok(Some(!changed_copies()?.is_empty()))
}

pub fn refresh() -> Result<Option<Vec<String>>> {
    if !copy_installed()? {
        return Ok(None);
    }
    refresh_copy().map(Some)
}

fn changed_copies() -> Result<Vec<PathBuf>> {
    let mut files = vec![copy_dir().join("SKILL.md")];
    files.extend(
        targets()
            .into_iter()
            .map(|t| t.link())
            .filter(|link| is_managed_copy(link))
            .map(|dir| dir.join("SKILL.md")),
    );
    let mut changed = Vec::new();
    for file in files {
        match fs::read(&file) {
            Ok(bytes) if bytes == TEXT.as_bytes() => continue,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", file.display())),
        }
        changed.push(file);
    }
    Ok(changed)
}

/// Write only changed copies. Agent links already read the shared file.
pub fn refresh_copy() -> Result<Vec<String>> {
    let mut changed = Vec::new();
    for file in changed_copies()? {
        fsx::write_private(&file, TEXT.as_bytes())?;
        changed.push(paths::tilde(&file));
    }
    Ok(changed)
}

/// One skills folder and the agents that read it.
#[derive(Debug, Clone)]
pub struct Target {
    /// The skills folder; the link is `<dir>/cswap`.
    pub dir: PathBuf,
    pub readers: Vec<Harness>,
    /// A folder that must exist first: the agent's own. cswap does not make
    /// an agent's folder; that is how it knows an agent has a login.
    pub needs: Option<PathBuf>,
}

impl Target {
    pub fn link(&self) -> PathBuf {
        self.dir.join("cswap")
    }

    pub fn names(&self) -> String {
        let names: Vec<&str> = self.readers.iter().map(|h| h.name()).collect();
        names.join(" and ")
    }
}

pub fn targets() -> Vec<Target> {
    let claude = Harness::Claude.native_dir();
    let agy = Harness::Agy.native_dir();
    vec![
        Target {
            dir: claude.join("skills"),
            readers: vec![Harness::Claude],
            needs: Some(claude),
        },
        Target {
            dir: paths::home().join(".agents").join("skills"),
            readers: vec![Harness::Codex, Harness::Grok],
            needs: None,
        },
        Target {
            dir: agy.join("config").join("skills"),
            readers: vec![Harness::Agy],
            needs: Some(agy),
        },
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// The link is there and leads to cswap's copy.
    Linked,
    /// Nothing is there yet.
    Free,
    /// Something else is called `cswap` there: a folder, a file, or a link
    /// that leads elsewhere.
    Taken,
    /// None of its agents is installed.
    NoAgent,
    /// Its agent is installed, but has no folder yet: it has not run.
    NoFolder,
}

impl State {
    pub fn word(&self) -> &'static str {
        match self {
            State::Linked => "linked",
            State::Free => "not linked",
            State::Taken => "something else is there",
            State::NoAgent => "not installed",
            State::NoFolder => "no folder yet: run the agent once",
        }
    }
}

#[cfg(not(windows))]
fn same_target(a: &Path, b: &Path) -> bool {
    a == b
}

#[cfg(windows)]
fn same_target(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    let strip = |p: &Path| {
        p.to_str()
            .and_then(|s| s.strip_prefix(r"\\?\"))
            .map(PathBuf::from)
            .unwrap_or_else(|| p.to_path_buf())
    };
    strip(a) == strip(b)
}

fn is_managed_copy(link: &Path) -> bool {
    fs::symlink_metadata(link).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
        && link.join(MANAGED_MARKER).is_file()
}

fn is_ours(link: &Path) -> bool {
    (fs::symlink_metadata(link).is_ok_and(|m| m.file_type().is_symlink())
        && fs::read_link(link).is_ok_and(|t| same_target(&t, &copy_dir())))
        || is_managed_copy(link)
}

pub fn state(t: &Target) -> State {
    let link = t.link();
    if is_ours(&link) {
        return State::Linked;
    }
    if fs::symlink_metadata(&link).is_ok() {
        return State::Taken;
    }
    if !t.readers.iter().any(|h| manage::installed(*h)) {
        return State::NoAgent;
    }
    if t.needs.as_deref().is_some_and(|d| !d.is_dir()) {
        return State::NoFolder;
    }
    State::Free
}

/// What `install` did.
#[derive(Debug, Default)]
pub struct Done {
    pub linked: Vec<PathBuf>,
    /// Links that were there already.
    pub had: Vec<PathBuf>,
    /// Folders left alone, and why.
    pub left: Vec<(PathBuf, State)>,
}

/// Link the skill into every skills folder whose agent is installed.
pub fn install() -> Result<Done> {
    refresh_copy()?;
    let mut done = Done::default();
    for t in targets() {
        match state(&t) {
            State::Linked => done.had.push(t.link()),
            State::Free => {
                fs::create_dir_all(&t.dir)
                    .with_context(|| format!("cannot make {}", t.dir.display()))?;
                if let Err(err) = platform::dir_link(&copy_dir(), &t.link()) {
                    if cfg!(windows) {
                        fs::create_dir_all(t.link()).with_context(|| {
                            format!("cannot make the skill copy {}", t.link().display())
                        })?;
                        fsx::write_private(&t.link().join("SKILL.md"), TEXT.as_bytes())?;
                        fsx::write_private(&t.link().join(MANAGED_MARKER), b"cswap\n")?;
                    } else {
                        return Err(err).with_context(|| {
                            format!("cannot make the link {}", t.link().display())
                        });
                    }
                }
                done.linked.push(t.link());
            }
            State::NoAgent => {}
            other => done.left.push((t.link(), other)),
        }
    }
    Ok(done)
}

/// Remove every link (or managed copy) cswap made. Returns the ones it removed.
pub fn remove() -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for t in targets() {
        let link = t.link();
        if is_managed_copy(&link) {
            let _ = fs::remove_file(link.join("SKILL.md"));
            let _ = fs::remove_file(link.join(MANAGED_MARKER));
            let _ = fs::remove_dir(&link);
            out.push(link);
        } else if is_ours(&link) {
            platform::remove_link(&link)
                .with_context(|| format!("cannot remove {}", link.display()))?;
            out.push(link);
        }
    }
    Ok(out)
}

// ------------------------------------------------------------- the command

/// `cswap skill`: where the skill is linked. Read-only: does not write files.
pub fn status_cmd() -> Result<()> {
    let p = crate::text::Paint::stdout();
    println!(
        "The cswap skill: {}",
        paths::tilde(&copy_dir().join("SKILL.md"))
    );
    for t in targets() {
        let s = state(&t);
        let mark = match s {
            State::Linked => p.ok("✓"),
            State::Taken => p.warn("▲"),
            _ => p.dim("○"),
        };
        println!(
            "  {mark} {} {}  {}",
            crate::text::fit(&t.names(), 22),
            crate::text::fit(&paths::tilde(&t.link()), 30),
            p.dim(s.word())
        );
    }
    println!();
    println!(
        "{}",
        p.dim("Link it with: cswap skill install · remove the links with: cswap skill remove")
    );
    Ok(())
}

/// `cswap skill install`: say where the links go, ask, link.
pub fn install_cmd(yes: bool, ask: impl Fn(&str) -> Result<bool>) -> Result<()> {
    let todo: Vec<Target> = targets()
        .into_iter()
        .filter(|t| state(t) == State::Free)
        .collect();
    if todo.is_empty() {
        return report(&install()?);
    }
    println!(
        "Each of these becomes a link to {}:",
        paths::tilde(&copy_dir())
    );
    for t in &todo {
        println!("  {}  for {}", paths::tilde(&t.link()), t.names());
    }
    if !yes && !ask("Link the cswap skill?")? {
        println!("Nothing was linked.");
        return Ok(());
    }
    report(&install()?)
}

fn report(done: &Done) -> Result<()> {
    let p = crate::text::Paint::stdout();
    for l in &done.linked {
        println!("{} linked {}", p.ok("✓"), paths::tilde(l));
    }
    for l in &done.had {
        println!("{} {} was linked already", p.ok("✓"), paths::tilde(l));
    }
    for (l, s) in &done.left {
        println!(
            "{} {}: {}, so it was left alone",
            p.warn("▲"),
            paths::tilde(l),
            s.word()
        );
    }
    if done.linked.is_empty() && done.had.is_empty() && done.left.is_empty() {
        println!("No agent is installed, so there is nowhere to link the skill.");
    }
    Ok(())
}

pub fn remove_cmd() -> Result<()> {
    let gone = remove()?;
    if gone.is_empty() {
        println!("No cswap skill link to remove.");
    }
    for l in gone {
        println!("Removed {}", paths::tilde(&l));
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::testutil::Sandbox;

    #[test]
    fn the_skill_is_linked_only_where_an_agent_can_read_it_and_removed_exactly() {
        let sb = Sandbox::new();
        sb.fake_agents();
        // Claude Code has its folder; Antigravity is installed but never ran.
        sb.native(Harness::Claude);
        // Someone has a skill of their own called cswap for Codex and Grok.
        let own = paths::home().join(".agents/skills/cswap");
        fs::create_dir_all(&own).unwrap();

        let done = install().unwrap();
        let claude = Harness::Claude.native_dir().join("skills/cswap");
        assert_eq!(done.linked, vec![claude.clone()]);
        assert_eq!(fs::read_to_string(claude.join("SKILL.md")).unwrap(), TEXT);
        let left: Vec<State> = done.left.iter().map(|(_, s)| s.clone()).collect();
        assert_eq!(left, vec![State::Taken, State::NoFolder]);
        assert!(
            !Harness::Agy.native_dir().exists(),
            "no folder is made for an agent"
        );

        // A second run changes nothing; remove takes only cswap's own link.
        assert_eq!(install().unwrap().had, vec![claude.clone()]);
        assert_eq!(remove().unwrap(), vec![claude.clone()]);
        assert!(fs::symlink_metadata(&claude).is_err());
        assert!(own.is_dir());
    }

    #[test]
    fn status_is_read_only_and_does_not_create_the_skill_copy() {
        let _sb = Sandbox::new();
        status_cmd().unwrap();
        assert!(!copy_dir().exists());
    }
}
