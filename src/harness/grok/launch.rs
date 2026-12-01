use std::process::Command;

use anyhow::Result;

use crate::harness::launch::{Arguments, Choice, Flag, Spec};
use crate::store::Account;

pub(in crate::harness) const SPEC: Spec = Spec {
    flags: &[
        Flag::switch(&["--help", "-h"]),
        Flag::switch(&["--version", "-v"]),
        Flag::value(&["--model", "-m"]).carry(),
        Flag::value(&["--permission-mode"]).mode(),
        Flag::switch(&["--always-approve"]).mode(),
        Flag::value(&["--sandbox"]).sandbox(),
        Flag::switch(&["--trust"]).carry(),
        Flag::optional(&["--resume", "-r", "--single", "-p", "--worktree", "-w"]),
        Flag::value(&["--add-dir"]).carry(),
        Flag::value(&["--cwd"]).carry(),
        Flag::value(&["--agent", "--agents", "--allow", "--debug-file", "--deny"]),
        Flag::value(&["--disallowed-tools", "--json-schema", "--leader-socket", "--max-turns", "--output-format"]),
        Flag::value(&["--prompt-file", "--prompt-json", "--reasoning-effort", "--effort", "--rules"]),
        Flag::value(&["--session-id", "-s", "--system-prompt-file", "--system-prompt-override", "--system-prompt"]),
        Flag::value(&["--tools", "--worktree-ref", "--ref", "--allowedTools", "--allowed-tools", "--disallowedTools"]),
    ],
    commands: &[
        "agent", "clone", "completions", "dashboard", "disk-usage", "doctor", "du", "export", "help",
        "inspect", "leader", "logout", "mcp", "memory", "models", "plugin", "sessions", "setup",
        "trace", "update", "usage", "v", "version", "worker", "worktree", "wrap",
    ],
    modes: &[
        Choice::new("default", "Default permission mode", &["--permission-mode", "default"]),
        Choice::new("acceptEdits", "Accept edits", &["--permission-mode", "acceptEdits"]),
        Choice::new("auto", "Auto", &["--permission-mode", "auto"]),
        Choice::new("dontAsk", "Deny instead of asking", &["--permission-mode", "dontAsk"]),
        Choice::new("bypassPermissions", "Bypass all permission checks", &["--permission-mode", "bypassPermissions"]),
        Choice::new("plan", "Plan only", &["--permission-mode", "plan"]),
        Choice::new("always-approve", "Approve all tool executions", &["--always-approve"]),
    ],
    sandboxes: &[
        Choice::new("workspace", "Workspace", &["--sandbox", "workspace"]),
        Choice::new("read-only", "Read only", &["--sandbox", "read-only"]),
        Choice::new("strict", "Strict", &["--sandbox", "strict"]),
        Choice::new("minimal", "Minimal", &["--sandbox", "minimal"]),
        Choice::new("devbox", "Devbox (broad write access)", &["--sandbox", "devbox"]),
        Choice::new("off", "Off", &["--sandbox", "off"]),
    ],
    trust: Some(trust),
    trust_help: Some("Skip Grok's own folder safety question for any folder it opens this session. The launch does not save a trust choice."),
    sandbox_override: Some(|_| std::env::var_os("GROK_SANDBOX").is_some_and(|v| !v.is_empty())),
    ..Spec::EMPTY
};

fn trust(
    args: &Arguments<'_>,
    _: &Account,
    cmd: &mut Command,
    _: &mut Vec<String>,
    _: &mut [String],
) -> Result<()> {
    if !args.has("--trust") && std::env::var_os("GROK_FOLDER_TRUST").is_none() {
        // Grok's --trust would write to the trust store, which can be shared.
        cmd.env("GROK_FOLDER_TRUST", "0");
    }
    Ok(())
}
