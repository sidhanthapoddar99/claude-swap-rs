use std::path::Path;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::{file_id, has, Entry, Speed, Tokens, Turn};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Line {
    #[serde(rename = "type")]
    kind: String,
    session_id: Option<String>,
    request_id: Option<String>,
    timestamp: Option<DateTime<Utc>>,
    cwd: Option<String>,
    is_sidechain: Option<bool>,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    id: Option<String>,
    model: Option<String>,
    usage: Option<Usage>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Usage {
    input_tokens: u64,
    output_tokens: u64,
    cache_read_input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_creation: Option<Creation>,
    output_tokens_details: Option<Details>,
    speed: Option<String>,
}

#[derive(Deserialize)]
struct Details {
    reasoning_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct Creation {
    ephemeral_5m_input_tokens: Option<u64>,
    ephemeral_1h_input_tokens: Option<u64>,
}

pub(super) fn parse(path: &Path, line: &[u8]) -> Result<Option<Turn>> {
    if !has(line, b"\"usage\"") || !has(line, b"\"assistant\"") {
        return Ok(None);
    }
    let row: Line = serde_json::from_slice(line)?;
    if row.kind != "assistant" {
        return Ok(None);
    }
    let Some((message, usage)) = row.message.and_then(|m| {
        let usage = m.usage?;
        Some(((m.id, m.model), usage))
    }) else {
        return Ok(None);
    };
    let Some(id) = message.0 else {
        return Ok(None);
    };
    let (write_5m, write_1h) = usage.cache_creation.map_or_else(
        || (usage.cache_creation_input_tokens.unwrap_or_default(), 0),
        |c| {
            let long = c.ephemeral_1h_input_tokens.unwrap_or_default();
            let short = c.ephemeral_5m_input_tokens.unwrap_or_else(|| {
                usage
                    .cache_creation_input_tokens
                    .unwrap_or_default()
                    .saturating_sub(long)
            });
            (short, long)
        },
    );
    let subagents = path.ancestors().find(|p| p.ends_with("subagents"));
    let session = match subagents.and_then(Path::parent).and_then(Path::file_name) {
        Some(parent) => parent.to_string_lossy().into_owned(),
        None => row.session_id.map_or_else(|| file_id(path), Ok)?,
    };
    let entry = Entry {
        session,
        id: serde_json::to_string(&(id, row.request_id))?,
        time: row.timestamp.context("Claude usage has no timestamp")?,
        cwd: row.cwd,
        model: message.1.unwrap_or_else(|| "unknown".to_owned()),
        subagent: row.is_sidechain == Some(true) || subagents.is_some(),
        speed: Speed::logged(usage.speed.as_deref()),
        tokens: Tokens {
            input: usage.input_tokens,
            output: usage.output_tokens,
            cache_read: usage.cache_read_input_tokens.unwrap_or_default(),
            cache_write_5m: write_5m,
            cache_write_1h: write_1h,
            reasoning: usage
                .output_tokens_details
                .and_then(|d| d.reasoning_tokens)
                .unwrap_or_default(),
            ..Tokens::default()
        },
    };
    Ok(Some(entry.turn("claude")))
}
