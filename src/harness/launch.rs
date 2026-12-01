//! Launch settings and the argument scan shared with herdr's launch recorder.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use serde_json::{Map, Value};

use super::Harness;
use crate::store::{Account, HarnessSettings};

pub const DEFAULT_LABEL: &str = "Agent's own default";

pub struct Choice {
    pub id: &'static str,
    pub label: &'static str,
    args: &'static [&'static str],
    also_sandbox: bool,
}

impl Choice {
    pub(super) const fn new(
        id: &'static str,
        label: &'static str,
        args: &'static [&'static str],
    ) -> Self {
        Self {
            id,
            label,
            args,
            also_sandbox: false,
        }
    }

    pub(super) const fn also_sandbox(mut self) -> Self {
        self.also_sandbox = true;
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

    pub(super) fn replace_value(&self, name: &str, words: &mut [String], value: String) -> bool {
        let Some(flag) = self.matching(name).last() else {
            return false;
        };
        if flag.inline.is_some() {
            let original = self.words[flag.at]
                .split_once('=')
                .map_or(name, |(key, _)| key);
            words[flag.at] = format!("{original}={value}");
        } else if flag.end > flag.at + 1 {
            words[flag.at + 1] = value;
        } else {
            return false;
        }
        true
    }

    fn has_setting(&self, setting: Setting) -> bool {
        self.flags
            .iter()
            .any(|p| p.flag.setting == setting || p.flag.setting == Setting::Both)
    }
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
            if value.trim_start().starts_with('{') {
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

fn selected<'a>(
    options: &'a [Choice],
    value: Option<&str>,
    setting: &str,
) -> Result<Option<&'a Choice>> {
    value
        .map(|v| {
            options
                .iter()
                .find(|choice| choice.id == v)
                .with_context(|| format!("unknown {setting} in cswap settings: {v}"))
        })
        .transpose()
}

fn defaults(
    spec: &Spec,
    args: &Arguments<'_>,
    hs: &HarnessSettings,
    session: Session,
) -> Result<Vec<String>> {
    let mode_set = args.has_setting(Setting::Mode) || spec.mode_override.is_some_and(|f| f(args));
    let sandbox_set =
        args.has_setting(Setting::Sandbox) || spec.sandbox_override.is_some_and(|f| f(args));
    let mode = selected(spec.modes, hs.start_mode.as_deref(), "start mode")?;
    let sandbox = selected(spec.sandboxes, hs.sandbox.as_deref(), "sandbox")?;
    let mode = mode.filter(|m| {
        !mode_set
            && (!m.also_sandbox || !sandbox_set)
            && (matches!(session, Session::Full) || m.also_sandbox)
    });
    let sandbox = sandbox.filter(|_| !sandbox_set && !mode.is_some_and(|m| m.also_sandbox));
    Ok(mode
        .into_iter()
        .chain(sandbox)
        .flat_map(|choice| choice.args.iter().map(|arg| arg.to_string()))
        .collect())
}

/// Add defaults at the agent's session entry point. The same path is used
/// by direct launches, shell wrappers, shims, and herdr's recorded launches.
pub fn apply(
    cmd: &mut Command,
    acc: &Account,
    hs: &HarnessSettings,
    words: &[String],
) -> Result<()> {
    if !hs.trust_folder && hs.start_mode.is_none() && hs.sandbox.is_none() {
        cmd.args(words);
        return Ok(());
    }
    let spec = spec(acc.harness);
    let args = Arguments::new(spec, words);
    if let Some((session, at)) = spec.session(&args, acc.harness) {
        let mut extra = defaults(spec, &args, hs, session)?;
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

/// Keep complete options, including those added by cswap. Resume must use
/// the original launch mode even if the dashboard setting changed since.
pub fn carried(h: Harness, words: &[String]) -> Vec<String> {
    let args = Arguments::new(spec(h), words);
    args.flags
        .iter()
        .filter(|p| p.flag.carry)
        .filter(|p| matches!(p.flag.arity, Arity::Switch) || p.inline.is_some() || p.end > p.at + 1)
        .flat_map(|p| words[p.at..p.end].iter().cloned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::AccountMeta;

    fn words(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    fn applied(h: Harness, hs: &HarnessSettings, original: &[&str]) -> Vec<String> {
        let mut cmd = Command::new(h.id());
        let acc = Account {
            harness: h,
            meta: AccountMeta::default(),
        };
        apply(&mut cmd, &acc, hs, &words(original)).unwrap();
        cmd.get_args()
            .map(|a| a.to_str().unwrap().to_string())
            .collect()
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
    fn claude_merges_sandbox_into_an_existing_settings_argument() {
        let hs = HarnessSettings {
            start_mode: Some("manual".into()),
            sandbox: Some("on".into()),
            ..Default::default()
        };
        let explicit = r#"--settings={"permissions":{"defaultMode":"plan"},"sandbox":{"autoAllowBashIfSandboxed":false}}"#;
        let args = applied(Harness::Claude, &hs, &[explicit, "hello"]);
        assert_eq!(args.len(), 2);
        let settings: Value =
            serde_json::from_str(args[0].strip_prefix("--settings=").unwrap()).unwrap();
        assert_eq!(settings["permissions"]["defaultMode"], "plan");
        assert_eq!(settings["sandbox"]["enabled"], true);
        assert_eq!(settings["sandbox"]["autoAllowBashIfSandboxed"], false);
        let explicit =
            r#"--settings={"permissions":{"defaultMode":"plan"},"sandbox":{"enabled":false}}"#;
        assert_eq!(applied(Harness::Claude, &hs, &[explicit]), [explicit]);
    }

    #[test]
    fn herdr_keeps_the_modes_and_sandboxes_and_restores_them_once() {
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
            let recorded = carried(h, &args);
            assert_eq!(recorded, original);
            let hs = HarnessSettings {
                start_mode: Some(changed_mode.into()),
                sandbox: Some(changed_sandbox.into()),
                ..Default::default()
            };
            let replay = recorded.iter().map(String::as_str).collect::<Vec<_>>();
            assert_eq!(applied(h, &hs, &replay), original);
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
