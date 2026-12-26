//! The few things that differ between Unix and Windows: becoming another
//! program, links, file permissions and asking whether a process is alive.

use anyhow::{Context, Result};
use std::path::Path;
use std::process::{Command, ExitStatus};

/// Become `cmd`. On Unix the process image is replaced, so the agent gets the
/// terminal, the signals and the pid as if cswap had never been there. Windows
/// has no such call: cswap starts the agent, waits and leaves with its code.
pub fn become_program(mut cmd: Command) -> Result<std::convert::Infallible> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = cmd.exec();
        Err(err).with_context(|| format!("cannot run {name}"))
    }
    #[cfg(not(unix))]
    {
        let status = cmd.status().with_context(|| format!("cannot run {name}"))?;
        std::process::exit(status.code().unwrap_or(1));
    }
}

/// What a bounded run printed, and whether it exited with success.
#[derive(Debug, Clone, Default)]
pub struct Ran {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Why a bounded run gave no output.
#[derive(Debug)]
pub enum RunError {
    /// The program could not be started.
    Start(std::io::Error),
    /// It was still running at the limit and was killed.
    TimedOut,
    /// Waiting for it failed.
    Wait(std::io::Error),
}

/// The value `BROWSER` gets in an unattended run: a program that opens
/// nothing, so an opener that honours `BROWSER` (xdg-open without a desktop,
/// `sensible-browser`) does nothing either.
#[cfg(unix)]
pub const NO_BROWSER: &str = "true";

/// Make `cmd` unable to ask the person anything, so it can run with nobody
/// watching: no stdin, no terminal and no browser.
///
/// An agent that finds its login missing or dead starts an interactive sign-in
/// when it can reach a person. agy's print mode does exactly that: it opens
/// the Google sign-in page in the browser and waits on the terminal for a
/// pasted code, unless it has no controlling terminal ("not logged in and no
/// controlling terminal; cannot complete interactive login"). A closed stdin
/// is not enough, because a child still reaches the terminal through
/// `/dev/tty`. So, on Unix, the child starts a new session (`setsid`) and has
/// no controlling terminal at all, `BROWSER` names a program that opens
/// nothing, and the display variables a desktop opener needs are removed. On
/// Windows the child gets a hidden console of its own instead of the
/// person's. That is weaker: Windows has no `BROWSER` or display to take
/// away, so an agent that opens the browser without checking for a console
/// (through `ShellExecute`) still can. agy's behaviour there is unverified.
pub fn unattended(cmd: &mut Command) {
    use std::process::Stdio;
    cmd.stdin(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.env("BROWSER", NO_BROWSER);
        if cfg!(not(target_os = "macos")) {
            // xdg-open and agy's own check need one of these to reach a
            // desktop. macOS opens URLs without them.
            cmd.env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY");
        }
        // SAFETY: `setsid` is async-signal-safe and is the only call made
        // between fork and exec. It cannot fail in a freshly forked child,
        // which leads no process group; if it ever does, the child is not
        // started, because a child that still has the terminal could sign in.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
}

/// How long `run_unattended` keeps reading after the child has exited, for
/// output still in the pipes. A process the child left running can hold the
/// pipes open for ever; cswap stops waiting for it after this.
const PIPE_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// Run `cmd` with nobody watching (see `unattended`) to completion, or kill
/// it and everything it started after `limit`. Use this for every agent
/// binary cswap runs by itself: a usage fetch, a model list, a version check.
///
/// It never waits much past `limit`: once the child has exited, the output is
/// what the pipes gave within `PIPE_GRACE`, even when a process it left
/// running still holds them open. That process is left alone, because the
/// child is gone and its process id no longer names it safely.
pub fn run_unattended(
    mut cmd: Command,
    limit: std::time::Duration,
) -> std::result::Result<Ran, RunError> {
    use std::process::Stdio;
    unattended(&mut cmd);
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(RunError::Start)?;
    // Drain both pipes on threads, so a chatty child cannot block on a full
    // pipe while this thread waits for it to exit.
    let out = Drain::start(child.stdout.take().expect("piped"));
    let err = Drain::start(child.stderr.take().expect("piped"));
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() >= limit => {
                kill_tree(&mut child);
                return Err(RunError::TimedOut);
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(40)),
            Err(e) => {
                kill_tree(&mut child);
                return Err(RunError::Wait(e));
            }
        }
    };
    let until = std::time::Instant::now() + PIPE_GRACE;
    Ok(Ran {
        ok: status.success(),
        stdout: out.text(until),
        stderr: err.text(until),
    })
}

/// One pipe read to its end on a thread of its own, keeping what it has read
/// so far where the caller can take it without waiting for the end.
struct Drain {
    read: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    done: std::sync::mpsc::Receiver<()>,
}

impl Drain {
    fn start(mut pipe: impl std::io::Read + Send + 'static) -> Drain {
        let read = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (tx, done) = std::sync::mpsc::channel();
        let into = std::sync::Arc::clone(&read);
        std::thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => into
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .extend_from_slice(&chunk[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            let _ = tx.send(());
        });
        Drain { read, done }
    }

    /// The text read by the end of the pipe, or by `until` if the pipe is
    /// still open then. The thread goes on alone until the pipe closes.
    fn text(self, until: std::time::Instant) -> String {
        let _ = self
            .done
            .recv_timeout(until.saturating_duration_since(std::time::Instant::now()));
        let read = self.read.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&read).into_owned()
    }
}

/// Kill a child that is still running, with everything it started, and reap
/// it. On Unix the child leads its own process group (`unattended`), so the
/// group goes; on Windows `taskkill /T` ends the tree, which a wrapper such as
/// PowerShell running an agent's `.ps1` would otherwise leave behind.
fn kill_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        // A pid of 0 or less would name this process's own group, or all.
        if pid > 0 {
            // SAFETY: a plain syscall on the group of a child that has not
            // been reaped yet, so its id still names that group.
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
    }
    #[cfg(windows)]
    {
        use std::process::Stdio;
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Start `cmd` and leave it: it has no terminal, a session of its own, and no
/// tie to this process, which may become another program that would never
/// collect it. Nothing it prints is seen.
pub fn start_detached(cmd: &mut Command) -> std::io::Result<()> {
    use std::process::Stdio;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `setsid`, `fork` and `_exit` are async-signal-safe, and
        // nothing else is called between fork and exec. The child in between
        // ends at once and is collected below; the one it leaves runs `cmd`.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                match libc::fork() {
                    -1 => Err(std::io::Error::last_os_error()),
                    0 => Ok(()),
                    _ => libc::_exit(0),
                }
            });
        }
        cmd.spawn()?.wait()?;
    }
    #[cfg(not(unix))]
    cmd.spawn()?;
    Ok(())
}

/// Run `cmd` in the foreground and wait. Ctrl-C goes to the child only, so
/// cancelling it brings control back here instead of ending cswap too.
pub fn run_foreground(cmd: &mut Command) -> std::io::Result<ExitStatus> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `signal` is async-signal-safe and is the only call made
        // between fork and exec; an ignored signal would otherwise be
        // inherited by the child.
        unsafe {
            cmd.pre_exec(|| {
                libc::signal(libc::SIGINT, libc::SIG_DFL);
                Ok(())
            });
        }
        // SAFETY: changing the disposition of SIGINT for this process, and
        // putting the previous one back once the child has ended.
        let before = unsafe { libc::signal(libc::SIGINT, libc::SIG_IGN) };
        let status = cmd.status();
        unsafe {
            libc::signal(libc::SIGINT, before);
        }
        status
    }
    #[cfg(not(unix))]
    {
        cmd.status()
    }
}

/// Create a link at `link` that points to `target`.
pub fn symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        // Windows links are typed. A target that does not exist yet is taken
        // to be a file.
        if target.is_dir() {
            std::os::windows::fs::symlink_dir(target, link)
        } else {
            std::os::windows::fs::symlink_file(target, link)
        }
    }
}

/// Link directory `link` to `target`. On Windows, creates an NTFS directory
/// junction (which needs no Administrator privileges or Developer Mode),
/// falling back to a directory symlink if `mklink /J` fails.
pub fn dir_link(target: &Path, link: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        let out = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output();
        if out.as_ref().is_ok_and(|o| o.status.success()) {
            return Ok(());
        }
        std::os::windows::fs::symlink_dir(target, link)
    }
}

/// Remove a link, whatever it points at.
pub fn remove_link(link: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        // A directory link is removed as a directory on Windows.
        if std::fs::remove_dir(link).is_ok() {
            return Ok(());
        }
    }
    std::fs::remove_file(link)
}

/// Restrict a file or directory to its owner. Windows profile directories are
/// already private to the user, so there is nothing to do there.
pub fn make_private(path: &Path, is_dir: bool) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if is_dir { 0o700 } else { 0o600 };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
    }
    #[cfg(not(unix))]
    {
        let _ = (path, is_dir);
        Ok(())
    }
}

/// Make a file that is about to be created readable by its owner only.
pub fn private_open(opts: &mut std::fs::OpenOptions) -> &mut std::fs::OpenOptions {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts
}

/// Can users other than the owner read this?
pub fn others_can_read(md: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        md.permissions().mode() & 0o077 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = md;
        false
    }
}

/// Is this file something the system would run?
pub fn is_program(md: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        md.is_file() && md.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        md.is_file()
    }
}

/// The user's home directory.
pub fn home() -> Option<std::path::PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    var("HOME")
        .or_else(|| {
            if cfg!(windows) {
                var("USERPROFILE")
            } else {
                None
            }
        })
        .map(std::path::PathBuf::from)
}

/// Ask a process to end, or with `hard` end it without asking. Does nothing
/// where there is no such signal.
pub fn terminate(pid: u32, hard: bool) {
    #[cfg(unix)]
    {
        let signal = if hard { libc::SIGKILL } else { libc::SIGTERM };
        // SAFETY: a plain signal to one pid; a pid that is gone is an error
        // the caller finds out by looking.
        unsafe { libc::kill(pid as libc::pid_t, signal) };
    }
    #[cfg(not(unix))]
    {
        let _ = (pid, hard);
    }
}

/// Is a process with this id running?
pub fn pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: signal 0 sends nothing; it only asks whether the pid exists.
        let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
        r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        // No dependency-free way to ask on Windows. `tasklist` answers.
        Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains(&format!("\"{pid}\"")))
            .unwrap_or(false)
    }
}

/// The name a program has on disk: `claude` on Unix, `claude.exe` or
/// `claude.cmd` on Windows.
pub fn program_names(name: &str) -> Vec<String> {
    if cfg!(windows) {
        ["exe", "cmd", "bat", "ps1"]
            .iter()
            .map(|ext| format!("{name}.{ext}"))
            .collect()
    } else {
        vec![name.to_string()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_alive_and_a_made_up_pid_is_not() {
        assert!(pid_alive(std::process::id()));
        assert!(!pid_alive(0x3fff_fff0));
    }

    #[cfg(unix)]
    #[test]
    fn an_unattended_child_cannot_reach_a_person_or_a_browser() {
        let script = r#"
            if ( exec 3</dev/tty ) 2>/dev/null; then echo "tty=yes"; else echo "tty=no"; fi
            if [ -t 0 ]; then echo "stdin=tty"; else echo "stdin=no"; fi
            echo "browser=${BROWSER-unset}"
            echo "display=${DISPLAY-unset} wayland=${WAYLAND_DISPLAY-unset}"
            if [ -r "/proc/$$/stat" ]; then
                echo "leader=$([ "$(cut -d' ' -f6 "/proc/$$/stat")" = "$$" ] && echo yes || echo no)"
            fi
        "#;
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script])
            // What the person's desktop session would pass down.
            .env("BROWSER", "/usr/bin/firefox")
            .env("DISPLAY", ":0")
            .env("WAYLAND_DISPLAY", "wayland-0");
        let ran = run_unattended(cmd, std::time::Duration::from_secs(10)).unwrap();
        assert!(ran.ok, "{}", ran.stderr);
        let out = ran.stdout;
        assert!(out.contains("tty=no\n"), "{out}");
        assert!(out.contains("stdin=no\n"), "{out}");
        assert!(out.contains(&format!("browser={NO_BROWSER}\n")), "{out}");
        if cfg!(target_os = "linux") {
            assert!(out.contains("display=unset wayland=unset\n"), "{out}");
            // A session of its own: no controlling terminal, whatever this
            // test process has.
            assert!(out.contains("leader=yes\n"), "{out}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_child_that_leaves_a_process_holding_its_output_does_not_hang_the_run() {
        // The child prints and exits at once; what it started keeps both
        // pipes open for far longer than the limit.
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "echo hi; echo oops >&2; sleep 8 & exit 0"]);
        let started = std::time::Instant::now();
        let ran = run_unattended(cmd, std::time::Duration::from_secs(1)).unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "took {:?}",
            started.elapsed()
        );
        assert!(ran.ok);
        assert_eq!(ran.stdout, "hi\n");
        assert_eq!(ran.stderr, "oops\n");
    }

    #[cfg(unix)]
    #[test]
    fn output_is_read_whole_when_the_pipes_close_with_the_child() {
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "i=0; while [ $i -lt 20000 ]; do echo line$i; i=$((i+1)); done",
        ]);
        let ran = run_unattended(cmd, std::time::Duration::from_secs(20)).unwrap();
        assert!(ran.ok);
        assert_eq!(ran.stdout.lines().count(), 20000);
        assert!(ran.stdout.ends_with("line19999\n"));
    }

    #[cfg(unix)]
    #[test]
    fn an_unattended_child_that_hangs_is_killed_with_what_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let mark = dir.path().join("grandchild");
        let script = format!("(sleep 2; touch '{}') & sleep 30", mark.display());
        let mut cmd = Command::new("sh");
        cmd.args(["-c", &script]);
        let started = std::time::Instant::now();
        let ran = run_unattended(cmd, std::time::Duration::from_millis(300));
        assert!(matches!(ran, Err(RunError::TimedOut)));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        std::thread::sleep(std::time::Duration::from_millis(2500));
        assert!(!mark.exists(), "the grandchild outlived the timeout");
    }

    #[cfg(unix)]
    #[test]
    fn a_foreground_command_reports_its_exit_status() {
        let status = run_foreground(Command::new("sh").args(["-c", "exit 3"])).unwrap();
        assert_eq!(status.code(), Some(3));
    }
}
