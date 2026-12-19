//! What a Codex that hides its process still shows: the locks it holds.
//!
//! The kernel lists every lock in `/proc/locks` with the pid that holds it
//! and the file it is on, for anyone to read. Codex keeps two kinds of file
//! locked for as long as it uses them: `thread-writer-locks/<id>.lock` for
//! each conversation it writes, and a `.lock` in a folder of its own under
//! its config dir's `tmp`. An exclusive lock has one holder, so the file
//! says which conversation, and which config dir, that process is on.

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::{is_id, proc_dir};

/// Device and inode, as the kernel names the file of a lock.
type File = (u64, u64, u64);

/// The files `pid` holds an exclusive `flock` on.
fn held(pid: u32) -> Vec<File> {
    let Ok(all) = std::fs::read_to_string(proc_dir().join("locks")) else {
        return Vec::new();
    };
    all.lines().filter_map(|line| held_by(line, pid)).collect()
}

/// `85: FLOCK  ADVISORY  WRITE 4242 103:0a:108043087 0 EOF`. A process that
/// waits for a lock has `->` before its kind, and holds nothing.
fn held_by(line: &str, pid: u32) -> Option<File> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let [_, "FLOCK", _, "WRITE", holder, file, ..] = words.as_slice() else {
        return None;
    };
    if holder.parse() != Ok(pid) {
        return None;
    }
    let mut parts = file.split(':');
    Some((
        u64::from_str_radix(parts.next()?, 16).ok()?,
        u64::from_str_radix(parts.next()?, 16).ok()?,
        parts.next()?.parse().ok()?,
    ))
}

fn file_id(path: &Path) -> Option<File> {
    let meta = std::fs::metadata(path).ok()?;
    let dev = meta.dev();
    Some((
        u64::from(libc::major(dev)),
        u64::from(libc::minor(dev)),
        meta.ino(),
    ))
}

fn entries(dir: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
}

/// Which of `dirs`, each a config dir with what it stands for, the Codex
/// `pid` runs on. None when it holds its lock in none of them, or in two.
pub(super) fn codex_home<T>(pid: u32, dirs: impl Iterator<Item = (T, PathBuf)>) -> Option<T> {
    let held = held(pid);
    if held.is_empty() {
        return None;
    }
    let own = |dir: &Path| {
        entries(&dir.join("tmp"))
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("arg0"))
            })
            .flat_map(|p| entries(&p).collect::<Vec<_>>())
            .filter_map(|p| file_id(&p.join(".lock")))
            .any(|file| held.contains(&file))
    };
    let mut on = dirs.filter(|(_, dir)| own(dir));
    let (found, _) = on.next()?;
    on.next().is_none().then_some(found)
}

/// The transcripts of the conversations the Codex `pid` writes. A
/// conversation whose transcript is not found makes the answer None: it may
/// be the one that matters.
pub(super) fn codex_rollouts(pid: u32, config_dir: &Path) -> Option<Vec<PathBuf>> {
    let held = held(pid);
    if held.is_empty() {
        return None;
    }
    let ids: Vec<String> = entries(&config_dir.join("thread-writer-locks"))
        .filter(|p| p.extension().is_some_and(|e| e == "lock"))
        .filter(|p| file_id(p).is_some_and(|file| held.contains(&file)))
        .filter_map(|p| Some(p.file_stem()?.to_str()?.to_owned()))
        .filter(|id| is_id(id))
        .collect();
    if ids.is_empty() {
        return None;
    }
    ids.iter()
        .map(|id| {
            ["sessions", "archived_sessions"]
                .into_iter()
                .find_map(|sub| crate::last_model::rollout_in(&config_dir.join(sub), id))
        })
        .collect()
}
