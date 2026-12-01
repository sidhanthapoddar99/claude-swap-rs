use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use serde_json::{json, Map, Value};

use crate::fsx;
use crate::harness::launch::{
    canonical_dir, session_settings, Arguments, Choice, Flag, Safety, Spec,
};
use crate::store::Account;

pub(in crate::harness) const SPEC: Spec = Spec {
    flags: &[
        Flag::switch(&["--help", "-h"]),
        Flag::switch(&["--version", "-v"]),
        Flag::value(&["--permission-mode"]).mode(),
        Flag::switch(&["--dangerously-skip-permissions"]).mode(),
        Flag::switch(&["--restricted"]).carry(),
        Flag::switch(&["--allow-dangerously-skip-permissions"]).carry(),
        Flag::value(&["--settings"]).carry(),
        Flag::value(&["--model"]).carry(),
        Flag::value(&["--effort"]).carry(),
        Flag::many(&["--add-dir"]).carry(),
        Flag::many(&["--allowedTools", "--allowed-tools", "--disallowedTools", "--disallowed-tools"]),
        Flag::many(&["--betas", "--file", "--mcp-config", "--tools"]),
        Flag::optional(&["--resume", "-r", "--worktree", "-w", "--debug", "-d"]),
        Flag::optional(&["--cloud", "--from-pr", "--prompt-suggestions", "--remote-control", "--teleport"]),
        Flag::value(&["--agent", "--agents", "--append-system-prompt", "--autocompact", "--debug-file"]),
        Flag::value(&["--environment", "--fallback-model", "--input-format", "--json-schema", "--max-budget-usd"]),
        Flag::value(&["--name", "-n", "--output-format", "--permission-prompts", "--plugin-dir", "--plugin-url"]),
        Flag::value(&["--remote-control-session-name-prefix", "--session-id", "--setting-sources"]),
        Flag::value(&["--system-prompt", "--system-prompt-snapshot", "--system-prompt-file", "--append-system-prompt-file"]),
    ],
    commands: &[
        "agents", "attach", "auto-mode", "doctor", "gateway", "help", "import", "install", "kill",
        "logs", "mcp", "plugin", "plugins", "purge", "respawn", "rm", "setup-token", "stop",
        "ultrareview", "upgrade",
    ],
    modes: &[
        Choice::new("manual", "Manual", Safety::Asks, "Asks you before it edits a file or runs a command that isn't already allowed.", &["--permission-mode", "manual"]).called("Manual (no badge in the status line)"),
        Choice::new("allow-bypass", "Manual, bypass on Shift+Tab", Safety::Asks, "Starts in Manual and asks as usual, but adds bypass permissions to the Shift+Tab cycle so you can switch to it during the session.", &["--allow-dangerously-skip-permissions"]).called("Manual, with ⏵⏵ bypass permissions in the cycle").unless("--restricted"),
        Choice::new("acceptEdits", "Accept edits", Safety::Writes, "Edits files in the workspace without asking. Commands still ask.", &["--permission-mode", "acceptEdits"]).called("⏵⏵ accept edits on"),
        Choice::new("plan", "Plan only", Safety::ReadOnly, "Reads files and writes a plan. It edits nothing until you approve the plan.", &["--permission-mode", "plan"]).called("⏸ plan mode on"),
        Choice::new("auto", "Auto", Safety::AiReview, "A model reviews each tool call and lets the safe ones through. Risky ones still ask you.", &["--permission-mode", "auto"]).called("⏵⏵ auto mode on").ai(),
        Choice::new("dontAsk", "Deny instead of asking", Safety::Asks, "Never asks. It runs what your permission rules already allow and refuses everything else.", &["--permission-mode", "dontAsk"]).called("⏵⏵ don't ask on"),
        Choice::new("bypassPermissions", "Bypass all permission checks", Safety::Unchecked, "Runs every tool call without asking anyone. Same as --dangerously-skip-permissions. Meant for a sandboxed machine with no internet.", &["--permission-mode", "bypassPermissions"]).called("⏵⏵ bypass permissions on").unless("--restricted"),
    ],
    sandboxes: &[
        Choice::new("on", "On", Safety::Writes, "Shell commands run in Claude's sandbox, limited to the allowed folders and network.", &["--settings", r#"{"sandbox":{"enabled":true}}"#]).called("sandbox.enabled = true"),
        Choice::new("off", "Off", Safety::Unchecked, "Shell commands run straight on your machine, with no sandbox.", &["--settings", r#"{"sandbox":{"enabled":false}}"#]).called("sandbox.enabled = false"),
    ],
    trust: Some(trust),
    trust_help: Some("Skip Claude's own folder safety question for any folder it starts in on a cswap account. The root login keeps asking where it needs to."),
    mode_override: Some(|args| session_settings(args).ok().flatten().is_some_and(|settings| {
        settings.get("permissions").and_then(|permissions| permissions.get("defaultMode")).is_some()
    })),
    sandbox_override: Some(|args| session_settings(args).ok().flatten().is_some_and(|settings| {
        settings.get("sandbox").and_then(|sandbox| sandbox.get("enabled")).is_some()
    })),
    overlay: Some(overlay_sandbox),
    ..Spec::EMPTY
};

fn overlay_sandbox(
    args: &Arguments<'_>,
    extra: &mut Vec<String>,
    words: &mut [String],
) -> Result<()> {
    let Some(at) = extra
        .iter()
        .position(|word| word == "--settings")
        .filter(|_| args.has("--settings"))
    else {
        return Ok(());
    };
    let mut settings = session_settings(args)?.context("--settings needs a value")?;
    let sandbox = settings
        .entry("sandbox")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("Claude's sandbox setting must be a JSON object")?;
    let default: Value = serde_json::from_str(&extra[at + 1])?;
    sandbox.insert("enabled".into(), default["sandbox"]["enabled"].clone());
    extra.drain(at..at + 2);
    args.apply_settings(words, extra, &settings)
}

fn trust(
    args: &Arguments<'_>,
    acc: &Account,
    _: &mut Command,
    _: &mut Vec<String>,
    _: &mut [String],
) -> Result<()> {
    if acc.is_native() {
        return Ok(());
    }
    let cwd = std::env::current_dir()?;
    let dirs =
        std::iter::once(cwd.clone()).chain(args.values("--add-dir").map(|dir| cwd.join(dir)));
    let dirs = dirs
        .map(|dir| canonical_dir(&dir))
        .collect::<Result<Vec<_>>>()?;
    let account = acc.dir();
    let config = acc.config_dir();
    ensure!(
        fs::symlink_metadata(&account)?.is_dir() && fs::symlink_metadata(&config)?.is_dir(),
        "refusing to change Claude trust outside its cswap account"
    );
    trust_dirs(&config.join(".claude.json"), &dirs)
}

/// Claude Code 2.1.333 takes this directory lock before replacing its config.
/// Wait briefly without breaking any lock held by another process.
struct ConfigLock(PathBuf);

impl ConfigLock {
    fn acquire(file: &Path) -> Result<Self> {
        let path = file.with_file_name(".claude.json.lock");
        for wait in [10, 20, 40, 80, 160, 320, 500, 0] {
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && wait > 0 => {
                    std::thread::sleep(Duration::from_millis(wait));
                }
                Err(e) => {
                    return Err(e).with_context(|| {
                        format!("cannot acquire Claude's config lock at {}", path.display())
                    })
                }
            }
        }
        unreachable!("the final attempt returns")
    }
}

impl Drop for ConfigLock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

/// Change only trust for directories Claude does not already trust through
/// that directory or an ancestor.
fn trust_dirs(file: &Path, dirs: &[PathBuf]) -> Result<()> {
    let _lock = ConfigLock::acquire(file)?;
    match fs::symlink_metadata(file) {
        Ok(md) => ensure!(
            md.is_file(),
            "refusing to change trust in {}",
            file.display()
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let mut config = fsx::read_json::<Map<String, Value>>(file)?.unwrap_or_default();
    let projects = config
        .entry("projects")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("Claude's projects setting is not a JSON object")?;
    let mut changed = false;
    for dir in dirs {
        let names = dir.ancestors().filter_map(|p| p.to_str());
        if names.clone().any(|name| {
            projects
                .get(name)
                .and_then(|project| project.get("hasTrustDialogAccepted"))
                == Some(&Value::Bool(true))
        }) {
            continue;
        }
        let name = dir.to_str().context("Claude's folder path is not UTF-8")?;
        let project = projects
            .entry(name)
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .with_context(|| format!("Claude's project {name} is not a JSON object"))?;
        project.insert("hasTrustDialogAccepted".into(), Value::Bool(true));
        changed = true;
    }
    if changed {
        fsx::write_json(file, &config)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_waits_for_claudes_lock_and_reads_the_new_state() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join(".claude.json");
        let dir = temp.path().join("project");
        fsx::write_json(&file, &json!({"counter":1})).unwrap();
        let vendor = ConfigLock::acquire(&file).unwrap();
        let (signal, started) = std::sync::mpsc::channel();
        let (result, done) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| {
                signal.send(()).unwrap();
                result
                    .send(trust_dirs(&file, std::slice::from_ref(&dir)))
                    .unwrap();
            });
            started.recv().unwrap();
            assert!(matches!(
                done.recv_timeout(Duration::from_millis(35)),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            ));
            fsx::write_json(&file, &json!({"counter":2})).unwrap();
            drop(vendor);
            done.recv().unwrap().unwrap();
        });
        let state = fsx::read_json::<Value>(&file).unwrap().unwrap();
        assert_eq!(state["counter"], 2);
        assert_eq!(
            state["projects"][dir.to_str().unwrap()]["hasTrustDialogAccepted"],
            true
        );
        assert!(!file.with_file_name(".claude.json.lock").exists());
    }

    #[test]
    fn only_the_missing_trust_key_is_written() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join(".claude.json");
        let dir = temp.path().join("project");
        let original = json!({
            "oneSetting": "keep",
            "projects": {dir.to_str().unwrap(): {"someKey": "keep", "hasTrustDialogAccepted": false}}
        });
        fsx::write_json(&file, &original).unwrap();
        #[cfg(unix)]
        let old_file = fs::File::open(&file).unwrap();
        trust_dirs(&file, std::slice::from_ref(&dir)).unwrap();
        let mut expected = original.clone();
        expected["projects"][dir.to_str().unwrap()]["hasTrustDialogAccepted"] = json!(true);
        assert_eq!(fsx::read_json::<Value>(&file).unwrap().unwrap(), expected);
        // Replacing the file leaves an already-open reader on the old version.
        #[cfg(unix)]
        assert_eq!(
            serde_json::from_reader::<_, Value>(old_file).unwrap(),
            original
        );

        let compact = serde_json::to_vec(&expected).unwrap();
        fs::write(&file, &compact).unwrap();
        trust_dirs(&file, &[dir.join("nested"), dir]).unwrap();
        assert_eq!(fs::read(&file).unwrap(), compact);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_trust_file_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("root.json");
        let file = temp.path().join(".claude.json");
        fs::write(&target, b"{}").unwrap();
        std::os::unix::fs::symlink(&target, &file).unwrap();
        assert!(trust_dirs(&file, &[temp.path().to_path_buf()]).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"{}");
        assert!(file.is_symlink());
    }
}
