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
//! An account is told by Claude's `accountUuid` and `organizationUuid`,
//! which cswap keeps for each account (`identity.account_id` and
//! `identity.org_id`, read from Claude's profile when it signs in), so no
//! login file is opened here. One person can hold accounts in two
//! organizations, so the organization decides between them when both the
//! record and the account know it. When either does not, the person alone
//! decides, as before cswap kept the organization. Only transcripts are read: every
//! account's `projects` folder is usually the one shared folder, so where a
//! transcript lies says nothing about its owner.

use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::access;
use crate::harness::Harness;
use crate::store::{Account, Registry};

/// What a conversation's transcript says about its owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Owner {
    /// Claude's id for the account.
    pub(crate) account_uuid: String,
    /// Claude's id for the organization the account is in, when the record
    /// names one.
    pub(crate) organization_uuid: Option<String>,
    /// Does Claude ask before it resumes the conversation on another account?
    pub(crate) bound: bool,
}

/// How far back from the end a transcript is read for its last owner
/// record. Claude writes one every few turns; past this the owner is not
/// known, which leaves the launch as it is.
const TAIL: u64 = 16 * 1024 * 1024;
/// The longest first line read for an owner record.
const FIRST: u64 = 64 * 1024;

/// The transcript of conversation `id`, in the projects folder of any of
/// cswap's Claude accounts, `own`'s first. A folder an account does not
/// share, or a conversation resumed in another project, can hold a copy:
/// the one written last is the conversation as it is now. None when the id
/// is not one Claude writes.
pub(crate) fn transcript(reg: &Registry, own: Option<&Account>, id: &str) -> Option<PathBuf> {
    if !crate::sessions::is_id(id) {
        return None;
    }
    let file = format!("{id}.jsonl");
    let found = reg
        .shared_dirs(Harness::Claude, "projects", own)
        .into_iter()
        .filter_map(|projects| std::fs::read_dir(projects).ok())
        .flat_map(|dirs| dirs.flatten().map(|p| p.path().join(&file)))
        .filter(|p| p.is_file());
    crate::fsx::newest(found)
}

/// The name Claude gives the list of conversations of the folder `dir`. None
/// for a path so long that Claude shortens it its own way.
fn project_name(dir: &Path) -> Option<String> {
    let name: String = dir
        .to_str()?
        .encode_utf16()
        .map(|u| match u8::try_from(u) {
            Ok(b) if b.is_ascii_alphanumeric() => char::from(b),
            _ => '-',
        })
        .collect();
    (name.len() <= 200).then_some(name)
}

/// The folder a transcript began in.
fn began_in(transcript: &Path) -> Option<PathBuf> {
    let file = BufReader::new(File::open(transcript).ok()?);
    file.lines().take(50).map_while(Result::ok).find_map(|l| {
        let v: serde_json::Value = serde_json::from_str(&l).ok()?;
        v["cwd"].as_str().map(PathBuf::from)
    })
}

/// Let Claude find conversation `id` from the folder `dir`. It looks only in
/// the list of the folder it starts in, so a conversation whose own folder was
/// moved or removed would be lost to it. Such a one, and no other, gets a link
/// in the list of `dir`: it stays one conversation in one file.
pub(crate) fn reach(config: &Path, id: &str, dir: &Path) -> Result<()> {
    let projects = config.join("projects").canonicalize()?;
    let Some(name) = project_name(&dir.canonicalize()?) else {
        return Ok(());
    };
    let here = projects.join(name);
    let file = format!("{id}.jsonl");
    if !crate::sessions::is_id(id) || here.join(&file).is_file() {
        return Ok(());
    }
    let lists = std::fs::read_dir(&projects)?;
    let found = crate::fsx::newest(
        lists
            .flatten()
            .map(|d| d.path().join(&file))
            .filter(|p| p.is_file()),
    );
    let Some(found) = found.and_then(|p| p.canonicalize().ok()) else {
        return Ok(());
    };
    if began_in(&found).is_none_or(|d| d.is_dir()) {
        return Ok(());
    }
    std::fs::create_dir_all(&here)?;
    crate::fsx::link_atomic(&found, &here.join(&file))?;
    // What its sub-agents wrote, beside it.
    let (beside, link) = (found.with_extension(""), here.join(id));
    if beside.is_dir() && link.symlink_metadata().is_err() {
        crate::fsx::link_atomic(&beside, &link)?;
    }
    Ok(())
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
    let organization_uuid = v["organizationUuid"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(String::from);
    Some(Owner {
        account_uuid: account_uuid.to_string(),
        organization_uuid,
        bound: v["via"].as_str().is_some_and(|s| !s.is_empty()),
    })
}

/// The last owner record of the transcript, read back from its end.
fn last_owner(file: &mut File, id: &str) -> Option<Owner> {
    crate::fsx::rfind_line(file, TAIL, |line| owner_line(line, id))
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
    owner_in(&transcript(reg, None, id)?, id)
}

/// cswap's Claude accounts that `owner` names: the accounts in the
/// owner's organization first, then those that do not know their
/// organization; within each, the accounts cswap made first, then the
/// agent's own login when it is the same account.
pub(crate) fn accounts_of<'a>(reg: &'a Registry, owner: &Owner) -> Vec<&'a Account> {
    let mut out: Vec<(Fit, &Account)> = reg
        .of(Harness::Claude)
        .filter_map(|a| fit(owner, a).map(|f| (f, a)))
        .collect();
    out.sort_by_key(|(f, a)| (*f, a.is_native()));
    out.into_iter().map(|(_, a)| a).collect()
}

/// How well an account fits the owner it is the same person as. The order
/// is the order of preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    /// The record and the account name the same organization.
    Organization,
    /// One side does not know the organization, so only the person matches.
    Person,
}

/// How `acc` fits the account `owner` names: None when the person or a
/// known organization differs.
fn fit(owner: &Owner, acc: &Account) -> Option<Fit> {
    let id = &acc.meta.identity;
    if id.account_id.as_deref() != Some(owner.account_uuid.as_str()) {
        return None;
    }
    let ours = id.org_id.as_deref().filter(|s| !s.is_empty());
    match (owner.organization_uuid.as_deref(), ours) {
        (Some(theirs), Some(ours)) if theirs == ours => Some(Fit::Organization),
        (Some(_), Some(_)) => None,
        _ => Some(Fit::Person),
    }
}

/// Is `acc` the account `owner` names? The person must match. The
/// organization must match too when both sides know it.
fn names(owner: &Owner, acc: &Account) -> bool {
    fit(owner, acc).is_some()
}

/// The account to resume a conversation owned by `owner` on, in place of
/// `wanted`, so that Claude does not ask. None keeps `wanted`: the owner is
/// not known or does not bind, `wanted` is the owner, or cswap has no account
/// for the owner that `usable` accepts. A `wanted` that matches only by the
/// person, because one side does not know the organization, gives way to a
/// usable account in the owner's own organization.
pub(crate) fn instead<'a>(
    reg: &'a Registry,
    owner: Option<&Owner>,
    wanted: &Account,
    usable: impl Fn(&Account) -> bool,
) -> Option<&'a Account> {
    let owner = owner.filter(|o| o.bound)?;
    if wanted.harness != Harness::Claude {
        return None;
    }
    let better = |f: Fit| match fit(owner, wanted) {
        None => true,
        Some(w) => f < w,
    };
    accounts_of(reg, owner)
        .into_iter()
        .filter(|a| a.key() != wanted.key())
        .find(|a| fit(owner, a).is_some_and(better) && usable(a) && access::may_auto_pick(a))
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

    /// Claude Code 2.1.358 looks for a conversation only in the list of the
    /// folder it starts in, and follows a link there.
    #[cfg(unix)]
    #[test]
    fn a_conversation_whose_folder_is_gone_is_linked_to_the_new_one() {
        let sb = Sandbox::new();
        let root = sb.root().canonicalize().unwrap();
        let config = root.join("claude");
        let (old, new) = (root.join("old/my.app"), root.join("new/my.app"));
        fs::create_dir_all(&new).unwrap();
        let list = |dir: &Path| config.join("projects").join(project_name(dir).unwrap());
        let file = format!("{ID}.jsonl");
        let first = serde_json::json!({"type": "user", "cwd": old, "sessionId": ID}).to_string();
        write(&list(&old).join(&file), &[record(ME, None), first]);
        fs::create_dir_all(list(&old).join(ID).join("subagents")).unwrap();

        // Its own folder is there: Claude finds it from there, and only there.
        fs::create_dir_all(&old).unwrap();
        reach(&config, ID, &new).unwrap();
        assert!(!list(&new).exists());

        fs::remove_dir(&old).unwrap();
        for _ in 0..2 {
            reach(&config, ID, &new).unwrap();
            let link = list(&new).join(&file);
            assert!(link.is_symlink());
            assert_eq!(link.canonicalize().unwrap(), list(&old).join(&file));
            assert!(list(&new).join(ID).join("subagents").is_dir());
        }
        // Another conversation that is nowhere, and a name that is no id.
        reach(&config, WORK, &new).unwrap();
        reach(&config, "../../x", &new).unwrap();
        assert_eq!(fs::read_dir(list(&new)).unwrap().count(), 2);
    }

    #[test]
    fn a_folder_has_the_name_claude_gives_it() {
        let name = |p: &str| project_name(Path::new(p));
        assert_eq!(
            name("/home/me/01_a/b.c/.worktrees/x-1").as_deref(),
            Some("-home-me-01-a-b-c--worktrees-x-1")
        );
        assert_eq!(name(&format!("/{}", "x".repeat(200))), None);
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
                organization_uuid: Some("o".into()),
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
        assert!(fs::metadata(&path).unwrap().len() > 2 * crate::fsx::LINE_CHUNK);
        assert_eq!(
            owner_in(&path, ID),
            Some(Owner {
                account_uuid: ME.into(),
                organization_uuid: Some("o".into()),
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
                organization_uuid: Some("o".into()),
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
                organization_uuid: None,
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
            organization_uuid: None,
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
        // A disabled owner is never moved to: the launch stays where it was.
        let mut off = work.clone();
        crate::manage::set_enabled(&mut off, false).unwrap();
        let reg = Registry::load().unwrap();
        let me = by_label(&reg, "me");
        assert!(owner_instead(&reg, ID, me, |_| true).is_none());
        // A name that is not a conversation id is never looked for.
        assert!(owner(&reg, "../../.credentials").is_none());
    }

    #[test]
    fn one_person_in_two_organizations_is_told_apart_by_the_organization() {
        let sb = Sandbox::new();
        sb.native(Harness::Claude);
        // `old` was saved first, so it comes first in the registry.
        for name in ["old", "personal", "team"] {
            crate::manage::create(Harness::Claude, name).unwrap();
        }
        for acc in Registry::load().unwrap().of(Harness::Claude) {
            let (uuid, org) = match acc.meta.label.as_str() {
                "personal" => (ME, Some("org-personal")),
                "team" => (ME, Some("org-team")),
                // Saved before cswap kept the organization.
                "old" => (ME, None),
                _ => (WORK, Some("org-work")),
            };
            acc.clone()
                .update(|m| {
                    m.identity.account_id = Some(uuid.into());
                    m.identity.org_id = org.map(String::from);
                })
                .unwrap();
        }
        let reg = Registry::load().unwrap();
        let (personal, team, old) = (
            by_label(&reg, "personal"),
            by_label(&reg, "team"),
            by_label(&reg, "old"),
        );
        let all = |_: &Account| true;
        let owner = |org: Option<&str>| Owner {
            account_uuid: ME.into(),
            organization_uuid: org.map(String::from),
            bound: true,
        };
        let keys =
            |accounts: Vec<&Account>| accounts.into_iter().map(Account::key).collect::<Vec<_>>();

        // A team conversation resumed on the personal account goes to the
        // team account, and stays on it.
        let in_team = owner(Some("org-team"));
        assert_eq!(
            instead(&reg, Some(&in_team), personal, all).map(Account::key),
            Some(team.key())
        );
        assert!(instead(&reg, Some(&in_team), team, all).is_none());
        assert!(names(&in_team, team));
        assert!(!names(&in_team, personal));
        // An account that does not know its organization still matches, but
        // after the account in the conversation's organization: resumed on
        // it, or from elsewhere, the conversation goes to the team account.
        assert!(names(&in_team, old));
        assert_eq!(keys(accounts_of(&reg, &in_team)), [team.key(), old.key()]);
        assert_eq!(
            instead(&reg, Some(&in_team), old, all).map(Account::key),
            Some(team.key())
        );
        // When the team account cannot be used, it stays where it is, and
        // from the personal account it goes to the one that may be right.
        let not_team = |a: &Account| a.key() != team.key();
        assert!(instead(&reg, Some(&in_team), old, not_team).is_none());
        assert_eq!(
            instead(&reg, Some(&in_team), personal, not_team).map(Account::key),
            Some(old.key())
        );
        // A record that names no organization: the person alone decides.
        let anywhere = owner(None);
        assert!(instead(&reg, Some(&anywhere), personal, all).is_none());
        assert_eq!(accounts_of(&reg, &anywhere).len(), 3);

        // The agent's own login is read as it is now, organization included.
        crate::fsx::write_json(
            &crate::paths::home().join(".claude.json"),
            &serde_json::json!({"oauthAccount": {"accountUuid": ME, "organizationUuid": "org-team"}}),
        )
        .unwrap();
        let mut now = reg.clone();
        crate::view::native_claude_ids(&mut now);
        let root = by_label(&now, "root");
        assert_eq!(root.meta.identity.org_id.as_deref(), Some("org-team"));
        assert!(names(&in_team, root));
        assert!(!names(&owner(Some("org-personal")), root));
    }
}
