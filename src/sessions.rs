//! Which accounts have an agent running right now.
//!
//! Linux reads `/proc`: a process counts when its name is one of the harness's
//! binaries, and its environment says which config dir it was started on. That
//! finds every session, however it was started. An agent can hide both, as
//! Codex does; then what its launch left behind says it (`launched`), or the
//! locks it holds (`locks`).
//!
//! Other systems cannot read another process's environment, so there cswap
//! notes each launch it makes in `~/.cswap/run/<pid>` and reports the ones
//! whose process is still alive. A session started without cswap is not seen
//! there.

use std::collections::HashMap;

#[cfg(not(target_os = "linux"))]
use crate::store::Registry;

/// What cswap and herdr tell an agent in its environment: the account it runs
/// on, and the terminal it runs in.
#[cfg(target_os = "linux")]
const ACCOUNT: &str = "CSWAP_ACCOUNT";
const TERMINAL: &str = "HC_TERMINAL_ID";

/// Account key -> pids of the agents running on it.
pub type Live = HashMap<String, Vec<u32>>;

#[cfg(target_os = "linux")]
mod launched;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod locks;
mod title;

pub use title::title;

#[cfg(target_os = "linux")]
pub(crate) use linux::launched_conversations;
#[cfg(target_os = "linux")]
pub use linux::{account_of, scan, untold};

/// The agents of `h` whose account cannot be told. Only Linux sees an agent
/// cswap did not start.
#[cfg(not(target_os = "linux"))]
pub fn untold(_reg: &Registry, _h: crate::harness::Harness) -> Vec<u32> {
    Vec::new()
}

#[cfg(not(target_os = "linux"))]
pub fn scan(reg: &Registry) -> Live {
    let mut live = Live::new();
    let Ok(entries) = std::fs::read_dir(run_dir()) else {
        return live;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry.file_name().to_string_lossy().parse::<u32>().ok() else {
            continue;
        };
        if !crate::platform::pid_alive(pid) {
            let _ = std::fs::remove_file(entry.path());
            continue;
        }
        let Ok(key) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        let key = key.trim();
        if reg.get(key).is_some() {
            live.entry(key.to_string()).or_default().push(pid);
        }
    }
    for pids in live.values_mut() {
        pids.sort_unstable();
    }
    live
}

/// The account whose agent `pid` is. Here that takes the whole list of
/// launches cswap noted.
#[cfg(not(target_os = "linux"))]
pub fn account_of(reg: &Registry, pid: u32) -> Option<String> {
    scan(reg)
        .into_iter()
        .find(|(_, pids)| pids.contains(&pid))
        .map(|(key, _)| key)
}

fn run_dir() -> std::path::PathBuf {
    crate::paths::root().join("run")
}

/// Note that this process is about to become `cmd`, an agent on `acc`. On
/// Linux the note is read only for an agent that hides its process. Best
/// effort: a launch never fails because the note could not be written.
pub fn register(acc: &crate::store::Account, cmd: &std::process::Command) {
    #[cfg(not(target_os = "linux"))]
    {
        let path = run_dir().join(std::process::id().to_string());
        let _ = crate::fsx::write_private(&path, acc.key().as_bytes());
        let _ = cmd;
    }
    #[cfg(target_os = "linux")]
    launched::write_note(acc.harness, cmd);
}

/// What can be said about one running agent: where it runs and since when.
#[derive(Debug, Clone, Default)]
pub struct Details {
    pub cwd: Option<std::path::PathBuf>,
    pub started: Option<chrono::DateTime<chrono::Utc>>,
}

pub fn details(pid: u32) -> Details {
    #[cfg(target_os = "linux")]
    {
        let dir = proc_dir().join(pid.to_string());
        Details {
            cwd: std::fs::read_link(dir.join("cwd"))
                .ok()
                .or_else(|| launched::noted_cwd(pid)),
            // The directory appears when the process does.
            started: std::fs::metadata(&dir)
                .and_then(|m| m.modified())
                .ok()
                .map(chrono::DateTime::<chrono::Utc>::from),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let started = std::fs::metadata(run_dir().join(pid.to_string()))
            .and_then(|m| m.modified())
            .ok()
            .map(chrono::DateTime::<chrono::Utc>::from);
        Details { cwd: None, started }
    }
}

// --------------------------------------------------------------- conversations

/// The conversation a running agent is in, as far as disk can tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Talk {
    /// Nothing has been said yet: a fresh start loses nothing.
    Fresh,
    /// A conversation, and the arguments that open it again on any account.
    Open { id: String, resume: Vec<String> },
    /// cswap cannot tell. Never guessed: resuming the wrong conversation
    /// looks right and is not.
    Unknown,
}

impl Talk {
    pub fn word(&self) -> &'static str {
        match self {
            Talk::Fresh => "fresh",
            Talk::Open { .. } => "open",
            Talk::Unknown => "unknown",
        }
    }

    fn open(id: String, flag: &str) -> Talk {
        Talk::Open {
            resume: vec![flag.to_string(), id.clone()],
            id,
        }
    }
}

pub(crate) fn proc_dir() -> std::path::PathBuf {
    std::env::var_os("CSWAP_PROC")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("/proc"))
}

/// The files a process holds open. `None` when that cannot be read, which is
/// every system but Linux.
fn open_files(pid: u32) -> Option<Vec<std::path::PathBuf>> {
    Some(file_descriptors(pid)?.map(|(_, target)| target).collect())
}

fn file_descriptors(
    pid: u32,
) -> Option<impl Iterator<Item = (std::path::PathBuf, std::path::PathBuf)>> {
    let entries = std::fs::read_dir(proc_dir().join(pid.to_string()).join("fd")).ok()?;
    Some(entries.flatten().filter_map(|entry| {
        let fd = entry.path();
        let target = std::fs::read_link(&fd).ok()?;
        Some((fd, target))
    }))
}

pub fn command_line(pid: u32) -> Vec<String> {
    std::fs::read(proc_dir().join(pid.to_string()).join("cmdline"))
        .map(|raw| {
            raw.split(|b| *b == 0)
                .map(|a| String::from_utf8_lossy(a).to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// One variable of a process's environment, where the system lets cswap
/// read it, or the process's launch left it behind.
pub fn env_of(pid: u32, name: &str) -> Option<String> {
    #[cfg(target_os = "linux")]
    let environ = launched::environ(pid)?;
    #[cfg(target_os = "linux")]
    let environ = environ.raw();
    #[cfg(not(target_os = "linux"))]
    let environ = &std::fs::read(proc_dir().join(pid.to_string()).join("environ")).ok()?;
    env_value(environ, name).map(|value| String::from_utf8_lossy(value).into_owned())
}

/// The herdr terminal the agent `pid` runs in. For an agent that hides its
/// environment, the program that leads its session also tells: herdr gives
/// each terminal a session of its own.
pub fn terminal_of(pid: u32) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let environ = launched::environ(pid)?;
        if let Some(terminal) = env_var(environ.raw(), TERMINAL) {
            return Some(terminal.to_owned());
        }
        if matches!(environ, launched::Environ::Own(_)) {
            return None;
        }
        let leader = u32::try_from(proc_stat(pid)?.session).ok()?;
        (leader != pid).then(|| env_of(leader, TERMINAL))?
    }
    #[cfg(not(target_os = "linux"))]
    env_of(pid, TERMINAL)
}

/// Is `pid` a process of this user that has not ended? Anyone may read the
/// answer, also of a process that hides the rest.
#[cfg(unix)]
pub(crate) fn ours(pid: u32) -> bool {
    let file = proc_dir().join(pid.to_string()).join("status");
    let Ok(status) = std::fs::read_to_string(file) else {
        return false;
    };
    let field = |name: &str, at: usize| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name))?
            .split_whitespace()
            .nth(at)
    };
    // `Uid:` has the real, the effective, the saved and the file system's.
    // SAFETY: `geteuid` takes nothing and cannot fail.
    let me = unsafe { libc::geteuid() };
    field("Uid:", 1).and_then(|uid| uid.parse().ok()) == Some(me)
        && field("State:", 0).is_some_and(|state| !matches!(state, "Z" | "X" | "x"))
}

#[cfg(not(unix))]
pub(crate) fn ours(_pid: u32) -> bool {
    false
}

/// The name of the program a process runs.
pub(crate) fn program(pid: u32) -> Option<String> {
    let name = std::fs::read_to_string(proc_dir().join(pid.to_string()).join("comm")).ok()?;
    Some(name.trim().to_owned())
}

fn env_value<'a>(environ: &'a [u8], name: &str) -> Option<&'a [u8]> {
    environ
        .split(|b| *b == 0)
        .find_map(|pair| pair.strip_prefix(name.as_bytes())?.strip_prefix(b"="))
}

#[cfg(target_os = "linux")]
fn env_var<'a>(environ: &'a [u8], name: &str) -> Option<&'a str> {
    std::str::from_utf8(env_value(environ, name)?).ok()
}

fn stat(pid: u32) -> Option<String> {
    let stat = std::fs::read_to_string(proc_dir().join(pid.to_string()).join("stat")).ok()?;
    // `pid (name) state ppid ...`, and the name may hold spaces and brackets.
    Some(stat[stat.rfind(')')? + 1..].to_owned())
}

/// When a process started, in clock ticks since boot (/proc/PID/stat
/// field 22), where the system lets cswap read it.
pub(crate) fn start_ticks(pid: u32) -> Option<u64> {
    stat(pid)?.split_whitespace().nth(19)?.parse().ok()
}

/// A process, once for all time: the boot, its pid, and when it started
/// in the kernel's clock, which neither a suspend nor a set clock moves.
/// None where /proc cannot say.
pub(crate) fn process_id(pid: u32) -> Option<String> {
    Some(format!("{}:{pid}:{}", boot_id()?, start_ticks(pid)?))
}

fn boot_id() -> Option<String> {
    let boot = std::fs::read_to_string(
        proc_dir()
            .join("sys")
            .join("kernel")
            .join("random")
            .join("boot_id"),
    )
    .ok()?;
    Some(boot.trim().to_owned())
}

/// The parent of a process, where the system lets cswap read it.
pub fn parent(pid: u32) -> Option<u32> {
    stat(pid)?.split_whitespace().nth(1)?.parse().ok()
}

/// What `/proc/<pid>/stat` says of a process, after its name.
struct ProcStat {
    state: char,
    pgrp: i64,
    session: i64,
    tty: i64,
    /// The foreground process group of its terminal.
    tpgid: i64,
}

fn proc_stat(pid: u32) -> Option<ProcStat> {
    let stat = stat(pid)?;
    // state ppid pgrp session tty_nr tpgid ...
    let mut f = stat.split_whitespace();
    let state = f.next()?.chars().next()?;
    let mut num = || f.next()?.parse::<i64>().ok();
    let _ppid = num()?;
    Some(ProcStat {
        state,
        pgrp: num()?,
        session: num()?,
        tty: num()?,
        tpgid: num()?,
    })
}

/// The program that gets what is typed in the terminal `pid` runs in: the
/// leader of the terminal's foreground process group, as the kernel has it
/// now. Only a leader that runs (not a zombie), leads that group, and sits
/// in the same session and on the same terminal as `pid` counts: a number
/// left over from a group that ended may name another program by now. None
/// where the system does not tell, or when no such program runs.
pub fn foreground_of(pid: u32) -> Option<u32> {
    let term = proc_stat(pid)?;
    if term.tty == 0 {
        return None;
    }
    let leader = u32::try_from(term.tpgid).ok().filter(|&p| p > 0)?;
    let l = proc_stat(leader)?;
    let runs = !matches!(l.state, 'Z' | 'X' | 'x');
    (runs && l.pgrp == term.tpgid && l.session == term.session && l.tty == term.tty)
        .then_some(leader)
}

/// A session id as the agents write them: hex digits and dashes.
pub(crate) fn is_id(text: &str) -> bool {
    text.len() >= 16 && text.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// Which conversation the agent `pid` of `h` is in. `config_dir` is the dir
/// it runs on; the files read here are shared by every account of the agent.
pub fn talk(h: crate::harness::Harness, pid: u32, config_dir: &std::path::Path) -> Talk {
    use crate::harness::Harness;
    match h {
        Harness::Claude => claude_talk(pid, config_dir),
        Harness::Codex => codex_talk(pid, config_dir),
        Harness::Grok => grok_talk(pid, config_dir),
        Harness::Agy => agy_talk(pid),
    }
}

/// Claude Code notes each running session in `sessions/<pid>.json`. The
/// conversation can be resumed once its transcript exists.
fn claude_talk(pid: u32, config_dir: &std::path::Path) -> Talk {
    let Some(session) = claude_session(pid, config_dir) else {
        return Talk::Unknown;
    };
    let id = session.session_id;
    let Ok(projects) = std::fs::read_dir(config_dir.join("projects")) else {
        return Talk::Fresh;
    };
    let file = format!("{id}.jsonl");
    if projects.flatten().any(|p| p.path().join(&file).is_file()) {
        Talk::open(id, "--resume")
    } else {
        Talk::Fresh
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeSession {
    session_id: String,
    #[cfg(target_os = "linux")]
    pid: Option<u32>,
    #[cfg(target_os = "linux")]
    proc_start: Option<String>,
    #[cfg(target_os = "linux")]
    started_at: Option<i64>,
}

fn claude_session(pid: u32, config_dir: &std::path::Path) -> Option<ClaudeSession> {
    let raw = std::fs::read(config_dir.join("sessions").join(format!("{pid}.json"))).ok()?;
    let session: ClaudeSession = serde_json::from_slice(&raw).ok()?;
    is_id(&session.session_id).then_some(session)
}

/// Codex keeps the transcript of its conversation open: a `rollout-*.jsonl`
/// whose first line names the session. A helper thread has a transcript of its
/// own, with a parent, and is not the conversation.
fn is_codex_rollout(path: &std::path::Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    name.starts_with("rollout-") && name.ends_with(".jsonl")
}

fn codex_open_sessions(
    files: Vec<std::path::PathBuf>,
) -> Option<Vec<(std::path::PathBuf, String)>> {
    use std::io::BufRead;

    let mut found = Vec::new();
    for path in files.into_iter().filter(|path| is_codex_rollout(path)) {
        let file = std::fs::File::open(&path).ok()?;
        let mut first = String::new();
        std::io::BufReader::new(file).read_line(&mut first).ok()?;
        let meta: serde_json::Value = serde_json::from_str(&first).ok()?;
        let payload = &meta["payload"];
        if !payload["parent_thread_id"].is_null() || payload["source"].is_object() {
            continue;
        }
        let id = payload["id"].as_str().filter(|id| is_id(id))?.to_owned();
        found.push((path, id));
    }
    Some(found)
}

fn codex_talk(pid: u32, config_dir: &std::path::Path) -> Talk {
    let files = open_files(pid);
    let hidden = files.is_none();
    #[cfg(target_os = "linux")]
    let files = files.or_else(|| locks::codex_rollouts(pid, config_dir));
    #[cfg(not(target_os = "linux"))]
    let _ = config_dir;
    let Some(found) = files.and_then(codex_open_sessions) else {
        return Talk::Unknown;
    };
    if hidden && found.is_empty() {
        return Talk::Unknown;
    }
    let newest = found
        .into_iter()
        .map(|(path, id)| {
            let changed = std::fs::metadata(path)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            (changed, id)
        })
        .max();
    if let Some((_, id)) = newest {
        return Talk::open(id, "resume");
    }
    // Resumed, and nothing written since: the command line still says which.
    let args = command_line(pid);
    match args.iter().position(|a| a == "resume") {
        Some(at) => match args.get(at + 1).filter(|id| is_id(id)) {
            Some(id) => Talk::open(id.clone(), "resume"),
            None => Talk::Unknown,
        },
        None => Talk::Fresh,
    }
}

/// Grok lists its running sessions in `active_sessions.json`, from the start.
fn grok_session(
    pid: u32,
    config_dir: &std::path::Path,
    current: impl Fn(&serde_json::Value) -> bool,
) -> Option<String> {
    let raw = std::fs::read(config_dir.join("active_sessions.json")).ok()?;
    let all: Vec<serde_json::Value> = serde_json::from_slice(&raw).ok()?;
    let mut rows = all
        .iter()
        .filter(|s| s["pid"].as_u64() == Some(u64::from(pid)));
    let first = rows.next()?;
    let id = first["session_id"].as_str().filter(|id| is_id(id))?;
    (current(first) && rows.all(|row| row["session_id"].as_str() == Some(id) && current(row)))
        .then(|| id.to_owned())
}

fn grok_talk(pid: u32, config_dir: &std::path::Path) -> Talk {
    grok_session(pid, config_dir, |_| true)
        .map(|id| Talk::open(id, "--resume"))
        .unwrap_or(Talk::Unknown)
}

/// agy holds a presence lock or its conversation's database open. Only
/// those files can tell which conversation is open now.
fn agy_talk(pid: u32) -> Talk {
    let Some(files) = open_files(pid) else {
        return Talk::Unknown;
    };
    let mut ids: Vec<String> = files
        .iter()
        .filter(|p| {
            let Some(parent) = p.parent() else {
                return false;
            };
            let agy_dir = parent
                .parent()
                .and_then(|d| d.file_name())
                .is_some_and(|n| n == "antigravity-cli");
            let folder = parent.file_name().and_then(|n| n.to_str());
            let extension = p.extension().and_then(|ext| ext.to_str());
            agy_dir
                && matches!(
                    (folder, extension),
                    (Some("conversations"), Some("db" | "db-wal" | "db-shm"))
                        | (Some("presence"), Some("lock"))
                )
        })
        .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().to_string()))
        .filter(|id| is_id(id))
        .collect();
    ids.sort();
    ids.dedup();
    match ids.as_slice() {
        [id] => Talk::open(id.clone(), "--conversation"),
        _ => Talk::Unknown,
    }
}

#[cfg(test)]
mod talk_tests {
    use super::*;
    use crate::harness::Harness;
    use crate::testutil::Sandbox;
    use std::fs;

    const ID: &str = "32efd4c2-3347-4240-a60a-61b639bc1ece";
    const OTHER: &str = "01a1bf9a-76b0-7b43-bb3d-7bdb7ad98004";

    /// A process in the sandbox's `/proc` that holds `files` open.
    #[cfg(unix)]
    fn process(sb: &Sandbox, pid: u32, args: &[&str], files: &[&std::path::Path]) {
        let dir = sb.root().join("proc").join(pid.to_string());
        fs::create_dir_all(dir.join("fd")).unwrap();
        fs::write(dir.join("cmdline"), args.join("\0")).unwrap();
        for (n, file) in files.iter().enumerate() {
            std::os::unix::fs::symlink(file, dir.join("fd").join(n.to_string())).unwrap();
        }
    }

    #[test]
    fn claude_resumes_only_a_conversation_that_has_a_transcript() {
        let sb = Sandbox::new();
        let dir = sb.native(Harness::Claude);
        assert_eq!(talk(Harness::Claude, 7, &dir), Talk::Unknown);

        fs::create_dir_all(dir.join("sessions")).unwrap();
        fs::write(
            dir.join("sessions/7.json"),
            format!(r#"{{"pid":7,"sessionId":"{ID}"}}"#),
        )
        .unwrap();
        assert_eq!(talk(Harness::Claude, 7, &dir), Talk::Fresh);

        fs::create_dir_all(dir.join("projects/-home-me-code")).unwrap();
        fs::write(dir.join(format!("projects/-home-me-code/{ID}.jsonl")), "{}").unwrap();
        assert_eq!(
            talk(Harness::Claude, 7, &dir),
            Talk::Open {
                id: ID.to_string(),
                resume: vec!["--resume".to_string(), ID.to_string()],
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn codex_is_read_from_the_transcript_it_holds_open_not_its_helpers() {
        let sb = Sandbox::new();
        let dir = sb.native(Harness::Codex);
        let main = dir.join(format!("rollout-2026-10-31T04-33-55-{ID}.jsonl"));
        let helper = dir.join(format!("rollout-2026-11-09T14-48-53-{OTHER}.jsonl"));
        fs::write(
            &main,
            format!(r#"{{"type":"session_meta","payload":{{"id":"{ID}","source":"cli"}}}}"#),
        )
        .unwrap();
        fs::write(
            &helper,
            format!(
                r#"{{"type":"session_meta","payload":{{"id":"{OTHER}","parent_thread_id":"{ID}","source":{{"subagent":{{"other":"guardian"}}}}}}}}"#
            ),
        )
        .unwrap();

        // Nothing said yet: no transcript, no `resume` on the command line.
        process(&sb, 11, &["codex", "--no-daemon"], &[]);
        assert_eq!(talk(Harness::Codex, 11, &dir), Talk::Fresh);

        process(&sb, 12, &["codex"], &[&helper, &main]);
        assert_eq!(
            talk(Harness::Codex, 12, &dir),
            Talk::Open {
                id: ID.to_string(),
                resume: vec!["resume".to_string(), ID.to_string()],
            }
        );

        // Resumed and idle: the command line still names it.
        process(&sb, 13, &["codex", "--no-daemon", "resume", OTHER], &[]);
        assert!(matches!(talk(Harness::Codex, 13, &dir), Talk::Open { id, .. } if id == OTHER));

        // A process that cannot be read is not called fresh.
        assert_eq!(talk(Harness::Codex, 99, &dir), Talk::Unknown);
    }

    #[cfg(unix)]
    #[test]
    fn grok_and_agy_name_their_session_or_stay_unknown() {
        let sb = Sandbox::new();
        let grok = sb.native(Harness::Grok);
        assert_eq!(talk(Harness::Grok, 21, &grok), Talk::Unknown);
        fs::write(
            grok.join("active_sessions.json"),
            format!(r#"[{{"session_id":"{ID}","pid":21,"cwd":"/x"}}]"#),
        )
        .unwrap();
        assert!(matches!(talk(Harness::Grok, 21, &grok), Talk::Open { id, .. } if id == ID));
        assert_eq!(talk(Harness::Grok, 22, &grok), Talk::Unknown);

        let config = sb.native(Harness::Agy);
        let agy = config.join("antigravity-cli");
        fs::create_dir_all(agy.join("conversations")).unwrap();
        fs::create_dir_all(agy.join("presence")).unwrap();
        let db = agy.join(format!("conversations/{ID}.db"));
        let lock = agy.join(format!("presence/{ID}.lock"));
        let second = agy.join(format!("conversations/{OTHER}.db"));
        for f in [&db, &lock, &second] {
            fs::write(f, "").unwrap();
        }
        process(&sb, 31, &["agy", "-c"], &[&db, &lock]);
        assert_eq!(
            talk(Harness::Agy, 31, &config),
            Talk::Open {
                id: ID.to_string(),
                resume: vec!["--conversation".to_string(), ID.to_string()],
            }
        );
        process(&sb, 32, &["agy"], &[&db, &second]);
        assert_eq!(talk(Harness::Agy, 32, &config), Talk::Unknown);
        process(&sb, 33, &["agy", "-c"], &[]);
        assert_eq!(talk(Harness::Agy, 33, &config), Talk::Unknown);
        process(&sb, 34, &["agy", "--conversation", ID], &[]);
        process(&sb, 35, &["agy", &format!("--conversation={ID}")], &[]);
        process(
            &sb,
            36,
            &["agy", "--log-file", &format!("--conversation={ID}")],
            &[],
        );
        for pid in [34, 35, 36] {
            assert_eq!(talk(Harness::Agy, pid, &config), Talk::Unknown);
        }
        process(&sb, 37, &["agy", "--resume", OTHER], &[&lock]);
        assert_eq!(
            talk(Harness::Agy, 37, &config),
            Talk::open(ID.into(), "--conversation")
        );
        let log = agy.join(format!("conversations/{OTHER}.log"));
        fs::write(&log, "").unwrap();
        process(
            &sb,
            38,
            &["agy", "--log-file", log.to_str().unwrap()],
            &[&log],
        );
        assert_eq!(talk(Harness::Agy, 38, &config), Talk::Unknown);
    }
}
