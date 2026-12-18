//! Install and remove the login service the way the usage service is
//! installed (`usage::service`): a systemd user unit, which runs
//! `cswap herdr service run` once per login and starts it again if it fails.
//!
//! Linux only for now: herdr's restore of agents asleep, the default, works
//! on Linux only. Another OS adds a `platform` module with the same six
//! functions and lists itself in `SUPPORTED`.

/// Can this OS run the login service?
pub(crate) const SUPPORTED: bool = cfg!(target_os = "linux");

/// What `on` and the Settings row say where it cannot.
pub(crate) const UNSUPPORTED: &str = "the herdr login service works on Linux only for now";

use anyhow::Result;

/// What the service runs, after the program.
#[cfg(any(target_os = "linux", test))]
const ARGS: [&str; 3] = ["herdr", "service", "run"];

#[derive(Debug, Default, Clone)]
pub struct State {
    pub installed: bool,
    pub enabled: bool,
    pub notice: Option<String>,
}

pub fn state() -> Result<State> {
    platform::state()
}

/// Is its file there? Cheap enough for a screen that redraws.
pub fn installed() -> bool {
    platform::installed().unwrap_or(false)
}

// The scheduler is per OS user, as for the usage service.
fn lock_dir() -> std::path::PathBuf {
    crate::paths::home()
        .join(".cswap")
        .join("herdr-service")
        .join("install")
}

/// Install it, and start it now and at every login.
pub fn on() -> Result<()> {
    let exe = crate::update::executable()?;
    crate::fsx::with_lock(&lock_dir(), || {
        platform::on(crate::usage::service::text_path(&exe)?)
    })
}

/// Stop it and remove it. False when there was nothing to remove.
pub fn off() -> Result<bool> {
    crate::fsx::with_lock(&lock_dir(), platform::off)
}

pub fn extension_changed() -> Result<Option<bool>> {
    if !platform::installed()? {
        return Ok(None);
    }
    platform::changed().map(Some)
}

/// Bring an installed service's files up to date, for a new binary.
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

// ------------------------------------------------------------------ systemd

#[cfg(any(target_os = "linux", test))]
const SYSTEMD_UNIT: &str = "cswap-herdr.service";

/// The unit, from its quoted program and its `Environment=` lines. It is
/// wanted by `default.target`, which a login reaches with or without a
/// desktop, so a herdr window is not needed.
#[cfg(any(target_os = "linux", test))]
fn systemd_unit(exe: &str, env: &str) -> String {
    format!(
        "[Unit]\nDescription=cswap: bring herdr's agents back after a reboot, and keep their save current\n\n[Service]\nType=simple\n{env}ExecStart={exe} {}\nRestart=on-failure\nRestartSec=30\n# No save on the way out: SIGTERM ends it at once, before herdr's agents go.\nKillSignal=SIGTERM\nTimeoutStopSec=10\n\n[Install]\nWantedBy=default.target\n",
        ARGS.join(" ")
    )
}

#[cfg(any(target_os = "linux", test))]
fn systemd_render(exe: &str, vars: &[(String, String)]) -> String {
    let (exe, env) = crate::usage::service::systemd_exe_env(exe, vars);
    systemd_unit(&exe, &env)
}

#[cfg(any(target_os = "linux", test))]
fn systemd_refresh(bytes: &[u8]) -> Result<Vec<u8>> {
    let (exe, env) = crate::usage::service::recorded_systemd_service(bytes)?;
    Ok(systemd_unit(&exe, &env).into_bytes())
}

/// `systemctl`, or what `CSWAP_SYSTEMCTL` names: the tests' stand-in.
#[cfg(target_os = "linux")]
pub(crate) fn systemctl() -> String {
    std::env::var("CSWAP_SYSTEMCTL").unwrap_or_else(|_| "systemctl".into())
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use crate::usage::service::{apply_changes, output, remove, scheduler_env, ConfigChange};
    use anyhow::bail;
    use std::path::PathBuf;

    fn dir() -> PathBuf {
        crate::usage::service::systemd_dir()
    }

    fn unit() -> PathBuf {
        dir().join(SYSTEMD_UNIT)
    }

    fn wants() -> PathBuf {
        dir().join("default.target.wants").join(SYSTEMD_UNIT)
    }

    fn ctl(args: &[&str]) -> Result<std::process::Output> {
        output(&systemctl(), args)
    }

    fn ctl_checked(args: &[&str]) -> Result<()> {
        let out = ctl(args)?;
        if !out.status.success() {
            bail!(
                "systemctl {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(())
    }

    fn available() -> bool {
        ctl(&["--user", "show", "--property=Version", "--value"]).is_ok_and(|o| o.status.success())
    }

    fn reload() -> Result<()> {
        ctl_checked(&["--user", "daemon-reload"])
    }

    pub fn installed() -> Result<bool> {
        Ok(unit().try_exists()?)
    }

    pub fn state() -> Result<State> {
        let installed = installed()?;
        if !available() {
            return Ok(State {
                installed,
                enabled: installed && wants().is_symlink(),
                notice: Some(
                    "The systemd user manager is unavailable here, so nothing starts the service at login.".into(),
                ),
            });
        }
        let enabled = installed
            && ctl(&["--user", "is-enabled", SYSTEMD_UNIT])?
                .status
                .success();
        Ok(State {
            installed,
            enabled,
            notice: None,
        })
    }

    fn change() -> Result<Option<ConfigChange>> {
        ConfigChange::regenerate(unit(), systemd_refresh)
    }

    pub fn changed() -> Result<bool> {
        Ok(change()?.is_some())
    }

    pub fn refresh() -> Result<Vec<String>> {
        let done = apply_changes(change()?.into_iter().collect(), reload, reload)?;
        // A running service keeps the old program until it starts again.
        if !done.is_empty() {
            ctl_checked(&["--user", "try-restart", SYSTEMD_UNIT])?;
        }
        Ok(done)
    }

    pub fn on(exe: &str) -> Result<()> {
        if !available() {
            bail!(
                "the systemd user manager is unavailable here: start `{exe} herdr service run` at login another way"
            );
        }
        let content = systemd_render(exe, &scheduler_env()?);
        // A unit that was there may run an old program; a new one runs none.
        let existed = installed()?;
        let changes: Vec<_> = ConfigChange::read(unit(), content.into_bytes())?
            .into_iter()
            .collect();
        let changed = !apply_changes(changes, reload, reload)?.is_empty();
        if !changed {
            reload()?;
        }
        ctl_checked(&["--user", "enable", "--now", SYSTEMD_UNIT])?;
        if changed && existed {
            ctl_checked(&["--user", "try-restart", SYSTEMD_UNIT])?;
        }
        Ok(())
    }

    pub fn off() -> Result<bool> {
        let (unit, wants) = (unit(), wants());
        if ![&unit, &wants].iter().any(|p| p.symlink_metadata().is_ok()) {
            return Ok(false);
        }
        let available = available();
        let mut errors = Vec::new();
        if available {
            let out = ctl(&["--user", "stop", SYSTEMD_UNIT]);
            // systemctl uses LSB status 5 when the given unit is unknown.
            match out {
                Ok(o) if o.status.success() || o.status.code() == Some(5) => {}
                Ok(o) => errors.push(format!(
                    "systemctl --user stop {SYSTEMD_UNIT} failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                )),
                Err(e) => errors.push(format!("{e:#}")),
            }
        }
        for file in [&wants, &unit] {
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

#[cfg(not(target_os = "linux"))]
mod platform {
    use super::*;
    pub fn state() -> Result<State> {
        Ok(State::default())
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
        anyhow::bail!("{UNSUPPORTED}")
    }
    pub fn off() -> Result<bool> {
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_systemd_unit_runs_the_service_at_every_login_and_refreshes_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("cswap 100%");
        #[cfg(unix)]
        std::os::unix::fs::symlink(std::env::current_exe().unwrap(), &exe).unwrap();
        #[cfg(not(unix))]
        std::fs::write(&exe, "").unwrap();
        let exe = exe.to_str().unwrap();
        let env = [("CSWAP_HOME".into(), "/home/a b/.cswap".into())];
        let unit = systemd_render(exe, &env);
        assert!(unit.contains("\nType=simple\n"), "{unit}");
        assert!(unit.contains("Environment=\"CSWAP_HOME=/home/a b/.cswap\"\n"));
        assert!(unit.contains(&format!(
            "ExecStart=\"{}\" herdr service run\n",
            exe.replace('%', "%%")
        )));
        assert!(unit.contains("Restart=on-failure\n"));
        assert!(unit.contains("WantedBy=default.target\n"));
        // Stopping it runs nothing: no save on the way out.
        assert!(!unit.contains("ExecStop"), "{unit}");
        assert!(unit.contains("KillSignal=SIGTERM\nTimeoutStopSec=10\n"));
        assert!(!unit.contains("graphical-session"), "no window is needed");
        let stale = unit.replace("Restart=on-failure", "Restart=no");
        assert_eq!(systemd_refresh(stale.as_bytes()).unwrap(), unit.as_bytes());
    }

    /// `on` writes the unit and enables it, `off` stops it and takes away
    /// what `on` and systemd's `enable` made, through a stand-in systemctl.
    #[cfg(target_os = "linux")]
    #[test]
    fn on_installs_and_enables_the_unit_and_off_removes_it() {
        use std::os::unix::fs::PermissionsExt;
        let sandbox = crate::testutil::Sandbox::new();
        let calls = sandbox.root().join("calls");
        let fake = sandbox.root().join("systemctl");
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$*\" in *is-enabled*) exit 0 ;; esac\nexit 0\n",
                calls.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let config = sandbox.root().join("config");
        std::env::set_var("XDG_CONFIG_HOME", &config);
        std::env::set_var("CSWAP_SYSTEMCTL", &fake);
        let unit = config.join("systemd/user").join(SYSTEMD_UNIT);
        let result = (|| -> Result<()> {
            assert!(!installed());
            on()?;
            let text = std::fs::read_to_string(&unit)?;
            let exe = crate::update::executable()?;
            assert!(text.contains(&format!(
                "ExecStart=\"{}\" herdr service run",
                exe.display()
            )));
            assert!(installed());
            assert!(state()?.enabled);
            // What `systemctl enable` would have made.
            let wants = config.join("systemd/user/default.target.wants");
            std::fs::create_dir_all(&wants)?;
            std::os::unix::fs::symlink(&unit, wants.join(SYSTEMD_UNIT))?;
            assert_eq!(extension_changed()?, Some(false));
            assert!(off()?);
            assert!(!unit.exists());
            assert!(wants.join(SYSTEMD_UNIT).symlink_metadata().is_err());
            assert!(!off()?, "nothing left to remove");
            Ok(())
        })();
        std::env::remove_var("CSWAP_SYSTEMCTL");
        std::env::remove_var("XDG_CONFIG_HOME");
        result.unwrap();
        let calls = std::fs::read_to_string(&calls).unwrap();
        assert!(
            calls.contains("--user enable --now cswap-herdr.service"),
            "{calls}"
        );
        // A unit just written runs the new program already: no restart.
        assert!(!calls.contains("try-restart"), "{calls}");
        assert!(calls.contains("--user stop cswap-herdr.service"), "{calls}");
        assert!(calls.contains("--user daemon-reload"), "{calls}");
    }
}
