//! The model a conversation last ran on, as its agent's own files say.
//!
//! cswap resumes a conversation with the options of the launch that started
//! it. A person may switch models inside the conversation (Claude's and
//! Codex's `/model`), so the model of that launch can be out of date. A
//! resume sets the recorded model option to the model the conversation last
//! used; a launch with no model option is left alone, because the agent's
//! own `/model` changes the settings a bare launch follows.
//!
//! - Claude: the transcript `projects/<folder>/<id>.jsonl`. Each reply names
//!   its model (`message.model`), used as written. A `/model` with no reply
//!   after it shows only in its output, "Set model to `Opus 5.5`". It counts
//!   when it names an exact `claude-…` id, an alias (`opus[1m]`), "Default"
//!   (the recorded model option is removed), or a person's name of a model
//!   of 4.5 or later ("Opus 5.5 (1M context)" is `claude-opus-5-5[1m]`).
//!   That last one is not used when the reply before it ran on a provider's
//!   id (Bedrock, Vertex): the reply's id is. Any other name is not known,
//!   and the reply before it counts.
//! - Codex: the rollout `rollout-…-<id>.jsonl` under `sessions` or
//!   `archived_sessions`. Each turn names its model (`turn_context`), and a
//!   `/model` is written at once (`thread_settings_applied`). Archived
//!   rollouts compressed as `.jsonl.zst` are not read.
//! - Grok: `sessions/<folder>/<id>/summary.json` holds `current_model_id`.
//! - Antigravity keeps its conversations in databases cswap does not read,
//!   so its launch options are left as they are.
//!
//! The conversation's files are looked for in the folders of the account
//! first, then of the agent's other accounts; of several copies, the one
//! written last counts. When none can be read or none names a model,
//! nothing is guessed: the recorded options stay as they are.

use std::borrow::Cow;
use std::fs::File;
use std::path::{Path, PathBuf};

use memchr::memmem;
use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::Value;

use crate::harness::{launch, Harness};
use crate::sessions::is_id;
use crate::store::{Account, Registry};

/// How far back from its end a transcript is read for the last model.
/// Past this the model is not known, which leaves the options as they are.
const TAIL: u64 = 16 * 1024 * 1024;

/// What a conversation's files say its model is now.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Last {
    Model(String),
    /// The agent's default: no model option.
    Default,
}

/// `options`, the launch options of `acc`'s agent that resume conversation
/// `session`, with their model option set to the model that conversation
/// last ran on. As they are when there is no conversation, no model option,
/// or its files do not name a model.
pub(crate) fn follow(
    reg: &Registry,
    acc: &Account,
    session: Option<&str>,
    options: &[String],
) -> Vec<String> {
    let Some(id) = session else {
        return options.to_vec();
    };
    let h = acc.harness;
    match last(reg, acc, id) {
        Some(Last::Model(model)) => launch::with_model(h, options, Some(&model)),
        Some(Last::Default) => launch::with_model(h, options, None),
        None => {
            debug(&format!(
                "{} conversation {id}: no model found in its files, so its recorded options stay",
                h.name()
            ));
            options.to_vec()
        }
    }
}

/// The file `acc`'s agent writes conversation `id` to as it goes on. None
/// when there is none, or the id is not one an agent writes.
fn file_of(reg: &Registry, acc: &Account, id: &str) -> Option<PathBuf> {
    if !is_id(id) {
        return None;
    }
    match acc.harness {
        Harness::Claude => crate::claude_owner::transcript(reg, Some(acc), id),
        Harness::Codex => codex_rollout(reg, acc, id),
        Harness::Grok => grok_summary(reg, acc, id),
        Harness::Agy => agy_database(reg, acc, id),
    }
}

/// When conversation `id` of `acc`'s agent was last written to, in seconds
/// since 1970: when that agent was last active, awake or not.
pub(crate) fn active_at(reg: &Registry, acc: &Account, id: &str) -> Option<i64> {
    let changed = std::fs::metadata(file_of(reg, acc, id)?)
        .and_then(|m| m.modified())
        .ok()?;
    Some(chrono::DateTime::<chrono::Utc>::from(changed).timestamp())
}

/// The model conversation `id` of `acc`'s agent last ran on.
fn last(reg: &Registry, acc: &Account, id: &str) -> Option<Last> {
    // Antigravity's files do not name one.
    if acc.harness == Harness::Agy {
        return None;
    }
    let path = file_of(reg, acc, id)?;
    match acc.harness {
        Harness::Claude => claude_last(&path),
        Harness::Codex => in_tail(&path, codex_line).map(Last::Model),
        Harness::Grok => grok_model(&path).map(Last::Model),
        Harness::Agy => None,
    }
}

/// `CSWAP_DEBUG=1` prints why a step was left as it was.
fn debug(text: &str) {
    if std::env::var_os("CSWAP_DEBUG").is_some_and(|v| v == "1") {
        eprintln!("cswap: debug: {text}");
    }
}

/// The last value `line` gives for a line of `path`, read back from its end.
fn in_tail<T>(path: &Path, line: impl FnMut(&[u8]) -> Option<T>) -> Option<T> {
    let mut file = File::open(path).ok()?;
    crate::fsx::rfind_line(&mut file, TAIL, line)
}

fn has(line: &[u8], needle: &[u8]) -> bool {
    memmem::find(line, needle).is_some()
}

/// A model id as the agents write it: not empty, and not a placeholder such
/// as Claude's `<synthetic>`.
fn usable(model: &str) -> bool {
    !model.is_empty() && !model.starts_with('<')
}

fn model_of(v: &Value) -> Option<String> {
    v.as_str().filter(|m| usable(m)).map(str::to_string)
}

// ------------------------------------------------------------------ Claude

/// What one line of a Claude transcript says about the model.
#[derive(Debug, PartialEq, Eq)]
enum Seen {
    /// A reply in the conversation itself, not a subagent's.
    Reply(String),
    /// `/model` to an exact id, an alias, or the default.
    Switch(Last),
    /// `/model` to a model named for people, as its first-party id.
    Named(String),
    /// `/model` to a model cswap cannot name.
    Unknown,
}

/// Only what is read of a Claude transcript line: the rest is skipped.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeLine<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(borrow)]
    subtype: Option<Cow<'a, str>>,
    is_sidechain: Option<bool>,
    #[serde(borrow)]
    message: Option<ClaudeMessage<'a>>,
    #[serde(borrow)]
    content: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct ClaudeMessage<'a> {
    model: Option<String>,
    #[serde(borrow)]
    content: Option<&'a RawValue>,
}

/// The last model of a Claude transcript. A model named for people counts
/// only when the reply before it, if any, ran on a first-party id.
fn claude_last(path: &Path) -> Option<Last> {
    let mut named: Option<String> = None;
    // A switch cswap cannot name: only a reply before it counts.
    let mut unknown = false;
    let found = in_tail(path, |line| match claude_line(line)? {
        Seen::Reply(model) => Some(Last::Model(match named.take() {
            Some(n) if !is_provider_id(&model) => n,
            _ => model,
        })),
        Seen::Switch(to) if named.is_none() && !unknown => Some(to),
        Seen::Named(n) if named.is_none() && !unknown => {
            named = Some(n);
            None
        }
        Seen::Unknown => {
            unknown |= named.is_none();
            None
        }
        _ => None,
    });
    found.or_else(|| named.map(Last::Model))
}

/// A model id of a cloud provider's Claude: `us.anthropic.…:0`, `…@2025…`.
fn is_provider_id(model: &str) -> bool {
    model.contains(['.', ':', '@'])
}

/// What one line of a Claude transcript says about the model.
fn claude_line(line: &[u8]) -> Option<Seen> {
    // Cheap first: most lines are neither, and a subagent's progress quotes
    // its replies.
    if !has(line, b"\"assistant\"") && !has(line, b"<local-command-stdout>") {
        return None;
    }
    if has(line, b"\"type\":\"progress\"") {
        return None;
    }
    let row: ClaudeLine<'_> = serde_json::from_slice(line).ok()?;
    if row.is_sidechain == Some(true) {
        return None;
    }
    match row.kind.as_ref() {
        "assistant" => row.message?.model.filter(|m| usable(m)).map(Seen::Reply),
        "user" => model_switch(&text(row.message?.content?)?),
        "system" if row.subtype.as_deref() == Some("local_command") => {
            model_switch(&text(row.content?)?)
        }
        _ => None,
    }
}

/// A JSON string's text; none for anything else.
fn text(raw: &RawValue) -> Option<String> {
    raw.get()
        .starts_with('"')
        .then(|| serde_json::from_str(raw.get()).ok())
        .flatten()
}

/// The model a whole `/model` output sets or keeps.
fn model_switch(text: &str) -> Option<Seen> {
    let out = text
        .trim()
        .strip_prefix("<local-command-stdout>")?
        .strip_suffix("</local-command-stdout>")?;
    let rest = ["Set model to `", "Kept model as `"]
        .iter()
        .find_map(|said| out.strip_prefix(said))?;
    let (name, _) = rest.split_once('`')?;
    Some(switched_to(name))
}

/// What a `/model` output means by the model it names.
fn switched_to(name: &str) -> Seen {
    if name == "Default" || name.starts_with("Default ") {
        Seen::Switch(Last::Default)
    } else if is_claude_id(name) {
        Seen::Switch(Last::Model(name.to_string()))
    } else {
        claude_id(name).map_or(Seen::Unknown, Seen::Named)
    }
}

/// An exact Claude model id (`claude-opus-5-5`) or alias (`opus`), either
/// with Claude's `[1m]`.
fn is_claude_id(name: &str) -> bool {
    let base = name.strip_suffix("[1m]").unwrap_or(name);
    launch::CLAUDE_ALIASES.contains(&base)
        || base.strip_prefix("claude-").is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// Claude's first-party id for the model a person reads as `name`:
/// "Opus 5.5" is `claude-opus-5-5`, and "Opus 5.5 (1M context)" is
/// `claude-opus-5-5[1m]`. Only for the families with an alias and versions
/// from 4.5 on, whose ids have this shape; none for anything else.
fn claude_id(name: &str) -> Option<String> {
    let (name, suffix) = match name.strip_suffix(" (1M context)") {
        Some(name) => (name, "[1m]"),
        None => (name, ""),
    };
    let (family, version) = name.split_once(' ')?;
    let family = family.to_ascii_lowercase();
    let (major, minor) = version.split_once('.')?;
    let number = |s: &str| {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
    };
    let (x, y) = (number(major)?, number(minor)?);
    (launch::CLAUDE_ALIASES.contains(&family.as_str()) && (x, y) >= (4, 5))
        .then(|| format!("claude-{family}-{major}-{minor}{suffix}"))
}

// ------------------------------------------------------------------- Codex

/// The rollout of Codex conversation `id`, in the `sessions` or
/// `archived_sessions` folder of `acc` or another Codex account.
fn codex_rollout(reg: &Registry, acc: &Account, id: &str) -> Option<PathBuf> {
    let roots = ["sessions", "archived_sessions"]
        .into_iter()
        .flat_map(|sub| reg.shared_dirs(Harness::Codex, sub, Some(acc)));
    crate::fsx::newest(
        roots
            .filter_map(|root| rollout_in(&root, id))
            .collect::<Vec<_>>(),
    )
}

/// The rollout of Codex conversation `id` in one such folder.
pub(crate) fn rollout_in(root: &Path, id: &str) -> Option<PathBuf> {
    let suffix = format!("-{id}.jsonl");
    find_file(root, 3, &|name: &str| {
        name.starts_with("rollout-") && name.ends_with(&suffix)
    })
}

/// A file in `dir` or up to `depth` folders below it whose name is
/// `wanted`, newest names first: Codex names its folders by date.
fn find_file(dir: &Path, depth: usize, wanted: &dyn Fn(&str) -> bool) -> Option<PathBuf> {
    let mut entries: Vec<(String, bool)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let folder = e.file_type().ok()?.is_dir();
            Some((e.file_name().into_string().ok()?, folder))
        })
        .collect();
    entries.sort_by(|a, b| b.0.cmp(&a.0));
    if let Some((name, _)) = entries
        .iter()
        .find(|(name, folder)| !folder && wanted(name))
    {
        return Some(dir.join(name));
    }
    if depth == 0 {
        return None;
    }
    entries
        .iter()
        .filter(|(_, folder)| *folder)
        .find_map(|(name, _)| find_file(&dir.join(name), depth - 1, wanted))
}

/// The model one line of a Codex rollout names: a turn's settings, or
/// settings applied by `/model` before the next turn.
fn codex_line(line: &[u8]) -> Option<String> {
    if !has(line, b"turn_context") && !has(line, b"thread_settings_applied") {
        return None;
    }
    let v: Value = serde_json::from_slice(line).ok()?;
    let payload = &v["payload"];
    match v["type"].as_str()? {
        "turn_context" => model_of(&payload["model"]),
        "event_msg" if payload["type"] == "thread_settings_applied" => {
            model_of(&payload["thread_settings"]["model"])
        }
        _ => None,
    }
}

// -------------------------------------------------------------------- Grok

/// The summary of Grok conversation `id`, in the sessions folder of `acc`
/// or another Grok account: `sessions/<folder>/<id>/summary.json`.
fn grok_summary(reg: &Registry, acc: &Account, id: &str) -> Option<PathBuf> {
    let found: Vec<PathBuf> = reg
        .shared_dirs(Harness::Grok, "sessions", Some(acc))
        .into_iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flat_map(|dirs| {
            dirs.flatten()
                .map(|f| f.path().join(id).join("summary.json"))
        })
        .filter(|path| path.is_file())
        .collect();
    crate::fsx::newest(found)
}

fn grok_model(path: &Path) -> Option<String> {
    model_of(&crate::fsx::read_value(path)?["current_model_id"])
}

// ------------------------------------------------------------- Antigravity

/// The database of Antigravity conversation `id`, or the log its newest
/// writes are still in, whichever was written last.
fn agy_database(reg: &Registry, acc: &Account, id: &str) -> Option<PathBuf> {
    let found = reg
        .shared_dirs(Harness::Agy, "antigravity-cli/conversations", Some(acc))
        .into_iter()
        .flat_map(|dir| ["db", "db-wal"].map(|ext| dir.join(format!("{id}.{ext}"))));
    crate::fsx::newest(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Sandbox;
    use std::fs;
    use std::time::{Duration, SystemTime};

    const ID: &str = "32efd4c2-3347-4240-a60a-61b639bc1ece";

    fn reply(model: &str) -> String {
        format!(
            r#"{{"parentUuid":"p","isSidechain":false,"message":{{"model":"{model}","role":"assistant","content":[]}},"type":"assistant","sessionId":"{ID}"}}"#
        )
    }

    fn subagent(model: &str) -> String {
        reply(model).replace(r#""isSidechain":false"#, r#""isSidechain":true"#)
    }

    fn progress(model: &str) -> String {
        format!(
            r#"{{"type":"progress","data":{{"message":{{"type":"assistant","message":{{"model":"{model}"}}}}}}}}"#
        )
    }

    fn said(n: usize) -> String {
        format!(
            r#"{{"type":"user","message":{{"role":"user","content":"line {n} {}"}}}}"#,
            "x".repeat(300)
        )
    }

    fn switched(name: &str) -> String {
        format!(
            r#"{{"type":"user","message":{{"role":"user","content":"<local-command-stdout>Set model to `{name}` and saved as your default for new sessions</local-command-stdout>"}}}}"#
        )
    }

    fn write(path: &Path, lines: &[String]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, lines.join("\n") + "\n").unwrap();
    }

    fn model(m: &str) -> Option<Last> {
        Some(Last::Model(m.into()))
    }

    /// The last model of a transcript of `lines`.
    fn of(lines: &[String]) -> Option<Last> {
        let sb = Sandbox::new();
        let path = sb.root().join("t.jsonl");
        write(&path, lines);
        claude_last(&path)
    }

    #[test]
    fn the_last_reply_near_the_end_names_the_model() {
        let lines = [
            reply("claude-fable-5-2"),
            said(1),
            reply("claude-opus-5-5"),
            said(2),
            subagent("claude-haiku-4-5"),
            progress("claude-haiku-4-5"),
            reply("<synthetic>"),
        ];
        assert_eq!(of(&lines), model("claude-opus-5-5"));
    }

    #[test]
    fn a_reply_far_back_in_a_long_transcript_is_found() {
        let sb = Sandbox::new();
        let path = sb.root().join("b.jsonl");
        let mut lines = vec![reply("claude-fable-5-2"), reply("claude-opus-5-5")];
        lines.extend((0..5000).map(said));
        write(&path, &lines);
        assert!(fs::metadata(&path).unwrap().len() > 2 * crate::fsx::LINE_CHUNK);
        assert_eq!(claude_last(&path), model("claude-opus-5-5"));
    }

    #[test]
    fn a_line_longer_than_a_chunk_is_read_whole() {
        let long = format!(
            r#"{{"isSidechain":false,"message":{{"model":"claude-opus-5-5","content":"{}"}},"type":"assistant"}}"#,
            "y".repeat(3 * crate::fsx::LINE_CHUNK as usize)
        );
        assert_eq!(
            of(&[reply("claude-fable-5-2"), long, said(1)]),
            model("claude-opus-5-5")
        );
    }

    #[test]
    fn no_reply_or_unreadable_lines_name_no_model() {
        assert_eq!(of(&[said(1), said(2)]), None);
        // Broken lines are passed over, down to the last whole reply.
        let broken = [
            reply("claude-opus-5-5"),
            r#"{"type":"assistant","message":{"model":"claude-fable"#.to_string(),
            "not json \"assistant\"".to_string(),
        ];
        assert_eq!(of(&broken), model("claude-opus-5-5"));
        let sb = Sandbox::new();
        assert_eq!(claude_last(&sb.root().join("missing.jsonl")), None);
    }

    #[test]
    fn a_model_switch_with_no_reply_after_it_counts() {
        let fable = reply("claude-fable-5-2");
        assert_eq!(
            of(&[fable.clone(), switched("Opus 5.5")]),
            model("claude-opus-5-5")
        );
        assert_eq!(
            of(&[fable.clone(), switched("Opus 5.5 (1M context)")]),
            model("claude-opus-5-5[1m]")
        );
        assert_eq!(
            of(&[fable.clone(), switched("claude-opus-5-5")]),
            model("claude-opus-5-5")
        );
        assert_eq!(
            of(&[fable.clone(), switched("opus[1m]")]),
            model("opus[1m]")
        );
        assert_eq!(
            of(&[fable.clone(), switched("Default")]),
            Some(Last::Default)
        );
        // Claude also writes it as a system record; "Kept" keeps a model.
        let kept = r#"{"type":"system","subtype":"local_command","content":"<local-command-stdout>Kept model as `Fable 5.2`</local-command-stdout>"}"#;
        assert_eq!(
            of(&[reply("claude-opus-5-5"), kept.to_string()]),
            model("claude-fable-5-2")
        );
        // A reply after the switch is what ran last.
        assert_eq!(
            of(&[switched("Opus 5.5"), fable.clone()]),
            model("claude-fable-5-2")
        );
    }

    #[test]
    fn a_switch_cswap_cannot_name_falls_back_to_the_reply_before_it() {
        let fable = reply("claude-fable-5-2");
        for name in ["Sonnet 3.7", "Opus 4.1", "Claude 4.5", "Something"] {
            assert_eq!(
                of(&[fable.clone(), switched(name)]),
                model("claude-fable-5-2"),
                "{name}"
            );
        }
        // An earlier switch does not count past it either.
        assert_eq!(
            of(&[fable.clone(), switched("Opus 5.5"), switched("Opus 4.1")]),
            model("claude-fable-5-2")
        );
        // With no reply before it, nothing is known.
        assert_eq!(of(&[switched("Something")]), None);
        // Output without its closing tag is a person's text, not `/model`.
        let typed = r#"{"type":"user","message":{"content":"<local-command-stdout>Set model to `Opus 5.5` please"}}"#;
        assert_eq!(
            of(&[fable.clone(), typed.to_string()]),
            model("claude-fable-5-2")
        );
    }

    #[test]
    fn a_name_is_not_made_into_an_id_on_a_cloud_provider() {
        let bedrock = reply("us.anthropic.claude-opus-5-5-v1:0");
        assert_eq!(
            of(&[bedrock.clone(), switched("Opus 5.5")]),
            model("us.anthropic.claude-opus-5-5-v1:0")
        );
        // An exact id or alias is passed on as it is.
        assert_eq!(of(&[bedrock, switched("opus")]), model("opus"));
    }

    #[test]
    fn people_names_become_claude_ids_only_where_the_shape_holds() {
        assert_eq!(claude_id("Opus 5.5").as_deref(), Some("claude-opus-5-5"));
        assert_eq!(
            claude_id("Sonnet 4.5").as_deref(),
            Some("claude-sonnet-4-5")
        );
        assert_eq!(
            claude_id("Fable 5.2 (1M context)").as_deref(),
            Some("claude-fable-5-2[1m]")
        );
        for name in [
            "Default",
            "Opus 5",
            "Opus 4.1",
            "Opus 4.0",
            "Sonnet 3.7",
            "Haiku 3.5",
            "Claude 4.5",
            "Opus x.5",
            " 5.5",
            "Opus 5.5 (beta)",
        ] {
            assert_eq!(claude_id(name), None, "{name}");
        }
        for (name, exact) in [
            ("claude-opus-5-5", true),
            ("claude-opus-5-5[1m]", true),
            ("sonnet", true),
            ("haiku[1m]", true),
            ("claude-", false),
            ("Opus 5.5", false),
            ("gpt-5", false),
        ] {
            assert_eq!(is_claude_id(name), exact, "{name}");
        }
    }

    #[test]
    fn codex_takes_the_last_turn_or_model_switch() {
        let sb = Sandbox::new();
        let path = sb.root().join("rollout.jsonl");
        let turn = |m: &str| {
            format!(r#"{{"timestamp":"t","type":"turn_context","payload":{{"model":"{m}"}}}}"#)
        };
        let applied = |m: &str| {
            format!(
                r#"{{"timestamp":"t", "type": "event_msg","payload":{{"type":"thread_settings_applied","thread_settings":{{"model":"{m}"}}}}}}"#
            )
        };
        // A later settings change that names no model leaves the last one.
        let effort = r#"{"type":"event_msg","payload":{"type":"thread_settings_applied","thread_settings":{"reasoning_effort":"high"}}}"#;
        let item = r#"{"type":"response_item","payload":{"type":"message","model":"no"}}"#;
        write(
            &path,
            &[turn("gpt-a"), item.into(), applied("gpt-b"), effort.into()],
        );
        assert_eq!(in_tail(&path, codex_line).as_deref(), Some("gpt-b"));
        write(&path, &[applied("gpt-b"), turn("gpt-c"), item.into()]);
        assert_eq!(in_tail(&path, codex_line).as_deref(), Some("gpt-c"));
        write(&path, &[item.into()]);
        assert_eq!(in_tail(&path, codex_line), None);
    }

    /// The registry with the agent's own login of `h`, and its config dir.
    fn registry(sb: &Sandbox, h: Harness) -> (Registry, PathBuf) {
        let dir = sb.native(h);
        (Registry::load().unwrap(), dir)
    }

    fn native(reg: &Registry, h: Harness) -> &Account {
        reg.of(h).find(|a| a.is_native()).unwrap()
    }

    fn words(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn a_resume_takes_the_model_its_conversation_last_ran_on() {
        let sb = Sandbox::new();
        let (reg, dir) = registry(&sb, Harness::Claude);
        let acc = native(&reg, Harness::Claude);
        let transcript = dir
            .join("projects/-home-me-code")
            .join(format!("{ID}.jsonl"));
        write(
            &transcript,
            &[reply("claude-fable-5-2"), reply("claude-opus-5-5")],
        );
        let recorded = words(&["--cswap-replay", "--model", "claude-fable-5-2"]);
        assert_eq!(
            follow(&reg, acc, Some(ID), &recorded),
            ["--cswap-replay", "--model", "claude-opus-5-5"]
        );
        // A launch with no model option keeps following the agent's settings.
        let bare = words(&["--cswap-replay"]);
        assert_eq!(follow(&reg, acc, Some(ID), &bare), bare);
        // No conversation, or one with no transcript: as recorded.
        assert_eq!(follow(&reg, acc, None, &recorded), recorded);
        let other = "01a1bf9a-76b0-7b43-bb3d-7bdb7ad98004";
        assert_eq!(follow(&reg, acc, Some(other), &recorded), recorded);
        // "Default" takes the model option away.
        write(
            &transcript,
            &[reply("claude-fable-5-2"), switched("Default")],
        );
        assert_eq!(follow(&reg, acc, Some(ID), &recorded), ["--cswap-replay"]);
    }

    fn age(path: &Path, secs: u64) {
        let at = SystemTime::now() - Duration::from_secs(secs);
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(at)
            .unwrap();
    }

    /// One account does not share its projects folder: both hold a copy of
    /// the conversation, and the one written last counts.
    #[test]
    fn of_two_copies_the_one_written_last_counts() {
        let sb = Sandbox::new();
        let (_, native_dir) = registry(&sb, Harness::Claude);
        let work = crate::manage::create(Harness::Claude, "work").unwrap();
        let reg = Registry::load().unwrap();
        let stale = native_dir.join("projects/a").join(format!("{ID}.jsonl"));
        let fresh = work
            .config_dir()
            .join("projects/b")
            .join(format!("{ID}.jsonl"));
        if fs::canonicalize(native_dir.join("projects")).ok()
            == fs::canonicalize(work.config_dir().join("projects")).ok()
        {
            // cswap links the folders when it makes the account: unlink it.
            let link = work.config_dir().join("projects");
            let _ = crate::platform::remove_link(&link);
            let _ = fs::remove_dir_all(&link);
        }
        write(&stale, &[reply("claude-fable-5-2")]);
        write(&fresh, &[reply("claude-opus-5-5")]);
        age(&stale, 60);
        let recorded = words(&["--model", "claude-fable-5-2"]);
        for acc in reg.of(Harness::Claude) {
            assert_eq!(
                follow(&reg, acc, Some(ID), &recorded),
                ["--model", "claude-opus-5-5"]
            );
        }
    }

    #[test]
    fn codex_and_grok_conversations_are_found_by_id() {
        let sb = Sandbox::new();
        let (codex, dir) = registry(&sb, Harness::Codex);
        let acc = native(&codex, Harness::Codex);
        let rollout = |root: &str| {
            dir.join(root)
                .join(format!("rollout-2026-12-14T14-49-13-{ID}.jsonl"))
        };
        let turn = |m: &str| format!(r#"{{"type":"turn_context","payload":{{"model":"{m}"}}}}"#);
        // Only an archived copy.
        write(&rollout("archived_sessions"), &[turn("gpt-b")]);
        assert_eq!(
            follow(&codex, acc, Some(ID), &words(&["-m", "gpt-a"])),
            ["-m", "gpt-b"]
        );
        // A newer one in the dated folders wins.
        age(&rollout("archived_sessions"), 60);
        write(&rollout("sessions/2026/12/14"), &[turn("gpt-c")]);
        assert_eq!(
            follow(&codex, acc, Some(ID), &words(&["-c", "model=\"gpt-a\""])),
            ["-c", "model=\"gpt-c\""]
        );

        let (grok, dir) = registry(&sb, Harness::Grok);
        let acc = native(&grok, Harness::Grok);
        let summary = dir
            .join("sessions/%2Fhome%2Fme")
            .join(ID)
            .join("summary.json");
        write(
            &summary,
            &[r#"{"current_model_id":"grok-4.7"}"#.to_string()],
        );
        assert_eq!(
            follow(&grok, acc, Some(ID), &words(&["-m", "grok-4"])),
            ["-m", "grok-4.7"]
        );
        let (agy, _) = registry(&sb, Harness::Agy);
        let acc = native(&agy, Harness::Agy);
        let recorded = words(&["--model", "x"]);
        assert_eq!(follow(&agy, acc, Some(ID), &recorded), recorded);
    }

    #[test]
    fn a_conversation_was_last_active_when_its_file_was_last_written() {
        let sb = Sandbox::new();
        let now = chrono::Utc::now().timestamp();
        let seen = |h: Harness, files: &[(&str, u64)]| {
            let (reg, dir) = registry(&sb, h);
            for (file, seconds) in files {
                let path = dir.join(file.replace("ID", ID));
                write(&path, &["{}".to_string()]);
                age(&path, *seconds);
            }
            active_at(&reg, native(&reg, h), ID).map(|at| now - at)
        };
        let about = |got: Option<i64>, want: i64| {
            let got = got.expect("a time");
            assert!((got - want).abs() <= 5, "{got} s ago, not {want}");
        };
        assert_eq!(seen(Harness::Claude, &[]), None);
        about(
            seen(Harness::Claude, &[("projects/-home-me/ID.jsonl", 600)]),
            600,
        );
        about(
            seen(
                Harness::Codex,
                &[(
                    "sessions/2026/12/14/rollout-2026-12-14T14-49-13-ID.jsonl",
                    700,
                )],
            ),
            700,
        );
        // Antigravity's newest writes are in the log beside its database.
        let agy = [
            ("antigravity-cli/conversations/ID.db", 90_000),
            ("antigravity-cli/conversations/ID.db-wal", 800),
        ];
        about(seen(Harness::Agy, &agy), 800);
    }
}
