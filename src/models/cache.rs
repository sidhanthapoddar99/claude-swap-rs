//! The model lists that worked, kept so a call answers at once.
//!
//! A list younger than ten minutes is fresh: it is shown as it is. One up to
//! twelve hours old is stale: it is shown at once, and one silent background
//! `cswap models --refresh --background` reads every list again for the next
//! call. Older than that it has expired and is read live in the foreground.
//! A lock file lets only one background refresh run at a time. Failures are
//! never kept, so a list that cannot be read is always reported as an error.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

use super::Listing;
use crate::harness::Harness;
use crate::{fsx, paths, platform};

/// Younger than this, a list is shown with no refresh.
pub const FRESH_SECS: i64 = 600;
/// Older than this, a list is read again before it is shown.
pub const KEEP_SECS: i64 = 12 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    /// Shown as it is.
    Fresh,
    /// Shown, and a background refresh is started.
    Stale,
    /// Read live instead.
    Expired,
}

/// How usable a list of this age is. A list from the future (a clock that
/// went back) counts as expired, since its age cannot be told.
pub fn freshness(age_secs: i64) -> Freshness {
    match age_secs {
        a if (0..FRESH_SECS).contains(&a) => Freshness::Fresh,
        a if (FRESH_SECS..KEEP_SECS).contains(&a) => Freshness::Stale,
        _ => Freshness::Expired,
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Cache {
    pub listings: BTreeMap<String, Listing>,
}

/// `~/.cswap/cache/models/`: the cache file and its two locks.
pub fn dir() -> PathBuf {
    paths::cache_dir().join("models")
}

fn file(dir: &Path) -> PathBuf {
    dir.join("cache.json")
}

impl Cache {
    /// The cache in `dir`; empty when there is none or it does not parse.
    pub fn load(dir: &Path) -> Cache {
        fsx::read_json::<Cache>(&file(dir))
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    /// The kept list for `h` when it was read on `account` and has not
    /// expired, marked as cached, with its age and freshness.
    pub fn lookup(
        &self,
        h: Harness,
        account: &str,
        now: DateTime<Utc>,
    ) -> Option<(Listing, Freshness)> {
        let l = self.listings.get(h.id())?;
        if l.error.is_some() || l.account.as_deref() != Some(account) {
            return None;
        }
        let age = (now - l.read_at?).num_seconds();
        match freshness(age) {
            Freshness::Expired => None,
            f => Some((
                Listing {
                    cached: true,
                    age_seconds: Some(age),
                    ..l.clone()
                },
                f,
            )),
        }
    }
}

/// Keep the lists in `listings` that were read just now and worked. The
/// read, change and write happen under a lock, and the write is atomic, so
/// a background refresh and a foreground call never lose each other's
/// lists or leave half a file. Best effort: a cache that cannot be written
/// only costs the next call its speed.
pub fn store(dir: &Path, listings: &[Listing]) {
    let _ = fsx::with_lock(dir, || {
        let mut cache = Cache::load(dir);
        for l in listings.iter().filter(|l| l.error.is_none() && !l.cached) {
            cache.listings.insert(l.harness.clone(), l.clone());
        }
        fsx::write_json(&file(dir), &cache)
    });
}

/// The background refresh's lock: held for as long as the returned file is
/// open, which is the refresh's whole run. `None` while another process
/// holds it, so a second refresh does not start.
pub fn try_refresh_lock(dir: &Path) -> Option<File> {
    fsx::private_dir(dir).ok()?;
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(false);
    let lock = platform::private_open(&mut opts)
        .open(dir.join("refresh.lock"))
        .ok()?;
    lock.try_lock().ok()?;
    Some(lock)
}

/// Is a background refresh running now?
pub fn refreshing(dir: &Path) -> bool {
    try_refresh_lock(dir).is_none()
}

/// Start `cswap models --refresh --background`, silent and on its own: no
/// input, no output, and out of this terminal's process group, so a Ctrl-C
/// here does not stop it. It takes the lock itself and leaves at once when
/// another refresh holds it.
pub fn spawn_refresh() {
    if refreshing(&dir()) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["models", "--refresh", "--background"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    if let Ok(mut child) = cmd.spawn() {
        // Reap it if this process is still here when it ends.
        std::thread::spawn(move || child.wait());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn listing(account: &str, read_at: DateTime<Utc>) -> Listing {
        Listing {
            read_at: Some(read_at),
            ..Listing::new(Harness::Codex, Some(account.to_string()))
        }
    }

    #[test]
    fn ages_map_to_fresh_stale_and_expired() {
        assert_eq!(freshness(0), Freshness::Fresh);
        assert_eq!(freshness(FRESH_SECS - 1), Freshness::Fresh);
        assert_eq!(freshness(FRESH_SECS), Freshness::Stale);
        assert_eq!(freshness(KEEP_SECS - 1), Freshness::Stale);
        assert_eq!(freshness(KEEP_SECS), Freshness::Expired);
        assert_eq!(freshness(-5), Freshness::Expired);
    }

    #[test]
    fn a_kept_list_is_fresh_then_stale_then_gone() {
        let now = Utc::now();
        let mut cache = Cache::default();
        let at = |secs: i64| {
            let mut c = Cache::default();
            c.listings.insert(
                "codex".into(),
                listing("codex-3", now - Duration::seconds(secs)),
            );
            c
        };
        let (hit, f) = at(120).lookup(Harness::Codex, "codex-3", now).unwrap();
        assert_eq!(f, Freshness::Fresh);
        assert!(hit.cached);
        assert_eq!(hit.age_seconds, Some(120));
        let (hit, f) = at(3 * 3600).lookup(Harness::Codex, "codex-3", now).unwrap();
        assert_eq!(f, Freshness::Stale);
        assert_eq!(hit.age_seconds, Some(3 * 3600));
        assert!(at(13 * 3600)
            .lookup(Harness::Codex, "codex-3", now)
            .is_none());
        // Another account, or another agent: nothing.
        cache
            .listings
            .insert("codex".into(), listing("codex-3", now));
        assert!(cache.lookup(Harness::Codex, "codex-2", now).is_none());
        assert!(cache.lookup(Harness::Agy, "codex-3", now).is_none());
    }

    #[test]
    fn failures_are_never_kept_or_shown() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let bad = Listing {
            read_at: Some(now),
            ..Listing::new(Harness::Agy, Some("agy-2".into())).failed("agy refused")
        };
        store(dir.path(), &[listing("codex-3", now), bad.clone()]);
        let mut cache = Cache::load(dir.path());
        assert!(cache.listings.contains_key("codex"));
        assert!(!cache.listings.contains_key("agy"));
        // Even one that slipped in is not shown.
        cache.listings.insert("agy".into(), bad);
        assert!(cache.lookup(Harness::Agy, "agy-2", now).is_none());
    }

    #[test]
    fn a_cached_list_is_not_written_back_over_a_newer_one() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        store(dir.path(), &[listing("codex-3", now)]);
        let old = Listing {
            cached: true,
            ..listing("codex-3", now - Duration::hours(2))
        };
        store(dir.path(), &[old]);
        let kept = Cache::load(dir.path());
        assert_eq!(kept.listings["codex"].read_at, Some(now));
    }

    #[test]
    fn only_one_refresh_holds_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let first = try_refresh_lock(dir.path()).expect("the first refresh gets the lock");
        assert!(try_refresh_lock(dir.path()).is_none(), "no second refresh");
        assert!(refreshing(dir.path()));
        drop(first);
        assert!(!refreshing(dir.path()));
        assert!(try_refresh_lock(dir.path()).is_some());
    }
}
