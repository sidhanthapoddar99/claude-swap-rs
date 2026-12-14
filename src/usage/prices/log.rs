//! Every price change the downloads brought, one JSON line each, so a person
//! can see when a price changed. Nothing in cswap reads it back.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::Serialize;

use super::{Price, Source};
use crate::{fsx, platform};

#[derive(Debug, Serialize)]
pub struct Change<'a> {
    pub time: DateTime<Utc>,
    pub source: Source,
    /// `None` when the model's name does not tell.
    pub provider: Option<&'a str>,
    pub model: &'a str,
    pub change: Kind,
    /// `None` for a model that was not listed before.
    pub old: Option<&'a Price>,
    pub new: &'a Price,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Added,
    Changed,
}

/// What `new` adds to or changes in `old`. A model that left the list is no
/// price change.
pub fn changes<'a, 'p: 'a>(
    source: Source,
    time: DateTime<Utc>,
    provider: impl Fn(&str) -> Option<&'p str>,
    old: impl Fn(&str) -> Option<&'a Price>,
    new: impl Iterator<Item = (&'a String, &'a Price)>,
) -> Vec<Change<'a>> {
    new.filter_map(|(model, price)| {
        let before = old(model);
        (before != Some(price)).then(|| Change {
            time,
            source,
            provider: provider(model),
            model,
            change: if before.is_some() {
                Kind::Changed
            } else {
                Kind::Added
            },
            old: before,
            new: price,
        })
    })
    .collect()
}

pub fn path(dir: &Path) -> PathBuf {
    dir.join("prices-log.jsonl")
}

pub fn append(dir: &Path, changes: &[Change<'_>]) -> Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let mut lines = Vec::new();
    for change in changes {
        serde_json::to_writer(&mut lines, change)?;
        lines.push(b'\n');
    }
    fsx::private_dir(dir)?;
    let mut options = OpenOptions::new();
    options.append(true).create(true);
    platform::private_open(&mut options)
        .open(path(dir))?
        .write_all(&lines)?;
    Ok(())
}
