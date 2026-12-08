use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{has, model, owned, text, time, Entry, Speed, Tokens, Turn};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Counts {
    input_tokens: u64,
    output_tokens: u64,
    cached_input_tokens: u64,
    cache_write_input_tokens: u64,
    reasoning_output_tokens: u64,
}

impl Counts {
    fn since(self, last: Self) -> Option<Self> {
        Some(Self {
            input_tokens: self.input_tokens.checked_sub(last.input_tokens)?,
            output_tokens: self.output_tokens.checked_sub(last.output_tokens)?,
            cached_input_tokens: self
                .cached_input_tokens
                .checked_sub(last.cached_input_tokens)?,
            cache_write_input_tokens: self
                .cache_write_input_tokens
                .checked_sub(last.cache_write_input_tokens)?,
            reasoning_output_tokens: self
                .reasoning_output_tokens
                .checked_sub(last.reasoning_output_tokens)?,
        })
    }

    fn tokens(self) -> Result<Tokens> {
        let input = self
            .input_tokens
            .checked_sub(self.cached_input_tokens)
            .and_then(|n| n.checked_sub(self.cache_write_input_tokens))
            .context("Codex cache counters exceed input")?;
        Ok(Tokens {
            input,
            output: self.output_tokens,
            cache_read: self.cached_input_tokens,
            cache_write_unspecified: self.cache_write_input_tokens,
            reasoning: self.reasoning_output_tokens,
            ..Tokens::default()
        })
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct State {
    last: Counts,
    session: String,
    creator_account: Option<String>,
    cwd: Option<String>,
    model: Option<String>,
    subagent: bool,
    speed: Speed,
    fork: bool,
    has_count: bool,
}

impl State {
    pub fn account(&self) -> Option<&str> {
        self.creator_account.as_deref()
    }

    pub fn parse(&mut self, line: &[u8]) -> Result<Option<Turn>> {
        if ![
            b"session_meta".as_slice(),
            b"turn_context",
            b"token_count",
            b"thread_settings_applied",
        ]
        .into_iter()
        .any(|kind| has(line, kind))
        {
            return Ok(None);
        }
        let row: Value = serde_json::from_slice(line)?;
        let data = &row["payload"];
        match text(&row["type"]) {
            Some("session_meta") => self.session(data),
            Some("turn_context") => {
                self.model = owned(&data["model"]);
                if let Some(cwd) = owned(&data["cwd"]) {
                    self.cwd = Some(cwd);
                }
                self.set_speed(data);
            }
            Some("event_msg") if data["type"] == "thread_settings_applied" => {
                self.set_speed(&data["thread_settings"]);
            }
            Some("event_msg") if data["type"] == "token_count" => {
                return self.count(&row, data);
            }
            _ => {}
        }
        Ok(None)
    }

    fn session(&mut self, data: &Value) {
        self.session = owned(&data["id"])
            .or_else(|| owned(&data["session_id"]))
            .unwrap_or_default();
        if data["account_scoped"] == true {
            self.creator_account = owned(&data["creator_account_id"]);
        }
        self.cwd = owned(&data["cwd"]);
        self.model = owned(&data["model"]);
        self.set_speed(data);
        self.subagent = !data["source"]["subagent"].is_null()
            || text(&data["parent_thread_id"]).is_some()
            || text(&data["agent_path"]).is_some_and(|path| path != "/root");
        self.fork = text(&data["forked_from_id"]).is_some();
    }

    fn set_speed(&mut self, data: &Value) {
        if let Some(tier) = text(&data["service_tier"]).or_else(|| text(&data["speed"])) {
            self.speed = Speed::logged(Some(tier));
        } else if data
            .as_object()
            .is_some_and(|obj| obj.contains_key("service_tier"))
        {
            self.speed = Speed::Standard;
        }
    }

    fn count(&mut self, row: &Value, data: &Value) -> Result<Option<Turn>> {
        let info = &data["info"];
        let total = &info["total_token_usage"];
        if total.is_null() {
            return Ok(None);
        }
        let total: Counts = serde_json::from_value(total.clone())?;
        let previous = std::mem::replace(&mut self.last, total);
        if total == previous {
            return Ok(None);
        }
        let first = !std::mem::replace(&mut self.has_count, true);
        // A fork can start with the parent's cumulative usage in its first
        // event. Use only its own last request when those counters differ.
        let delta = if first && self.fork {
            info.get("last_token_usage")
                .filter(|v| !v.is_null())
                .map(|v| serde_json::from_value(v.clone()))
                .transpose()?
                .unwrap_or_default()
        } else {
            if total.input_tokens.saturating_add(total.output_tokens)
                < previous.input_tokens.saturating_add(previous.output_tokens)
            {
                total
            } else {
                total
                    .since(previous)
                    .context("Codex usage counters decreased without a reset")?
            }
        };
        if self.session.is_empty() {
            anyhow::bail!("Codex token counters precede the session ID");
        }
        let timestamp = time(&row["timestamp"])?;
        let entry = Entry {
            session: self.session.clone(),
            id: format!(
                "{}:{}",
                timestamp.to_rfc3339(),
                total.input_tokens + total.output_tokens
            ),
            time: timestamp,
            cwd: self.cwd.clone(),
            model: self.model.clone().unwrap_or_else(|| model(&info["model"])),
            subagent: self.subagent,
            speed: self.speed,
            tokens: delta.tokens()?,
        };
        Ok(Some(entry.turn("codex")))
    }
}
