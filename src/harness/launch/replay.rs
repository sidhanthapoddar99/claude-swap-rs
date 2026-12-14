//! Keep the user's options and effective launch defaults for herdr. Trust and
//! temporary merged settings are worked out again in the next launch.

use super::{
    cache_settings, is_inline_settings, settings_cache_dir, spec, Arguments, Defaults, Harness,
    ParsedFlag, REPLAY, REPLAY_ENV, REPLAY_SANDBOX,
};
use crate::store::HarnessSettings;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::process::Command;

pub fn is_replay(word: &str) -> bool {
    word == REPLAY || word.starts_with(REPLAY_SANDBOX)
}

#[derive(Serialize, Deserialize)]
struct Record {
    pid: u32,
    options: Vec<String>,
}

pub fn recorded_options(raw: &str, pid: u32) -> Option<Vec<String>> {
    let record: Record = serde_json::from_str(raw).ok()?;
    // An agent's child can inherit the record, but cannot claim it as its own.
    (record.pid == pid && record.options.first().is_some_and(|word| is_replay(word)))
        .then_some(record.options)
}

/// Recorded modes and sandboxes replace dashboard defaults for the replay.
/// Its trust toggle still comes from the dashboard.
pub fn restore_defaults(hs: &mut HarnessSettings, words: &mut Vec<String>) {
    if let Some(word) = words.first().filter(|word| is_replay(word)) {
        hs.start_mode = None;
        hs.sandbox = word.strip_prefix(REPLAY_SANDBOX).map(str::to_string);
        words.remove(0);
    }
}

pub(super) fn record(
    cmd: &mut Command,
    args: &Arguments<'_>,
    defaults: &Defaults<'_>,
    sandbox_in_settings: bool,
) -> Result<()> {
    let sandbox = defaults.sandbox;
    let marker = match sandbox.filter(|_| sandbox_in_settings) {
        Some(choice) => format!("{REPLAY_SANDBOX}{}", choice.id),
        None => REPLAY.to_string(),
    };
    let mut options = vec![marker];
    options.extend(
        defaults
            .mode
            .into_iter()
            .chain(sandbox.filter(|_| !sandbox_in_settings))
            .flat_map(|choice| choice.args.iter().copied().map(str::to_string)),
    );
    options.extend(carried(args, None)?);
    let record = Record {
        pid: std::process::id(),
        options,
    };
    cmd.env(REPLAY_ENV, serde_json::to_string(&record)?);
    Ok(())
}

/// The option every agent takes for its model; `-m` and the like are other
/// names of the same flag in its spec.
const MODEL: &str = "--model";
/// Codex also takes its model as a config override, `-c model=…`.
const CONFIG: &str = "--config";
/// Claude's model aliases, each for the newest model of its family.
pub const CLAUDE_ALIASES: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];

/// Launch options `words` of `h` with their model option following the
/// conversation: `Some(model)` sets each recorded model option to it, in the
/// form it was written (`--model X`, `--model=X`, `-m X`, `-mX`, and Codex's
/// `-c model=X`); `None` removes them, so the agent's own default applies.
/// Options with no model option stay as they are: a bare launch already
/// follows the agent's settings, which its own `/model` changes.
pub fn with_model(h: Harness, words: &[String], model: Option<&str>) -> Vec<String> {
    let args = Arguments::new(spec(h), words);
    let configs = args
        .matching(CONFIG)
        .filter(|_| h == Harness::Codex)
        .filter(|flag| config_value(words, flag).is_some());
    let mut found: Vec<_> = args.matching(MODEL).chain(configs).collect();
    found.sort_by_key(|flag| flag.at);
    let mut out = words.to_vec();
    // Back to front, so a change cannot move a later option.
    for flag in found.into_iter().rev() {
        let with = match model {
            None => Vec::new(),
            Some(model) if flag.flag.names.contains(&CONFIG) => {
                written(words, flag, |value| config_model(value, model))
            }
            Some(model) => written(words, flag, |value| followed(value, model)),
        };
        out.splice(flag.at..flag.end, with);
    }
    out
}

/// `flag` as it was written, with `value` turning its value into the new one.
fn written(words: &[String], flag: &ParsedFlag<'_>, value: impl Fn(&str) -> String) -> Vec<String> {
    let word = &words[flag.at];
    match flag.inline {
        Some(old) => vec![format!("{}{}", &word[..word.len() - old.len()], value(old))],
        None => {
            let old = words[flag.at + 1..flag.end]
                .first()
                .map_or("", String::as_str);
            vec![word.clone(), value(old)]
        }
    }
}

/// The value of a Codex `--config` that sets the model: what follows `model=`.
fn config_value<'a>(words: &'a [String], flag: &ParsedFlag<'a>) -> Option<&'a str> {
    let value = flag
        .inline
        .or_else(|| words[flag.at + 1..flag.end].first().map(String::as_str))?;
    let (key, model) = value.split_once('=')?;
    (key.trim() == "model").then_some(model)
}

/// A `model=…` config value set to `model`, as a TOML string.
fn config_model(value: &str, model: &str) -> String {
    let (key, old) = value.split_once('=').unwrap_or((value, ""));
    if old.trim().trim_matches('"') == model {
        return value.to_string();
    }
    format!("{key}={}", toml::Value::String(model.to_string()))
}

/// The model option value `old` once it follows `model`. It stays as written
/// when it already names `model`: the same id, or Claude's alias of its
/// family (`opus` for `claude-opus-…`), with or without a `[1m]`-style
/// suffix; a suffix only `model` has is added. Otherwise it is `model`.
fn followed(old: &str, model: &str) -> String {
    let ((base, suffix), (new, new_suffix)) = (split_suffix(old), split_suffix(model));
    let same = base == new
        || (CLAUDE_ALIASES.contains(&base) && new.starts_with(&format!("claude-{base}-")));
    match (same, suffix.is_empty() && !new_suffix.is_empty()) {
        (false, _) => model.to_string(),
        (true, true) => format!("{base}{new_suffix}"),
        (true, false) => old.to_string(),
    }
}

/// A model id and its `[1m]`-style suffix.
fn split_suffix(value: &str) -> (&str, &str) {
    value.find('[').map_or((value, ""), |at| value.split_at(at))
}

/// A pre-provenance launch or save may contain synthesized trust or the
/// contents of a settings file. Preserve other options and keep raw settings
/// private. A legacy inline trust list cannot distinguish a cswap grant from
/// a user's explicit grant, so recompute it on the next launch.
pub fn legacy(h: Harness, words: &[String]) -> Result<Vec<String>> {
    carried(&Arguments::new(spec(h), words), Some(h))
}

fn carried(args: &Arguments<'_>, legacy: Option<Harness>) -> Result<Vec<String>> {
    let mut options = Vec::new();
    for flag in args.carried() {
        let value = flag.inline.or_else(|| {
            args.words[flag.at + 1..flag.end]
                .first()
                .map(String::as_str)
        });
        if flag.flag.names.contains(&"--settings") {
            let Some(value) = value else { continue };
            let path = settings_source(value, legacy)?;
            options.extend(["--settings".to_string(), path]);
        } else if !(legacy == Some(Harness::Codex)
            && flag.flag.names.contains(&"--config")
            && value.is_some_and(crate::harness::codex::launch::is_legacy_trust))
        {
            options.extend(args.words[flag.at..flag.end].iter().cloned());
        }
    }
    Ok(options)
}

fn settings_source(value: &str, legacy: Option<Harness>) -> Result<String> {
    if is_inline_settings(value) {
        if legacy == Some(Harness::Agy) {
            if let Ok(Value::Object(mut settings)) = serde_json::from_str(value) {
                settings.remove("trustedWorkspaces");
                return cache_settings("sources", &serde_json::to_vec(&settings)?);
            }
        }
        return cache_settings("sources", value.as_bytes());
    }
    if legacy.is_some() && Path::new(value).starts_with(settings_cache_dir("merged")?) {
        anyhow::bail!("the launch used merged session settings, but its original settings path could not be read");
    }
    // New launch paths are made absolute in the original working directory.
    // For older launches, the recorded working directory is the only anchor.
    if legacy.is_some() || value.is_empty() || Path::new(value).is_absolute() {
        return Ok(value.to_string());
    }
    std::path::absolute(value)?
        .into_os_string()
        .into_string()
        .ok()
        .context("the session settings path is not UTF-8")
}
