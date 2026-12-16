mod repository;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::{json, Map, Value};

use crate::harness::launch::{
    canonical_dir, session_settings, Arguments, Choice, Flag, Safety, Spec,
};
use crate::harness::Harness;
use crate::store::{Account, Registry};
use crate::{fsx, paths};

const TRUSTED: &str = "hasTrustDialogAccepted";
const IMPORT_APPROVED: &str = "hasClaudeMdExternalIncludesApproved";
const IMPORT_WARNING_SHOWN: &str = "hasClaudeMdExternalIncludesWarningShown";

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
        Choice::new("auto-allow-bypass", "Auto, bypass on Shift+Tab", Safety::AiReview, "Starts in Auto, where a model reviews each tool call, and adds bypass permissions to the Shift+Tab cycle so you can switch to it during the session.", &["--permission-mode", "auto", "--allow-dangerously-skip-permissions"]).called("⏵⏵ auto mode on, bypass in Shift+Tab").ai().unless("--restricted"),
        Choice::new("dontAsk", "Deny instead of asking", Safety::Asks, "Never asks. It runs what your permission rules already allow and refuses everything else.", &["--permission-mode", "dontAsk"]).called("⏵⏵ don't ask on"),
        Choice::new("bypassPermissions", "Bypass all permission checks", Safety::Unchecked, "Runs every tool call without asking anyone. Same as --dangerously-skip-permissions. Meant for a sandboxed machine with no internet.", &["--permission-mode", "bypassPermissions"]).called("⏵⏵ bypass permissions on").unless("--restricted"),
    ],
    sandboxes: &[
        Choice::new("on", "On", Safety::Writes, "Shell commands run in Claude's sandbox, limited to the allowed folders and network.", &["--settings", r#"{"sandbox":{"enabled":true}}"#]).called("sandbox.enabled = true"),
        Choice::new("off", "Off", Safety::Unchecked, "Shell commands run straight on your machine, with no sandbox.", &["--settings", r#"{"sandbox":{"enabled":false}}"#]).called("sandbox.enabled = false"),
    ],
    trust: Some(trust),
    trust_help: Some("Trust the folder or Git repository on cswap accounts and reuse CLAUDE.md import approvals from your other Claude accounts. The root login keeps asking where it needs to."),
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
    let cwd = canonical_dir(&std::env::current_dir()?)?;
    let added = args
        .values("--add-dir")
        .map(|dir| canonical_dir(&cwd.join(dir)))
        .collect::<Result<Vec<_>>>()?;
    let config = account_config_dir(acc)?;
    let file = super::claude_json(&config, false);
    let root = cwd.to_str().and_then(|_| repository::root(&cwd));
    let root = root.as_deref().and_then(Path::to_str);
    trust_dirs(
        &file,
        &cwd,
        &added,
        root,
        shared_approval,
        std::thread::sleep,
    )
}

fn account_config_dir(acc: &Account) -> Result<PathBuf> {
    let config = acc.config_dir();
    ensure!(
        fs::symlink_metadata(acc.dir())?.is_dir() && fs::symlink_metadata(&config)?.is_dir(),
        "refusing to change Claude trust outside its cswap account"
    );
    Ok(config)
}

/// Claude Code 2.1.333 takes this directory lock before replacing its config.
/// Wait briefly without breaking any lock held by another process.
struct ConfigLock(PathBuf);

impl ConfigLock {
    fn acquire(file: &Path, mut pause: impl FnMut(Duration)) -> Result<Self> {
        let path = file.with_file_name(".claude.json.lock");
        for wait in [10, 20, 40, 80, 160, 320, 500, 0] {
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && wait > 0 => {
                    pause(Duration::from_millis(wait));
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

fn trust_dirs(
    file: &Path,
    cwd: &Path,
    added: &[PathBuf],
    root: Option<&str>,
    read_approval: impl FnOnce(&Path, &str) -> bool,
    pause: impl FnMut(Duration),
) -> Result<()> {
    // Read other accounts before taking Claude's lock. Read the launching
    // account under the lock so a newer refusal still takes precedence.
    let approved = root.is_some_and(|root| read_approval(file, root));
    let _lock = ConfigLock::acquire(file, pause)?;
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
    if let Some(root) = root {
        if !has_flag(projects, root, TRUSTED) {
            changed |= set_flags(projects, root, &[TRUSTED])?;
            if let Some(cwd) = cwd.to_str() {
                changed |= set_flags(projects, cwd, &[TRUSTED])?;
            }
        }
        let import_choice = projects.get(root).and_then(|p| p.get(IMPORT_APPROVED));
        match import_choice.and_then(Value::as_bool) {
            Some(true) => changed |= set_flags(projects, root, &[IMPORT_WARNING_SHOWN])?,
            None if approved => {
                changed |= set_flags(projects, root, &[IMPORT_APPROVED, IMPORT_WARNING_SHOWN])?;
            }
            _ => {}
        }
    } else {
        changed |= trust_folder(projects, cwd)?;
    }
    for dir in added {
        changed |= trust_folder(projects, dir)?;
    }
    if changed {
        fsx::write_json(file, &config)?;
    }
    Ok(())
}

fn trust_folder(projects: &mut Map<String, Value>, dir: &Path) -> Result<bool> {
    let Some(name) = dir.to_str() else {
        return Ok(false);
    };
    if dir
        .ancestors()
        .filter_map(Path::to_str)
        .any(|name| has_flag(projects, name, TRUSTED))
    {
        return Ok(false);
    }
    set_flags(projects, name, &[TRUSTED])
}

fn has_flag(projects: &Map<String, Value>, project: &str, flag: &str) -> bool {
    projects.get(project).and_then(|p| p.get(flag)) == Some(&Value::Bool(true))
}

fn set_flags(projects: &mut Map<String, Value>, name: &str, flags: &[&str]) -> Result<bool> {
    let project = projects
        .entry(name)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .with_context(|| format!("Claude's project {name} is not a JSON object"))?;
    let mut changed = false;
    for &flag in flags {
        if project.get(flag) != Some(&Value::Bool(true)) {
            project.insert(flag.into(), Value::Bool(true));
            changed = true;
        }
    }
    Ok(changed)
}

fn shared_approval(file: &Path, root: &str) -> bool {
    has_approval(&paths::home().join(".claude.json"), root)
        || Registry::load().is_ok_and(|registry| {
            registry
                .of(Harness::Claude)
                .filter(|a| !a.is_native())
                .filter_map(|account| account_config_dir(account).ok())
                .map(|dir| super::claude_json(&dir, false))
                .any(|source| source != file && has_approval(&source, root))
        })
}

fn has_approval(file: &Path, root: &str) -> bool {
    #[derive(Deserialize)]
    struct Source<'a> {
        // Borrow the raw entries so unrelated projects are never decoded.
        #[serde(default, borrow)]
        projects: BTreeMap<String, &'a RawValue>,
    }

    #[derive(Deserialize)]
    struct Approval {
        #[serde(rename = "hasClaudeMdExternalIncludesApproved")]
        approved: bool,
    }

    // An inaccessible or invalid source cannot supply an approval.
    if !fs::symlink_metadata(file).is_ok_and(|m| m.is_file()) {
        return false;
    }
    let Ok(contents) = fs::read_to_string(file) else {
        return false;
    };
    let Ok(source) = serde_json::from_str::<Source<'_>>(&contents) else {
        return false;
    };
    source
        .projects
        .get(root)
        .and_then(|project| serde_json::from_str::<Approval>(project.get()).ok())
        .is_some_and(|project| project.approved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_waits_for_claudes_lock_and_reads_the_new_state() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join(".claude.json");
        let dir = temp.path().join("project");
        let root = dir.to_str().unwrap();
        fsx::write_json(&file, &json!({"counter":1})).unwrap();
        let mut vendor = Some(ConfigLock::acquire(&file, |_| unreachable!()).unwrap());
        let donor_read = std::cell::Cell::new(false);
        trust_dirs(
            &file,
            &dir,
            &[],
            Some(root),
            |_, _| {
                donor_read.set(true);
                true
            },
            |_| {
                // This runs after an actual collision with Claude's lock. Claude
                // records a refusal while cswap already has approval from a donor.
                assert!(donor_read.get());
                fsx::write_json(
                    &file,
                    &json!({ "counter": 2, "projects": {
                root: { IMPORT_APPROVED: false }
            } }),
                )
                .unwrap();
                drop(vendor.take().unwrap());
            },
        )
        .unwrap();
        assert!(vendor.is_none());
        let state = fsx::read_json::<Value>(&file).unwrap().unwrap();
        assert_eq!(state["counter"], 2);
        assert_eq!(
            state["projects"][root],
            json!({ TRUSTED: true, IMPORT_APPROVED: false })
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
        trust_dirs(
            &file,
            &dir,
            &[],
            None,
            |_, _| unreachable!(),
            |_| unreachable!(),
        )
        .unwrap();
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
        trust_dirs(
            &file,
            &dir.join("nested"),
            &[dir],
            None,
            |_, _| unreachable!(),
            |_| unreachable!(),
        )
        .unwrap();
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
        assert!(trust_dirs(
            &file,
            temp.path(),
            &[],
            None,
            |_, _| unreachable!(),
            |_| unreachable!()
        )
        .is_err());
        assert_eq!(fs::read(&target).unwrap(), b"{}");
        assert!(file.is_symlink());
    }
}
