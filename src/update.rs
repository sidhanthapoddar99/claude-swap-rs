//! Updates: a check against GitHub at most once every 24 hours, and
//! `cswap update`, which installs the latest release over the running binary.
//!
//! The check never runs for a wrapped launch (`cswap claude …`): starting an
//! agent touches no network. It runs for the plain commands and while the
//! dashboard is open. Installation starts only when asked for.

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use crate::store::Settings;
use crate::{extensions, fsx, http, paths};

pub const REPO: &str = "sidhanthapoddar99/claude-swap-rs";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Serialize, Deserialize)]
struct Cache {
    checked_at: DateTime<Utc>,
    /// Empty when the check failed, so an offline machine does not retry on
    /// every command.
    latest: String,
}

fn cache_path() -> PathBuf {
    paths::cache_dir().join("update.json")
}

pub fn enabled(settings: &Settings) -> bool {
    settings.update_check && std::env::var_os("CSWAP_NO_UPDATE_CHECK").is_none()
}

/// True when `a` is a strictly newer x.y.z than `b`. Anything that is not a
/// number counts as 0, so an odd tag can never panic: at worst, no notice.
pub fn newer(a: &str, b: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.trim_start_matches('v')
            .split('.')
            .map(|s| {
                s.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse()
                    .unwrap_or(0)
            })
            .collect()
    };
    let (a, b) = (parse(a), parse(b));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    false
}

/// The latest release's version, without the leading `v`.
fn fetch_latest(timeout_secs: u64) -> Option<String> {
    if http::offline() {
        return None;
    }
    let resp: serde_json::Value = ureq::get(&format!(
        "https://api.github.com/repos/{REPO}/releases/latest"
    ))
    .set("User-Agent", http::USER_AGENT)
    .set("Accept", "application/vnd.github+json")
    .timeout(std::time::Duration::from_secs(timeout_secs))
    .call()
    .ok()?
    .into_json()
    .ok()?;
    resp.get("tag_name")?
        .as_str()
        .map(|t| t.trim_start_matches('v').to_string())
}

fn read_cache() -> Option<Cache> {
    fsx::read_json(&cache_path()).ok().flatten()
}

/// A newer version, from what the last check stored. No network.
pub fn known_newer() -> Option<String> {
    read_cache().map(|c| c.latest).filter(|v| newer(v, CURRENT))
}

/// Ask GitHub when the last check is more than 24 hours old, and return a
/// newer version if there is one. Silent on every failure.
pub fn check_if_due() -> Option<String> {
    let fresh = read_cache().is_some_and(|c| Utc::now() - c.checked_at < Duration::hours(24));
    if !fresh {
        let latest = fetch_latest(3).unwrap_or_default();
        let _ = fsx::write_json(
            &cache_path(),
            &Cache {
                checked_at: Utc::now(),
                latest,
            },
        );
    }
    known_newer()
}

/// Ask GitHub now, however fresh the last check is. `Ok(None)` when this is
/// the newest release. A check that got no answer is an error: the person
/// asked, so "could not tell" must not read as "up to date".
pub fn check_now() -> Result<Option<String>> {
    if http::offline() {
        bail!("cswap is offline (CSWAP_OFFLINE is set), so it cannot check for updates");
    }
    let Some(latest) = fetch_latest(10) else {
        bail!("could not reach GitHub to check for updates");
    };
    let _ = fsx::write_json(
        &cache_path(),
        &Cache {
            checked_at: Utc::now(),
            latest: latest.clone(),
        },
    );
    Ok(Some(latest).filter(|v| newer(v, CURRENT)))
}

/// One dim line on stderr when a newer release exists. Only when a person is
/// watching, so scripts and pipes never trigger a request.
pub fn nudge(settings: &Settings) {
    if !enabled(settings) || !std::io::stderr().is_terminal() || !std::io::stdout().is_terminal() {
        return;
    }
    if let Some(latest) = check_if_due() {
        eprintln!(
            "\x1b[2mcswap {latest} is out (you have {CURRENT}). Install it with: cswap update\x1b[0m"
        );
    }
}

/// The release asset built for this machine, and whether it is a zip.
fn asset() -> Result<(String, bool)> {
    let target = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "x86_64-unknown-linux-musl"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "aarch64-unknown-linux-musl"
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        "x86_64-apple-darwin"
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "aarch64-apple-darwin"
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "x86_64-pc-windows-msvc"
    } else {
        bail!(
            "there is no prebuilt cswap for this machine. Update with: cargo install --git https://github.com/{REPO}"
        )
    };
    let zip = cfg!(windows);
    Ok((
        format!("cswap-{target}.{}", if zip { "zip" } else { "tar.gz" }),
        zip,
    ))
}

fn download(url: &str) -> Result<Vec<u8>> {
    let resp = ureq::get(url)
        .set("User-Agent", http::USER_AGENT)
        .timeout(std::time::Duration::from_secs(120))
        .call()
        .with_context(|| format!("cannot download {url}"))?;
    let mut buf = Vec::new();
    // A cap, so a wrong URL cannot fill the disk.
    resp.into_reader()
        .take(64 * 1024 * 1024)
        .read_to_end(&mut buf)?;
    Ok(buf)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Downloading,
    Verifying,
    Installing,
    Refreshing,
}

impl Progress {
    pub fn label(self) -> &'static str {
        match self {
            Self::Downloading => "Downloading",
            Self::Verifying => "Verifying",
            Self::Installing => "Installing",
            Self::Refreshing => "Refreshing",
        }
    }
}

#[derive(Debug)]
pub struct Installed {
    pub version: String,
    pub exe: PathBuf,
    pub refresh: Result<extensions::Report>,
}

pub fn refresh_failed(refresh: &Result<extensions::Report>) -> bool {
    refresh.as_ref().map_or(true, extensions::Report::failed)
}

pub fn refresh_lines(refresh: &Result<extensions::Report>) -> Vec<String> {
    match refresh {
        Ok(report) => report.lines(),
        Err(error) => vec![format!("Extension refresh failed: {error:#}")],
    }
}

fn print_refresh(refresh: &Result<extensions::Report>) {
    for line in refresh_lines(refresh) {
        println!("{line}");
    }
    if refresh_failed(refresh) {
        eprintln!("Run cswap extensions refresh to retry the failed extension refresh.");
    }
}

/// The process path is kept for restart and child calls. Resolve it only
/// when choosing which file to replace, so an install symlink stays a link.
pub fn executable() -> Result<PathBuf> {
    std::env::current_exe()
        .map(command_path)
        .context("cannot find the running cswap binary")
}

#[cfg(windows)]
fn command_path(path: PathBuf) -> PathBuf {
    if let Some(text) = path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        if let Some(unc) = text.strip_prefix(r"UNC\") {
            return PathBuf::from(format!(r"\\{unc}"));
        }
        if text.as_bytes().get(1) == Some(&b':') {
            return PathBuf::from(text);
        }
    }
    path
}

#[cfg(not(windows))]
fn command_path(path: PathBuf) -> PathBuf {
    path
}

/// Quitting cancels a swap that has not started. If it has started, the
/// lock is held only until replacement and refresh child launch complete.
#[derive(Default)]
pub struct Swap {
    cancelled: Mutex<bool>,
}

impl Swap {
    pub fn cancel(&self) {
        *self.cancelled.lock().unwrap_or_else(|e| e.into_inner()) = true;
    }

    fn run<T>(&self, swap: impl FnOnce() -> Result<T>) -> Result<T> {
        let cancelled = self.cancelled.lock().unwrap_or_else(|e| e.into_inner());
        anyhow::ensure!(!*cancelled, "update cancelled");
        swap()
    }
}

fn staging_dir(dir: &Path) -> Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .prefix(".cswap-update-")
        .tempdir_in(dir)
        .with_context(|| format!("cannot stage the update in {}", dir.display()))
}

/// Install the known newer release. Both entry points report the same phases.
pub fn install(
    latest: String,
    invoked: PathBuf,
    swap: &Swap,
    progress: impl Fn(Progress),
) -> Result<Installed> {
    if http::offline() {
        bail!("cswap is offline (CSWAP_OFFLINE is set), so it cannot install an update");
    }
    let target = invoked
        .canonicalize()
        .map(command_path)
        .with_context(|| format!("cannot resolve {}", invoked.display()))?;
    let dir = target
        .parent()
        .context("the binary has no parent directory")?;
    // Probe before the download and release the probe directory immediately.
    staging_dir(dir)?
        .close()
        .context("cannot remove the update staging probe")?;
    progress(Progress::Downloading);
    let (asset, zip) = asset()?;
    let base = format!("https://github.com/{REPO}/releases/download/v{latest}");
    let archive = download(&format!("{base}/{asset}"))?;
    let sums = download(&format!("{base}/{asset}.sha256"))?;
    progress(Progress::Verifying);
    let expected = String::from_utf8_lossy(&sums)
        .split_whitespace()
        .next()
        .context("the release's checksum file is empty")?
        .to_lowercase();
    let actual = hex(&Sha256::digest(&archive));
    if actual != expected {
        bail!("the download does not match its checksum (expected {expected}, got {actual}). Nothing was changed");
    }

    progress(Progress::Installing);
    // Unpack beside the executable so the final rename is on one filesystem.
    let work = staging_dir(dir)?;
    let file = work.path().join(asset);
    fs::write(&file, &archive)?;
    // tar reads both formats. Windows has shipped one since 2018.
    let out = Command::new("tar")
        .arg(if zip { "-xf" } else { "-xzf" })
        .arg(&file)
        .arg("-C")
        .arg(work.path())
        .output()
        .context("cannot run tar to unpack the release")?;
    if !out.status.success() {
        bail!(
            "unpacking the release failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let name = if cfg!(windows) { "cswap.exe" } else { "cswap" };
    let fresh = work.path().join(name);
    if !fs::symlink_metadata(&fresh).is_ok_and(|meta| meta.is_file()) {
        bail!("the release archive holds no {name}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&fresh, fs::Permissions::from_mode(0o755))?;
    }
    let version = Command::new(&fresh)
        .arg("--version")
        .output()
        .context("cannot run the downloaded cswap")?;
    anyhow::ensure!(
        version.status.success()
            && String::from_utf8_lossy(&version.stdout)
                .split_whitespace()
                .last()
                == Some(latest.as_str()),
        "the downloaded binary did not report cswap {latest}"
    );
    fsx::with_lock(&paths::cache_dir().join("update"), || {
        replace_and_refresh(&fresh, &target, invoked, latest, swap, &progress)
    })
}

fn replace_and_refresh(
    fresh: &Path,
    target: &Path,
    invoked: PathBuf,
    version: String,
    swap: &Swap,
    progress: impl Fn(Progress),
) -> Result<Installed> {
    let child = swap.run(|| {
        replace(fresh, target)?;
        Ok(extensions::start_refresh(&invoked))
    })?;
    progress(Progress::Refreshing);
    let refresh = child.and_then(|child| extensions::wait_for_refresh(&invoked, child));
    Ok(Installed {
        version,
        exe: invoked,
        refresh,
    })
}

#[cfg(not(windows))]
fn replace(fresh: &Path, exe: &Path) -> Result<()> {
    fs::rename(fresh, exe).context("cannot put the new binary in place")
}

#[cfg(windows)]
fn replace(fresh: &Path, exe: &Path) -> Result<()> {
    // Windows permits a running binary to be renamed, but not overwritten.
    let dir = exe.parent().context("the binary has no parent directory")?;
    let old_prefix = ".cswap-old-";
    // Older dashboards can still hold a previous exe open. Remove only
    // backups with known names, and let Windows keep any still in use.
    let legacy = exe.with_extension("old.exe");
    let _ = fs::remove_file(legacy);
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let backup = name
                .to_str()
                .and_then(|name| name.strip_prefix(old_prefix)?.strip_suffix(".exe"));
            if backup
                .is_some_and(|id| id.len() == 6 && id.bytes().all(|b| b.is_ascii_alphanumeric()))
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    let mut old = tempfile::Builder::new()
        .prefix(old_prefix)
        .suffix(".exe")
        .rand_bytes(6)
        .tempfile_in(dir)?
        .into_temp_path();
    fs::rename(exe, &old).context("cannot move the running binary aside")?;
    if let Err(error) = fs::rename(fresh, exe) {
        if let Err(restore) = fs::rename(&old, exe) {
            old.disable_cleanup(true);
            bail!(
                "cannot put the new binary in place: {error}. Previous binary is at {}: {restore}",
                old.display()
            );
        }
        return Err(error).context("cannot put the new binary in place");
    }
    Ok(())
}

pub fn run(check_only: bool) -> Result<()> {
    let latest = check_now()?;
    match latest {
        Some(latest) if check_only => {
            println!("cswap {latest} is out (you have {CURRENT}). Install it with: cswap update");
        }
        Some(latest) => {
            println!("Updating cswap {CURRENT} → {latest}");
            let done = install(latest, executable()?, &Swap::default(), |phase| {
                println!("{}…", phase.label())
            })?;
            println!(
                "Done. {} is now cswap {}.",
                done.exe.display(),
                done.version
            );
            print_refresh(&done.refresh);
        }
        None => {
            println!("cswap {CURRENT} is the latest release.");
            if !check_only {
                print_refresh(&extensions::run_child(&executable()?));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("0.2.0", "0.1.0"));
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("1.0.0", "0.99.99"));
        assert!(newer("v0.7.1", "0.7.0"));
        assert!(!newer("0.7.0", "0.7.0"));
        assert!(!newer("0.6.3", "0.7.0"));
        assert!(!newer("garbage", "0.1.0"));
        assert!(!newer("", "0.1.0"));
        assert!(newer("0.8.0-beta", "0.7.9"));
    }

    #[test]
    fn quit_and_replacement_share_only_the_short_swap_lock() {
        use std::sync::mpsc;

        let swap = Swap::default();
        std::thread::scope(|scope| {
            let (started, swapping) = mpsc::channel();
            let (finish, finishing) = mpsc::channel();
            let (leaving, leave_requested) = mpsc::channel();
            let swap = &swap;
            let update = scope.spawn(move || {
                swap.run(move || {
                    started.send(()).unwrap();
                    finishing.recv().unwrap();
                    Ok(())
                })
                .unwrap();
            });
            swapping.recv().unwrap();
            assert!(swap.cancelled.try_lock().is_err());
            let quit = scope.spawn(move || {
                leaving.send(()).unwrap();
                swap.cancel();
            });
            leave_requested.recv().unwrap();
            finish.send(()).unwrap();
            update.join().unwrap();
            quit.join().unwrap();
        });
        assert!(swap
            .run::<()>(|| panic!("a cancelled swap must not run"))
            .is_err());
    }

    #[test]
    fn there_is_a_release_asset_for_this_machine() {
        let (name, zip) = asset().unwrap();
        assert!(name.starts_with("cswap-"));
        assert_eq!(zip, cfg!(windows));
        assert_eq!(hex(&[0xde, 0xad, 0x01]), "dead01");
    }

    #[cfg(unix)]
    #[test]
    fn a_replaced_binary_runs_its_own_refresh_and_keeps_the_update_on_refresh_failure() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("cswap");
        let invoked = dir.path().join("stable-cswap");
        symlink(&exe, &invoked).unwrap();
        let fresh = dir.path().join("new-cswap");
        fs::write(&exe, "#!/bin/sh\nexit 99\n").unwrap();
        fs::write(
            &fresh,
            r#"#!/bin/sh
[ "$1 $2 $3" = "extensions refresh --json" ] || exit 99
[ "${0##*/}" = "stable-cswap" ] || exit 98
printf '%s\n' '{"extensions":[{"extension":"test extension","status":"failed","details":"new binary reported a failure"}]}'
exit 1
"#,
        )
        .unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&fresh, fs::Permissions::from_mode(0o755)).unwrap();

        let failed_install = replace_and_refresh(
            &dir.path().join("missing"),
            &exe,
            invoked.clone(),
            "99.0.0".into(),
            &Swap::default(),
            |_| {},
        );
        assert!(failed_install.is_err());
        assert_eq!(Command::new(&exe).status().unwrap().code(), Some(99));

        let cancelled = Swap::default();
        cancelled.cancel();
        let result = replace_and_refresh(
            &fresh,
            &exe,
            invoked.clone(),
            "99.0.0".into(),
            &cancelled,
            |_| {},
        );
        assert!(result.unwrap_err().to_string().contains("cancelled"));
        assert!(fresh.is_file());
        assert_eq!(Command::new(&exe).status().unwrap().code(), Some(99));

        let done = replace_and_refresh(
            &fresh,
            &exe,
            invoked.clone(),
            "99.0.0".into(),
            &Swap::default(),
            |phase| {
                assert_eq!(phase, Progress::Refreshing);
            },
        )
        .unwrap();
        assert_eq!(done.exe, invoked);
        assert_eq!(fs::read_link(&done.exe).unwrap(), exe);
        assert!(refresh_failed(&done.refresh));
        assert!(refresh_lines(&done.refresh)[0].contains("new binary reported a failure"));
        assert!(!fresh.exists());
    }

    #[test]
    fn a_stored_check_answers_without_the_network() {
        let _sb = crate::testutil::Sandbox::new();
        assert_eq!(known_newer(), None);
        fsx::write_json(
            &cache_path(),
            &Cache {
                checked_at: Utc::now(),
                latest: "99.0.0".into(),
            },
        )
        .unwrap();
        assert_eq!(known_newer().as_deref(), Some("99.0.0"));
        // Fresh, so no request is made.
        assert_eq!(check_if_due().as_deref(), Some("99.0.0"));
    }
}
