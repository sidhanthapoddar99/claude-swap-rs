use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

use crate::harness::launch::{Arguments, Choice, Flag, Safety, Session, Spec};
use crate::store::Account;

pub(in crate::harness) const SPEC: Spec = Spec {
    flags: &[
        Flag::switch(&["--help", "-h"]),
        Flag::switch(&["--version", "-V"]),
        Flag::switch(&["--no-daemon"]).carry(),
        Flag::value(&["--model", "-m"]).carry(),
        Flag::value(&["--profile", "-p"]).carry(),
        Flag::value(&["--config", "-c"]).carry(),
        Flag::value(&["--ask-for-approval", "-a"]).mode(),
        Flag::value(&["--sandbox", "-s"]).sandbox(),
        Flag::switch(&["--approve-for-me", "--full-auto", "--dangerously-bypass-approvals-and-sandbox"]).both(),
        Flag::value(&["--cd", "-C"]).carry(),
        Flag::value(&["--add-dir"]).carry(),
        Flag::value(&["--enable", "--disable", "--local-provider", "--remote", "--remote-auth-token-env"]),
        Flag::value(&["--output-schema", "--color", "--output-last-message", "-o"]),
        Flag::many(&["--image", "-i"]),
        Flag::switch(&["--trust"]).carry(),
        Flag::switch(&["--ignore-user-config"]),
    ],
    commands: &[
        "a", "agents", "app-server", "apply", "archive", "cloud", "completion", "debug", "delete",
        "doctor", "exec-server", "features", "help", "logout", "mcp", "migrate-nfs-db",
        "migrate-rollouts", "plugin", "queue", "remote-control", "review", "sandbox", "unarchive",
    ],
    session_commands: &[
        ("resume", Session::Full),
        ("fork", Session::Full),
        ("exec", Session::Exec),
        ("e", Session::Exec),
    ],
    modes: &[
        Choice::new("on-request", "Ask on request", Safety::Asks, "Works inside its sandbox and asks you before it goes outside, such as editing other folders or using the internet.", &["--ask-for-approval", "on-request"]).called("on-request"),
        Choice::new("never", "Never ask for approval", Safety::Writes, "Works inside its sandbox and never asks. Anything the sandbox blocks just fails and goes back to the model.", &["--ask-for-approval", "never"]).called("never"),
        Choice::new("preset-read-only", "Read only, ask for the rest", Safety::ReadOnly, "Codex's Read Only: reads workspace files, and asks you before any edit or internet use.", &["--ask-for-approval", "on-request", "--sandbox", "read-only"]).called("Read Only").bundles_sandbox("read-only"),
        Choice::new("preset-agent", "Edit workspace, ask for the rest", Safety::Writes, "Codex's Ask for approval: reads and edits workspace files and runs commands, and asks you before internet use or edits outside the workspace.", &["--ask-for-approval", "on-request", "--sandbox", "workspace-write"]).called("Ask for approval").bundles_sandbox("workspace-write"),
        Choice::new("approve-for-me", "Automatic approval review", Safety::AiReview, "Codex's Approve for me: works in the workspace sandbox. A model reviews each request to go outside it, and only actions it finds potentially unsafe ask you.", &["--approve-for-me"]).called("Approve for me").ai().needs_sandbox("workspace-write").bundles_sandbox("workspace-write"),
        Choice::new("full-access", "Full access", Safety::Unchecked, "Codex's Full Access: edits files outside the workspace and uses the internet without asking. No sandbox. Codex shows it with a caution.", &["--ask-for-approval", "never", "--sandbox", "danger-full-access"]).called("Full Access").bundles_sandbox("danger-full-access"),
        Choice::new("bypass", "Bypass approvals and sandbox", Safety::Unchecked, "Turns off every approval and the sandbox in one flag. Codex never asks, and commands can touch anything on your machine. Codex calls it extremely dangerous and meant only for machines that are already sandboxed.", &["--dangerously-bypass-approvals-and-sandbox"]).called("--dangerously-bypass-approvals-and-sandbox").bundles_sandbox("danger-full-access"),
    ],
    sandboxes: &[
        Choice::new("read-only", "Read only", Safety::ReadOnly, "Commands can read files. Every write needs approval.", &["--sandbox", "read-only"]).called("read-only"),
        Choice::new("workspace-write", "Workspace write", Safety::Writes, "Commands can write in the workspace and the folders you allowed. Nothing else.", &["--sandbox", "workspace-write"]).called("workspace-write"),
        Choice::new("danger-full-access", "Full access (sandbox off)", Safety::Unchecked, "Commands run with no sandbox and can touch any file.", &["--sandbox", "danger-full-access"]).called("danger-full-access"),
    ],
    trust: Some(trust),
    trust_help: Some("Skip Codex's own folder safety question for any folder it starts in. Trust is set for this launch only."),
    mode_override: Some(|args| config_sets(args, &["approval_policy", "approvals_reviewer"])),
    sandbox_override: Some(|args| config_sets(args, &["sandbox_mode", "default_permissions", "permissions"])),
    ..Spec::EMPTY
};

fn config_sets(args: &Arguments<'_>, keys: &[&str]) -> bool {
    args.values("--config")
        .filter_map(|s| s.split_once('=').map(|(key, _)| key.trim()))
        .any(|key| keys.contains(&key.split('.').next().unwrap_or(key)))
}

/// Codex's override path parser splits on dots. Putting the path in an
/// inline TOML table keeps dots, quotes and Windows separators in the key.
fn trust_override(dir: &Path) -> Result<String> {
    let dir = dir.to_str().context("Codex's folder path is not UTF-8")?;
    let key = toml::Value::String(dir.to_string());
    Ok(format!(
        "projects={{ {key} = {{ trust_level = \"trusted\" }} }}"
    ))
}

/// Older launches did not record where the option came from. Recognize the
/// exact form they generated while keeping other project overrides.
pub(in crate::harness) fn is_legacy_trust(value: &str) -> bool {
    if !value.starts_with("projects={ ") {
        return false;
    }
    let Ok(table) = value.parse::<toml::Table>() else {
        return false;
    };
    table
        .get("projects")
        .and_then(toml::Value::as_table)
        .and_then(|projects| projects.keys().next())
        .is_some_and(|path| trust_override(Path::new(path)).is_ok_and(|word| word == value))
}

fn trust(
    args: &Arguments<'_>,
    acc: &Account,
    cmd: &mut Command,
    extra: &mut Vec<String>,
    _: &mut [String],
) -> Result<()> {
    if args.has("--trust") || config_sets(args, &["projects"]) {
        return Ok(());
    }
    let cwd = std::env::current_dir()?;
    let cwd = args
        .values("--cd")
        .last()
        .map_or(cwd.clone(), |dir| cwd.join(dir));
    let cwd = crate::harness::launch::canonical_dir(&cwd)?;
    let checkout = git_checkout(&cwd).unwrap_or(&cwd);
    let marker = checkout.join(".git");
    let project = if marker.is_file() {
        linked_root(&marker)?
    } else {
        None
    };
    let project = project.as_deref().unwrap_or(checkout);
    let target = match saved_trust(args, acc, cmd, [&cwd, checkout, project])? {
        Some((_, true)) => return Ok(()),
        Some((path, false)) => path,
        None => project,
    };
    extra.push("--config".into());
    extra.push(trust_override(target)?);
    Ok(())
}

fn git_checkout(cwd: &Path) -> Option<&Path> {
    cwd.ancestors().find(|dir| {
        let marker = dir.join(".git");
        marker.is_file() || marker.join("HEAD").is_file()
    })
}

fn saved_trust<'a>(
    args: &Arguments<'_>,
    acc: &Account,
    cmd: &Command,
    candidates: [&'a Path; 3],
) -> Result<Option<(&'a Path, bool)>> {
    if args.has("--ignore-user-config") {
        return Ok(None);
    }
    let home = cmd
        .get_envs()
        .find(|(key, _)| *key == "CODEX_HOME")
        .map(|(_, value)| value.map(PathBuf::from))
        .unwrap_or_else(|| std::env::var_os("CODEX_HOME").map(PathBuf::from))
        .unwrap_or_else(|| acc.config_dir());
    let base = read_projects(&home.join("config.toml"))?;
    let profile = match args.values("--profile").last() {
        Some(name)
            if name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) =>
        {
            read_projects(&home.join(format!("{name}.config.toml")))?
        }
        _ => None,
    };
    for path in candidates {
        let Some(key) = path.to_str() else { continue };
        let value = [&profile, &base].into_iter().find_map(|table| {
            let table = table.as_ref()?;
            let project = table.get(key).or_else(|| {
                table
                    .iter()
                    .find(|(path, _)| cfg!(windows) && path.eq_ignore_ascii_case(key))
                    .map(|(_, v)| v)
            })?;
            project.get("trust_level")?.as_str()
        });
        if let Some(trust) = value {
            return Ok(Some((path, trust == "trusted")));
        }
    }
    Ok(None)
}

fn read_projects(path: &Path) -> Result<Option<toml::Table>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    let mut config = text
        .parse::<toml::Table>()
        .map_err(|_| anyhow::anyhow!("invalid TOML in {}", path.display()))?;
    Ok(config.remove("projects").and_then(|value| match value {
        toml::Value::Table(table) => Some(table),
        _ => None,
    }))
}

/// A linked worktree's main checkout holds its normal trust key. A submodule
/// has a gitdir file too, but no commondir of its own.
fn linked_root(marker: &Path) -> Result<Option<PathBuf>> {
    let text = std::fs::read_to_string(marker)?;
    let Some(gitdir) = text.trim().strip_prefix("gitdir: ") else {
        return Ok(None);
    };
    let link = marker.with_file_name(gitdir).join("commondir");
    let common = match std::fs::read_to_string(&link) {
        Ok(text) => crate::harness::launch::canonical_dir(&link.with_file_name(text.trim()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", link.display())),
    };
    Ok(common
        .ends_with(".git")
        .then(|| common.parent().unwrap_or(&common).to_path_buf()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_inline_trust_override_survives_dots_and_separators_in_the_key() {
        let path = Path::new(r#"C:\folder.with space\"quoted""#);
        let raw = trust_override(path).unwrap();
        let table = raw.parse::<toml::Table>().unwrap();
        assert_eq!(
            table["projects"][path.to_str().unwrap()]["trust_level"].as_str(),
            Some("trusted")
        );
    }

    #[test]
    fn a_linked_worktree_uses_the_main_checkout() {
        let temp = tempfile::tempdir().unwrap();
        let main = temp.path().join("main.with dots");
        let gitdir = main.join(".git/worktrees/linked");
        let checkout = temp.path().join("linked");
        let child = checkout.join("src");
        std::fs::create_dir_all(&gitdir).unwrap();
        std::fs::create_dir_all(&child).unwrap();
        std::fs::write(gitdir.join("commondir"), "../..\n").unwrap();
        let marker = checkout.join(".git");
        std::fs::write(&marker, "gitdir: ../main.with dots/.git/worktrees/linked\n").unwrap();
        assert_eq!(git_checkout(&child), Some(checkout.as_path()));
        assert_eq!(
            linked_root(&marker).unwrap(),
            Some(crate::harness::launch::canonical_dir(&main).unwrap())
        );
    }
}
