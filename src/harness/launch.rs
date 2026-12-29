//! Launch settings and the argument scan shared with herdr's launch recorder.

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use serde_json::{Map, Value};

use super::Harness;
use crate::store::{Account, HarnessSettings};

mod native_defaults;
mod replay;
pub use native_defaults::{agent_defaults, NativeDefaults, NativeValue};
pub use replay::{
    is_replay, legacy as legacy_options, recorded_options, restore_defaults, with_model,
    CLAUDE_ALIASES,
};

pub const DEFAULT_LABEL: &str = "Agent default";
pub const REPLAY_ENV: &str = "CSWAP_LAUNCH_REPLAY";
const REPLAY: &str = "--cswap-replay";
const REPLAY_SANDBOX: &str = "--cswap-replay=";

pub struct Choice {
    pub id: &'static str,
    pub label: &'static str,
    /// What the agent itself calls this, as its status line or mode switcher
    /// shows it. Where that text can't be confirmed, the flag value it takes.
    pub native: &'static str,
    pub detail: &'static str,
    pub safety: Safety,
    pub ai: bool,
    pub needs_sandbox: Option<&'static str>,
    args: &'static [&'static str],
    pub bundled_sandbox: Option<&'static str>,
    blocked_by: Option<&'static str>,
}

/// How much a choice lets the agent do before anyone checks it, from least
/// to most. The picker gives each its own colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Safety {
    /// It can only read.
    ReadOnly,
    /// It asks you before edits and commands, or runs only what your rules allow.
    Asks,
    /// It writes on its own, inside limits, and asks or stops at the rest.
    Writes,
    /// A model approves its requests.
    AiReview,
    /// Nothing checks it.
    Unchecked,
}

impl Choice {
    pub(super) const fn new(
        id: &'static str,
        label: &'static str,
        safety: Safety,
        detail: &'static str,
        args: &'static [&'static str],
    ) -> Self {
        Self {
            id,
            label,
            native: label,
            detail,
            safety,
            ai: false,
            needs_sandbox: None,
            args,
            bundled_sandbox: None,
            blocked_by: None,
        }
    }

    pub(super) const fn called(mut self, native: &'static str) -> Self {
        self.native = native;
        self
    }

    /// The flags cswap adds for this choice, as typed on a command line.
    pub fn flags(&self) -> String {
        self.args.join(" ")
    }

    pub(super) const fn ai(mut self) -> Self {
        self.ai = true;
        self
    }

    pub(super) const fn needs_sandbox(mut self, sandbox: &'static str) -> Self {
        self.needs_sandbox = Some(sandbox);
        self
    }

    pub(super) const fn bundles_sandbox(mut self, sandbox: &'static str) -> Self {
        self.bundled_sandbox = Some(sandbox);
        self
    }

    pub(super) const fn unless(mut self, flag: &'static str) -> Self {
        self.blocked_by = Some(flag);
        self
    }
}

#[derive(Clone, Copy)]
enum Arity {
    Switch,
    Value,
    Optional,
    Many,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Setting {
    Neither,
    Mode,
    Sandbox,
    Both,
}

pub(super) struct Flag {
    names: &'static [&'static str],
    arity: Arity,
    setting: Setting,
    carry: bool,
}

impl Flag {
    const fn new(names: &'static [&'static str], arity: Arity) -> Self {
        Self {
            names,
            arity,
            setting: Setting::Neither,
            carry: false,
        }
    }

    pub(super) const fn switch(names: &'static [&'static str]) -> Self {
        Self::new(names, Arity::Switch)
    }

    pub(super) const fn value(names: &'static [&'static str]) -> Self {
        Self::new(names, Arity::Value)
    }

    pub(super) const fn optional(names: &'static [&'static str]) -> Self {
        Self::new(names, Arity::Optional)
    }

    pub(super) const fn many(names: &'static [&'static str]) -> Self {
        Self::new(names, Arity::Many)
    }

    pub(super) const fn mode(mut self) -> Self {
        self.setting = Setting::Mode;
        self.carry()
    }

    pub(super) const fn sandbox(mut self) -> Self {
        self.setting = Setting::Sandbox;
        self.carry()
    }

    pub(super) const fn both(mut self) -> Self {
        self.setting = Setting::Both;
        self.carry()
    }

    pub(super) const fn carry(mut self) -> Self {
        self.carry = true;
        self
    }

    fn matches<'a>(&self, word: &'a str) -> Option<Option<&'a str>> {
        self.names.iter().find_map(|name| {
            let suffix = word.strip_prefix(name)?;
            if suffix.is_empty() {
                Some(None)
            } else if let Some(value) = suffix.strip_prefix('=') {
                Some(Some(value))
            } else if name.len() == 2 && !matches!(self.arity, Arity::Switch) {
                Some(Some(suffix))
            } else {
                None
            }
        })
    }
}

/// Which launch settings a subcommand understands. Ordinary interactive
/// and headless prompts use all the settings the harness offers.
#[derive(Clone, Copy)]
pub(super) enum Session {
    Full,
    /// Codex exec has the sandbox and combined permission flags, but no -a.
    Exec,
}

struct ParsedFlag<'a> {
    flag: &'static Flag,
    inline: Option<&'a str>,
    at: usize,
    end: usize,
}

pub(super) struct Arguments<'a> {
    words: &'a [String],
    flags: Vec<ParsedFlag<'a>>,
    /// The first actual operand, once options and their values are skipped.
    operand: Option<usize>,
}

impl<'a> Arguments<'a> {
    fn new(spec: &'static Spec, words: &'a [String]) -> Self {
        let mut args = Self {
            words,
            flags: Vec::new(),
            operand: None,
        };
        let mut at = 0;
        while let Some(word) = words.get(at) {
            if word == "--" {
                break;
            }
            if let Some((flag, inline)) =
                spec.flags.iter().find_map(|f| Some((f, f.matches(word)?)))
            {
                let start = at;
                at += 1;
                if inline.is_none() {
                    match flag.arity {
                        Arity::Switch => {}
                        Arity::Value => {
                            if words.get(at).is_some_and(|word| word != "--") {
                                at += 1;
                            }
                        }
                        Arity::Optional | Arity::Many => {
                            while words.get(at).is_some_and(|word| !word.starts_with('-')) {
                                at += 1;
                                if matches!(flag.arity, Arity::Optional) {
                                    break;
                                }
                            }
                        }
                    }
                }
                args.flags.push(ParsedFlag {
                    flag,
                    inline,
                    at: start,
                    end: at,
                });
            } else {
                if !word.starts_with('-') || word == "-" {
                    args.operand.get_or_insert(at);
                }
                at += 1;
            }
        }
        args
    }

    fn matching<'b>(&'b self, name: &'b str) -> impl Iterator<Item = &'b ParsedFlag<'a>> + 'b {
        self.flags
            .iter()
            .filter(move |parsed| parsed.flag.names.contains(&name))
    }

    fn carried(&self) -> impl Iterator<Item = &'_ ParsedFlag<'a>> {
        self.flags.iter().filter(|p| {
            p.flag.carry
                && (matches!(p.flag.arity, Arity::Switch) || p.inline.is_some() || p.end > p.at + 1)
        })
    }

    pub(super) fn has(&self, name: &str) -> bool {
        self.matching(name).next().is_some()
    }

    pub(super) fn values<'b>(&'b self, name: &'b str) -> impl Iterator<Item = &'a str> + 'b {
        self.matching(name).flat_map(|parsed| {
            parsed.inline.into_iter().chain(
                self.words[parsed.at + 1..parsed.end]
                    .iter()
                    .map(String::as_str),
            )
        })
    }

    pub(super) fn apply_settings(
        &self,
        words: &mut [String],
        extra: &mut Vec<String>,
        settings: &Map<String, Value>,
    ) -> Result<()> {
        let path = cache_settings("merged", &serde_json::to_vec(settings)?)?;
        let Some(flag) = self.matching("--settings").last() else {
            extra.extend(["--settings".into(), path]);
            return Ok(());
        };
        if flag.inline.is_some() {
            let original = self.words[flag.at]
                .split_once('=')
                .expect("inline settings")
                .0;
            words[flag.at] = format!("{original}={path}");
        } else {
            let value = words
                .get_mut(flag.at + 1)
                .filter(|_| flag.at + 1 < flag.end)
                .context("--settings needs a value")?;
            *value = path;
        }
        Ok(())
    }

    fn has_setting(&self, setting: Setting) -> bool {
        self.flags
            .iter()
            .any(|p| p.flag.setting == setting || p.flag.setting == Setting::Both)
    }
}

fn is_inline_settings(value: &str) -> bool {
    value.trim_start().starts_with('{')
}

fn settings_cache_dir(kind: &str) -> Result<PathBuf> {
    Ok(settings_cache_root()?.join(kind))
}

fn settings_cache_root() -> std::io::Result<PathBuf> {
    std::path::absolute(crate::paths::cache_dir().join("launch-settings"))
}

/// Give the agent a private file path. A saved terminal may still refer to
/// the file after cswap has handed off the process.
fn cache_settings(kind: &str, contents: &[u8]) -> Result<String> {
    let dir = settings_cache_dir(kind)?;
    crate::fsx::private_dir(&dir)?;
    let mut file = tempfile::Builder::new()
        .prefix("session-")
        .suffix(".json")
        .tempfile_in(dir)?;
    crate::platform::make_private(file.path(), false)?;
    file.write_all(contents)?;
    let (_, path) = file.keep()?;
    let _ = prune_settings_cache();
    path.into_os_string()
        .into_string()
        .map_err(|_| anyhow::anyhow!("the session settings cache path is not UTF-8"))
}

const SETTINGS_CACHE_MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

fn prune_settings_cache() -> Result<()> {
    let root = settings_cache_root()?;
    if !fs::symlink_metadata(&root)?.is_dir() {
        return Ok(());
    }
    let mut saved = HashSet::new();
    for previous in [false, true] {
        let path = crate::herdr_saved::file(previous);
        // Read the save as written. Restoring old options can write cache files.
        let snapshot = crate::fsx::read_json::<crate::herdr_saved::Snapshot>(&path)?;
        for entry in snapshot.into_iter().flat_map(|snapshot| snapshot.terminals) {
            for option in entry.options {
                let path = PathBuf::from(
                    option
                        .strip_prefix("--settings=")
                        .or_else(|| option.strip_prefix("-settings="))
                        .unwrap_or(&option),
                );
                if path.is_absolute() {
                    saved.insert(path);
                } else if let Some(cwd) = &entry.cwd {
                    saved.insert(Path::new(cwd).join(path));
                }
            }
        }
    }

    let cutoff = SystemTime::now() - SETTINGS_CACHE_MAX_AGE;
    for kind in ["merged", "sources"] {
        let dir = root.join(kind);
        if !fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir()) {
            continue;
        }
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !saved.contains(&path)
                    && entry.metadata().is_ok_and(|meta| {
                        meta.is_file() && meta.modified().is_ok_and(|mtime| mtime < cutoff)
                    })
                {
                    let _ = fs::remove_file(path);
                }
            }
        }
    }
    Ok(())
}

pub(super) fn canonical_dir(dir: &Path) -> Result<PathBuf> {
    let path = dir
        .canonicalize()
        .with_context(|| format!("cannot resolve {}", dir.display()))?;
    anyhow::ensure!(path.is_dir(), "{} is not a directory", dir.display());
    #[cfg(windows)]
    {
        if let Some(path) = path.to_str() {
            if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
                return Ok(PathBuf::from(format!(r"\\{unc}")));
            }
            if let Some(local) = path.strip_prefix(r"\\?\") {
                return Ok(PathBuf::from(local));
            }
        }
    }
    Ok(path)
}

/// The user's session settings, inline or named as a JSON file.
pub(super) fn session_settings(args: &Arguments<'_>) -> Result<Option<Map<String, Value>>> {
    args.values("--settings")
        .last()
        .map(|value| {
            if is_inline_settings(value) {
                serde_json::from_str(value).context("invalid JSON in --settings")
            } else {
                let contents = std::fs::read_to_string(value)
                    .with_context(|| format!("cannot read --settings file {value}"))?;
                serde_json::from_str(contents.trim_start_matches('\u{feff}'))
                    .with_context(|| format!("invalid JSON in --settings file {value}"))
            }
        })
        .transpose()
}

type Trust =
    fn(&Arguments<'_>, &Account, &mut Command, &mut Vec<String>, &mut [String]) -> Result<()>;
type Override = fn(&Arguments<'_>) -> bool;
type Overlay = fn(&Arguments<'_>, &mut Vec<String>, &mut [String]) -> Result<()>;

pub(super) struct Spec {
    pub flags: &'static [Flag],
    pub commands: &'static [&'static str],
    pub session_commands: &'static [(&'static str, Session)],
    pub modes: &'static [Choice],
    pub sandboxes: &'static [Choice],
    pub trust: Option<Trust>,
    pub trust_help: Option<&'static str>,
    pub mode_override: Option<Override>,
    pub sandbox_override: Option<Override>,
    pub overlay: Option<Overlay>,
}

impl Spec {
    pub(super) const EMPTY: Self = Self {
        flags: &[],
        commands: &[],
        session_commands: &[],
        modes: &[],
        sandboxes: &[],
        trust: None,
        trust_help: None,
        mode_override: None,
        sandbox_override: None,
        overlay: None,
    };

    fn session(&self, args: &Arguments<'_>, h: Harness) -> Option<(Session, usize)> {
        let at = args.operand;
        let command = at.map_or("", |at| args.words[at].as_str());
        if args.has("--help") || args.has("--version") {
            return None;
        }
        if let Some((_, session)) = self
            .session_commands
            .iter()
            .find(|(name, _)| *name == command)
        {
            return Some((*session, at? + 1));
        }
        if self.commands.contains(&command)
            || h.spec().own_args.contains(&command)
            || h.spec().login_args.contains(&command)
            || h.spec().remote_login_args.first() == Some(&command)
        {
            return None;
        }
        Some((Session::Full, 0))
    }
}

fn spec(h: Harness) -> &'static Spec {
    match h {
        Harness::Claude => &super::claude::launch::SPEC,
        Harness::Codex => &super::codex::launch::SPEC,
        Harness::Agy => &super::agy::launch::SPEC,
        Harness::Grok => &super::grok::launch::SPEC,
    }
}

pub fn modes(h: Harness) -> &'static [Choice] {
    spec(h).modes
}

pub fn sandboxes(h: Harness) -> &'static [Choice] {
    spec(h).sandboxes
}

pub fn trust_help(h: Harness) -> Option<&'static str> {
    spec(h).trust_help
}

/// Which config directory a running Antigravity instance was started with.
#[cfg(target_os = "linux")]
pub fn agy_config_dir(words: &[String]) -> Option<&str> {
    Arguments::new(spec(Harness::Agy), words)
        .values("--gemini_dir")
        .next()
}

#[cfg(target_os = "linux")]
pub(crate) fn unambiguous_agy_config_dir(words: &[String]) -> Result<Option<&str>> {
    let args = Arguments::new(spec(Harness::Agy), words);
    let name = "--gemini_dir";
    let first = args.values(name).next();
    if args
        .matching(name)
        .any(|flag| flag.inline.is_none() && flag.end == flag.at + 1)
        || args
            .values(name)
            .any(|dir| dir.is_empty() || Some(dir) != first)
    {
        anyhow::bail!("ambiguous Antigravity config directory");
    }
    Ok(first)
}

fn selected<'a>(options: &'a [Choice], value: Option<&str>) -> Option<&'a Choice> {
    options.iter().find(|choice| Some(choice.id) == value)
}

struct Defaults<'a> {
    mode: Option<&'a Choice>,
    sandbox: Option<&'a Choice>,
}

impl Defaults<'_> {
    fn arguments(&self) -> Vec<String> {
        self.mode
            .into_iter()
            .chain(self.sandbox)
            .flat_map(|choice| choice.args.iter().map(|arg| arg.to_string()))
            .collect()
    }
}

fn defaults<'a>(
    spec: &'a Spec,
    args: &Arguments<'_>,
    hs: &HarnessSettings,
    session: Session,
) -> Defaults<'a> {
    let mode = selected(spec.modes, hs.start_mode.as_deref());
    let sandbox = selected(spec.sandboxes, hs.sandbox.as_deref());
    let mode_set = mode.is_some()
        && (args.has_setting(Setting::Mode) || spec.mode_override.is_some_and(|f| f(args)));
    let sandbox_set = (sandbox.is_some() || mode.is_some_and(|m| m.bundled_sandbox.is_some()))
        && (args.has_setting(Setting::Sandbox) || spec.sandbox_override.is_some_and(|f| f(args)));
    let mode = mode.filter(|m| {
        !mode_set
            && (m.bundled_sandbox.is_none() || !sandbox_set)
            && (matches!(session, Session::Full) || m.bundled_sandbox.is_some())
            && !m.blocked_by.is_some_and(|flag| args.has(flag))
    });
    // Codex exec has no approval flag. A mode that sets approval and a
    // sandbox together, such as Full access, gives exec only its sandbox.
    if let Some(m) = mode.filter(|m| matches!(session, Session::Exec) && sets_mode_flag(spec, m)) {
        return Defaults {
            mode: None,
            sandbox: selected(spec.sandboxes, m.bundled_sandbox),
        };
    }
    let sandbox =
        sandbox.filter(|_| !sandbox_set && !mode.is_some_and(|m| m.bundled_sandbox.is_some()));
    Defaults { mode, sandbox }
}

/// Does the choice pass a flag that only sets the approval mode, such as
/// Codex's --ask-for-approval?
fn sets_mode_flag(spec: &Spec, choice: &Choice) -> bool {
    spec.flags
        .iter()
        .filter(|flag| flag.setting == Setting::Mode)
        .any(|flag| choice.args.iter().any(|arg| flag.names.contains(arg)))
}

/// Add defaults at the agent's session entry point. The same path is used
/// by direct launches, shell wrappers, shims, and herdr's recorded launches.
pub fn apply(
    cmd: &mut Command,
    acc: &Account,
    hs: &HarnessSettings,
    words: &[String],
) -> Result<()> {
    cmd.env_remove(REPLAY_ENV);
    let spec = spec(acc.harness);
    let args = Arguments::new(spec, words);
    if let Some((session, at)) = spec.session(&args, acc.harness) {
        let defaults = defaults(spec, &args, hs, session);
        replay::record(cmd, &args, &defaults, spec.overlay.is_some())?;
        let mut extra = defaults.arguments();
        let mut words = words.to_vec();
        if let Some(overlay) = spec.overlay {
            overlay(&args, &mut extra, &mut words)?;
        }
        if let Some(trust) = spec.trust.filter(|_| hs.trust_folder) {
            trust(&args, acc, cmd, &mut extra, &mut words)?;
        }
        cmd.args(&words[..at]).args(extra).args(&words[at..]);
    } else {
        cmd.args(words);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::AccountMeta;
    use crate::testutil::Sandbox;

    fn words(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    fn command(h: Harness, hs: &HarnessSettings, original: &[String]) -> Command {
        let mut cmd = Command::new(h.id());
        let acc = Account {
            harness: h,
            meta: AccountMeta::default(),
        };
        apply(&mut cmd, &acc, hs, original).unwrap();
        cmd
    }

    fn argv(cmd: &Command) -> Vec<String> {
        cmd.get_args()
            .map(|a| a.to_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn the_model_option_is_replaced_in_the_form_it_was_written() {
        let to = |h, parts: &[&str], model| with_model(h, &words(parts), Some(model));
        let set = |h, parts: &[&str]| to(h, parts, "new");
        let claude = Harness::Claude;
        let codex = Harness::Codex;
        let replay = "--cswap-replay";
        assert_eq!(
            set(claude, &[replay, "--model", "old", "--effort", "high"]),
            [replay, "--model", "new", "--effort", "high"]
        );
        assert_eq!(
            set(claude, &[replay, "--model=old"]),
            [replay, "--model=new"]
        );
        assert_eq!(set(claude, &["--model="]), ["--model=new"]);
        assert_eq!(set(codex, &["-m", "old"]), ["-m", "new"]);
        assert_eq!(set(codex, &["-mold"]), ["-mnew"]);
        assert_eq!(set(codex, &["-m=old"]), ["-m=new"]);
        assert_eq!(set(Harness::Grok, &["--model", "old"]), ["--model", "new"]);
        // Every model option, however many.
        assert_eq!(
            set(claude, &["--model", "a", "--model=b"]),
            ["--model", "new", "--model=new"]
        );
        // A model option with no value gets one; a value after `--` is not one.
        assert_eq!(set(claude, &["--model"]), ["--model", "new"]);
        assert_eq!(
            set(claude, &["--model", "--", "--model", "x"]),
            ["--model", "new", "--", "--model", "x"]
        );
    }

    #[test]
    fn a_launch_without_a_model_option_keeps_following_the_settings() {
        let set = |h, parts: &[&str]| with_model(h, &words(parts), Some("new"));
        let claude = Harness::Claude;
        for parts in [
            &["--cswap-replay"][..],
            &["--", "--model", "x"],
            // Claude has no `-m`, and `--fallback-model` is another option.
            &["-m", "old"],
            &["--fallback-model", "old"],
        ] {
            assert_eq!(set(claude, parts), parts, "{parts:?}");
        }
        // A Codex config override of something else is not a model option.
        let other = ["-c", "model_reasoning_effort=high"];
        assert_eq!(set(Harness::Codex, &other), other);
    }

    #[test]
    fn claude_keeps_an_alias_or_suffix_that_names_the_same_model() {
        let to = |parts: &[&str], model| with_model(Harness::Claude, &words(parts), Some(model));
        assert_eq!(
            to(&["--model", "opus[1m]"], "claude-opus-5-5"),
            ["--model", "opus[1m]"]
        );
        assert_eq!(
            to(&["--model", "opus"], "claude-opus-5-5"),
            ["--model", "opus"]
        );
        assert_eq!(
            to(&["--model", "claude-opus-5-5[1m]"], "claude-opus-5-5"),
            ["--model", "claude-opus-5-5[1m]"]
        );
        // A switch said 1M: the alias gets it.
        assert_eq!(
            to(&["--model", "opus"], "claude-opus-5-5[1m]"),
            ["--model", "opus[1m]"]
        );
        // Another family is another model; `[1m]` only when the switch said so.
        assert_eq!(
            to(&["--model", "opus[1m]"], "claude-fable-5-2"),
            ["--model", "claude-fable-5-2"]
        );
        assert_eq!(
            to(&["--model", "opus[1m]"], "claude-fable-5-2[1m]"),
            ["--model", "claude-fable-5-2[1m]"]
        );
        // Each family has its own alias.
        assert_eq!(
            to(&["--model", "fable"], "claude-fable-5-2"),
            ["--model", "fable"]
        );
    }

    #[test]
    fn codex_config_overrides_of_the_model_follow_too() {
        let set = |parts: &[&str]| with_model(Harness::Codex, &words(parts), Some("gpt-b"));
        assert_eq!(set(&["-c", "model=\"gpt-a\""]), ["-c", "model=\"gpt-b\""]);
        assert_eq!(
            set(&["--config", "model=gpt-a"]),
            ["--config", "model=\"gpt-b\""]
        );
        assert_eq!(set(&["--config=model=gpt-a"]), ["--config=model=\"gpt-b\""]);
        assert_eq!(set(&["-cmodel=gpt-a"]), ["-cmodel=\"gpt-b\""]);
        assert_eq!(
            set(&["-m", "gpt-a", "-c", "model=gpt-a", "-c", "x=1"]),
            ["-m", "gpt-b", "-c", "model=\"gpt-b\"", "-c", "x=1"]
        );
        // The same model stays as written.
        assert_eq!(set(&["-c", "model=gpt-b"]), ["-c", "model=gpt-b"]);
    }

    #[test]
    fn the_default_takes_the_model_options_away() {
        let clear = |h, parts: &[&str]| with_model(h, &words(parts), None);
        assert_eq!(
            clear(
                Harness::Claude,
                &["--cswap-replay", "--model", "x", "--effort", "high"]
            ),
            ["--cswap-replay", "--effort", "high"]
        );
        assert_eq!(
            clear(Harness::Claude, &["--model=x", "--model"]),
            Vec::<String>::new()
        );
        assert_eq!(
            clear(Harness::Codex, &["-m", "a", "-c", "model=a", "-c", "x=1"]),
            ["-c", "x=1"]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn agy_config_dir_uses_an_option_and_skips_other_values() {
        assert_eq!(
            agy_config_dir(&words(&[
                "--log-file",
                "--gemini_dir=/log",
                "--gemini_dir=/account"
            ])),
            Some("/account")
        );
        assert_eq!(
            agy_config_dir(&words(&["--print", "--gemini_dir=/prompt"])),
            None
        );
    }

    fn replay(cmd: &Command) -> Vec<String> {
        let raw = cmd
            .get_envs()
            .find(|(k, _)| *k == REPLAY_ENV)
            .unwrap()
            .1
            .unwrap();
        recorded_options(raw.to_str().unwrap(), std::process::id()).unwrap()
    }

    fn applied(h: Harness, hs: &HarnessSettings, original: &[&str]) -> Vec<String> {
        argv(&command(h, hs, &words(original)))
    }

    #[test]
    fn new_settings_prune_old_cache_files_except_both_herdr_saves() {
        let _sb = Sandbox::new();
        let merged = settings_cache_dir("merged").unwrap();
        let sources = settings_cache_dir("sources").unwrap();
        let age_file = |path: &Path| {
            fs::File::create(path)
                .unwrap()
                .set_modified(SystemTime::now() - SETTINGS_CACHE_MAX_AGE - Duration::from_secs(60))
                .unwrap();
        };
        fs::create_dir_all(&merged).unwrap();
        fs::create_dir_all(&sources).unwrap();
        let current = sources.join("current.json");
        let previous = sources.join("previous.json");
        let expired = [merged.join("old.json"), sources.join("old.json")];
        for path in expired.iter().chain([&current, &previous]) {
            age_file(path);
        }
        let fresh = merged.join("fresh.json");
        fs::write(&fresh, "{}").unwrap();

        let save = |previous, options: Vec<String>| {
            crate::fsx::write_json(
                &crate::herdr_saved::file(previous),
                &serde_json::json!({
                    "saved_at": 0,
                    "terminals": [{
                        "terminal": "t1", "agent": "agy", "account": "agy-0",
                        "account_name": "root", "conversation": "fresh", "resume": [],
                        "options": options, "cwd": sources,
                        "keep": false, "outlive": false, "notify": false,
                    }]
                }),
            )
            .unwrap();
        };
        save(false, words(&["--settings", current.to_str().unwrap()]));
        save(true, words(&["--settings=previous.json"]));

        let created = cache_settings("sources", b"{}").unwrap();
        assert!(Path::new(&created).is_file());
        assert!(expired.iter().all(|path| !path.exists()));
        assert!(current.is_file() && previous.is_file() && fresh.is_file());

        // If a save cannot be read, a launch still works and keeps files that
        // might be needed for restore.
        age_file(&expired[0]);
        fs::write(crate::herdr_saved::file(true), "broken").unwrap();
        assert!(Path::new(&cache_settings("merged", b"{}").unwrap()).is_file());
        assert!(expired[0].is_file());
    }

    #[test]
    fn modes_apply_to_prompts_and_leave_agent_commands_alone() {
        for (h, mode, flag, subcommand) in [
            (Harness::Claude, "plan", "--permission-mode", "mcp"),
            (Harness::Codex, "never", "--ask-for-approval", "login"),
            (Harness::Agy, "plan", "--mode", "models"),
            (Harness::Grok, "plan", "--permission-mode", "models"),
        ] {
            let hs = HarnessSettings {
                start_mode: Some(mode.into()),
                ..Default::default()
            };
            assert_eq!(
                applied(h, &hs, &["fix the test"]),
                [flag, mode, "fix the test"]
            );
            assert_eq!(
                applied(h, &hs, &["--model", "test", subcommand]),
                ["--model", "test", subcommand]
            );
            assert_eq!(
                applied(h, &hs, &["--", subcommand]),
                [flag, mode, "--", subcommand]
            );
            assert_eq!(applied(h, &hs, &["--help"]), ["--help"]);
        }
    }

    #[test]
    fn explicit_modes_and_sandboxes_win_including_combined_flags() {
        let codex = HarnessSettings {
            start_mode: Some("never".into()),
            sandbox: Some("read-only".into()),
            ..Default::default()
        };
        for args in [
            &["-aon-request", "-s=workspace-write", "prompt"][..],
            &["--approve-for-me", "prompt"],
            &["--dangerously-bypass-approvals-and-sandbox", "prompt"],
            &[
                "-c",
                "approval_policy=on-request",
                "-c=sandbox_mode=workspace-write",
                "prompt",
            ],
        ] {
            assert_eq!(applied(Harness::Codex, &codex, args), args);
        }
        let agy = HarnessSettings {
            start_mode: Some("plan".into()),
            sandbox: Some("on".into()),
            ..Default::default()
        };
        let args = ["-mode=auto", "--sandbox=false", "-i", "start here"];
        assert_eq!(applied(Harness::Agy, &agy, &args), args);
        let grok = HarnessSettings {
            start_mode: Some("plan".into()),
            sandbox: Some("strict".into()),
            ..Default::default()
        };
        let args = [
            "--always-approve",
            "--sandbox=off",
            "--",
            "--permission-mode",
        ];
        assert_eq!(applied(Harness::Grok, &grok, &args), args);
    }

    #[test]
    fn codex_exec_gets_sandbox_but_an_interactive_resume_also_gets_approval() {
        let settings = HarnessSettings {
            start_mode: Some("never".into()),
            sandbox: Some("workspace-write".into()),
            ..Default::default()
        };
        assert_eq!(
            applied(Harness::Codex, &settings, &["exec", "fix this"]),
            ["exec", "--sandbox", "workspace-write", "fix this"]
        );
        assert_eq!(
            applied(Harness::Codex, &settings, &["--no-daemon", "resume", "abc"]),
            [
                "--no-daemon",
                "resume",
                "--ask-for-approval",
                "never",
                "--sandbox",
                "workspace-write",
                "abc"
            ]
        );
    }

    #[test]
    fn codex_exec_takes_only_the_sandbox_of_a_mode_that_sets_approval_too() {
        let mode = |id: &str| HarnessSettings {
            start_mode: Some(id.into()),
            ..Default::default()
        };
        for (id, sandbox) in [
            ("full-access", "danger-full-access"),
            ("preset-read-only", "read-only"),
            ("preset-agent", "workspace-write"),
        ] {
            assert_eq!(
                applied(Harness::Codex, &mode(id), &["exec", "fix this"]),
                ["exec", "--sandbox", sandbox, "fix this"],
                "{id}"
            );
        }
        assert_eq!(
            applied(
                Harness::Codex,
                &mode("approve-for-me"),
                &["exec", "fix this"]
            ),
            ["exec", "--approve-for-me", "fix this"]
        );
        assert_eq!(
            applied(Harness::Codex, &mode("bypass"), &["exec", "fix this"]),
            [
                "exec",
                "--dangerously-bypass-approvals-and-sandbox",
                "fix this"
            ]
        );
        assert_eq!(
            applied(
                Harness::Codex,
                &mode("full-access"),
                &["exec", "-s", "read-only", "go"]
            ),
            ["exec", "-s", "read-only", "go"]
        );
        assert_eq!(
            applied(Harness::Codex, &mode("full-access"), &["resume", "abc"]),
            [
                "resume",
                "--ask-for-approval",
                "never",
                "--sandbox",
                "danger-full-access",
                "abc"
            ]
        );
    }

    #[test]
    fn claude_merges_sandbox_into_an_existing_settings_argument() {
        let _sandbox = Sandbox::new();
        let hs = HarnessSettings {
            start_mode: Some("manual".into()),
            sandbox: Some("on".into()),
            ..Default::default()
        };
        let explicit = r#"--settings={"permissions":{"defaultMode":"plan"},"sandbox":{"autoAllowBashIfSandboxed":false}}"#;
        let args = applied(Harness::Claude, &hs, &[explicit, "hello"]);
        assert_eq!(args.len(), 2);
        let path = args[0].strip_prefix("--settings=").unwrap();
        let settings: Value = crate::fsx::read_json(Path::new(path)).unwrap().unwrap();
        assert_eq!(settings["permissions"]["defaultMode"], "plan");
        assert_eq!(settings["sandbox"]["enabled"], true);
        assert_eq!(settings["sandbox"]["autoAllowBashIfSandboxed"], false);
        let explicit =
            r#"--settings={"permissions":{"defaultMode":"plan"},"sandbox":{"enabled":false}}"#;
        assert_eq!(applied(Harness::Claude, &hs, &[explicit]), [explicit]);
    }

    #[test]
    fn claude_keeps_file_contents_out_of_argv_and_rebuilds_the_overlay_on_replay() {
        let sandbox = Sandbox::new();
        let source = sandbox.root().join("user settings.json");
        let body = r#"{"env":{"GATEWAY_TOKEN":"secret-in-source"},"sandbox":{"autoAllowBashIfSandboxed":false}}"#;
        crate::fsx::write_private(&source, body.as_bytes()).unwrap();
        let original = words(&["--settings", source.to_str().unwrap(), "hello"]);
        let hs = HarnessSettings {
            start_mode: Some("manual".into()),
            sandbox: Some("on".into()),
            ..Default::default()
        };
        let first = command(Harness::Claude, &hs, &original);
        let mut replay_args = replay(&first);
        assert_eq!(
            replay_args,
            [
                "--cswap-replay=on",
                "--permission-mode",
                "manual",
                "--settings",
                source.to_str().unwrap()
            ]
        );
        let raw = first
            .get_envs()
            .find(|(k, _)| *k == REPLAY_ENV)
            .unwrap()
            .1
            .unwrap();
        assert!(!raw.to_str().unwrap().contains("secret-in-source"));
        let verify = |cmd: &Command| {
            let args = argv(cmd);
            assert_eq!(args[..3], ["--permission-mode", "manual", "--settings"]);
            assert!(!args.join(" ").contains("secret-in-source"));
            let path = Path::new(&args[3]);
            assert!(path.starts_with(crate::paths::cache_dir()));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                    0o600
                );
            }
            let settings: Value = crate::fsx::read_json(path).unwrap().unwrap();
            assert_eq!(settings["env"]["GATEWAY_TOKEN"], "secret-in-source");
            assert_eq!(settings["sandbox"]["enabled"], true);
            assert_eq!(settings["sandbox"]["autoAllowBashIfSandboxed"], false);
            path.to_path_buf()
        };
        let cache = verify(&first);
        assert!(legacy_options(Harness::Claude, &argv(&first)).is_err());
        let mut changed = HarnessSettings {
            start_mode: Some("plan".into()),
            sandbox: Some("off".into()),
            ..Default::default()
        };
        restore_defaults(&mut changed, &mut replay_args);
        let resumed = command(Harness::Claude, &changed, &replay_args);
        assert_ne!(verify(&resumed), cache);
        assert_eq!(std::fs::read_to_string(source).unwrap(), body);
    }

    #[test]
    fn agy_respects_explicit_sandbox_settings_from_json_or_a_file() {
        let sb = Sandbox::new();
        let file = sb.root().join("settings.json");
        for (explicit, opposite) in [(true, "off"), (false, "on")] {
            let json = format!(r#"{{"enableTerminalSandbox":{explicit}}}"#);
            std::fs::write(&file, &json).unwrap();
            let hs = HarnessSettings {
                sandbox: Some(opposite.into()),
                ..Default::default()
            };
            for value in [json.as_str(), file.to_str().unwrap()] {
                let args = ["--settings", value, "hello"];
                assert_eq!(applied(Harness::Agy, &hs, &args), args);
            }
        }
    }

    #[test]
    fn claude_restricted_launch_suppresses_only_automatic_bypass() {
        let bypass = HarnessSettings {
            start_mode: Some("bypassPermissions".into()),
            ..Default::default()
        };
        assert_eq!(
            applied(Harness::Claude, &bypass, &["--restricted", "hello"]),
            ["--restricted", "hello"]
        );
        let explicit = [
            "--restricted",
            "--permission-mode",
            "bypassPermissions",
            "hello",
        ];
        assert_eq!(applied(Harness::Claude, &bypass, &explicit), explicit);
        let plan = HarnessSettings {
            start_mode: Some("plan".into()),
            ..Default::default()
        };
        assert_eq!(
            applied(Harness::Claude, &plan, &["--restricted", "hello"]),
            ["--permission-mode", "plan", "--restricted", "hello"]
        );
    }

    #[test]
    fn claude_auto_with_bypass_on_shift_tab_starts_replays_and_yields_to_restricted() {
        let _sb = Sandbox::new();
        let hs = HarnessSettings {
            start_mode: Some("auto-allow-bypass".into()),
            ..Default::default()
        };
        let first = command(Harness::Claude, &hs, &words(&["hello"]));
        assert_eq!(
            argv(&first),
            [
                "--permission-mode",
                "auto",
                "--allow-dangerously-skip-permissions",
                "hello"
            ]
        );
        // The replay starts it the same way once, whatever the dashboard
        // says now, with no flag twice.
        let mut again = replay(&first);
        let mut changed = HarnessSettings {
            start_mode: Some("plan".into()),
            ..Default::default()
        };
        restore_defaults(&mut changed, &mut again);
        let resumed = argv(&command(Harness::Claude, &changed, &again));
        assert_eq!(
            resumed,
            [
                "--permission-mode",
                "auto",
                "--allow-dangerously-skip-permissions"
            ]
        );
        // `--restricted` drops it, as it drops every automatic bypass.
        assert_eq!(
            applied(Harness::Claude, &hs, &["--restricted", "hello"]),
            ["--restricted", "hello"]
        );
    }

    #[test]
    fn claude_prompt_file_values_are_skipped_when_finding_the_subcommand() {
        let hs = HarnessSettings {
            start_mode: Some("plan".into()),
            ..Default::default()
        };
        for flag in ["--system-prompt-file", "--append-system-prompt-file"] {
            let subcommand = [flag, "prompt.txt", "mcp", "list"];
            assert_eq!(applied(Harness::Claude, &hs, &subcommand), subcommand);
            assert_eq!(
                applied(Harness::Claude, &hs, &[flag, "mcp", "hello"]),
                ["--permission-mode", "plan", flag, "mcp", "hello"]
            );
        }
    }

    #[test]
    fn codex_records_a_typed_trust_override_but_omits_automatic_trust() {
        let sb = Sandbox::new();
        let folder = canonical_dir(sb.root()).unwrap();
        let folder = folder.to_str().unwrap();
        let hs = HarnessSettings {
            trust_folder: true,
            start_mode: Some("never".into()),
            ..Default::default()
        };
        let auto = command(Harness::Codex, &hs, &words(&["-C", folder]));
        let launched = argv(&auto);
        let trust = &launched[launched.iter().position(|arg| arg == "--config").unwrap() + 1];
        assert!(trust.starts_with("projects="));
        assert_eq!(
            replay(&auto),
            [
                "--cswap-replay",
                "--ask-for-approval",
                "never",
                "-C",
                folder
            ]
        );
        assert_eq!(
            legacy_options(Harness::Codex, &launched).unwrap(),
            ["--ask-for-approval", "never", "-C", folder]
        );

        let typed = command(
            Harness::Codex,
            &hs,
            &words(&["-C", folder, "--config", trust]),
        );
        assert_eq!(
            replay(&typed),
            [
                "--cswap-replay",
                "--ask-for-approval",
                "never",
                "-C",
                folder,
                "--config",
                trust
            ]
        );
    }

    #[test]
    fn herdr_keeps_the_modes_and_sandboxes_and_restores_them_once() {
        let _sb = Sandbox::new();
        for (h, original, changed_mode, changed_sandbox) in [
            (
                Harness::Claude,
                &[
                    "--permission-mode=plan",
                    "--settings",
                    r#"{"sandbox":{"enabled":true}}"#,
                ][..],
                "auto",
                "off",
            ),
            (
                Harness::Codex,
                &["--no-daemon", "-aon-request", "--sandbox=read-only"],
                "bypass",
                "workspace-write",
            ),
            (
                Harness::Agy,
                &["--mode", "plan", "--sandbox=false"],
                "auto",
                "on",
            ),
            (
                Harness::Grok,
                &["--always-approve", "--sandbox", "minimal"],
                "plan",
                "workspace",
            ),
        ] {
            let mut args = words(original);
            args.extend(words(&["--", "--model", "literal", "--sandbox=off"]));
            let mut recorded = replay(&command(h, &HarnessSettings::default(), &args));
            let mut hs = HarnessSettings {
                start_mode: Some(changed_mode.into()),
                sandbox: Some(changed_sandbox.into()),
                ..Default::default()
            };
            restore_defaults(&mut hs, &mut recorded);
            let relaunched = argv(&command(h, &hs, &recorded));
            if h == Harness::Claude {
                assert_eq!(&relaunched[..2], &original[..2]);
                assert_eq!(
                    std::fs::read_to_string(&relaunched[2]).unwrap(),
                    original[2]
                );
            } else {
                assert_eq!(relaunched, original);
            }
        }
    }

    #[test]
    fn old_harness_settings_keep_their_defaults() {
        let settings: HarnessSettings =
            serde_json::from_str(r#"{"default":"claude-2","announce":false}"#).unwrap();
        assert_eq!(settings.start, "claude-2");
        assert!(!settings.announce);
        assert!(!settings.trust_folder);
        assert_eq!(settings.start_mode, None);
        assert_eq!(settings.sandbox, None);
    }
}
