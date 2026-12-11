use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::harness::{launch, Harness};
use crate::store::{Account, Registry};

use super::{
    claude_session, codex_open_sessions, command_line, env_value, env_var, file_descriptors,
    grok_session, is_codex_rollout, proc_dir, stat, Live, Talk,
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

/// The account the agent `pid` of `h` runs on, by the config dir its
/// environment or command line names.
fn account_key(reg: &Registry, pid: u32, h: Harness, path: &Path) -> Option<String> {
    let environ = fs::read(path.join("environ")).ok()?;
    let args;
    let dir = if h == Harness::Agy {
        args = command_line(pid);
        launch::agy_config_dir(args.get(1..).unwrap_or_default()).map(Path::new)
    } else {
        h.spec().home_env.and_then(|name| env_path(&environ, name))
    };
    reg.of(h)
        .find(|a| match dir {
            Some(dir) => !a.is_native() && a.config_dir() == dir,
            None => a.is_native(),
        })
        .map(Account::key)
}

pub fn scan(reg: &Registry) -> Live {
    let mut live = Live::new();
    for (pid, h, path) in agents() {
        if let Some(key) = account_key(reg, pid, h, &path) {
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
    let (pid, h, path) = agent(pid)?;
    account_key(reg, pid, h, &path)
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Conversation {
    pub harness: Harness,
    pub session: String,
    pub account: String,
}

pub(crate) fn launched_conversations(reg: &Registry) -> Vec<Conversation> {
    let mut conversations: Vec<_> = agents()
        .filter_map(|(pid, h, path)| launched_conversation(reg, pid, h, &path))
        .collect();
    conversations.sort_unstable();
    conversations.dedup();
    conversations
}

fn start_ticks(pid: u32) -> Option<u64> {
    // /proc/PID/stat field 22 is the process start time in clock ticks.
    stat(pid)?.split_whitespace().nth(19)?.parse().ok()
}

fn launched_conversation(
    reg: &Registry,
    pid: u32,
    h: Harness,
    path: &Path,
) -> Option<Conversation> {
    let start = start_ticks(pid)?;
    let environ = fs::read(path.join("environ")).ok()?;
    let var = |name| env_var(&environ, name);
    // A plain binary started by an agent can inherit its account and env.
    // Only an actual cswap launch writes the replay marker for this PID.
    launch::recorded_options(var(launch::REPLAY_ENV)?, pid)?;
    let account = reg.get(var("CSWAP_ACCOUNT")?).filter(|a| a.harness == h)?;
    let launched_at = var(crate::shim::GUARD)
        .and_then(|guard| guard.split_once(':'))
        .and_then(|(_, time)| time.parse::<i64>().ok());
    if account
        .meta
        .created_at
        .is_some_and(|created| launched_at.is_none_or(|at| at < created.timestamp_millis()))
        || !matches_config(pid, account, &environ)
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
            let sessions = codex_open_sessions(writable_rollouts(pid)?)?;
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
                launched_conversation(
                    &registry,
                    pid,
                    Harness::Claude,
                    &proc_dir().join(pid.to_string())
                )
                .is_none(),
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
