//! Where a restored agent is now. Herdr gives a new terminal a new address,
//! and all it says of the old one is that it stopped. So a restore leaves the
//! new address on the old terminal, as a label that `hc get` shows, and tells
//! the agent that started it, when that one is awake.

use std::collections::BTreeMap;
use std::process::{Command, Stdio};

use crate::herdr::{hc, Terminal};
use crate::herdr_saved::{Did, Outcome};
use crate::herdr_sleep;

/// On a terminal that ended with a stop of herdr: the address its agent has
/// now.
const NOW_LABEL: &str = "cswap.now";

/// An agent that has a new address.
#[derive(Debug, PartialEq, Eq)]
struct Moved<'a> {
    name: Option<&'a str>,
    old: &'a str,
    new: &'a str,
    asleep: bool,
}

fn moved(o: &Outcome) -> Option<Moved<'_>> {
    match &o.did {
        Did::Run { address } if !address.is_empty() && *address != o.saved.terminal => {
            Some(Moved {
                name: o.saved.name.as_deref(),
                old: &o.saved.terminal,
                new: address,
                asleep: o.entry.asleep,
            })
        }
        _ => None,
    }
}

/// What the agent that started `agents` is told.
fn news(agents: &[Moved<'_>]) -> String {
    let list: Vec<String> = agents
        .iter()
        .map(|a| {
            let name = a.name.map(|n| format!("{n}: ")).unwrap_or_default();
            let asleep = if a.asleep { ", asleep" } else { "" };
            format!("{name}{} is now {}{asleep}", a.old, a.new)
        })
        .collect();
    let wake = if agents.iter().any(|a| a.asleep) {
        " One that is asleep keeps its conversation, and `hc send <address> \"…\"` wakes it."
    } else {
        ""
    };
    format!(
        "[cswap, not a person; no answer needed] herdr was restarted, and agents you started \
         came back at a new address. {}.{wake}",
        list.join("; ")
    )
}

/// Can `parent` be told? Only an agent that is awake: a word typed at a
/// sleeper wakes it, and a shell would run it.
fn listens(parent: &str) -> bool {
    matches!(Terminal::lookup(parent), Ok(Some(t))
        if t.live && t.status.is_some() && !t.front_shell && !herdr_sleep::is_sleeper(&t))
}

/// Type `text` at `to`. `hc send` waits for a person's unfinished draft, up
/// to a minute, and a restore does not.
fn send(to: &str, text: &str) {
    let bin = std::env::var_os("CSWAP_HC").unwrap_or_else(|| "hc".into());
    let child = Command::new(bin)
        .args(["send", to, text])
        .env_remove("HC_TERMINAL_ID")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut child) = child {
        std::thread::spawn(move || child.wait());
    }
}

/// Say where the agents of a restore are now. Best effort: they are back all
/// the same.
pub(crate) fn tell(done: &[Outcome]) {
    let me = std::env::var("HC_TERMINAL_ID").unwrap_or_default();
    let mut by_parent: BTreeMap<&str, Vec<Moved<'_>>> = BTreeMap::new();
    for o in done {
        let Some(agent) = moved(o) else { continue };
        let _ = hc(&["label", agent.old, &format!("{NOW_LABEL}={}", agent.new)]);
        // Who ran the restore reads it there.
        if let Some(parent) = o.parent.as_deref().filter(|p| o.saved.notify && *p != me) {
            by_parent.entry(parent).or_default().push(agent);
        }
    }
    for (parent, agents) in by_parent {
        if listens(parent) {
            send(parent, &news(&agents));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_news_names_each_agent_by_its_old_and_new_address() {
        let agent = |name, old, new, asleep| Moved {
            name,
            old,
            new,
            asleep,
        };
        let text = news(&[
            agent(Some("build"), "t7", "t9", true),
            agent(None, "t8", "t10", false),
        ]);
        assert!(
            text.contains("build: t7 is now t9, asleep; t8 is now t10."),
            "{text}"
        );
        assert!(text.contains("hc send"), "{text}");
        assert!(!news(&[agent(None, "t8", "t10", false)]).contains("hc send"));
    }
}
