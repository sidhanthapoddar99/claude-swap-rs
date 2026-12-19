//! Small filesystem helpers: private atomic writes, JSON files, atomic links
//! and an advisory lock.

use anyhow::{Context, Result};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::Write;

use crate::platform;
use std::path::{Path, PathBuf};

/// Create a directory (and its parents) readable by the owner only.
pub fn private_dir(path: &Path) -> Result<()> {
    // Every directory this call creates is made private, not only the last:
    // the first write into `~/.cswap/a/b` must not leave `~/.cswap` open.
    let missing: Vec<&Path> = path.ancestors().take_while(|p| !p.exists()).collect();
    fs::create_dir_all(path).with_context(|| format!("cannot create {}", path.display()))?;
    for dir in missing {
        platform::make_private(dir, true)?;
    }
    platform::make_private(path, true)?;
    Ok(())
}

/// Write `contents` to `path` with mode 0600, by writing a sibling and
/// renaming it over the target. A reader never sees half a file.
pub fn write_private(path: &Path, contents: &[u8]) -> Result<()> {
    replace_private(path, contents, true)
}

/// `write_private` for a file that means nothing after a crash: it does not
/// wait for the disk.
#[cfg(target_os = "linux")]
pub fn write_private_unsynced(path: &Path, contents: &[u8]) -> Result<()> {
    replace_private(path, contents, false)
}

fn replace_private(path: &Path, contents: &[u8], sync: bool) -> Result<()> {
    let parent = path.parent().context("path has no parent")?;
    if !parent.exists() {
        private_dir(parent)?;
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = parent.join(format!(".{name}.cswap-tmp.{}", std::process::id()));
    {
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        let mut f = platform::private_open(&mut opts)
            .open(&tmp)
            .with_context(|| format!("cannot write {}", tmp.display()))?;
        f.write_all(contents)?;
        if sync {
            f.sync_all().ok();
        }
    }
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    Ok(())
}

pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    write_private(path, text.as_bytes())
}

/// Read a JSON file into `T`. A missing file is `Ok(None)`; a file that does
/// not parse is an error, because overwriting it with defaults would lose it.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    serde_json::from_str(&text)
        .map(Some)
        .with_context(|| format!("{} is not valid JSON for cswap", path.display()))
}

/// Read any JSON file as a loose value; `None` when missing or unparseable.
pub fn read_value(path: &Path) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// How much of a file [`rfind_line`] reads at a time.
pub(crate) const LINE_CHUNK: u64 = 256 * 1024;

/// The value `f` gives for the last line of `file` it gives one for, read
/// back from the end in chunks, so a log of tens of megabytes costs only
/// its tail. Past `tail` bytes from the end nothing more is read, and the
/// answer is none. `f` sees only whole lines: a line a chunk cuts waits for
/// the chunk before it. Each byte is read and copied a fixed number of
/// times, however long its line.
pub fn rfind_line<T>(
    file: &mut File,
    tail: u64,
    mut f: impl FnMut(&[u8]) -> Option<T>,
) -> Option<T> {
    use std::io::{Read, Seek, SeekFrom};
    let len = file.metadata().ok()?.len();
    let mut end = len;
    // The pieces of a line cut by the chunks after this one, latest first.
    let mut cut: Vec<Vec<u8>> = Vec::new();
    while end > 0 && len - end < tail {
        let start = end.saturating_sub(LINE_CHUNK);
        let mut chunk = vec![0; usize::try_from(end - start).ok()?];
        file.seek(SeekFrom::Start(start)).ok()?;
        file.read_exact(&mut chunk).ok()?;
        end = start;
        // Unless this chunk starts the file, its first line may be cut: it
        // waits for the chunk before, and what follows it is read now.
        let first = match (start, memchr::memchr(b'\n', &chunk)) {
            (0, _) => 0,
            (_, Some(at)) => at,
            (_, None) => {
                cut.push(chunk);
                continue;
            }
        };
        let from = if start == 0 { 0 } else { first + 1 };
        let whole;
        let body: &[u8] = if cut.is_empty() {
            &chunk[from..]
        } else {
            let mut joined = chunk[from..].to_vec();
            for piece in cut.drain(..).rev() {
                joined.extend_from_slice(&piece);
            }
            whole = joined;
            &whole
        };
        if let Some(found) = body.split(|b| *b == b'\n').rev().find_map(&mut f) {
            return Some(found);
        }
        chunk.truncate(first);
        cut.push(chunk);
    }
    None
}

/// The one of `paths` changed last; of two changed at once, the first.
pub fn newest(paths: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for path in paths {
        let Ok(changed) = fs::metadata(&path).and_then(|m| m.modified()) else {
            continue;
        };
        if best.as_ref().is_none_or(|(at, _)| changed > *at) {
            best = Some((changed, path));
        }
    }
    best.map(|(_, path)| path)
}

/// Point `link` at `target` without ever leaving the path absent.
///
/// Removing then linking opens a window in which a running agent finds nothing
/// at the path and creates a real directory there, which then hides the shared
/// one for good. A rename over the old link has no such window.
pub fn link_atomic(target: &Path, link: &Path) -> Result<()> {
    let name = link.file_name().unwrap_or_default().to_string_lossy();
    let tmp = link.with_file_name(format!(".cswap-link.{name}"));
    let _ = platform::remove_link(&tmp);
    platform::symlink(target, &tmp)
        .with_context(|| format!("cannot stage a link at {}", tmp.display()))?;
    let mut moved = fs::rename(&tmp, link);
    if moved.is_err() && cfg!(windows) {
        // Windows cannot rename over a directory link: take the old one away
        // first. This is the one place the path is briefly absent.
        let _ = platform::remove_link(link);
        moved = fs::rename(&tmp, link);
    }
    moved.inspect_err(|_| {
        let _ = platform::remove_link(&tmp);
    })?;
    Ok(())
}

/// Hold an exclusive advisory lock on `<dir>/.lock` while `f` runs, so two
/// cswap processes never interleave a read-modify-write of the same file.
pub fn with_lock<T>(dir: &Path, f: impl FnOnce() -> Result<T>) -> Result<T> {
    let lock = lock_file(dir)?;
    lock.lock()?;
    let out = f();
    let _ = lock.unlock();
    out
}

/// The same, but `None` at once, without `f`, when the lock is already held.
pub fn try_with_lock<T>(dir: &Path, f: impl FnOnce() -> Result<T>) -> Result<Option<T>> {
    let lock = lock_file(dir)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(TryLockError::Error(e)) => return Err(e.into()),
    }
    let out = f();
    let _ = lock.unlock();
    out.map(Some)
}

/// Does another process hold `<dir>/.lock` now, as `with_lock` holds it?
/// Asks with a shared lock, so two that ask at once do not see each other.
pub fn lock_held(dir: &Path) -> Result<bool> {
    let lock = lock_file(dir)?;
    match lock.try_lock_shared() {
        Ok(()) => {
            let _ = lock.unlock();
            Ok(false)
        }
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

fn lock_file(dir: &Path) -> Result<File> {
    if !dir.exists() {
        private_dir(dir)?;
    }
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(false);
    Ok(platform::private_open(&mut opts).open(dir.join(".lock"))?)
}

/// Find `name` on `PATH`, skipping `skip` (cswap itself, when it is installed
/// under an agent's name).
pub fn which(name: &str, skip: Option<&Path>) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let names = platform::program_names(name);
    for dir in std::env::split_paths(&path) {
        for file in &names {
            let candidate = dir.join(file);
            let Ok(md) = fs::metadata(&candidate) else {
                continue;
            };
            if !platform::is_program(&md) {
                continue;
            }
            if let Some(skip) = skip {
                if fs::canonicalize(&candidate).ok().as_deref() == Some(skip) {
                    continue;
                }
            }
            return Some(candidate);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn private_write_is_0600_and_replaces() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a/b.json");
        write_private(&p, b"one").unwrap();
        write_private(&p, b"two").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "two");
        let mode = fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // No temp file is left behind.
        assert_eq!(fs::read_dir(p.parent().unwrap()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn every_directory_a_write_creates_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        write_private(&dir.path().join("root/harness/claude/settings.json"), b"{}").unwrap();
        for sub in ["root", "root/harness", "root/harness/claude"] {
            let mode = fs::metadata(dir.path().join(sub))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700, "{sub}");
        }
    }

    #[test]
    fn link_atomic_retargets_an_existing_link() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, l) = (
            dir.path().join("a"),
            dir.path().join("b"),
            dir.path().join("l"),
        );
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        link_atomic(&a, &l).unwrap();
        link_atomic(&b, &l).unwrap();
        assert_eq!(fs::read_link(&l).unwrap(), b);
    }

    #[test]
    fn a_held_lock_is_not_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let try_it = || try_with_lock(dir.path(), || Ok(1)).unwrap();
        assert_eq!(try_it(), Some(1));
        with_lock(dir.path(), || {
            assert_eq!(try_it(), None);
            Ok(())
        })
        .unwrap();
        assert_eq!(try_it(), Some(1));
        assert!(try_with_lock(dir.path(), || anyhow::bail!("no") as Result<()>).is_err());
        assert_eq!(try_it(), Some(1));
    }

    #[test]
    fn missing_json_is_none_and_bad_json_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.json");
        assert!(read_json::<Value>(&p).unwrap().is_none());
        fs::write(&p, "{nope").unwrap();
        assert!(read_json::<Value>(&p).is_err());
    }

    #[test]
    fn a_line_back_from_the_end_is_found_only_within_the_tail() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("log.jsonl");
        let filler = "x".repeat(1000);
        let mut text = String::from("wanted\n");
        for _ in 0..1000 {
            text.push_str(&filler);
            text.push('\n');
        }
        // A line longer than a chunk, cut by several chunks, comes whole.
        let long = "y".repeat(3 * LINE_CHUNK as usize);
        text.push_str(&format!("long{long}\nlast\n"));
        fs::write(&p, &text).unwrap();
        let find = |tail: u64, what: &'static str| {
            let mut file = File::open(&p).unwrap();
            rfind_line(&mut file, tail, |line| {
                line.starts_with(what.as_bytes()).then_some(line.len())
            })
        };
        assert_eq!(find(LINE_CHUNK, "last"), Some(4));
        assert_eq!(find(LINE_CHUNK, "wanted"), None);
        assert_eq!(find(64 * LINE_CHUNK, "wanted"), Some(6));
        assert_eq!(find(64 * LINE_CHUNK, "long"), Some(4 + long.len()));
    }

    #[test]
    fn the_newest_of_several_files_counts() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&a, "").unwrap();
        fs::write(&b, "").unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        File::options()
            .write(true)
            .open(&a)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert_eq!(newest([a.clone(), b.clone()]), Some(b.clone()));
        assert_eq!(newest([dir.path().join("missing"), a.clone()]), Some(a));
        assert_eq!(newest(Vec::new()), None);
    }
}
