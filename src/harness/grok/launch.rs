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
        Choice::new("default", "Ask", Safety::Asks, "Runs read-only tools on its own and asks you before each edit and command.", &["--permission-mode", "default"]).called("Normal"),
        Choice::new("acceptEdits", "Accept edits", Safety::Writes, "Edits files without asking. Commands still ask.", &["--permission-mode", "acceptEdits"]).called("acceptEdits"),
        Choice::new("auto", "Auto", Safety::AiReview, "A safety model checks each tool call and lets the safe ones through. The rest are blocked or ask you.", &["--permission-mode", "auto"]).called("Auto-review").ai(),
        Choice::new("dontAsk", "Deny instead of asking", Safety::Asks, "Never asks. It runs only pre-approved tools and read-only commands and refuses the rest.", &["--permission-mode", "dontAsk"]).called("dontAsk"),
        Choice::new("bypassPermissions", "Bypass all permission checks", Safety::Unchecked, "Grok's Always-approve: tool calls run without asking. Deny rules and hooks still apply.", &["--permission-mode", "bypassPermissions"]).called("Always-approve"),
        Choice::new("plan", "Plan only", Safety::ReadOnly, "Plans first. It edits only the plan file until you approve.", &["--permission-mode", "plan"]).called("Plan"),
        Choice::new("always-approve", "Approve all tool executions", Safety::Unchecked, "The same Always-approve mode as bypass, set with Grok's own flag. Deny rules and hooks still apply.", &["--always-approve"]).called("Always-approve"),
    ],
    sandboxes: &[
        Choice::new("workspace", "Workspace", Safety::Writes, "Commands write only to the workspace, Grok's own files and temp folders.", &["--sandbox", "workspace"]).called("workspace"),
        Choice::new("read-only", "Read only", Safety::ReadOnly, "Commands can read the workspace but not write there.", &["--sandbox", "read-only"]).called("read-only"),
        Choice::new("strict", "Strict", Safety::Writes, "Commands read fewer paths but can write in the workspace.", &["--sandbox", "strict"]).called("strict"),
        Choice::new("minimal", "Minimal", Safety::ReadOnly, "Commands read the workspace. Only Grok's own files are writable.", &["--sandbox", "minimal"]).called("minimal"),
        Choice::new("devbox", "Devbox (broad write access)", Safety::Writes, "Commands write almost anywhere, with a few paths blocked.", &["--sandbox", "devbox"]).called("devbox"),
        Choice::new("off", "Off", Safety::Unchecked, "Commands run with no sandbox.", &["--sandbox", "off"]).called("off"),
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
