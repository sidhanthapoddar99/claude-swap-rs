use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::harness::launch::canonical_dir;

/// Find the launch checkout using Git's on-disk metadata. Unreadable or
/// invalid metadata leaves the launch on the ordinary folder trust rule.
pub(super) fn root(dir: &Path) -> Option<PathBuf> {
    let ceilings = std::env::var_os("GIT_CEILING_DIRECTORIES");
    for checkout in dir.ancestors() {
        if checkout != dir
            && ceilings.as_ref().is_some_and(|value| {
                std::env::split_paths(value).any(|ceiling| ceiling == checkout)
            })
        {
            return None;
        }
        let marker = checkout.join(".git");
        match fs::symlink_metadata(&marker) {
            Ok(meta) if dir.starts_with(&marker) || !owned(&meta) || !owned_dir(checkout) => {
                return None;
            }
            Ok(meta) if meta.is_file() => return gitfile_root(checkout, &marker),
            Ok(_) => {
                return (owned_dir(&marker) && git_dir(&marker) && non_bare_config(&marker))
                    .then(|| checkout.to_path_buf());
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if git_dir(checkout) {
                    return None;
                }
            }
            Err(_) => return None,
        }
    }
    None
}

fn gitfile_root(checkout: &Path, marker: &Path) -> Option<PathBuf> {
    let gitfile = read_metadata(marker)?;
    let admin = checkout.join(path_line(gitfile.strip_prefix("gitdir: ")?)?);
    if !owned_dir(&admin) {
        return None;
    }
    let common_file = admin.join("commondir");
    match fs::symlink_metadata(&common_file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return git_dir(&admin).then(|| checkout.to_path_buf());
        }
        Err(_) => return None,
        Ok(_) => {}
    }
    let common_pointer = read_metadata(&common_file)?;
    let common_pointer = path_line(&common_pointer)?;
    let common = canonical_dir(&admin.join(common_pointer)).ok()?;
    if !admin.join("HEAD").is_file() || !owned_dir(&common) || !git_dir(&common) {
        return None;
    }
    Some(linked_main(marker, &admin, common_pointer, &common).unwrap_or_else(|| checkout.into()))
}

fn linked_main(marker: &Path, admin: &Path, pointer: &Path, common: &Path) -> Option<PathBuf> {
    // Git normally points back from .git/worktrees/<name> with "../..". Keep
    // the original .git spelling when finding its parent, then verify it.
    let raw_common = if pointer == Path::new("../..") && admin.parent()?.ends_with("worktrees") {
        admin.parent()?.parent()?.to_path_buf()
    } else {
        admin.join(pointer)
    };
    if !raw_common.ends_with(".git") {
        return None;
    }
    let main = canonical_dir(raw_common.parent()?).ok()?;
    let main_git = main.join(".git");
    let actual_admin = canonical_dir(admin).ok()?;
    if !owned_dir(&main)
        || canonical_dir(&main_git).ok()? != common
        || actual_admin.parent()? != common.join("worktrees")
        || !non_bare_config(&main_git)
    {
        return None;
    }
    let backlink = read_metadata(&admin.join("gitdir"))?;
    let backlink = fs::canonicalize(admin.join(path_line(&backlink)?)).ok()?;
    (backlink == fs::canonicalize(marker).ok()?).then_some(main)
}

fn git_dir(dir: &Path) -> bool {
    dir.join("HEAD").is_file() && dir.join("objects").is_dir()
}

fn owned_dir(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_dir() && owned(&meta))
}

#[cfg(unix)]
fn owned(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;

    // SAFETY: geteuid takes no arguments and cannot fail.
    meta.uid() == unsafe { libc::geteuid() }
}

#[cfg(not(unix))]
fn owned(_: &fs::Metadata) -> bool {
    true
}

fn path_line(value: &str) -> Option<&Path> {
    let value = value.strip_suffix('\n').unwrap_or(value);
    let value = value.strip_suffix('\r').unwrap_or(value);
    (!value.is_empty() && !value.contains(['\0', '\r', '\n'])).then(|| Path::new(value))
}

fn read_metadata(file: &Path) -> Option<String> {
    const MAX_BYTES: u64 = 64 * 1024;
    let meta = fs::symlink_metadata(file).ok()?;
    if !meta.is_file() || !owned(&meta) || meta.len() > MAX_BYTES {
        return None;
    }
    let mut text = String::new();
    fs::File::open(file)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= MAX_BYTES).then_some(text)
}

/// Recognize Git's normal non-bare config. Includes, worktree overrides, and
/// continued lines can obscure the setting, so leave those to Claude.
fn non_bare_config(git: &Path) -> bool {
    if !matches!(fs::symlink_metadata(git.join("config.worktree")), Err(e) if e.kind() == io::ErrorKind::NotFound)
    {
        return false;
    }
    let Some(config) = read_metadata(&git.join("config")) else {
        return false;
    };
    let mut core = false;
    let mut non_bare = false;
    for line in config.lines().map(str::trim) {
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if line.ends_with('\\') || line.contains('\0') {
            return false;
        }
        if let Some(header) = line.strip_prefix('[') {
            let Some((section, rest)) = header.split_once(']') else {
                return false;
            };
            if !rest.trim_start().is_empty() && !rest.trim_start().starts_with(['#', ';']) {
                return false;
            }
            let base = section.split([' ', '\t', '.']).next().unwrap_or(section);
            if base.eq_ignore_ascii_case("include") || base.eq_ignore_ascii_case("includeIf") {
                return false;
            }
            core = section.eq_ignore_ascii_case("core");
        } else if core {
            let name = line.split([' ', '\t', '=']).next().unwrap_or(line);
            if name.eq_ignore_ascii_case("worktree") {
                return false;
            }
            if name.eq_ignore_ascii_case("bare") {
                let value = line.split_once('=').map(|(_, value)| value);
                if !value.is_some_and(|value| value.trim().eq_ignore_ascii_case("false")) {
                    return false;
                }
                non_bare = true;
            }
        }
    }
    non_bare
}
