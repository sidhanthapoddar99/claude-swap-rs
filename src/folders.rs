//! Where a saved agent's folder is now. A save names the folder an agent ran
//! in, and that folder can be gone by the time the agent comes back: the
//! project was moved, or the agent's git worktree was removed.
//!
//! A move is learnt, never guessed from names alone: a program keeps its
//! folder when that is moved, so a terminal that still stands in it says where
//! it went. What was learnt is kept, as it also holds for agents that have no
//! terminal any more.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{fsx, paths};

/// One folder that was moved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Move {
    from: PathBuf,
    to: PathBuf,
}

/// The moves known on this computer, newest last.
#[derive(Debug, Default)]
pub(crate) struct Moves {
    list: Vec<Move>,
    changed: bool,
}

/// Where a folder is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Now {
    /// Where it was.
    Same,
    /// It was moved here.
    Moved(String),
    /// It was removed, and was part of the git repository here.
    Repo(String),
}

/// How many moves are kept.
const KEPT: usize = 100;

fn file() -> PathBuf {
    paths::root().join("herdr-moved.json")
}

/// The path, without the mark Linux puts on a program's folder once that is
/// removed.
fn plain(path: &str) -> &Path {
    Path::new(path.strip_suffix(" (deleted)").unwrap_or(path))
}

/// The highest folder of `path` that is not there.
fn top_missing(path: &Path) -> Option<&Path> {
    path.ancestors().take_while(|p| !p.is_dir()).last()
}

/// The git repository that held `gone`, by the nearest folder above it that
/// is still there. Never the home folder or the root, which some keep in git.
fn repository(gone: &Path) -> Option<&Path> {
    gone.ancestors()
        .skip_while(|p| !p.is_dir())
        .find(|p| p.join(".git").exists())
        .filter(|p| p.parent().is_some() && *p != paths::home())
}

impl Moves {
    /// The moves learnt before. A file that cannot be read is as none.
    pub(crate) fn load() -> Self {
        Self {
            list: fsx::read_json(&file()).ok().flatten().unwrap_or_default(),
            changed: false,
        }
    }

    /// Keep what was learnt since [`Moves::load`]. Best effort: an agent comes
    /// back all the same.
    pub(crate) fn store(&mut self) {
        if !std::mem::take(&mut self.changed) {
            return;
        }
        let over = self.list.len().saturating_sub(KEPT);
        self.list.drain(..over);
        let _ = fsx::write_json(&file(), &self.list);
    }

    /// A program that stood in `old` stands in `now`. That says where `old`
    /// went when it is gone and the folder has the same name: a program can
    /// also have gone to another folder, such as home after a restart of
    /// herdr. What moved is the highest folder that is missing.
    pub(crate) fn learn(&mut self, old: &str, now: &str) {
        let (old, now) = (plain(old), Path::new(now));
        if old.is_dir() || !now.is_dir() || old.file_name() != now.file_name() {
            return;
        }
        let Some(from) = top_missing(old) else { return };
        let below = old.strip_prefix(from).unwrap_or(Path::new(""));
        let depth = below.components().count();
        let found = if now.ends_with(below) {
            now.ancestors().nth(depth).map(|to| (from, to))
        } else {
            Some((old, now))
        };
        let Some((from, to)) = found else { return };
        let learnt = Move {
            from: from.to_owned(),
            to: to.to_owned(),
        };
        if !self.list.contains(&learnt) {
            self.list.retain(|m| m.from != learnt.from);
            self.list.push(learnt);
            self.changed = true;
        }
    }

    /// Where a folder that is gone was moved to, through as many moves as it
    /// took.
    fn moved(&self, old: &Path) -> Option<PathBuf> {
        let mut at = old.to_owned();
        for _ in 0..=self.list.len() {
            let (to, rest) = self
                .list
                .iter()
                .rev()
                .find_map(|m| Some((&m.to, at.strip_prefix(&m.from).ok()?)))?;
            // Joining nothing would leave a slash at the end.
            at = if rest.as_os_str().is_empty() {
                to.clone()
            } else {
                to.join(rest)
            };
            if at.is_dir() {
                return Some(at);
            }
        }
        None
    }

    /// Where `old` is now; none when nothing says.
    pub(crate) fn now(&self, old: &str) -> Option<Now> {
        let old = plain(old);
        if old.is_dir() {
            return Some(Now::Same);
        }
        let text = |p: &Path| p.to_str().map(str::to_string);
        if let Some(to) = self.moved(old) {
            return text(&to).map(Now::Moved);
        }
        // A removed worktree of a project that was moved as well.
        let in_moved = self
            .list
            .iter()
            .rev()
            .find_map(|m| Some(m.to.join(old.strip_prefix(&m.from).ok()?)));
        in_moved
            .as_deref()
            .and_then(repository)
            .or_else(|| repository(old))
            .and_then(text)
            .map(Now::Repo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Sandbox;
    use std::fs;

    fn s(p: &Path) -> &str {
        p.to_str().unwrap()
    }

    #[test]
    fn a_moved_project_is_found_for_its_worktrees_and_for_others_in_it() {
        let sb = Sandbox::new();
        let (a, b) = (sb.root().join("labs/app"), sb.root().join("cal/app"));
        fs::create_dir_all(sb.root().join("labs")).unwrap();
        fs::create_dir_all(b.join(".worktrees/one")).unwrap();
        let mut m = Moves::load();
        assert_eq!(m.now(s(&a)), None);
        // One agent in a worktree of it says where all of it went.
        m.learn(s(&a.join(".worktrees/one")), s(&b.join(".worktrees/one")));
        assert_eq!(m.now(s(&a)), Some(Now::Moved(s(&b).into())));
        m.store();
        let m = Moves::load();
        let one = b.join(".worktrees/one");
        assert_eq!(
            m.now(s(&a.join(".worktrees/one"))),
            Some(Now::Moved(s(&one).into()))
        );
        assert_eq!(m.now(s(&b)), Some(Now::Same));
        // A worktree that did not survive the move: the project, when in git.
        let two = a.join(".worktrees/two");
        assert_eq!(m.now(s(&two)), None);
        fs::create_dir(b.join(".git")).unwrap();
        assert_eq!(m.now(s(&two)), Some(Now::Repo(s(&b).into())));
    }

    #[test]
    fn a_terminal_that_went_elsewhere_says_nothing() {
        let sb = Sandbox::new();
        let home = sb.root().join("home/me");
        fs::create_dir_all(&home).unwrap();
        let gone = sb.root().join("labs/app");
        let mut m = Moves::default();
        m.learn(s(&gone), s(&home));
        m.learn(s(&gone), s(&sb.root().join("none/app")));
        assert_eq!(m.now(s(&gone)), None);
        // A folder that is there did not move, whatever else has its name.
        let there = sb.root().join("x/app");
        fs::create_dir_all(&there).unwrap();
        fs::create_dir_all(sb.root().join("y/app")).unwrap();
        m.learn(s(&there), s(&sb.root().join("y/app")));
        assert!(m.list.is_empty());
    }

    #[test]
    fn a_folder_moved_twice_is_followed() {
        let sb = Sandbox::new();
        let at = |d: &str| sb.root().join(d).join("app");
        let mut m = Moves::default();
        fs::create_dir_all(at("b")).unwrap();
        m.learn(s(&at("a")), s(&at("b")));
        fs::create_dir_all(sb.root().join("c")).unwrap();
        fs::rename(at("b"), at("c")).unwrap();
        m.learn(s(&at("b")), s(&at("c")));
        assert_eq!(m.now(s(&at("a"))), Some(Now::Moved(s(&at("c")).into())));
        // And back again: no endless loop, and right.
        fs::create_dir_all(sb.root().join("a")).unwrap();
        fs::rename(at("c"), at("a")).unwrap();
        assert_eq!(m.now(s(&at("a"))), Some(Now::Same));
        m.learn(s(&at("c")), s(&at("a")));
        assert_eq!(m.now(s(&at("b"))), Some(Now::Moved(s(&at("a")).into())));
        fs::remove_dir(at("a")).unwrap();
        assert_eq!(m.now(s(&at("b"))), None);
    }

    #[test]
    fn a_removed_worktree_is_its_repository_but_never_the_home_folder() {
        let sb = Sandbox::new();
        let repo = sb.root().join("code/app");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(repo.join(".worktrees")).unwrap();
        let m = Moves::default();
        let gone = format!("{} (deleted)", s(&repo.join(".worktrees/one")));
        assert_eq!(m.now(&gone), Some(Now::Repo(s(&repo).into())));
        fs::create_dir_all(paths::home().join(".git")).unwrap();
        assert_eq!(m.now(s(&paths::home().join("gone/app"))), None);
    }
}
