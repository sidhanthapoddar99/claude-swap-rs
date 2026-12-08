use std::path::Path;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{decode_path, has, model, text, time, Entry, Speed, Tokens, Turn};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Counts {
    input_tokens: u64,
    output_tokens: u64,
    cached_read_tokens: u64,
    cache_creation_tokens: u64,
    reasoning_tokens: u64,
    model_calls: Option<u64>,
}

impl Counts {
    fn tokens(&self) -> Result<Tokens> {
        let input = self
            .input_tokens
            .checked_sub(self.cached_read_tokens)
            .and_then(|n| n.checked_sub(self.cache_creation_tokens))
            .context("Grok cache counters exceed input")?;
        Ok(Tokens {
            input,
            output: self.output_tokens,
            cache_read: self.cached_read_tokens,
            cache_write_unspecified: self.cache_creation_tokens,
            reasoning: self.reasoning_tokens,
            ..Tokens::default()
        })
    }
}

pub(in crate::usage) fn usage(path: &Path, bytes: &[u8]) -> Result<Vec<Turn>> {
    let row: Value = serde_json::from_slice(bytes)?;
    let cwd = path
        .parent()
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .and_then(decode_path);
    let session = text(&row["sessionId"]).context("Grok usage has no session ID")?;
    let mut turns = Vec::new();
    for turn in row["turns"]
        .as_array()
        .context("Grok usage has no turns array")?
    {
        let number = turn["turnNumber"]
            .as_u64()
            .context("Grok usage has no turn number")?;
        let ended = time(&turn["endedAt"])?;
        let mut models = Vec::new();
        if let Some(shares) = turn["modelUsage"].as_object().filter(|m| !m.is_empty()) {
            for (name, counts) in shares {
                models.push((
                    name.clone(),
                    serde_json::from_value::<Counts>(counts.clone())?,
                ));
            }
        } else {
            models.push((
                model(&turn["primaryModelId"]),
                serde_json::from_value(turn.clone())?,
            ));
        }
        let single_model = models.len() == 1;
        for (name, counts) in models {
            let tokens = counts.tokens()?;
            if tokens.total() == 0 {
                continue;
            }
            let mut entry = Entry {
                session: session.to_owned(),
                id: format!("{number}:{name}"),
                time: ended,
                cwd: cwd.clone(),
                speed: Speed::logged(
                    turn["speed"]
                        .as_str()
                        .or_else(|| turn["serviceTier"].as_str()),
                ),
                model: name,
                subagent: turn["isSubagent"] == true,
                tokens,
            }
            .turn("grok");
            entry.requests = counts
                .model_calls
                .or_else(|| single_model.then(|| turn["modelCalls"].as_u64()).flatten());
            turns.push(entry);
        }
    }
    Ok(turns)
}

#[derive(Serialize, Deserialize)]
pub(in crate::usage) struct GrokCall {
    pub session: String,
    pub time: DateTime<Utc>,
    pub tokens: Tokens,
}

#[derive(Default, Serialize, Deserialize)]
pub(in crate::usage) struct GrokLog {
    pub calls: Vec<GrokCall>,
}

impl GrokLog {
    pub fn parse(&mut self, line: &[u8]) -> Result<()> {
        if !has(line, b"\"shell.turn.inference_done\"") {
            return Ok(());
        }
        let row: Value = serde_json::from_slice(line)?;
        if row["src"] != "shell" || row["msg"] != "shell.turn.inference_done" {
            return Ok(());
        }
        let Some(session) = text(&row["sid"]) else {
            return Ok(());
        };
        let ctx = &row["ctx"];
        self.calls.push(GrokCall {
            session: session.to_owned(),
            time: time(&row["ts"])?,
            tokens: Counts {
                input_tokens: ctx["prompt_tokens"].as_u64().unwrap_or_default(),
                output_tokens: ctx["completion_tokens"].as_u64().unwrap_or_default(),
                cached_read_tokens: ctx["cached_prompt_tokens"].as_u64().unwrap_or_default(),
                reasoning_tokens: ctx["reasoning_tokens"].as_u64().unwrap_or_default(),
                ..Counts::default()
            }
            .tokens()?,
        });
        Ok(())
    }
}
