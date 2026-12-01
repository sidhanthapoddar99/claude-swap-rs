use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result};
use serde_json::Value;

use crate::harness::launch::{
    canonical_dir, session_settings, Arguments, Choice, Flag, Safety, Spec,
};
use crate::store::Account;

pub(in crate::harness) const SPEC: Spec = Spec {
    flags: &[
        Flag::switch(&["--help", "-help", "-h"]),
        Flag::switch(&["--version", "-version"]),
        Flag::value(&["--mode", "-mode"]).mode(),
        Flag::switch(&["--dangerously-skip-permissions", "-dangerously-skip-permissions"]).mode(),
        Flag::switch(&["--sandbox", "-sandbox"]).sandbox(),
        Flag::value(&["--settings", "-settings"]).carry(),
        Flag::value(&["--agent", "-agent"]).carry(),
        Flag::value(&["--model", "-model"]).carry(),
        Flag::value(&["--effort", "-effort"]).carry(),
        Flag::value(&["--add-dir", "-add-dir"]).carry(),
        Flag::value(&["--gemini_dir", "-gemini_dir", "--input-format", "-input-format"]),
        Flag::value(&["--conversation", "-conversation", "--resume", "-resume", "-r", "--json-schema", "-json-schema"]),
        Flag::value(&["--log-file", "-log-file", "--output-format", "-output-format", "--print-timeout", "-print-timeout"]),
        Flag::value(&["--project", "-project", "--prompt-interactive", "-prompt-interactive", "-i"]),
        Flag::value(&["--print", "-print", "--prompt", "-prompt", "-p"]),
    ],
    commands: &[
        "acp", "agent", "agents", "changelog", "conversations", "help", "install", "mcp", "mic-serve",
        "models", "plugin", "plugins", "remote-control", "update",
    ],
    modes: &[
        Choice::new("accept-edits", "Accept edits", Safety::Yellow, "Approves workspace edits. Commands can still ask.", &["--mode", "accept-edits"]),
        Choice::new("auto", "Auto", Safety::Yellow, "Runs safe commands inside the sandbox.", &["--mode", "auto"]) .needs_sandbox("on"),
        Choice::new("plan", "Plan only", Safety::Green, "Reads files and plans before making edits.", &["--mode", "plan"]),
        Choice::new("skip-permissions", "Auto-approve all tool requests", Safety::Red, "Skips ordinary tool approval prompts.", &["--dangerously-skip-permissions"]),
    ],
    sandboxes: &[
        Choice::new("on", "On (if supported)", Safety::Yellow, "Requests terminal sandboxing. Requires host support.", &["--sandbox=true"]),
        Choice::new("off", "Off", Safety::Red, "No terminal sandbox.", &["--sandbox=false"]),
    ],
    trust: Some(trust),
    trust_help: Some("Skip Antigravity's own folder safety question for any folder it starts in. Trust is set for this launch only."),
    mode_override: Some(|args| settings_has(args, "agentMode")),
    sandbox_override: Some(|args| settings_has(args, "enableTerminalSandbox")),
    ..Spec::EMPTY
};

fn settings_has(args: &Arguments<'_>, key: &str) -> bool {
    session_settings(args)
        .ok()
        .flatten()
        .is_some_and(|settings| settings.contains_key(key))
}

fn trust(
    args: &Arguments<'_>,
    acc: &Account,
    _: &mut Command,
    extra: &mut Vec<String>,
    words: &mut [String],
) -> Result<()> {
    let mut settings = session_settings(args)?.unwrap_or_default();
    let persisted;
    let trust_list = if let Some(list) = settings.get("trustedWorkspaces") {
        Some(list)
    } else {
        let config = args
            .values("--gemini_dir")
            .last()
            .map_or_else(|| acc.config_dir(), PathBuf::from);
        persisted = crate::fsx::read_json::<Value>(&config.join("antigravity-cli/settings.json"))?;
        persisted
            .as_ref()
            .and_then(|settings| settings.get("trustedWorkspaces"))
    };
    let mut trusted = trust_list
        .map(|list| {
            list.as_array()
                .cloned()
                .context("Antigravity's trustedWorkspaces setting must be a list")
        })
        .transpose()?
        .unwrap_or_default();
    let cwd = std::env::current_dir()?;
    let dirs =
        std::iter::once(cwd.clone()).chain(args.values("--add-dir").map(|dir| cwd.join(dir)));
    let mut changed = false;
    for dir in dirs {
        let dir = canonical_dir(&dir)?;
        let dir = dir
            .to_str()
            .context("Antigravity's folder path is not UTF-8")?;
        if !trusted.iter().any(|path| path.as_str() == Some(dir)) {
            trusted.push(Value::String(dir.to_string()));
            changed = true;
        }
    }
    if changed {
        settings.insert("trustedWorkspaces".into(), Value::Array(trusted));
        args.apply_settings(words, extra, &settings)?;
    }
    Ok(())
}
