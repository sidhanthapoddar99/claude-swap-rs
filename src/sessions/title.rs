//! A conversation's title, as the agent itself names it, read from what the
//! agent writes on disk. An awake agent puts this title on its terminal, and
//! the herdr lists show it. A sleeper holds a stopped agent's place, so it
//! reads the same title here and puts it on the terminal in the agent's
//! stead: the lists then read one title the same way, awake or asleep.
//!
//! Claude: the last title the person gave (`custom-title`), else the last one
//! Claude made (`ai-title`, or `summary` from older versions), else the first
//! thing the person typed, cut short. Codex: the thread's name in its
//! session index. Antigravity and Grok: none is read.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use memchr::memmem;
use serde_json::Value;

use crate::fsx::rfind_line;
use crate::harness::Harness;
use crate::store::{Account, Registry};

/// How far back from its end a file is searched for a title. No further: a
/// transcript can be hundreds of megabytes, and the herdr lists ask for
/// titles again and again.
const TAIL: u64 = 16 * 1024 * 1024;
/// How far before the last title a better one counts. Claude writes its title
/// lines again as a conversation goes on and when it exits, so they are near
/// each other, and mostly near the end.
const NEAR: usize = 256 * 1024;
/// A first prompt shown in place of a title is cut to this many columns.
const PROMPT_COLS: usize = 60;
/// Any title is cut to this many columns.
const TITLE_COLS: usize = 120;
/// How many lines from a transcript's start are searched for its first prompt.
const PROMPT_LINES: usize = 400;

/// The title of conversation `session` of `acc`'s agent. None when the agent
/// keeps none, or nothing can be read.
pub fn title(reg: &Registry, acc: &Account, session: &str) -> Option<String> {
    if !super::is_id(session) {
        return None;
    }
    match acc.harness {
        Harness::Claude => claude_title(&crate::claude_owner::transcript(reg, Some(acc), session)?),
        Harness::Codex => codex_title(&acc.config_dir(), session),
        Harness::Agy | Harness::Grok => None,
    }
}

/// One line, no control characters, cut to `cols`; None when empty.
fn one_line(raw: &str, cols: usize) -> Option<String> {
    let words: Vec<&str> = raw
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return None;
    }
    Some(crate::text::truncate(&words.join(" "), cols))
}

// ------------------------------------------------------------------ claude

/// How a line that gives a title says so, and one the person typed. Looked
/// for before a line is parsed, as lines are up to megabytes long. A message
/// that only talks about a summary has none of these, as quotes in its text
/// are written `\"`.
const TITLE_TYPES: [&[u8]; 3] = [
    br#""type":"ai-title""#,
    br#""type":"custom-title""#,
    br#""type":"summary""#,
];
const USER_TYPE: &[u8] = br#""type":"user""#;

/// May this transcript line give a title?
fn may_title(line: &[u8]) -> bool {
    TITLE_TYPES
        .iter()
        .any(|kind| memmem::find(line, kind).is_some())
}

/// The titles of a transcript, the last of each kind, fed its lines from the
/// last one back.
#[derive(Default)]
struct Titles {
    custom: Option<String>,
    ai: Option<String>,
    summary: Option<String>,
    /// The bytes fed so far, and how many there were at the first title.
    read: usize,
    found_at: Option<usize>,
}

impl Titles {
    /// Takes the next line back. True when no line before it can matter.
    fn feed(&mut self, line: &[u8]) -> bool {
        self.read += line.len() + 1;
        self.note(line);
        self.custom.is_some() || self.found_at.is_some_and(|at| self.read - at > NEAR)
    }

    fn note(&mut self, line: &[u8]) -> Option<()> {
        if !may_title(line) {
            return None;
        }
        let v: Value = serde_json::from_slice(line).ok()?;
        let (kind, key) = match v["type"].as_str()? {
            "custom-title" => (&mut self.custom, "customTitle"),
            "ai-title" => (&mut self.ai, "aiTitle"),
            "summary" => (&mut self.summary, "summary"),
            _ => return None,
        };
        // A later line of this kind came first.
        if kind.is_none() {
            *kind = Some(one_line(v[key].as_str()?, TITLE_COLS)?);
            self.found_at.get_or_insert(self.read);
        }
        Some(())
    }

    /// The titles at the end of the transcript at `path`, read back once.
    fn read(path: &Path) -> Option<Titles> {
        let mut titles = Titles::default();
        let mut file = File::open(path).ok()?;
        rfind_line(&mut file, TAIL, |line| titles.feed(line).then_some(()));
        Some(titles)
    }

    fn best(self) -> Option<String> {
        self.custom.or(self.ai).or(self.summary)
    }
}

/// The title of the transcript at `path`.
fn claude_title(path: &Path) -> Option<String> {
    Titles::read(path)?.best().or_else(|| first_prompt(path))
}

/// The first thing the person typed in the transcript at `path`, cut short.
/// Claude's own lines (meta, commands, a compacted summary) don't count.
fn first_prompt(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    BufReader::new(file)
        .lines()
        .take(PROMPT_LINES)
        .map_while(Result::ok)
        .filter(|line| memmem::find(line.as_bytes(), USER_TYPE).is_some())
        .find_map(|line| prompt_of(&line))
}

fn prompt_of(line: &str) -> Option<String> {
    let v: Value = serde_json::from_str(line).ok()?;
    let own = |key: &str| v[key].as_bool().unwrap_or(false);
    if v["type"] != "user" || own("isMeta") || own("isSidechain") || own("isCompactSummary") {
        return None;
    }
    let content = &v["message"]["content"];
    let text = match content {
        Value::String(s) => s.as_str(),
        Value::Array(blocks) => blocks
            .iter()
            .find(|b| b["type"] == "text")
            .and_then(|b| b["text"].as_str())?,
        _ => return None,
    };
    let text = text.trim_start();
    // Slash commands, their output and the like come wrapped in tags.
    if text.starts_with('<') || text.starts_with("[Request interrupted") {
        return None;
    }
    one_line(text.lines().find(|l| !l.trim().is_empty())?, PROMPT_COLS)
}

// ------------------------------------------------------------------- codex

/// Codex names each thread in `session_index.jsonl`; a rename adds a line,
/// so the last one for the id counts. Read back from the end, so a thread in
/// use costs a few lines and not the whole index.
fn codex_title(config_dir: &Path, session: &str) -> Option<String> {
    let mut file = File::open(config_dir.join("session_index.jsonl")).ok()?;
    rfind_line(&mut file, TAIL, |line| {
        memmem::find(line, session.as_bytes())?;
        let v: Value = serde_json::from_slice(line).ok()?;
        if v["id"] != session {
            return None;
        }
        one_line(v["thread_name"].as_str()?, TITLE_COLS)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Sandbox;
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;

    const ID: &str = "331f417b-2a65-495b-800a-ce4414c36502";

    /// A transcript of `lines`, written as Claude writes it: no spaces.
    fn transcript(dir: &Path, lines: &[Value]) -> PathBuf {
        let path = dir.join(format!("{ID}.jsonl"));
        fs::create_dir_all(dir).unwrap();
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        fs::write(&path, text).unwrap();
        path
    }

    /// The title of a transcript of `lines`.
    fn of(lines: &[Value]) -> Option<String> {
        let dir = tempfile::tempdir().unwrap();
        claude_title(&transcript(dir.path(), lines))
    }

    fn user(text: &str) -> Value {
        json!({"type": "user", "message": {"role": "user", "content": text}})
    }

    fn ai(title: &str) -> Value {
        json!({"type": "ai-title", "aiTitle": title, "sessionId": ID})
    }

    fn custom(title: &str) -> Value {
        json!({"type": "custom-title", "customTitle": title, "sessionId": ID})
    }

    /// Replies of `kb` kilobytes in all.
    fn filler(kb: usize) -> Vec<Value> {
        let text = "x".repeat(1024);
        (0..kb)
            .map(|_| json!({"type": "assistant", "message": {"content": text}}))
            .collect()
    }

    #[test]
    fn claude_names_a_conversation_by_its_last_title() {
        let got = of(&[
            user("why is the internet slow"),
            ai("Slow internet"),
            ai("Internet lagging and slow"),
            json!({"type": "last-prompt", "lastPrompt": "thanks", "sessionId": ID}),
        ]);
        assert_eq!(got.as_deref(), Some("Internet lagging and slow"));
        let old = json!({"type": "summary", "summary": "From an older Claude"});
        assert_eq!(of(&[old]).as_deref(), Some("From an older Claude"));
    }

    #[test]
    fn a_title_the_person_gave_wins_over_claudes() {
        for lines in [
            [custom("my net"), ai("Internet lagging")],
            [ai("Internet lagging"), custom("my net")],
        ] {
            assert_eq!(of(&lines).as_deref(), Some("my net"));
        }
        // Also when a chunk or more lies between the two.
        let mut lines = vec![custom("my net")];
        lines.extend(filler(200));
        lines.push(ai("Internet lagging"));
        lines.extend(filler(200));
        assert_eq!(of(&lines).as_deref(), Some("my net"));
    }

    #[test]
    fn a_title_before_a_long_tail_is_still_found() {
        let mut lines = vec![ai("Early title")];
        lines.extend(filler(400));
        assert_eq!(of(&lines).as_deref(), Some("Early title"));
    }

    /// A message about a summary is not one, and its line is not parsed.
    #[test]
    fn a_message_that_talks_about_a_summary_is_no_title() {
        let said = [
            json!({"type": "assistant", "message": {"content": "Here is the summary of the ai-title work"}}),
            json!({"type": "assistant", "message": {"content": r#"{"type":"summary","summary":"quoted"}"#}}),
            json!({"type": "assistant", "summary": "a field", "message": {"content": "custom-title"}}),
        ];
        for line in &said {
            let line = line.to_string();
            assert!(!may_title(line.as_bytes()), "{line}");
        }
        // A title inside a message's own data is parsed, and is still not one.
        let nested = json!({"type": "assistant", "message": {"content": [{"input": {"type": "summary", "summary": "nested"}}]}});
        assert!(may_title(nested.to_string().as_bytes()));

        let mut lines = vec![user("count the files")];
        lines.extend(said);
        lines.push(nested);
        assert_eq!(of(&lines).as_deref(), Some("count the files"));
        lines.insert(1, ai("File count"));
        assert_eq!(of(&lines).as_deref(), Some("File count"));
    }

    /// Each byte is fed once, however small or large the transcript is.
    #[test]
    fn a_transcript_with_no_title_is_read_once() {
        for kb in [1, 600] {
            let dir = tempfile::tempdir().unwrap();
            let mut lines = vec![user("count the files")];
            lines.extend(filler(kb));
            let path = transcript(dir.path(), &lines);
            let size = usize::try_from(fs::metadata(&path).unwrap().len()).unwrap();
            let read = Titles::read(&path).unwrap().read;
            // Each chunk also ends in an empty line.
            assert!(read.abs_diff(size) <= 16, "{read} of {size} bytes");
            assert_eq!(claude_title(&path).as_deref(), Some("count the files"));
        }
    }

    #[test]
    fn reading_stops_soon_after_the_last_title() {
        let dir = tempfile::tempdir().unwrap();
        let mut lines = filler(1500);
        lines.push(ai("Recent title"));
        let path = transcript(dir.path(), &lines);
        let titles = Titles::read(&path).unwrap();
        assert!(titles.read < NEAR + 4096, "{} bytes", titles.read);
        assert_eq!(titles.best().as_deref(), Some("Recent title"));
    }

    /// A transcript too long to read whole: past the limit it has no title,
    /// and its first prompt names it.
    #[test]
    fn a_title_far_from_the_end_is_not_looked_for() {
        let dir = tempfile::tempdir().unwrap();
        let path = transcript(dir.path(), &[user("pull the repo"), ai("Early title")]);
        // A hole: long without taking disk space.
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(TAIL + 2 * crate::fsx::LINE_CHUNK)
            .unwrap();
        assert_eq!(claude_title(&path).as_deref(), Some("pull the repo"));
    }

    #[test]
    fn a_conversation_without_a_title_shows_its_first_prompt_cut_short() {
        let long = format!(
            "Find out why {} sleeps\nsecond line",
            "the agent ".repeat(10)
        );
        let got = of(&[
            json!({"type": "user", "isMeta": true, "message": {"content": "Caveat: meta"}}),
            user("<command-name>/model</command-name>"),
            json!({"type": "user", "message": {"content": [{"type": "text", "text": long}]}}),
            user("later"),
        ])
        .unwrap();
        assert!(got.starts_with("Find out why the agent"), "{got}");
        assert!(got.ends_with('…'), "{got}");
        assert!(!got.contains("second line"));
        assert!(crate::text::width(&got) <= PROMPT_COLS);
    }

    #[test]
    fn titles_lose_control_characters() {
        let got = of(&[ai("a\u{1b}]2;evil\u{7} \n title")]).unwrap();
        assert!(!got.chars().any(char::is_control), "{got:?}");
    }

    #[test]
    fn nothing_is_read_without_a_transcript_or_for_a_path() {
        let sb = Sandbox::new();
        let projects = sb.native(Harness::Claude).join("projects");
        let agy = sb.native(Harness::Agy);
        let reg = Registry::load().unwrap();
        let of = |h: Harness, id: &str| title(&reg, reg.of(h).next().unwrap(), id);
        assert_eq!(of(Harness::Claude, ID), None);
        transcript(&projects.join("-p"), &[json!({"type": "assistant"})]);
        assert_eq!(of(Harness::Claude, ID), None);
        transcript(&projects.join("-p"), &[ai("Found")]);
        assert_eq!(of(Harness::Claude, ID).as_deref(), Some("Found"));
        assert_eq!(of(Harness::Claude, &format!("../-p/{ID}")), None);
        transcript(&agy.join("projects/-p"), &[ai("Not agy's")]);
        assert_eq!(of(Harness::Agy, ID), None);
    }

    /// An account that does not share its projects folder may lack the
    /// conversation, or hold an old copy: the one written last names it.
    #[test]
    fn a_title_is_read_from_the_copy_written_last() {
        let sb = Sandbox::new();
        let native = sb.native(Harness::Claude);
        let work = crate::manage::create(Harness::Claude, "work").unwrap();
        let link = work.config_dir().join("projects");
        let _ = crate::platform::remove_link(&link);
        let _ = fs::remove_dir_all(&link);
        let reg = Registry::load().unwrap();
        let fresh = transcript(&native.join("projects/-a"), &[ai("The newer title")]);
        let work = reg.get(&work.key()).unwrap();
        assert_eq!(
            title(&reg, work, ID).as_deref(),
            Some("The newer title"),
            "the account has none"
        );
        let stale = transcript(&link.join("-b"), &[ai("The older title")]);
        assert_ne!(stale.canonicalize().unwrap(), fresh.canonicalize().unwrap());
        File::options()
            .write(true)
            .open(&stale)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60))
            .unwrap();
        assert_eq!(title(&reg, work, ID).as_deref(), Some("The newer title"));
    }

    #[test]
    fn codex_names_a_thread_by_its_last_name_in_the_index() {
        let dir = tempfile::tempdir().unwrap();
        let id = "01a21c1c-8fd5-7a32-a858-e88c156af0db";
        let other = "01a233a0-bd9c-7363-bfaa-ee92ce5fc229";
        let index = |lines: &[Value]| {
            let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
            fs::write(dir.path().join("session_index.jsonl"), text).unwrap();
            codex_title(dir.path(), id)
        };
        assert_eq!(codex_title(dir.path(), id), None);
        let mut lines = vec![
            json!({"id": id, "thread_name": "Build Longhaul"}),
            json!({"id": other, "thread_name": "Other"}),
            json!({"id": id, "thread_name": "Build remaining Longhaul part"}),
            // Names another thread, or nothing: neither renames this one.
            json!({"id": other, "thread_name": format!("after {id}")}),
            json!({"id": id, "thread_name": " "}),
            json!({"id": id}),
        ];
        assert_eq!(
            index(&lines).as_deref(),
            Some("Build remaining Longhaul part")
        );
        lines.remove(2);
        assert_eq!(index(&lines).as_deref(), Some("Build Longhaul"));
        assert_eq!(index(&lines[1..2]), None);
    }
}
