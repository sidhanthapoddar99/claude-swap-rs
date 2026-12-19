use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::harness::{launch, Harness};
use crate::store::{Account, Registry};

use super::launched::{self, Environ};
use super::{
    claude_session, codex_open_sessions, command_line, env_value, env_var, file_descriptors,
    grok_session, is_codex_rollout, locks, proc_dir, start_ticks, Live, Talk,
};

/// Find harness processes without requiring a herdr terminal or checking their
/// parents. The caller decides what account evidence it needs.
fn agents() -> impl Iterator<Item = (u32, Harness, PathBuf)> {
    fs::read_dir(proc_dir())
        .into_iter()
        .flatten()
        .filter_map(|entry| agent(entry.ok()?.file_name().to_str()?.parse().ok()?))
}

/// The process `pid`, when its name is one of a harness's programs.
fn agent(pid: u32) -> Option<(u32, Harness, PathBuf)> {
    if pid == std::process::id() {
        return None;
    }
    let path = proc_dir().join(pid.to_string());
    let comm = fs::read_to_string(path.join("comm")).ok()?;
    let h = Harness::ALL
        .into_iter()
        .find(|h| h.spec().bins.contains(&comm.trim()))?;
    Some((pid, h, path))
}

/// The account the agent `pid` of `h` runs on.
fn account_key(reg: &Registry, pid: u32, h: Harness) -> Option<String> {
    account_in(reg, pid, h, &launched::environ(pid)?).map(Account::key)
}

/// `account_key` with the environment already read: the account whose config
/// dir the agent's environment or command line names. An agent that hides
/// its environment is on the account its launch left behind, or the one
/// whose dir it holds a lock in; with neither, none is named.
fn account_in<'a>(
    reg: &'a Registry,
    pid: u32,
    h: Harness,
    environ: &Environ,
) -> Option<&'a Account> {
    let locked = || {
        let dirs = reg.of(h).map(|a| (a, a.config_dir()));
        (h == Harness::Codex).then(|| locks::codex_home(pid, dirs))?
    };
    let environ = match environ {
        Environ::Own(environ) => environ,
        Environ::Noted(_, config) => {
            let config = config.as_ref()?;
            return reg.of(h).find(|a| a.config_dir() == *config);
        }
        Environ::Children(left) => {
            let key = env_var(left, super::ACCOUNT)?;
            let acc = reg.get(key).filter(|a| a.harness == h)?;
            // cswap sets the dir of every account of its own. The agent's
            // own login keeps a dir the user had set, which only the lock
            // can rule out.
            return if acc.is_native() {
                locked().filter(|on| on.is_native())
            } else {
                Some(acc)
            };
        }
        Environ::Hidden => return locked(),
    };
    let args;
    let dir = if h == Harness::Agy {
        args = command_line(pid);
        launch::agy_config_dir(args.get(1..).unwrap_or_default()).map(Path::new)
    } else {
        h.spec().home_env.and_then(|name| env_path(environ, name))
    };
    reg.of(h).find(|a| match dir {
        Some(dir) => !a.is_native() && a.config_dir() == dir,
        None => a.is_native(),
    })
}

pub fn scan(reg: &Registry) -> Live {
    let mut live = Live::new();
    for (pid, h, _) in agents() {
        if let Some(key) = account_key(reg, pid, h) {
            live.entry(key).or_default().push(pid);
        }
    }
    for pids in live.values_mut() {
        pids.sort_unstable();
    }
    live
}

/// `scan` for one process: the account whose agent `pid` is, read from that
/// process alone, so a watch can ask every round.
pub fn account_of(reg: &Registry, pid: u32) -> Option<String> {
    let (pid, h, _) = agent(pid)?;
    account_key(reg, pid, h)
}

/// The agents of `h` that hide their environment and whose account nothing
/// tells. Any account of `h` may be theirs. Another user's agents are none of
/// them: that user cannot run on this one's accounts.
pub fn untold(reg: &Registry, h: Harness) -> Vec<u32> {
    agents()
        .filter(|(pid, of, _)| {
            *of == h
                && launched::environ(*pid).is_some_and(|environ| {
                    !matches!(environ, Environ::Own(_))
                        && account_in(reg, *pid, h, &environ).is_none()
                })
        })
        .map(|(pid, ..)| pid)
        .collect()
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Conversation {
    pub harness: Harness,
    pub session: String,
    pub account: String,
}

pub(crate) fn launched_conversations(reg: &Registry) -> Vec<Conversation> {
    let mut conversations: Vec<_> = agents()
        .filter_map(|(pid, h, _)| launched_conversation(reg, pid, h))
        .collect();
    conversations.sort_unstable();
    conversations.dedup();
    conversations
}

fn launched_conversation(reg: &Registry, pid: u32, h: Harness) -> Option<Conversation> {
    let start = start_ticks(pid)?;
    let environ = launched::environ(pid)?;
    let var = |name| env_var(environ.raw(), name);
    // A plain binary started by an agent can inherit its account and env.
    // Only an actual cswap launch writes the replay marker for this PID.
    launch::recorded_options(var(launch::REPLAY_ENV)?, pid)?;
    let account = reg.get(var(super::ACCOUNT)?).filter(|a| a.harness == h)?;
    let launched_at = var(crate::shim::GUARD)
        .and_then(|guard| guard.split_once(':'))
        .and_then(|(_, time)| time.parse::<i64>().ok());
    if account
        .meta
        .created_at
        .is_some_and(|created| launched_at.is_none_or(|at| at < created.timestamp_millis()))
        || !match &environ {
            Environ::Own(environ) => matches_config(pid, account, environ),
            hidden => account_in(reg, pid, h, hidden).is_some_and(|a| a.key() == account.key()),
        }
    {
        return None;
    }
    let config = account.config_dir();
    let session = match h {
        Harness::Claude => {
            let session = claude_session(pid, &config)?;
            // New Claude versions supply the kernel start time. Older ones
            // may only timestamp the record, which must follow our exec.
            let current = if let Some(ticks) = session.proc_start {
                ticks.parse().ok() == Some(start)
            } else {
                session
                    .started_at
                    .zip(launched_at)
                    .is_some_and(|(at, launched)| at >= launched)
            };
            (session.pid == Some(pid) && current).then_some(session.session_id)?
        }
        Harness::Codex => {
            let rollouts =
                writable_rollouts(pid).or_else(|| locks::codex_rollouts(pid, &config))?;
            let sessions = codex_open_sessions(rollouts)?;
            let (_, first) = sessions.first()?;
            sessions
                .iter()
                .all(|(_, id)| id == first)
                .then(|| first.clone())?
        }
        Harness::Grok => grok_session(pid, &config, |row| {
            // This registry is shared. A newer mtime can come from another
            // PID registering while an old row for our PID remains.
            let boot_ticks = &row["pid_start"];
            boot_ticks
                .as_u64()
                .or_else(|| boot_ticks.as_str()?.parse().ok())
                == Some(start)
        })?,
        Harness::Agy => {
            let Talk::Open { id, .. } = super::talk(h, pid, &config) else {
                return None;
            };
            id
        }
    };
    // The PID must still belong to the same process after reading its files.
    (start_ticks(pid) == Some(start)).then(|| Conversation {
        harness: h,
        session,
        account: account.key(),
    })
}

fn writable_rollouts(pid: u32) -> Option<Vec<PathBuf>> {
    let info_dir = proc_dir().join(pid.to_string()).join("fdinfo");
    let mut rollouts = Vec::new();
    for (fd, file) in file_descriptors(pid)?.filter(|(_, path)| is_codex_rollout(path)) {
        // Browsing logs can open another account's transcript for reading.
        let info = fs::read_to_string(info_dir.join(fd.file_name()?)).ok()?;
        let flags = info.lines().find_map(|line| line.strip_prefix("flags:"))?;
        let flags = i32::from_str_radix(flags.trim(), 8).ok()?;
        if matches!(flags & libc::O_ACCMODE, libc::O_WRONLY | libc::O_RDWR) {
            rollouts.push(file);
        }
    }
    Some(rollouts)
}

fn env_path<'a>(environ: &'a [u8], name: &str) -> Option<&'a Path> {
    env_value(environ, name)
        .map(OsStr::from_bytes)
        .map(Path::new)
}

fn matches_config(pid: u32, account: &Account, environ: &[u8]) -> bool {
    let h = account.harness;
    let config = account.config_dir();
    let path = |name| env_path(environ, name);
    let args;
    let redirected = if h == Harness::Agy {
        args = command_line(pid);
        if args.first().is_none_or(String::is_empty) {
            return false;
        }
        let Some(words) = args.get(1..) else {
            return false;
        };
        let Ok(dir) = launch::unambiguous_agy_config_dir(words) else {
            return false;
        };
        dir.map(Path::new)
    } else {
        h.spec().home_env.and_then(path)
    };
    match redirected {
        Some(dir) => dir == config,
        None => {
            let home = crate::paths::home();
            account.is_native()
                && path("HOME") == Some(home.as_path())
                && home.join(h.spec().native) == config
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Sandbox;

    const ID: &str = "32efd4c2-3347-4240-a60a-61b639bc1ece";
    const OTHER: &str = "01a1bf9a-76b0-7b43-bb3d-7bdb7ad98004";

    fn process(pid: u32, parent: u32, account: &Account, launch_pid: Option<u32>) -> PathBuf {
        let h = account.harness;
        let dir = proc_dir().join(pid.to_string());
        fs::create_dir_all(dir.join("fd")).unwrap();
        fs::write(dir.join("comm"), h.spec().bins[0]).unwrap();
        fs::write(
            dir.join("stat"),
            format!(
                "{pid} (name with ) paren) S {parent} {} 123",
                "0 ".repeat(17)
            ),
        )
        .unwrap();
        let mut args = vec![h.spec().bins[0].to_owned()];
        if h == Harness::Agy && !account.is_native() {
            args.push(format!("--gemini_dir={}", account.config_dir().display()));
        }
        fs::write(dir.join("cmdline"), args.join("\0")).unwrap();
        let mut env = vec![
            format!("CSWAP_ACCOUNT={}", account.key()),
            format!("HOME={}", crate::paths::home().display()),
            "CSWAP_GUARD=1:1000".to_string(),
        ];
        if let Some(launch_pid) = launch_pid {
            env.push(format!(
                r#"{}={{"pid":{launch_pid},"options":["--cswap-replay"]}}"#,
                launch::REPLAY_ENV
            ));
        }
        if let Some(name) = h.spec().home_env.filter(|_| !account.is_native()) {
            env.push(format!("{name}={}", account.config_dir().display()));
        }
        fs::write(dir.join("environ"), env.join("\0")).unwrap();
        dir
    }

    fn fd(dir: &Path, n: usize, file: &Path) {
        std::os::unix::fs::symlink(file, dir.join("fd").join(n.to_string())).unwrap();
    }

    fn rollout_fd(dir: &Path, n: usize, file: &Path, flags: i32) {
        fd(dir, n, file);
        let info = dir.join("fdinfo");
        fs::create_dir_all(&info).unwrap();
        fs::write(info.join(n.to_string()), format!("flags:\t{flags:o}\n")).unwrap();
    }

    fn account(harness: Harness, id: u32) -> Account {
        Account {
            harness,
            meta: crate::store::AccountMeta {
                id,
                ..Default::default()
            },
        }
    }

    /// One process read alone gives the account the whole scan gives it.
    #[test]
    fn one_process_is_read_as_the_scan_reads_it() {
        let _sb = Sandbox::new();
        let root = account(Harness::Claude, 0);
        let work = account(Harness::Claude, 1);
        let codex = account(Harness::Codex, 3);
        let agy = account(Harness::Agy, 2);
        process(501, 10, &root, None);
        process(502, 10, &work, None);
        process(503, 10, &codex, None);
        process(504, 10, &agy, None);
        // Not an agent: a shell.
        let shell = process(505, 10, &work, None);
        fs::write(shell.join("comm"), "zsh").unwrap();
        // An agent on an account cswap does not know.
        let stranger = process(506, 10, &account(Harness::Claude, 9), None);
        let reg = Registry::from_accounts(vec![root, work, codex, agy]);
        let live = scan(&reg);
        for pid in 500..=507 {
            let scanned = live
                .iter()
                .find(|(_, pids)| pids.contains(&pid))
                .map(|(key, _)| key.clone());
            assert_eq!(account_of(&reg, pid), scanned, "pid {pid}");
        }
        assert_eq!(account_of(&reg, 502).as_deref(), Some("claude-1"));
        assert_eq!(account_of(&reg, 505), None);
        assert!(stranger.is_dir());
        assert_eq!(account_of(&reg, 506), None);
    }

    /// A process that hides itself as Codex does. A real one answers
    /// "permission denied", except to root, so here the two cannot be read
    /// for another reason, which holds for whoever runs the tests.
    fn hide(dir: &Path) {
        fs::remove_file(dir.join("environ")).unwrap();
        fs::create_dir(dir.join("environ")).unwrap();
        fs::remove_dir_all(dir.join("fd")).unwrap();
        fs::write(dir.join("fd"), "").unwrap();
        crate::testutil::proc_status(dir, "S", 0);
    }

    fn boot(id: &str) {
        let dir = proc_dir().join("sys/kernel/random");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("boot_id"), format!("{id}\n")).unwrap();
        let pids = proc_dir().join("self/ns/pid");
        if fs::symlink_metadata(&pids).is_err() {
            fs::create_dir_all(pids.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink("pid:[1]", pids).unwrap();
        }
    }

    /// `/proc/locks` with an exclusive lock of each pid on its file. 999
    /// waits for each, 998 shares it, and 997 has another kind of lock.
    fn lock(held: &[(u32, &Path)]) {
        use std::os::unix::fs::MetadataExt;
        let lines: String = held
            .iter()
            .enumerate()
            .map(|(n, (pid, file))| {
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, "").unwrap();
                let meta = fs::metadata(file).unwrap();
                let (major, minor) = (libc::major(meta.dev()), libc::minor(meta.dev()));
                let on = format!("{major:02x}:{minor:02x}:{}", meta.ino());
                format!(
                    "{n}: FLOCK  ADVISORY  WRITE {pid} {on} 0 EOF\n\
                     {n}: -> FLOCK  ADVISORY  WRITE 999 {on} 0 EOF\n\
                     {n}: FLOCK  ADVISORY  READ 998 {on} 0 EOF\n\
                     {n}: POSIX  ADVISORY  WRITE 997 {on} 0 EOF\n"
                )
            })
            .collect();
        fs::write(proc_dir().join("locks"), lines).unwrap();
    }

    fn run() -> PathBuf {
        crate::paths::root().join("run")
    }

    /// The launch of `pid` on `acc` as `wrap` makes it, and its note. `with`
    /// changes the command as a launch could.
    fn launched(acc: &Account, pid: u32, with: impl Fn(&mut std::process::Command)) -> PathBuf {
        let mut cmd = std::process::Command::new(acc.harness.spec().bins[0]);
        crate::manage::apply_env(&mut cmd, acc);
        cmd.env(crate::shim::GUARD, "1:1000").env(
            launch::REPLAY_ENV,
            format!(r#"{{"pid":{pid},"options":["--cswap-replay"]}}"#),
        );
        with(&mut cmd);
        let own = std::process::id();
        process(own, 10, acc, None);
        crate::sessions::register(acc, &cmd);
        // cswap never takes itself for an agent, so the note of this test's
        // own process is given to another one.
        let noted = run().join(format!("1-{own}"));
        let mut note: serde_json::Value =
            serde_json::from_slice(&fs::read(&noted).unwrap()).unwrap();
        assert_eq!(note["pid"], own);
        note["pid"] = pid.into();
        fs::remove_file(noted).unwrap();
        fs::write(run().join(format!("1-{pid}")), note.to_string()).unwrap();
        let dir = process(pid, 10, acc, None);
        hide(&dir);
        dir
    }

    #[test]
    fn a_hidden_agent_is_told_by_the_note_of_its_own_launch() {
        let _sb = Sandbox::new();
        let (root, work) = (account(Harness::Codex, 0), account(Harness::Codex, 3));
        let reg = Registry::from_accounts(vec![root, work.clone()]);
        boot("one");
        // herdr's own variable is not set for the agent: it inherits it.
        let before = std::env::var_os("HC_TERMINAL_ID");
        std::env::set_var("HC_TERMINAL_ID", "t7");
        let pid = 555;
        let dir = launched(&work, pid, |_| {});
        launched(&work, 556, |cmd| {
            cmd.env_remove("HC_TERMINAL_ID")
                .env_remove(launch::REPLAY_ENV);
        });
        match before {
            Some(value) => std::env::set_var("HC_TERMINAL_ID", value),
            None => std::env::remove_var("HC_TERMINAL_ID"),
        }

        assert_eq!(account_of(&reg, pid).as_deref(), Some("codex-3"));
        let mut live = scan(&reg);
        assert_eq!(live.remove("codex-3"), Some(vec![pid, 556]));
        assert!(live.is_empty());
        assert!(untold(&reg, Harness::Codex).is_empty());
        let terminal = crate::sessions::terminal_of;
        assert_eq!(terminal(pid).as_deref(), Some("t7"));
        assert_eq!(
            crate::herdr::recorded_options(Harness::Codex, pid).unwrap(),
            ["--cswap-replay"]
        );
        let cwd = |pid| crate::sessions::details(pid).cwd;
        assert_eq!(cwd(pid), std::env::current_dir().ok());
        // What a launch takes away is not noted, whatever cswap itself has.
        assert_eq!(terminal(556), None);
        assert_eq!(crate::sessions::env_of(556, launch::REPLAY_ENV), None);

        // Another boot, or another process that got the pid later.
        boot("two");
        assert_eq!(account_of(&reg, pid), None);
        boot("one");
        fs::remove_dir_all(proc_dir().join("556")).unwrap();
        let stat = fs::read_to_string(dir.join("stat")).unwrap();
        fs::write(dir.join("stat"), stat.replace(" 123", " 124")).unwrap();
        assert_eq!(account_of(&reg, pid), None);
        assert_eq!(cwd(pid), None);
        // Never the agent's own login for want of an answer.
        assert!(scan(&reg).is_empty());
        assert_eq!(untold(&reg, Harness::Codex), [pid]);
        assert!(untold(&reg, Harness::Claude).is_empty());
    }

    /// The agent's own login keeps a dir the user had set. It is then on no
    /// account of cswap's, hidden or not.
    #[test]
    fn a_note_tells_the_dir_the_agent_really_reads() {
        let _sb = Sandbox::new();
        let (root, work) = (account(Harness::Codex, 0), account(Harness::Codex, 3));
        let reg = Registry::from_accounts(vec![root.clone(), work.clone()]);
        boot("one");
        let on = |pid, home: Option<&Path>, user_home: Option<&str>| {
            match home {
                Some(dir) => std::env::set_var("CODEX_HOME", dir),
                None => std::env::remove_var("CODEX_HOME"),
            }
            launched(&root, pid, |cmd| {
                if let Some(home) = user_home {
                    cmd.env("HOME", home);
                }
            });
            std::env::remove_var("CODEX_HOME");
            account_of(&reg, pid)
        };
        assert_eq!(on(571, None, None).as_deref(), Some("codex-0"));
        assert_eq!(on(572, Some(Path::new("/isolated")), None), None);
        assert_eq!(on(573, None, Some("/elsewhere")), None);
        // Unset by cswap, empty, or the very dir it has anyway.
        let own = root.config_dir();
        for (pid, dir) in [(574, work.config_dir()), (575, "".into()), (576, own)] {
            let key = on(pid, Some(&dir), None);
            assert_eq!(key.as_deref(), Some("codex-0"), "{dir:?}");
        }
        assert_eq!(untold(&reg, Harness::Codex).len(), 2);

        // An agent moved by a flag is told by that flag.
        let agy = [account(Harness::Agy, 0), account(Harness::Agy, 2)];
        launched(&agy[0], 581, |_| {});
        launched(&agy[1], 582, |_| {});
        let reg = Registry::from_accounts(agy.to_vec());
        assert_eq!(account_of(&reg, 581).as_deref(), Some("agy-0"));
        assert_eq!(account_of(&reg, 582).as_deref(), Some("agy-2"));
    }

    /// A launch drops the notes of processes that ended for certain, and no
    /// other file.
    #[test]
    fn a_launch_clears_only_notes_that_are_certainly_dead() {
        use std::os::unix::fs::PermissionsExt;
        let _sb = Sandbox::new();
        let work = account(Harness::Codex, 3);
        boot("one");
        let own = std::process::id();
        let mine = run().join(format!("1-{own}"));
        let note = |name: &str, boot: &str, pids: &str, pid: u32, ticks: u64| {
            let place = serde_json::json!({"boot": boot, "pids": pids});
            let note = serde_json::json!({"place": place, "pid": pid, "ticks": ticks,
                "env": {}, "config": null, "cwd": null});
            fs::create_dir_all(run()).unwrap();
            fs::write(run().join(name), note.to_string()).unwrap();
        };
        process(own, 10, &work, None);
        process(77, 10, &work, None);
        // Its start cannot be read now: no proof that it ended.
        fs::create_dir_all(proc_dir().join("78/stat")).unwrap();
        note("1-77", "one", "pid:[1]", 77, 123);
        note("1-78", "one", "pid:[1]", 78, 5);
        note("2-79", "one", "pid:[2]", 79, 5);
        fs::create_dir(run().join("1-80")).unwrap();
        fs::write(run().join(".1-81.cswap-tmp.9"), "{").unwrap();
        note("1-82", "one", "pid:[1]", 82, 5);
        note("1-83", "one", "pid:[1]", 77, 122);
        note("2-84", "zero", "pid:[2]", 84, 5);
        fs::write(run().join("85"), "codex-3").unwrap();
        let left = || {
            let mut names: Vec<_> = fs::read_dir(run())
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        let all = left();

        // Where cswap cannot tell its own place, it changes nothing.
        let boot_file = proc_dir().join("sys/kernel/random/boot_id");
        fs::remove_file(&boot_file).unwrap();
        let register = || {
            let cmd = std::process::Command::new("codex");
            crate::sessions::register(&work, &cmd);
        };
        register();
        assert_eq!(left(), all);
        boot("one");
        let pids = proc_dir().join("self/ns/pid");
        fs::remove_file(&pids).unwrap();
        register();
        assert_eq!(left(), all);

        boot("one");
        register();
        let mut kept: Vec<String> = [".1-81.cswap-tmp.9", "1-77", "1-78", "1-80", "2-79"]
            .map(String::from)
            .to_vec();
        kept.push(format!("1-{own}"));
        kept.sort();
        assert_eq!(left(), kept);
        let mode = fs::metadata(&mine).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_hidden_agent_is_told_by_a_child_that_names_its_pid() {
        let _sb = Sandbox::new();
        let (root, work) = (account(Harness::Codex, 0), account(Harness::Codex, 3));
        let other = account(Harness::Codex, 4);
        let reg = Registry::from_accounts(vec![root.clone(), work.clone(), other.clone()]);
        boot("one");
        let child = |pid: u32, of: u32, acc: &Account, record: Option<u32>| {
            let dir = process(pid, of, acc, record);
            fs::write(dir.join("comm"), "helper").unwrap();
            dir
        };
        let told = |pid| account_of(&reg, pid);

        hide(&process(601, 10, &work, None));
        // A tool whose environment Codex set anew names the wrong dir.
        let tool = child(602, 601, &work, None);
        fs::write(tool.join("environ"), "CODEX_HOME=/home/me/.codex\0").unwrap();
        assert_eq!(told(601), None);
        // A record of another launch, and a grandchild, say nothing of 601.
        child(603, 601, &other, Some(600));
        child(604, 602, &other, Some(601));
        assert_eq!(told(601), None);
        let helper = child(605, 601, &work, Some(601));
        assert_eq!(told(601).as_deref(), Some("codex-3"));
        // The dir in a child's environment is never what decides.
        let environ = fs::read_to_string(helper.join("environ")).unwrap();
        let moved = environ.replace("CODEX_HOME=", "CODEX_HOME=/elsewhere");
        fs::write(helper.join("environ"), &moved).unwrap();
        assert_eq!(told(601).as_deref(), Some("codex-3"));

        // Children that name a terminal have to agree on it; one that names
        // none takes nothing away.
        let terminal = || crate::sessions::terminal_of(601);
        let second = child(606, 601, &work, Some(601));
        assert_eq!(terminal(), None);
        for dir in [&helper, &second] {
            fs::write(dir.join("environ"), format!("{environ}\0HC_TERMINAL_ID=t7")).unwrap();
            assert_eq!(terminal().as_deref(), Some("t7"));
        }
        fs::write(
            second.join("environ"),
            format!("{environ}\0HC_TERMINAL_ID=t99"),
        )
        .unwrap();
        assert_eq!(terminal(), None);
        assert_eq!(told(601).as_deref(), Some("codex-3"));
        // Two that disagree on the account prove nothing, nor does one that
        // no longer names any.
        let third = child(607, 601, &other, Some(601));
        assert_eq!(told(601), None);
        let unnamed = environ.replace("CSWAP_ACCOUNT=", "WAS=");
        let write = |dir: &Path, environ: &str| {
            fs::write(dir.join("environ"), environ).unwrap();
        };
        // Whichever of them is read first.
        for which in [&helper, &second, &third] {
            for dir in [&helper, &second, &third] {
                write(dir, if dir == which { &unnamed } else { &environ });
            }
            assert_eq!(told(601), None);
        }
        write(&third, &environ);
        assert_eq!(told(601).as_deref(), Some("codex-3"));

        // A child of the agent's own login cannot say whether the user had
        // set another dir. Codex's lock can.
        hide(&process(611, 10, &root, None));
        child(612, 611, &root, Some(611));
        assert_eq!(told(611), None);
        let home = |dir: &Path| dir.join("tmp/arg0/codex-arg0x/.lock");
        lock(&[(611, &home(&crate::paths::home().join("isolated")))]);
        assert_eq!(told(611), None);
        lock(&[(611, &home(&root.config_dir()))]);
        assert_eq!(told(611).as_deref(), Some("codex-0"));
    }

    /// Another user's agent, such as one in a container, and one that ended
    /// but was not waited for, are no agents of this user that hide.
    #[test]
    fn only_a_running_process_of_this_user_can_be_untold() {
        let _sb = Sandbox::new();
        let work = account(Harness::Codex, 3);
        let reg = Registry::from_accounts(vec![work.clone()]);
        boot("one");
        for (pid, state, other_user) in [(621, "S", 1), (622, "Z", 0), (623, "S", 0)] {
            let dir = process(pid, 10, &work, None);
            hide(&dir);
            crate::testutil::proc_status(&dir, state, other_user);
        }
        lock(&[(621, &work.config_dir().join("tmp/arg0/codex-arg0x/.lock"))]);
        assert_eq!(untold(&reg, Harness::Codex), [623]);
        assert!(scan(&reg).is_empty());
        // One whose owner cannot be read is not called this user's either.
        fs::remove_file(proc_dir().join("623/status")).unwrap();
        assert!(untold(&reg, Harness::Codex).is_empty());
    }

    #[test]
    fn a_hidden_codex_is_told_by_the_locks_it_holds() {
        let _sb = Sandbox::new();
        let (root, work) = (account(Harness::Codex, 0), account(Harness::Codex, 3));
        let reg = Registry::from_accounts(vec![root.clone(), work.clone()]);
        boot("one");
        for pid in [701, 702, 703, 704, 997, 998, 999] {
            hide(&process(pid, 10, &work, None));
        }
        let home = |acc: &Account, n: u32| {
            acc.config_dir()
                .join(format!("tmp/arg0-linux/codex-arg0{n}/.lock"))
        };
        let thread = |id: &str| {
            let file = format!("thread-writer-locks/{id}.lock");
            work.config_dir().join(file)
        };
        let told = |pid| account_of(&reg, pid);
        // Alone on the file, so each of the three would be told by it.
        lock(&[(701, &home(&work, 1))]);
        for pid in [997, 998, 999] {
            assert_eq!(told(pid), None, "pid {pid}");
        }
        lock(&[
            (701, &home(&work, 1)),
            (701, &thread(ID)),
            (702, &home(&root, 2)),
            (703, &home(&work, 3)),
            (703, &home(&root, 3)),
            (704, &home(&work, 4)),
            (704, &thread(OTHER)),
        ]);
        assert_eq!(told(701).as_deref(), Some("codex-3"));
        assert_eq!(told(702).as_deref(), Some("codex-0"));
        // Both at once is no answer.
        assert_eq!(told(703), None);

        // Its conversation is the one it alone may write, once that has a
        // transcript. Without one, cswap says it cannot tell.
        let talk = |pid| crate::sessions::talk(Harness::Codex, pid, &work.config_dir());
        assert_eq!(talk(701), Talk::Unknown);
        let days = work.config_dir().join("sessions/2026/12/19");
        fs::create_dir_all(&days).unwrap();
        let rollout = |id: &str, parent: &str| {
            fs::write(
                days.join(format!("rollout-2026-12-19T15-12-34-{id}.jsonl")),
                format!(r#"{{"payload":{{"id":"{id}","parent_thread_id":{parent}}}}}"#),
            )
            .unwrap();
        };
        rollout(ID, "null");
        assert!(matches!(talk(701), Talk::Open { id, .. } if id == ID));
        // Only a helper's transcript, and a Codex that holds no such lock.
        rollout(OTHER, &format!(r#""{ID}""#));
        assert_eq!(talk(704), Talk::Unknown);
        assert_eq!(talk(702), Talk::Unknown);
    }

    /// Where an agent ran is written down for a hidden one too, but only
    /// with the launch's own word for it, and only on the account's own dir.
    #[test]
    fn a_hidden_launch_is_sighted_with_its_conversation() {
        const THIRD: &str = "01a28dae-84fa-7002-a040-6d29741736a6";
        let _sb = Sandbox::new();
        let (root, work) = (account(Harness::Codex, 0), account(Harness::Codex, 3));
        boot("one");
        for pid in [801, 802] {
            hide(&process(pid, 10, &work, None));
        }
        let helper = process(803, 801, &work, Some(801));
        fs::write(helper.join("comm"), "helper").unwrap();
        launched(&root, 804, |cmd| {
            cmd.env("CODEX_HOME", "/isolated");
        });
        let thread = |acc: &Account, id: &str| {
            let sessions = acc.config_dir().join("sessions");
            fs::create_dir_all(&sessions).unwrap();
            fs::write(
                sessions.join(format!("rollout-1-{id}.jsonl")),
                format!(r#"{{"payload":{{"id":"{id}"}}}}"#),
            )
            .unwrap();
            let file = format!("thread-writer-locks/{id}.lock");
            acc.config_dir().join(file)
        };
        lock(&[
            (801, &thread(&work, ID)),
            (802, &work.config_dir().join("tmp/arg0/codex-arg0x/.lock")),
            (802, &thread(&work, OTHER)),
            (804, &thread(&root, THIRD)),
        ]);
        let reg = Registry::from_accounts(vec![root, work]);
        // 802's account and conversation are known, but not its launch.
        assert_eq!(account_of(&reg, 802).as_deref(), Some("codex-3"));
        assert_eq!(
            launched_conversations(&reg),
            [Conversation {
                harness: Harness::Codex,
                session: ID.into(),
                account: "codex-3".into()
            }]
        );
    }

    /// A shell in a herdr terminal leads the session of what it starts.
    #[test]
    fn a_hidden_agent_is_in_the_terminal_of_its_session() {
        let _sb = Sandbox::new();
        let work = account(Harness::Codex, 3);
        let stat = |pid: u32, session: u32| {
            let line = format!("{pid} (x) S 1 {pid} {session} 34816 {pid} 0");
            fs::write(proc_dir().join(format!("{pid}/stat")), line).unwrap();
        };
        let shell = process(900, 1, &work, None);
        fs::write(shell.join("environ"), "HC_TERMINAL_ID=t9\0").unwrap();
        process(901, 900, &work, None);
        hide(&process(902, 900, &work, None));
        hide(&process(903, 900, &work, None));
        for (pid, session) in [(900, 900), (901, 900), (902, 900), (903, 903)] {
            stat(pid, session);
        }
        let terminal = crate::sessions::terminal_of;
        assert_eq!(terminal(902).as_deref(), Some("t9"));
        // One that shows its environment has said it all, and one that leads
        // its own session has no other program to ask.
        assert_eq!(terminal(901), None);
        assert_eq!(terminal(903), None);
    }

    #[test]
    fn sightings_require_cswap_launch_and_current_claude_session() {
        let _sb = Sandbox::new();
        let root = account(Harness::Claude, 0);
        let managed = account(Harness::Claude, 1);
        let sessions = managed.config_dir().join("sessions");
        fs::create_dir_all(&sessions).unwrap();
        fs::create_dir_all(root.config_dir().join("sessions")).unwrap();
        for (pid, launch_pid) in [
            (101, Some(101)),
            (102, Some(101)),
            (103, Some(103)),
            (104, None),
            (105, Some(105)),
            (106, Some(106)),
            (107, Some(107)),
        ] {
            let dir = process(pid, if pid == 101 { 10 } else { 101 }, &managed, launch_pid);
            let (session, ticks) = match pid {
                103 => (OTHER, "123"),
                105 => (OTHER, "12"), // a prior use of this PID
                _ => (ID, "123"),
            };
            fs::write(
                sessions.join(format!("{pid}.json")),
                format!(r#"{{"pid":{pid},"sessionId":"{session}","procStart":"{ticks}"}}"#),
            )
            .unwrap();
            if pid == 106 {
                fs::write(dir.join("environ"), format!(
                    "CSWAP_ACCOUNT=claude-1\0CSWAP_LAUNCH_REPLAY={{\"pid\":106,\"options\":[\"--cswap-replay\"]}}\0CLAUDE_CONFIG_DIR={}",
                    root.config_dir().display(),
                )).unwrap();
            }
            if pid == 107 {
                fs::write(
                    sessions.join("107.json"),
                    format!(r#"{{"pid":107,"sessionId":"{OTHER}","startedAt":999}}"#),
                )
                .unwrap();
            }
        }
        process(110, 10, &root, Some(110));
        fs::write(
            root.config_dir().join("sessions/110.json"),
            format!(r#"{{"pid":110,"sessionId":"{ID}","startedAt":1001}}"#),
        )
        .unwrap();
        let registry = Registry::from_accounts(vec![root, managed]);
        for pid in [102, 104, 105, 106, 107] {
            assert!(
                launched_conversation(&registry, pid, Harness::Claude).is_none(),
                "unexpected sighting for {pid}"
            );
        }
        let mut reused = registry.get("claude-1").unwrap().clone();
        reused.meta.created_at = chrono::DateTime::from_timestamp(2, 0);
        let reused = Registry::from_accounts(vec![reused]);
        assert!(launched_conversations(&reused).is_empty());
        assert_eq!(
            launched_conversations(&registry),
            [
                Conversation {
                    harness: Harness::Claude,
                    session: OTHER.into(),
                    account: "claude-1".into()
                },
                Conversation {
                    harness: Harness::Claude,
                    session: ID.into(),
                    account: "claude-0".into()
                },
                Conversation {
                    harness: Harness::Claude,
                    session: ID.into(),
                    account: "claude-1".into()
                },
            ]
        );
    }

    #[test]
    fn sightings_use_live_antigravity_codex_and_grok_evidence() {
        let sb = Sandbox::new();
        let agy = account(Harness::Agy, 2);
        let codex = account(Harness::Codex, 3);
        let grok = account(Harness::Grok, 4);
        let agy_path = process(201, 10, &agy, Some(201));
        let lock = agy
            .config_dir()
            .join(format!("antigravity-cli/presence/{ID}.lock"));
        fd(&agy_path, 0, &lock);
        let override_path = process(202, 10, &agy, Some(202));
        fs::write(
            override_path.join("cmdline"),
            format!(
                "agy\0--gemini_dir={}\0--gemini_dir=/different\0",
                agy.config_dir().display()
            ),
        )
        .unwrap();
        fd(
            &override_path,
            0,
            &agy.config_dir()
                .join(format!("antigravity-cli/conversations/{OTHER}.db")),
        );

        let rollout = sb.root().join(format!("rollout-{ID}.jsonl"));
        let another = sb.root().join(format!("rollout-{OTHER}.jsonl"));
        for (file, id) in [(&rollout, ID), (&another, OTHER)] {
            fs::write(
                file,
                format!(r#"{{"type":"session_meta","payload":{{"id":"{id}"}}}}"#),
            )
            .unwrap();
        }
        let codex_path = process(301, 10, &codex, Some(301));
        rollout_fd(&codex_path, 0, &rollout, libc::O_RDWR);
        rollout_fd(&codex_path, 1, &another, libc::O_RDONLY);
        let ambiguous = process(302, 10, &codex, Some(302));
        rollout_fd(&ambiguous, 0, &rollout, libc::O_WRONLY);
        rollout_fd(&ambiguous, 1, &another, libc::O_RDWR);
        let idle = process(303, 10, &codex, Some(303));
        fs::write(idle.join("cmdline"), format!("codex\0resume\0{OTHER}\0")).unwrap();

        process(401, 10, &grok, Some(401));
        process(402, 10, &grok, Some(402));
        process(403, 10, &grok, Some(403));
        fs::create_dir_all(grok.config_dir()).unwrap();
        fs::write(
            grok.config_dir().join("active_sessions.json"),
            // A recent write from 401 cannot make the old PID record current.
            format!(
                r#"[
                {{"pid":401,"pid_start":123,"session_id":"{OTHER}"}},
                {{"pid":402,"pid_start":122,"session_id":"{ID}"}},
                {{"pid":403,"session_id":"{ID}"}}
            ]"#
            ),
        )
        .unwrap();

        assert_eq!(
            launched_conversations(&Registry::from_accounts(vec![agy, codex, grok])),
            [
                Conversation {
                    harness: Harness::Codex,
                    session: ID.into(),
                    account: "codex-3".into()
                },
                Conversation {
                    harness: Harness::Agy,
                    session: ID.into(),
                    account: "agy-2".into()
                },
                Conversation {
                    harness: Harness::Grok,
                    session: OTHER.into(),
                    account: "grok-4".into()
                },
            ]
        );
    }

    #[test]
    fn usage_round_salvages_the_journal_and_records_without_any_quota_fetch() {
        let sb = Sandbox::new();
        let native = sb.native(Harness::Agy);
        let account = account(Harness::Agy, 0);
        let process = process(501, 10, &account, Some(501));
        fd(
            &process,
            0,
            &native.join(format!("antigravity-cli/presence/{ID}.lock")),
        );

        let usage = crate::paths::usage_dir();
        fs::create_dir_all(&usage).unwrap();
        let journal = usage.join("spaces.jsonl");
        fs::write(&journal, format!(
            "{{corrupt}}\n{{\"agent\":\"agy\",\"session_id\":\"{OTHER}\",\"account\":\"agy-0\",\"first_seen\":1,\"last_seen\":1}}\n{{interrupted"
        )).unwrap();
        let round = crate::usage::sampler::run().unwrap();
        assert!(round.fetched.is_empty());
        assert!(round.errors.is_empty(), "{:?}", round.errors);
        let journal = fs::read_to_string(journal).unwrap();
        let sightings: Vec<crate::usage::spaces::Sighting> = journal
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(sightings.len(), 2);
        assert!(sightings.iter().any(|s| s.session_id == OTHER));
        let sighting = sightings.iter().find(|s| s.session_id == ID).unwrap();
        assert_eq!(
            (
                sighting.agent.as_str(),
                sighting.session_id.as_str(),
                sighting.account.as_str()
            ),
            ("agy", ID, "agy-0")
        );
        assert!(sighting.account_only && sighting.space.is_none() && sighting.tab.is_none());
    }
}
