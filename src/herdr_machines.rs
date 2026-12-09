//! Turning another herdr machine off and on. herdr can forget a machine
//! (`hc machine rm`, its terminals keep running there) but cannot pause one.
//! So "off" forgets it, after cswap has written down everything
//! `hc machine add` needs to bring it back under the same name, and "on"
//! adds it again from that record.
//!
//! The record lives in `~/.cswap/herdr-machines-off.json`, on the computer
//! that turned the machine off. It is cswap's file, not the layout's storage,
//! so a herdr update, a reset of its window or a new install of the layout
//! cannot lose it, and each step runs here in one process, in order: save and
//! read back, then forget; add, see it listed, then drop the record.
//!
//! A machine is never forgotten when its record would bring back something
//! else: when `hc machine ls` lists a field cswap does not know how to give
//! `hc machine add`, "off" refuses and says which.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{fsx, herdr, paths};

/// What `hc machine add` needs to bring a machine back as it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    /// Its name here: `devbox` in `devbox/t7`.
    pub name: String,
    /// How it is reached: an ssh target, or with `via` the command.
    pub target: String,
    #[serde(default)]
    pub via: bool,
    /// The hc session there; none for its default.
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub temporary: bool,
    /// What it called itself, shown while it is off.
    #[serde(default)]
    pub host: Option<String>,
    /// When it was turned off, in seconds since 1970.
    pub off_at: i64,
    /// An `on` at work: it adds the machine without holding the lock, so
    /// this marks the record taken meanwhile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<Claim>,
}

/// Who is turning a machine on, and since when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    pub pid: u32,
    /// Seconds since 1970.
    pub at: i64,
}

/// After this long a claim is taken to be from an `on` that died: an add
/// gives up long before (the layout waits two minutes).
const CLAIM_STALE_S: i64 = 600;

/// Is someone turning the machine on now?
pub(crate) fn claimed(s: &Saved, now: i64) -> bool {
    s.claim.as_ref().is_some_and(|c| now - c.at < CLAIM_STALE_S)
}

/// Is `m`, an entry of `hc machine ls`, the machine `s` brings back? A
/// machine of the same name reached another way is another machine.
pub(crate) fn same_machine(m: &Value, s: &Saved) -> bool {
    record(m, s.off_at).is_ok_and(|r| {
        r.name == s.name
            && r.target == s.target
            && r.via == s.via
            && r.session == s.session
            && r.temporary == s.temporary
    })
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Book {
    #[serde(default)]
    off: Vec<Saved>,
}

/// The fields of a `hc machine ls` entry that `hc machine add` takes back.
const GIVEN: [&str; 5] = ["name", "target", "via", "session", "temporary"];
/// The fields hc learns from the machine itself or from its line now; an
/// add learns them again.
const LEARNT: [&str; 8] = [
    "id",
    "host",
    "version",
    "keeps_running_after_logout",
    "logout_linger_user",
    "state",
    "since_ms",
    "why",
];

/// The record that brings back `m`, one entry of `hc machine ls --json`, or
/// why there can be none.
pub(crate) fn record(m: &Value, off_at: i64) -> Result<Saved, String> {
    let obj = m
        .as_object()
        .ok_or("hc lists it in a form cswap does not know")?;
    if let Some(k) = obj
        .keys()
        .find(|k| !GIVEN.contains(&k.as_str()) && !LEARNT.contains(&k.as_str()))
    {
        return Err(format!(
            "hc lists `{k}` for it, which cswap can't bring back"
        ));
    }
    let text = |k: &str| -> Result<Option<String>, String> {
        match obj.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(format!("hc lists `{k}` in a form cswap does not know")),
        }
    };
    let flag = |k: &str| -> Result<bool, String> {
        match obj.get(k) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(b)) => Ok(*b),
            Some(_) => Err(format!("hc lists `{k}` in a form cswap does not know")),
        }
    };
    let name = text("name")?.ok_or("hc lists it without a name")?;
    let target = text("target")?.ok_or("hc lists it without a target")?;
    Ok(Saved {
        name,
        target,
        via: flag("via")?,
        session: text("session")?,
        temporary: flag("temporary")?,
        host: text("host").ok().flatten(),
        off_at,
        claim: None,
    })
}

/// The `hc` arguments that add `s` back under its own name. Every value is
/// joined to its option (`--name=`), and the target goes after `--` (or as
/// `--via=`), so nothing that starts with `-` is read as an option.
pub(crate) fn add_args(s: &Saved) -> Vec<String> {
    let mut a: Vec<String> = vec!["machine".into(), "add".into(), format!("--name={}", s.name)];
    if let Some(session) = &s.session {
        a.push(format!("--session={session}"));
    }
    if s.temporary {
        a.push("--temp".into());
    }
    a.push("--json".into());
    if s.via {
        a.push(format!("--via={}", s.target));
    } else {
        a.push("--".into());
        a.push(s.target.clone());
    }
    a
}

fn file() -> std::path::PathBuf {
    paths::root().join("herdr-machines-off.json")
}

fn with_lock<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    fsx::with_lock(&paths::root().join("herdr-machines-lock"), f)
}

fn read() -> Result<Book> {
    Ok(fsx::read_json(&file())?.unwrap_or_default())
}

fn write(book: &Book) -> Result<()> {
    fsx::write_json(&file(), book)
}

/// The machines hc keeps here, as `hc machine ls --json` lists them.
fn listed() -> Result<Vec<Value>> {
    let out = herdr::hc(&["machine", "ls", "--json"])?;
    let v: Value = serde_json::from_str(&out).context("hc machine ls printed no JSON")?;
    match v.get("machines") {
        Some(Value::Array(ms)) => Ok(ms.clone()),
        _ => bail!("hc machine ls listed no machines array"),
    }
}

fn named<'a>(ms: &'a [Value], name: &str) -> Option<&'a Value> {
    ms.iter()
        .find(|m| m.get("name").and_then(Value::as_str) == Some(name))
}

/// Write down what brings `name` back, then forget it.
pub(crate) fn off(name: &str) -> Result<Saved> {
    with_lock(|| {
        let mut book = read()?;
        if book.off.iter().any(|s| s.name == name) {
            bail!("{name} stays on: an off machine is called {name} too; delete its record or rename this one first");
        }
        let ms = listed()?;
        let m = named(&ms, name).ok_or_else(|| anyhow!("no machine here is called {name}"))?;
        let saved = record(m, chrono::Utc::now().timestamp())
            .map_err(|why| anyhow!("{name} stays on: {why}"))?;
        book.off.push(saved.clone());
        write(&book)?;
        // Forget it only once the record reads back as written.
        let back = read()?;
        if !back.off.contains(&saved) {
            bail!(
                "{name} stays on: its record did not read back from {}",
                file().display()
            );
        }
        if let Err(e) = herdr::hc(&["machine", "rm", "--", name]) {
            book.off.retain(|s| s != &saved);
            write(&book)?;
            return Err(e.context(format!("{name} stays on")));
        }
        Ok(saved)
    })
}

/// Add `name` back from its record; the record goes once hc lists it again.
/// Returns its entry in `hc machine ls`, so its state (it may need a login).
/// The lock is held only to read and write the record: the add itself
/// (ssh, up to minutes) runs under a claim on the record instead.
pub(crate) fn on(name: &str) -> Result<Value> {
    let now = chrono::Utc::now().timestamp();
    let claim = Claim {
        pid: std::process::id(),
        at: now,
    };
    let saved = with_lock(|| {
        let mut book = read()?;
        let s = book
            .off
            .iter_mut()
            .find(|s| s.name == name)
            .ok_or_else(|| anyhow!("{name} is not off"))?;
        if claimed(s, now) {
            bail!("{name} is being turned on already");
        }
        s.claim = Some(claim.clone());
        let saved = s.clone();
        write(&book)?;
        Ok(saved)
    })?;
    let back = bring_back(&saved);
    with_lock(|| {
        let mut book = read()?;
        // Only our own claim: anything else means someone changed the record.
        let at = book
            .off
            .iter()
            .position(|s| s.name == name && s.claim.as_ref() == Some(&claim));
        match (&back, at) {
            (Ok(_), Some(at)) => {
                book.off.remove(at);
            }
            (Err(_), Some(at)) => book.off[at].claim = None,
            (_, None) => {}
        }
        write(&book)
    })?;
    back
}

/// Have hc keep `s` again, and return its entry once hc lists it.
fn bring_back(s: &Saved) -> Result<Value> {
    let name = &s.name;
    if let Some(m) = named(&listed()?, name) {
        if same_machine(m, s) {
            return Ok(m.clone());
        }
        bail!("{name} stays off: another machine is called {name} here now; rename it first");
    }
    let args = add_args(s);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    herdr::hc(&args).map_err(|e| e.context(format!("{name} stays off")))?;
    let ms = listed()?;
    named(&ms, name)
        .cloned()
        .ok_or_else(|| anyhow!("{name} stays off: hc added it, but does not list it"))
}

/// Drop the record of an off machine: cswap forgets it too.
pub(crate) fn forget(name: &str) -> Result<Saved> {
    with_lock(|| {
        let mut book = read()?;
        let at = book
            .off
            .iter()
            .position(|s| s.name == name)
            .ok_or_else(|| anyhow!("{name} is not off"))?;
        if claimed(&book.off[at], chrono::Utc::now().timestamp()) {
            bail!("{name} is being turned on now; delete it once that is done");
        }
        let gone = book.off.remove(at);
        write(&book)?;
        Ok(gone)
    })
}

/// Every machine: the ones hc keeps, each with whether it can be turned
/// off, and the ones that are off.
pub(crate) fn list() -> Result<Value> {
    let book = with_lock(read)?;
    let (ms, error) = match listed() {
        Ok(ms) => (ms, None),
        Err(e) => (Vec::new(), Some(format!("{e:#}"))),
    };
    let machines: Vec<Value> = ms
        .iter()
        .map(|m| {
            let mut v = m.clone();
            let why = record(m, 0).err();
            v["can_off"] = json!(why.is_none());
            v["off_why"] = json!(why);
            v
        })
        .collect();
    // A claim left by an `on` that died says nothing.
    let now = chrono::Utc::now().timestamp();
    let off: Vec<Saved> = book
        .off
        .into_iter()
        .map(|mut s| {
            if !claimed(&s, now) {
                s.claim = None;
            }
            s
        })
        .collect();
    Ok(json!({ "machines": machines, "off": off, "error": error }))
}

pub fn machine_cmd(what: &str, name: Option<&str>, as_json: bool) -> Result<()> {
    let need = || name.ok_or_else(|| anyhow!("name the machine"));
    let v = match what {
        "ls" => list()?,
        "off" => json!({ "off": off(need()?)? }),
        "on" => json!({ "on": on(need()?)? }),
        "forget" => json!({ "forgotten": forget(need()?)? }),
        _ => bail!("unknown machine command {what}"),
    };
    if as_json {
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    match what {
        "ls" => {
            for m in v["machines"].as_array().into_iter().flatten() {
                let name = m["name"].as_str().unwrap_or("?");
                let state = m["state"].as_str().unwrap_or("?").replace('_', " ");
                match m["off_why"].as_str() {
                    Some(why) => println!("{name:<20} {state}  (can't be turned off: {why})"),
                    None => println!("{name:<20} {state}"),
                }
            }
            for s in v["off"].as_array().into_iter().flatten() {
                println!("{:<20} off", s["name"].as_str().unwrap_or("?"));
            }
            if let Some(e) = v["error"].as_str() {
                println!("hc: {e}");
            }
        }
        "off" => println!(
            "{} is off: herdr forgot it, cswap keeps what brings it back. Its terminals keep running there.",
            need()?
        ),
        "on" => {
            let state = v["on"]["state"].as_str().unwrap_or("listed").replace('_', " ");
            println!("{} is back: {state}.", need()?);
        }
        _ => println!("Forgot {}: cswap no longer keeps it.", need()?),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn devbox() -> Value {
        json!({
            "name": "devbox", "target": "sid@10.0.0.7:2222", "via": false, "session": null,
            "temporary": false, "id": "c0re", "host": "devbox", "version": "0.1.23",
            "keeps_running_after_logout": true, "logout_linger_user": null,
            "state": "connected", "since_ms": null, "why": null
        })
    }

    #[test]
    fn a_record_keeps_what_an_add_needs_and_nothing_it_cannot_give_back() {
        let s = record(&devbox(), 7).unwrap();
        assert_eq!(
            s,
            Saved {
                name: "devbox".into(),
                target: "sid@10.0.0.7:2222".into(),
                via: false,
                session: None,
                temporary: false,
                host: Some("devbox".into()),
                off_at: 7,
                claim: None,
            }
        );
        assert_eq!(
            add_args(&s),
            [
                "machine",
                "add",
                "--name=devbox",
                "--json",
                "--",
                "sid@10.0.0.7:2222"
            ]
        );
        // It is the machine it was, reached the same way; not one reached another way.
        assert!(same_machine(&devbox(), &s));
        let mut other = devbox();
        other["target"] = json!("sid@10.0.0.8");
        assert!(!same_machine(&other, &s));
        // Older cores list fewer fields.
        assert!(record(&json!({"name": "a", "target": "a"}), 0).is_ok());
        // A field hc has learnt to keep since: no record, and it says which.
        let mut newer = devbox();
        newer["port_forwards"] = json!(["8080"]);
        assert_eq!(
            record(&newer, 0).unwrap_err(),
            "hc lists `port_forwards` for it, which cswap can't bring back"
        );
        let mut odd = devbox();
        odd["session"] = json!(3);
        assert!(record(&odd, 0).unwrap_err().contains("`session`"));
        assert!(record(&json!({"name": "a"}), 0)
            .unwrap_err()
            .contains("target"));
        assert!(record(&json!({"target": "a"}), 0)
            .unwrap_err()
            .contains("name"));
    }

    #[test]
    fn a_command_machine_comes_back_through_its_command() {
        let mut m = devbox();
        m["target"] = json!("fly ssh console -a app --pty=false -C");
        m["via"] = json!(true);
        m["session"] = json!("work");
        m["temporary"] = json!(true);
        let s = record(&m, 0).unwrap();
        assert_eq!(
            add_args(&s),
            [
                "machine",
                "add",
                "--name=devbox",
                "--session=work",
                "--temp",
                "--json",
                "--via=fly ssh console -a app --pty=false -C",
            ]
        );
    }

    #[cfg(unix)]
    mod with_hc {
        use super::*;
        use crate::testutil::Sandbox;
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        use std::path::Path;

        /// A fake hc: `machine ls` prints `ls.json`; `rm` empties it after
        /// copying the record file as it stood; `add` prints or fails per
        /// `add.json`/`add-fails` and lists `after-add.json`. Every call is
        /// logged.
        fn fake_hc(dir: &Path) {
            let script = format!(
                r#"#!/bin/sh
d='{d}'
echo "$*" >> "$d/log"
case "$1 $2" in
  "machine ls") cat "$d/ls.json" ;;
  "machine rm") cp "$CSWAP_HOME/herdr-machines-off.json" "$d/at-rm.json" 2>/dev/null; echo '{{"machines":[]}}' > "$d/ls.json"; echo '{{"removed":"x"}}' ;;
  "machine add") if [ -e "$d/add-fails" ]; then echo "ssh: no route to host" >&2; exit 1; fi; cp "$d/after-add.json" "$d/ls.json"; echo '{{}}' ;;
  *) exit 2 ;;
esac
"#,
                d = dir.display()
            );
            let hc = dir.join("hc");
            fs::write(&hc, script).unwrap();
            fs::set_permissions(&hc, fs::Permissions::from_mode(0o755)).unwrap();
            std::env::set_var("CSWAP_HC", &hc);
        }

        fn log(dir: &Path) -> Vec<String> {
            fs::read_to_string(dir.join("log"))
                .unwrap_or_default()
                .lines()
                .map(String::from)
                .collect()
        }

        #[test]
        fn off_writes_the_record_before_it_forgets_and_on_drops_it_once_listed() {
            let sb = Sandbox::new();
            let dir = sb.root();
            fake_hc(dir);
            let listed = json!({ "machines": [devbox()] }).to_string();
            fs::write(dir.join("ls.json"), &listed).unwrap();
            let mut back = devbox();
            back["state"] = json!("needs_login");
            fs::write(
                dir.join("after-add.json"),
                json!({ "machines": [back] }).to_string(),
            )
            .unwrap();

            let saved = off("devbox").unwrap();
            // The record was on disk when hc forgot the machine.
            let at_rm: Book =
                serde_json::from_str(&fs::read_to_string(dir.join("at-rm.json")).unwrap()).unwrap();
            assert_eq!(at_rm.off, vec![saved.clone()]);
            assert_eq!(log(dir), ["machine ls --json", "machine rm -- devbox"]);
            // Off, it is listed from the record.
            let l = list().unwrap();
            assert_eq!(l["machines"], json!([]));
            assert_eq!(l["off"][0]["name"], "devbox");
            assert!(off("devbox")
                .unwrap_err()
                .to_string()
                .contains("an off machine is called devbox too"));

            // A failed add keeps the record and says why.
            fs::write(dir.join("add-fails"), "").unwrap();
            let e = format!("{:#}", on("devbox").unwrap_err());
            assert!(
                e.contains("stays off") && e.contains("no route to host"),
                "{e}"
            );
            assert_eq!(read().unwrap().off, vec![saved.clone()]);

            fs::remove_file(dir.join("add-fails")).unwrap();
            let state = on("devbox").unwrap();
            assert_eq!(state["state"], "needs_login");
            assert!(read().unwrap().off.is_empty());
            assert!(log(dir)
                .contains(&"machine add --name=devbox --json -- sid@10.0.0.7:2222".to_string()));
        }

        #[test]
        fn a_machine_that_cannot_come_back_is_never_forgotten() {
            let sb = Sandbox::new();
            let dir = sb.root();
            fake_hc(dir);
            let mut newer = devbox();
            newer["port_forwards"] = json!(["8080"]);
            fs::write(
                dir.join("ls.json"),
                json!({ "machines": [newer] }).to_string(),
            )
            .unwrap();
            let e = off("devbox").unwrap_err().to_string();
            assert!(e.contains("stays on") && e.contains("port_forwards"), "{e}");
            assert_eq!(log(dir), ["machine ls --json"]);
            assert!(read().unwrap().off.is_empty());
            // The list says why its switch is off.
            let l = list().unwrap();
            assert_eq!(l["machines"][0]["can_off"], false);
            assert!(l["machines"][0]["off_why"]
                .as_str()
                .unwrap()
                .contains("port_forwards"));
        }

        #[test]
        fn forgetting_an_off_machine_drops_only_its_record() {
            let sb = Sandbox::new();
            let dir = sb.root();
            fake_hc(dir);
            fs::write(
                dir.join("ls.json"),
                json!({ "machines": [devbox()] }).to_string(),
            )
            .unwrap();
            off("devbox").unwrap();
            assert_eq!(forget("devbox").unwrap().name, "devbox");
            assert!(read().unwrap().off.is_empty());
            assert!(forget("devbox").is_err());
            // No hc call besides the off's own.
            assert_eq!(log(dir), ["machine ls --json", "machine rm -- devbox"]);
        }

        #[test]
        fn a_claim_keeps_two_ons_apart_and_dies_with_its_on() {
            let now = 1_000;
            let mut s = record(&devbox(), 0).unwrap();
            assert!(!claimed(&s, now));
            s.claim = Some(Claim {
                pid: 1,
                at: now - 30,
            });
            assert!(claimed(&s, now));
            assert!(!claimed(&s, now + CLAIM_STALE_S));

            let sb = Sandbox::new();
            let dir = sb.root();
            fake_hc(dir);
            fs::write(
                dir.join("ls.json"),
                json!({ "machines": [devbox()] }).to_string(),
            )
            .unwrap();
            off("devbox").unwrap();
            // Someone else's `on` at work: this one and a delete wait.
            let mut book = read().unwrap();
            book.off[0].claim = Some(Claim {
                pid: 1,
                at: chrono::Utc::now().timestamp(),
            });
            write(&book).unwrap();
            assert!(on("devbox")
                .unwrap_err()
                .to_string()
                .contains("being turned on"));
            assert!(forget("devbox")
                .unwrap_err()
                .to_string()
                .contains("being turned on"));
            assert_eq!(list().unwrap()["off"][0]["claim"]["pid"], 1);
            // A claim from an `on` that died is taken over, and not listed.
            book.off[0].claim = Some(Claim {
                pid: 1,
                at: chrono::Utc::now().timestamp() - CLAIM_STALE_S - 1,
            });
            write(&book).unwrap();
            assert!(list().unwrap()["off"][0].get("claim").is_none());
            fs::write(dir.join("add-fails"), "").unwrap();
            assert!(on("devbox").is_err());
            // The failed add left no claim behind.
            assert_eq!(read().unwrap().off[0].claim, None);
        }

        #[test]
        fn an_on_never_drops_a_record_for_another_machine_of_the_same_name() {
            let sb = Sandbox::new();
            let dir = sb.root();
            fake_hc(dir);
            fs::write(
                dir.join("ls.json"),
                json!({ "machines": [devbox()] }).to_string(),
            )
            .unwrap();
            let saved = off("devbox").unwrap();
            // Another machine is added, or renamed, to the same name.
            let mut other = devbox();
            other["target"] = json!("me@elsewhere");
            fs::write(
                dir.join("ls.json"),
                json!({ "machines": [other] }).to_string(),
            )
            .unwrap();
            let e = on("devbox").unwrap_err().to_string();
            assert!(e.contains("another machine is called devbox"), "{e}");
            let mut kept = read().unwrap().off;
            assert_eq!(kept.len(), 1);
            kept[0].claim = None;
            assert_eq!(kept, vec![saved]);
            // That machine can't be turned off over the record either.
            assert!(off("devbox")
                .unwrap_err()
                .to_string()
                .contains("an off machine is called devbox too"));
            assert!(!log(dir).iter().any(|l| l.starts_with("machine add")));
            // The same machine listed again (added by hand): the record goes, no add.
            fs::write(
                dir.join("ls.json"),
                json!({ "machines": [devbox()] }).to_string(),
            )
            .unwrap();
            assert_eq!(on("devbox").unwrap()["name"], "devbox");
            assert!(read().unwrap().off.is_empty());
            assert!(!log(dir).iter().any(|l| l.starts_with("machine add")));
        }
    }
}
