//! The old usage history, one JSON line per successful fetch. Read once into
//! the quota samples, and pruned with them.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs;

use crate::paths;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sample {
    pub t: DateTime<Utc>,
    /// The group behind the sample for accounts with separate quota pools.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_group: Option<String>,
    /// Weekly usage, 0–100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub week: Option<f64>,
    /// Session-window usage, 0–100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<f64>,
    /// When the weekly window this sample belongs to resets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub week_reset: Option<DateTime<Utc>>,
}

/// Read the old history format. Older cswap versions appended directly, so
/// one interrupted or malformed line must not hide the rest.
pub fn read(key: &str) -> Result<Vec<Sample>> {
    let path = paths::history_file(key);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    Ok(text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect())
}

/// Retain legacy observations within the same cutoff as current samples.
pub fn prune(key: &str, cutoff: DateTime<Utc>) -> Result<()> {
    let path = paths::history_file(key);
    if !path.is_file() {
        return Ok(());
    }
    crate::fsx::with_lock(&crate::paths::root().join("history"), || {
        let samples = read(key)?;
        if samples.iter().any(|s| s.t < cutoff) {
            let mut data = Vec::new();
            for sample in samples.iter().filter(|s| s.t >= cutoff) {
                serde_json::to_writer(&mut data, sample)?;
                data.push(b'\n');
            }
            crate::fsx::write_private(&path, &data)?;
        }
        Ok(())
    })
}
