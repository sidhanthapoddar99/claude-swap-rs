use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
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

/// The length of the weekly limit's window, in the minutes the log gives it.
const WEEK_MINUTES: u64 = 7 * 24 * 60;
/// One week's end is told a second or so apart from request to request. A
/// nearer time than this, in seconds, is the same week.
const SAME_WEEK: u64 = 5;

/// When the week of the account that made this request ends, in seconds. Only
/// the plan's own limit names an account: a single model's limit has a week of
/// its own. As in `codex_logs`, a limit without a name is the plan's.
fn week_end(limits: &Value) -> Option<i64> {
    if text(&limits["limit_id"]).is_some_and(|id| !id.eq_ignore_ascii_case("codex")) {
        return None;
    }
    [&limits["primary"], &limits["secondary"]]
        .into_iter()
        .find(|window| window["window_minutes"].as_u64() == Some(WEEK_MINUTES))?["resets_at"]
        .as_i64()
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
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
    /// When this file's own conversation began.
    started: Option<DateTime<Utc>>,
    parent: Option<String>,
    /// When the paying account's week ends, from each time on that it changed.
    weeks: Vec<(DateTime<Utc>, Option<i64>)>,
}

impl State {
    pub fn account(&self) -> Option<&str> {
        self.creator_account.as_deref()
    }

    pub fn session_id(&self) -> &str {
        &self.session
    }

    /// The conversation that started this one as its subagent.
    pub fn parent(&self) -> Option<&str> {
        self.parent.as_deref()
    }

    /// When the week of the account in use at `time` ends, if the log says.
    pub fn week_end(&self, time: DateTime<Utc>) -> Option<i64> {
        let next = self.weeks.partition_point(|(from, _)| *from <= time);
        self.weeks[..next].last()?.1
    }

    fn see_week(&mut self, time: DateTime<Utc>, limits: &Value) {
        let end = week_end(limits);
        let same = match (self.weeks.last(), end) {
            (Some((_, Some(last))), Some(end)) => last.abs_diff(end) <= SAME_WEEK,
            (Some((_, last)), end) => *last == end,
            (None, end) => end.is_none(),
        };
        if !same {
            self.weeks.push((time, end));
        }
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
            Some("session_meta") if self.session.is_empty() => self.session(&row, data),
            Some("turn_context") => {
                if let Some(model) = owned(&data["model"]) {
                    self.model = Some(model);
                }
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

    fn session(&mut self, row: &Value, data: &Value) {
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
        self.parent = owned(&data["parent_thread_id"]);
        self.started = time(&data["timestamp"])
            .or_else(|_| time(&row["timestamp"]))
            .ok();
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
        let timestamp = time(&row["timestamp"])?;
        let previous = std::mem::replace(&mut self.last, total);
        // A request from before the fork is the parent's, copied with the
        // conversation. The parent's own log counts it.
        if self.fork && self.started.is_some_and(|start| timestamp < start) {
            return Ok(None);
        }
        self.see_week(timestamp, &data["rate_limits"]);
        if total == previous {
            return Ok(None);
        }
        let first = !std::mem::replace(&mut self.has_count, true);
        // A fork can start with the parent's cumulative usage in its first
        // event. Use only its own last request when those counters differ.
        let last = || {
            info.get("last_token_usage")
                .filter(|v| !v.is_null())
                .map(|v| serde_json::from_value::<Counts>(v.clone()))
                .transpose()
        };
        let delta = if first && self.fork {
            last()?.context("Codex fork has no own-request counters")?
        } else if let Some(delta) = total.since(previous) {
            delta
        } else if total.input_tokens.saturating_add(total.output_tokens)
            < previous.input_tokens.saturating_add(previous.output_tokens)
            || last()? == Some(total)
        {
            total
        } else {
            anyhow::bail!("Codex usage counters decreased without a confirmed reset");
        };
        if self.session.is_empty() {
            anyhow::bail!("Codex token counters precede the session ID");
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(state: &mut State, record: Value) -> Result<Option<Turn>> {
        state.parse(record.to_string().as_bytes())
    }

    fn count(input: u64, cache: u64, last_input: u64, last_cache: u64) -> Value {
        json!({
            "timestamp":"2026-12-08T01:00:00Z","type":"event_msg",
            "payload":{"type":"token_count","info":{
                "total_token_usage":{"input_tokens":input,"cached_input_tokens":cache},
                "last_token_usage":{"input_tokens":last_input,"cached_input_tokens":last_cache}
            }}
        })
    }

    #[test]
    fn usage_codex_keeps_the_fork_identity_and_counts_its_requests_only() {
        let mut state = State::default();
        parse(
            &mut state,
            json!({"type":"session_meta","payload":{
                "id":"child", "forked_from_id":"parent", "agent_path":"/root/worker",
                "model":"child-model", "account_scoped":true, "creator_account_id":"child-account"
            }}),
        )
        .unwrap();
        parse(&mut state, json!({"type":"session_meta","payload":{
            "id":"parent", "model":"parent-model", "account_scoped":true, "creator_account_id":"parent-account"
        }})).unwrap();
        parse(
            &mut state,
            json!({"type":"turn_context","payload":{"cwd":"/work"}}),
        )
        .unwrap();

        let first = parse(&mut state, count(200, 180, 20, 10)).unwrap().unwrap();
        assert_eq!(first.session_id, "child");
        assert!(first.subagent);
        assert_eq!(first.model, "child-model");
        assert_eq!(state.account(), Some("child-account"));
        assert_eq!(first.tokens.total(), 20);
        assert!(parse(&mut state, count(200, 180, 20, 10))
            .unwrap()
            .is_none());
        let next = parse(&mut state, count(225, 195, 25, 15)).unwrap().unwrap();
        assert_eq!(next.tokens.total(), 25);
    }

    #[test]
    fn usage_codex_accepts_a_reset_with_matching_last_request_counters() {
        let mut state = State::default();
        parse(
            &mut state,
            json!({"type":"session_meta","payload":{"id":"session"}}),
        )
        .unwrap();
        parse(&mut state, count(1000, 800, 1000, 800)).unwrap();
        let reset = parse(&mut state, count(1200, 0, 1200, 0)).unwrap().unwrap();
        assert_eq!(reset.tokens.total(), 1200);
    }

    #[test]
    fn usage_codex_leaves_a_parents_copied_requests_to_the_parent() {
        let at = |time: &str, mut record: Value| {
            record["timestamp"] = time.into();
            record
        };
        let start = |fork: Option<&str>| {
            json!({"type":"session_meta","payload":{
                "id":"child", "forked_from_id":fork, "timestamp":"2026-12-08T02:00:00Z"
            }})
        };
        let copied = [
            at("2026-12-08T01:00:00Z", count(100, 0, 100, 0)),
            at("2026-12-08T01:30:00Z", count(300, 0, 200, 0)),
        ];
        let own = [
            at("2026-12-08T02:00:05Z", count(350, 0, 50, 0)),
            at("2026-12-08T02:01:00Z", count(420, 0, 70, 0)),
        ];
        let total = |fork| {
            let mut state = State::default();
            parse(&mut state, start(fork)).unwrap();
            copied
                .iter()
                .chain(&own)
                .filter_map(|record| parse(&mut state, record.clone()).unwrap())
                .map(|turn| turn.tokens.total())
                .collect::<Vec<_>>()
        };
        assert_eq!(total(Some("parent")), [50, 70]);
        // Only a fork copies: a clock set back loses nothing elsewhere.
        assert_eq!(total(None), [100, 200, 50, 70]);
    }

    #[test]
    fn usage_codex_keeps_the_week_of_the_plans_own_limit_from_each_change_on() {
        let mut state = State::default();
        parse(
            &mut state,
            json!({"type":"session_meta","payload":{"id":"session"}}),
        )
        .unwrap();
        let week = |end: i64| json!({"window_minutes":10080,"resets_at":end});
        let short = json!({"window_minutes":300,"resets_at":7});
        for (minute, limits) in [
            (1, json!({"primary":short, "secondary":week(1000)})),
            (2, json!({"limit_id":"codex", "primary":week(1001)})),
            (3, json!({"limit_id":"codex", "primary":week(9000)})),
            // One model's own limit, and no limit at all.
            (4, json!({"limit_id":"codex_spark", "primary":week(5)})),
            (5, Value::Null),
        ] {
            let mut record = count(minute * 100, 0, 100, 0);
            record["timestamp"] = format!("2026-12-08T01:0{minute}:00Z").into();
            record["payload"]["rate_limits"] = limits;
            parse(&mut state, record).unwrap();
        }
        let at =
            |minute| state.week_end(time(&json!(format!("2026-12-08T01:0{minute}:30Z"))).unwrap());
        assert_eq!(
            [0, 1, 2, 3, 4, 5].map(at),
            [None, Some(1000), Some(1000), Some(9000), None, None]
        );
        assert_eq!(state.weeks.len(), 3);
    }
}
