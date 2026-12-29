//! Normalized local usage. Input excludes all cache tokens. Output includes
//! reasoning, which is also exposed as a subset of output.

mod agy;
mod claude;
mod codex;
mod grok;
mod kinds;
mod sources;

pub(super) use agy::Workspace;
pub(super) use grok::{GrokCall, GrokLog};
pub use kinds::{ByKind, TokenKind};
pub(super) use sources::{discover, Kind, Source};

use std::ops::AddAssign;
use std::path::Path;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use memchr::memmem;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Speed {
    #[default]
    Standard,
    Fast,
    Ultrafast,
    Unknown,
}

impl Speed {
    fn logged(value: Option<&str>) -> Self {
        match value {
            Some("fast" | "priority") => Self::Fast,
            Some("ultrafast") => Self::Ultrafast,
            _ => Self::Standard,
        }
    }
    pub(super) fn reporting(self) -> Self {
        match self {
            Self::Ultrafast => Self::Fast,
            speed => speed,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
    pub cache_write_30m: u64,
    pub cache_write_12h: u64,
    pub cache_write_unspecified: u64,
    pub reasoning: u64,
}

impl Tokens {
    pub fn cache_write(self) -> u64 {
        self.cache_write_5m
            + self.cache_write_1h
            + self.cache_write_30m
            + self.cache_write_12h
            + self.cache_write_unspecified
    }

    pub fn prompt(self) -> u64 {
        self.input + self.cache_read + self.cache_write()
    }

    pub fn total(self) -> u64 {
        self.prompt() + self.output
    }
}

/// Saturating, so a corrupt or absurd log line cannot wrap a total.
impl AddAssign for Tokens {
    fn add_assign(&mut self, rhs: Self) {
        self.input = self.input.saturating_add(rhs.input);
        self.output = self.output.saturating_add(rhs.output);
        self.cache_read = self.cache_read.saturating_add(rhs.cache_read);
        self.cache_write_5m = self.cache_write_5m.saturating_add(rhs.cache_write_5m);
        self.cache_write_1h = self.cache_write_1h.saturating_add(rhs.cache_write_1h);
        self.cache_write_30m = self.cache_write_30m.saturating_add(rhs.cache_write_30m);
        self.cache_write_12h = self.cache_write_12h.saturating_add(rhs.cache_write_12h);
        self.cache_write_unspecified = self
            .cache_write_unspecified
            .saturating_add(rhs.cache_write_unspecified);
        self.reasoning = self.reasoning.saturating_add(rhs.reasoning);
    }
}

/// A request where the vendor exposes it, or one model's share of a turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub agent: String,
    pub account: Option<String>,
    pub session_id: String,
    pub turn_id: String,
    pub time: DateTime<Utc>,
    pub cwd: Option<String>,
    pub model: String,
    pub subagent: bool,
    pub speed: Speed,
    pub tokens: Tokens,
    pub requests: Option<u64>,
}

pub(super) struct Entry {
    pub session: String,
    pub id: String,
    pub time: DateTime<Utc>,
    pub cwd: Option<String>,
    pub model: String,
    pub subagent: bool,
    pub speed: Speed,
    pub tokens: Tokens,
}

impl Entry {
    fn turn(self, agent: &str) -> Turn {
        Turn {
            agent: agent.to_owned(),
            account: None,
            session_id: self.session,
            turn_id: self.id,
            time: self.time,
            cwd: self.cwd,
            model: self.model,
            subagent: self.subagent,
            speed: self.speed,
            tokens: self.tokens,
            requests: Some(1),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Parsed {
    codex: codex::State,
    pub grok: GrokLog,
    pub workspaces: Vec<Workspace>,
}

impl Parsed {
    pub fn line(&mut self, kind: Kind, path: &Path, line: &[u8]) -> Result<Option<Turn>> {
        let turn = match kind {
            Kind::Claude => claude::parse(path, line)?,
            Kind::Codex => self.codex.parse(line)?,
            Kind::Agy => agy::parse(path, line)?,
            Kind::GrokLog => {
                self.grok.parse(line)?;
                None
            }
            Kind::GrokUsage | Kind::AgyMetadata => unreachable!("whole JSON documents"),
        };
        Ok(turn.filter(|t| kind == Kind::Claude || t.tokens.total() > 0))
    }

    pub fn document(&mut self, kind: Kind, path: &Path, bytes: &[u8]) -> Result<(Vec<Turn>, u64)> {
        match kind {
            Kind::GrokUsage => grok::usage(path, bytes),
            Kind::AgyMetadata => {
                self.workspaces = agy::metadata(bytes)?;
                Ok((Vec::new(), 0))
            }
            _ => unreachable!("JSONL source"),
        }
    }

    pub fn codex_account(&self) -> Option<&str> {
        self.codex.account()
    }

    pub fn codex_session(&self) -> &str {
        self.codex.session_id()
    }

    pub fn codex_parent(&self) -> Option<&str> {
        self.codex.parent()
    }

    pub fn codex_week_end(&self, time: DateTime<Utc>) -> Option<i64> {
        self.codex.week_end(time)
    }
}

fn has(line: &[u8], key: &[u8]) -> bool {
    memmem::find(line, key).is_some()
}

fn text(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty())
}

fn owned(v: &Value) -> Option<String> {
    text(v).map(str::to_owned)
}

fn model(v: &Value) -> String {
    text(v).unwrap_or("unknown").to_owned()
}

fn time(v: &Value) -> Result<DateTime<Utc>> {
    Ok(
        DateTime::parse_from_rfc3339(text(v).context("usage entry has no timestamp")?)
            .context("invalid usage timestamp")?
            .with_timezone(&Utc),
    )
}

fn file_id(path: &Path) -> Result<String> {
    Ok(path
        .file_stem()
        .and_then(|p| p.to_str())
        .context("usage log has no session ID")?
        .to_owned())
}

fn decode_path(encoded: &str) -> Option<String> {
    let mut bytes = encoded.bytes();
    let mut decoded = Vec::with_capacity(encoded.len());
    while let Some(byte) = bytes.next() {
        let value = match byte {
            b'%' => {
                let high = (bytes.next()? as char).to_digit(16)?;
                let low = (bytes.next()? as char).to_digit(16)?;
                (high * 16 + low) as u8
            }
            other => other,
        };
        decoded.push(value);
    }
    String::from_utf8(decoded).ok()
}
