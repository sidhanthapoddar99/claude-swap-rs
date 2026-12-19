//! What an agent was started with, also when the agent hides it.
//!
//! An agent can tell the kernel to keep its process private, as Codex does:
//! its environment, open files and working dir then read as "permission
//! denied", even for the user who started it. What the launch left behind
//! still tells:
//!
//! 1. The note cswap writes just before it becomes the agent. The pid and
//!    the start time stay the same when one program becomes another, so the
//!    note names that one process and no later one with its pid.
//! 2. For an agent started before there were notes: a program the agent
//!    started, when its inherited launch record names the agent's own pid.
//!    An agent sets some variables anew for its tools, so the config dir in
//!    a tool's environment is no evidence; the account's key is.
//!
//! Neither there: nothing is known, and no account is assumed. A process of
//! another user, or one that ended, is no agent of this user at all.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use super::{boot_id, env_var, ours, parent, proc_dir, run_dir, start_ticks};
use crate::harness::{launch, Harness};

/// The variables of a launch that cswap reads again later.
const KEPT: [&str; 4] = [
    super::ACCOUNT,
    crate::shim::GUARD,
    launch::REPLAY_ENV,
    super::TERMINAL,
];

type Vars = BTreeMap<String, String>;

/// The environment an agent was started with, by who tells it.
pub(super) enum Environ {
    /// The process itself: all of it.
    Own(Vec<u8>),
    /// The process hides it, and the note of its launch has the `KEPT`
    /// variables and the config dir the agent was given.
    Noted(Vec<u8>, Option<PathBuf>),
    /// The process hides it, and its children inherited the `KEPT` ones.
    /// They cannot say whether the user had set a config dir of their own.
    Children(Vec<u8>),
    /// The process hides it and nothing tells.
    Hidden,
}

impl Environ {
    pub(super) fn raw(&self) -> &[u8] {
        match self {
            Environ::Own(raw) | Environ::Noted(raw, _) | Environ::Children(raw) => raw,
            Environ::Hidden => &[],
        }
    }
}

/// None when there is no such process of this user.
pub(super) fn environ(pid: u32) -> Option<Environ> {
    match std::fs::read(proc_dir().join(pid.to_string()).join("environ")) {
        Ok(raw) => return Some(Environ::Own(raw)),
        Err(e) if e.kind() == ErrorKind::NotFound => return None,
        Err(_) if !ours(pid) => return None,
        Err(_) => {}
    }
    let ticks = start_ticks(pid);
    let raw = |vars: Vars| {
        vars.iter()
            .map(|(name, value)| format!("{name}={value}\0"))
            .collect::<String>()
            .into_bytes()
    };
    let told = match note(pid) {
        Some(note) => Environ::Noted(raw(note.env), note.config),
        None => from_children(pid).map_or(Environ::Hidden, |vars| Environ::Children(raw(vars))),
    };
    // The pid must still belong to the same process after the reading.
    Some(if ticks.is_some() && start_ticks(pid) == ticks {
        told
    } else {
        Environ::Hidden
    })
}

/// The `KEPT` variables as `pid`'s own children inherited them. Every child
/// that can speak for `pid` must name the same account. Any other variable
/// counts when the children that have it agree: a tool can be given another
/// terminal, or none.
fn from_children(pid: u32) -> Option<Vars> {
    let mut all: Vec<Vars> = Vec::new();
    for entry in std::fs::read_dir(proc_dir()).ok()?.flatten() {
        let Some(child) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else {
            continue;
        };
        if parent(child) != Some(pid) {
            continue;
        }
        let Ok(environ) = std::fs::read(entry.path().join("environ")) else {
            continue;
        };
        let named = env_var(&environ, launch::REPLAY_ENV)
            .is_some_and(|raw| launch::recorded_options(raw, pid).is_some());
        if named {
            all.push(
                KEPT.into_iter()
                    .filter_map(|name| Some((name.into(), env_var(&environ, name)?.into())))
                    .collect(),
            );
        }
    }
    let account = all.first()?.get(super::ACCOUNT)?;
    if all
        .iter()
        .any(|vars| vars.get(super::ACCOUNT) != Some(account))
    {
        return None;
    }
    let agreed = |name: &str| {
        let mut values = all.iter().filter_map(|vars| vars.get(name));
        let first = values.next()?;
        values.all(|v| v == first).then(|| first.clone())
    };
    Some(
        KEPT.into_iter()
            .filter_map(|name| Some((name.to_string(), agreed(name)?)))
            .collect(),
    )
}

// -------------------------------------------------------------------- notes

/// Where a pid means something: this boot, and this PID namespace. A
/// container counts its processes anew, and can share this home.
#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Place {
    boot: String,
    pids: PathBuf,
}

impl Place {
    fn here() -> Option<Place> {
        Some(Place {
            boot: boot_id()?,
            pids: std::fs::read_link(proc_dir().join("self/ns/pid")).ok()?,
        })
    }
}

/// A launch as cswap notes it in `~/.cswap/run`.
#[derive(Serialize, Deserialize)]
struct Note {
    place: Place,
    pid: u32,
    /// When the process started, in the kernel's clock.
    ticks: u64,
    env: Vars,
    /// The config dir the agent reads, whoever chose it.
    config: Option<PathBuf>,
    cwd: Option<PathBuf>,
}

/// Two PID namespaces can use one pid at once, so the name has both.
fn note_path(place: &Place, pid: u32) -> PathBuf {
    let digits: String = place
        .pids
        .to_string_lossy()
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    run_dir().join(format!("{digits}-{pid}"))
}

/// The note of the launch that became `pid`, and of no other process that
/// had or has its number.
fn note(pid: u32) -> Option<Note> {
    let place = Place::here()?;
    let raw = std::fs::read(note_path(&place, pid)).ok()?;
    let note: Note = serde_json::from_slice(&raw).ok()?;
    (note.place == place && note.pid == pid && start_ticks(pid) == Some(note.ticks)).then_some(note)
}

/// The dir `pid` was started in, as its launch noted it.
pub(super) fn noted_cwd(pid: u32) -> Option<PathBuf> {
    note(pid)?.cwd
}

/// A variable as `cmd` will get it: set or removed for it, else inherited.
fn given(cmd: &Command, name: &str) -> Option<OsString> {
    match cmd.get_envs().find(|(k, _)| *k == name) {
        Some((_, value)) => value.map(Into::into),
        None => std::env::var_os(name),
    }
}

/// The config dir `cmd`, an agent of `h`, will read: the one a flag or its
/// variable names, else the agent's own in the home it gets.
fn config_of(h: Harness, cmd: &Command) -> Option<PathBuf> {
    let named = if h == Harness::Agy {
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        launch::agy_config_dir(&args).map(PathBuf::from)
    } else {
        h.spec()
            .home_env
            .and_then(|name| given(cmd, name))
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
    };
    named.or_else(|| Some(Path::new(&given(cmd, "HOME")?).join(h.spec().native)))
}

/// Note that this process is about to become `cmd`, an agent of `h`, and
/// drop the notes of processes that ended. Best effort.
pub(super) fn write_note(h: Harness, cmd: &Command) {
    let pid = std::process::id();
    let (Some(place), Some(ticks)) = (Place::here(), start_ticks(pid)) else {
        return;
    };
    sweep(&place);
    let path = note_path(&place, pid);
    let note = Note {
        place,
        pid,
        ticks,
        env: KEPT
            .into_iter()
            .filter_map(|name| {
                let value = given(cmd, name)?.to_string_lossy().into_owned();
                Some((name.to_string(), value))
            })
            .collect(),
        config: config_of(h, cmd),
        cwd: std::env::current_dir().ok(),
    };
    if let Ok(raw) = serde_json::to_vec(&note) {
        let _ = crate::fsx::write_private_unsynced(&path, &raw);
    }
}

/// Delete the notes of processes that ended for certain. When in doubt, such
/// as for another PID namespace or a file that cannot be read now, a note
/// stays: a later boot clears it.
fn sweep(here: &Place) {
    let Ok(entries) = std::fs::read_dir(run_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        // A note on its way: see `fsx::write_private`.
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(raw) = std::fs::read(&path) else {
            continue;
        };
        let dead = match serde_json::from_slice::<Note>(&raw) {
            Err(_) => true,
            Ok(note) if note.place.boot != here.boot => true,
            Ok(note) if note.place.pids != here.pids => false,
            Ok(note) => ended(note.pid, note.ticks),
        };
        if dead {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Is the process that started at `ticks` as `pid` gone, for certain?
fn ended(pid: u32, ticks: u64) -> bool {
    let stat = proc_dir().join(pid.to_string()).join("stat");
    match std::fs::metadata(stat) {
        Err(e) => e.kind() == ErrorKind::NotFound,
        Ok(_) => start_ticks(pid).is_some_and(|now| now != ticks),
    }
}
