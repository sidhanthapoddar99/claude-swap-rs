//! Which account a Claude Code conversation belongs to.
//!
//! Since 2.1.341 Claude Code ties a conversation to an account. Its
//! transcript, `projects/<folder>/<id>.jsonl`, holds `session-owner`
//! records, written again and again as the conversation goes on:
//!
//! ```text
//! {"type":"session-owner","accountUuid":"…","organizationUuid":"…","via":"login","sessionId":"…"}
//! ```
//!
//! A record with `via` binds: resuming the conversation on another account
//! stops at "This session belongs to another account", and a copy is a new
//! conversation whose first record names the account it went to. A record
//! without `via` was written by an older Claude, or by one that resumed the
//! conversation on another account: Claude goes on there without asking and
//! keeps writing the record as it was. (Claude Code 2.1.345 ran three such
//! conversations on accounts their record does not name, with no question
//! and no copy. Resumed on the account it names, a conversation's records
//! get `via`.)
//!
//! An account is told by Claude's `accountUuid`, which cswap keeps for each
//! account (`identity.account_id`, read from Claude's profile when it signs
//! in), so no login file is opened here. Only transcripts are read: every
//! account's `projects` folder is usually the one shared folder, so where a
//! transcript lies says nothing about its owner.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::harness::Harness;
use crate::store::{Account, Registry};

/// What a conversation's transcript says about its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Owner {
    /// Claude's id for the account.
    pub(crate) account_uuid: String,
    /// Does Claude ask before it resumes the conversation on another account?
    pub(crate) bound: bool,
}

/// How far back from the end a transcript is read for its last owner
/// record. Claude writes one every few turns; past this the owner is not
/// known, which leaves the launch as it is.
const TAIL: u64 = 16 * 1024 * 1024;
const CHUNK: u64 = 256 * 1024;
/// The longest first line read for an owner record.
const FIRST: u64 = 64 * 1024;

/// The transcript of conversation `id`, in the projects folder of any of
/// cswap's Claude accounts. None when the id is not one Claude writes.
fn transcript(reg: &Registry, id: &str) -> Option<PathBuf> {
    if !crate::sessions::is_id(id) {
        return None;
    }
    let file = format!("{id}.jsonl");
    let mut seen: Vec<PathBuf> = Vec::new();
    for acc in reg.of(Harness::Claude) {
        let Ok(projects) = acc.config_dir().join("projects").canonicalize() else {
            continue;
        };
        if seen.contains(&projects) {
            continue;
        }
        let found = std::fs::read_dir(&projects).ok().and_then(|dirs| {
            dirs.flatten()
                .map(|p| p.path().join(&file))
                .find(|p| p.is_file())
        });
        if found.is_some() {
            return found;
        }
        seen.push(projects);
    }
    None
}

/// The owner record on one line of a transcript, for conversation `id`.
fn owner_line(line: &[u8], id: &str) -> Option<Owner> {
    // Cheap first: the record names its type at its start.
    let head = &line[..line.len().min(64)];
    if !head.windows(15).any(|w| w == b"\"session-owner\"") {
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(line).ok()?;
    if v["type"] != "session-owner" || v["sessionId"].as_str().is_some_and(|s| s != id) {
        return None;
    }
    let account_uuid = v["accountUuid"].as_str().filter(|s| !s.is_empty())?;
    Some(Owner {
        account_uuid: account_uuid.to_string(),
        bound: v["via"].as_str().is_some_and(|s| !s.is_empty()),
    })
}

/// The last owner record of the transcript, read back from its end.
fn last_owner(file: &mut File, id: &str) -> Option<Owner> {
    let len = file.metadata().ok()?.len();
    let mut end = len;
    // The start of a line cut by the chunk after this one.
    let mut carry: Vec<u8> = Vec::new();
    while end > 0 && len - end < TAIL {
        let start = end.saturating_sub(CHUNK);
        let mut buf = vec![0; usize::try_from(end - start).ok()?];
        file.seek(SeekFrom::Start(start)).ok()?;
        file.read_exact(&mut buf).ok()?;
        buf.extend_from_slice(&carry);
        // Unless this chunk starts the file, its first line may be cut.
        let cut = if start > 0 {
            buf.iter().position(|b| *b == b'\n')
        } else {
            None
        };
        let body = cut.map_or(&buf[..], |at| &buf[at + 1..]);
        if let Some(found) = body
            .split(|b| *b == b'\n')
            .rev()
            .find_map(|l| owner_line(l, id))
        {
            return Some(found);
        }
        carry = cut.map_or_else(Vec::new, |at| buf[..at].to_vec());
        end = start;
    }
    None
}

/// What the transcript at `path` says about the owner of conversation `id`.
fn owner_in(path: &Path, id: &str) -> Option<Owner> {
    let mut file = File::open(path).ok()?;
    let mut first = Vec::new();
    BufReader::new((&mut file).take(FIRST))
        .read_until(b'\n', &mut first)
        .ok()?;
    let head = owner_line(first.strip_suffix(b"\n").unwrap_or(&first), id);
    // A conversation started under the guard says so on its first line,
    // and a binding record never goes back.
    if head.as_ref().is_some_and(|o| o.bound) {
        return head;
    }
    last_owner(&mut file, id).or(head)
}

/// Who owns Claude conversation `id`, as its transcript says. None when
/// there is no transcript or it names no owner.
pub(crate) fn owner(reg: &Registry, id: &str) -> Option<Owner> {
    owner_in(&transcript(reg, id)?, id)
}

/// cswap's Claude accounts for Claude's account `uuid`: the accounts cswap
/// made first, then the agent's own login when it is the same account.
pub(crate) fn accounts_of<'a>(reg: &'a Registry, uuid: &str) -> Vec<&'a Account> {
    let mut out: Vec<&Account> = reg
        .of(Harness::Claude)
        .filter(|a| a.meta.identity.account_id.as_deref() == Some(uuid))
        .collect();
    out.sort_by_key(|a| a.is_native());
    out
}

/// Is `acc` the account `owner` names?
fn names(owner: &Owner, acc: &Account) -> bool {
    acc.meta.identity.account_id.as_deref() == Some(owner.account_uuid.as_str())
}

/// The account to resume a conversation owned by `owner` on, in place of
/// `wanted`, so that Claude does not ask. None keeps `wanted`: the owner is
/// not known or does not bind, `wanted` is the owner, or cswap has no account
/// for the owner that `usable` accepts.
pub(crate) fn instead<'a>(
    reg: &'a Registry,
    owner: Option<&Owner>,
    wanted: &Account,
    usable: impl Fn(&Account) -> bool,
) -> Option<&'a Account> {
    let owner = owner.filter(|o| o.bound)?;
    if wanted.harness != Harness::Claude || names(owner, wanted) {
        return None;
    }
    accounts_of(reg, &owner.account_uuid)
        .into_iter()
        .find(|a| usable(a))
}

/// `instead` for conversation `id`, read from its transcript.
pub(crate) fn owner_instead<'a>(
    reg: &'a Registry,
    id: &str,
    wanted: &Account,
    usable: impl Fn(&Account) -> bool,
) -> Option<&'a Account> {
    if wanted.harness != Harness::Claude {
        return None;
    }
    instead(reg, owner(reg, id).as_ref(), wanted, usable)
}

/// Is Claude sure not to ask when conversation `id` resumes on `acc`: its
/// transcript binds it to `acc`?
pub(crate) fn bound_to(reg: &Registry, id: &str, acc: &Account) -> bool {
    acc.harness == Harness::Claude && owner(reg, id).is_some_and(|o| o.bound && names(&o, acc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Sandbox;
    use std::fs;

    const ID: &str = "32efd4c2-3347-4240-a60a-61b639bc1ece";
    const ME: &str = "e04da097-0000-4000-8000-000000000001";
    const WORK: &str = "81e436b5-0000-4000-8000-000000000002";

    fn record(account: &str, via: Option<&str>) -> String {
        let via = via.map_or(String::new(), |v| format!(r#","via":"{v}""#));
        format!(
            r#"{{"type":"session-owner","accountUuid":"{account}","organizationUuid":"o"{via},"sessionId":"{ID}"}}"#
        )
    }

    fn message(n: usize) -> String {
        format!(
            r#"{{"type":"user","sessionId":"{ID}","message":{{"content":"says \"session-owner\" {n} {}"}}}}"#,
            "x".repeat(300)
        )
    }

    fn write(path: &Path, lines: &[String]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, lines.join("\n") + "\n").unwrap();
    }

    #[test]
    fn a_binding_record_on_the_first_line_is_enough() {
        let sb = Sandbox::new();
        let path = sb.root().join("a.jsonl");
        write(
            &path,
            &[record(ME, Some("login")), message(1), record(WORK, None)],
        );
        assert_eq!(
            owner_in(&path, ID),
            Some(Owner {
                account_uuid: ME.into(),
                bound: true
            })
        );
    }

    #[test]
    fn otherwise_the_last_record_counts_however_far_back_it_is() {
        let sb = Sandbox::new();
        let path = sb.root().join("b.jsonl");
        // An older conversation: its records got `via` once its owner resumed it.
        let mut lines = vec![message(0), record(ME, None)];
        lines.extend((1..3000).map(message));
        lines.push(record(ME, Some("login")));
        // Lines after the last record span several chunks, and quote it.
        lines.extend((3000..5000).map(message));
        write(&path, &lines);
        assert!(fs::metadata(&path).unwrap().len() > 2 * CHUNK);
        assert_eq!(
            owner_in(&path, ID),
            Some(Owner {
                account_uuid: ME.into(),
                bound: true
            })
        );

        // Only records without `via`: an owner that does not bind.
        let loose = sb.root().join("c.jsonl");
        write(&loose, &[message(0), record(WORK, None), message(1)]);
        assert_eq!(
            owner_in(&loose, ID),
            Some(Owner {
                account_uuid: WORK.into(),
                bound: false
            })
        );

        // No record, another conversation's record, or no file: not known.
        let none = sb.root().join("d.jsonl");
        write(
            &none,
            &[
                message(0),
                record(ME, Some("login")).replace(ID, "0000000000000000"),
            ],
        );
        assert_eq!(owner_in(&none, ID), None);
        assert_eq!(owner_in(&sb.root().join("missing.jsonl"), ID), None);
    }

    /// The registry with Claude's own login and one more account, both the
    /// same Claude account `ME`, and a third one, `WORK`.
    fn accounts(sb: &Sandbox) -> Registry {
        sb.native(Harness::Claude);
        for name in ["me", "work"] {
            crate::manage::create(Harness::Claude, name).unwrap();
        }
        let reg = Registry::load().unwrap();
        for acc in reg.of(Harness::Claude) {
            let uuid = if acc.meta.label == "work" { WORK } else { ME };
            acc.clone()
                .update(|m| m.identity.account_id = Some(uuid.into()))
                .unwrap();
        }
        Registry::load().unwrap()
    }

    fn by_label<'a>(reg: &'a Registry, label: &str) -> &'a Account {
        reg.of(Harness::Claude)
            .find(|a| a.meta.label == label || (label == "root" && a.is_native()))
            .unwrap()
    }

    #[test]
    fn a_bound_conversation_resumes_on_its_owner_and_a_loose_one_stays() {
        let sb = Sandbox::new();
        let reg = accounts(&sb);
        let (root, me, work) = (
            by_label(&reg, "root"),
            by_label(&reg, "me"),
            by_label(&reg, "work"),
        );
        let all = |_: &Account| true;
        let bound = |uuid: &str| {
            Some(Owner {
                account_uuid: uuid.into(),
                bound: true,
            })
        };

        // Owned by WORK: a launch on `me` goes to `work`; on `work` it stays.
        assert_eq!(
            instead(&reg, bound(WORK).as_ref(), me, all).map(Account::key),
            Some(work.key())
        );
        assert!(instead(&reg, bound(WORK).as_ref(), work, all).is_none());
        // Owned by ME, which is two cswap accounts: either one is the owner,
        // and from elsewhere the one cswap made comes first.
        assert!(instead(&reg, bound(ME).as_ref(), root, all).is_none());
        assert!(instead(&reg, bound(ME).as_ref(), me, all).is_none());
        assert_eq!(
            instead(&reg, bound(ME).as_ref(), work, all).map(Account::key),
            Some(me.key())
        );
        assert_eq!(
            instead(&reg, bound(ME).as_ref(), work, |a: &Account| a.is_native()).map(Account::key),
            Some(root.key())
        );

        // An owner that does not bind, one cswap has no account for, one that
        // cannot be used, or none: the launch stays where it was asked.
        let loose = Owner {
            account_uuid: WORK.into(),
            bound: false,
        };
        assert!(instead(&reg, Some(&loose), me, all).is_none());
        assert!(instead(&reg, bound("someone-else").as_ref(), me, all).is_none());
        assert!(instead(&reg, bound(WORK).as_ref(), me, |_: &Account| false).is_none());
        assert!(instead(&reg, None, me, all).is_none());
    }

    #[test]
    fn the_transcript_is_found_in_the_shared_projects_folder() {
        let sb = Sandbox::new();
        let reg = accounts(&sb);
        let (me, work) = (by_label(&reg, "me"), by_label(&reg, "work"));
        let native = sb.native(Harness::Claude);
        write(
            &native
                .join("projects/-home-me-code")
                .join(format!("{ID}.jsonl")),
            &[record(WORK, Some("login")), message(1)],
        );
        assert_eq!(
            owner_instead(&reg, ID, me, |_| true).map(Account::key),
            Some(work.key())
        );
        assert!(bound_to(&reg, ID, work));
        assert!(!bound_to(&reg, ID, me));
        // A name that is not a conversation id is never looked for.
        assert!(owner(&reg, "../../.credentials").is_none());
    }
}
