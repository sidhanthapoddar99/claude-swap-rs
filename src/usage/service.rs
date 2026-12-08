//! Install and query the user-level scheduler from CLI commands.

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::{Command, Output};

use super::samples;
use crate::store::Registry;

const SAMPLE_SECONDS: u64 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    On,
    Off,
    Status,
}

impl Action {
    pub fn word(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
            Self::Status => "status",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Status {
    pub installed: bool,
    pub enabled: bool,
    pub last_run: Option<DateTime<Utc>>,
    pub notice: Option<String>,
}

#[derive(Default)]
struct State {
    installed: bool,
    enabled: bool,
    notice: Option<String>,
}

pub fn status() -> Result<Status> {
    let state = platform::state()?;
    let registry = Registry::load()?;
    Ok(Status {
        installed: state.installed,
        enabled: state.enabled,
        last_run: samples::last_background(&registry.accounts)?,
        notice: state.notice,
    })
}

pub fn on() -> Result<()> {
    let exe = std::env::current_exe()?;
    crate::fsx::with_lock(&crate::paths::usage_dir().join("service"), || {
        platform::on(text_path(&exe)?)
    })
}

pub fn off() -> Result<bool> {
    crate::fsx::with_lock(&crate::paths::usage_dir().join("service"), platform::off)
}

pub fn command(action: Action, json: bool) -> Result<()> {
    match action {
        Action::On => on()?,
        Action::Off => {
            off()?;
        }
        Action::Status => {}
    }
    let s = status()?;
    if json {
        println!("{}", serde_json::to_string_pretty(&s)?);
    } else {
        println!(
            "Usage service installed: {}",
            if s.installed { "yes" } else { "no" }
        );
        println!(
            "Usage service enabled: {}",
            if s.enabled { "yes" } else { "no" }
        );
        let last = s
            .last_run
            .map_or_else(|| "no background samples yet".into(), |t| t.to_rfc3339());
        println!("Last background sample: {last}");
        if let Some(note) = s.notice {
            println!("{note}");
        }
    }
    Ok(())
}

fn text_path(path: &Path) -> Result<&str> {
    let text = path
        .to_str()
        .context("the usage service needs a Unicode path")?;
    anyhow::ensure!(
        !text.chars().any(char::is_control),
        "a usage service path contains a control character"
    );
    Ok(text)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn scheduler_env() -> Result<Vec<(String, String)>> {
    // GUI and user schedulers can start with a different PATH. The usage
    // subprocess needs to find vendor CLIs and use the same cswap store.
    let mut vars = Vec::new();
    for name in ["PATH", "CSWAP_HOME"] {
        if let Some(value) = std::env::var_os(name).filter(|s| !s.is_empty()) {
            vars.push((name.into(), text_path(Path::new(&value))?.into()));
        }
    }
    Ok(vars)
}

fn output(program: &str, args: &[&str]) -> Result<Output> {
    Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("cannot run {program}"))
}

fn checked(program: &str, args: &[&str]) -> Result<()> {
    let out = output(program, args)?;
    if !out.status.success() {
        bail!(
            "{program} {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn remove(path: &Path) -> Result<bool> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("cannot remove {}", path.display())),
    }
}

#[cfg(any(target_os = "linux", test))]
fn systemd_quote(text: &str) -> String {
    format!(
        "\"{}\"",
        text.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
    )
}

#[cfg(any(target_os = "linux", test))]
fn systemd_units(exe: &str, vars: &[(String, String)]) -> (String, String) {
    let exe = systemd_quote(&exe.replace('$', "$$"));
    let env: String = vars
        .iter()
        .map(|(name, value)| {
            format!(
                "Environment={}\n",
                systemd_quote(&format!("{name}={value}"))
            )
        })
        .collect();
    let service = format!(
        "[Unit]\nDescription=cswap usage sampler\n\n[Service]\nType=oneshot\n{env}ExecStart={exe} usage sample --quiet\n"
    );
    let minutes = SAMPLE_SECONDS / 60;
    let timer = format!(
        "[Unit]\nDescription=Sample cswap usage every five minutes\n\n[Timer]\nOnStartupSec=1min\nOnCalendar=*-*-* *:0/{minutes}:00\nAccuracySec=1s\nPersistent=true\n\n[Install]\nWantedBy=timers.target\n"
    );
    (service, timer)
}

#[cfg(any(target_os = "linux", test))]
fn cron(exe: &str, vars: &[(String, String)]) -> String {
    fn quote(s: &str) -> String {
        format!("'{}'", s.replace('\'', "'\\''").replace('%', "\\%"))
    }
    let mut line = format!("*/{} * * * * ", SAMPLE_SECONDS / 60);
    for (name, value) in vars {
        line.push_str(&format!("{name}={} ", quote(value)));
    }
    line.push_str(&format!("{} usage sample --quiet", quote(exe)));
    line
}

#[cfg(any(target_os = "macos", test))]
fn launchd_plist(exe: &str, vars: &[(String, String)]) -> String {
    fn xml(text: &str) -> String {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    }
    let env: String = vars
        .iter()
        .map(|(n, v)| format!("<key>{}</key><string>{}</string>\n", xml(n), xml(v)))
        .collect();
    let exe = xml(exe);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
<key>Label</key><string>org.cswap.usage</string>
<key>ProgramArguments</key>
<array><string>{exe}</string><string>usage</string><string>sample</string><string>--quiet</string></array>
<key>StartInterval</key><integer>{SAMPLE_SECONDS}</integer>
<key>EnvironmentVariables</key>
<dict>
{env}</dict>
</dict>
</plist>
"#
    )
}

#[cfg(any(windows, test))]
fn windows_task(exe: &str) -> [String; 11] {
    [
        "/Create".into(),
        "/SC".into(),
        "MINUTE".into(),
        "/MO".into(),
        (SAMPLE_SECONDS / 60).to_string(),
        "/TN".into(),
        "cswap-usage".into(),
        "/TR".into(),
        format!("\"{exe}\" usage sample --quiet"),
        "/IT".into(),
        "/F".into(),
    ]
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use crate::{fsx, paths};
    use std::path::PathBuf;

    const SERVICE: &str = "cswap-usage.service";
    const TIMER: &str = "cswap-usage.timer";

    fn dir() -> PathBuf {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| paths::home().join(".config"))
            .join("systemd/user")
    }

    fn available() -> bool {
        output(
            "systemctl",
            &["--user", "show", "--property=Version", "--value"],
        )
        .is_ok_and(|o| o.status.success())
    }

    fn fallback(exe: &str) -> Result<String> {
        Ok(format!(
            "The systemd user manager is unavailable. Add this line with crontab -e:\n{}",
            cron(exe, &scheduler_env()?),
        ))
    }

    pub fn state() -> Result<State> {
        let dir = dir();
        let installed = dir.join(SERVICE).is_file() && dir.join(TIMER).is_file();
        if !available() {
            let exe = std::env::current_exe()?;
            return Ok(State {
                installed,
                enabled: installed && dir.join("timers.target.wants").join(TIMER).is_symlink(),
                notice: Some(fallback(text_path(&exe)?)?),
            });
        }
        let enabled = installed
            && output("systemctl", &["--user", "is-enabled", TIMER])?
                .status
                .success();
        Ok(State {
            installed,
            enabled,
            notice: None,
        })
    }

    pub fn on(exe: &str) -> Result<()> {
        if !available() {
            bail!("{}", fallback(exe)?);
        }
        let (service, timer) = systemd_units(exe, &scheduler_env()?);
        let dir = dir();
        fsx::write_private(&dir.join(SERVICE), service.as_bytes())?;
        fsx::write_private(&dir.join(TIMER), timer.as_bytes())?;
        checked("systemctl", &["--user", "daemon-reload"])?;
        checked("systemctl", &["--user", "enable", "--now", TIMER])
    }

    pub fn off() -> Result<bool> {
        let dir = dir();
        let (service, timer) = (dir.join(SERVICE), dir.join(TIMER));
        if !service.exists() && !timer.exists() {
            return Ok(false);
        }
        let available = available();
        if available {
            if timer.exists() {
                checked("systemctl", &["--user", "disable", "--now", TIMER])?;
            }
            if service.exists() {
                checked("systemctl", &["--user", "stop", SERVICE])?;
            }
        } else {
            remove(&dir.join("timers.target.wants").join(TIMER))?;
        }
        let changed = remove(&timer)? | remove(&service)?;
        if available {
            checked("systemctl", &["--user", "daemon-reload"])?;
        }
        Ok(changed)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use crate::{fsx, paths};
    use std::path::PathBuf;

    const LABEL: &str = "org.cswap.usage";

    fn plist() -> PathBuf {
        paths::home()
            .join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist"))
    }

    fn domains() -> [String; 2] {
        // SAFETY: getuid only returns the current process's user ID.
        let uid = unsafe { libc::getuid() };
        [format!("gui/{uid}"), format!("user/{uid}")]
    }

    fn loaded(domain: &str) -> Result<bool> {
        Ok(
            output("launchctl", &["print", &format!("{domain}/{LABEL}")])?
                .status
                .success(),
        )
    }

    pub fn state() -> Result<State> {
        let installed = plist().is_file();
        let [gui, user] = domains();
        let enabled = installed && (loaded(&gui)? || loaded(&user)?);
        Ok(State {
            installed,
            enabled,
            notice: None,
        })
    }

    pub fn on(exe: &str) -> Result<()> {
        let [gui, user] = domains();
        let domain = if output("launchctl", &["print", &gui])?.status.success() {
            gui
        } else {
            user
        };
        let plist = plist();
        fsx::write_private(&plist, launchd_plist(exe, &scheduler_env()?).as_bytes())?;
        for domain in domains() {
            if loaded(&domain)? {
                checked("launchctl", &["bootout", &format!("{domain}/{LABEL}")])?;
            }
        }
        checked("launchctl", &["enable", &format!("{domain}/{LABEL}")])?;
        checked("launchctl", &["bootstrap", &domain, text_path(&plist)?])
    }

    pub fn off() -> Result<bool> {
        let mut changed = false;
        for domain in domains() {
            if loaded(&domain)? {
                checked("launchctl", &["bootout", &format!("{domain}/{LABEL}")])?;
                changed = true;
            }
        }
        Ok(remove(&plist())? || changed)
    }
}

#[cfg(windows)]
mod platform {
    use super::*;

    const NAME: &str = "cswap-usage";

    pub fn state() -> Result<State> {
        let out = output("schtasks", &["/Query", "/TN", NAME, "/XML"])?;
        if out.status.success() {
            let xml = String::from_utf8_lossy(&out.stdout);
            let xml = xml.replace('\0', "");
            let enabled = !xml.contains("<Enabled>false</Enabled>");
            return Ok(State {
                installed: true,
                enabled,
                notice: None,
            });
        }
        // Check the inventory to distinguish an absent task from an error
        // querying an existing task without relying on localized error text.
        let inventory = output("schtasks", &["/Query", "/FO", "CSV", "/NH"])?;
        let named = String::from_utf8_lossy(&inventory.stdout)
            .lines()
            .any(|line| line.to_ascii_lowercase().starts_with("\"\\cswap-usage\","));
        if !inventory.status.success() || named {
            bail!(
                "cannot query the usage task: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(State::default())
    }

    pub fn on(exe: &str) -> Result<()> {
        let args = windows_task(exe);
        let args: Vec<_> = args.iter().map(String::as_str).collect();
        checked("schtasks", &args)
    }

    pub fn off() -> Result<bool> {
        if !state()?.installed {
            return Ok(false);
        }
        checked("schtasks", &["/Delete", "/TN", NAME, "/F"])?;
        Ok(true)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod platform {
    use super::*;
    pub fn state() -> Result<State> {
        Ok(State {
            notice: Some("No usage scheduler is available for this OS.".into()),
            ..State::default()
        })
    }
    pub fn on(_: &str) -> Result<()> {
        bail!("no usage scheduler is available for this OS")
    }
    pub fn off() -> Result<bool> {
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_systemd_units_and_cron_preserve_paths() {
        let exe = "/home/space and 'quote'/cswap%";
        let env = [("CSWAP_HOME".into(), "/home/work data".into())];
        let (service, timer) = systemd_units(exe, &env);
        assert!(service.contains("Environment=\"CSWAP_HOME=/home/work data\""));
        assert!(
            service.contains("ExecStart=\"/home/space and 'quote'/cswap%%\" usage sample --quiet")
        );
        assert!(timer.contains("OnCalendar=*-*-* *:0/5:00"));
        assert!(timer.contains("WantedBy=timers.target"));
        assert_eq!(cron(exe, &env), "*/5 * * * * CSWAP_HOME='/home/work data' '/home/space and '\\''quote'\\''/cswap\\%' usage sample --quiet");
    }

    #[test]
    fn usage_launchd_escapes_xml_and_sets_a_five_minute_interval() {
        let plist = launchd_plist("/spaces & <symbols>/cswap", &[]);
        assert!(plist.contains("<string>/spaces &amp; &lt;symbols&gt;/cswap</string>"));
        assert!(plist.contains("<key>StartInterval</key><integer>300</integer>"));
        assert!(plist.contains("<string>--quiet</string>"));
    }

    #[test]
    fn usage_windows_task_quotes_the_executable_as_one_action() {
        let args = windows_task(r"C:\Program Files\cswap.exe");
        assert_eq!(
            &args[..7],
            ["/Create", "/SC", "MINUTE", "/MO", "5", "/TN", "cswap-usage"]
        );
        assert_eq!(
            args[8],
            r#""C:\Program Files\cswap.exe" usage sample --quiet"#
        );
    }
}
