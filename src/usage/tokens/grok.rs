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

pub(in crate::usage) fn usage(path: &Path, bytes: &[u8]) -> Result<(Vec<Turn>, u64)> {
    let row: Value = serde_json::from_slice(bytes)?;
    let cwd = path
        .parent()
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .and_then(decode_path);
    let session = text(&row["sessionId"]).context("Grok usage has no session ID")?;
    let mut turns = Vec::new();
    let mut skipped = 0;
    for turn in row["turns"]
        .as_array()
        .context("Grok usage has no turns array")?
    {
        let (Some(number), Ok(ended)) = (turn["turnNumber"].as_u64(), time(&turn["endedAt"]))
        else {
            skipped += 1;
            continue;
        };
        let models: Vec<_> = match turn["modelUsage"].as_object().filter(|map| !map.is_empty()) {
            Some(shares) => shares
                .iter()
                .map(|(name, counts)| (name.clone(), counts))
                .collect(),
            None => vec![(model(&turn["primaryModelId"]), turn)],
        };
        let single_model = models.len() == 1;
        for (name, payload) in models {
            let Ok(counts) = serde_json::from_value::<Counts>(payload.clone()) else {
                skipped += 1;
                continue;
            };
            let Ok(tokens) = counts.tokens() else {
                skipped += 1;
                continue;
            };
            if tokens.total() == 0 {
                continue;
            }
            let logged = turn["speed"]
                .as_str()
                .or_else(|| turn["serviceTier"].as_str());
            let speed = match (name.as_str(), logged) {
                // The same SDK model ID supports both variants.
                ("composer-2.5", Some("standard" | "default")) => Speed::Standard,
                ("composer-2.5", Some("fast" | "priority")) => Speed::Fast,
                ("composer-2.5", _) => composer_speed(turn),
                (_, logged) => Speed::logged(logged),
            };
            let mut entry = Entry {
                session: session.to_owned(),
                id: format!("{number}:{name}"),
                time: ended,
                cwd: cwd.clone(),
                speed,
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
    Ok((turns, skipped))
}

fn composer_speed(turn: &Value) -> Speed {
    let fast = turn["params"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|param| param["id"] == "fast")
        .map(|param| &param["value"]);
    match fast {
        Some(value) if value == "true" || value == true => Speed::Fast,
        Some(value) if value == "false" || value == false => Speed::Standard,
        _ => Speed::Unknown,
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_composer_requires_an_explicit_speed() {
        let data = serde_json::json!({"sessionId":"session", "turns":[
            {"turnNumber":1,"endedAt":"2026-12-08T01:00:00Z",
             "primaryModelId":"composer-2.5","inputTokens":100},
            {"turnNumber":2,"endedAt":"2026-12-08T01:01:00Z",
             "primaryModelId":"composer-2.5","inputTokens":100,
             "params":[{"id":"fast","value":"true"}]},
            {"turnNumber":3,"endedAt":"2026-12-08T01:02:00Z",
             "primaryModelId":"composer-2.5","inputTokens":100,"speed":"standard"},
            {"turnNumber":4,"endedAt":"2026-12-08T01:03:00Z",
             "modelUsage":{"broken":{"inputTokens":null},"grok-4.7-build":{"inputTokens":7}}}
        ]});
        let (turns, skipped) = usage(
            Path::new("project/session/usage.json"),
            data.to_string().as_bytes(),
        )
        .unwrap();
        assert_eq!(
            turns.iter().map(|t| t.speed).collect::<Vec<_>>(),
            [
                Speed::Unknown,
                Speed::Fast,
                Speed::Standard,
                Speed::Standard
            ]
        );
        assert_eq!(skipped, 1);
        assert_eq!(turns[3].tokens.total(), 7);
    }
}
