use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{decode_path, has, model, time, Entry, Speed, Tokens, Turn};

#[derive(Serialize, Deserialize)]
pub(in crate::usage) struct Workspace {
    pub session: String,
    pub cwd: Option<String>,
}

pub(in crate::usage) fn metadata(bytes: &[u8]) -> Result<Vec<Workspace>> {
    let row: Value = serde_json::from_slice(bytes)?;
    let Some(conversations) = row["conversations"].as_object() else {
        return Ok(Vec::new());
    };
    Ok(conversations
        .iter()
        .map(|(id, entry)| {
            let cwd = entry["summary"]["WorkspaceURIs"]
                .as_array()
                .filter(|uris| uris.len() == 1)
                .and_then(|uris| uris[0].as_str())
                .and_then(|uri| uri.strip_prefix("file://"))
                .filter(|path| path.starts_with('/'))
                .and_then(decode_path);
            Workspace {
                session: id.clone(),
                cwd,
            }
        })
        .collect())
}

pub(in crate::usage) fn parse(path: &Path, line: &[u8]) -> Result<Option<Turn>> {
    if !has(line, b"\"PLANNER_RESPONSE\"") {
        return Ok(None);
    }
    let row: Value = serde_json::from_slice(line)?;
    if row["type"] != "PLANNER_RESPONSE" {
        return Ok(None);
    }
    let tokens = Tokens {
        // agy reports input after cache hits have been removed.
        input: row["input_tokens"].as_u64().unwrap_or_default(),
        output: row["output_tokens"].as_u64().unwrap_or_default(),
        cache_read: row["cache_read_tokens"].as_u64().unwrap_or_default(),
        ..Tokens::default()
    };
    if tokens.total() == 0 {
        return Ok(None);
    }
    let session = path
        .ancestors()
        .nth(3)
        .and_then(Path::file_name)
        .and_then(|id| id.to_str())
        .context("agy transcript has no conversation directory")?;
    let entry = Entry {
        session: session.to_owned(),
        id: row["step_index"]
            .as_u64()
            .context("agy usage has no step index")?
            .to_string(),
        time: time(&row["created_at"])?,
        cwd: None,
        model: model(&row["model"]),
        subagent: row["is_subagent"] == true,
        speed: Speed::logged(row["speed"].as_str()),
        tokens,
    };
    Ok(Some(entry.turn("agy")))
}
