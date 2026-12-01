use std::process::Command;

use anyhow::Result;

use crate::harness::launch::{Arguments, Choice, Flag, Safety, Spec};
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
        Choice::new("default", "Ask", Safety::Green, "Asks before writes and risky commands.", &["--permission-mode", "default"]),
        Choice::new("acceptEdits", "Accept edits", Safety::Yellow, "Approves edits in the workspace.", &["--permission-mode", "acceptEdits"]),
        Choice::new("auto", "Auto", Safety::Yellow, "A model reviews eligible tool calls.", &["--permission-mode", "auto"]) .ai(),
        Choice::new("dontAsk", "Deny instead of asking", Safety::Yellow, "Denies actions that would need approval.", &["--permission-mode", "dontAsk"]),
        Choice::new("bypassPermissions", "Bypass all permission checks", Safety::Red, "Skips ordinary tool approval prompts.", &["--permission-mode", "bypassPermissions"]),
        Choice::new("plan", "Plan only", Safety::Green, "Reads files and plans before making edits.", &["--permission-mode", "plan"]),
        Choice::new("always-approve", "Approve all tool executions", Safety::Red, "Skips ordinary tool approval prompts.", &["--always-approve"]),
    ],
    sandboxes: &[
        Choice::new("workspace", "Workspace", Safety::Yellow, "Writes only to workspace, Grok and temp paths.", &["--sandbox", "workspace"]),
        Choice::new("read-only", "Read only", Safety::Green, "Can read the workspace. It cannot write there.", &["--sandbox", "read-only"]),
        Choice::new("strict", "Strict", Safety::Yellow, "Reads fewer paths but can write in the workspace.", &["--sandbox", "strict"]),
        Choice::new("minimal", "Minimal", Safety::Green, "Reads the workspace. Only Grok state is writable.", &["--sandbox", "minimal"]),
        Choice::new("devbox", "Devbox (broad write access)", Safety::Yellow, "Allows broad writes with some paths blocked.", &["--sandbox", "devbox"]),
        Choice::new("off", "Off", Safety::Red, "No filesystem sandbox.", &["--sandbox", "off"]),
    ],
    trust: Some(trust),
    trust_help: Some("Skip Grok's own folder safety question for any folder it opens this session. The launch does not save a trust choice."),
    sandbox_override: Some(|_| inherited_sandbox().is_some()),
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

pub(crate) fn inherited_sandbox() -> Option<std::ffi::OsString> {
    std::env::var_os("GROK_SANDBOX").filter(|value| !value.is_empty())
}
