//! Inspect and refresh the extensions installed for this binary.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::{Child, Command, Stdio};

#[derive(Debug, Serialize, Deserialize)]
pub struct Report {
    extensions: Vec<Entry>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    extension: String,
    #[serde(flatten)]
    outcome: Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "status", content = "details", rename_all = "snake_case")]
enum Outcome {
    InstalledCurrent,
    InstalledChanged,
    NotInstalled,
    Updated(Vec<String>),
    Current,
    Skipped,
    Failed(String),
}

impl Report {
    pub fn lines(&self) -> Vec<String> {
        self.extensions.iter().map(Entry::line).collect()
    }

    pub fn failed(&self) -> bool {
        self.extensions
            .iter()
            .any(|e| matches!(e.outcome, Outcome::Failed(_)))
    }
}

impl Entry {
    fn line(&self) -> String {
        let detail = match &self.outcome {
            Outcome::InstalledCurrent => "installed and current".to_string(),
            Outcome::InstalledChanged => "installed and changed".to_string(),
            Outcome::NotInstalled => "not installed".to_string(),
            Outcome::Updated(changes) => format!("updated ({})", changes.join(", ")),
            Outcome::Current => "already current".to_string(),
            Outcome::Skipped => "not installed (skipped)".to_string(),
            Outcome::Failed(error) => {
                format!("failed ({})", error.lines().collect::<Vec<_>>().join(" "))
            }
        };
        let mut line = format!("{}: {detail}", self.extension);
        if let Some(note) = &self.note {
            line.push_str(" · ");
            line.push_str(note);
        }
        line
    }
}

fn herdr() -> Result<Option<Vec<String>>> {
    crate::integration::refresh().map(|done| {
        done.map(|done| {
            let mut changed = Vec::new();
            if done.written > 0 {
                changed.push(format!("{} files written", done.written));
            }
            if done.removed > 0 {
                changed.push(format!("{} obsolete files removed", done.removed));
            }
            if !done.set_aside.is_empty() {
                changed.push(format!(
                    "local copies saved as {}",
                    done.set_aside.join(", ")
                ));
            }
            changed
        })
    })
}

fn shell_installed() -> bool {
    crate::shell::KNOWN
        .into_iter()
        .any(|name| crate::shell::loaded(name) == Some(true))
}

pub fn run(json: bool, refresh: bool) -> Result<bool> {
    let entry = |extension: &str,
                 changed: fn() -> Result<Option<bool>>,
                 update: fn() -> Result<Option<Vec<String>>>| {
        let outcome = if refresh {
            match update() {
                Ok(Some(changed)) if changed.is_empty() => Outcome::Current,
                Ok(Some(changed)) => Outcome::Updated(changed),
                Ok(None) => Outcome::Skipped,
                Err(e) => Outcome::Failed(format!("{e:#}")),
            }
        } else {
            match changed() {
                Ok(Some(false)) => Outcome::InstalledCurrent,
                Ok(Some(true)) => Outcome::InstalledChanged,
                Ok(None) => Outcome::NotInstalled,
                Err(e) => Outcome::Failed(format!("{e:#}")),
            }
        };
        Entry {
            extension: extension.into(),
            outcome,
            note: None,
        }
    };
    let mut shell = entry(
        "Shell integration",
        || Ok(shell_installed().then_some(false)),
        || Ok(shell_installed().then(Vec::new)),
    );
    if refresh && matches!(shell.outcome, Outcome::Current) {
        shell.note = Some("new shells pick it up".into());
    }
    let report = Report {
        extensions: vec![
            entry("herdr layout", crate::integration::extension_changed, herdr),
            entry(
                "cswap skill",
                crate::skill::extension_changed,
                crate::skill::refresh,
            ),
            entry(
                "Usage service",
                crate::usage::service::extension_changed,
                crate::usage::service::refresh,
            ),
            entry(
                "herdr login service",
                crate::herdr_service::unit::extension_changed,
                crate::herdr_service::unit::refresh,
            ),
            entry(
                "PATH shims",
                crate::shim::extension_changed,
                crate::shim::refresh,
            ),
            shell,
        ],
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        for line in report.lines() {
            println!("{line}");
        }
    }
    Ok(!report.failed())
}

/// Use the executable at this path. After an update its bundled files
/// belong to the replacement, even while the old process is still alive.
pub fn run_child(exe: &Path) -> Result<Report> {
    wait_for_refresh(exe, start_refresh(exe)?)
}

pub fn start_refresh(exe: &Path) -> Result<Child> {
    Command::new(exe)
        .args(["extensions", "refresh", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("cannot run {} extensions refresh", exe.display()))
}

pub fn wait_for_refresh(exe: &Path, child: Child) -> Result<Report> {
    let out = child
        .wait_with_output()
        .with_context(|| format!("cannot read {} extensions refresh", exe.display()))?;
    let report = serde_json::from_slice::<Report>(&out.stdout);
    if let Ok(report) = report {
        if out.status.success() || report.failed() {
            return Ok(report);
        }
    }
    let error = String::from_utf8_lossy(&out.stderr);
    bail!(
        "{} extensions refresh returned {} with no usable report. {}",
        exe.display(),
        out.status,
        error.trim()
    );
}
