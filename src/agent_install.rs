//! Installing and updating the agents themselves, with each vendor's own
//! installer.
//!
//! cswap never downloads an agent itself. It runs the one command the vendor
//! documents, in a terminal the person can see, after showing that command
//! and asking. The table below holds those commands, as each vendor's docs
//! gave them on 2026-12-08; the source of each is kept beside it.
//!
//! An agent that is installed is updated with its own update command, run on
//! the real binary, so an install made another way (npm, brew) updates the
//! way it was made.

use anyhow::{Context, Result};
use std::io::Read;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use crate::harness::Harness;
use crate::manage;
use crate::store::HarnessSettings;

/// One vendor's documented install.
pub struct Installer {
    /// The install script URL for Linux and macOS, downloaded with `curl -fsSL`
    /// to a temp file and checked before running.
    pub unix_url: &'static str,
    /// The shell that runs the downloaded Unix installer (`bash` or `sh`).
    pub unix_shell: &'static str,
    /// The command for Windows, run by PowerShell.
    pub windows: &'static str,
    /// The agent's own update command, run on the real binary.
    pub update: &'static [&'static str],
    /// Where the commands come from.
    pub source: &'static str,
}

pub fn installer(h: Harness) -> &'static Installer {
    match h {
        Harness::Claude => &Installer {
            unix_url: "https://claude.ai/install.sh",
            unix_shell: "bash",
            windows: "irm https://claude.ai/install.ps1 | iex",
            update: &["update"],
            source: "https://code.claude.com/docs/en/setup",
        },
        Harness::Codex => &Installer {
            unix_url: "https://chatgpt.com/codex/install.sh",
            unix_shell: "sh",
            windows: "irm https://chatgpt.com/codex/install.ps1 | iex",
            update: &["update"],
            source: "https://learn.chatgpt.com/docs/codex/cli",
        },
        Harness::Agy => &Installer {
            unix_url: "https://antigravity.google/cli/install.sh",
            unix_shell: "bash",
            windows: "irm https://antigravity.google/cli/install.ps1 | iex",
            update: &["update"],
            source: "https://antigravity.google/docs/cli",
        },
        Harness::Grok => &Installer {
            unix_url: "https://x.ai/cli/unified/install.sh",
            unix_shell: "bash",
            windows: "irm https://x.ai/cli/unified/install.ps1 | iex",
            update: &["update"],
            source: "https://docs.grok.com/build/agents-window/help/getting-started/install.md",
        },
    }
}

/// What cswap would do for an agent: install it, or update the one there is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    Install,
    Update,
}

pub fn plan(h: Harness) -> Plan {
    if manage::installed(h) {
        Plan::Update
    } else {
        Plan::Install
    }
}

fn override_command(h: Harness) -> Option<String> {
    let var = format!("CSWAP_INSTALL_{}", h.id().to_uppercase());
    std::env::var(var).ok().filter(|cmd| !cmd.is_empty())
}

/// The install command for this system. `CSWAP_INSTALL_<ID>` replaces it,
/// so tests run a fake installer and never a real one.
pub fn install_command(h: Harness) -> String {
    if let Some(cmd) = override_command(h) {
        return cmd;
    }
    let i = installer(h);
    if cfg!(windows) {
        i.windows.to_string()
    } else {
        format!(
            "curl -fsSL {} -o <temp> && {} <temp>",
            i.unix_url, i.unix_shell
        )
    }
}

/// The exact command a plan runs, as the person is shown it.
pub fn command_text(h: Harness, plan: &Plan) -> String {
    match plan {
        Plan::Install => install_command(h),
        Plan::Update => {
            let mut words = vec![h.spec().bins[0]];
            words.extend(installer(h).update);
            words.join(" ")
        }
    }
}

fn powershell_command() -> Command {
    if crate::fsx::which("pwsh", None).is_some() {
        Command::new("pwsh")
    } else {
        Command::new("powershell")
    }
}

/// Build a command to run an agent binary, wrapping `.ps1` scripts on Windows
/// with PowerShell so `CreateProcess` can launch them.
fn bin_command(bin: &Path) -> Command {
    if cfg!(windows)
        && bin
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("ps1"))
    {
        let mut cmd = powershell_command();
        cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(bin);
        cmd
    } else {
        Command::new(bin)
    }
}

/// Run a plan in the foreground, on this terminal. Ctrl-C stops the
/// installer and comes back here.
pub fn run(h: Harness, plan: &Plan) -> Result<ExitStatus> {
    match plan {
        Plan::Install => {
            if let Some(text) = override_command(h) {
                let mut cmd = if cfg!(windows) {
                    let mut c = powershell_command();
                    c.args([
                        "-NoProfile",
                        "-ExecutionPolicy",
                        "Bypass",
                        "-Command",
                        &text,
                    ]);
                    c
                } else {
                    let mut c = Command::new("sh");
                    c.args(["-c", &text]);
                    c
                };
                cmd.stdin(Stdio::inherit());
                return crate::platform::run_foreground(&mut cmd)
                    .with_context(|| format!("cannot start: {text}"));
            }
            let i = installer(h);
            if cfg!(windows) {
                let mut cmd = powershell_command();
                cmd.args([
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-Command",
                    i.windows,
                ]);
                cmd.stdin(Stdio::inherit());
                return crate::platform::run_foreground(&mut cmd)
                    .with_context(|| format!("cannot start: {}", i.windows));
            }
            // Download to a temp file and verify curl succeeded before running
            // the script, so a failed download never exits 0 behind a pipe.
            let script = tempfile::Builder::new()
                .prefix("cswap-install-")
                .suffix(".sh")
                .tempfile()
                .context("cannot create a temporary file for the installer")?
                .into_temp_path();
            let mut dl = Command::new("curl");
            dl.args(["-fsSL", i.unix_url, "-o"]).arg(&script);
            dl.stdin(Stdio::inherit());
            let dl_status = crate::platform::run_foreground(&mut dl)
                .with_context(|| format!("cannot start curl to download {}", i.unix_url))?;
            if !dl_status.success() {
                return Ok(dl_status);
            }
            let mut exec = Command::new(i.unix_shell);
            exec.arg(&script).stdin(Stdio::inherit());
            crate::platform::run_foreground(&mut exec)
                .with_context(|| format!("cannot start {} for {}", i.unix_shell, i.unix_url))
        }
        Plan::Update => {
            // The real binary, never a shim: an update is about the program.
            let bin = manage::find_bin(h, &HarnessSettings::load(h)?)?;
            let mut cmd = bin_command(&bin);
            cmd.args(installer(h).update);
            crate::platform::run_foreground(&mut cmd)
                .with_context(|| format!("cannot start: {}", command_text(h, plan)))
        }
    }
}

/// The first line `<agent> --version` prints, or `None` when the agent is
/// not installed, exits non-zero, or does not answer within a few seconds.
pub fn version(h: Harness) -> Option<String> {
    let hs = HarnessSettings::load(h).ok()?;
    let bin = manage::find_bin(h, &hs).ok()?;
    let mut child = bin_command(&bin)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() > Duration::from_secs(8) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(_) => return None,
        }
    };
    if !status.success() {
        return None;
    }
    let text = reader.join().ok()?;
    first_line(&text)
}

fn first_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(60).collect())
}

/// How a run ended, checked by asking the agent for its version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// It answers `--version`.
    Ready(String),
    /// The installer ended well, but the agent is not on this `PATH` yet.
    NotOnPath,
    /// The installer failed, or the command could not start.
    Failed(String),
}

/// What is true after a run that ended with `status`. Always honours `status`:
/// a failed update or download is never masked by an already-installed binary.
pub fn check(h: Harness, status: Result<ExitStatus>) -> Outcome {
    match status {
        Ok(s) if s.success() => match version(h) {
            Some(v) => Outcome::Ready(v),
            None => Outcome::NotOnPath,
        },
        Ok(s) => Outcome::Failed(match s.code() {
            Some(code) => format!("the installer ended with code {code}"),
            None => "the installer was stopped".to_string(),
        }),
        Err(e) => Outcome::Failed(format!("{e:#}")),
    }
}

/// One line for an outcome.
pub fn outcome_text(h: Harness, o: &Outcome) -> String {
    match o {
        Outcome::Ready(v) => format!("{} is ready: {v}", h.name()),
        Outcome::NotOnPath => format!(
            "The installer finished, but `{}` is not on PATH here yet. Open a new terminal and run `{} --version`.",
            h.spec().bins[0],
            h.spec().bins[0]
        ),
        Outcome::Failed(why) => format!("{} was not installed: {why}", h.name()),
    }
}

// ------------------------------------------------------------- the command

/// `cswap install-agent`: each agent, installed or not, with its version.
pub fn list_cmd() -> Result<()> {
    let p = crate::text::Paint::stdout();
    for h in Harness::ALL {
        let state = match version(h) {
            Some(v) => p.ok(&v),
            None if manage::installed(h) => p.warn("installed, no version given"),
            None => p.dim("not installed"),
        };
        println!("{} {state}", p.bold(&crate::text::fit(h.name(), 13)));
        println!("  {}", command_text(h, &plan(h)));
        println!("  {}", p.dim(&format!("source: {}", installer(h).source)));
    }
    println!();
    println!(
        "{}",
        p.dim("cswap install-agent <agent> runs its command, after asking.")
    );
    Ok(())
}

/// `cswap install-agent <agent>`: show the command, ask, run it in this
/// terminal, then check the agent answers.
pub fn install_cmd(agent: &str, yes: bool, ask: impl Fn(&str) -> Result<bool>) -> Result<()> {
    let h = crate::cli::harness(agent)?;
    let plan = plan(h);
    let text = command_text(h, &plan);
    match &plan {
        Plan::Install => println!("{} is not installed. Its official installer:", h.name()),
        Plan::Update => println!(
            "{} is installed ({}). Its update command:",
            h.name(),
            version(h).unwrap_or_else(|| "version unknown".to_string())
        ),
    }
    println!("  {text}");
    println!("  source: {}", installer(h).source);
    let verb = if plan == Plan::Install {
        "Install"
    } else {
        "Update"
    };
    if !yes && !ask(&format!("{verb} {} now?", h.name()))? {
        println!("Nothing was run.");
        return Ok(());
    }
    let outcome = check(h, run(h, &plan));
    let line = outcome_text(h, &outcome);
    match outcome {
        Outcome::Failed(_) => anyhow::bail!("{line}"),
        _ => println!("{line}"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_agent_has_an_installer_from_its_vendor() {
        for h in Harness::ALL {
            let i = installer(h);
            assert!(i.unix_url.starts_with("https://"), "{}", i.unix_url);
            assert!(matches!(i.unix_shell, "bash" | "sh"), "{}", i.unix_shell);
            assert!(i.windows.starts_with("irm https://"), "{}", i.windows);
            assert!(i.source.starts_with("https://"));
            assert!(!i.update.is_empty());
        }
    }

    #[test]
    fn the_version_is_the_first_line_that_says_something() {
        assert_eq!(
            first_line("\n  2.1.3 (Claude Code)\nmore\n").as_deref(),
            Some("2.1.3 (Claude Code)")
        );
        assert_eq!(first_line("  \n"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_exit_status_is_never_masked_by_an_installed_binary_and_nonzero_version_is_ignored()
    {
        use std::os::unix::fs::PermissionsExt;
        let sb = crate::testutil::Sandbox::new();
        sb.fake_agents();
        // Claude is installed and answers `--version`, yet a failed update
        // must still report `Outcome::Failed`.
        let fail = Command::new("sh")
            .args(["-c", "exit 7"])
            .status()
            .map_err(anyhow::Error::from);
        assert_eq!(
            check(Harness::Claude, fail),
            Outcome::Failed("the installer ended with code 7".to_string())
        );
        assert!(matches!(
            check(Harness::Claude, Err(anyhow::anyhow!("boom"))),
            Outcome::Failed(msg) if msg.contains("boom")
        ));

        // A binary that prints text to stdout but exits non-zero must not
        // count as a valid version.
        let broken = sb.root().join("bin/grok");
        std::fs::create_dir_all(broken.parent().unwrap()).unwrap();
        std::fs::write(&broken, "#!/bin/sh\necho 'error: broken'\nexit 1\n").unwrap();
        std::fs::set_permissions(&broken, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(version(Harness::Grok), None);
    }
}
