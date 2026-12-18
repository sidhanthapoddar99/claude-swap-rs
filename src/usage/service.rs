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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_warning: Option<String>,
}

#[derive(Default)]
struct State {
    installed: bool,
    enabled: bool,
    notice: Option<String>,
}

pub fn enabled() -> Result<bool> {
    Ok(platform::state()?.enabled)
}

pub fn status() -> Result<Status> {
    let state = platform::state()?;
    let history =
        Registry::load().and_then(|registry| samples::last_background(&registry.accounts));
    let (last_run, history_warning) = match history {
        Ok((time, 0)) => (time, None),
        Ok((time, count)) => (
            time,
            Some(format!("Skipped {count} invalid quota sample lines.")),
        ),
        Err(e) => (
            None,
            Some(format!("Could not read background sample history: {e:#}")),
        ),
    };
    Ok(Status {
        installed: state.installed,
        enabled: state.enabled,
        last_run,
        notice: state.notice,
        history_warning,
    })
}

// The scheduler is per OS user. Use the same lock from every CSWAP_HOME.
fn lock_dir() -> std::path::PathBuf {
    crate::paths::home()
        .join(".cswap")
        .join("usage")
        .join("service")
}

pub fn on() -> Result<()> {
    let exe = crate::update::executable()?;
    crate::fsx::with_lock(&lock_dir(), || platform::on(text_path(&exe)?))
}

pub fn extension_changed() -> Result<Option<bool>> {
    if !platform::installed()? {
        return Ok(None);
    }
    platform::changed().map(Some)
}

/// Refresh the files of an existing scheduler without turning it on or off.
pub fn refresh() -> Result<Option<Vec<String>>> {
    if !platform::installed()? {
        return Ok(None);
    }
    crate::fsx::with_lock(&lock_dir(), || {
        if !platform::installed()? {
            return Ok(None);
        }
        platform::refresh().map(Some)
    })
}

pub fn off() -> Result<bool> {
    crate::fsx::with_lock(&lock_dir(), platform::off)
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
        for note in s.notice.into_iter().chain(s.history_warning) {
            println!("{note}");
        }
    }
    Ok(())
}

pub(crate) fn text_path(path: &Path) -> Result<&str> {
    let text = path
        .to_str()
        .context("a background service needs a Unicode path")?;
    anyhow::ensure!(
        !text.chars().any(char::is_control),
        "a background service path contains a control character"
    );
    Ok(text)
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(crate) fn scheduler_env() -> Result<Vec<(String, String)>> {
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

pub(crate) fn output(program: &str, args: &[&str]) -> Result<Output> {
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

#[cfg(any(target_os = "linux", target_os = "macos", windows, test))]
pub(crate) fn remove(path: &Path) -> Result<bool> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("cannot remove {}", path.display())),
    }
}

#[cfg(any(target_os = "macos", windows, test))]
fn unregister_with_launcher(path: &Path, unregister: impl FnOnce() -> Result<()>) -> Result<bool> {
    if !path.try_exists()? {
        return Ok(false);
    }
    unregister()?;
    remove(path)
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(crate) struct ConfigChange {
    path: std::path::PathBuf,
    before: Option<Vec<u8>>,
    after: Vec<u8>,
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
impl ConfigChange {
    pub(crate) fn read(path: std::path::PathBuf, after: Vec<u8>) -> Result<Option<Self>> {
        let before = match std::fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
        };
        Ok(Self::compare(path, before, after))
    }

    pub(crate) fn regenerate(
        path: std::path::PathBuf,
        render: impl FnOnce(&[u8]) -> Result<Vec<u8>>,
    ) -> Result<Option<Self>> {
        let before = std::fs::read(&path)
            .with_context(|| format!("cannot read {}; run cswap setup", path.display()))?;
        let after = render(&before)
            .with_context(|| format!("cannot refresh {}; run cswap setup", path.display()))?;
        Ok(Self::compare(path, Some(before), after))
    }

    fn compare(path: std::path::PathBuf, before: Option<Vec<u8>>, after: Vec<u8>) -> Option<Self> {
        (before.as_deref() != Some(after.as_slice())).then_some(Self {
            path,
            before,
            after,
        })
    }

    fn write(&self) -> Result<()> {
        crate::fsx::write_private(&self.path, &self.after)
    }

    fn restore(&self) -> Result<()> {
        match &self.before {
            Some(bytes) => crate::fsx::write_private(&self.path, bytes),
            None => remove(&self.path).map(|_| ()),
        }
    }
}

/// Restore the old files if writing or reloading fails so a retry can
/// detect the same changes and the scheduler can still use its prior files.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(crate) fn apply_changes(
    changes: Vec<ConfigChange>,
    reload: impl FnOnce() -> Result<()>,
    restore_scheduler: impl FnOnce() -> Result<()>,
) -> Result<Vec<String>> {
    let mut applied = Vec::new();
    let mut reloading = false;
    let result: Result<()> = (|| {
        for change in &changes {
            change.write()?;
            applied.push(change);
        }
        if !changes.is_empty() {
            reloading = true;
            reload()?;
        }
        Ok(())
    })();
    if let Err(err) = result {
        let mut errors = vec![format!("{err:#}")];
        for change in applied.into_iter().rev() {
            if let Err(e) = change.restore() {
                errors.push(format!(
                    "could not restore {}: {e:#}",
                    change.path.display()
                ));
            }
        }
        if reloading {
            if let Err(e) = restore_scheduler() {
                errors.push(format!("could not reload the previous config: {e:#}"));
            }
        }
        bail!("{}", errors.join("; "));
    }
    Ok(changes
        .iter()
        .map(|c| crate::paths::tilde(&c.path))
        .collect())
}

#[cfg(any(target_os = "linux", target_os = "macos", windows, test))]
fn check_recorded_exe(exe: &str) -> Result<()> {
    let path = Path::new(exe);
    anyhow::ensure!(
        path.is_absolute(),
        "the recorded executable path is not absolute"
    );
    let metadata = std::fs::metadata(path)
        .with_context(|| format!("the recorded executable {exe} is unavailable"))?;
    anyhow::ensure!(
        crate::platform::is_program(&metadata),
        "{exe} is not executable"
    );
    Ok(())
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
    let (exe, env) = systemd_exe_env(exe, vars);
    (systemd_service(&exe, &env), systemd_timer())
}

/// The quoted `ExecStart` program and the `Environment=` lines of a unit.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn systemd_exe_env(exe: &str, vars: &[(String, String)]) -> (String, String) {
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
    (exe, env)
}

#[cfg(any(target_os = "linux", test))]
fn systemd_service(exe: &str, env: &str) -> String {
    format!(
        "[Unit]\nDescription=cswap usage sampler\n\n[Service]\nType=oneshot\n{env}ExecStart={exe} usage sample --quiet\n"
    )
}

#[cfg(any(target_os = "linux", test))]
fn systemd_timer() -> String {
    let minutes = SAMPLE_SECONDS / 60;
    format!(
        "[Unit]\nDescription=Sample cswap usage every five minutes\n\n[Timer]\nOnStartupSec=1min\nOnCalendar=*-*-* *:0/{minutes}:00\nPersistent=true\n\n[Install]\nWantedBy=timers.target\n"
    )
}

#[cfg(any(target_os = "linux", test))]
fn refresh_systemd_service(bytes: &[u8]) -> Result<Vec<u8>> {
    let (exe, env) = recorded_systemd_service(bytes)?;
    Ok(systemd_service(&exe, &env).into_bytes())
}

/// The quoted program of `ExecStart` and the `Environment=` lines of a unit
/// cswap wrote, after checking that the program is still there.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn recorded_systemd_service(bytes: &[u8]) -> Result<(String, String)> {
    let text = std::str::from_utf8(bytes)?;
    let (_, section) = text
        .split_once("[Service]")
        .context("missing [Service] section")?;
    let lines = section
        .lines()
        .map(str::trim)
        .take_while(|line| !line.starts_with('['));
    let mut exe = None;
    let mut env = String::new();
    for line in lines {
        if let Some(start) = line.strip_prefix("ExecStart=") {
            anyhow::ensure!(exe.is_none(), "multiple ExecStart entries");
            exe = Some(start);
        } else if line.starts_with("Environment=") {
            anyhow::ensure!(!line.ends_with('\\'), "multiline Environment entry");
            env.push_str(line);
            env.push('\n');
        }
    }
    let start = exe.context("missing ExecStart entry")?;
    let quoted = start
        .strip_prefix('"')
        .context("expected a quoted executable in ExecStart")?;
    let mut decoded = String::new();
    let mut chars = quoted.char_indices();
    while let Some((index, ch)) = chars.next() {
        match ch {
            '"' => {
                check_recorded_exe(&decoded)?;
                return Ok((start[..index + 2].to_string(), env));
            }
            '\\' | '%' | '$' => {
                let (_, escaped) = chars.next().context("incomplete escape in ExecStart")?;
                anyhow::ensure!(
                    ch == escaped || (ch == '\\' && escaped == '"'),
                    "unsupported escape in ExecStart"
                );
                decoded.push(escaped);
            }
            _ => decoded.push(ch),
        }
    }
    bail!("missing closing quote in ExecStart")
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
    launchd_template(&xml(exe), &env)
}

#[cfg(any(target_os = "macos", test))]
fn launchd_template(exe: &str, env: &str) -> String {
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

#[cfg(any(target_os = "macos", windows, test))]
fn decode_xml(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(any(target_os = "macos", test))]
fn refresh_launchd_plist(bytes: &[u8]) -> Result<Vec<u8>> {
    let text = std::str::from_utf8(bytes)?;
    let (exe, _) = text
        .split_once("<key>ProgramArguments</key>")
        .and_then(|(_, args)| args.trim_start().strip_prefix("<array>"))
        .and_then(|args| args.trim_start().strip_prefix("<string>"))
        .and_then(|args| args.split_once("</string>"))
        .context("missing program path in ProgramArguments")?;
    check_recorded_exe(&decode_xml(exe))?;
    let (env, _) = text
        .split_once("<key>EnvironmentVariables</key>")
        .and_then(|(_, dict)| dict.trim_start().strip_prefix("<dict>\n"))
        .and_then(|dict| dict.split_once("</dict>"))
        .context("missing EnvironmentVariables dictionary")?;
    Ok(launchd_template(exe, env).into_bytes())
}

#[cfg(any(windows, test))]
fn windows_script(exe: &str, vars: &[(String, String)]) -> Vec<u8> {
    let literal = |value: &str| {
        serde_json::to_string(value)
            .expect("strings are serializable")
            .replace('\u{2028}', r"\u2028")
            .replace('\u{2029}', r"\u2029")
    };
    let env: String = vars
        .iter()
        .map(|(name, value)| format!("env({}) = {};\n", literal(name), literal(value)))
        .collect();
    windows_template(&literal(exe), &env)
}

#[cfg(any(windows, test))]
fn windows_template(exe: &str, env: &str) -> Vec<u8> {
    let script = format!(
        "var shell = WScript.CreateObject(\"WScript.Shell\");\nvar env = shell.Environment(\"PROCESS\");\n{env}env(\"CSWAP_SCHEDULED_EXE\") = {exe};\nWScript.Quit(shell.Run(\"\\\"%CSWAP_SCHEDULED_EXE%\\\" usage sample --quiet\", 0, true));\n"
    );
    std::iter::once(0xfeff_u16)
        .chain(script.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[cfg(any(windows, test))]
fn refresh_windows_launcher(bytes: &[u8]) -> Result<Vec<u8>> {
    let (words, rest) = bytes.as_chunks::<2>();
    anyhow::ensure!(
        rest.is_empty() && words.first() == Some(&[0xff, 0xfe]),
        "launcher is not UTF-16 LE"
    );
    let units: Vec<_> = words[1..].iter().copied().map(u16::from_le_bytes).collect();
    let text = String::from_utf16(&units)?;
    let mut exe = None;
    let mut env = String::new();
    for line in text.lines() {
        if let Some(value) = line.strip_prefix(r#"env("CSWAP_SCHEDULED_EXE") = "#) {
            anyhow::ensure!(exe.is_none(), "multiple launcher executable paths");
            exe = value.strip_suffix(';');
            anyhow::ensure!(exe.is_some(), "invalid launcher executable path");
        } else if line.starts_with("env(") {
            env.push_str(line);
            env.push('\n');
        }
    }
    let exe = exe.context("missing launcher executable path")?;
    check_recorded_exe(&serde_json::from_str::<String>(exe)?)?;
    Ok(windows_template(exe, &env))
}

#[cfg(any(windows, test))]
fn decode_task_xml(bytes: &[u8]) -> Result<String> {
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.get(1) == Some(&0) {
        let (words, rest) = bytes.as_chunks::<2>();
        anyhow::ensure!(rest.is_empty(), "invalid task XML encoding");
        let words = words.strip_prefix(&[[0xff, 0xfe]]).unwrap_or(words);
        let units: Vec<_> = words.iter().copied().map(u16::from_le_bytes).collect();
        return Ok(String::from_utf16(&units)?);
    }
    Ok(std::str::from_utf8(bytes)?.to_owned())
}

#[cfg(any(windows, test))]
fn task_launcher(xml: &str) -> Result<std::path::PathBuf> {
    let (args, _) = xml
        .split_once("<Arguments>")
        .and_then(|(_, args)| args.split_once("</Arguments>"))
        .context("missing task arguments")?;
    let args = decode_xml(args);
    let path = args
        .trim()
        .strip_prefix(r#"//B //Nologo ""#)
        .and_then(|arg| arg.strip_suffix('"'))
        .context("unexpected task arguments")?;
    let path = std::path::PathBuf::from(path);
    anyhow::ensure!(
        path.is_absolute() && path.file_name().is_some_and(|name| name == "run-usage.js"),
        "unexpected task launcher path"
    );
    Ok(path)
}

#[cfg(any(windows, test))]
fn windows_task(host: &str, script: &str) -> [String; 11] {
    [
        "/Create".into(),
        "/SC".into(),
        "MINUTE".into(),
        "/MO".into(),
        (SAMPLE_SECONDS / 60).to_string(),
        "/TN".into(),
        "cswap-usage".into(),
        "/TR".into(),
        format!(r#""{host}" //B //Nologo "{script}""#),
        "/IT".into(),
        "/F".into(),
    ]
}

/// Where systemd looks for a user's own units.
#[cfg(target_os = "linux")]
pub(crate) fn systemd_dir() -> std::path::PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| crate::paths::home().join(".config"))
        .join("systemd/user")
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::path::PathBuf;

    const SERVICE: &str = "cswap-usage.service";
    const TIMER: &str = "cswap-usage.timer";

    fn dir() -> PathBuf {
        systemd_dir()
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

    pub fn installed() -> Result<bool> {
        let dir = dir();
        Ok(dir.join(SERVICE).try_exists()? && dir.join(TIMER).try_exists()?)
    }

    pub fn state() -> Result<State> {
        let dir = dir();
        let installed = installed()?;
        if !available() {
            let exe = crate::update::executable()?;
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

    fn changes() -> Result<Vec<ConfigChange>> {
        let dir = dir();
        let mut changes = Vec::new();
        changes.extend(ConfigChange::regenerate(
            dir.join(SERVICE),
            refresh_systemd_service,
        )?);
        changes.extend(ConfigChange::read(
            dir.join(TIMER),
            systemd_timer().into_bytes(),
        )?);
        Ok(changes)
    }

    fn reload() -> Result<()> {
        checked("systemctl", &["--user", "daemon-reload"])
    }

    pub fn changed() -> Result<bool> {
        Ok(!changes()?.is_empty())
    }

    pub fn refresh() -> Result<Vec<String>> {
        apply_changes(changes()?, reload, reload)
    }

    pub fn on(exe: &str) -> Result<()> {
        if !available() {
            bail!("{}", fallback(exe)?);
        }
        let dir = dir();
        let (service, timer) = systemd_units(exe, &scheduler_env()?);
        let mut changes = Vec::new();
        changes.extend(ConfigChange::read(dir.join(SERVICE), service.into_bytes())?);
        changes.extend(ConfigChange::read(dir.join(TIMER), timer.into_bytes())?);
        if apply_changes(changes, reload, reload)?.is_empty() {
            reload()?;
        }
        checked("systemctl", &["--user", "enable", "--now", TIMER])
    }

    fn stop(args: &[&str]) -> Result<()> {
        let response = output("systemctl", args)?;
        // systemctl uses LSB status 5 when the given unit is unknown.
        if !response.status.success() && response.status.code() != Some(5) {
            bail!(
                "systemctl {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&response.stderr).trim()
            );
        }
        Ok(())
    }

    pub fn off() -> Result<bool> {
        let dir = dir();
        let (service, timer) = (dir.join(SERVICE), dir.join(TIMER));
        let wants = dir.join("timers.target.wants").join(TIMER);
        if ![&service, &timer, &wants]
            .iter()
            .any(|p| p.symlink_metadata().is_ok())
        {
            return Ok(false);
        }
        let available = available();
        let mut errors = Vec::new();
        // Stop live units when present, then clear the files this command owns
        // even if a partial installation left the manager without a unit.
        if available {
            for unit in [TIMER, SERVICE] {
                if let Err(e) = stop(&["--user", "stop", unit]) {
                    errors.push(format!("{e:#}"));
                }
            }
        }
        for file in [&wants, &timer, &service] {
            if let Err(e) = remove(file) {
                errors.push(format!("{e:#}"));
            }
        }
        if available {
            if let Err(e) = reload() {
                errors.push(format!("{e:#}"));
            }
        }
        if !errors.is_empty() {
            bail!("{}", errors.join("\n"));
        }
        Ok(true)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use crate::paths;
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

    pub fn installed() -> Result<bool> {
        Ok(plist().try_exists()?)
    }

    fn loaded_domain() -> Result<Option<String>> {
        for domain in domains() {
            if loaded(&domain)? {
                return Ok(Some(domain));
            }
        }
        Ok(None)
    }

    pub fn state() -> Result<State> {
        let installed = installed()?;
        let enabled = installed && loaded_domain()?.is_some();
        Ok(State {
            installed,
            enabled,
            notice: None,
        })
    }

    fn change() -> Result<Option<ConfigChange>> {
        ConfigChange::regenerate(plist(), refresh_launchd_plist)
    }

    // launchctl can acknowledge bootout before launchd finishes teardown.
    fn bootstrap(domain: &str) -> Result<()> {
        let plist = plist();
        let args = ["bootstrap", domain, text_path(&plist)?];
        for _ in 0..4 {
            if checked("launchctl", &args).is_ok() {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(75));
        }
        checked("launchctl", &args)
    }

    fn bootout(domain: &str) -> Result<()> {
        checked("launchctl", &["bootout", &format!("{domain}/{LABEL}")])
    }

    pub fn changed() -> Result<bool> {
        Ok(change()?.is_some())
    }

    pub fn refresh() -> Result<Vec<String>> {
        let Some(change) = change()? else {
            return Ok(Vec::new());
        };
        let domain = loaded_domain()?;
        apply_changes(
            vec![change],
            || {
                if let Some(domain) = &domain {
                    bootout(domain)?;
                    bootstrap(domain)?;
                }
                Ok(())
            },
            || {
                if let Some(domain) = &domain {
                    if !loaded(domain)? {
                        bootstrap(domain)?;
                    }
                }
                Ok(())
            },
        )
    }

    pub fn on(exe: &str) -> Result<()> {
        let [gui, user] = domains();
        let domain = if output("launchctl", &["print", &gui])?.status.success() {
            gui
        } else {
            user
        };
        if let Some(change) =
            ConfigChange::read(plist(), launchd_plist(exe, &scheduler_env()?).into_bytes())?
        {
            change.write()?;
        }
        for domain in domains() {
            if loaded(&domain)? {
                bootout(&domain)?;
            }
        }
        checked("launchctl", &["enable", &format!("{domain}/{LABEL}")])?;
        bootstrap(&domain)
    }

    pub fn off() -> Result<bool> {
        unregister_with_launcher(&plist(), || {
            for domain in domains() {
                if loaded(&domain)? {
                    bootout(&domain)?;
                }
            }
            Ok(())
        })
    }
}

#[cfg(windows)]
mod platform {
    use super::*;

    const NAME: &str = "cswap-usage";

    fn task_xml() -> Result<Option<String>> {
        let out = output("schtasks", &["/Query", "/TN", NAME, "/XML"])?;
        if out.status.success() {
            return Ok(Some(decode_task_xml(&out.stdout)?));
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
        Ok(None)
    }

    pub fn state() -> Result<State> {
        Ok(task_xml()?.map_or_else(State::default, |xml| State {
            installed: true,
            enabled: !xml.contains("<Enabled>false</Enabled>"),
            notice: None,
        }))
    }

    fn launcher() -> std::path::PathBuf {
        crate::paths::usage_dir()
            .join("service")
            .join("run-usage.js")
    }

    pub fn lock_dir() -> std::path::PathBuf {
        crate::paths::home()
            .join(".cswap")
            .join("usage")
            .join("service")
    }

    fn installed_launcher() -> Result<Option<std::path::PathBuf>> {
        let Some(xml) = task_xml()? else {
            return Ok(None);
        };
        let launcher = task_launcher(&xml)
            .context("cannot read the registered usage launcher; run cswap setup")?;
        anyhow::ensure!(
            launcher.is_file(),
            "the usage launcher {} is unavailable; run cswap setup",
            launcher.display()
        );
        Ok(Some(launcher))
    }

    pub fn installed() -> Result<bool> {
        Ok(installed_launcher()?.is_some())
    }

    fn change() -> Result<Option<ConfigChange>> {
        let Some(launcher) = installed_launcher()? else {
            return Ok(None);
        };
        ConfigChange::regenerate(launcher, refresh_windows_launcher)
    }

    pub fn changed() -> Result<bool> {
        Ok(change()?.is_some())
    }

    pub fn refresh() -> Result<Vec<String>> {
        // The registered task already runs this launcher.
        apply_changes(change()?.into_iter().collect(), || Ok(()), || Ok(()))
    }

    pub fn on(exe: &str) -> Result<()> {
        let windows = std::env::var_os("SystemRoot").context("SystemRoot is missing")?;
        let host = Path::new(&windows).join("System32").join("wscript.exe");
        anyhow::ensure!(host.is_file(), "Windows Script Host is unavailable");
        let launcher = std::path::absolute(launcher())?;
        let args = windows_task(text_path(&host)?, text_path(&launcher)?);
        if let Some(change) = ConfigChange::read(launcher, windows_script(exe, &scheduler_env()?))?
        {
            change.write()?;
        }
        let args: Vec<_> = args.iter().map(String::as_str).collect();
        checked("schtasks", &args)
    }

    pub fn off() -> Result<bool> {
        // The launcher is written before registering the task. In its absence
        // a fresh install never registered a task.
        unregister_with_launcher(&launcher(), || {
            if state()?.installed {
                checked("schtasks", &["/Delete", "/TN", NAME, "/F"])?;
            }
            Ok(())
        })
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
    pub fn installed() -> Result<bool> {
        Ok(false)
    }
    pub fn changed() -> Result<bool> {
        Ok(false)
    }
    pub fn refresh() -> Result<Vec<String>> {
        Ok(Vec::new())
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
    fn refreshes_all_scheduler_formats_with_recorded_paths_and_environment() {
        let dir = tempfile::tempdir().unwrap();
        let name = if cfg!(windows) {
            "cswap & $%.exe"
        } else {
            r#"cswap & "$%\"#
        };
        let exe = dir.path().join(name);
        #[cfg(unix)]
        std::os::unix::fs::symlink(std::env::current_exe().unwrap(), &exe).unwrap();
        #[cfg(not(unix))]
        std::fs::write(&exe, "").unwrap();
        let exe = exe.to_str().unwrap();
        let env = [
            ("PATH".into(), r#"path & ""$%"#.into()),
            ("CSWAP_HOME".into(), "store & path".into()),
        ];

        let (service, _) = systemd_units(exe, &env);
        let stale = service.replace("Description=cswap", "Description=old cswap");
        assert_eq!(
            refresh_systemd_service(stale.as_bytes()).unwrap(),
            service.as_bytes()
        );

        let plist = launchd_plist(exe, &env);
        let stale = plist.replace("<integer>300</integer>", "<integer>60</integer>");
        assert_eq!(
            refresh_launchd_plist(stale.as_bytes()).unwrap(),
            plist.as_bytes()
        );

        let launcher = windows_script(exe, &env);
        let stale: Vec<_> = "\u{feff}old prologue\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .chain(launcher.iter().copied().skip(2))
            .collect();
        assert_eq!(refresh_windows_launcher(&stale).unwrap(), launcher);
    }

    #[test]
    fn finds_the_registered_windows_launcher_in_unicode_task_xml() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = dir.path().join("store & usage").join("run-usage.js");
        let path = launcher.to_str().unwrap().replace('&', "&amp;");
        let text =
            format!("\u{feff}<Task><Arguments>//B //Nologo &quot;{path}&quot;</Arguments></Task>");
        let xml: Vec<_> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(
            task_launcher(&decode_task_xml(&xml).unwrap()).unwrap(),
            launcher
        );
    }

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
        assert!(!timer.contains("AccuracySec"));
        assert_eq!(cron(exe, &env), "*/5 * * * * CSWAP_HOME='/home/work data' '/home/space and '\\''quote'\\''/cswap\\%' usage sample --quiet");
    }

    #[test]
    fn usage_service_never_queries_a_scheduler_without_its_launcher() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("launcher");
        assert!(!unregister_with_launcher(&missing, || panic!("scheduler invoked")).unwrap());
        std::fs::write(&missing, "").unwrap();
        assert!(unregister_with_launcher(&missing, || bail!("scheduler busy")).is_err());
        assert!(missing.is_file());
        assert!(unregister_with_launcher(&missing, || Ok(())).unwrap());
        assert!(!missing.exists());
    }

    #[test]
    fn usage_launchd_escapes_xml_and_sets_a_five_minute_interval() {
        let plist = launchd_plist("/spaces & <symbols>/cswap", &[]);
        assert!(plist.contains("<string>/spaces &amp; &lt;symbols&gt;/cswap</string>"));
        assert!(plist.contains("<key>StartInterval</key><integer>300</integer>"));
        assert!(plist.contains("<string>--quiet</string>"));
    }

    #[test]
    fn usage_windows_task_runs_a_hidden_launcher_with_the_configured_environment() {
        let args = windows_task(
            r"C:\Windows\System32\wscript.exe",
            r"C:\Work path\run-usage.js",
        );
        assert_eq!(
            &args[..7],
            ["/Create", "/SC", "MINUTE", "/MO", "5", "/TN", "cswap-usage"]
        );
        assert_eq!(
            args[8],
            r#""C:\Windows\System32\wscript.exe" //B //Nologo "C:\Work path\run-usage.js""#
        );
        let vars = [
            ("CSWAP_HOME".into(), r"C:\a path\配額".into()),
            ("PATH".into(), r"C:\bin".into()),
        ];
        let bytes = windows_script(r"C:\Program Files\cswap.exe", &vars);
        let words: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        assert_eq!(words[0], 0xfeff);
        let script = String::from_utf16(&words[1..]).unwrap();
        assert!(script.contains(r#"env("CSWAP_HOME") = "C:\\a path\\配額";"#));
        assert!(script.contains(r#"env("PATH") = "C:\\bin";"#));
        assert!(script.contains(r#"env("CSWAP_SCHEDULED_EXE") = "C:\\Program Files\\cswap.exe";"#));
        assert!(script
            .contains(r#"shell.Run("\"%CSWAP_SCHEDULED_EXE%\" usage sample --quiet", 0, true)"#));
    }
}
