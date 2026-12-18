//! Is this machine going down? While it shuts down or reboots, herdr's
//! agents end one by one, and a save written then would list fewer of them
//! than ran: the next boot would restore only those. So the login service
//! writes no save, and starts no restore, from the moment the shutdown is
//! announced. A probe that cannot be asked says no: the save goes on, as it
//! did before this guard.

/// The machine is shutting down or rebooting, or this login is ending.
pub(crate) fn going_down() -> bool {
    platform::going_down()
}

#[cfg(target_os = "linux")]
mod platform {
    use crate::usage::service::output;

    /// `busctl`, or what `CSWAP_BUSCTL` names: the tests' stand-in.
    fn busctl() -> String {
        std::env::var("CSWAP_BUSCTL").unwrap_or_else(|_| "busctl".into())
    }

    fn says(program: &str, args: &[&str], word: &str) -> bool {
        // `is-system-running` exits non-zero for states other than
        // "running", "stopping" among them: only what it prints counts.
        output(program, args).is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == word)
    }

    pub fn going_down() -> bool {
        // logind sets this as soon as a shutdown or reboot is asked for,
        // before systemd stops anything: what ~/.local/bin/herdr-agents
        // checked too.
        says(
            &busctl(),
            &[
                "get-property",
                "org.freedesktop.login1",
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
                "PreparingForShutdown",
            ],
            "b true",
        )
        // The system manager stops units; the user manager stops this
        // login's units, herdr's among them, at a shutdown or a logout.
        || says(&super::super::unit::systemctl(), &["is-system-running"], "stopping")
        || says(
            &super::super::unit::systemctl(),
            &["--user", "is-system-running"],
            "stopping",
        )
    }
}

// macOS has no property as cheap to read: launchd sends SIGTERM to the
// service at logout and shutdown, which ends it at once, before it can save.
// Windows ends the task with the session in the same way. A probe there
// would need a dependency cswap does not have (GetSystemMetrics with
// SM_SHUTTINGDOWN); it is left out.
#[cfg(not(target_os = "linux"))]
mod platform {
    pub fn going_down() -> bool {
        false
    }
}
