use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::{harness::Harness, store::Registry};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub(in crate::usage) enum Kind {
    Claude,
    Codex,
    Agy,
    AgyMetadata,
    GrokUsage,
    GrokLog,
}

impl Kind {
    pub fn agent(self) -> Option<&'static str> {
        match self {
            Self::Claude => Some("claude"),
            Self::Codex => Some("codex"),
            Self::Agy => Some("agy"),
            Self::GrokUsage => Some("grok"),
            Self::AgyMetadata | Self::GrokLog => None,
        }
    }

    pub fn document(self) -> bool {
        matches!(self, Self::GrokUsage | Self::AgyMetadata)
    }

    pub fn can_append(self) -> bool {
        matches!(self, Self::Claude | Self::Codex | Self::GrokLog)
    }
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::usage) struct Source {
    accounts: BTreeSet<String>,
    alias: bool,
    sole_account: bool,
}

impl Source {
    pub fn account(&self) -> Option<&str> {
        if self.accounts.len() == 1 && (!self.alias || self.sole_account) {
            self.accounts.first().map(String::as_str)
        } else {
            None
        }
    }

    /// Every account whose folder holds the file. A shared folder is seen
    /// through each account that links it.
    pub fn accounts(&self) -> impl Iterator<Item = &str> {
        self.accounts.iter().map(String::as_str)
    }
}

type Files = BTreeMap<(PathBuf, Kind), Source>;

fn entries(path: &Path) -> Result<Vec<fs::DirEntry>> {
    match fs::read_dir(path) {
        Ok(iter) => Ok(iter.collect::<io::Result<_>>()?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e).with_context(|| format!("cannot list {}", path.display())),
    }
}

fn dirs(path: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in entries(path)? {
        if entry.file_type()?.is_dir() {
            out.push(entry.path());
        }
    }
    Ok(out)
}

/// Resolve shared directories before opening logs. A symlink can move a log
/// into the same tree as another account, but never lets us open a login file.
fn add(files: &mut Files, path: &Path, kind: Kind, key: &str) -> Result<()> {
    let real = match path.canonicalize() {
        Ok(real) => real,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("cannot resolve {}", path.display())),
    };
    if path.file_name() != real.file_name() || !real.is_file() {
        return Ok(());
    }
    let name = real
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if ["credential", "auth", "oauth", "token", "key"]
        .iter()
        .any(|part| name.contains(part))
    {
        return Ok(());
    }
    let source = files.entry((real.clone(), kind)).or_default();
    source.accounts.insert(key.to_owned());
    // An alias is ambiguous when there are other accounts for this agent.
    // The config root itself was resolved before discovery.
    source.alias |= real != path;
    Ok(())
}

fn jsonl(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "jsonl")
}

fn claude_subagents(files: &mut Files, root: &Path, key: &str) -> Result<()> {
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in entries(&dir)? {
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                dirs.push(path);
            } else if jsonl(&path) {
                add(files, &path, Kind::Claude, key)?;
            }
        }
    }
    Ok(())
}

fn claude(files: &mut Files, root: &Path, key: &str) -> Result<()> {
    for project in dirs(&root.join("projects"))? {
        for entry in entries(&project)? {
            let path = entry.path();
            if jsonl(&path) {
                add(files, &path, Kind::Claude, key)?;
            } else if entry.file_type()?.is_dir() {
                claude_subagents(files, &path.join("subagents"), key)?;
            }
        }
    }
    Ok(())
}

fn codex(files: &mut Files, root: &Path, key: &str) -> Result<()> {
    for entry in entries(root)? {
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            codex(files, &path, key)?;
        } else if jsonl(&path) && entry.file_name().to_string_lossy().starts_with("rollout-") {
            add(files, &path, Kind::Codex, key)?;
        }
    }
    Ok(())
}

pub(in crate::usage) fn discover(registry: &Registry) -> Result<Files> {
    let mut files = Files::new();
    for account in &registry.accounts {
        let root = match account.config_dir().canonicalize() {
            Ok(root) => root,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e).context("cannot resolve agent config directory"),
        };
        let key = account.key();
        match account.harness {
            Harness::Claude => claude(&mut files, &root, &key)?,
            Harness::Codex => {
                codex(&mut files, &root.join("sessions"), &key)?;
                codex(&mut files, &root.join("archived_sessions"), &key)?;
            }
            Harness::Grok => {
                add(
                    &mut files,
                    &root.join("logs/unified.jsonl"),
                    Kind::GrokLog,
                    &key,
                )?;
                for project in dirs(&root.join("sessions"))? {
                    for session in dirs(&project)? {
                        add(
                            &mut files,
                            &session.join("usage.json"),
                            Kind::GrokUsage,
                            &key,
                        )?;
                    }
                }
            }
            Harness::Agy => {
                let root = root.join("antigravity-cli");
                add(
                    &mut files,
                    &root.join("cache/conversation_metadata.json"),
                    Kind::AgyMetadata,
                    &key,
                )?;
                for conversation in dirs(&root.join("brain"))? {
                    add(
                        &mut files,
                        &conversation.join(".system_generated/logs/transcript.jsonl"),
                        Kind::Agy,
                        &key,
                    )?;
                }
            }
        }
    }
    for ((_, kind), source) in &mut files {
        let name = if *kind == Kind::AgyMetadata {
            Some("agy")
        } else if *kind == Kind::GrokLog {
            Some("grok")
        } else {
            kind.agent()
        };
        if let Some(harness) = name.and_then(Harness::from_id) {
            source.sole_account = registry.of(harness).take(2).count() == 1
                && registry.unreadable_keys(harness).next().is_none();
        }
    }
    Ok(files)
}
