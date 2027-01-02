//! End-to-end tests of the real binary, inside a fabricated `$HOME`.
//!
//! Nothing here touches the developer's own logins: every run gets `HOME` and
//! `CSWAP_HOME` pointed at a temp dir, the agents are shell scripts that log
//! what they were started with, and `CSWAP_OFFLINE` keeps every code path off
//! the network. No run has a terminal, so no picker is ever entered.
#![cfg(unix)]

use serde_json::{json, Value};
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_cswap");

/// A stand-in for `claude`, `codex`, `agy` and `grok`. It logs its arguments
/// one per line, so a test can tell `a b` from `a` `b`, and its sign-in
/// commands write a login the way the real ones do.
const FAKE_AGENT: &str = r#"#!/bin/sh
name=$(basename "$0")
{
  echo "run: $name"
  for a in "$@"; do echo "arg: $a"; done
  echo "CLAUDE_CONFIG_DIR=${CLAUDE_CONFIG_DIR:-}"
  echo "CODEX_HOME=${CODEX_HOME:-}"
  echo "CSWAP_ACCOUNT=${CSWAP_ACCOUNT:-}"
} >> "$CSWAP_FAKE_LOG"
if [ -n "${CSWAP_FAKE_REPLAY_FILE:-}" ]; then
  printf '%s' "$CSWAP_LAUNCH_REPLAY" > "$CSWAP_FAKE_REPLAY_FILE"
fi
case "$name $*" in
  "claude auth login")
    printf '%s' '{"claudeAiOauth":{"accessToken":"tok-new","refreshToken":"r","expiresAt":4102444800000}}' > "$CLAUDE_CONFIG_DIR/.credentials.json"
    printf '{"oauthAccount":{"emailAddress":"%s","accountUuid":"%s","organizationUuid":"%s"}}' "${CSWAP_FAKE_EMAIL:-new@example.com}" "${CSWAP_FAKE_UUID:-}" "${CSWAP_FAKE_ORG:-}" > "$CLAUDE_CONFIG_DIR/.claude.json" ;;
  "codex login")
    if [ -n "${CSWAP_FAKE_FAIL:-}" ]; then echo "login cancelled"; exit 1; fi
    printf '{"tokens":{"access_token":"a.b.c","account_id":"%s","id_token":"%s"}}' "${CSWAP_FAKE_ACCT:-acct-new}" "${CSWAP_FAKE_ID_TOKEN:-}" > "$CODEX_HOME/auth.json" ;;
  "agy "*"/usage --output-format json") cat "$CSWAP_FAKE_AGY_USAGE" ;;
  *) echo "$name ran" ;;
esac
exit "${CSWAP_FAKE_EXIT:-0}"
"#;

// Keep setup and uninstall away from the host's real scheduler.
const FAKE_SCHEDULER: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$HOME/scheduler.log"
case "$*" in
  "--user show --property=Version --value") exit 0 ;;
  "--user daemon-reload")
    if [ -n "${CSWAP_FAKE_USAGE_RELOAD_FAIL:-}" ]; then
      echo "Scheduler refused to reload" >&2
      exit 1
    fi
    exit 0 ;;

  "--user stop cswap-usage.timer"|"--user stop cswap-usage.service")
    case "${CSWAP_FAKE_USAGE_STOP:-}" in
      unknown) echo "Unit not loaded" >&2; exit 5 ;;
      error) echo "Scheduler refused to stop" >&2; exit 1 ;;
    esac
    rm -f "$HOME/usage-enabled" ;;
  "--user enable --now cswap-usage.timer") touch "$HOME/usage-enabled" ;;
  "--user enable --now cswap-herdr.service") touch "$HOME/herdr-enabled" ;;
  "--user is-enabled cswap-herdr.service") test -f "$HOME/herdr-enabled" ;;
  "--user stop cswap-herdr.service") rm -f "$HOME/herdr-enabled" ;;
  "--user try-restart cswap-herdr.service") exit 0 ;;
  "--user is-enabled cswap-usage.timer") test -f "$HOME/usage-enabled" ;;
  "--user disable --now cswap-usage.timer") rm -f "$HOME/usage-enabled" ;;
  "print gui/"*"/org.cswap.usage"|"print user/"*"/org.cswap.usage") test -f "$HOME/usage-enabled" ;;
  "print gui/"*|"enable gui/"*|"enable user/"*) exit 0 ;;
  "bootstrap gui/"*|"bootstrap user/"*) touch "$HOME/usage-enabled" ;;
  "bootout gui/"*|"bootout user/"*) rm -f "$HOME/usage-enabled" ;;
  *) exit 1 ;;
esac
"#;

// Open and close script files in a child. Concurrent forks in this test
// process cannot inherit a writable descriptor to one of these executables.
fn write_executable(path: &Path, script: &str) {
    let status = Command::new("/bin/sh")
        .args(["-c", r#"printf '%s' "$2" > "$1" && chmod 755 "$1""#, "sh"])
        .arg(path)
        .arg(script)
        .status()
        .unwrap();
    assert!(status.success(), "could not create {}", path.display());
}

struct Env {
    home: TempDir,
}

impl Env {
    /// A home where Claude Code and Codex are installed and signed in, with a
    /// few shared files in each agent's own config dir.
    fn new() -> Env {
        let home = TempDir::new().unwrap();
        let h = home.path();

        let bin = h.join("bin");
        fs::create_dir_all(&bin).unwrap();
        for name in ["claude", "codex"] {
            let path = bin.join(name);
            write_executable(&path, FAKE_AGENT);
        }
        for name in ["systemctl", "launchctl"] {
            let path = bin.join(name);
            write_executable(&path, FAKE_SCHEDULER);
        }
        fs::create_dir_all(h.join("proc")).unwrap();

        let claude = h.join(".claude");
        fs::create_dir_all(claude.join("projects/proj-a")).unwrap();
        fs::create_dir_all(claude.join("skills")).unwrap();
        fs::write(claude.join("settings.json"), r#"{"model":"opus"}"#).unwrap();
        fs::write(claude.join("CLAUDE.md"), "# rules\n").unwrap();
        fs::write(
            claude.join(".credentials.json"),
            r#"{"claudeAiOauth":{"accessToken":"tok-own","refreshToken":"r","expiresAt":4102444800000}}"#,
        )
        .unwrap();
        fs::write(
            h.join(".claude.json"),
            r#"{"oauthAccount":{"emailAddress":"own@example.com"}}"#,
        )
        .unwrap();

        let codex = h.join(".codex");
        fs::create_dir_all(codex.join("sessions")).unwrap();
        fs::write(codex.join("config.toml"), "model = \"gpt\"\n").unwrap();
        fs::write(
            codex.join("auth.json"),
            r#"{"tokens":{"access_token":"a.b.c","account_id":"acct-own"}}"#,
        )
        .unwrap();
        Env { home }
    }

    fn home(&self) -> &Path {
        self.home.path()
    }

    fn cswap_home(&self) -> PathBuf {
        self.home().join(".cswap")
    }

    fn log_path(&self) -> PathBuf {
        self.home().join("agents.log")
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = self.program(BIN);
        c.args(args);
        c
    }

    fn harness_settings(&self, agent: &str, settings: Value) {
        let dir = self.cswap_home().join("harness").join(agent);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("settings.json"), settings.to_string()).unwrap();
    }

    /// Any program, in this home's environment and with nothing of the real
    /// one: the tests may themselves be run by an agent that cswap started.
    fn program(&self, bin: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut c = Command::new(bin);
        c.env_clear()
            .env("HOME", self.home())
            .env("CSWAP_HOME", self.cswap_home())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CEILING_DIRECTORIES",
                self.home().canonicalize().unwrap(),
            )
            .env("CSWAP_PROC", self.home().join("proc"))
            .env("CSWAP_OFFLINE", "1")
            .env("CSWAP_GUARD_WATCH_MS", "400")
            .env("CSWAP_NO_UPDATE_CHECK", "1")
            .env("CSWAP_FAKE_LOG", self.log_path())
            .env("SHELL", "/bin/bash")
            .env_remove("ZDOTDIR")
            .env_remove("XDG_CONFIG_HOME")
            .env("NO_COLOR", "1")
            // Only the fake agents and the system's own tools.
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.home().join("bin").display()),
            )
            .stdin(std::process::Stdio::null());
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }

    /// Run and expect success. Returns stdout.
    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(
            out.status.success(),
            "cswap {args:?} failed\nstdout: {}\nstderr: {}",
            text(&out.stdout),
            text(&out.stderr)
        );
        text(&out.stdout)
    }

    /// Run and expect failure. Returns stderr.
    fn fails(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(
            !out.status.success(),
            "cswap {args:?} should have failed\nstdout: {}",
            text(&out.stdout)
        );
        text(&out.stderr)
    }

    /// What the agents logged since the last call, and forget it.
    fn log(&self) -> String {
        let text = fs::read_to_string(self.log_path()).unwrap_or_default();
        let _ = fs::remove_file(self.log_path());
        text
    }

    fn account_dir(&self, key: &str) -> PathBuf {
        self.cswap_home().join("accounts").join(key)
    }

    /// The accounts cswap holds. The agents' own logins are not among them.
    fn list(&self) -> Vec<Value> {
        serde_json::from_str(&self.ok(&["list", "--json"])).unwrap()
    }

    /// The agents' own logins.
    fn roots(&self) -> Vec<Value> {
        serde_json::from_str(&self.ok(&["root", "--json"])).unwrap()
    }

    fn account(&self, key: &str) -> Value {
        self.list()
            .into_iter()
            .chain(self.roots())
            .find(|a| a["key"] == key)
            .unwrap_or_else(|| panic!("no account {key}"))
    }

    /// Add a Claude Code account that signs in as `email`.
    fn add_claude(&self, name: &str, email: &str) {
        let out = self
            .cmd(&["add", "claude", name])
            .env("CSWAP_FAKE_EMAIL", email)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out.stderr));
    }

    /// Put a fake agy and its signed-in profile in this home.
    fn add_agy(&self) {
        let bin = self.home().join("bin/agy");
        write_executable(&bin, FAKE_AGENT);
        fs::create_dir_all(self.home().join(".gemini/antigravity-cli")).unwrap();
        let account = self.account_dir("agy-1");
        let private = account.join("config_dir/antigravity-cli");
        fs::create_dir_all(&private).unwrap();
        fs::write(
            private.join("antigravity-oauth-token"),
            r#"{"token":{"refresh_token":"r"}}"#,
        )
        .unwrap();
        fs::write(account.join("settings.json"), r#"{"label":"agy-work"}"#).unwrap();
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The arguments one logged run was started with.
fn args_of(log: &str) -> Vec<&str> {
    log.lines()
        .filter_map(|l| l.strip_prefix("arg: "))
        .collect()
}

/// Every path under `dir` with what it is, so two listings can be compared.
fn tree(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(&d).unwrap().flatten() {
            let path = e.path();
            let md = fs::symlink_metadata(&path).unwrap();
            let rel = path.strip_prefix(dir).unwrap().display().to_string();
            if md.is_dir() {
                out.push(format!("{rel}/"));
                todo.push(path);
            } else {
                out.push(format!(
                    "{rel} {}",
                    fs::read(&path).map(|b| b.len()).unwrap_or(0)
                ));
            }
        }
    }
    out.sort();
    out
}

// ------------------------------------------------------------------- wrapper

#[test]
fn an_agents_arguments_reach_it_untouched() {
    let env = Env::new();
    let out = env.ok(&[
        "claude",
        "-p",
        "two words",
        "--model",
        "opus",
        "--help",
        "-h",
        "--version",
        "--",
        "--cswapish",
        "",
    ]);
    assert!(out.contains("claude ran"), "{out}");
    let log = env.log();
    assert_eq!(
        args_of(&log),
        [
            "-p",
            "two words",
            "--model",
            "opus",
            "--help",
            "-h",
            "--version",
            "--",
            "--cswapish",
            ""
        ],
        "{log}"
    );
    // The agent's own login: nothing is redirected.
    assert!(log.contains("CLAUDE_CONFIG_DIR=\n"), "{log}");
    assert!(log.contains("CSWAP_ACCOUNT=claude-0\n"), "{log}");
}

#[test]
fn cswap_native_runs_the_agent_on_its_own_login() {
    let env = Env::new();
    env.ok(&["add", "claude", "work"]);
    env.ok(&["use", "claude", "work"]);
    env.log();
    // `cswap --native <agent>` is `cswap <agent> --cswap=root`.
    env.ok(&["--native", "claude", "-p", "hi"]);
    let log = env.log();
    assert_eq!(args_of(&log), ["-p", "hi"]);
    assert!(log.contains("CSWAP_ACCOUNT=claude-0\n"), "{log}");
    assert!(log.contains("CLAUDE_CONFIG_DIR=\n"), "{log}");
    // `native` is a plain word for root.
    env.ok(&["claude", "--cswap=native"]);
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-0\n"));
    let err = env.fails(&["--native"]);
    assert!(err.contains("cswap --native <agent>"), "{err}");
}

#[test]
fn a_signed_out_account_without_a_terminal_is_refused_with_both_ways_out() {
    let env = Env::new();
    env.ok(&["add", "claude", "work"]);
    env.log();
    // The login goes away, as when the vendor ends it.
    fs::remove_file(
        env.account_dir("claude-1")
            .join("config_dir/.credentials.json"),
    )
    .unwrap();
    // Run by a program: nobody is there to sign in, so the agent never starts.
    let err = env.fails(&["claude", "--cswap=work"]);
    assert!(
        err.contains(
            "claude-1 (work) is not signed in. Run: cswap login claude-1, \
             or use claude's own login: cswap --native claude"
        ),
        "{err}"
    );
    assert_eq!(env.log(), "");
}

#[test]
fn a_disabled_account_is_refused_moves_the_default_and_comes_back() {
    let env = Env::new();
    env.add_claude("work", "work@example.com");
    env.add_claude("home", "home@example.com");
    env.ok(&["use", "claude", "work"]);
    env.log();

    // Off: the default moves on, and the command says so.
    let out = env.ok(&["disable", "work"]);
    assert!(out.contains("claude-1 (work) is disabled"), "{out}");
    assert!(out.contains("by itself, and the dashboard"), "{out}");
    assert!(out.contains("`claude` now starts on home."), "{out}");
    let work = env.account("claude-1");
    assert_eq!(work["enabled"], false);
    assert_eq!(work["state"], "disabled");
    assert_eq!(work["starts_here"], false);
    // herdr's bottom bar draws each account in its agent's own colour.
    assert_eq!(work["agent_name"], "Claude Code");
    assert_eq!(work["color"], "#d97757");
    assert_eq!(env.account("claude-2")["starts_here"], true);
    let listed = env.ok(&["list"]);
    assert!(listed.contains("disabled"), "{listed}");
    // The herdr menu neither lists it nor starts on it.
    let menu: Value = serde_json::from_str(&env.ok(&["herdr", "menu"])).unwrap();
    let claude = menu
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["agent"] == "claude")
        .unwrap();
    assert_eq!(claude["start"], "claude-2", "{claude}");
    assert!(
        claude["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["key"] != "claude-1" && a["selector"] != "work"),
        "{claude}"
    );
    // Resets of every account leave it out; named, it is there.
    let resets: Value = serde_json::from_str(&env.ok(&["usage", "resets", "--json"])).unwrap();
    assert!(
        resets
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["account"] != "claude-1"),
        "{resets}"
    );
    let resets: Value =
        serde_json::from_str(&env.ok(&["usage", "resets", "work", "--json"])).unwrap();
    assert_eq!(resets[0]["account"], "claude-1");

    // A launch that names it is refused, and nothing starts.
    let err = env.fails(&["claude", "--cswap=work"]);
    assert!(
        err.contains(
            "claude-1 (work) is disabled. Enable it in the dashboard or run: cswap enable claude-1"
        ),
        "{err}"
    );
    assert_eq!(env.log(), "");
    // In a list it is passed over.
    env.ok(&["claude", "--cswap=work,home"]);
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-2\n"));
    // It cannot be made the default.
    let err = env.fails(&["use", "claude", "work"]);
    assert!(err.contains("is disabled"), "{err}");
    // The last enabled one off: the agent falls back to its root login.
    let out = env.ok(&["disable", "home"]);
    assert!(out.contains("now starts on its root login"), "{out}");
    // Every account off: said so, not that there are none.
    let out = env.ok(&["usage"]);
    assert!(out.contains("Every account is disabled"), "{out}");
    let out = env.ok(&["sync"]);
    assert!(
        out.contains("Every account is disabled, so nothing to sync"),
        "{out}"
    );
    env.ok(&["claude"]);
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-0\n"));
    // Root cannot be disabled.
    let err = env.fails(&["disable", "claude:root"]);
    assert!(err.contains("always enabled"), "{err}");

    // On again: it starts as before.
    let out = env.ok(&["enable", "work"]);
    assert!(out.contains("claude-1 (work) is enabled."), "{out}");
    assert!(env.ok(&["enable", "work"]).contains("already enabled"));
    env.ok(&["claude", "--cswap=work"]);
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-1\n"));
}

#[test]
fn pages_are_hidden_and_shown_by_name_or_all() {
    let env = Env::new();
    env.add_claude("work", "work@example.com");
    assert_eq!(env.account("claude-1")["hidden_in"], json!([]));
    let out = env.ok(&["hide", "work", "usage", "Resets"]);
    assert!(
        out.contains("is on overview, analytics (and Accounts)"),
        "{out}"
    );
    assert_eq!(
        env.account("claude-1")["hidden_in"],
        json!(["usage", "resets"])
    );
    assert!(env.ok(&["list"]).contains("not on usage, resets"));
    let out = env.ok(&["hide", "work", "all"]);
    assert!(out.contains("on no dashboard page but Accounts"), "{out}");
    let out = env.ok(&["show", "work", "all"]);
    assert!(out.contains("on every dashboard page"), "{out}");
    assert_eq!(env.account("claude-1")["hidden_in"], json!([]));
    let err = env.fails(&["hide", "work", "sessions"]);
    assert!(err.contains("'sessions' is not a page"), "{err}");
    // `all` does not let a wrong word through.
    let err = env.fails(&["hide", "work", "all", "bogus"]);
    assert!(err.contains("'bogus' is not a page"), "{err}");
    assert_eq!(env.account("claude-1")["hidden_in"], json!([]));
    // Hidden, it still launches: hiding is about the dashboard only.
    env.ok(&["hide", "work", "all"]);
    env.log();
    env.ok(&["claude", "--cswap=work"]);
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-1\n"));
    // A disabled account keeps its choices, and says it is listed nowhere.
    env.ok(&["disable", "work"]);
    let out = env.ok(&["show", "work", "usage"]);
    assert!(out.contains("It is disabled"), "{out}");
    assert_eq!(
        env.account("claude-1")["hidden_in"],
        json!(["overview", "analytics", "resets"])
    );
}

#[test]
fn launch_defaults_reach_direct_and_shim_launches_once() {
    let env = Env::new();
    env.harness_settings(
        "codex",
        serde_json::json!({"start_mode":"never","sandbox":"workspace-write"}),
    );
    let shim = env.home().join("shims/codex");
    fs::create_dir_all(shim.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(BIN, &shim).unwrap();
    assert!(env
        .program(&shim)
        .args(["--cswap=root", "fix the test"])
        .status()
        .unwrap()
        .success());
    assert_eq!(
        args_of(&env.log()),
        [
            "--ask-for-approval",
            "never",
            "--sandbox",
            "workspace-write",
            "fix the test"
        ]
    );
    env.ok(&["codex", "--cswap=root", "-s", "read-only", "resume", "abc"]);
    assert_eq!(
        args_of(&env.log()),
        [
            "-s",
            "read-only",
            "resume",
            "--ask-for-approval",
            "never",
            "abc"
        ]
    );
    env.ok(&["codex", "login", "status"]);
    assert_eq!(args_of(&env.log()), ["login", "status"]);
}

#[test]
fn claude_trust_only_changes_the_chosen_cswap_account() {
    let env = Env::new();
    env.ok(&["add", "claude", "work"]);
    env.log();
    env.harness_settings("claude", serde_json::json!({"trust_folder": true}));
    let root = env.home().join(".claude.json");
    let root_before = fs::read(&root).unwrap();
    let account = env.account_dir("claude-1").join("config_dir/.claude.json");
    let account_before: Value = serde_json::from_slice(&fs::read(&account).unwrap()).unwrap();
    let folder = env.home().join("new folder");
    fs::create_dir(&folder).unwrap();
    let opts = |selector| {
        env.cmd(&["claude", selector, "hello"])
            .current_dir(&folder)
            .output()
            .unwrap()
    };
    assert!(opts("--cswap=root").status.success());
    assert_eq!(fs::read(&root).unwrap(), root_before);
    assert!(opts("--cswap=work").status.success());
    let mut expected = account_before;
    let key = folder.canonicalize().unwrap();
    expected["projects"][key.to_str().unwrap()]["hasTrustDialogAccepted"] = Value::Bool(true);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&account).unwrap()).unwrap(),
        expected
    );
    assert_eq!(fs::read(&root).unwrap(), root_before);
}

fn fixture_git(env: &Env, dir: &Path, args: &[&str]) {
    let out = env
        .program("git")
        .env(
            "PATH",
            std::env::var_os("PATH").expect("git is required on PATH"),
        )
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", text(&out.stderr));
}

fn empty_git_commit(env: &Env, repo: &Path) {
    fixture_git(
        env,
        repo,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "commit",
            "--allow-empty",
            "--no-gpg-sign",
            "-qm",
            "initial",
        ],
    );
}

fn add_linked_checkout(env: &Env, repo: &Path, linked: &Path) -> PathBuf {
    fixture_git(
        env,
        repo,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            linked.to_str().unwrap(),
        ],
    );
    let dir = linked.join("nested");
    fs::create_dir(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn new_git_repo(env: &Env, repo: &Path) {
    fs::create_dir_all(repo).unwrap();
    fixture_git(env, repo, &["init", "-q"]);
    empty_git_commit(env, repo);
}

fn claude_worktree(env: &Env) -> (PathBuf, PathBuf, PathBuf) {
    let parent = env.home().join("workspace");
    let repo = parent.join("main repo");
    new_git_repo(env, &repo);
    let dir = add_linked_checkout(env, &repo, &parent.join("linked checkout"));
    (
        parent.canonicalize().unwrap(),
        repo.canonicalize().unwrap(),
        dir,
    )
}

fn launch_claude_in(env: &Env, dir: &Path, selector: &str) {
    let out = env
        .cmd(&["claude", selector, "hello"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
}

#[test]
fn claude_trust_uses_the_main_repo_for_a_linked_worktree() {
    let env = Env::new();
    env.ok(&["add", "claude", "work"]);
    env.harness_settings("claude", json!({"trust_folder": true}));
    let (parent, repo, dir) = claude_worktree(&env);
    let account = env.account_dir("claude-1").join("config_dir/.claude.json");
    let mut original = json!({
        "projects": { parent.to_str().unwrap(): { "hasTrustDialogAccepted": true } }
    });
    fs::write(&account, original.to_string()).unwrap();
    launch_claude_in(&env, &dir, "--cswap=work");
    for path in [&repo, &dir] {
        original["projects"][path.to_str().unwrap()]["hasTrustDialogAccepted"] = json!(true);
    }
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&account).unwrap()).unwrap(),
        original
    );

    // A root already trusted by Claude covers the linked worktree on its own.
    original["projects"]
        .as_object_mut()
        .unwrap()
        .remove(dir.to_str().unwrap());
    let compact = original.to_string();
    fs::write(&account, &compact).unwrap();
    launch_claude_in(&env, &dir, "--cswap=work");
    assert_eq!(fs::read_to_string(&account).unwrap(), compact);
}

#[test]
fn claude_shares_only_an_explicit_import_approval_for_the_repo() {
    let env = Env::new();
    env.ok(&["add", "claude", "work"]);
    assert!(env
        .cmd(&["add", "claude", "other"])
        .env("CSWAP_FAKE_EMAIL", "other@example.com")
        .output()
        .unwrap()
        .status
        .success());
    let (parent, repo, dir) = claude_worktree(&env);
    let root = repo.to_str().unwrap();
    let account = env.account_dir("claude-1").join("config_dir/.claude.json");
    let donor = env.account_dir("claude-2").join("config_dir/.claude.json");
    let native = env.home().join(".claude.json");
    let native_before = fs::read(&native).unwrap();
    let original = json!({ "projects": { root: { "hasTrustDialogAccepted": true, "keep": 42 } } });
    fs::write(&account, original.to_string()).unwrap();
    let mut source = json!({ "projects": {
        parent.to_str().unwrap(): { "hasClaudeMdExternalIncludesApproved": true },
        root: { "hasClaudeMdExternalIncludesApproved": false,
                "hasClaudeMdExternalIncludesWarningShown": true, "other": "donor only" }
    } });
    fs::write(&donor, source.to_string()).unwrap();
    env.harness_settings("claude", json!({"trust_folder": true}));
    launch_claude_in(&env, &dir, "--cswap=work");
    assert_eq!(fs::read_to_string(&account).unwrap(), original.to_string());

    source["projects"][root]["hasClaudeMdExternalIncludesApproved"] = json!(true);
    let donor_before = source.to_string();
    fs::write(&donor, &donor_before).unwrap();
    env.harness_settings("claude", json!({"trust_folder": false}));
    launch_claude_in(&env, &dir, "--cswap=work");
    assert_eq!(fs::read_to_string(&account).unwrap(), original.to_string());

    env.harness_settings("claude", json!({"trust_folder": true}));
    launch_claude_in(&env, &dir, "--cswap=root");
    assert_eq!(fs::read(&native).unwrap(), native_before);
    launch_claude_in(&env, &dir, "--cswap=work");
    let mut expected = original;
    expected["projects"][root]["hasClaudeMdExternalIncludesApproved"] = json!(true);
    expected["projects"][root]["hasClaudeMdExternalIncludesWarningShown"] = json!(true);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&account).unwrap()).unwrap(),
        expected
    );
    assert_eq!(fs::read_to_string(&donor).unwrap(), donor_before);
    assert_eq!(fs::read(&native).unwrap(), native_before);

    expected["projects"][root]["hasClaudeMdExternalIncludesApproved"] = json!(false);
    fs::write(&account, expected.to_string()).unwrap();
    launch_claude_in(&env, &dir, "--cswap=work");
    assert_eq!(fs::read_to_string(&account).unwrap(), expected.to_string());
}

#[test]
fn claude_can_read_a_native_import_approval_without_changing_it() {
    let env = Env::new();
    env.ok(&["add", "claude", "work"]);
    env.harness_settings("claude", json!({"trust_folder": true}));
    let (_, repo, dir) = claude_worktree(&env);
    let root = repo.to_str().unwrap();
    let native = env.home().join(".claude.json");
    let native_before =
        json!({ "projects": { root: { "hasClaudeMdExternalIncludesApproved": true } } })
            .to_string();
    fs::write(&native, &native_before).unwrap();
    launch_claude_in(&env, &dir, "--cswap=work");
    let account = env.account_dir("claude-1").join("config_dir/.claude.json");
    let config: Value = serde_json::from_slice(&fs::read(&account).unwrap()).unwrap();
    assert_eq!(
        config["projects"][root],
        json!({
            "hasTrustDialogAccepted": true,
            "hasClaudeMdExternalIncludesApproved": true,
            "hasClaudeMdExternalIncludesWarningShown": true
        })
    );
    assert_eq!(fs::read_to_string(&native).unwrap(), native_before);
}

fn trust_test_account(env: &Env) -> PathBuf {
    env.ok(&["add", "claude", "work"]);
    env.harness_settings("claude", json!({"trust_folder": true}));
    let file = env.account_dir("claude-1").join("config_dir/.claude.json");
    fs::write(&file, b"{}").unwrap();
    file
}

fn assert_linked_checkout_stays_local(env: &Env, dir: &Path, unrelated: &Path) {
    let file = trust_test_account(env);
    let wrong = unrelated.canonicalize().unwrap();
    fs::write(
        env.home().join(".claude.json"),
        json!({ "projects": {
            wrong.to_str().unwrap(): { "hasClaudeMdExternalIncludesApproved": true }
        }})
        .to_string(),
    )
    .unwrap();
    launch_claude_in(env, dir, "--cswap=work");
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(file).unwrap()).unwrap(),
        json!({ "projects": {
            dir.parent().unwrap().to_str().unwrap(): { "hasTrustDialogAccepted": true },
            dir.to_str().unwrap(): { "hasTrustDialogAccepted": true }
        }})
    );
}

#[test]
fn claude_uses_the_linked_checkout_when_the_common_dir_is_bare() {
    let env = Env::new();
    let repo = env.home().join("source");
    new_git_repo(&env, &repo);
    let storage = env.home().join("storage");
    fs::create_dir(&storage).unwrap();
    // Even a bare repository named exactly .git has no main working tree.
    fixture_git(
        &env,
        &storage,
        &["clone", "-q", "--bare", repo.to_str().unwrap(), ".git"],
    );
    let dir = add_linked_checkout(&env, &storage.join(".git"), &env.home().join("linked"));
    assert_linked_checkout_stays_local(&env, &dir, &storage);
}

#[test]
fn claude_uses_the_linked_checkout_when_the_git_directory_is_separate() {
    let env = Env::new();
    let repo = env.home().join("main");
    let storage = env.home().join("storage");
    fs::create_dir(&storage).unwrap();
    fixture_git(
        &env,
        env.home(),
        &[
            "init",
            "-q",
            "--separate-git-dir",
            storage.join("repo.git").to_str().unwrap(),
            repo.to_str().unwrap(),
        ],
    );
    empty_git_commit(&env, &repo);
    let dir = add_linked_checkout(&env, &repo, &env.home().join("linked"));
    assert_linked_checkout_stays_local(&env, &dir, &storage);
}

#[test]
fn claude_uses_the_linked_checkout_for_a_submodule_worktree() {
    let env = Env::new();
    let source = env.home().join("source");
    let repo = env.home().join("super");
    new_git_repo(&env, &source);
    new_git_repo(&env, &repo);
    fixture_git(
        &env,
        &repo,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            source.to_str().unwrap(),
            "libs/sub",
        ],
    );
    let dir = add_linked_checkout(&env, &repo.join("libs/sub"), &env.home().join("linked"));
    assert_linked_checkout_stays_local(&env, &dir, &repo.join(".git/modules/libs"));
}

#[test]
fn claude_keeps_the_visible_main_root_for_a_symlinked_git_directory() {
    let env = Env::new();
    let repo = env.home().join("main");
    let storage = env.home().join("storage");
    let metadata = storage.join("gitdir");
    new_git_repo(&env, &repo);
    fs::create_dir(&storage).unwrap();
    fs::rename(repo.join(".git"), &metadata).unwrap();
    std::os::unix::fs::symlink(&metadata, repo.join(".git")).unwrap();
    let dir = add_linked_checkout(&env, &repo, &env.home().join("linked"));
    let gitfile = dir.parent().unwrap().join(".git");
    let linked_admin = fs::read_to_string(&gitfile).unwrap();
    let linked_admin = Path::new(linked_admin.trim_end().strip_prefix("gitdir: ").unwrap());

    // A pointer that only names the physical store can't prove the main root.
    let suffix = fs::canonicalize(linked_admin).unwrap();
    fs::write(&gitfile, format!("gitdir: {}\n", suffix.display())).unwrap();
    assert_linked_checkout_stays_local(&env, &dir, &storage);

    // A pointer through the checkout's own .git still names the checkout.
    let through_main = repo.join(".git").join(
        suffix
            .strip_prefix(metadata.canonicalize().unwrap())
            .unwrap(),
    );
    fs::write(&gitfile, format!("gitdir: {}\n", through_main.display())).unwrap();
    let file = env.account_dir("claude-1").join("config_dir/.claude.json");
    fs::write(&file, b"{}").unwrap();
    launch_claude_in(&env, &dir, "--cswap=work");
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(file).unwrap()).unwrap(),
        json!({ "projects": {
            repo.canonicalize().unwrap().to_str().unwrap(): { "hasTrustDialogAccepted": true },
            dir.to_str().unwrap(): { "hasTrustDialogAccepted": true }
        }})
    );
}

#[test]
fn claude_falls_back_to_folder_trust_for_a_broken_gitfile_without_running_git() {
    let env = Env::new();
    let file = trust_test_account(&env);
    let repo = env.home().join("broken");
    let dir = repo.join("nested");
    fs::create_dir_all(&dir).unwrap();
    fs::write(repo.join(".git"), b"gitdir: missing\n").unwrap();
    write_executable(
        &env.home().join("bin/git"),
        "#!/bin/sh\ntouch \"$HOME/git-ran\"\nexit 1\n",
    );
    let parent = env.home().canonicalize().unwrap();
    let original =
        json!({ "projects": { parent.to_str().unwrap(): { "hasTrustDialogAccepted": true } } });
    fs::write(&file, original.to_string()).unwrap();
    launch_claude_in(&env, &dir, "--cswap=work");
    assert_eq!(fs::read_to_string(&file).unwrap(), original.to_string());

    fs::write(&file, b"{}").unwrap();
    launch_claude_in(&env, &dir, "--cswap=work");
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(file).unwrap()).unwrap(),
        json!({ "projects": { dir.canonicalize().unwrap().to_str().unwrap(): { "hasTrustDialogAccepted": true } } })
    );
    assert!(!env.home().join("git-ran").exists());
}

#[test]
fn claude_can_launch_in_a_non_utf8_subdirectory() {
    let env = Env::new();
    let file = trust_test_account(&env);
    let repo = env.home().join("repo");
    new_git_repo(&env, &repo);
    let folder = repo.join(OsString::from_vec(vec![0xff]));
    fs::create_dir(&folder).unwrap();
    launch_claude_in(&env, &folder, "--cswap=work");
    assert_eq!(fs::read(&file).unwrap(), b"{}");
}

#[test]
fn claude_add_dir_preserves_folder_scope_and_does_not_import_approvals() {
    let env = Env::new();
    let file = trust_test_account(&env);
    let (_, repo, _) = claude_worktree(&env);
    let added = repo.join("docs");
    fs::create_dir(&added).unwrap();
    let cwd = env.home().join("outside");
    fs::create_dir(&cwd).unwrap();
    fs::write(
        env.home().join(".claude.json"),
        json!({ "projects": {
            repo.to_str().unwrap(): { "hasClaudeMdExternalIncludesApproved": true }
        }})
        .to_string(),
    )
    .unwrap();
    let out = env
        .cmd(&[
            "claude",
            "--cswap=work",
            "hello",
            "--add-dir",
            added.to_str().unwrap(),
        ])
        .current_dir(&cwd)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(file).unwrap()).unwrap(),
        json!({ "projects": {
            cwd.canonicalize().unwrap().to_str().unwrap(): { "hasTrustDialogAccepted": true },
            added.to_str().unwrap(): { "hasTrustDialogAccepted": true }
        }})
    );
}

#[test]
fn codex_already_trusted_folder_needs_no_override_or_config_write() {
    let env = Env::new();
    env.harness_settings("codex", serde_json::json!({"trust_folder": true}));
    let folder = env.home().join("another.worktree");
    fs::create_dir(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();
    let config = env.home().join(".codex/config.toml");
    let run = || {
        env.cmd(&["codex", "-C", folder.to_str().unwrap(), "hello"])
            .output()
            .unwrap()
    };
    assert!(run().status.success());
    let first = env.log();
    let first = args_of(&first);
    assert_eq!(first[0], "--config");
    assert!(first[1].contains(folder.to_str().unwrap()));
    assert_eq!(first[2..], ["-C", folder.to_str().unwrap(), "hello"]);
    let text = format!(
        "[projects.\"{}\"]\ntrust_level = \"trusted\"\n",
        folder.display()
    );
    fs::write(&config, &text).unwrap();
    assert!(run().status.success());
    assert_eq!(
        args_of(&env.log()),
        ["-C", folder.to_str().unwrap(), "hello"]
    );
    assert_eq!(fs::read_to_string(&config).unwrap(), text);
}

#[test]
fn the_cswap_flag_picks_the_account_and_is_removed() {
    let env = Env::new();
    env.ok(&["add", "claude", "work"]);
    env.log();
    let dir = env.account_dir("claude-1").join("config_dir");

    for selector in [
        "--cswap=work",
        "--cswap=1",
        "--cswap=claude-1",
        "--cswap=new@example.com",
    ] {
        env.ok(&["claude", "--resume", selector, "fix the bug"]);
        let log = env.log();
        assert_eq!(
            args_of(&log),
            ["--resume", "fix the bug"],
            "{selector}: {log}"
        );
        assert!(
            log.contains(&format!("CLAUDE_CONFIG_DIR={}\n", dir.display())),
            "{selector}: {log}"
        );
        assert!(
            log.contains("CSWAP_ACCOUNT=claude-1\n"),
            "{selector}: {log}"
        );
    }

    // The agent's own login is asked for as `root`. `default` was its name
    // in earlier builds and still works.
    for selector in ["root", "default"] {
        env.ok(&["claude", &format!("--cswap={selector}")]);
        assert!(env.log().contains("CSWAP_ACCOUNT=claude-0\n"), "{selector}");
    }
}

#[test]
fn an_unknown_account_starts_nothing() {
    let env = Env::new();
    let err = env.fails(&["claude", "--cswap=nope", "-p", "hi"]);
    assert!(err.contains("nope"), "{err}");
    assert_eq!(env.log(), "", "the agent must not have been started");
}

#[test]
fn the_agents_exit_code_is_cswaps_exit_code() {
    let env = Env::new();
    let out = env
        .cmd(&["codex", "exec", "x"])
        .env("CSWAP_FAKE_EXIT", "7")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(7));
}

#[test]
fn the_default_and_the_pin_variable_choose_the_account() {
    let env = Env::new();
    env.ok(&["add", "claude", "work"]);
    env.log();

    // Out of the box a bare launch stays on the agent's own login.
    env.ok(&["claude"]);
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-0\n"));
    assert_eq!(env.account("claude-0")["starts_here"], true);
    assert!(env.ok(&["use", "claude"]).contains("root login"));

    // A pin for one shell wins over the default.
    let out = env
        .cmd(&["claude"])
        .env("CSWAP_CLAUDE", "work")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-1\n"));

    env.ok(&["use", "claude", "work"]);
    env.ok(&["claude"]);
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-1\n"));
    assert_eq!(env.account("claude-1")["starts_here"], true);
    assert_eq!(env.account("claude-0")["starts_here"], false);
    assert!(env.ok(&["use", "claude"]).contains("work"));

    // The flag wins over both.
    let out = env
        .cmd(&["claude", "--cswap=0"])
        .env("CSWAP_CLAUDE", "work")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-0\n"));

    // Codex was never touched by any of this.
    env.ok(&["codex"]);
    assert!(env.log().contains("CSWAP_ACCOUNT=codex-0\n"));

    // And back to the agent's own login.
    env.ok(&["use", "claude", "default"]);
    env.ok(&["claude"]);
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-0\n"));
    env.fails(&["use", "claude", "nobody"]);
}

/// Since Claude Code 2.1.341 a conversation belongs to the account that
/// started it. A launch that no one named an account for, such as a script's
/// `claude --resume <id>` through the shim, resumes on that account, so
/// Claude does not stop to ask and copy it.
#[test]
fn a_bare_resume_goes_to_the_account_that_owns_the_conversation() {
    let env = Env::new();
    env.ok(&["add", "claude", "work"]);
    let id = "8aed1181-175f-4ca4-a9a8-a9f192f76a2e";
    let work_uuid = "81e436b5-0000-4000-8000-000000000002";
    let settings = env.account_dir("claude-1").join("settings.json");
    let mut meta: Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
    meta["identity"]["account_id"] = serde_json::json!(work_uuid);
    fs::write(&settings, meta.to_string()).unwrap();
    let transcript = |via: &str| {
        let dir = env.home().join(".claude/projects/-home-me-code");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(format!("{id}.jsonl")),
            format!(
                "{{\"type\":\"session-owner\",\"accountUuid\":\"{work_uuid}\",\"organizationUuid\":\"o\"{via},\"sessionId\":\"{id}\"}}\n"
            ),
        )
        .unwrap();
    };
    transcript(r#","via":"login""#);
    env.log();

    // The default is the agent's own login, but the conversation is work's.
    env.ok(&["claude", "--model", "opus", "--resume", id]);
    let log = env.log();
    assert!(log.contains("CSWAP_ACCOUNT=claude-1\n"), "{log}");
    assert!(
        log.contains(&format!("arg: opus\narg: --resume\narg: {id}\n")),
        "{log}"
    );
    // Through the PATH shim, as a script types it.
    env.ok(&["shims", "on", "claude"]);
    let out = env.bare("claude", &["-r", id]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-1\n"));

    // An account named on the command line is kept: a switch does that.
    env.ok(&["claude", "--cswap=0", "--resume", id]);
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-0\n"));
    // So is a pin for the shell, and an automatic pick asked for by name.
    let out = env
        .cmd(&["claude", "--resume", id])
        .env("CSWAP_CLAUDE", "0")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-0\n"));
    // What an automatic pick chooses here, with nothing to resume.
    let picked = |args: &[&str]| -> String {
        env.ok(args);
        let log = env.log();
        let line = log
            .lines()
            .find(|l| l.starts_with("CSWAP_ACCOUNT="))
            .unwrap();
        line.to_string()
    };
    let auto = picked(&["claude", "--cswap=auto"]);
    assert_eq!(picked(&["claude", "--cswap=auto", "--resume", id]), auto);
    // An automatic start that nobody asked for gives way, as the default does.
    env.ok(&["use", "claude", "auto"]);
    assert_eq!(
        picked(&["claude", "--resume", id]),
        "CSWAP_ACCOUNT=claude-1"
    );
    env.ok(&["use", "claude", "default"]);
    // A conversation Claude does not bind stays on the default.
    transcript("");
    env.ok(&["claude", "--resume", id]);
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-0\n"));
}

/// Who the agent's own login is signed in as can change outside cswap. The
/// owner check reads it as it is now, as every cswap command does, not as
/// cswap stored it at its last refresh.
#[test]
fn a_bare_resume_reads_the_agents_own_login_as_it_is_now() {
    let env = Env::new();
    env.ok(&["add", "claude", "work"]);
    env.ok(&["use", "claude", "work"]);
    let id = "8aed1181-175f-4ca4-a9a8-a9f192f76a2e";
    let (a, b) = (
        "aaaaaaaa-0000-4000-8000-00000000000a",
        "bbbbbbbb-0000-4000-8000-00000000000b",
    );
    let dir = env.home().join(".claude/projects/-home-me-code");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(format!("{id}.jsonl")),
        format!(
            "{{\"type\":\"session-owner\",\"accountUuid\":\"{a}\",\"organizationUuid\":\"o\",\"via\":\"login\",\"sessionId\":\"{id}\"}}\n"
        ),
    )
    .unwrap();
    let root = |stored: &str, now: &str| {
        let mut meta: Value = serde_json::from_str(
            &fs::read_to_string(env.account_dir("claude-1").join("settings.json")).unwrap(),
        )
        .unwrap();
        meta["id"] = 0.into();
        meta["label"] = "".into();
        meta["identity"] = serde_json::json!({ "email": "own@example.com", "account_id": stored });
        fs::create_dir_all(env.account_dir("claude-0")).unwrap();
        fs::write(
            env.account_dir("claude-0").join("settings.json"),
            meta.to_string(),
        )
        .unwrap();
        fs::write(
            env.home().join(".claude.json"),
            format!(
                r#"{{"oauthAccount":{{"emailAddress":"own@example.com","accountUuid":"{now}"}}}}"#
            ),
        )
        .unwrap();
    };
    env.log();
    // The default is root itself. Stored as A but signed in as B now, while
    // work is A: the conversation is work's, so it goes there.
    env.ok(&["use", "claude", "default"]);
    let work = env.account_dir("claude-1").join("settings.json");
    let mut meta: Value = serde_json::from_str(&fs::read_to_string(&work).unwrap()).unwrap();
    meta["identity"]["account_id"] = a.into();
    fs::write(&work, meta.to_string()).unwrap();
    root(a, b);
    env.ok(&["claude", "--resume", id]);
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-1\n"));
    // Stored as nobody, signed in as A now: root is A, and stays.
    root("", a);
    env.ok(&["claude", "--resume", id]);
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-0\n"));
    meta["identity"]["account_id"] = serde_json::Value::Null;
    fs::write(&work, meta.to_string()).unwrap();
    env.ok(&["use", "claude", "work"]);
    // Stored as A, signed in as B now: no account here owns it.
    root(a, b);
    env.ok(&["claude", "--resume", id]);
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-1\n"));
    // Stored as B, signed in as A now: it resumes on root.
    root(b, a);
    env.ok(&["claude", "--resume", id]);
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-0\n"));
}

#[test]
fn start_with_default_and_an_agent_needs_no_terminal() {
    let env = Env::new();
    env.ok(&["start", "--default", "codex", "--", "exec", "hello there"]);
    let log = env.log();
    assert!(log.contains("run: codex\n"), "{log}");
    assert_eq!(args_of(&log), ["exec", "hello there"], "{log}");
}

// ------------------------------------------------------------------ accounts

/// Each agent's own way to sign in with a browser on another device, and no
/// browser opened on this one.
#[test]
fn a_remote_sign_in_uses_the_agents_own_option() {
    let env = Env::new();
    write_executable(&env.home().join("bin/agy"), FAKE_AGENT);
    write_executable(&env.home().join("bin/grok"), FAKE_AGENT);
    for (agent, args) in [
        ("claude", &["auth", "login"][..]),
        ("codex", &["login", "--device-auth"]),
        ("grok", &["login", "--device-auth"]),
        ("agy", &["login", "--no-browser"]),
    ] {
        // The stand-in need not know how to sign in as every agent.
        let out = env
            .cmd(&["add", agent, "server", "--remote"])
            .output()
            .unwrap();
        let said = text(&out.stderr);
        assert!(
            said.contains("Open the link on any device"),
            "{agent}: {said}"
        );
        // agy is pointed at its account by an option in front of these.
        let log = env.log();
        assert!(args_of(&log).ends_with(args), "{agent}: {log}");
    }
    let out = env
        .cmd(&["add", "claude", "both", "--remote", "--here"])
        .output()
        .unwrap();
    assert!(!out.status.success());
}

#[test]
fn add_shares_everything_but_the_login() {
    let env = Env::new();
    let native_before = tree(&env.home().join(".claude"));

    let out = env.ok(&["add", "claude", "work"]);
    assert!(
        out.contains("work is signed in as new@example.com"),
        "{out}"
    );
    let log = env.log();
    assert_eq!(args_of(&log), ["auth", "login"], "{log}");

    let dir = env.account_dir("claude-1").join("config_dir");
    // Shared: links into the agent's own dir.
    for name in ["settings.json", "CLAUDE.md", "projects", "skills"] {
        let md = fs::symlink_metadata(dir.join(name)).unwrap();
        assert!(md.file_type().is_symlink(), "{name} should be a link");
    }
    assert_eq!(
        fs::read_to_string(dir.join("settings.json")).unwrap(),
        r#"{"model":"opus"}"#
    );
    // Private: the login is a real file of its own.
    let creds = dir.join(".credentials.json");
    assert!(!fs::symlink_metadata(&creds)
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(fs::read_to_string(&creds).unwrap().contains("tok-new"));
    assert_eq!(
        fs::metadata(env.cswap_home()).unwrap().permissions().mode() & 0o077,
        0,
        "~/.cswap must be private"
    );

    // Nothing was written into the agent's own dir, and its login is intact.
    assert_eq!(tree(&env.home().join(".claude")), native_before);

    let acc = env.account("claude-1");
    assert_eq!(acc["name"], "work");
    assert_eq!(acc["email"], "new@example.com");
    assert_eq!(acc["signed_in"], true);
    assert_eq!(env.account("claude-0")["email"], "own@example.com");
}

#[test]
fn the_agents_own_logins_are_roots_and_not_accounts() {
    let env = Env::new();
    assert!(env.list().is_empty());
    let keys: Vec<String> = env
        .roots()
        .iter()
        .map(|d| d["key"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(keys, ["claude-0", "codex-0"]);
    for d in env.roots() {
        assert_eq!(d["name"], "root");
        assert_eq!(d["same_login_as"], Value::Null);
    }

    // The native login and one managed account may hold the same login.
    fs::write(env.home().join(".claude.json"), r#"{"oauthAccount":{"emailAddress":"own@example.com","accountUuid":"person-a","organizationUuid":"org-a"}}"#).unwrap();
    assert!(env
        .cmd(&["add", "claude", "mine"])
        .env("CSWAP_FAKE_EMAIL", "own@example.com")
        .env("CSWAP_FAKE_UUID", "person-a")
        .env("CSWAP_FAKE_ORG", "org-a")
        .output()
        .unwrap()
        .status
        .success());
    let keys: Vec<String> = env
        .list()
        .iter()
        .map(|a| a["key"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(keys, ["claude-1"]);
    assert_eq!(env.account("claude-0")["same_login_as"], "mine");

    let text = env.ok(&["root"]);
    assert!(
        text.contains("own@example.com") && text.contains("same login as mine"),
        "{text}"
    );
    // The command's name in earlier builds still works.
    assert_eq!(env.ok(&["defaults"]), text);
    let list = env.ok(&["list"]);
    // One row: the account. The agent's own login is not listed with it.
    assert!(list.contains("mine"), "{list}");
    assert_eq!(list.matches("own@example.com").count(), 1, "{list}");
    // Nowhere is the old word for it, except as the spelling of a flag:
    // `cswap --native <agent>` and `--cswap=native` are plain words for root.
    for cmd in [&["list"][..], &["root"], &["usage"], &["resets"], &["-h"]] {
        let out = env.ok(cmd).to_lowercase();
        let prose = out.replace("--cswap=native", "").replace("--native", "");
        assert!(!prose.contains("native"), "cswap {cmd:?}\n{out}");
    }
    let help = env.ok(&["-h"]);
    assert!(
        help.contains("cswap --native <agent>") && help.contains("--cswap=native"),
        "{help}"
    );
    // The same Claude person in another organization is a separate login.
    fs::write(env.home().join(".claude.json"), r#"{"oauthAccount":{"emailAddress":"own@example.com","accountUuid":"person-a","organizationUuid":"org-b"}}"#).unwrap();
    assert_eq!(env.account("claude-0")["same_login_as"], Value::Null);
}

#[test]
fn every_account_has_a_name() {
    let env = Env::new();
    // No name and nobody to ask: nothing is added and no sign-in runs.
    let err = env.fails(&["add", "claude"]);
    assert!(err.contains("name"), "{err}");
    for bad in ["3", "root", "default", "auto", "two words"] {
        let err = env.fails(&["add", "claude", bad]);
        assert!(err.contains("name"), "{bad}: {err}");
    }
    assert_eq!(env.log(), "", "no sign-in must have run");
    assert!(env.list().is_empty());

    env.add_claude("work", "a@example.com");
    env.add_claude("side", "b@example.com");
    // A name is one account's, within its agent.
    let err = env.fails(&["add", "claude", "work"]);
    assert!(err.contains("work"), "{err}");
    let err = env.fails(&["rename", "side", "work"]);
    assert!(err.contains("work"), "{err}");

    env.ok(&["rename", "side", "play"]);
    assert_eq!(env.account("claude-2")["name"], "play");
    env.log();
    env.ok(&["claude", "--cswap=play"]);
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-2\n"));
    env.fails(&["claude", "--cswap=side"]);
    // The agent's own login is called root, and that cannot change.
    env.fails(&["rename", "claude-0", "mine"]);
}

#[test]
fn a_claude_login_is_unique_to_a_person_and_organization() {
    let env = Env::new();
    let add = |name: &str, org: &str| {
        env.cmd(&["add", "claude", name])
            .env("CSWAP_FAKE_EMAIL", "a@example.com")
            .env("CSWAP_FAKE_UUID", "person-a")
            .env("CSWAP_FAKE_ORG", org)
            .output()
            .unwrap()
    };
    assert!(add("work", "org-a").status.success());

    let out = add("again", "org-a");
    assert!(!out.status.success());
    let err = text(&out.stderr);
    assert!(
        err.contains("work already holds the login a@example.com"),
        "{err}"
    );
    assert!(!env.account_dir("claude-2").exists());
    assert_eq!(env.list().len(), 1);
    let out = add("again", "org-b");
    assert!(out.status.success(), "{}", text(&out.stderr));
    let saved: Value = serde_json::from_slice(
        &fs::read(env.account_dir("claude-2").join("settings.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["identity"]["account_id"], "person-a");
    assert_eq!(saved["identity"]["org_id"], "org-b");
}

fn fake_codex_token(person: Option<&str>, workspace: &str) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

    let payload = json!({
        "email": "same@example.com",
        "https://api.openai.com/auth": {
            "chatgpt_user_id": person,
            "chatgpt_account_id": workspace
        }
    });
    format!("h.{}.sig", URL_SAFE_NO_PAD.encode(payload.to_string()))
}

fn codex_sign_in(env: &Env, args: &[&str], person: Option<&str>, workspace: &str) -> Output {
    env.cmd(args)
        .env("CSWAP_FAKE_ACCT", workspace)
        .env("CSWAP_FAKE_ID_TOKEN", fake_codex_token(person, workspace))
        .output()
        .unwrap()
}

#[test]
fn a_codex_login_is_unique_to_a_person_and_workspace() {
    let env = Env::new();
    let add = |name, person, workspace| {
        codex_sign_in(&env, &["add", "codex", name], Some(person), workspace)
    };
    for (name, person, workspace) in [
        ("work", "person-a", "space-a"),
        ("coworker", "person-b", "space-a"),
        ("personal", "person-a", "space-b"),
    ] {
        let out = add(name, person, workspace);
        assert!(out.status.success(), "{}", text(&out.stderr));
    }
    let out = add("duplicate", "person-a", "space-a");
    assert!(!out.status.success());
    let err = text(&out.stderr);
    assert!(err.contains("work already holds"), "{err}");
    assert!(!env.account_dir("codex-4").exists());

    let out = codex_sign_in(&env, &["login", "coworker"], Some("person-a"), "space-a");
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("work holds the same login"));
}

/// An agent that hides its account stops `remove`, but not an add that has to
/// take its new account back.
#[cfg(target_os = "linux")]
#[test]
fn an_add_that_fails_leaves_nothing_while_an_agent_hides_its_account() {
    use std::os::unix::fs::MetadataExt;
    let env = Env::new();
    let add = |name| codex_sign_in(&env, &["add", "codex", name], Some("person-a"), "space-a");
    assert!(add("work").status.success());
    let proc = env.home().join("proc/42");
    fs::create_dir_all(proc.join("environ")).unwrap();
    fs::write(proc.join("comm"), "codex\n").unwrap();
    let uid = fs::metadata(&proc).unwrap().uid();
    let status = format!("State:\tS (sleeping)\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\n");
    fs::write(proc.join("status"), status).unwrap();

    let err = env.fails(&["remove", "work", "--yes"]);
    assert!(err.contains("pid 42"), "{err}");
    let out = add("duplicate");
    assert!(text(&out.stderr).contains("was not added"));
    assert!(!env.account_dir("codex-2").exists());
    let out = env
        .cmd(&["add", "codex", "team"])
        .env("CSWAP_FAKE_FAIL", "1")
        .output()
        .unwrap();
    assert!(text(&out.stderr).contains("nothing was added"));
    assert!(!env.account_dir("codex-2").exists());
}

#[test]
fn codex_checks_a_legacy_profile_using_the_current_login_when_available() {
    let env = Env::new();
    let add = |name, person| codex_sign_in(&env, &["add", "codex", name], person, "space-a");
    assert!(add("work", Some("person-a")).status.success());
    let dir = env.account_dir("codex-1");
    let file = dir.join("settings.json");
    let mut settings: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    settings["identity"]
        .as_object_mut()
        .unwrap()
        .remove("user_id");
    fs::write(&file, settings.to_string()).unwrap();

    let out = add("duplicate", Some("person-a"));
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("work already holds"));

    let auth = json!({"tokens": {"access_token": "a.b.c", "account_id": "space-a",
        "id_token": fake_codex_token(None, "space-a") }});
    fs::write(dir.join("config_dir/auth.json"), auth.to_string()).unwrap();
    let out = add("new", Some("person-a"));
    assert!(out.status.success(), "{}", text(&out.stderr));
}

#[test]
fn a_file_the_agent_makes_later_is_shared_at_the_next_launch() {
    let env = Env::new();
    env.ok(&["add", "claude", "work"]);
    let dir = env.account_dir("claude-1").join("config_dir");
    fs::create_dir_all(env.home().join(".claude/plugins")).unwrap();
    assert!(fs::symlink_metadata(dir.join("plugins")).is_err());
    env.ok(&["claude", "--cswap=1"]);
    assert!(fs::symlink_metadata(dir.join("plugins"))
        .unwrap()
        .file_type()
        .is_symlink());
}

#[test]
fn a_sign_in_that_fails_adds_nothing() {
    let env = Env::new();
    let out = env
        .cmd(&["add", "codex", "team"])
        .env("CSWAP_FAKE_FAIL", "1")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        text(&out.stderr).contains("nothing was added"),
        "{}",
        text(&out.stderr)
    );
    assert!(!env.account_dir("codex-1").exists());
    assert!(env.list().is_empty());

    // The name is free again.
    env.ok(&["add", "codex", "team"]);
    assert_eq!(env.account("codex-1")["name"], "team");
}

#[test]
fn aliases_are_extra_names_that_can_be_set_shown_and_cleared() {
    let env = Env::new();
    env.add_claude("work", "a@example.com");
    env.add_claude("side", "b@example.com");
    assert_eq!(env.account("claude-2")["name"], "side");
    assert_eq!(env.account("claude-2")["aliases"], serde_json::json!([]));

    // An alias cannot be another account's name or alias.
    let err = env.fails(&["alias", "claude-2", "work"]);
    assert!(err.contains("work"), "{err}");
    env.ok(&["alias", "side", "play", "s"]);
    let acc = env.account("claude-2");
    assert_eq!(acc["name"], "side", "an alias does not replace the name");
    assert_eq!(acc["aliases"], serde_json::json!(["play", "s"]));
    let err = env.fails(&["alias", "work", "play"]);
    assert!(err.contains("play"), "{err}");
    let shown = env.ok(&["alias", "side"]);
    assert!(shown.contains("play") && shown.contains('s'), "{shown}");

    env.log();
    for name in ["side", "play", "s"] {
        env.ok(&["claude", &format!("--cswap={name}")]);
        assert!(env.log().contains("CSWAP_ACCOUNT=claude-2\n"), "{name}");
    }
    env.ok(&["alias", "side", "--clear"]);
    assert_eq!(env.account("claude-2")["aliases"], serde_json::json!([]));
    env.fails(&["claude", "--cswap=play"]);
    env.ok(&["claude", "--cswap=side"]);
}

#[test]
fn remove_deletes_the_account_and_leaves_the_agents_own_login() {
    let env = Env::new();
    env.ok(&["add", "claude", "work"]);
    env.ok(&["use", "claude", "work"]);

    // Without --yes and without a terminal, nothing is removed.
    env.fails(&["remove", "work"]);
    assert!(env.account_dir("claude-1").exists());

    env.ok(&["remove", "work", "--yes"]);
    assert!(!env.account_dir("claude-1").exists());
    assert!(env.home().join(".claude/.credentials.json").exists());
    // A bare launch fell back to the agent's own login.
    env.log();
    env.ok(&["claude"]);
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-0\n"));

    let err = env.fails(&["remove", "claude-0", "--yes"]);
    assert!(err.contains("own login"), "{err}");
}

// ------------------------------------------------------------- look and help

#[test]
fn help_names_every_command_in_groups() {
    let env = Env::new();
    for flag in ["-h", "--help"] {
        let out = env.ok(&[flag]);
        for word in [
            "FOR AGENTS",
            "cswap agent-info",
            "USAGE",
            "AGENTS",
            "LOOK",
            "ACCOUNTS",
            "UPKEEP",
            "SETUP",
            "EXAMPLES",
            "cswap start",
            "cswap dashboard [page]",
            "ps  ",
            "root  ",
            "add <agent> <name>",
            "rename <account> <name>",
            "use <agent> [account]",
            "update  ",
            "shims [on|off]",
            "uninstall  ",
            "herdr switch",
            "herdr restart <t>",
            "herdr install",
            "--cswap=",
            "--cswap  ",
        ] {
            assert!(out.contains(word), "{flag}: help lacks {word:?}\n{out}");
        }
        assert!(
            out.lines().all(|l| l.chars().count() <= 100),
            "a help line is too long\n{out}"
        );
        // The guide for agents is named before anything else.
        assert!(
            out.find("agent-info").unwrap() < out.find("USAGE").unwrap(),
            "{flag}: agent-info is not at the top\n{out}"
        );
    }
    assert!(env.ok(&["--version"]).contains(env!("CARGO_PKG_VERSION")));
    // A mistyped command is an error, not a silent dashboard.
    env.fails(&["nonsense"]);
}

#[test]
fn usage_sample_records_every_window_and_reuses_the_last_attempt() {
    let env = Env::new();
    env.add_agy();
    // Only the fake Antigravity login is due in this round.
    fs::remove_dir_all(env.home().join(".claude")).unwrap();
    fs::remove_dir_all(env.home().join(".codex")).unwrap();
    fs::remove_dir_all(env.home().join(".gemini")).unwrap();
    let usage_file = env.home().join("usage.json");
    fs::write(&usage_file, include_str!("fixtures/agy-usage.json")).unwrap();
    let sample = || {
        let out = env
            .cmd(&["usage", "sample", "--json"])
            .env("CSWAP_FAKE_AGY_USAGE", &usage_file)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out.stderr));
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let (first, second) = std::thread::scope(|scope| {
        let other = scope.spawn(sample);
        (sample(), other.join().unwrap())
    });
    let rounds = [first, second];
    assert_eq!(
        rounds
            .iter()
            .filter(|r| r["fetched"] == serde_json::json!(["agy-1"]))
            .count(),
        1
    );
    assert_eq!(
        rounds
            .iter()
            .filter(|r| r["fetched"] == serde_json::json!([]))
            .count(),
        1
    );

    let dir = env.cswap_home().join("usage/samples/agy-1");
    let stored = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|path| path.extension().is_some_and(|e| e == "jsonl"))
        .unwrap();
    let data = fs::read_to_string(stored).unwrap();
    let sample: Value = serde_json::from_str(&data).unwrap();
    assert_eq!(sample["source"], "background");
    let windows = sample["windows"].as_array().unwrap();
    assert_eq!(windows.len(), 4);
    assert!(windows.iter().any(|w| w["quota_group"] == "Claude & GPT"));
    assert!(windows.iter().any(|w| w["quota_group"] == "Gemini"));

    let status: Value =
        serde_json::from_str(&env.ok(&["usage", "service", "status", "--json"])).unwrap();
    assert_eq!(status["last_run"], sample["t"]);
    assert!(env.ok(&["usage", "sample", "--quiet"]).is_empty());
    let resets: Value =
        serde_json::from_str(&env.ok(&["usage", "resets", "agy-1", "--json"])).unwrap();
    assert_eq!(resets[0]["account"], "agy-1");
    assert_eq!(resets[0]["resets"], serde_json::json!([]));
    assert_eq!(resets[0]["cycles"], serde_json::json!([]));
}

type Time = chrono::DateTime<chrono::Utc>;

/// Give `agy-1` readings of its week on disk, each with its time, the percent
/// and the deadline. The last one is what its last fetch read.
fn read_week(env: &Env, readings: &[(Time, f64, Time)]) {
    read_week_for(env, "agy-1", readings);
}

fn read_week_for(env: &Env, key: &str, readings: &[(Time, f64, Time)]) {
    let window = |used: f64, due: Time| {
        serde_json::json!([{
            "kind": "weekly", "label": "week", "quota_group": null,
            "used_pct": used, "resets_at": due, "window_secs": 604_800
        }])
    };
    let samples = env.cswap_home().join("usage/samples").join(key);
    fs::create_dir_all(&samples).unwrap();
    for &(t, used, due) in readings {
        use std::io::Write;
        let sample = serde_json::json!({
            "t": t, "source": "background", "windows": window(used, due)
        });
        let path = samples.join(format!("{}.jsonl", t.date_naive()));
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        writeln!(file, "{sample}").unwrap();
    }
    let &(read_at, used, due) = readings.last().unwrap();
    let settings = env.account_dir(key).join("settings.json");
    let mut saved: Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
    saved["refresh"] = serde_json::json!({ "data": {
        "fetched_at": read_at, "windows": window(used, due)
    }});
    fs::write(&settings, saved.to_string()).unwrap();
}

#[test]
fn usage_resets_has_the_cycles_of_the_analytics_page() {
    // The week resets on Friday. On Monday its use is given back, on Tuesday
    // a part of it, and Friday is still when it resets. It is Wednesday.
    let env = Env::new();
    env.add_agy();
    let now = chrono::Utc::now();
    let friday = now - chrono::Duration::days(5);
    let day = |days: i64| friday + chrono::Duration::days(days);
    let minutes = |t: Time, n| t + chrono::Duration::minutes(n);
    let next = day(7);
    let readings = [
        (minutes(friday, -5), 90.0, friday),
        (minutes(friday, 5), 1.0, next),
        (minutes(day(3), -5), 85.0, next),
        (day(3), 0.0, next),
        (minutes(day(4), -5), 80.0, next),
        (day(4), 40.0, next),
        (minutes(now, -5), 55.0, next),
    ];
    read_week(&env, &readings);

    let found: Value =
        serde_json::from_str(&env.ok(&["usage", "resets", "agy-1", "--json"])).unwrap();
    let each = |list: &str, field: &str| -> Vec<Value> {
        let list = found[0][list].as_array().unwrap();
        list.iter().map(|c| c[field].clone()).collect()
    };
    // The first is the week before, whose start is known by its deadline.
    assert_eq!(
        each("cycles", "ended"),
        ["scheduled", "restored", "partial"]
    );
    assert_eq!(each("cycles", "cause"), ["weekly", "banked", "partial"]);
    assert_eq!(each("resets", "cause"), ["weekly", "banked", "partial"]);
    assert_eq!(each("cycles", "used_at_end"), [90.0, 85.0, 80.0]);
    assert_eq!(each("cycles", "peak_used"), [90.0, 85.0, 80.0]);
    assert_eq!(each("cycles", "samples"), [1, 2, 2]);
    assert_eq!(each("cycles", "window")[0]["kind"], "weekly");
    // Each ends where the next begins. Only closed ones are here, so scripts
    // find an end in every one; the open one has a list of its own.
    let times = |list: [Time; 3]| list.map(|t| serde_json::json!(t));
    assert_eq!(each("cycles", "start"), times([day(-7), friday, day(3)]));
    assert_eq!(each("cycles", "end"), times([friday, day(3), day(4)]));
    assert_eq!(each("open_cycles", "start"), [serde_json::json!(day(4))]);
    assert_eq!(each("open_cycles", "used_at_end"), [55.0]);
    let open = found[0]["open_cycles"][0].as_object().unwrap();
    assert!(!open.contains_key("end") && !open.contains_key("ended"));
    // The share from the cache is only there when asked for: without it the
    // command reads no log, so it makes no ledger.
    let ledger = env.cswap_home().join("usage/ledger.json");
    assert!(!open.contains_key("cache_pct") && !ledger.exists());
    let asked = env.ok(&["usage", "resets", "agy-1", "--json", "--cache-pct"]);
    let mut asked: Value = serde_json::from_str(&asked).unwrap();
    assert!(ledger.exists());
    // No log here says what was sent, so no share of it is known. The rest
    // is the same.
    for list in ["cycles", "open_cycles"] {
        for cycle in asked[0][list].as_array_mut().unwrap() {
            let share = cycle.as_object_mut().unwrap().remove("cache_pct");
            assert_eq!(share, Some(Value::Null));
        }
    }
    assert_eq!(asked, found);
    env.fails(&["usage", "resets", "--cache-pct"]);
    // The resets keep the words they had, with the two new ones beside them.
    assert_eq!(each("resets", "kind"), ["scheduled", "restored", "partial"]);
    assert_eq!(each("resets", "used_before"), [90.0, 85.0, 80.0]);

    let said = env.ok(&["usage", "resets", "agy-1"]);
    for words in [
        "· weekly · 90.0% used before",
        "· partial · 80.0% used before",
        "· ended banked · 85.0% peak",
        "to now · 55.0% peak · 55.0% so far",
    ] {
        assert!(said.contains(words), "{words}\n{said}");
    }
}

#[test]
fn usage_warns_by_the_pace_since_the_latest_reset_of_any_kind() {
    // The week resets on Friday. On Sunday a reset came with no reading for
    // 4.8 hours, so how much it gave back is not known. On Monday all of it was
    // given back, also seen hours later. By Wednesday 60% is used again.
    let env = Env::new();
    env.add_agy();
    let now = chrono::Utc::now();
    let friday = now - chrono::Duration::days(5);
    let hour = |hours: i64| friday + chrono::Duration::hours(hours);
    let next = hour(7 * 24);
    read_week(
        &env,
        &[
            (hour(1), 5.0, next),
            (hour(48), 99.0, next),
            (hour(48) + chrono::Duration::minutes(288), 38.0, next),
            (hour(66), 70.0, next),
            (hour(72), 2.0, next),
            (now, 60.0, next),
        ],
    );
    let found: Value =
        serde_json::from_str(&env.ok(&["usage", "resets", "agy-1", "--json"])).unwrap();
    let words = |list: &str, field: &str| -> Vec<Value> {
        let list = found[0][list].as_array().unwrap();
        list.iter().map(|c| c[field].clone()).collect()
    };
    assert_eq!(words("cycles", "ended"), ["reset", "restored"]);
    assert_eq!(words("resets", "kind"), ["reset", "restored"]);
    assert_eq!(words("open_cycles", "used_at_end"), [60.0]);
    assert_eq!(words("resets", "gap_secs"), [17_280, 21_600]);
    let said = env.ok(&["usage", "resets", "agy-1"]);
    assert!(said.contains("· reset · 99.0% used before"), "{said}");
    assert!(said.contains("· ended reset · 99.0% peak"), "{said}");

    // 30% a day since Monday is used up 16 hours before Friday. Counted from
    // the Friday before it is 12% a day, and would last.
    let said = env.ok(&["usage", "agy-1"]);
    assert!(said.contains("runs out 16h"), "{said}");
}

#[test]
fn usage_resets_calls_a_planned_reset_scheduled_in_both_lists() {
    let env = Env::new();
    env.add_agy();
    let friday = chrono::Utc::now() - chrono::Duration::days(9);
    let hour = |hours: i64| friday + chrono::Duration::hours(hours);
    let found = || -> Value {
        serde_json::from_str(&env.ok(&["usage", "resets", "agy-1", "--json"])).unwrap()
    };
    // With no reading there is no cycle, and each list is there and empty.
    for list in ["resets", "cycles", "open_cycles"] {
        assert_eq!(found()[0][list], serde_json::json!([]), "{list}");
    }
    read_week(
        &env,
        &[
            (hour(-1), 70.0, friday),
            (hour(1), 2.0, hour(168)),
            (hour(167), 90.0, hour(168)),
            (hour(169), 1.0, hour(336)),
        ],
    );
    let found = found();
    // The week before the first reset, and the one after it.
    assert_eq!(found[0]["cycles"].as_array().unwrap().len(), 2);
    assert_eq!(found[0]["cycles"][0]["ended"], "scheduled");
    assert_eq!(found[0]["cycles"][1]["ended"], "scheduled");
    assert_eq!(found[0]["resets"][1]["kind"], "scheduled");
    assert!(found[0]["cycles"][0]["end"].is_string());
}

#[test]
fn bare_refresh_fetches_usage() {
    let env = Env::new();
    env.add_agy();
    let usage_file = env.home().join("usage.json");
    fs::write(&usage_file, include_str!("fixtures/agy-usage.json")).unwrap();
    let out = env
        .cmd(&["refresh"])
        .env("CSWAP_FAKE_AGY_USAGE", &usage_file)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(env.ok(&["usage", "agy-1"]).contains("Gemini wk"));
}

/// herdr's bottom bar (integrations/herdr/mods/cswap-status/usage.js
/// refreshedKeys) reads `cswap refresh`: each line starts with `✓` or `✗`,
/// one space, the key and a space, with no colour when piped. Its node test
/// holds the same lines.
#[test]
fn refresh_prints_a_mark_and_the_key_first() {
    let env = Env::new();
    env.add_agy();
    let usage_file = env.home().join("usage.json");
    fs::write(&usage_file, include_str!("fixtures/agy-usage.json")).unwrap();
    let out = env
        .cmd(&["refresh"])
        .env("CSWAP_FAKE_AGY_USAGE", &usage_file)
        .output()
        .unwrap();
    let lines = text(&out.stdout);
    assert!(!lines.contains('\x1b'), "{lines:?}");
    // One line per account fetched, each `<mark> <key> `.
    let starts: Vec<(&str, &str)> = lines
        .lines()
        .map(|l| {
            let mut words = l.splitn(3, ' ');
            (words.next().unwrap_or(""), words.next().unwrap_or(""))
        })
        .collect();
    for (mark, _) in &starts {
        assert!(*mark == "\u{2713}" || *mark == "\u{2717}", "{lines:?}");
    }
    // agy-1 answers from the fake file; the Claude root, offline, fails.
    assert!(starts.contains(&("\u{2713}", "agy-1")), "{lines:?}");
    assert!(starts.contains(&("\u{2717}", "claude-0")), "{lines:?}");
}

/// Antigravity takes seconds to answer, the others well under one: each line
/// comes as its account answers, and the list says when it was asked, so the
/// popup of herdr's bottom bar can show it at once.
#[test]
fn a_slow_account_holds_up_no_other_in_a_refresh() {
    use std::io::BufRead;
    let env = Env::new();
    env.add_agy();
    let usage_file = env.home().join("usage.json");
    fs::write(&usage_file, include_str!("fixtures/agy-usage.json")).unwrap();
    // This agy answers only once the test says so.
    let go = env.home().join("go");
    write_executable(
        &env.home().join("bin/agy"),
        &format!(
            "#!/bin/sh\ni=0\nwhile [ ! -e '{}' ] && [ $i -lt 200 ]; do sleep 0.05; i=$((i+1)); done\ncat '{}'\n",
            go.display(),
            usage_file.display()
        ),
    );
    assert_eq!(env.account("agy-1")["asked_at"], Value::Null);
    let mut child = env
        .cmd(&["refresh"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = std::io::BufReader::new(child.stdout.take().unwrap()).lines();
    let first = lines.next().unwrap().unwrap();
    assert!(!first.contains(" agy-"), "{first}");
    // It is saved and told apart from the one still on its way.
    let key = first.split(' ').nth(1).unwrap().to_string();
    assert!(env.account(&key)["asked_at"].is_string(), "{key}");
    assert_eq!(env.account("agy-1")["asked_at"], Value::Null);
    fs::write(&go, "").unwrap();
    let rest: Vec<String> = lines.map(|l| l.unwrap()).collect();
    assert!(
        rest.iter().any(|l| l.starts_with("\u{2713} agy-1 ")),
        "{rest:?}"
    );
    assert!(child.wait().unwrap().success());
    assert!(env.account("agy-1")["asked_at"].is_string());
}

#[test]
fn agy_wraps_and_lists_both_windows_of_each_group() {
    let env = Env::new();
    env.add_agy();
    assert!(env
        .ok(&["shell-init", "zsh"])
        .contains("agy() { command cswap agy \"$@\"; }"));
    assert!(!env.ok(&["--help"]).contains("experimental"));

    let usage_file = env.home().join("usage.json");
    fs::write(&usage_file, include_str!("fixtures/agy-usage.json")).unwrap();
    let out = env
        .cmd(&["refresh", "agy-1"])
        .env("CSWAP_FAKE_AGY_USAGE", &usage_file)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{} {}",
        text(&out.stdout),
        text(&out.stderr)
    );
    let out = env.ok(&["usage", "agy-1"]);
    for label in [
        "Gemini wk",
        "Gemini 5h",
        "Claude & GPT wk",
        "Claude & GPT 5h",
        "Claude Opus 5.5, Claude Sonnet 5.5",
    ] {
        assert!(out.contains(label), "{out}");
    }
    for line in out
        .lines()
        .filter(|l| l.contains("Claude & GPT w") || l.contains("Claude & GPT 5h"))
    {
        assert!(line.contains("0%") && !line.contains("has reset"), "{line}");
    }
    let account = env.account("agy-1");
    let windows = account["windows"].as_array().unwrap();
    assert_eq!(windows.len(), 4);
    for w in windows.iter().filter(|w| w["label"] == "Claude & GPT") {
        assert!(w["resets_at"].is_null());
        assert_eq!(w["used_pct"], 0.0);
    }
    assert_eq!(account["plan"], "");

    // The old cache can still contain the epoch as a date.
    let path = env.account_dir("agy-1").join("settings.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let w = &mut saved["refresh"]["data"]["windows"][0];
    // A 1.5 reader understands Other and ignores the optional marker.
    assert_eq!(w["kind"], "other");
    assert_eq!(w["session_scoped"], true);
    // This build can still read the spelling written before the fix.
    w["kind"] = "session_scoped".into();
    w.as_object_mut().unwrap().remove("session_scoped");
    w["resets_at"] = "1970-01-01T00:00:00Z".into();
    w["used_pct"] = 20.0.into();
    fs::write(path, saved.to_string()).unwrap();
    let account = env.account("agy-1");
    let w = account["windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["label"] == "Gemini" && w["kind"] == "session_scoped")
        .unwrap();
    assert_eq!(w["used_pct"], 0.0);
    assert!(w["resets_at"].is_null());

    let list = env.ok(&["ls"]);
    assert!(
        list.contains("Antigravity") && list.contains("agy-work"),
        "{list}"
    );
    let menu: Value = serde_json::from_str(&env.ok(&["herdr", "menu"])).unwrap();
    let agy = menu
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["agent"] == "agy")
        .unwrap();
    assert_eq!(agy["bins"], serde_json::json!(["agy"]));
    assert_eq!(agy["accounts"][1]["selector"], "agy-work");
    let doctor = env.run(&["doctor"]);
    assert!(
        text(&doctor.stdout).contains("Antigravity"),
        "{}",
        text(&doctor.stdout)
    );

    env.ok(&["shims", "on", "agy"]);
    assert!(env.shims().join("agy").is_symlink());
    env.log();
    let run = env.bare("agy", &["--cswap=agy-work", "--conversation", SESSION]);
    assert!(run.status.success(), "{}", text(&run.stderr));
    let log = env.log();
    let config = env.account_dir("agy-1").join("config_dir");
    let home_flag = format!("--gemini_dir={}", config.display());
    assert_eq!(
        args_of(&log),
        [home_flag.as_str(), "--conversation", SESSION]
    );
    assert!(log.contains("CSWAP_ACCOUNT=agy-1"), "{log}");
}

#[test]
fn a_corrupt_agy_account_does_not_prevent_other_launches_or_listing() {
    let env = Env::new();
    env.add_agy();
    env.add_claude("work", "work@example.com");
    env.log();
    let corrupt = env.account_dir("agy-2").join("settings.json");
    fs::create_dir_all(corrupt.parent().unwrap()).unwrap();
    fs::write(&corrupt, b"{not JSON").unwrap();
    env.harness_settings(
        "claude",
        serde_json::json!({
            "start_mode": "future_mode",
            "sandbox": "future_sandbox"
        }),
    );
    env.harness_settings("agy", serde_json::json!({"start": "2"}));

    let check = |out: Output| {
        let stderr = text(&out.stderr);
        assert!(out.status.success(), "{stderr}");
        assert_eq!(
            stderr.matches("skipping account agy-2").count(),
            1,
            "{stderr}"
        );
        assert!(stderr.contains("settings.json"), "{stderr}");
        text(&out.stdout)
    };
    check(env.run(&["claude", "--cswap=work", "continue work"]));
    let log = env.log();
    assert_eq!(args_of(&log), ["continue work"]);
    assert!(log.contains("CSWAP_ACCOUNT=claude-1"), "{log}");

    env.ok(&["shims", "on", "claude"]);
    check(env.bare("claude", &["--cswap=work", "through the shim"]));
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-1"));
    check(env.run(&["agy", "--cswap=agy-2,agy-1"]));
    assert!(env.log().contains("CSWAP_ACCOUNT=agy-1"));

    for args in [
        &["agy"][..],
        &["agy", "--cswap=agy-2"],
        &["agy", "--cswap=2"],
    ] {
        let stderr = env.fails(args);
        assert!(stderr.contains("cannot use account agy-2"), "{stderr}");
    }
    assert!(env.log().is_empty());
    let list: Vec<Value> = serde_json::from_str(&check(env.run(&["list", "--json"]))).unwrap();
    assert!(list.iter().any(|a| a["key"] == "claude-1"));
    assert!(list.iter().any(|a| a["key"] == "agy-1"));
    assert!(!list.iter().any(|a| a["key"] == "agy-2"));
    assert!(check(env.run(&["usage", "claude-1", "-r"])).contains("work"));

    let menu: Value = serde_json::from_str(&check(env.run(&["herdr", "menu"]))).unwrap();
    let agy = menu
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["agent"] == "agy")
        .unwrap();
    assert!(agy["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .all(|a| a["key"] != "agy-2"));
    let live: Value = serde_json::from_str(&check(env.run(&["herdr", "ls", "--json"]))).unwrap();
    assert_eq!(live, serde_json::json!([]));
    let hc = env.home().join("bin/hc");
    write_executable(&hc, "#!/bin/sh\nprintf '%s\\n' '{\"uptime_ms\":0}'\n");
    let save: Value = serde_json::from_str(&check(env.run(&["herdr", "save", "--json"]))).unwrap();
    assert_eq!(save["wrote"], "yes");
    assert_eq!(fs::read(corrupt).unwrap(), b"{not JSON");
}

/// A stand-in for herdr's `hc`. The terminal `t7` has the process named in
/// `hc/pid` in front; Ctrl+C ends it, and a send puts the next agent there.
/// With `hc/direct` the agent is the terminal's own program until it dies,
/// and a shell after that, as herdr does for a kept terminal. `hc/ls` is what
/// `hc ls` lists: the terminals under `t7`. With `hc/swallow` the shell has
/// text at its prompt that swallows the next line sent, until a Ctrl+C
/// clears it. `hc/argv-<pid>` is the command line herdr shows for the
/// program in front, as a JSON array. With `hc/pinned`, t7 is pinned. With `hc/term-pid`, herdr names that
/// pid as the terminal's own program. With `hc/guard`, the screen once the
/// launch is sent is `hc/screen-<guard>.json`: Claude's account question with
/// the cursor on option 0, 1 or 2; its confirmation of the copy (`c0` on
/// Continue, `c1` on Go Back) once Enter chose the copy; `clear` once Enter
/// chose Continue; `exited` once Enter chose Exit or Change login. Down, Up
/// and Enter move it as Claude would, and herdr counts the terminal blocked
/// while a dialog shows. Before the launch the screen is a shell prompt.
const FAKE_HC: &str = r#"#!/bin/sh
dir="$HOME/hc"
old=$(cat "$dir/pid")
case "$1" in
  server) printf '{"uptime_ms":%s}\n' "$(cat "$dir/uptime" 2>/dev/null || echo 86400000)" ;;
  run)
    echo "$*" >> "$dir/log"
    while [ -f "$dir/pause-run" ]; do sleep 0.02; done
    mkdir -p "$dir/launched"
    address=t$(($(find "$dir/launched" -type f | wc -l) + 9))
    parent=null
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --parent) parent="\"$2\""; shift ;;
        --name)
          if [ -f "$dir/fail-$2" ]; then echo "launch refused" >&2; exit 1; fi
          shift ;;
        cswap) break ;;
      esac
      shift
    done
    pid=800${address#t}
    proc="$HOME/proc/$pid"
    mkdir -p "$proc"
    printf 'HC_TERMINAL_ID=%s\0' "$address" > "$proc/environ"
    printf '%s\0' "$@" > "$proc/cmdline"
    if [ "$2" = herdr ]; then
      echo cswap > "$proc/comm"
      argv="[\"cswap\",\"herdr\",\"sleeper\",\"$4\"]"
    else
      echo "$2" > "$proc/comm"
      argv="[\"$2\"]"
    fi
    printf '{"address":"%s","state":"live","parent":%s,"foreground":{"pid":%s,"argv":%s}}\n' "$address" "$parent" "$pid" "$argv" > "$dir/launched/$address"
    printf '{"address":"%s"}\n' "$address"
    ;;
  get)
    if [ -f "$dir/error-once-$2" ]; then
      mv "$dir/error-once-$2" "$dir/reconnected-$2"
      echo "core reconnecting" >&2
      exit 1
    fi
    if [ -f "$dir/error-$2" ]; then echo "core reconnecting" >&2; exit 1; fi
    if [ -f "$dir/launched/$2" ]; then
      cat "$dir/launched/$2"
      if [ -f "$dir/exit-$2" ]; then
        printf '{"address":"%s","state":"finished"}\n' "$2" > "$dir/launched/$2"
      fi
      exit 0
    fi
    if [ -f "$dir/gone" ]; then echo "no terminal" >&2; exit 3; fi
    if kill -0 "$old" 2>/dev/null; then front=$old
    elif [ -f "$dir/sent" ]; then front=$(cat "$dir/next")
    else front=1; fi
    if [ -f "$dir/direct" ] && [ "$front" = "$old" ]; then argv=claude; else argv=/bin/zsh; fi
    if [ -f "$dir/keep" ]; then keep=true; else keep=false; fi
    if [ "$front" = 1 ]; then name=zsh; else name=claude; fi
    printf '{"address":"t7","state":"live","keep":%s,"argv":["%s"],' "$keep" "$argv"
    if [ -f "$dir/term-pid" ]; then printf '"pid":%s,' "$(cat "$dir/term-pid")"; fi
    status=$(cat "$dir/status")
    if [ -f "$dir/guard" ] && [ -f "$dir/sent" ]; then
      case "$(cat "$dir/guard")" in 0|1|2|c0|c1) status=blocked ;; esac
    fi
    printf '"status":{"state":"%s"},' "$status"
    if [ -f "$dir/pinned" ]; then pin=',"cswap.pinned":"1796707788000"'; else pin=''; fi
    printf '"labels":{"where":"Engineering / CLI"%s},' "$pin"
    if [ -f "$dir/argv-$front" ]; then fargv=$(cat "$dir/argv-$front"); else fargv='[]'; fi
    printf '"foreground":{"pid":%s,"name":"%s","argv":%s}}\n' "$front" "$name" "$fargv"
    ;;
  ls)
    if [ -f "$dir/pause-ls" ]; then
      touch "$dir/listing"
      while [ -f "$dir/pause-ls" ]; do sleep 0.02; done
    fi
    if [ -f "$dir/ls" ]; then cat "$dir/ls"
    else
      printf '{"terminals":['
      comma=''
      for record in "$dir/launched"/t*; do
        if [ -f "$record" ]; then printf '%s%s' "$comma" "$(cat "$record")"; comma=','; fi
      done
      echo ']}'
    fi
    ;;
  read)
    if [ -f "$dir/guard" ] && [ -f "$dir/sent" ]; then cat "$dir/screen-$(cat "$dir/guard").json"
    else printf '{"complete":true,"how":"screen","text":"> "}\n'; fi
    ;;
  keys)
    echo "$*" >> "$dir/log"
    if kill "$old" 2>/dev/null; then :
    elif [ -f "$dir/swallow" ]; then
      n=$(($(cat "$dir/swallow") - 1))
      if [ "$n" -le 0 ]; then rm "$dir/swallow"; else echo "$n" > "$dir/swallow"; fi
    fi
    if [ -f "$dir/guard" ]; then
      shift 2
      for k in "$@"; do
        s=$(cat "$dir/guard")
        case "$k" in
          down) case "$s" in 0) echo 1 > "$dir/guard" ;; 1) echo 2 > "$dir/guard" ;; c0) echo c1 > "$dir/guard" ;; esac ;;
          up) case "$s" in 1) echo 0 > "$dir/guard" ;; 2) echo 1 > "$dir/guard" ;; c1) echo c0 > "$dir/guard" ;; esac ;;
          enter)
            case "$s" in
              2) echo c1 > "$dir/guard" ;;
              c0) echo clear > "$dir/guard" ;;
              c1) echo 2 > "$dir/guard" ;;
              *) echo exited > "$dir/guard" ;;
            esac ;;
        esac
      done
    fi
    ;;
  keep) echo "$*" >> "$dir/log"; : > "$dir/keep" ;;
  label) echo "$*" >> "$dir/log" ;;
  send)
    echo "$*" >> "$dir/log"
    if [ ! -f "$dir/swallow" ]; then
      mv "$dir/next-proc" "$HOME/proc/$(cat "$dir/next")"
      : > "$dir/sent"
    fi
    ;;
esac
exit 0
"#;

/// A process that lives until it is killed and belongs to nobody, so that it
/// is gone the moment it ends. Returns its pid.
fn orphan() -> u32 {
    let out = Command::new("sh")
        .args(["-c", "sleep 300 >/dev/null 2>&1 & echo $!"])
        .output()
        .unwrap();
    text(&out.stdout).trim().parse().unwrap()
}

/// End process `pid` and wait until it is gone, so that herdr's stand-in,
/// which asks `kill -0` what runs in a terminal, no longer sees it.
fn stop(pid: &str) {
    let _ = Command::new("kill").arg(pid).status();
    while Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
    {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

const SESSION: &str = "32efd4c2-3347-4240-a60a-61b639bc1ece";
/// Claude's copy of `SESSION` to another account.
const COPY: &str = "3ea5d3ba-3796-4dcd-8252-9b6e5a22568f";

/// A home with a `work` account beside the root login, herdr's stand-in on
/// the PATH, and Claude Code running in terminal t7 on the root login with
/// the command line `cmdline`, in a conversation that has a transcript.
/// Returns the pid that will be the agent once it runs on `work`.
fn herdr_terminal(env: &Env, cmdline: &str) -> u32 {
    env.add_claude("work", "work@example.com");
    let h = env.home();
    let hc = h.join("bin/hc");
    write_executable(&hc, FAKE_HC);

    let (old, next) = (orphan(), orphan());
    let proc_of = |dir: PathBuf, environ: &str, cmdline: &str| {
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("comm"), "claude\n").unwrap();
        fs::write(dir.join("environ"), environ).unwrap();
        fs::write(dir.join("cmdline"), cmdline).unwrap();
    };
    proc_of(
        h.join("proc").join(old.to_string()),
        "HC_TERMINAL_ID=t7\0",
        cmdline,
    );
    fs::create_dir_all(h.join("hc")).unwrap();
    fs::write(h.join("hc/pid"), old.to_string()).unwrap();
    fs::write(h.join("hc/next"), next.to_string()).unwrap();
    fs::write(h.join("hc/status"), "idle").unwrap();
    fs::create_dir_all(h.join(".claude/sessions")).unwrap();
    fs::write(
        h.join(format!(".claude/sessions/{old}.json")),
        format!(r#"{{"pid":{old},"sessionId":"{SESSION}"}}"#),
    )
    .unwrap();
    fs::write(
        h.join(format!(".claude/projects/proj-a/{SESSION}.jsonl")),
        "{}\n",
    )
    .unwrap();
    // What the agent will look like once it runs on `work`.
    let work_dir = env.account_dir("claude-1").join("config_dir");
    proc_of(
        h.join("hc/next-proc"),
        &format!("CLAUDE_CONFIG_DIR={}\0", work_dir.display()),
        "claude\0",
    );
    next
}

/// The kernel has a wrapper (`node`, pid 7001) lead the foreground group of
/// t7's shell (pid 7000), whatever runs under it: herdr's program in front
/// is the agent the wrapper started, so the two views never agree.
fn wrapped(env: &Env) {
    let h = env.home();
    for (pid, name) in [(7000, "zsh"), (7001, "node")] {
        let dir = h.join("proc").join(pid.to_string());
        fs::create_dir_all(&dir).unwrap();
        // pid (name) state ppid pgrp session tty_nr tpgid ...
        fs::write(
            dir.join("stat"),
            format!("{pid} ({name}) S 1 {pid} 7000 34816 7001 0"),
        )
        .unwrap();
        fs::write(dir.join("comm"), format!("{name}\n")).unwrap();
    }
    fs::write(h.join("hc/term-pid"), "7000").unwrap();
}

/// An agent with no question to answer is seen running by either view; a
/// wrapper that leads its group does not hide it.
#[test]
fn herdr_moves_and_restores_an_agy_conversation_by_id() {
    for (operation, wrap) in [
        ("switch", false),
        ("restart", false),
        ("restore", false),
        ("switch", true),
        ("restart", true),
        ("restore", true),
    ] {
        let env = Env::new();
        env.add_agy();
        let next = herdr_terminal(&env, "agy\0--model\0gemini-4-neon\0-c\0");
        if wrap {
            wrapped(&env);
        }
        let h = env.home();
        let old = fs::read_to_string(h.join("hc/pid")).unwrap();
        let proc = h.join("proc").join(&old);
        fs::write(proc.join("comm"), "agy\n").unwrap();
        let source = h.join("session settings.json");
        let secret = "source-settings-secret";
        let body = format!(r#"{{"sessionMetadata":"{secret}"}}"#);
        fs::write(&source, &body).unwrap();
        let native_settings = h.join(".gemini/antigravity-cli/settings.json");
        let managed_settings = env
            .account_dir("agy-1")
            .join("config_dir/antigravity-cli/settings.json");
        for (path, name) in [
            (&native_settings, "root-trust"),
            (&managed_settings, "work-trust"),
        ] {
            fs::write(
                path,
                serde_json::json!({"trustedWorkspaces":[h.join(name)]}).to_string(),
            )
            .unwrap();
        }
        env.harness_settings(
            "agy",
            serde_json::json!({"trust_folder":true,"start_mode":"plan","sandbox":"on","sync":{"enabled":false}}),
        );
        let capture = h.join("replay.json");
        let first = env
            .cmd(&[
                "agy",
                "--model",
                "gemini-4-neon",
                "--settings",
                source.to_str().unwrap(),
                "-c",
            ])
            .current_dir(h)
            .env("CSWAP_FAKE_REPLAY_FILE", &capture)
            .output()
            .unwrap();
        assert!(first.status.success(), "{}", text(&first.stderr));
        let first_log = env.log();
        assert!(!first_log.contains(secret));
        let first_args = args_of(&first_log);
        let first_path = std::path::Path::new(
            first_args[first_args.iter().position(|a| *a == "--settings").unwrap() + 1],
        );
        assert!(first_path.starts_with(env.cswap_home().join("cache")));
        assert_eq!(
            fs::metadata(first_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let first_settings: Value = serde_json::from_slice(&fs::read(first_path).unwrap()).unwrap();
        assert_eq!(first_settings["sessionMetadata"], secret);
        assert!(first_settings["trustedWorkspaces"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!(h.join("root-trust"))));

        let mut record: Value =
            serde_json::from_str(&fs::read_to_string(&capture).unwrap()).unwrap();
        record["pid"] = serde_json::json!(old.parse::<u32>().unwrap());
        fs::write(
            proc.join("environ"),
            format!("HC_TERMINAL_ID=t7\0CSWAP_LAUNCH_REPLAY={record}\0"),
        )
        .unwrap();
        fs::write(
            proc.join("cmdline"),
            format!("agy\0{}\0", first_args.join("\0")),
        )
        .unwrap();
        let presence = h.join(".gemini/antigravity-cli/presence");
        fs::create_dir_all(&presence).unwrap();
        let lock = presence.join(format!("{SESSION}.lock"));
        fs::write(&lock, "").unwrap();
        fs::create_dir(proc.join("fd")).unwrap();
        std::os::unix::fs::symlink(&lock, proc.join("fd/3")).unwrap();
        let next_proc = h.join("hc/next-proc");
        fs::write(next_proc.join("comm"), "agy\n").unwrap();
        fs::write(next_proc.join("environ"), "HC_TERMINAL_ID=t7\0").unwrap();
        let mut cmdline = String::from("agy\0");
        if operation == "switch" {
            let cfg = env.account_dir("agy-1").join("config_dir");
            cmdline.push_str(&format!("--gemini_dir={}\0", cfg.display()));
        }
        fs::write(next_proc.join("cmdline"), cmdline).unwrap();

        let target = if operation == "switch" {
            "agy-work"
        } else {
            "root"
        };
        let automatic_trust = operation == "switch";
        env.harness_settings(
            "agy",
            serde_json::json!({"trust_folder":automatic_trust,"start_mode":"auto","sandbox":"off","sync":{"enabled":false}}),
        );
        let saved_json = env.ok(&["herdr", "save", "--json"]);
        for value in [secret, "trustedWorkspaces", first_path.to_str().unwrap()] {
            assert!(!saved_json.contains(value), "{saved_json}");
        }
        let saved: Value = serde_json::from_str(&saved_json).unwrap();
        let options = saved["terminals"][0]["options"].as_array().unwrap();
        assert_eq!(
            options,
            &[
                serde_json::json!("--cswap-replay"),
                serde_json::json!("--mode"),
                serde_json::json!("plan"),
                serde_json::json!("--sandbox=true"),
                serde_json::json!("--model"),
                serde_json::json!("gemini-4-neon"),
                serde_json::json!("--settings"),
                serde_json::json!(source),
            ]
        );
        let command = format!(
            "cswap agy --cswap={target} --cswap-replay --mode plan --sandbox=true --model gemini-4-neon --settings '{}' --conversation {SESSION}",
            source.display()
        );
        if operation == "restore" {
            assert_eq!(saved["terminals"][0]["session"], SESSION);
            assert_eq!(
                saved["terminals"][0]["resume"],
                serde_json::json!(["--conversation", SESSION])
            );
            // The old terminal is an empty shell when the restore starts.
            stop(&old);
            fs::remove_dir_all(proc).unwrap();
            let restored: Value =
                serde_json::from_str(&env.ok(&["herdr", "restore", "--json"])).unwrap();
            assert_eq!(restored["terminals"][0]["started"], true);
        } else {
            let mut args = vec!["herdr", operation, "t7"];
            if operation == "switch" {
                args.push(target);
            }
            args.push("--json");
            let moved: Value = serde_json::from_str(&env.ok(&args)).unwrap();
            assert_eq!(moved["resumed"], true);
            assert_eq!(moved["started"], true);
        }
        let log = fs::read_to_string(h.join("hc/log")).unwrap();
        assert!(log.contains(&command), "{operation}: {log}");
        // The stand-in herdr logs the launch. Run those same recorded options
        // through the wrapper to check the destination account's settings.
        let selector = format!("--cswap={target}");
        let mut replay_args = vec!["agy", &selector];
        replay_args.extend(options.iter().map(|value| value.as_str().unwrap()));
        replay_args.extend(["--conversation", SESSION]);
        let output = env.cmd(&replay_args).current_dir(h).output().unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        let log = env.log();
        assert!(!log.contains(secret));
        let args = args_of(&log);
        assert!(args.windows(2).any(|a| a == ["--mode", "plan"]));
        assert!(args.contains(&"--sandbox=true"));
        let path = Path::new(args[args.iter().position(|a| *a == "--settings").unwrap() + 1]);
        if automatic_trust {
            assert_ne!(path, first_path);
            let settings: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            let trusted = settings["trustedWorkspaces"].as_array().unwrap();
            assert!(trusted.contains(&serde_json::json!(h.join("work-trust"))));
            assert!(!trusted.contains(&serde_json::json!(h.join("root-trust"))));
            assert_eq!(settings["sessionMetadata"], secret);
        } else {
            assert_eq!(path, source);
        }
        assert_eq!(fs::read_to_string(&source).unwrap(), body);
        let _ = Command::new("kill").arg(next.to_string()).status();
    }
}

#[test]
fn an_agent_that_is_its_terminals_own_program_is_switched_without_ending_the_terminal() {
    let env = Env::new();
    let next = herdr_terminal(&env, "claude\0--model\0opus\0--continue\0the task\0");
    let h = env.home();
    // No shell started this agent, and herdr is not keeping the terminal.
    fs::write(h.join("hc/direct"), "").unwrap();

    let done: Value =
        serde_json::from_str(&env.ok(&["herdr", "switch", "t7", "work", "--json"])).unwrap();
    assert_eq!(done["resumed"], true);
    assert_eq!(done["started"], true);
    // Keeping is turned on first, so herdr puts a shell where the agent was.
    // No Ctrl+C: a clean exit would end the terminal. The model comes along.
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        [
            "keep t7",
            &format!("send t7 cswap claude --cswap=work --model opus --resume {SESSION}"),
        ]
    );
    let _ = Command::new("kill").arg(next.to_string()).status();
}

/// The agents list keeps a trace of what it asks of cswap; `cswap herdr
/// trace` prints its end, or one run's lines.
#[test]
fn herdr_trace_prints_the_end_of_the_lists_trace() {
    let env = Env::new();
    assert!(env.ok(&["herdr", "trace"]).contains("No trace yet"));
    let dir = env.home().join(".cswap/logs");
    fs::create_dir_all(&dir).unwrap();
    let lines: Vec<String> = (0..5)
        .map(|i| format!("2026-12-11T18:47:2{i}.000Z cmd.start run=r{} args=x", i % 2))
        .collect();
    fs::write(dir.join("herdr-list.log"), lines.join("\n") + "\n").unwrap();
    assert_eq!(
        env.ok(&["herdr", "trace", "--lines", "2"]),
        format!("{}\n{}\n", lines[3], lines[4])
    );
    assert_eq!(
        env.ok(&["herdr", "trace", "--grep", "run=r1"]),
        format!("{}\n{}\n", lines[1], lines[3])
    );
}

#[test]
fn a_herdr_terminal_moves_to_another_account_and_keeps_its_conversation() {
    let env = Env::new();
    let next = herdr_terminal(&env, "claude\0");
    let h = env.home();
    fs::write(h.join("hc/status"), "working").unwrap();

    let all: Value = serde_json::from_str(&env.ok(&["herdr", "ls", "--json"])).unwrap();
    assert_eq!(all.as_array().unwrap().len(), 1);
    assert_eq!(all[0]["terminal"], "t7");
    assert_eq!(all[0]["name"], "root");
    let info: Value = serde_json::from_str(&env.ok(&["herdr", "info", "t7", "--json"])).unwrap();
    assert_eq!(info["account"], "claude-0");
    assert_eq!(info["session"], SESSION);
    let current: Vec<&Value> = info["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["current"] == true)
        .collect();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0]["name"], "root");

    // Not in the middle of a turn, and not onto the account it is on.
    let err = env.fails(&["herdr", "switch", "t7", "work"]);
    assert!(err.contains("middle of a turn"), "{err}");
    fs::write(h.join("hc/status"), "idle").unwrap();
    let err = env.fails(&["herdr", "switch", "t7", "root"]);
    assert!(err.contains("already runs on root"), "{err}");
    assert!(!h.join("hc/log").exists(), "a refusal touched the terminal");

    let done: Value =
        serde_json::from_str(&env.ok(&["herdr", "switch", "t7", "work", "--json"])).unwrap();
    assert_eq!(done["from"], "root");
    assert_eq!(done["to"], "work");
    assert_eq!(done["resumed"], true);
    assert_eq!(done["started"], true);
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        [
            "keys t7 ctrl+c",
            // The prompt is cleared before the launch is typed.
            "keys t7 ctrl+c",
            &format!("send t7 cswap claude --cswap=work --resume {SESSION}"),
        ]
    );
    let info: Value = serde_json::from_str(&env.ok(&["herdr", "info", "t7", "--json"])).unwrap();
    assert_eq!(info["account"], "claude-1");

    let _ = Command::new("kill").arg(next.to_string()).status();
}

/// Claude Code's account question, as `hc read --json` gives the screen, with
/// the cursor on option `at`; `odd` words the copy otherwise.
fn guard_screen(at: usize, odd: bool) -> String {
    let copy = if odd {
        "Continue here"
    } else {
        "Copy to work@example.com and continue"
    };
    let opts = ["Exit Claude Code", "Change login", copy];
    let mut text = String::from(
        "This session belongs to another account\nStarted as another account, Logged in as work@example.com\n",
    );
    for (i, words) in opts.iter().enumerate() {
        let cursor = if i == at { "❯" } else { " " };
        text.push_str(&format!("{cursor} {}. {words}\n", i + 1));
    }
    text.push_str("enter to confirm · esc to exit");
    serde_json::json!({ "complete": true, "how": "screen", "text": text }).to_string()
}

/// Claude's confirmation of a copy to work@example.com, with the cursor on
/// option `at` (0 Continue, 1 Go Back).
fn guard_confirm(at: usize) -> String {
    let mut text = String::from(
        "▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔\n  Copy this session to work@example.com?\n\n  Continuing this conversation in a new account shares its history, including the files that Claude read, with that account.\n\n",
    );
    for (i, words) in ["Continue", "Go Back"].iter().enumerate() {
        let cursor = if i == at { "❯" } else { " " };
        text.push_str(&format!("  {cursor} {words}\n"));
    }
    text.push_str("\n\n  enter to confirm · esc to cancel");
    serde_json::json!({ "complete": true, "how": "screen", "text": text }).to_string()
}

/// A key needs herdr and the kernel to agree on the program in front. With a
/// wrapper leading Claude's group they never do: Claude's question is left
/// alone, and the launch counts as not seen running.
#[test]
fn a_claude_under_a_wrapper_gets_no_key() {
    let env = Env::new();
    let next = herdr_terminal(&env, "claude\0");
    wrapped(&env);
    let h = env.home();
    for at in 0..3 {
        fs::write(
            h.join(format!("hc/screen-{at}.json")),
            guard_screen(at, false),
        )
        .unwrap();
    }
    fs::write(h.join("hc/guard"), "0").unwrap();
    let moved: Value =
        serde_json::from_str(&env.ok(&["herdr", "switch", "t7", "work", "--json"])).unwrap();
    assert_eq!(moved["started"], false, "{moved}");
    assert_eq!(moved["copied"], false);
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    assert!(log.contains("send t7 cswap claude --cswap=work"), "{log}");
    let pressed: Vec<&str> = log
        .lines()
        .filter(|l| l.starts_with("keys t7") && *l != "keys t7 ctrl+c")
        .collect();
    assert!(pressed.is_empty(), "{log}");
    assert_eq!(fs::read_to_string(h.join("hc/guard")).unwrap().trim(), "0");
    let _ = Command::new("kill").arg(next.to_string()).status();
}

/// Claude Code 2.1.341 asks which account keeps a conversation another
/// account started, and its default is Exit. A switch means "go on here", so
/// cswap moves to the copy and presses Enter there, and only there; then it
/// confirms the copy with Continue (Claude's default there is Go Back). A
/// dialog worded otherwise is left to a person, and the switch says so.
/// Claude's session file has the last word on the copy: when it names the
/// copy, the switch says so and saves it, even if the screen never settled.
#[test]
fn a_switch_answers_claudes_account_question_with_the_copy() {
    for case in ["plain", "odd", "unsettled"] {
        let odd = case == "odd";
        let env = Env::new();
        let next = herdr_terminal(&env, "claude\0");
        let h = env.home();
        fs::write(h.join("hc/status"), "idle").unwrap();
        for at in 0..3 {
            fs::write(
                h.join(format!("hc/screen-{at}.json")),
                guard_screen(at, odd),
            )
            .unwrap();
        }
        // Claude's prompt once it goes on: Claude Code 2.1.345 names the
        // copy in the rule above it. Unsettled, something else shows.
        let prompt = if case == "unsettled" {
            "✻ Copying the conversation…".to_string()
        } else {
            format!("∷ Copied to work@example.com.\n{} Fix the deploy (Branch) ─\n❯ \n{}\n  ⏵⏵ auto mode on", "─".repeat(40), "─".repeat(44))
        };
        let plain =
            serde_json::json!({ "complete": true, "how": "screen", "text": prompt }).to_string();
        fs::write(h.join("hc/screen-clear.json"), &plain).unwrap();
        fs::write(h.join("hc/screen-exited.json"), "{\"text\":\"$ \"}").unwrap();
        for at in 0..2 {
            fs::write(h.join(format!("hc/screen-c{at}.json")), guard_confirm(at)).unwrap();
        }
        fs::write(h.join("hc/guard"), "0").unwrap();
        // The copy is a new conversation, on work: Claude names it in its
        // session file once it goes on. Asking, it names the original.
        let work_dir = env.account_dir("claude-1").join("config_dir");
        fs::create_dir_all(work_dir.join("sessions")).unwrap();
        let runs = if odd { SESSION } else { COPY };
        fs::write(
            work_dir.join(format!("sessions/{next}.json")),
            format!(r#"{{"pid":{next},"sessionId":"{runs}"}}"#),
        )
        .unwrap();
        fs::create_dir_all(h.join(".claude/projects/proj-a")).unwrap();
        fs::write(
            h.join(format!(".claude/projects/proj-a/{COPY}.jsonl")),
            "{}\n",
        )
        .unwrap();
        // A save from before the switch.
        env.ok(&["herdr", "save", "--json"]);
        let saved_at = |h: &Path| -> Value {
            serde_json::from_str::<Value>(
                &fs::read_to_string(h.join(".cswap/herdr-saved.json")).unwrap(),
            )
            .unwrap()
        };
        let before = saved_at(h);
        assert_eq!(before["terminals"][0]["session"], SESSION);

        let done: Value =
            serde_json::from_str(&env.ok(&["herdr", "switch", "t7", "work", "--json"])).unwrap();
        let log = fs::read_to_string(h.join("hc/log")).unwrap();
        let keys: Vec<&str> = log.lines().filter(|l| l.starts_with("keys")).collect();
        assert_eq!(done["resumed"], true);
        let after = saved_at(h);
        if odd {
            // Left to a person: the save is left as it was.
            assert_eq!(done["session"], SESSION);
            assert_eq!(done["copied_from"], Value::Null);
            assert_eq!(after, before);
        } else {
            // The copy is what the agent runs, and what the save resumes
            // next, on the account that owns it. When the save was made
            // stays as it was.
            assert_eq!(done["session"], COPY);
            assert_eq!(done["copied_from"], SESSION);
            let t7 = &after["terminals"][0];
            assert_eq!(t7["session"], COPY);
            assert_eq!(t7["account"], "claude-1");
            assert_eq!(t7["resume"], serde_json::json!(["--resume", COPY]));
            assert_eq!(after["saved_at"], before["saved_at"]);
            assert_eq!(after["terminals"].as_array().unwrap().len(), 1);
        }
        if odd {
            assert_eq!(done["started"], false);
            assert_eq!(done["copied"], false);
            assert_eq!(
                done["note"],
                "Claude asks which account keeps the conversation; answer it in t7"
            );
            // Only the stop's presses: nothing on the dialog.
            assert_eq!(keys, ["keys t7 ctrl+c", "keys t7 ctrl+c"]);
            assert_eq!(fs::read_to_string(h.join("hc/guard")).unwrap().trim(), "0");
        } else {
            assert_eq!(done["started"], true);
            assert_eq!(done["copied"], true);
            if case == "unsettled" {
                assert_eq!(
                    done["note"],
                    "Claude copied the conversation, but shows something more in t7; look at the terminal"
                );
            } else {
                assert_eq!(done["note"], Value::Null);
            }
            assert_eq!(
                keys,
                [
                    "keys t7 ctrl+c",
                    "keys t7 ctrl+c",
                    "keys t7 down down",
                    "keys t7 enter",
                    "keys t7 up",
                    "keys t7 enter"
                ]
            );
            assert_eq!(
                fs::read_to_string(h.join("hc/guard")).unwrap().trim(),
                "clear"
            );
        }
        let _ = Command::new("kill").arg(next.to_string()).status();
    }
}

/// The agent runs, but its files name no conversation yet: the save keeps
/// the one it had, and nothing is written over it.
#[test]
fn a_switch_that_learns_no_conversation_leaves_the_save_alone() {
    let env = Env::new();
    let next = herdr_terminal(&env, "claude\0");
    let h = env.home();
    env.ok(&["herdr", "save", "--json"]);
    let file = env.cswap_home().join("herdr-saved.json");
    let before = fs::read_to_string(&file).unwrap();
    let done: Value =
        serde_json::from_str(&env.ok(&["herdr", "switch", "t7", "work", "--json"])).unwrap();
    assert_eq!(done["started"], true);
    assert_eq!(done["session"], SESSION);
    assert_eq!(fs::read_to_string(&file).unwrap(), before);
    let saved: Value = serde_json::from_str(&before).unwrap();
    assert_eq!(saved["terminals"][0]["session"], SESSION);
    let _ = h;
    let _ = Command::new("kill").arg(next.to_string()).status();
}

/// A restart is a switch onto the account the agent is on: it comes back in
/// the same terminal and conversation, as the program that is on disk now.
#[test]
fn a_herdr_terminal_restarts_its_agent_on_the_same_account() {
    let env = Env::new();
    let next = herdr_terminal(&env, "claude\0--model\0opus\0");
    let h = env.home();
    // What the agent looks like once it runs again: on its root login.
    fs::write(h.join("hc/next-proc/environ"), "HC_TERMINAL_ID=t7\0").unwrap();

    // Not in the middle of a turn.
    fs::write(h.join("hc/status"), "working").unwrap();
    let err = env.fails(&["herdr", "restart", "t7"]);
    assert!(err.contains("middle of a turn"), "{err}");
    assert!(!h.join("hc/log").exists(), "a refusal touched the terminal");
    fs::write(h.join("hc/status"), "idle").unwrap();
    // A switch onto the same account says how to restart instead.
    let err = env.fails(&["herdr", "switch", "t7", "root"]);
    assert!(err.contains("cswap herdr restart t7"), "{err}");

    let done: Value = serde_json::from_str(&env.ok(&["herdr", "restart", "t7", "--json"])).unwrap();
    assert_eq!(done["account"], "root");
    assert_eq!(done["resumed"], true);
    assert_eq!(done["started"], true);
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        [
            "keys t7 ctrl+c",
            "keys t7 ctrl+c",
            &format!("send t7 cswap claude --cswap=root --model opus --resume {SESSION}"),
        ]
    );
    let info: Value = serde_json::from_str(&env.ok(&["herdr", "info", "t7", "--json"])).unwrap();
    assert_eq!(info["account"], "claude-0");
    assert_eq!(info["pid"], next);

    let _ = Command::new("kill").arg(next.to_string()).status();
}

/// Herdr was stopped: the terminal is back as a shell and the agent is gone.
#[test]
fn a_saved_agent_is_started_again_in_its_terminal_after_a_stop() {
    let env = Env::new();
    let next = herdr_terminal(&env, "claude\0--model\0opus\0");
    let h = env.home();
    fs::write(h.join("hc/next-proc/environ"), "HC_TERMINAL_ID=t7\0").unwrap();

    let saved: Value = serde_json::from_str(&env.ok(&["herdr", "save", "--json"])).unwrap();
    let e = &saved["terminals"][0];
    assert_eq!(saved["terminals"].as_array().unwrap().len(), 1);
    assert_eq!(e["terminal"], "t7");
    assert_eq!(e["agent"], "claude");
    assert_eq!(e["account"], "claude-0");
    assert_eq!(e["session"], SESSION);
    assert_eq!(e["options"], serde_json::json!(["--model", "opus"]));
    let locations = fs::read_to_string(env.cswap_home().join("usage/spaces.jsonl")).unwrap();
    let location: Value = serde_json::from_str(&locations).unwrap();
    assert_eq!(location["session_id"], SESSION);
    assert_eq!(location["space"], "Engineering");
    assert_eq!(location["tab"], "CLI");
    // The layout asks every minute; cswap writes only when a save is due.
    let soon: Value =
        serde_json::from_str(&env.ok(&["herdr", "save", "--auto", "--json"])).unwrap();
    assert_eq!(soon["wrote"], "not_due");
    assert_eq!(soon["every_minutes"], 10);
    assert_eq!(soon["agents"], 1);

    // The stop: the agent ends, and herdr's terminals are another set.
    let old = fs::read_to_string(h.join("hc/pid")).unwrap();
    stop(old.trim());
    fs::remove_dir_all(h.join("proc").join(old.trim())).unwrap();
    fs::write(h.join("hc/uptime"), "0").unwrap();

    // The layout's timer goes on saving, and keeps the agent as one that waits.
    let auto: Value =
        serde_json::from_str(&env.ok(&["herdr", "save", "--auto", "--json"])).unwrap();
    assert_eq!(auto["wrote"], "yes");
    assert_eq!(auto["pending"], true);
    assert_eq!(auto["waiting"], 1);
    assert_eq!(auto["terminals"][0]["waiting_since"], saved["saved_at"]);
    assert_eq!(auto["terminals"][0]["session"], SESSION);

    let launch = format!("cswap claude --cswap=root --model opus --resume {SESSION}");
    let line = match e["cwd"].as_str() {
        Some(cwd) => format!("cd {cwd} && {launch}"),
        None => launch,
    };
    let plan: Value =
        serde_json::from_str(&env.ok(&["herdr", "restore", "--dry-run", "--json"])).unwrap();
    assert_eq!(plan["terminals"][0]["did"], "typed");
    assert_eq!(plan["terminals"][0]["line"], line.as_str());
    assert_eq!(plan["terminals"][0]["manual"], line.as_str());
    assert_eq!(plan["terminals"][0]["there"], Value::Null);
    // What the restore dialog groups and sorts by.
    assert_eq!(plan["terminals"][0]["place"], "Engineering / CLI");
    let transcript = h.join(format!(".claude/projects/proj-a/{SESSION}.jsonl"));
    let written = fs::metadata(transcript).unwrap().modified().unwrap();
    let written = written
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert_eq!(plan["terminals"][0]["active_at"], written);
    assert!(!h.join("hc/log").exists(), "a dry run touched the terminal");

    let done: Value = serde_json::from_str(&env.ok(&["herdr", "restore", "--json"])).unwrap();
    assert_eq!(done["ok"], true);
    assert_eq!(done["terminals"][0]["did"], "typed");
    assert_eq!(done["terminals"][0]["started"], true);
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        ["keys t7 ctrl+c", &format!("send t7 {line}")]
    );
    // What runs now is saved, and the list that was used is kept beside it.
    assert!(env.cswap_home().join("herdr-saved.prev.json").exists());
    // A live agent alone cannot confirm which conversation it resumed.
    let early: Value =
        serde_json::from_str(&env.ok(&["herdr", "restore", "--previous", "--dry-run", "--json"]))
            .unwrap();
    assert_eq!(early["terminals"][0]["did"], "skipped");
    assert!(early["terminals"][0]["there"].is_null());
    // Once the replacement process reports the saved session it is a match.
    fs::write(
        h.join(format!(".claude/sessions/{next}.json")),
        serde_json::json!({"pid": next, "sessionId": SESSION}).to_string(),
    )
    .unwrap();
    let again: Value =
        serde_json::from_str(&env.ok(&["herdr", "restore", "--previous", "--json"])).unwrap();
    assert_eq!(again["terminals"][0]["did"], "skipped");
    assert_eq!(again["terminals"][0]["there"], "running");

    let _ = Command::new("kill").arg(next.to_string()).status();
}

/// A save names root, but Claude binds the conversation to work (it was
/// copied there, or started there): a restore resumes it on work, where
/// Claude does not ask. A conversation Claude does not bind stays on root.
#[test]
fn a_restore_resumes_a_conversation_on_the_account_that_owns_it() {
    for (bound, named) in [(true, false), (false, false), (true, true), (false, true)] {
        let env = Env::new();
        let next = herdr_terminal(&env, "claude\0--model\0opus\0");
        let h = env.home();
        if !bound {
            // What the agent looks like once it runs again: on root.
            fs::write(h.join("hc/next-proc/environ"), "HC_TERMINAL_ID=t7\0").unwrap();
        }
        let saved: Value = serde_json::from_str(&env.ok(&["herdr", "save", "--json"])).unwrap();
        assert_eq!(saved["terminals"][0]["account"], "claude-0");
        let uuid = "81e436b5-0000-4000-8000-000000000002";
        let settings = env.account_dir("claude-1").join("settings.json");
        let mut meta: Value =
            serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
        meta["identity"]["account_id"] = serde_json::json!(uuid);
        fs::write(&settings, meta.to_string()).unwrap();
        let via = if bound { r#","via":"login""# } else { "" };
        fs::write(
            h.join(format!(".claude/projects/proj-a/{SESSION}.jsonl")),
            format!(
                "{{\"type\":\"session-owner\",\"accountUuid\":\"{uuid}\",\"organizationUuid\":\"o\"{via},\"sessionId\":\"{SESSION}\"}}\n"
            ),
        )
        .unwrap();
        // The stop.
        let old = fs::read_to_string(h.join("hc/pid")).unwrap();
        stop(old.trim());
        fs::remove_dir_all(h.join("proc").join(old.trim())).unwrap();
        fs::write(h.join("hc/uptime"), "0").unwrap();
        let file = env.cswap_home().join("herdr-saved.json");
        let prev = env.cswap_home().join("herdr-saved.prev.json");
        let read =
            |p: &Path| -> Value { serde_json::from_str(&fs::read_to_string(p).unwrap()).unwrap() };
        if named {
            // Another agent in the save, whose terminal is gone too.
            let mut save = read(&file);
            let mut other = save["terminals"][0].clone();
            other["terminal"] = "t8".into();
            other["session"] = "0bd1e7c5-0000-4000-8000-000000000008".into();
            save["terminals"].as_array_mut().unwrap().push(other);
            fs::write(&file, save.to_string()).unwrap();
        }
        let before = read(&file);
        let prev_before = fs::read_to_string(&prev).ok();

        let plan: Value =
            serde_json::from_str(&env.ok(&["herdr", "restore", "--dry-run", "--json"])).unwrap();
        let row = &plan["terminals"][0];
        let (account, selector) = if bound {
            ("work", "work")
        } else {
            ("root", "root")
        };
        assert_eq!(row["account"], account);
        let line = row["line"].as_str().unwrap();
        assert!(
            line.ends_with(&format!(
                "cswap claude --cswap={selector} --model opus --resume {SESSION}"
            )),
            "{line}"
        );
        assert_eq!(row["manual"], line);

        let args: &[&str] = if named {
            &["herdr", "restore", "t7", "--json"]
        } else {
            &["herdr", "restore", "--json"]
        };
        let done: Value = serde_json::from_str(&env.ok(args)).unwrap();
        assert_eq!(done["terminals"][0]["account"], account);
        let log = fs::read_to_string(h.join("hc/log")).unwrap();
        assert!(
            log.contains(&format!("--cswap={selector} --model opus")),
            "{log}"
        );
        let after = read(&file);
        if named {
            // No save follows a named restore: only t7's own entry changes,
            // to where and how it runs now. The other entry, when the save
            // was made, and the save before stay as they were.
            let key = if bound { "claude-1" } else { "claude-0" };
            assert_eq!(after["terminals"][0]["account"], key);
            assert_eq!(after["terminals"][0]["session"], SESSION);
            assert_eq!(after["terminals"][1], before["terminals"][1]);
            assert_eq!(after["saved_at"], before["saved_at"]);
            assert_eq!(fs::read_to_string(&prev).ok(), prev_before);
        } else {
            // A restore's save keeps the list it restored from as the save
            // before, as it was.
            assert_eq!(read(&prev)["terminals"], before["terminals"]);
        }
        let _ = Command::new("kill").arg(next.to_string()).status();
    }
}

/// A worker that herdr did not keep is gone after a stop.
#[test]
fn a_saved_agent_whose_terminal_is_gone_gets_a_new_one() {
    let env = Env::new();
    let next = herdr_terminal(&env, "claude\0");
    let h = env.home();
    let entry = |terminal: &str, name: &str, conversation: &str| {
        serde_json::json!({
            "terminal": terminal, "name": name, "agent": "claude",
            "account": "claude-0", "account_name": "root",
            "conversation": conversation, "session": SESSION,
            "resume": ["--resume", SESSION], "options": [],
            "cwd": h, "parent": "t1", "keep": false, "outlive": true, "notify": false,
        })
    };
    let saved = serde_json::json!({
        "saved_at": 0,
        "terminals": [entry("t7", "build", "open"), entry("t8", "lost", "unknown")],
    });
    fs::create_dir_all(env.cswap_home()).unwrap();
    fs::write(env.cswap_home().join("herdr-saved.json"), saved.to_string()).unwrap();
    fs::write(h.join("hc/gone"), "").unwrap();

    let err = env.fails(&["herdr", "restore", "t99"]);
    assert!(err.contains("t99 is not in the save"), "{err}");

    let done: Value =
        serde_json::from_str(&env.ok(&["herdr", "restore", "build", "lost", "--json"])).unwrap();
    assert_eq!(done["terminals"][0]["did"], "run");
    assert_eq!(done["terminals"][0]["now"], "t9");
    // Never guessed: a conversation that was not known is not resumed.
    assert_eq!(done["terminals"][1]["did"], "skipped");
    // Its parent is gone too, so it gets none, not the caller as one.
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        [
            &format!(
                "run --bg --json --name build --cwd {} --no-parent --no-notify cswap claude --cswap=root --resume {SESSION}",
                h.display()
            ),
            "label t7 cswap.now=t9",
        ]
    );

    // `hc/gone` hid the first program from cswap; it still ran.
    stop(fs::read_to_string(h.join("hc/pid")).unwrap().trim());
    let _ = Command::new("kill").arg(next.to_string()).status();
}

/// An agent whose terminal ended after the last save, with its sub-agent:
/// returns the home after writing that save, the agent's process gone.
fn closed_agents(env: &Env) -> PathBuf {
    let next = herdr_terminal(env, "claude\0");
    let h = env.home();
    let old = fs::read_to_string(h.join("hc/pid")).unwrap();
    let _ = Command::new("kill").arg(old.trim()).status();
    let _ = Command::new("kill").arg(next.to_string()).status();
    fs::remove_dir_all(h.join("proc").join(old.trim())).unwrap();
    fs::write(h.join("hc/gone"), "").unwrap();
    fs::create_dir(h.join("hc/launched")).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let entry = |terminal: &str, name: &str, session: &str, parent: Option<&str>| {
        serde_json::json!({
            "terminal": terminal, "name": name, "agent": "claude",
            "account": "claude-0", "account_name": "root",
            "conversation": "open", "session": session,
            "resume": ["--resume", session], "options": [],
            "cwd": h, "parent": parent, "keep": true, "outlive": false, "notify": true,
            "space": "sp1", "place": "open-src / fastgate",
        })
    };
    let saved = serde_json::json!({
        "saved_at": now,
        "terminals": [
            entry("t7", "fastgate", SESSION, None),
            entry("t8", "scout", "0b0c3d2e-1111-4222-8333-944455556666", Some("t7")),
        ],
    });
    fs::create_dir_all(env.cswap_home()).unwrap();
    fs::write(env.cswap_home().join("herdr-saved.json"), saved.to_string()).unwrap();
    h.to_path_buf()
}

#[test]
fn restore_keeps_missing_folders_across_autosaves_and_preserves_a_better_backup() {
    let env = Env::new();
    let h = closed_agents(&env);
    let file = env.cswap_home().join("herdr-saved.json");
    let prev = env.cswap_home().join("herdr-saved.prev.json");
    let mut save: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let mut better = save.clone();
    add_closed_grandchild(&mut better);
    fs::write(&prev, better.to_string()).unwrap();
    let missing = h.join("unmounted");
    save["terminals"][1]["cwd"] = serde_json::json!(missing);
    save["terminals"][1]["pinned"] = true.into();
    fs::write(&file, save.to_string()).unwrap();
    let done: Value =
        serde_json::from_str(&env.ok(&["herdr", "restore", "--asleep", "--json"])).unwrap();
    assert_eq!(done["terminals"][0]["now"], "t9");
    assert_eq!(done["terminals"][1]["did"], "skipped");
    let auto: Value =
        serde_json::from_str(&env.ok(&["herdr", "save", "--changed", "--json"])).unwrap();
    assert_eq!(auto["wrote"], "yes");
    let entries = auto["terminals"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    let child = entries.iter().find(|t| t["terminal"] == "t8").unwrap();
    assert_eq!(child["parent"], "t9");
    assert!(child["restore_error"]
        .as_str()
        .unwrap()
        .contains("folder is gone"));
    assert_eq!(child["session"], save["terminals"][1]["session"]);
    fs::create_dir(missing).unwrap();
    let plan: Value =
        serde_json::from_str(&env.ok(&["herdr", "restore", "--dry-run", "--json"])).unwrap();
    assert_eq!(plan["terminals"][0]["there"], "asleep");
    assert_eq!(plan["terminals"][1]["did"], "run");
    assert!(plan["terminals"][1]["why"]
        .as_str()
        .unwrap()
        .contains("folder is gone"));
    assert_eq!(
        plan["terminals"][1]["restore_error"],
        child["restore_error"]
    );
    let retry: Value =
        serde_json::from_str(&env.ok(&["herdr", "restore", "--asleep", "--json"])).unwrap();
    let pinned = &retry["terminals"][1];
    assert_eq!(pinned["pinned"], true);
    assert_eq!(pinned["asleep"], false);
    assert_eq!(pinned["did"], "run");
    assert_eq!(fs::read_to_string(prev).unwrap(), better.to_string());
    let after: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    let restored = after["terminals"].as_array().unwrap();
    assert!(restored.iter().all(|e| e["restore_error"].is_null()));
    assert!(restored
        .iter()
        .any(|e| e["terminal"] == pinned["now"] && e["pinned"] == true && e["asleep"] == false));
    assert_eq!(launches(&h), 2);
}

/// After a stop the saves go on: what runs is saved, and each agent that is
/// not back waits beside it until it is, or until it is dismissed.
#[test]
fn saves_go_on_after_a_stop_while_agents_wait() {
    let env = Env::new();
    closed_agents(&env);
    let h = env.home();
    let file = env.cswap_home().join("herdr-saved.json");
    let json = |args: &[&str]| -> Value { serde_json::from_str(&env.ok(args)).unwrap() };
    let mut save: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    save["saved_at"] = 0.into();
    fs::write(&file, save.to_string()).unwrap();

    // Saving is off: nothing is written, and the answer still says who waits.
    set_setting(&env, "herdr_save_minutes", 0.into());
    let off = json(&["herdr", "save", "--auto", "--json"]);
    assert_eq!((&off["wrote"], &off["waiting"]), (&"off".into(), &2.into()));
    assert_eq!(fs::read_to_string(&file).unwrap(), save.to_string());
    set_setting(&env, "herdr_save_minutes", 10.into());

    let first = json(&["herdr", "save", "--auto", "--json"]);
    assert_eq!(first["wrote"], "yes");
    assert_eq!(first["waiting"], 2);
    assert_ne!(first["saved_at"], 0);
    // The list as the stop left it is the save before.
    let prev = env.cswap_home().join("herdr-saved.prev.json");
    let prev: Value = serde_json::from_slice(&fs::read(prev).unwrap()).unwrap();
    assert_eq!(prev["saved_at"], 0);
    let closed = json(&["herdr", "closed", "--json"]);
    assert_eq!(closed["closed"], serde_json::json!([]));
    let next = json(&["herdr", "save", "--auto", "--json"]);
    assert_eq!(next["wrote"], "not_due");
    assert_eq!(next["waiting"], 2);

    // One comes back, in a new terminal: it is saved as it runs.
    let done = json(&["herdr", "restore", "t7", "--asleep", "--json"]);
    assert_eq!(done["terminals"][0]["now"], "t9");
    let saved = json(&["herdr", "save", "--changed", "--json"]);
    assert_eq!(saved["wrote"], "yes");
    assert_eq!(
        (&saved["agents"], &saved["waiting"]),
        (&2.into(), &1.into())
    );
    let rows = saved["terminals"].as_array().unwrap();
    let of = |t: &str| rows.iter().find(|e| e["terminal"] == t).unwrap();
    assert!(of("t9")["waiting_since"].is_null());
    assert_eq!(of("t8")["waiting_since"], 0);
    assert_eq!(of("t8")["parent"], "t9");
    // Also with a save by hand.
    assert_eq!(json(&["herdr", "save", "--json"])["waiting"], 1);

    // A scan that fails keeps the last good save.
    let before = fs::read(&file).unwrap();
    fs::write(h.join("hc/error-t9"), "").unwrap();
    env.fails(&["herdr", "save", "--changed", "--json"]);
    assert_eq!(fs::read(&file).unwrap(), before);
    fs::remove_file(h.join("hc/error-t9")).unwrap();

    let plan = json(&["herdr", "restore", "--dry-run", "--json"]);
    for row in plan["terminals"].as_array().unwrap() {
        assert_eq!(row["waiting"], row["terminal"] == "t8", "{row}");
    }
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    env.fails(&["herdr", "restore", "--dismiss"]);
    let err = env.fails(&["herdr", "restore", "t8", "t9", "--dismiss"]);
    assert!(err.contains("t9 does not wait for a restore"), "{err}");
    assert_eq!(fs::read(&file).unwrap(), before, "none or all");
    let gone = json(&["herdr", "restore", "t8", "--dismiss", "--json"]);
    assert_eq!(gone["dismissed"], serde_json::json!(["t8"]));
    let saved = json(&["herdr", "save", "--changed", "--json"]);
    assert_eq!(saved["pending"], false);
    assert_eq!(
        (&saved["agents"], &saved["waiting"]),
        (&1.into(), &0.into())
    );
    assert_eq!(fs::read_to_string(h.join("hc/log")).unwrap(), log);
}

/// A new terminal has a new address: the old one says which, and an awake
/// agent hears where those it started are now.
#[test]
fn a_restore_says_where_its_agents_are_now() {
    let env = Env::new();
    let h = closed_agents(&env);
    let parent = json!({"address": "t7", "state": "live", "status": {"state": "idle"},
        "argv": ["claude"], "foreground": {"pid": 1, "name": "claude", "argv": ["claude"]}});
    let log = || fs::read_to_string(h.join("hc/log")).unwrap_or_default();
    fs::write(h.join("hc/launched/t7"), parent.to_string()).unwrap();
    env.ok(&["herdr", "restore", "t8", "--dry-run"]);
    assert_eq!(log(), "", "a plan tells nobody");
    env.ok(&["herdr", "restore", "t8", "--asleep"]);
    // The note is typed on its own time.
    for _ in 0..200 {
        if log().contains("send t7") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let said = log();
    assert!(said.contains("label t8 cswap.now=t10"), "{said}");
    assert!(said.contains("scout: t8 is now t10, asleep"), "{said}");
    assert_eq!(said.matches("send t7").count(), 1, "{said}");

    // A parent that sleeps too is left asleep: a note would wake it.
    let env = Env::new();
    let h = closed_agents(&env);
    env.ok(&["herdr", "restore", "--asleep"]);
    std::thread::sleep(std::time::Duration::from_millis(300));
    let said = fs::read_to_string(h.join("hc/log")).unwrap();
    assert!(said.contains("label t7 cswap.now=t9"), "{said}");
    assert!(said.contains("label t8 cswap.now=t10"), "{said}");
    assert!(!said.contains("send "), "{said}");
}

/// How many terminals herdr's stand-in was asked to start.
fn launches(h: &Path) -> usize {
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    log.lines().filter(|l| l.starts_with("run ")).count()
}

/// A project that was moved while its agents slept: herdr starts the kept
/// terminal again in the new place, which says where the others in it go.
#[test]
fn restore_follows_a_moved_project_and_a_removed_worktree() {
    let env = Env::new();
    let h = closed_agents(&env);
    let file = env.cswap_home().join("herdr-saved.json");
    let (old, new) = (h.join("labs/app"), h.join("cal/app"));
    fs::create_dir_all(h.join("labs")).unwrap();
    fs::create_dir_all(new.join(".worktrees/one")).unwrap();
    fs::create_dir(new.join(".git")).unwrap();
    let mut save: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    save["terminals"][0]["cwd"] = json!(old);
    save["terminals"][1]["cwd"] = json!(old.join(".worktrees/one"));
    fs::write(&file, save.to_string()).unwrap();
    let plan = || -> Value {
        serde_json::from_str(&env.ok(&["herdr", "restore", "--dry-run", "--json"])).unwrap()
    };
    // Nothing says where it went: left alone, as before.
    for row in plan()["terminals"].as_array().unwrap() {
        assert_eq!(row["did"], "skipped", "{row}");
        assert!(row["why"].as_str().unwrap().contains("folder is gone"));
    }
    let shell = json!({"address": "t7", "state": "live", "keep": true, "argv": ["/bin/zsh"],
        "cwd": new, "foreground": {"pid": 1, "name": "zsh", "argv": ["/bin/zsh"], "cwd": new}});
    fs::write(h.join("hc/launched/t7"), shell.to_string()).unwrap();
    let rows = plan()["terminals"].clone();
    assert_eq!(rows[0]["did"], "typed", "{rows}");
    assert_eq!(rows[0]["cwd"], json!(new));
    assert!(rows[0]["note"].as_str().unwrap().contains("was moved"));
    assert_eq!(rows[1]["did"], "run");
    assert_eq!(rows[1]["cwd"], json!(new.join(".worktrees/one")));
    assert!(rows[1]["note"].as_str().unwrap().contains("was moved"));
    assert!(
        !env.cswap_home().join("herdr-moved.json").exists(),
        "a plan writes nothing"
    );

    // Its worktree did not survive: it goes on in the project itself.
    fs::remove_dir(new.join(".worktrees/one")).unwrap();
    let done: Value =
        serde_json::from_str(&env.ok(&["herdr", "restore", "t8", "--asleep", "--json"])).unwrap();
    let row = &done["terminals"][0];
    assert_eq!(row["did"], "run", "{row}");
    assert!(
        row["note"].as_str().unwrap().contains("was removed"),
        "{row}"
    );
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    assert!(log.contains(&format!("--cwd {} ", new.display())), "{log}");
    // The move is kept, for an agent with no terminal to ask.
    let kept: Value =
        serde_json::from_slice(&fs::read(env.cswap_home().join("herdr-moved.json")).unwrap())
            .unwrap();
    assert_eq!(kept, json!([{"from": old, "to": new}]));
}

/// A sleeper whose folder was removed is there, and a wake would fail: the
/// plan says both, so the Restore dialog does not tell a person to click it.
#[test]
fn restore_says_when_a_sleeper_cannot_wake() {
    let env = Env::new();
    let h = closed_agents(&env);
    let file = env.cswap_home().join("herdr-saved.json");
    let work = h.join("worktree");
    fs::create_dir(&work).unwrap();
    let mut save: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    save["terminals"][0]["cwd"] = serde_json::json!(work);
    fs::write(&file, save.to_string()).unwrap();
    let done: Value =
        serde_json::from_str(&env.ok(&["herdr", "restore", "--asleep", "--json"])).unwrap();
    assert!(done["terminals"][0]["can_wake"].is_null(), "{done}");
    let plan = || -> Vec<Value> {
        let v: Value =
            serde_json::from_str(&env.ok(&["herdr", "restore", "--dry-run", "--json"])).unwrap();
        v["terminals"].as_array().unwrap().clone()
    };
    assert!(plan()
        .iter()
        .all(|row| row["there"] == "asleep" && row["can_wake"] == true));
    fs::remove_dir(&work).unwrap();
    let rows = plan();
    let row = rows.iter().find(|row| row["session"] == SESSION).unwrap();
    assert_eq!(row["there"], "asleep", "{row}");
    assert_eq!(row["can_wake"], false, "{row}");
    let why = row["why"].as_str().unwrap();
    assert!(
        why.contains("cannot wake because its folder is gone"),
        "{why}"
    );
    assert!(rows
        .iter()
        .any(|row| row["session"] != SESSION && row["can_wake"] == true));
}

#[test]
fn restore_does_not_duplicate_a_moved_sleeper_or_replace_a_different_one() {
    let env = Env::new();
    let h = closed_agents(&env);
    let file = env.cswap_home().join("herdr-saved.json");
    let mut save: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let mut duplicate = save["terminals"][0].clone();
    duplicate["terminal"] = "t4".into();
    duplicate["name"] = "again".into();
    save["terminals"].as_array_mut().unwrap().push(duplicate);
    fs::write(&file, save.to_string()).unwrap();
    env.ok(&["herdr", "restore", "--asleep", "--json"]);
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    assert_eq!(launches(&h), 2);
    let old: Value =
        serde_json::from_str(&env.ok(&["herdr", "restore", "--previous", "--asleep", "--json"]))
            .unwrap();
    assert!(old["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["there"] == "asleep"));
    // Asleep there, and whether a click would wake it: not without its folder.
    assert!(old["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["can_wake"] == true));
    let mut other = save["terminals"][0].clone();
    other["terminal"] = "t9".into();
    other["session"] = COPY.into();
    other["resume"][1] = COPY.into();
    save["terminals"] = serde_json::json!([other]);
    save["saved_at"] = 0.into();
    fs::write(&file, save.to_string()).unwrap();
    let auto: Value =
        serde_json::from_str(&env.ok(&["herdr", "save", "--changed", "--json"])).unwrap();
    assert_eq!(auto["pending"], true);
    let done: Value =
        serde_json::from_str(&env.ok(&["herdr", "restore", "--asleep", "--json"])).unwrap();
    let rows = done["terminals"].as_array().unwrap();
    let row = rows.iter().find(|row| row["session"] == COPY).unwrap();
    assert!(row["there"].is_null());
    assert!(row["why"]
        .as_str()
        .unwrap()
        .contains("different conversation"));
    assert_eq!(fs::read_to_string(h.join("hc/log")).unwrap(), log);
    let check = || {
        let kept: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        let rows = kept["terminals"].as_array().unwrap();
        assert!(rows
            .iter()
            .any(|e| e["terminal"] == "t9" && e["session"] == SESSION));
        let displaced = rows.iter().find(|e| e["session"] == COPY).unwrap();
        assert_eq!(displaced["restore_error"], row["why"]);
        assert_eq!(displaced["displaced_from"], "t9");
        assert_ne!(displaced["terminal"], "t9");
    };
    check();
    let auto: Value =
        serde_json::from_str(&env.ok(&["herdr", "save", "--changed", "--json"])).unwrap();
    // It still waits, but a layout that only knows `pending` must not go on
    // restoring over it.
    assert_eq!(
        (&auto["waiting"], &auto["pending"]),
        (&1.into(), &false.into())
    );
    check();
    let plan: Value =
        serde_json::from_str(&env.ok(&["herdr", "restore", "--dry-run", "--json"])).unwrap();
    assert!(plan["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["session"] == COPY && row["did"] == "skipped" && row["there"].is_null()));
}

#[test]
fn restore_keeps_an_occupied_parent_and_does_not_attach_children_to_the_occupant() {
    let env = Env::new();
    let next = herdr_terminal(&env, "claude\0");
    let h = env.home();
    let file = env.cswap_home().join("herdr-saved.json");
    env.ok(&["herdr", "save", "--json"]);
    let mut save: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let parent = &mut save["terminals"][0];
    parent["session"] = COPY.into();
    parent["resume"][1] = COPY.into();
    let mut child = parent.clone();
    child["terminal"] = "t8".into();
    child["parent"] = "t7".into();
    child["session"] = "0b0c3d2e-1111-4222-8333-944455556666".into();
    child["resume"][1] = child["session"].clone();
    save["terminals"].as_array_mut().unwrap().push(child);
    fs::write(&file, save.to_string()).unwrap();
    for _ in 0..2 {
        let done: Value = serde_json::from_str(&env.ok(&["herdr", "restore", "--json"])).unwrap();
        let rows = done["terminals"].as_array().unwrap();
        let child = rows.iter().find(|row| row["terminal"] == "t8").unwrap();
        assert_eq!(child["did"], "skipped");
        assert_eq!(
            child["why"],
            "its parent's terminal holds another conversation"
        );
        assert!(!h.join("hc/log").exists());
        let auto: Value =
            serde_json::from_str(&env.ok(&["herdr", "save", "--changed", "--json"])).unwrap();
        let kept = auto["terminals"].as_array().unwrap();
        assert!(kept
            .iter()
            .any(|e| e["terminal"] == "t7" && e["session"] == SESSION));
        let parent = kept.iter().find(|e| e["session"] == COPY).unwrap();
        assert_ne!(parent["terminal"], "t7");
        assert!(kept
            .iter()
            .any(|e| e["terminal"] == "t8" && e["parent"] == parent["terminal"]));
    }
    let old = fs::read_to_string(h.join("hc/pid")).unwrap();
    stop(&old);
    stop(&next.to_string());
}

#[test]
fn reopen_during_a_pending_restart_preserves_the_reopened_and_displaced_conversations() {
    let env = Env::new();
    let h = closed_agents(&env);
    let file = env.cswap_home().join("herdr-saved.json");
    let mut save: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let mut closed = save["terminals"][0].clone();
    closed["last_seen"] = (save["saved_at"].as_i64().unwrap() - 172800).into();
    fs::write(
        env.cswap_home().join("herdr-closed.json"),
        serde_json::json!({"closed": [closed]}).to_string(),
    )
    .unwrap();
    save["saved_at"] = 0.into();
    let old = &mut save["terminals"][0];
    old["terminal"] = "t9".into();
    old["name"] = "previous".into();
    old["session"] = COPY.into();
    old["resume"][1] = COPY.into();
    save["terminals"][1]["parent"] = "t9".into();
    fs::write(&file, save.to_string()).unwrap();
    let reopened: Value =
        serde_json::from_str(&env.ok(&["herdr", "reopen", "fastgate", "--json"])).unwrap();
    assert_eq!(reopened["address"], "t9");
    let auto: Value =
        serde_json::from_str(&env.ok(&["herdr", "save", "--changed", "--json"])).unwrap();
    assert_eq!(auto["pending"], true);
    let after: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert_ne!(after["saved_at"], 0);
    let rows = after["terminals"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(auto["waiting"], 2);
    assert!(rows
        .iter()
        .all(|e| (e["session"] == SESSION) == e["waiting_since"].is_null()));
    assert!(rows
        .iter()
        .any(|e| e["terminal"] == "t9" && e["session"] == SESSION));
    let displaced = rows.iter().find(|e| e["session"] == COPY).unwrap();
    assert_eq!(displaced["displaced_from"], "t9");
    assert!(rows
        .iter()
        .any(|e| e["terminal"] == "t8" && e["parent"] == displaced["terminal"]));
    assert_eq!(launches(&h), 1);
}

#[test]
fn restore_does_not_retry_an_unconfirmed_live_launch_even_without_a_name() {
    let env = Env::new();
    let h = closed_agents(&env);
    let file = env.cswap_home().join("herdr-saved.json");
    let mut save: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    save["terminals"].as_array_mut().unwrap().truncate(1);
    save["terminals"][0]["name"] = Value::Null;
    save["terminals"][0]["pinned"] = true.into();
    fs::write(&file, save.to_string()).unwrap();
    fs::write(
        env.cswap_home().join("herdr-saved.prev.json"),
        save.to_string(),
    )
    .unwrap();
    fs::write(h.join("hc/error-once-t9"), "").unwrap();
    let out = env.run(&["herdr", "restore", "--asleep", "--json"]);
    assert!(!out.status.success());
    let done: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(done["terminals"][0]["did"], "failed");
    env.ok(&["herdr", "save", "--changed", "--json"]);
    for flag in ["t7", "--previous"] {
        let retry: Value =
            serde_json::from_str(&env.ok(&["herdr", "restore", "--asleep", "--json", flag]))
                .unwrap();
        assert_eq!(retry["terminals"][0]["did"], "skipped");
        assert!(retry["terminals"][0]["why"]
            .as_str()
            .unwrap()
            .contains("t9"));
    }
    assert_eq!(launches(&h), 1);
    fs::write(
        h.join("hc/launched/t9"),
        r#"{"address":"t9","state":"finished"}"#,
    )
    .unwrap();
    let retry: Value =
        serde_json::from_str(&env.ok(&["herdr", "restore", "--asleep", "--json", "t7"])).unwrap();
    assert_eq!(retry["terminals"][0]["now"], "t10");
    // The process now exists, but the new session file is not readable yet.
    let auto: Value =
        serde_json::from_str(&env.ok(&["herdr", "save", "--changed", "--json"])).unwrap();
    let resumed = &auto["terminals"][0];
    assert_eq!(resumed["terminal"], "t10");
    assert_eq!(resumed["session"], SESSION);
    assert_eq!(resumed["resume"][1], SESSION);
    let previous: Value =
        serde_json::from_str(&env.ok(&["herdr", "restore", "--previous", "--json"])).unwrap();
    assert_eq!(previous["terminals"][0]["did"], "skipped");
    assert_eq!(launches(&h), 2);
    let pending: Value =
        serde_json::from_slice(&fs::read(env.cswap_home().join("herdr-starting.json")).unwrap())
            .unwrap();
    assert_eq!(pending, serde_json::json!({}));
}

#[test]
fn restore_keeps_failures_when_hc_disconnects_or_a_sleeper_exits_immediately() {
    let env = Env::new();
    let h = closed_agents(&env);
    fs::write(h.join("hc/error-t7"), "").unwrap();
    fs::write(h.join("hc/exit-t9"), "").unwrap();
    let out = env.run(&["herdr", "restore", "--asleep", "--json"]);
    assert!(!out.status.success());
    let done: Value = serde_json::from_slice(&out.stdout).unwrap();
    let rows = done["terminals"].as_array().unwrap();
    assert_eq!(rows[0]["did"], "failed");
    assert!(rows[0]["why"].as_str().unwrap().contains("reconnecting"));
    assert_eq!(rows[1]["did"], "failed");
    let file = env.cswap_home().join("herdr-saved.json");
    let kept: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert_eq!(kept["terminals"].as_array().unwrap().len(), 2);
    for row in rows {
        assert!(kept["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["session"] == row["session"] && e["restore_error"] == row["why"]));
    }
    assert!(!h.join("hc/log").exists());
    fs::remove_file(h.join("hc/error-t7")).unwrap();
    let out = env.run(&["herdr", "restore", "t7", "--asleep", "--json"]);
    assert!(!out.status.success());
    let done: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(done["terminals"][0]["did"], "failed");
    assert!(done["terminals"][0]["why"]
        .as_str()
        .unwrap()
        .contains("did not stay running"));
    let kept: Value =
        serde_json::from_slice(&fs::read(env.cswap_home().join("herdr-saved.json")).unwrap())
            .unwrap();
    assert_eq!(kept["terminals"][0]["terminal"], "t7");
    assert_eq!(
        kept["terminals"][0]["restore_error"],
        done["terminals"][0]["why"]
    );
}

#[test]
fn restore_uses_one_row_per_terminal_and_never_guesses_a_fresh_session() {
    let env = Env::new();
    let next = herdr_terminal(&env, "claude\0");
    let h = env.home();
    let old = fs::read_to_string(h.join("hc/pid")).unwrap();
    let helper = h.join("proc/999999");
    fs::create_dir(&helper).unwrap();
    fs::write(helper.join("comm"), "claude").unwrap();
    fs::write(helper.join("cmdline"), "claude\0").unwrap();
    fs::write(helper.join("environ"), "HC_TERMINAL_ID=t7\0").unwrap();
    let save: Value = serde_json::from_str(&env.ok(&["herdr", "save", "--json"])).unwrap();
    assert_eq!(save["agents"], 1);
    assert_eq!(save["terminals"][0]["session"], SESSION);
    fs::remove_file(h.join(format!(".claude/projects/proj-a/{SESSION}.jsonl"))).unwrap();
    let save: Value = serde_json::from_str(&env.ok(&["herdr", "save", "--json"])).unwrap();
    assert_eq!(save["agents"], 1);
    assert_eq!(save["terminals"][0]["conversation"], "unknown");
    stop(&old);
    let _ = Command::new("kill").arg(next.to_string()).status();
}

#[test]
fn a_closed_agent_is_listed_and_reopens_with_its_sub_agent_asleep() {
    let env = Env::new();
    let h = closed_agents(&env);

    let list: Value = serde_json::from_str(&env.ok(&["herdr", "closed", "--json"])).unwrap();
    let terms: Vec<&str> = list["closed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["terminal"].as_str().unwrap())
        .collect();
    assert_eq!(terms, ["t7", "t8"]);
    assert_eq!(list["closed"][0]["place"], "open-src / fastgate");
    assert_eq!(list["closed"][1]["parent"], "t7");
    assert_eq!(list["closed"][1]["parent_key"], format!("claude:{SESSION}"));

    // Picking the sub-agent brings its parent back first, awake.
    let done: Value =
        serde_json::from_str(&env.ok(&["herdr", "reopen", "scout", "--json"])).unwrap();
    assert_eq!(done["ok"], true);
    assert_eq!(done["terminal"], "t7");
    assert_eq!(done["address"], "t9");
    assert_eq!(done["terminals"][1]["asleep"], true);
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    let runs: Vec<&str> = log.lines().filter(|l| l.starts_with("run ")).collect();
    assert_eq!(runs.len(), 2, "{log}");
    assert!(
        runs[0].contains("--name fastgate")
            && runs[0].contains(&format!("cswap claude --cswap=root --resume {SESSION}")),
        "{log}"
    );
    assert!(
        runs[1].contains("--name scout")
            && runs[1].contains("--parent t9")
            && runs[1].contains("cswap herdr sleeper "),
        "{log}"
    );

    assert!(env
        .fails(&["herdr", "reopen", "t99"])
        .contains("not a closed agent"));
}

#[test]
fn a_forgotten_agent_leaves_the_closed_list_with_its_sub_agents() {
    let env = Env::new();
    closed_agents(&env);
    let gone: Value =
        serde_json::from_str(&env.ok(&["herdr", "closed", "--forget", "fastgate", "--json"]))
            .unwrap();
    assert_eq!(gone["forgotten"].as_array().unwrap().len(), 2);
    let list: Value = serde_json::from_str(&env.ok(&["herdr", "closed", "--json"])).unwrap();
    assert_eq!(list["closed"], serde_json::json!([]));
}

fn wait_for_fake_hc(path: &Path) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !path.exists() {
        assert!(std::time::Instant::now() < deadline, "waiting for {path:?}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn assert_herdr_state_locked(env: &Env) {
    let lock = fs::OpenOptions::new()
        .write(true)
        .open(env.cswap_home().join("herdr-state-lock/.lock"))
        .unwrap();
    assert!(matches!(
        lock.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
}

#[test]
fn herdr_closed_concurrent_reopens_launch_the_family_once() {
    let env = Env::new();
    let h = closed_agents(&env);
    let pause = h.join("hc/pause-run");
    fs::write(&pause, "").unwrap();
    let key = format!("claude:{SESSION}");
    let cmd = |selector: &str| {
        env.cmd(&["herdr", "reopen", selector, "--json"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    let first = cmd(&key);
    wait_for_fake_hc(&h.join("hc/log"));
    assert_herdr_state_locked(&env);
    let second = cmd("scout");
    fs::remove_file(pause).unwrap();
    let done = first.wait_with_output().unwrap();
    assert!(done.status.success(), "{}", text(&done.stderr));
    let duplicate = second.wait_with_output().unwrap();
    assert!(!duplicate.status.success());
    assert!(text(&duplicate.stderr).contains("not a closed agent"));
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    let expected = if cfg!(target_os = "linux") { 2 } else { 1 };
    assert_eq!(log.lines().count(), expected, "{log}");
}

#[test]
fn herdr_closed_forget_survives_a_concurrent_save() {
    let env = Env::new();
    let h = closed_agents(&env);
    let pause = h.join("hc/pause-ls");
    fs::write(&pause, "").unwrap();
    let save = env
        .cmd(&["herdr", "save", "--changed", "--json"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    wait_for_fake_hc(&h.join("hc/listing"));
    assert_herdr_state_locked(&env);
    let forget = env
        .cmd(&["herdr", "closed", "--forget", "live:t7", "--json"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    fs::remove_file(pause).unwrap();
    assert!(save.wait_with_output().unwrap().status.success());
    let result = forget.wait_with_output().unwrap();
    assert!(result.status.success());
    let forgotten: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(forgotten["forgotten"].as_array().unwrap().len(), 2);
    let list: Value = serde_json::from_str(&env.ok(&["herdr", "closed", "--json"])).unwrap();
    assert_eq!(list["closed"], serde_json::json!([]));
}

#[test]
fn herdr_closed_failed_root_keeps_the_whole_tree_closed() {
    let env = Env::new();
    let h = closed_agents(&env);
    let path = env.cswap_home().join("herdr-saved.json");
    let mut snapshot: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    snapshot["terminals"][0]["account"] = serde_json::json!("claude-99");
    let before = snapshot.to_string();
    fs::write(&path, &before).unwrap();
    // No other account can start it either, so nothing is offered.
    let work = env.account_dir("claude-1").join("config_dir");
    for login in [h.join(".claude"), work] {
        fs::remove_file(login.join(".credentials.json")).unwrap();
    }
    let listed = env.ok(&["herdr", "closed", "--json"]);
    let result = env.run(&["herdr", "reopen", "scout", "--json"]);
    assert!(!result.status.success());
    let outcome: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(outcome["ok"], false);
    assert_eq!(outcome["terminals"].as_array().unwrap().len(), 1);
    assert_eq!(outcome["terminals"][0]["why"], "the account root is gone");
    assert!(!h.join("hc/log").exists());
    assert_eq!(fs::read_to_string(path).unwrap(), before);
    let after = env.ok(&["herdr", "closed", "--json"]);
    let rows = |s: &str| serde_json::from_str::<Value>(s).unwrap()["closed"].clone();
    assert_eq!(rows(&after), rows(&listed));
}

/// The account of a closed agent is gone and another one can start it: it
/// comes back asleep, and says why, so a person can pick that one.
#[test]
#[cfg(target_os = "linux")]
fn herdr_closed_agent_without_its_account_comes_back_asleep() {
    let env = Env::new();
    let h = closed_agents(&env);
    let path = env.cswap_home().join("herdr-saved.json");
    let mut snapshot: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    snapshot["terminals"][0]["account"] = serde_json::json!("claude-99");
    fs::write(&path, snapshot.to_string()).unwrap();
    let done: Value =
        serde_json::from_str(&env.ok(&["herdr", "reopen", "scout", "--json"])).unwrap();
    let first = &done["terminals"][0];
    assert_eq!(first["asleep"], true, "{done}");
    let note = first["note"].as_str().unwrap();
    assert!(note.contains("is gone. It is asleep"), "{note}");
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    assert!(
        log.lines()
            .next()
            .unwrap()
            .contains(" cswap herdr sleeper "),
        "{log}"
    );
}

fn add_closed_grandchild(snapshot: &mut Value) {
    let mut grandchild = snapshot["terminals"][1].clone();
    grandchild["terminal"] = serde_json::json!("t6");
    grandchild["parent"] = serde_json::json!("t8");
    grandchild["name"] = serde_json::json!("helper");
    grandchild["session"] = serde_json::json!("0b0c3d2e-1111-4222-8333-944455556667");
    grandchild["resume"][1] = grandchild["session"].clone();
    snapshot["terminals"]
        .as_array_mut()
        .unwrap()
        .push(grandchild);
}

#[test]
#[cfg(target_os = "linux")]
fn herdr_closed_failed_intermediary_does_not_launch_its_children() {
    let env = Env::new();
    let h = closed_agents(&env);
    let path = env.cswap_home().join("herdr-saved.json");
    let mut snapshot: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    add_closed_grandchild(&mut snapshot);
    fs::write(path, snapshot.to_string()).unwrap();
    fs::write(h.join("hc/fail-scout"), "").unwrap();
    let done: Value =
        serde_json::from_str(&env.ok(&["herdr", "reopen", "helper", "--json"])).unwrap();
    assert_eq!(done["ok"], true);
    assert_eq!(done["terminals"][1]["did"], "failed");
    assert_eq!(done["terminals"][2]["why"], "its parent did not reopen");
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    assert_eq!(log.lines().count(), 2, "{log}");
    assert!(
        log.contains("--name scout --cwd") && log.contains("--parent t9"),
        "{log}"
    );
}

#[test]
fn herdr_closed_ending_a_grandchild_under_a_running_lead_does_not_resurface() {
    let env = Env::new();
    let h = closed_agents(&env);
    let path = env.cswap_home().join("herdr-saved.json");
    let mut snapshot: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    add_closed_grandchild(&mut snapshot);
    fs::write(path, snapshot.to_string()).unwrap();
    // The lead terminal is still live even if its process is between scans.
    fs::write(
        h.join("hc/ls"),
        r#"{"terminals":[{"address":"t7","state":"live"}]}"#,
    )
    .unwrap();
    let list = || serde_json::from_str::<Value>(&env.ok(&["herdr", "closed", "--json"])).unwrap();
    assert_eq!(list()["closed"], serde_json::json!([]));
    env.ok(&["herdr", "save", "--changed", "--json"]);
    assert_eq!(list()["closed"], serde_json::json!([]));
}

#[test]
fn herdr_closed_migrated_conversations_survive_address_reuse() {
    let env = Env::new();
    let h = closed_agents(&env);
    let path = env.cswap_home().join("herdr-saved.json");
    let snapshot: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let now = snapshot["saved_at"].as_i64().unwrap();
    let mut rows = snapshot["terminals"].as_array().unwrap().clone();
    for row in &mut rows {
        row["last_seen"] = serde_json::json!(now - 172_800);
    }
    let mut reused = rows[0].clone();
    reused["name"] = serde_json::json!("other");
    reused["session"] = serde_json::json!("0b0c3d2e-1111-4222-8333-944455556668");
    reused["resume"][1] = reused["session"].clone();
    reused["last_seen"] = serde_json::json!(now - 259_200);
    let other = format!("claude:{}", reused["session"].as_str().unwrap());
    rows.push(reused);
    fs::write(
        env.cswap_home().join("herdr-closed.json"),
        serde_json::json!({ "closed": rows }).to_string(),
    )
    .unwrap();
    fs::remove_file(path).unwrap();
    // Another herdr run has recycled both addresses.
    fs::write(
        h.join("hc/ls"),
        r#"{"terminals":[{"address":"t7","state":"live"},{"address":"t8","state":"live"}]}"#,
    )
    .unwrap();
    fs::write(
        h.join("hc/launched/t7"),
        r#"{"address":"t7","state":"live","foreground":{"name":"bash"}}"#,
    )
    .unwrap();
    let list = || serde_json::from_str::<Value>(&env.ok(&["herdr", "closed", "--json"])).unwrap();
    let before = list();
    assert_eq!(before["closed"].as_array().unwrap().len(), 3);
    assert_eq!(
        before["closed"][1]["parent_key"],
        format!("claude:{SESSION}")
    );
    let current: Value =
        serde_json::from_str(&env.ok(&["herdr", "closed", "--forget", "live:t7", "--json"]))
            .unwrap();
    assert_eq!(current["forgotten"], serde_json::json!([]));
    assert!(env
        .fails(&["herdr", "reopen", "t7"])
        .contains("several conversations"));
    assert!(env
        .fails(&["herdr", "closed", "--forget", "t7"])
        .contains("several conversations"));
    env.ok(&["herdr", "closed", "--forget", &format!("claude:{SESSION}")]);
    let left = list();
    assert_eq!(left["closed"].as_array().unwrap().len(), 1);
    assert_eq!(left["closed"][0]["key"], other);
    let reopened: Value =
        serde_json::from_str(&env.ok(&["herdr", "reopen", &other, "--json"])).unwrap();
    assert_eq!(reopened["key"], other);
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    assert!(
        log.starts_with("run ") && log.contains("--no-parent") && !log.contains("send t7"),
        "{log}"
    );
}

/// A sub-agent reports to its parent by having herdr type into the parent's
/// terminal. While the parent is stopped that text lands in a bare shell.
#[test]
fn an_agent_whose_sub_agents_are_working_is_left_alone_unless_forced() {
    let env = Env::new();
    let next = herdr_terminal(&env, "claude\0");
    let h = env.home();
    fs::write(h.join("hc/next-proc/environ"), "HC_TERMINAL_ID=t7\0").unwrap();
    // Under t7: one done, one working, and one working under the done one.
    fs::write(
        h.join("hc/ls"),
        r#"{"terminals":[
            {"address":"t7","state":"live","status":"idle"},
            {"address":"t8","parent":"t7","state":"live","status":"done"},
            {"address":"t9","parent":"t7","state":"live","status":"working"},
            {"address":"t10","parent":"t8","state":"live","status":"blocked"},
            {"address":"t11","state":"live","status":"working"}]}"#,
    )
    .unwrap();

    let info: Value = serde_json::from_str(&env.ok(&["herdr", "info", "t7", "--json"])).unwrap();
    assert_eq!(info["children_working"], serde_json::json!(["t10", "t9"]));
    assert_eq!(info["why_not"], Value::Null);
    for args in [
        vec!["herdr", "restart", "t7"],
        vec!["herdr", "switch", "t7", "work"],
    ] {
        let err = env.fails(&args);
        assert!(err.contains("2 sub-agents still working: t10, t9"), "{err}");
        assert!(err.contains("--force"), "{err}");
    }
    assert!(!h.join("hc/log").exists(), "a refusal touched the terminal");

    let done: Value =
        serde_json::from_str(&env.ok(&["herdr", "restart", "t7", "--force", "--json"])).unwrap();
    assert_eq!(done["started"], true);
    assert_eq!(done["resumed"], true);
    let _ = Command::new("kill").arg(next.to_string()).status();
}

/// What a sleeper holding the Claude Code of `herdr_terminal` looks like:
/// its command line, and the same as herdr shows it.
fn sleeper_argv() -> (String, String) {
    let held = serde_json::json!({
        "terminal": "t7", "name": null, "agent": "claude",
        "account": "claude-0", "account_name": "root",
        "conversation": "open", "session": SESSION,
        "resume": ["--resume", SESSION], "options": ["--model", "opus"],
        "cwd": null, "parent": null, "keep": false, "outlive": false,
        "notify": true, "asleep": true,
    })
    .to_string();
    let words = ["cswap", "herdr", "sleeper", held.as_str()];
    (words.join("\0"), serde_json::json!(words).to_string())
}

/// Make the process that `hc send` starts next look like a sleeper.
fn next_is_a_sleeper(env: &Env, next: u32) {
    let h = env.home();
    let (cmdline, argv) = sleeper_argv();
    fs::write(h.join("hc/next-proc/comm"), "cswap\n").unwrap();
    fs::write(h.join("hc/next-proc/cmdline"), cmdline).unwrap();
    fs::write(h.join("hc/next-proc/environ"), "HC_TERMINAL_ID=t7\0").unwrap();
    fs::write(h.join(format!("hc/argv-{next}")), argv).unwrap();
}

/// The JSON a typed sleeper line holds (URL-safe base64, no shell quotes).
fn held_by(line: &str) -> Value {
    use base64::Engine;
    let payload = line
        .strip_prefix("cswap herdr sleeper ")
        .unwrap_or_else(|| panic!("not a sleeper: {line}"));
    assert!(
        payload
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')),
        "sleeper payload must need no shell quoting: {payload}"
    );
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[test]
fn an_idle_agent_sleeps_in_its_terminal_and_wakes_there() {
    let env = Env::new();
    let sleeper = herdr_terminal(&env, "claude\0--model\0opus\0");
    let h = env.home();
    next_is_a_sleeper(&env, sleeper);

    // Never in a turn, waiting for a person, with sub-agents at work, or
    // when waking would start a new conversation.
    fs::write(h.join("hc/status"), "working").unwrap();
    let err = env.fails(&["herdr", "sleep", "t7"]);
    assert!(err.contains("middle of a turn"), "{err}");
    fs::write(h.join("hc/status"), "blocked").unwrap();
    let err = env.fails(&["herdr", "sleep", "t7"]);
    assert!(err.contains("waiting for an answer"), "{err}");
    fs::write(h.join("hc/status"), "idle").unwrap();
    fs::write(
        h.join("hc/ls"),
        r#"{"terminals":[{"address":"t8","parent":"t7","state":"live","status":"working"}]}"#,
    )
    .unwrap();
    let err = env.fails(&["herdr", "sleep", "t7"]);
    assert!(err.contains("a sub-agent still working: t8"), "{err}");
    fs::remove_file(h.join("hc/ls")).unwrap();
    let old: u32 = fs::read_to_string(h.join("hc/pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let note = h.join(format!(".claude/sessions/{old}.json"));
    let kept = fs::read(&note).unwrap();
    fs::remove_file(&note).unwrap();
    let err = env.fails(&["herdr", "sleep", "t7"]);
    assert!(err.contains("cannot tell which conversation"), "{err}");
    fs::write(&note, kept).unwrap();
    assert!(!h.join("hc/log").exists(), "a refusal touched the terminal");

    let done: Value = serde_json::from_str(&env.ok(&["herdr", "sleep", "t7", "--json"])).unwrap();
    assert_eq!(done["asleep"], true, "{done}");
    assert_eq!(done["session"], SESSION);
    assert_eq!(done["label"], "cswap.asleep");
    let line = done["line"].as_str().unwrap();
    // Stopped as a restart stops it, then the sleeper typed in its place.
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        [
            "keys t7 ctrl+c",
            "keys t7 ctrl+c",
            &format!("send t7 {line}")
        ]
    );
    let held = held_by(line);
    assert_eq!(held["account"], "claude-0");
    assert_eq!(held["session"], SESSION);
    assert_eq!(held["resume"], serde_json::json!(["--resume", SESSION]));
    assert_eq!(held["options"], serde_json::json!(["--model", "opus"]));
    assert_eq!(held["asleep"], true);
    fs::remove_dir_all(h.join("proc").join(old.to_string())).unwrap();

    // Listed asleep, saved asleep, and not moved while asleep.
    let all: Value = serde_json::from_str(&env.ok(&["herdr", "ls", "--json"])).unwrap();
    assert_eq!(all.as_array().unwrap().len(), 1, "{all}");
    assert_eq!(all[0]["terminal"], "t7");
    assert_eq!(all[0]["asleep"], true);
    assert_eq!(all[0]["name"], "root");
    assert!(env.ok(&["herdr", "ls"]).contains("asleep"));
    let saved: Value = serde_json::from_str(&env.ok(&["herdr", "save", "--json"])).unwrap();
    assert_eq!(saved["terminals"][0]["asleep"], true, "{saved}");
    assert_eq!(saved["terminals"][0]["session"], SESSION);
    let info: Value = serde_json::from_str(&env.ok(&["herdr", "info", "t7", "--json"])).unwrap();
    assert_eq!(info["asleep"], true, "{info}");
    assert_eq!(info["account"], "claude-0");
    assert_eq!(info["session"], SESSION);
    assert_eq!(info["cannot_wake"], Value::Null);
    for args in [vec!["herdr", "restart", "t7"], vec!["herdr", "sleep", "t7"]] {
        let err = env.fails(&args);
        assert!(err.contains("t7 is asleep"), "{err}");
    }

    // Woken from outside: Enter in the sleeper, then the agent runs there.
    let woke = orphan();
    let dir = h.join("proc").join(woke.to_string());
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("comm"), "claude\n").unwrap();
    fs::write(dir.join("environ"), "HC_TERMINAL_ID=t7\0").unwrap();
    fs::write(dir.join("cmdline"), "claude\0").unwrap();
    fs::write(h.join("hc/pid"), sleeper.to_string()).unwrap();
    fs::write(h.join("hc/next"), woke.to_string()).unwrap();
    let up: Value = serde_json::from_str(&env.ok(&["herdr", "wake", "t7", "--json"])).unwrap();
    assert_eq!(up["started"], true, "{up}");
    assert_eq!(up["resumed"], true);
    assert_eq!(up["account"], "root");
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    assert_eq!(log.lines().last(), Some("keys t7 ctrl+w"));
    let err = env.fails(&["herdr", "wake", "t7"]);
    assert!(err.contains("t7 is not asleep"), "{err}");

    let _ = Command::new("kill").arg(woke.to_string()).status();
}

/// The account an agent sleeps on is signed out: a wake says so and shows the
/// others in the terminal, and a switch starts it on one of them, in the same
/// terminal and conversation, past Claude's question.
#[test]
fn an_agent_asleep_on_a_signed_out_account_starts_on_another() {
    let env = Env::new();
    let next = herdr_terminal(&env, "claude\0");
    let h = env.home();
    env.add_claude("spare", "spare@example.com");
    let work = env.account_dir("claude-1").join("config_dir");
    let spare = env.account_dir("claude-2").join("config_dir");
    fs::remove_file(work.join(".credentials.json")).unwrap();
    // t7 holds a sleeper on `work`, and starts an agent on `spare` next.
    let held = serde_json::json!({
        "terminal": "t7", "name": null, "agent": "claude",
        "account": "claude-1", "account_name": "work",
        "conversation": "open", "session": SESSION,
        "resume": ["--resume", SESSION], "options": ["--model", "opus"],
        "cwd": h, "parent": null, "keep": false, "outlive": false,
        "notify": true, "asleep": true,
    })
    .to_string();
    let words = ["cswap", "herdr", "sleeper", held.as_str()];
    let old = fs::read_to_string(h.join("hc/pid")).unwrap();
    let old = old.trim();
    let dir = h.join("proc").join(old);
    fs::write(dir.join("comm"), "cswap\n").unwrap();
    fs::write(dir.join("cmdline"), words.join("\0")).unwrap();
    fs::write(
        h.join(format!("hc/argv-{old}")),
        serde_json::json!(words).to_string(),
    )
    .unwrap();
    fs::write(
        h.join("hc/next-proc/environ"),
        format!("CLAUDE_CONFIG_DIR={}\0", spare.display()),
    )
    .unwrap();

    let info: Value = serde_json::from_str(&env.ok(&["herdr", "info", "t7", "--json"])).unwrap();
    assert_eq!(info["asleep"], true, "{info}");
    assert_eq!(info["account"], "claude-1");
    let why = info["cannot_wake"].as_str().unwrap();
    assert!(why.contains("work is not signed in"), "{why}");
    let ready = |key: &str| {
        info["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["key"] == key && a["signed_in"] == true)
    };
    assert!(ready("claude-2") && !ready("claude-1"), "{info}");

    // Refused before anything is touched.
    let err = env.fails(&["herdr", "switch", "t7", "work"]);
    assert!(err.contains("work is not signed in"), "{err}");
    assert!(!h.join("hc/log").exists(), "a refusal touched the terminal");

    let done: Value =
        serde_json::from_str(&env.ok(&["herdr", "switch", "t7", "spare", "--json"])).unwrap();
    assert_eq!(done["started"], true, "{done}");
    assert_eq!(done["from"], "work");
    assert_eq!(done["to"], "spare");
    assert_eq!(done["session"], SESSION);
    let line = done["line"].as_str().unwrap();
    assert_eq!(
        line,
        format!(
            "cd {} && cswap claude --cswap=spare --model opus --resume {SESSION}",
            h.display()
        )
    );
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    assert!(log.contains("keys t7 ctrl+c"), "{log}");
    assert!(log.contains("label t7 cswap.asleep="), "{log}");
    assert!(log.contains(&format!("send t7 {line}")), "{log}");
    stop(&next.to_string());
}

/// `cswap herdr wake` on such an agent wakes the sleeper's list, not the
/// agent, and names the way on.
#[test]
fn a_wake_on_a_signed_out_account_shows_the_others() {
    let env = Env::new();
    let next = herdr_terminal(&env, "claude\0");
    let h = env.home();
    let work = env.account_dir("claude-1").join("config_dir");
    let held = serde_json::json!({
        "terminal": "t7", "name": null, "agent": "claude",
        "account": "claude-1", "account_name": "work",
        "conversation": "open", "session": SESSION,
        "resume": ["--resume", SESSION], "options": [],
        "cwd": null, "parent": null, "keep": false, "outlive": false,
        "notify": true, "asleep": true,
    })
    .to_string();
    let old = fs::read_to_string(h.join("hc/pid")).unwrap();
    let old = old.trim().to_string();
    fs::write(
        h.join(format!("hc/argv-{old}")),
        serde_json::json!(["cswap", "herdr", "sleeper", held]).to_string(),
    )
    .unwrap();
    fs::remove_file(work.join(".credentials.json")).unwrap();
    let err = env.fails(&["herdr", "wake", "t7"]);
    assert!(err.contains("work is not signed in"), "{err}");
    assert!(
        err.contains("cswap herdr switch t7 <account>"),
        "root can take it: {err}"
    );
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    assert_eq!(log.trim(), "keys t7 ctrl+w");
    stop(&next.to_string());
    let _ = Command::new("kill").arg(old).status();
}

/// After a stop of herdr, the saved agents can come back asleep.
#[test]
fn a_restore_brings_the_saved_agents_back_asleep() {
    let env = Env::new();
    let sleeper = herdr_terminal(&env, "claude\0--model\0opus\0");
    let h = env.home();
    next_is_a_sleeper(&env, sleeper);

    let policy: Value =
        serde_json::from_str(&env.ok(&["herdr", "sleep-policy", "--json"])).unwrap();
    assert_eq!(
        policy,
        serde_json::json!({
            "auto_sleep_minutes": 30, "keep_pinned_awake": true,
            "restore_asleep": true, "label": "cswap.asleep",
            "fastgate": { "show": true, "path": null },
        })
    );
    let saved: Value = serde_json::from_str(&env.ok(&["herdr", "save", "--json"])).unwrap();
    assert_eq!(saved["sleep"], policy);
    assert_eq!(saved["terminals"][0]["asleep"], false);

    // The stop: the agent ends, and its kept terminal is a shell again.
    let old = fs::read_to_string(h.join("hc/pid")).unwrap();
    stop(old.trim());
    fs::remove_dir_all(h.join("proc").join(old.trim())).unwrap();
    fs::write(h.join("hc/uptime"), "0").unwrap();

    let plan: Value =
        serde_json::from_str(&env.ok(&["herdr", "restore", "--asleep", "--dry-run", "--json"]))
            .unwrap();
    let row = &plan["terminals"][0];
    assert_eq!(row["did"], "typed");
    assert_eq!(row["asleep"], true);
    assert_eq!(held_by(row["line"].as_str().unwrap())["session"], SESSION);
    // By hand it is still the agent itself.
    assert!(row["manual"]
        .as_str()
        .unwrap()
        .contains("cswap claude --cswap=root"));

    let done: Value =
        serde_json::from_str(&env.ok(&["herdr", "restore", "--asleep", "--json"])).unwrap();
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["terminals"][0]["started"], true);
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines[0], "keys t7 ctrl+c");
    assert!(
        lines[1].starts_with("send t7 cswap herdr sleeper ") && !lines[1].contains('\''),
        "{log}"
    );
    // What runs now is saved: the agent, asleep, so an automatic save does
    // not wait for it to come back.
    let now: Value = serde_json::from_str(
        &fs::read_to_string(env.cswap_home().join("herdr-saved.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(now["terminals"][0]["asleep"], true, "{now}");
    let auto: Value =
        serde_json::from_str(&env.ok(&["herdr", "save", "--auto", "--json"])).unwrap();
    assert_eq!(auto["pending"], false, "{auto}");

    // A terminal that is gone gets a sleeper of its own.
    fs::write(h.join("hc/gone"), "").unwrap();
    let plan: Value = serde_json::from_str(&env.ok(&[
        "herdr",
        "restore",
        "--previous",
        "--asleep",
        "--dry-run",
        "--json",
    ]))
    .unwrap();
    let line = plan["terminals"][0]["line"].as_str().unwrap();
    assert!(line.starts_with("hc run --bg --json"), "{line}");
    assert!(
        line.contains(" cswap herdr sleeper ") && !line.contains("sleeper '"),
        "{line}"
    );

    let _ = Command::new("kill").arg(sleeper.to_string()).status();
}

/// Change one of cswap's settings on disk, as the dashboard does.
fn set_setting(env: &Env, name: &str, value: Value) {
    let file = env.cswap_home().join("settings.json");
    let mut all: Value = fs::read_to_string(&file)
        .map(|text| serde_json::from_str(&text).unwrap())
        .unwrap_or_else(|_| serde_json::json!({}));
    all[name] = value;
    fs::write(&file, all.to_string()).unwrap();
}

/// The layout learns from calls it makes anyway whether its sidebar shows
/// fastgate: cswap's setting, on unless changed, and where fastgate is.
#[test]
fn the_layout_is_told_whether_to_show_fastgate() {
    let env = Env::new();
    let sleeper = herdr_terminal(&env, "claude\0");
    let h = env.home();
    let said = |args: &[&str]| -> Value { serde_json::from_str(&env.ok(args)).unwrap() };
    let policy = || said(&["herdr", "sleep-policy", "--json"])["fastgate"].clone();
    let install = |dir: &str| -> Value {
        let at = h.join(dir).join("fastgate");
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        write_executable(&at, "#!/bin/sh\n");
        serde_json::json!(at)
    };
    assert_eq!(policy(), serde_json::json!({"show": true, "path": null}));
    // Where its installer puts it, with a PATH that lacks that folder.
    let local = install(".local/bin");
    assert_eq!(policy()["path"], local);
    // PATH comes first.
    let on_path = install("bin");
    assert_eq!(policy()["path"], on_path);
    assert_eq!(
        said(&["herdr", "save", "--json"])["sleep"]["fastgate"],
        policy()
    );

    set_setting(&env, "herdr_fastgate", false.into());
    assert_eq!(
        policy(),
        serde_json::json!({"show": false, "path": on_path})
    );
    stop(&sleeper.to_string());
    stop(fs::read_to_string(h.join("hc/pid")).unwrap().trim());
}

/// The layout's timer (`--auto`) leaves a pinned agent awake, and every agent
/// with auto-sleep off. A person's own sleep works in both cases.
#[test]
fn the_timer_leaves_pinned_agents_awake_and_a_person_does_not_ask_it() {
    let env = Env::new();
    let sleeper = herdr_terminal(&env, "claude\0");
    let h = env.home();
    next_is_a_sleeper(&env, sleeper);

    fs::write(h.join("hc/pinned"), "").unwrap();
    let err = env.fails(&["herdr", "sleep", "t7", "--auto"]);
    assert!(err.contains("t7 was left awake: it is pinned"), "{err}");
    fs::remove_file(h.join("hc/pinned")).unwrap();
    set_setting(&env, "herdr_sleep_minutes", 0.into());
    let err = env.fails(&["herdr", "sleep", "t7", "--auto"]);
    assert!(err.contains("auto-sleep is off"), "{err}");
    assert!(!h.join("hc/log").exists(), "a refusal touched the terminal");
    let policy: Value =
        serde_json::from_str(&env.ok(&["herdr", "sleep-policy", "--json"])).unwrap();
    assert_eq!(policy["auto_sleep_minutes"], 0);
    assert_eq!(policy["restore_asleep"], false);

    // Asked for by name, pinned and with auto-sleep off.
    fs::write(h.join("hc/pinned"), "").unwrap();
    let done: Value = serde_json::from_str(&env.ok(&["herdr", "sleep", "t7", "--json"])).unwrap();
    assert_eq!(done["asleep"], true, "{done}");
    let _ = Command::new("kill").arg(sleeper.to_string()).status();
}

/// A restore brings a pinned agent back awake, whether it slept, was pinned
/// when saved or is pinned now; with auto-sleep off it does so for every
/// agent that was asleep.
#[test]
fn a_restore_brings_pinned_agents_back_awake() {
    let env = Env::new();
    let next = herdr_terminal(&env, "claude\0");
    let h = env.home();
    fs::write(h.join("hc/pinned"), "").unwrap();
    let saved: Value = serde_json::from_str(&env.ok(&["herdr", "save", "--json"])).unwrap();
    assert_eq!(saved["terminals"][0]["pinned"], true, "{saved}");
    let old = fs::read_to_string(h.join("hc/pid")).unwrap();
    stop(old.trim());
    fs::remove_dir_all(h.join("proc").join(old.trim())).unwrap();

    // Asleep when the save was made, as `cswap herdr sleep` leaves it.
    let file = env.cswap_home().join("herdr-saved.json");
    let save = |pinned: bool| {
        let mut all: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        all["terminals"][0]["asleep"] = true.into();
        all["terminals"][0]["pinned"] = pinned.into();
        fs::write(&file, all.to_string()).unwrap();
    };
    let plan = |args: &[&str]| -> Value {
        let mut all = vec!["herdr", "restore", "--dry-run", "--json"];
        all.extend(args);
        let v: Value = serde_json::from_str(&env.ok(&all)).unwrap();
        v["terminals"][0].clone()
    };
    let awake = |row: &Value| {
        assert_eq!(row["asleep"], false, "{row}");
        let line = row["line"].as_str().unwrap();
        assert!(line.contains("cswap claude --cswap=root --resume"), "{row}");
    };
    // Pinned now, and pinned when saved with its terminal gone.
    save(false);
    awake(&plan(&[]));
    awake(&plan(&["--asleep"]));
    save(true);
    fs::write(h.join("hc/gone"), "").unwrap();
    let row = plan(&["--asleep"]);
    awake(&row);
    assert_eq!(row["pinned"], true);
    assert_eq!(row["did"], "run");
    fs::remove_file(h.join("hc/gone")).unwrap();
    // The setting off: pinned agents are as any other.
    set_setting(&env, "herdr_pinned_awake", false.into());
    assert_eq!(plan(&[])["asleep"], true);
    set_setting(&env, "herdr_pinned_awake", true.into());

    // Not pinned: back asleep as it was, unless auto-sleep is off.
    fs::remove_file(h.join("hc/pinned")).unwrap();
    save(false);
    assert_eq!(plan(&[])["asleep"], true);
    set_setting(&env, "herdr_sleep_minutes", 0.into());
    awake(&plan(&[]));
    assert_eq!(plan(&["--asleep"])["asleep"], true);
    // The pin rule does nothing then: asked for asleep, a pinned one is too.
    save(true);
    awake(&plan(&[]));
    assert_eq!(plan(&["--asleep"])["asleep"], true);
    let policy: Value =
        serde_json::from_str(&env.ok(&["herdr", "sleep-policy", "--json"])).unwrap();
    assert_eq!(policy["keep_pinned_awake"], false);

    let _ = Command::new("kill").arg(next.to_string()).status();
}

/// A reopened agent's sub-agents wait asleep under it, but for a pinned one,
/// and for all of them with auto-sleep off.
#[test]
fn a_reopen_leaves_awake_what_may_not_sleep_by_itself() {
    for (pinned, minutes) in [(true, 30), (false, 0)] {
        let env = Env::new();
        let h = closed_agents(&env);
        let file = env.cswap_home().join("herdr-saved.json");
        let mut saved: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        saved["terminals"][1]["pinned"] = pinned.into();
        fs::write(&file, saved.to_string()).unwrap();
        set_setting(&env, "herdr_sleep_minutes", minutes.into());
        let done: Value =
            serde_json::from_str(&env.ok(&["herdr", "reopen", "scout", "--json"])).unwrap();
        assert_eq!(done["terminals"][1]["asleep"], false, "{done}");
        let log = fs::read_to_string(h.join("hc/log")).unwrap();
        let run = log.lines().rfind(|l| l.starts_with("run ")).unwrap();
        assert!(
            run.contains("--parent t9") && run.contains("cswap claude --cswap=root --resume"),
            "{log}"
        );
    }
}

/// Text that reached the shell before the launch, such as a report with an
/// apostrophe in it, leaves the shell waiting for the end of a quote, and a
/// line typed there never runs.
#[test]
fn a_launch_that_the_shell_swallowed_is_typed_again() {
    let env = Env::new();
    let next = herdr_terminal(&env, "claude\0");
    let h = env.home();
    fs::write(h.join("hc/next-proc/environ"), "HC_TERMINAL_ID=t7\0").unwrap();
    // The text arrives after the prompt was cleared: it takes the Ctrl+C
    // that stops the agent, the one that clears, and one more.
    fs::write(h.join("hc/swallow"), "2").unwrap();

    let done: Value = serde_json::from_str(&env.ok(&["herdr", "restart", "t7", "--json"])).unwrap();
    assert_eq!(done["started"], true, "{done}");
    let line = format!("send t7 cswap claude --cswap=root --resume {SESSION}");
    let log = fs::read_to_string(h.join("hc/log")).unwrap();
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        [
            "keys t7 ctrl+c",
            "keys t7 ctrl+c",
            // Swallowed: the shell is still in front, so cswap clears the
            // prompt and types the line again.
            &line,
            "keys t7 ctrl+c",
            &line,
        ]
    );
    let _ = Command::new("kill").arg(next.to_string()).status();
}

#[test]
fn the_text_views_work_without_a_terminal() {
    let env = Env::new();
    env.ok(&["add", "claude", "work"]);
    let list = env.ok(&["list"]);
    assert!(
        list.contains("work") && list.contains("new@example.com"),
        "{list}"
    );
    assert!(!list.contains('\x1b'), "no colour codes when piped");
    for cmd in [
        &["usage"][..],
        &["usage", "work"],
        &["root"],
        &["resets"],
        &["suggest"],
        &["suggest", "claude"],
        &["ps"],
        &["sync", "--check"],
    ] {
        let out = env.run(cmd);
        assert!(out.status.success(), "cswap {cmd:?}: {}", text(&out.stderr));
    }
    assert_eq!(env.ok(&["ps", "--json"]).trim(), "[]");
    // The dashboard needs a terminal and says so.
    let err = env.fails(&[]);
    assert!(err.contains("terminal"), "{err}");
    // It opens on a page when one is named, and a wrong name is said first.
    let err = env.fails(&["dashboard", "Usage"]);
    assert!(err.contains("terminal"), "{err}");
    let err = env.fails(&["dashboard", "nonsense"]);
    assert!(
        err.contains("'nonsense' is not a page") && err.contains("usage, resets"),
        "{err}"
    );
}

#[test]
fn shell_init_wraps_the_installed_agents() {
    let env = Env::new();
    let bash = env.ok(&["shell-init", "bash"]);
    assert!(
        bash.contains("claude() { command cswap claude \"$@\"; }"),
        "{bash}"
    );
    assert!(
        bash.contains("codex() { command cswap codex \"$@\"; }"),
        "{bash}"
    );
    assert!(
        !bash.contains("grok()"),
        "grok is not installed here\n{bash}"
    );
    let fish = env.ok(&["shell-init", "fish"]);
    assert!(fish.contains("command cswap claude $argv"), "{fish}");
    let ps = env.ok(&["shell-init", "powershell"]);
    assert!(
        ps.contains("function claude { cswap.exe claude @args }"),
        "{ps}"
    );
    env.fails(&["shell-init", "tcsh"]);

    // What bash prints really is a wrapper: sourced, `claude` goes through cswap.
    let script = format!("{bash}\nclaude --print 'a b'\n");
    let mut sh = env.program("bash");
    sh.arg("-c").arg(&script);
    sh.env(
        "PATH",
        format!(
            "{}:{}:/usr/bin:/bin",
            Path::new(BIN).parent().unwrap().display(),
            env.home().join("bin").display()
        ),
    );
    env.log();
    let out = sh.output().unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let log = env.log();
    assert_eq!(args_of(&log), ["--print", "a b"], "{log}");
    assert!(log.contains("CSWAP_ACCOUNT=claude-0\n"), "{log}");

    // A shell with a list of its own wraps what the list holds and no more.
    // The dashboard writes the list, under Settings > Shell.
    fs::create_dir_all(env.cswap_home()).unwrap();
    fs::write(
        env.cswap_home().join("settings.json"),
        r#"{"shells":{"bash":["codex"]}}"#,
    )
    .unwrap();
    let bash = env.ok(&["shell-init", "bash"]);
    assert!(
        bash.contains("codex()") && !bash.contains("claude()"),
        "{bash}"
    );
    // Another shell has no list yet, so it still wraps them all.
    assert!(env.ok(&["shell-init", "zsh"]).contains("claude()"));
}

#[test]
fn doctor_reports_and_migrate_has_nothing_to_do_on_a_fresh_home() {
    let env = Env::new();
    let out = env.run(&["doctor"]);
    let all = format!("{}{}", text(&out.stdout), text(&out.stderr));
    assert!(all.contains("Claude Code"), "{all}");
    let out = env.ok(&["migrate"]);
    assert!(out.to_lowercase().contains("nothing"), "{out}");
}

fn extension_statuses(output: &str) -> Vec<String> {
    let json: Value = serde_json::from_str(output).unwrap();
    json["extensions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["status"].as_str().unwrap().into())
        .collect()
}

#[test]
fn refresh_skips_everything_in_a_home_without_extensions() {
    let env = Env::new();
    assert_eq!(
        extension_statuses(&env.ok(&["extensions", "--json"])),
        ["not_installed"; 6]
    );
    assert_eq!(env.ok(&["extensions"]).matches("not installed").count(), 6);
    assert_eq!(
        extension_statuses(&env.ok(&["extensions", "refresh", "--json"])),
        ["skipped"; 6]
    );
    assert!(!env
        .ok(&["extensions", "refresh"])
        .contains("new shells pick it up"));
    assert!(!env.cswap_home().join("skills/cswap").exists());
    assert!(!env.home().join(".config").exists());
    assert!(!env.home().join("scheduler.log").exists());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn usage_configs(env: &Env) -> Vec<PathBuf> {
    if cfg!(target_os = "linux") {
        ["cswap-usage.service", "cswap-usage.timer"]
            .into_iter()
            .map(|name| env.home().join(".config/systemd/user").join(name))
            .collect()
    } else {
        vec![env
            .home()
            .join("Library/LaunchAgents/org.cswap.usage.plist")]
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn stale_usage_config(config: &str) -> String {
    let stale = config
        .replace("Description=", "Description=Old ")
        .replace("<integer>300</integer>", "<integer>60</integer>");
    assert_ne!(config, stale);
    stale
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn scheduler_and_shims_keep_their_recorded_binary_and_service_environment() {
    let env = Env::new();
    let selected = env.home().join("installed tools/cswap");
    fs::create_dir_all(selected.parent().unwrap()).unwrap();
    if fs::hard_link(BIN, &selected).is_err() {
        // Copy in a child so parallel fixture launches cannot inherit an
        // open writable descriptor to the copied executable.
        assert!(Command::new("cp")
            .arg(BIN)
            .arg(&selected)
            .status()
            .unwrap()
            .success());
    }
    let service_env = |args: &[&str]| {
        let out = env.program(&selected).args(args).output().unwrap();
        assert!(out.status.success(), "{}", text(&out.stderr));
    };
    service_env(&["usage", "service", "on"]);
    service_env(&["shims", "on", "claude"]);
    let shim = env.cswap_home().join("shims/claude");
    assert_eq!(
        fs::read_link(&shim).unwrap(),
        fs::canonicalize(&selected).unwrap()
    );
    let config = &usage_configs(&env)[0];
    let recorded = fs::read_to_string(config).unwrap();
    assert!(recorded.contains("installed tools/cswap"), "{recorded}");
    assert!(
        recorded.contains(env.cswap_home().to_str().unwrap()),
        "{recorded}"
    );
    let caller_path = format!(
        "{}/venv/bin:{}/bin:/usr/bin:/bin",
        env.home().display(),
        env.home().display()
    );
    let status = |args: &[&str], other_home: bool| {
        let mut cmd = env.cmd(args);
        cmd.env("PATH", &caller_path);
        if other_home {
            cmd.env("CSWAP_HOME", env.home().join("alternate store"));
        }
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "{} {}",
            text(&out.stdout),
            text(&out.stderr)
        );
        extension_statuses(&text(&out.stdout))
    };

    let log = env.home().join("scheduler.log");
    fs::write(&log, "").unwrap();
    let usage_and_shims = |statuses: Vec<String>| [statuses[2].clone(), statuses[4].clone()];
    assert_eq!(
        usage_and_shims(status(&["extensions", "--json"], false)),
        ["installed_current", "installed_current"]
    );
    assert_eq!(
        status(&["extensions", "--json"], true)[2],
        "installed_current"
    );
    assert_eq!(
        usage_and_shims(status(&["extensions", "refresh", "--json"], false)),
        ["current", "current"]
    );
    assert!(fs::read_to_string(log).unwrap().is_empty());
    fs::write(config, stale_usage_config(&recorded)).unwrap();
    assert_eq!(
        status(&["extensions", "refresh", "--json"], true)[2],
        "updated"
    );
    assert_eq!(fs::read_to_string(config).unwrap(), recorded);
    assert_eq!(
        fs::read_link(&shim).unwrap(),
        fs::canonicalize(&selected).unwrap()
    );

    fs::remove_file(&selected).unwrap();
    for args in [
        &["extensions", "--json"][..],
        &["extensions", "refresh", "--json"][..],
    ] {
        let out = env.run(args);
        assert!(!out.status.success());
        let stdout = text(&out.stdout);
        assert_eq!(
            usage_and_shims(extension_statuses(&stdout)),
            ["failed", "failed"]
        );
        assert_eq!(stdout.matches("run cswap setup").count(), 2, "{stdout}");
        assert_eq!(fs::read_to_string(config).unwrap(), recorded);
        assert_eq!(fs::read_link(&shim).unwrap(), selected);
    }

    env.ok(&["setup", "--yes", "--no-shell"]);
    assert_eq!(
        usage_and_shims(extension_statuses(&env.ok(&["extensions", "--json"]))),
        ["installed_current", "installed_current"]
    );
    assert_eq!(
        fs::read_link(&shim).unwrap(),
        fs::canonicalize(BIN).unwrap()
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn refresh_repairs_installed_extensions_without_enabling_or_relinking_them() {
    use std::os::unix::fs::MetadataExt;

    let env = Env::new();
    let herdr = env.home().join(".config/herdr-app");
    fs::create_dir_all(&herdr).unwrap();
    env.ok(&["herdr", "install"]);
    env.ok(&["skill", "install", "--yes"]);
    env.ok(&["usage", "service", "on"]);
    env.ok(&["shims", "on", "claude"]);
    let shell = env.home().join(".bashrc");
    let shell_text = "eval \"$(cswap shell-init bash)\"\n";
    fs::write(&shell, shell_text).unwrap();

    let scheduler_log = env.home().join("scheduler.log");
    fs::write(&scheduler_log, "").unwrap();
    assert_eq!(
        extension_statuses(&env.ok(&["extensions", "--json"])),
        ["installed_current"; 6]
    );
    assert_eq!(
        extension_statuses(&env.ok(&["extensions", "refresh", "--json"])),
        ["current"; 6]
    );
    assert!(fs::read_to_string(&scheduler_log)
        .unwrap()
        .lines()
        .all(|line| line.starts_with("print ")));

    let mod_file = herdr.join("mods/cswap-agents/main.js");
    let sibling = herdr.join("layouts/cswap.json");
    let mod_bytes = fs::read(&mod_file).unwrap();
    let inode = fs::metadata(&sibling).unwrap().ino();
    let skill_file = env.cswap_home().join("skills/cswap/SKILL.md");
    let skill_text = fs::read_to_string(&skill_file).unwrap();
    let link = env.home().join(".claude/skills/cswap");
    let link_inode = fs::symlink_metadata(&link).unwrap().ino();
    let shim = env.cswap_home().join("shims/claude");
    let shim_target = fs::read_link(&shim).unwrap();
    fs::write(&mod_file, "// old or edited mod").unwrap();
    fs::write(&skill_file, "old skill").unwrap();
    let service: Vec<_> = usage_configs(&env)
        .into_iter()
        .map(|file| {
            let before = fs::read_to_string(&file).unwrap();
            fs::write(&file, stale_usage_config(&before)).unwrap();
            (file, before)
        })
        .collect();

    // A stopped/disabled scheduler must stay that way when its files change.
    let enabled = env.home().join("usage-enabled");
    fs::remove_file(&enabled).unwrap();
    fs::write(&scheduler_log, "").unwrap();
    assert_eq!(
        extension_statuses(&env.ok(&["extensions", "--json"])),
        [
            "installed_changed",
            "installed_changed",
            "installed_changed",
            "installed_current",
            "installed_current",
            "installed_current",
        ]
    );
    assert_eq!(
        env.ok(&["extensions"])
            .matches("installed and changed")
            .count(),
        3
    );
    assert!(!mod_file.with_extension("js.mine").exists());
    assert_eq!(
        fs::read_to_string(&mod_file).unwrap(),
        "// old or edited mod"
    );
    assert_eq!(fs::read_to_string(&skill_file).unwrap(), "old skill");
    assert_eq!(fs::read_link(&shim).unwrap(), shim_target);
    for (file, before) in &service {
        assert_eq!(
            fs::read_to_string(file).unwrap(),
            stale_usage_config(before)
        );
    }
    assert!(fs::read_to_string(&scheduler_log).unwrap().is_empty());
    assert_eq!(
        extension_statuses(&env.ok(&["extensions", "refresh", "--json"])),
        ["updated", "updated", "updated", "current", "current", "current"]
    );
    assert!(env
        .ok(&["extensions", "refresh"])
        .contains("new shells pick it up"));
    assert_eq!(fs::read(&mod_file).unwrap(), mod_bytes);
    assert_eq!(
        fs::read_to_string(mod_file.with_extension("js.mine")).unwrap(),
        "// old or edited mod"
    );
    assert_eq!(fs::metadata(&sibling).unwrap().ino(), inode);
    assert_eq!(fs::read_to_string(&skill_file).unwrap(), skill_text);
    assert_eq!(fs::symlink_metadata(link).unwrap().ino(), link_inode);
    for (file, before) in &service {
        assert_eq!(fs::read_to_string(file).unwrap(), *before);
    }
    assert!(!enabled.exists());
    assert_eq!(fs::read_link(&shim).unwrap(), shim_target);
    assert!(!env.cswap_home().join("shims/codex").exists());
    assert_eq!(fs::read_to_string(shell).unwrap(), shell_text);

    // A running timer/job also stays running across a changed config.
    fs::write(&enabled, "").unwrap();
    fs::write(&service[0].0, stale_usage_config(&service[0].1)).unwrap();
    fs::write(&scheduler_log, "").unwrap();
    assert_eq!(
        extension_statuses(&env.ok(&["extensions", "refresh", "--json"]))[2],
        "updated"
    );
    assert!(enabled.exists());
    let scheduler_calls = fs::read_to_string(&scheduler_log).unwrap();
    if cfg!(target_os = "linux") {
        assert_eq!(scheduler_calls, "--user daemon-reload\n");
    } else {
        assert!(scheduler_calls.contains("bootout "));
        assert!(scheduler_calls.contains("bootstrap "));
        assert!(!scheduler_calls.contains("enable "));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn refresh_reports_scheduler_failure_and_continues_to_shims() {
    let env = Env::new();
    env.ok(&["usage", "service", "on"]);
    env.ok(&["shims", "on", "claude"]);
    let config = &usage_configs(&env)[0];
    let stale = stale_usage_config(&fs::read_to_string(config).unwrap());
    fs::write(config, &stale).unwrap();

    let out = env
        .cmd(&["extensions", "refresh", "--json"])
        .env("CSWAP_FAKE_USAGE_RELOAD_FAIL", "1")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert_eq!(
        extension_statuses(&text(&out.stdout)),
        ["skipped", "skipped", "failed", "skipped", "current", "skipped"]
    );
    assert!(text(&out.stdout).contains("Scheduler refused to reload"));
    assert_eq!(fs::read_to_string(config).unwrap(), stale);
    assert_eq!(
        extension_statuses(&env.ok(&["extensions", "refresh", "--json"]))[2],
        "updated"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn shell_installer_refreshes_only_when_replacing_an_existing_binary() {
    use sha2::{Digest, Sha256};

    let env = Env::new();
    let assets = env.home().join("assets");
    fs::create_dir(&assets).unwrap();
    let archive = assets.join("release.tar.gz");
    write_executable(
        &assets.join("cswap"),
        r#"#!/bin/sh
case "$*" in
  "--version") echo "cswap new" ;;
  "setup --help") exit 0 ;;
  "--help")
    if [ -n "${CSWAP_FAKE_NO_EXTENSIONS:-}" ]; then
      echo "  refresh [account]  fetch usage now"
    else
      echo "  extensions [refresh]  show or refresh installed extensions"
      awk 'BEGIN { for (i=0; i<5000; i++) print "lots of additional help text" }'
    fi ;;
  "setup --yes"|"extensions refresh"|"refresh") printf 'new binary: %s\n' "$*" >> "$HOME/installer.log" ;;
  *) exit 99 ;;
esac
"#,
    );
    assert!(Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(&assets)
        .arg("cswap")
        .status()
        .unwrap()
        .success());
    fs::write(
        assets.join("release.sha256"),
        format!(
            "{:x}  release.tar.gz\n",
            Sha256::digest(fs::read(&archive).unwrap())
        ),
    )
    .unwrap();
    write_executable(
        &env.home().join("bin/curl"),
        r#"#!/bin/sh
case "$4" in
  *.sha256) cp "$HOME/assets/release.sha256" "$3" ;;
  *) cp "$HOME/assets/release.tar.gz" "$3" ;;
esac
"#,
    );
    let run = |has_extensions: bool| {
        let mut cmd = env.program("bash");
        cmd.arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("install.sh"))
            .arg("--yes");
        if !has_extensions {
            cmd.env("CSWAP_FAKE_NO_EXTENSIONS", "1");
        }
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{}", text(&out.stderr));
    };

    run(true);
    let log = env.home().join("installer.log");
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        "new binary: setup --yes\n"
    );
    write_executable(&env.home().join(".local/bin/cswap"), "#!/bin/sh\nexit 99\n");
    run(true);
    assert_eq!(
        fs::read_to_string(&log).unwrap(),
        "new binary: setup --yes\nnew binary: setup --yes\nnew binary: extensions refresh\n",
    );

    run(false);
    assert_eq!(
        fs::read_to_string(log).unwrap().lines().last(),
        Some("new binary: setup --yes"),
    );
}

/// `cswap herdr install` puts the layout's files into herdr's folder from a
/// checkout of this repository, and `cswap herdr status` says where it stands.
#[test]
fn the_herdr_layout_is_installed_from_the_repository() {
    let env = Env::new();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("integrations");
    let herdr = env.home().join("herdr-home");
    let run = |args: &[&str]| {
        env.cmd(args)
            .env("CSWAP_INTEGRATIONS", &source)
            .env("HERDR_APP_HOME", &herdr)
            .output()
            .unwrap()
    };

    // Without herdr there is nothing to install into.
    let out = run(&["herdr", "install"]);
    assert!(!out.status.success());
    assert!(
        text(&out.stderr).contains("Start herdr once"),
        "{}",
        text(&out.stderr)
    );
    assert!(text(&run(&["herdr", "status"]).stdout).contains("not on this machine"));

    fs::create_dir_all(&herdr).unwrap();
    let out = run(&["herdr", "status"]);
    assert!(
        !out.status.success(),
        "status is false until it is installed"
    );
    assert!(text(&out.stdout).contains("not installed"));

    let out = run(&["herdr", "install"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stdout).contains("Installed the cswap layout"),
        "{}",
        text(&out.stdout)
    );
    for file in [
        "layouts/cswap.json",
        "layouts/cswap.svg",
        "mods/cswap-agents/main.js",
        "mods/cswap-tabs/mod.json",
    ] {
        assert!(herdr.join(file).is_file(), "{file} is missing");
    }
    // Nothing but the layout's own files went in.
    let tops: Vec<String> = fs::read_dir(&herdr)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert!(
        tops.iter().all(|t| t == "layouts" || t == "mods"),
        "{tops:?}"
    );

    let out = run(&["herdr", "status", "--json"]);
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["installed"], true);
    assert_eq!(v["installed_by"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        (v["missing"].as_u64(), v["changed"].as_u64()),
        (Some(0), Some(0))
    );

    // A second install changes nothing; an edited file is kept beside the new one.
    assert!(text(&run(&["herdr", "install"]).stdout).contains("all current"));
    fs::write(herdr.join("layouts/cswap.json"), "{}").unwrap();
    let out = run(&["herdr", "install", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["written"], 1);
    assert_eq!(v["set_aside"][0], "layouts/cswap.json.mine");
    assert_eq!(
        fs::read_to_string(herdr.join("layouts/cswap.json.mine")).unwrap(),
        "{}"
    );

    // With no checkout and no network, install uses the bundled files.
    let layout = herdr.join("layouts/cswap.json");
    fs::remove_file(&layout).unwrap();
    let out = env
        .cmd(&["herdr", "install"])
        .env("HERDR_APP_HOME", &herdr)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        fs::read(layout).unwrap(),
        fs::read(source.join("herdr/layouts/cswap.json")).unwrap()
    );
}

/// `cswap agent-info` is a guide an agent can act on: every command it names
/// is one this binary has.
#[test]
fn the_guide_for_agents_names_only_real_commands() {
    let env = Env::new();
    let guide = env.ok(&["agent-info"]);
    for word in [
        "a guide for agents",
        env!("CARGO_PKG_VERSION"),
        "$CSWAP_ACCOUNT",
        "cswap claude --cswap=work",
        "hc run --bg --name w1 cswap claude",
        "Never switch or restart your own terminal",
        "Leave these to the user",
    ] {
        assert!(guide.contains(word), "the guide lacks {word:?}\n{guide}");
    }
    // The commands it tells an agent to run all exist and take those flags.
    for args in [
        vec!["ps", "--json"],
        vec!["list", "--json"],
        vec!["suggest"],
        vec!["usage"],
        vec!["herdr", "ls", "-h"],
        vec!["herdr", "info", "-h"],
        vec!["herdr", "switch", "-h"],
        vec!["herdr", "restart", "-h"],
        vec!["refresh", "-h"],
    ] {
        env.ok(&args);
    }
    assert!(env.ok(&["usage", "-h"]).contains("--refresh"));
}

/// herdr starts a new terminal in the login environment, so a sub-agent does
/// not get its parent's account. It starts on the default of its own agent,
/// which is one rule for every pair of agents: a Codex under a Claude has no
/// account in common with it anyway.
/// `codex update` finds its installation under its own home, so it fails on
/// an account's home with "Could not detect the Codex installation method".
#[test]
fn a_command_about_the_program_itself_runs_on_its_own_home() {
    let env = Env::new();
    env.add_claude("work", "work@example.com");
    env.ok(&["use", "claude", "work"]);
    env.log();

    // A launch goes to the default account.
    env.ok(&["claude", "the task"]);
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-1"));
    // An update does not, even when an account is named.
    for args in [
        &["claude", "update"][..],
        &["claude", "--cswap=work", "update"],
    ] {
        env.ok(args);
        let log = env.log();
        assert!(log.contains("arg: update"), "{log}");
        assert!(log.contains("CLAUDE_CONFIG_DIR=\n"), "{log}");
    }
    // Only as the first argument: a task that says "update" is a task.
    env.ok(&["claude", "-p", "update"]);
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-1"));
}

#[test]
fn a_sub_agent_in_herdr_starts_on_its_agents_default() {
    let env = Env::new();
    env.add_claude("work", "work@example.com");
    env.add_claude("side", "side@example.com");
    env.ok(&["use", "claude", "side"]);
    let h = env.home();
    // herdr is never asked about the terminal above: this one would fail.
    let hc = h.join("bin/hc");
    write_executable(&hc, "#!/bin/sh\necho asked >> \"$HOME/hc-asked\"\nexit 1\n");
    env.log();

    // In a terminal an agent on `work` started: the default, `side`.
    let out = env
        .cmd(&["claude", "the task"])
        .env("HC_TERMINAL_ID", "t9")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let log = env.log();
    assert!(log.contains("arg: the task"), "{log}");
    assert!(log.contains("CSWAP_ACCOUNT=claude-2"), "{log}");
    assert!(!h.join("hc-asked").exists());

    // Another kind of agent there starts on its own default.
    let out = env
        .cmd(&["codex"])
        .env("HC_TERMINAL_ID", "t9")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(env.log().contains("CSWAP_ACCOUNT=codex-0"));

    // An account named on the command line still wins.
    let out = env
        .cmd(&["claude", "--cswap=work"])
        .env("HC_TERMINAL_ID", "t9")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(env.log().contains("CSWAP_ACCOUNT=claude-1"));
}

// --------------------------------------------------------------- PATH shims

impl Env {
    fn shims(&self) -> PathBuf {
        self.cswap_home().join("shims")
    }

    /// The `PATH` of a program that sees the shims first, as after a login.
    fn shim_path(&self) -> String {
        format!(
            "{}:{}:/usr/bin:/bin",
            self.shims().display(),
            self.home().join("bin").display()
        )
    }

    /// Run `program` the way another program would: by its bare name, found
    /// on a `PATH` that has the shims first.
    fn bare(&self, program: &str, args: &[&str]) -> Output {
        self.program("sh")
            .arg("-c")
            .arg(format!("exec {program} \"$@\""))
            .arg("sh")
            .args(args)
            .env("PATH", self.shim_path())
            .output()
            .unwrap()
    }
}

#[test]
fn shims_are_off_until_asked_for_and_leave_nothing_behind() {
    let env = Env::new();
    assert!(env.ok(&["shims"]).contains("PATH shims are off"));
    assert!(!env.shims().exists());
    let profile = env.home().join(".profile");

    // No login file is there, so cswap makes one, and takes it away again.
    let out = env.ok(&["shims", "on"]);
    assert!(out.contains("on for claude, codex"), "{out}");
    assert!(out.contains("~/.profile"), "{out}");
    assert!(out.contains("hc server restart --fresh"), "{out}");
    for name in ["claude", "codex"] {
        let link = env.shims().join(name);
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(
            fs::canonicalize(&link).unwrap(),
            fs::canonicalize(BIN).unwrap()
        );
    }
    // Grok is not installed here, so it gets no shim.
    assert!(!env.shims().join("grok").exists());
    let text = fs::read_to_string(&profile).unwrap();
    assert_eq!(text.lines().count(), 2, "{text}");
    assert!(text.contains("\"$HOME/.cswap/shims:$PATH\""), "{text}");
    // Asking again adds nothing.
    env.ok(&["shims", "on"]);
    assert_eq!(fs::read_to_string(&profile).unwrap(), text);

    let out = env.ok(&["shims", "off"]);
    assert!(out.contains("~/.profile"), "{out}");
    assert!(!profile.exists(), "a file cswap made is still there");
    assert!(!env.shims().exists());
    assert!(env.ok(&["shims"]).contains("PATH shims are off"));

    // A login file of the user's gets the line at its end and comes back
    // byte for byte. A link stays a link.
    let dotfiles = env.home().join("dotfiles");
    fs::create_dir_all(&dotfiles).unwrap();
    let mine = "export EDITOR=vi\n# no newline at the end";
    fs::write(dotfiles.join("profile"), mine).unwrap();
    std::os::unix::fs::symlink(dotfiles.join("profile"), &profile).unwrap();
    fs::write(env.home().join(".bash_profile"), ". ~/.profile\n").unwrap();

    let out = env.ok(&["shims", "on", "claude"]);
    assert!(
        out.contains("~/.profile") && out.contains("~/.bash_profile"),
        "{out}"
    );
    assert!(env.shims().join("claude").exists());
    assert!(!env.shims().join("codex").exists());
    let text = fs::read_to_string(&profile).unwrap();
    assert!(text.starts_with(mine) && text.contains("cswap shims off"));

    // Naming another agent later replaces the list.
    env.ok(&["shims", "on", "codex"]);
    assert!(!env.shims().join("claude").exists());
    assert!(env.shims().join("codex").exists());

    env.ok(&["shims", "off"]);
    assert!(fs::symlink_metadata(&profile).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(&profile).unwrap(), format!("{mine}\n"));
    assert_eq!(
        fs::read_to_string(env.home().join(".bash_profile")).unwrap(),
        ". ~/.profile\n"
    );
    assert!(!env.shims().exists());

    assert!(env.fails(&["shims", "on", "nonsense"]).contains("nonsense"));
    assert!(!env.shims().exists());
}

#[test]
fn an_agent_another_program_starts_goes_through_its_shim() {
    let env = Env::new();
    env.add_claude("work", "work@example.com");
    env.ok(&["use", "claude", "work"]);
    env.ok(&["shims", "on"]);
    env.log();

    // A bare `claude`, found on PATH by a program that knows nothing of cswap.
    let out = env.bare("claude", &["--print", "a b"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let log = env.log();
    assert_eq!(log.matches("run: claude").count(), 1, "{log}");
    assert_eq!(args_of(&log), ["--print", "a b"], "{log}");
    assert!(log.contains("CSWAP_ACCOUNT=claude-1\n"), "{log}");

    // cswap's own flag works there too, and so does every other agent.
    let out = env.bare("claude", &["--cswap=0", "-p"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let log = env.log();
    assert_eq!(args_of(&log), ["-p"], "{log}");
    assert!(log.contains("CSWAP_ACCOUNT=claude-0\n"), "{log}");
    let out = env.bare("codex", &["exec", "x"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let log = env.log();
    assert!(log.contains("run: codex") && log.contains("CSWAP_ACCOUNT=codex-0\n"));

    // The agent's exit code is still the caller's.
    let out = env
        .program(env.shims().join("claude"))
        .env("PATH", env.shim_path())
        .env("CSWAP_FAKE_EXIT", "7")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(7));

    // Where they stand, from an environment that has the folder first, and
    // from one that does not.
    let out = env
        .cmd(&["shims"])
        .env("PATH", env.shim_path())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stdout));
    assert!(
        text(&out.stdout).contains("claude runs through cswap from here"),
        "{}",
        text(&out.stdout)
    );
    let out = env.run(&["shims"]);
    assert!(!out.status.success());
    let said = text(&out.stdout);
    assert!(said.contains("comes first on PATH here"), "{said}");
    assert!(said.contains("hc server restart --fresh"), "{said}");
}

#[test]
fn a_wrapper_that_runs_the_shim_again_is_stopped() {
    let env = Env::new();
    env.ok(&["shims", "on", "claude"]);
    // Someone's own `claude` script that runs `claude` from PATH. With the
    // shim first on PATH that is cswap again, and so on for ever.
    fs::write(
        env.home().join("bin/claude"),
        "#!/bin/sh\necho again >> \"$CSWAP_FAKE_LOG\"\nexec claude \"$@\"\n",
    )
    .unwrap();
    let out = env.bare("claude", &["-p"]);
    assert!(!out.status.success());
    let err = text(&out.stderr);
    assert!(err.contains("keeps starting cswap again"), "{err}");
    assert!(err.contains("cswap shims off"), "{err}");
    assert_eq!(env.log().matches("again").count(), 4);
}

#[test]
fn shell_init_puts_the_shims_first_again() {
    let env = Env::new();
    assert!(!env.ok(&["shell-init", "bash"]).contains("shims"));
    env.ok(&["shims", "on"]);
    let bash = env.ok(&["shell-init", "bash"]);
    assert!(bash.contains("claude() { command cswap claude"), "{bash}");
    assert!(env.ok(&["shell-init", "fish"]).contains("set -gx PATH"));

    // A shim covers every shell: a shell whose own list leaves the agent out
    // wraps it all the same, and goes back to its list when the shim goes.
    let settings = env.cswap_home().join("settings.json");
    let mut json: Value = serde_json::from_str(&fs::read_to_string(&settings).unwrap()).unwrap();
    json["shells"] = serde_json::json!({ "zsh": ["codex"] });
    fs::write(&settings, json.to_string()).unwrap();
    env.ok(&["shims", "on", "claude"]);
    let zsh = env.ok(&["shell-init", "zsh"]);
    assert!(zsh.contains("claude()") && zsh.contains("codex()"), "{zsh}");
    env.ok(&["shims", "off"]);
    let zsh = env.ok(&["shell-init", "zsh"]);
    assert!(
        !zsh.contains("claude()") && zsh.contains("codex()"),
        "{zsh}"
    );
    assert!(!zsh.contains("shims"), "{zsh}");
    env.ok(&["shims", "on"]);
    assert!(!env.ok(&["shell-init", "powershell"]).contains("shims"));

    // Sourced after an rc file that put its own folders in front.
    let mut sh = env.program("bash");
    sh.arg("-c")
        .arg(format!("PATH=\"/opt/x:$PATH\"\n{bash}\necho \"$PATH\"\n"));
    let out = sh.env("PATH", "/usr/bin:/bin").output().unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout).trim(),
        format!("{}:/opt/x:/usr/bin:/bin", env.shims().display())
    );
}

#[test]
fn doctor_says_when_herdr_is_here_and_the_shims_are_not() {
    let env = Env::new();
    let gap = "agents that herdr starts by a bare name skip cswap";
    // No herdr: nothing to say.
    assert!(!env.ok(&["doctor"]).contains(gap));

    fs::create_dir_all(env.home().join(".config/herdr-app")).unwrap();
    let out = env.ok(&["doctor"]);
    assert!(out.contains(gap), "{out}");
    assert!(out.contains("cswap shims on"), "{out}");

    // On, but this environment still finds the real agent first.
    env.ok(&["shims", "on", "claude"]);
    let out = env.ok(&["doctor"]);
    assert!(!out.contains(gap), "{out}");
    assert!(
        out.contains("comes before cswap's shim on PATH here"),
        "{out}"
    );

    // On, and first on PATH.
    let out = env
        .cmd(&["doctor"])
        .env("PATH", env.shim_path())
        .output()
        .unwrap();
    let out = text(&out.stdout);
    assert!(
        out.contains("a bare claude reaches cswap from this environment"),
        "{out}"
    );

    // The link was removed by hand.
    fs::remove_file(env.shims().join("claude")).unwrap();
    let out = env.ok(&["doctor"]);
    assert!(out.contains("the shim for claude is missing"), "{out}");
}

/// herdr keeps the `PATH` it started with, so what it starts for a bare
/// `claude` is asked of herdr itself, not read from this environment.
#[test]
fn health_asks_herdr_which_program_it_would_start() {
    let env = Env::new();
    // A stand-in for `hc exec`: it runs the program with herdr's own PATH.
    let hc = env.home().join("bin/hc");
    fs::write(
        &hc,
        "#!/bin/sh\n[ \"$1\" = exec ] || exit 1\nshift 3\nPATH=$(cat \"$HOME/hc-path\") exec \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&hc, fs::Permissions::from_mode(0o755)).unwrap();
    let old = format!("{}:/usr/bin:/bin", env.home().join("bin").display());
    fs::write(env.home().join("hc-path"), &old).unwrap();
    env.ok(&["shims", "on", "claude"]);

    // This environment has the shim first, and herdr still has the old PATH.
    let run = |args: &[&str]| {
        let out = env.cmd(args).env("PATH", env.shim_path()).output().unwrap();
        (out.status.success(), text(&out.stdout))
    };
    let (_, out) = run(&["doctor"]);
    assert!(
        out.contains("a bare claude reaches cswap from this environment"),
        "{out}"
    );
    assert!(out.contains("herdr still starts ~/bin/claude"), "{out}");
    assert!(out.contains("hc server restart --fresh"), "{out}");
    let (ok, out) = run(&["shims"]);
    assert!(
        !ok && out.contains("herdr still starts ~/bin/claude"),
        "{out}"
    );

    // herdr restarted with the new PATH.
    fs::write(env.home().join("hc-path"), env.shim_path()).unwrap();
    let (_, out) = run(&["doctor"]);
    assert!(
        out.contains("herdr starts a bare claude through cswap"),
        "{out}"
    );
    let (ok, out) = run(&["shims"]);
    assert!(
        ok && out.contains("herdr starts a bare claude through cswap"),
        "{out}"
    );
}

/// The fix for a herdr that started without the shims on its PATH: its core
/// is restarted with its own environment and the shims folder put first.
#[test]
fn herdr_is_given_the_shims_without_anything_else_of_this_environment() {
    let env = Env::new();
    let h = env.home();
    // `exec` runs with herdr's PATH, and a fresh restart takes the caller's.
    let hc = h.join("bin/hc");
    fs::write(
        &hc,
        r#"#!/bin/sh
case "$1 $2" in
  "server status") echo '{"pid":4242}' ;;
  "server restart")
    [ "$3" = --fresh ] || exit 1
    printf '%s' "$PATH" > "$HOME/hc-path"
    /usr/bin/env > "$HOME/hc-env" ;;
  exec*) shift 3; PATH=$(cat "$HOME/hc-path") exec "$@" ;;
  *) exit 1 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&hc, fs::Permissions::from_mode(0o755)).unwrap();
    let old = format!("{}:/usr/bin:/bin", h.join("bin").display());
    fs::write(h.join("hc-path"), &old).unwrap();
    fs::create_dir_all(h.join("proc/4242")).unwrap();
    fs::write(
        h.join("proc/4242/environ"),
        format!("HOME={}\0PATH={old}\0CORE=yes\0", h.display()),
    )
    .unwrap();
    env.ok(&["shims", "on", "claude"]);

    let run = |args: &[&str]| {
        let out = env
            .cmd(args)
            .env("PATH", env.shim_path())
            .env("CLAUDE_CONFIG_DIR", "/an/agents/account")
            .output()
            .unwrap();
        (out.status.success(), text(&out.stdout))
    };
    let (ok, out) = run(&["herdr", "path"]);
    assert!(!ok && out.contains("herdr starts ~/bin/claude"), "{out}");
    assert!(out.contains("cswap herdr path --fix"), "{out}");

    let (ok, out) = run(&["herdr", "path", "--fix", "--json"]);
    let done: Value = serde_json::from_str(&out).unwrap();
    assert!(
        ok && done["state"] == "fine" && done["fixed"] == true,
        "{out}"
    );
    assert_eq!(
        fs::read_to_string(h.join("hc-path")).unwrap(),
        format!("{}:{old}", env.shims().display())
    );
    // The core's own environment came along, and this one's account did not.
    let given = fs::read_to_string(h.join("hc-env")).unwrap();
    assert!(given.contains("CORE=yes"), "{given}");
    assert!(!given.contains("CLAUDE_CONFIG_DIR"), "{given}");

    // Nothing is left to do, so nothing is restarted again.
    fs::remove_file(h.join("hc-env")).unwrap();
    let (ok, out) = run(&["herdr", "path", "--fix"]);
    assert!(ok && out.contains("through cswap"), "{out}");
    assert!(!h.join("hc-env").exists());
}

/// What the layout asks by itself: the same fix, when the setting allows it,
/// and never a second restart for a herdr that the first one did not change.
#[test]
fn the_automatic_fix_goes_by_the_setting_and_gives_up_after_a_restart_in_vain() {
    let env = Env::new();
    let h = env.home();
    // A restart takes the caller's PATH, unless herdr is stuck with its own.
    let hc = h.join("bin/hc");
    fs::write(
        &hc,
        r#"#!/bin/sh
case "$1 $2" in
  "server status") echo '{"pid":4242}' ;;
  "server restart")
    echo again >> "$HOME/hc-restarts"
    [ -e "$HOME/hc-stuck" ] || printf '%s' "$PATH" > "$HOME/hc-path" ;;
  exec*) shift 3; PATH=$(cat "$HOME/hc-path") exec "$@" ;;
  *) exit 1 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&hc, fs::Permissions::from_mode(0o755)).unwrap();
    let old = format!("{}:/usr/bin:/bin", h.join("bin").display());
    fs::write(h.join("hc-path"), &old).unwrap();
    fs::create_dir_all(h.join("proc/4242")).unwrap();
    fs::write(
        h.join("proc/4242/environ"),
        format!("HOME={}\0PATH={old}\0", h.display()),
    )
    .unwrap();
    env.ok(&["shims", "on", "claude"]);

    let auto = || {
        let out = env
            .cmd(&["herdr", "path", "--auto", "--json"])
            .env("PATH", env.shim_path())
            .output()
            .unwrap();
        let said: Value = serde_json::from_str(&text(&out.stdout))
            .unwrap_or_else(|_| panic!("{}", text(&out.stderr)));
        (out.status.success(), said)
    };
    let restarts = || {
        fs::read_to_string(h.join("hc-restarts"))
            .map(|s| s.lines().count())
            .unwrap_or(0)
    };
    let set = |on: bool| {
        let file = env.cswap_home().join("settings.json");
        let mut settings: Value =
            serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        settings["herdr_fix_path"] = on.into();
        fs::write(&file, settings.to_string()).unwrap();
    };

    // Switched off, the layout is only told.
    set(false);
    let (ok, said) = auto();
    assert!(
        !ok && said["state"] == "skips" && said["auto"] == false,
        "{said}"
    );
    assert!(said["fixed"] == false && said["gave_up"] == false, "{said}");
    assert_eq!(restarts(), 0);

    // On, which it is unless switched off, herdr is put right, once.
    set(true);
    let (ok, said) = auto();
    assert!(
        ok && said["state"] == "fine" && said["fixed"] == true,
        "{said}"
    );
    let (ok, said) = auto();
    assert!(
        ok && said["state"] == "fine" && said["fixed"] == false,
        "{said}"
    );
    assert_eq!(restarts(), 1);

    // After a reboot herdr skips cswap again, and this time a restart does
    // not change that. It is tried once and then left alone.
    fs::write(h.join("hc-path"), &old).unwrap();
    fs::write(h.join("hc-stuck"), "").unwrap();
    let out = env
        .cmd(&["herdr", "path", "--auto", "--json"])
        .env("PATH", env.shim_path())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        text(&out.stderr).contains("still starts"),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(restarts(), 2);
    for _ in 0..2 {
        let (ok, said) = auto();
        assert!(
            !ok && said["gave_up"] == true && said["fixed"] == false,
            "{said}"
        );
    }
    assert_eq!(restarts(), 2);

    // Asked by hand it is tried again, and once that helps the automatic fix
    // is back for the next time.
    fs::remove_file(h.join("hc-stuck")).unwrap();
    let out = env
        .cmd(&["herdr", "path", "--fix"])
        .env("PATH", env.shim_path())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(restarts(), 3);
    fs::write(h.join("hc-path"), &old).unwrap();
    let (ok, said) = auto();
    assert!(
        ok && said["fixed"] == true && said["gave_up"] == false,
        "{said}"
    );
    assert_eq!(restarts(), 4);
}

#[test]
fn uninstall_undoes_what_cswap_wrote_outside_its_folder() {
    let env = Env::new();
    env.add_claude("work", "work@example.com");
    let bashrc = env.home().join(".bashrc");
    let mine = "alias ll='ls -l'\n";
    fs::write(
        &bashrc,
        format!(
            "{mine}\n# cswap: run the agents through cswap. Choose which in `cswap`, Settings > Shell.\n\
             command -v cswap >/dev/null 2>&1 && eval \"$(cswap shell-init bash)\"\nexport A=1\n"
        ),
    )
    .unwrap();
    env.ok(&["shims", "on"]);
    assert!(env.home().join(".profile").exists());

    // It asks first, and with nobody to ask it does nothing.
    assert!(env.fails(&["uninstall"]).contains("-y"));
    assert!(env.shims().exists());

    let out = env.ok(&["uninstall", "-y"]);
    assert!(
        out.contains("~/.bashrc") && out.contains("~/.profile"),
        "{out}"
    );
    assert!(out.contains("rm -rf ~/.cswap"), "{out}");
    assert!(!env.shims().exists());
    assert!(!env.home().join(".profile").exists());
    assert_eq!(
        fs::read_to_string(&bashrc).unwrap(),
        format!("{mine}export A=1\n")
    );
    // The accounts are the user's to delete.
    assert!(env.account_dir("claude-1").is_dir());
    assert_eq!(env.list().len(), 1);
    // A second run finds nothing left to undo.
    let out = env.ok(&["uninstall", "-y"]);
    assert!(!out.contains("~/.bashrc"), "{out}");
}

#[test]
fn instructions_sync_links_every_installed_agent_and_makes_a_missing_folder() {
    let env = Env::new();
    // Codex is installed and has a folder; Antigravity is installed and has
    // never run, so it has none; Grok is not installed.
    let agy = env.home().join("bin/agy");
    write_executable(&agy, FAKE_AGENT);
    let gemini = env.home().join(".gemini");
    assert!(!gemini.exists());

    let out = env.ok(&["instructions"]);
    assert!(out.contains("cswap instructions sync"), "{out}");

    let out = env.ok(&["instructions", "sync"]);
    assert!(out.contains("Made ~/.cswap/instructions.md"), "{out}");
    assert!(out.contains("made ~/.gemini"), "{out}");
    let main = env.cswap_home().join("instructions.md");
    for file in [".claude/CLAUDE.md", ".codex/AGENTS.md", ".gemini/AGENTS.md"] {
        assert_eq!(
            fs::read_link(env.home().join(file)).unwrap(),
            main,
            "{file}"
        );
    }
    assert_eq!(fs::read_to_string(&main).unwrap(), "# rules\n");
    assert!(!env.home().join(".grok").exists());

    let out = env.ok(&["instructions", "sync"]);
    assert!(out.contains("Nothing to do"), "{out}");
}

// ---------------------------------------------------------- setup and skill

#[cfg(target_os = "linux")]
#[test]
fn usage_service_off_cleans_partial_units_and_dangling_timer_links() {
    let env = Env::new();
    let dir = env.home().join(".config/systemd/user");
    let wants = dir.join("timers.target.wants");
    fs::create_dir_all(&wants).unwrap();
    let timer = dir.join("cswap-usage.timer");
    let service = dir.join("cswap-usage.service");
    let link = wants.join("cswap-usage.timer");
    for units in [true, false] {
        if units {
            fs::write(&timer, "partial").unwrap();
            fs::write(&service, "partial").unwrap();
        }
        std::os::unix::fs::symlink(&timer, &link).unwrap();
        let out = env
            .cmd(&["usage", "service", "off"])
            .env("CSWAP_FAKE_USAGE_STOP", "unknown")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out.stderr));
        assert!(!timer.exists() && !service.exists() && link.symlink_metadata().is_err());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn usage_uninstall_continues_after_scheduler_error() {
    let env = Env::new();
    env.ok(&["setup", "--yes"]);
    let rc = env.home().join(".bashrc");
    assert!(fs::read_to_string(&rc).unwrap().contains("cswap"));
    let out = env
        .cmd(&["uninstall", "-y"])
        .env("CSWAP_FAKE_USAGE_STOP", "error")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("could not fully remove the background usage service"));
    assert!(!fs::read_to_string(rc).unwrap().contains("cswap"));
    assert!(env
        .home()
        .join(".claude/skills/cswap")
        .symlink_metadata()
        .is_err());
    assert!(!env
        .home()
        .join(".config/systemd/user/cswap-usage.timer")
        .exists());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn usage_service_status_and_changes_survive_a_corrupt_history_line() {
    let env = Env::new();
    let dir = env.cswap_home().join("usage/samples/claude-0");
    fs::create_dir_all(&dir).unwrap();
    let time = chrono::Utc::now();
    let sample = serde_json::json!({"t": time, "source": "background", "windows": []});
    fs::write(
        dir.join(format!("{}.jsonl", time.date_naive())),
        format!("not JSON\n{sample}\n"),
    )
    .unwrap();
    for (action, enabled) in [("on", true), ("status", true), ("off", false)] {
        let out = env.ok(&["usage", "service", action, "--json"]);
        let state: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(state["enabled"], enabled, "{out}");
        assert_eq!(state["last_run"], sample["t"], "{out}");
        assert!(state["history_warning"]
            .as_str()
            .unwrap()
            .contains("1 invalid quota sample"));
    }
}

#[test]
fn usage_cli_executables_are_ready_after_parallel_fixture_creation() {
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                for _ in 0..4 {
                    let env = Env::new();
                    env.add_claude("work", "work@example.com");
                }
            });
        }
    });
}

#[test]
fn setup_yes_wires_the_shell_links_the_skill_and_uninstall_undoes_it() {
    let env = Env::new();
    // No herdr here, so shims are offered but not recommended.
    let out = env.ok(&["setup", "--yes"]);
    let rc = env.home().join(".bashrc");
    let text = fs::read_to_string(&rc).unwrap();
    assert!(text.contains("cswap shell-init bash"), "{text}");
    assert!(!env.cswap_home().join("shims").exists(), "{out}");
    let claude = env.home().join(".claude/skills/cswap");
    let agents = env.home().join(".agents/skills/cswap");
    for link in [&claude, &agents] {
        assert_eq!(
            fs::read_link(link).unwrap(),
            env.cswap_home().join("skills/cswap"),
            "{out}"
        );
    }
    assert!(claude.join("SKILL.md").is_file());
    // Antigravity and Grok are missing and were offered, not installed.
    assert!(out.contains("antigravity.google/cli/install.sh"), "{out}");
    assert!(out.contains("cswap uninstall"), "{out}");
    assert!(
        out.contains("cswap                   open the dashboard"),
        "{out}"
    );

    let service: Value =
        serde_json::from_str(&env.ok(&["usage", "service", "status", "--json"])).unwrap();
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        assert_eq!(service["enabled"], true);
    }

    // A second run has nothing to change.
    let again = env.ok(&["setup", "--server"]);
    assert!(again.contains("Nothing needed changing"), "{again}");
    assert!(!again.contains("open the dashboard"), "{again}");

    env.ok(&["uninstall", "-y"]);
    let service: Value =
        serde_json::from_str(&env.ok(&["usage", "service", "status", "--json"])).unwrap();
    assert_eq!(service["installed"], false);
    assert_eq!(service["enabled"], false);
    assert!(!fs::read_to_string(&rc).unwrap().contains("cswap"));
    assert!(fs::symlink_metadata(&claude).is_err());
    assert!(fs::symlink_metadata(&agents).is_err());
    // Without a terminal and without --yes, setup changes nothing.
    assert!(env.fails(&["setup"]).contains("--yes"));
}

#[test]
fn install_agent_runs_the_installer_shown_and_checks_the_version() {
    let env = Env::new();
    // A stand-in for xAI's installer: it drops a `grok` that knows its version.
    let grok = env.home().join("bin/grok");
    let installer = format!(
        "printf '#!/bin/sh\\necho \"grok 9.9.9\"\\n' > {g} && chmod +x {g}",
        g = grok.display()
    );
    let listed = env.ok(&["install-agent"]);
    assert!(listed.contains("x.ai/cli/unified/install.sh"), "{listed}");

    // Asked without a terminal and without -y: nothing runs.
    let out = env
        .cmd(&["install-agent", "grok"])
        .env("CSWAP_INSTALL_GROK", &installer)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(!grok.exists());

    let out = env
        .cmd(&["install-agent", "grok", "--yes"])
        .env("CSWAP_INSTALL_GROK", &installer)
        .output()
        .unwrap();
    let stdout = text(&out.stdout);
    assert!(out.status.success(), "{stdout}{}", text(&out.stderr));
    assert!(
        stdout.contains(&installer),
        "the command is shown: {stdout}"
    );
    assert!(
        stdout.contains("Grok Build is ready: grok 9.9.9"),
        "{stdout}"
    );

    // Installed now, so the plan is its own update command.
    assert!(env.ok(&["install-agent"]).contains("grok update"));
}

#[test]
fn setup_agents_without_yes_asks_and_install_sh_validates_flags() {
    let env = Env::new();
    let count_file = env.home().join("install-count");
    let installer = format!(
        "echo run >> {c} && printf '#!/bin/sh\\necho \"grok 9.9.9\"\\n' > {g} && chmod +x {g}",
        c = count_file.display(),
        g = env.home().join("bin/grok").display()
    );
    // Without --yes and without a terminal, `--agents grok` must refuse and run nothing.
    let out = env
        .cmd(&["setup", "--agents", "grok"])
        .env("CSWAP_INSTALL_GROK", &installer)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(!count_file.exists());

    // Duplicate agent names in `--agents` run the installer only once.
    let out = env
        .cmd(&["setup", "--yes", "--no-shell", "--agents", "grok,grok"])
        .env("CSWAP_INSTALL_GROK", &installer)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
    assert_eq!(fs::read_to_string(&count_file).unwrap().lines().count(), 1);

    // `install.sh` rejects `--agents` / `--dir` without values cleanly.
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("install.sh");
    for flag in ["--agents", "--dir"] {
        let out = Command::new("bash")
            .arg(&script)
            .arg(flag)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{flag} should fail without a value");
        let err = text(&out.stderr);
        assert!(err.contains("needs a"), "{flag}: {err}");
        assert!(!err.contains("unbound variable"), "{flag}: {err}");
    }
}

fn usage_json(env: &Env, by: &str) -> Value {
    let report = env.ok(&["usage", "report", "--days", "365", "--by", by, "--json"]);
    serde_json::from_str(&report).unwrap()
}

#[test]
fn usage_prices_a_model_from_models_dev_and_values_it_again_when_that_changes() {
    let env = Env::new();
    let claude = env.home().join(".claude/projects/proj-a");
    fs::create_dir_all(&claude).unwrap();
    let date = chrono::Utc::now().date_naive();
    let event = |id: &str, model: &str| {
        serde_json::json!({
            "type":"assistant", "sessionId":"session", "requestId":id, "cwd":"/work",
            "timestamp":format!("{date}T00:00:01Z"),
            "message":{"id":id,"model":model,"usage":{"input_tokens":1_000_000,"output_tokens":0}}
        })
    };
    let lines = [
        event("a", "claude-next-9"),
        event("b", "claude-mystery-1"),
        event("c", "claude-opus-5-5"),
    ];
    fs::write(
        claude.join("session.jsonl"),
        lines.map(|line| format!("{line}\n")).concat(),
    )
    .unwrap();
    let unpriced = usage_json(&env, "model")["totals"].clone();
    assert_eq!(
        unpriced["unpriced_models"],
        serde_json::json!(["claude-mystery-1", "claude-next-9"])
    );
    assert_eq!(unpriced["priced_dollars"], 4.0);

    // As a download saves it. The ledger values the same log again.
    let usage = env.cswap_home().join("usage");
    let save = |input: f64| {
        let catalog = serde_json::json!({
            "format":1, "fetched_at":format!("{date}T00:00:00Z"),
            "providers":{"anthropic":{"claude-next-9":{
                "name":"Claude Next 9",
                "price":{"base":{"rates":{"input":input,"output":20.0}}}
            }}}
        });
        fs::write(usage.join("models-dev.json"), catalog.to_string()).unwrap();
    };
    for input in [3.0, 2.0] {
        save(input);
        let totals = usage_json(&env, "model")["totals"].clone();
        assert_eq!(totals["priced_dollars"], 4.0 + input);
        assert_eq!(
            totals["unpriced_models"],
            serde_json::json!(["claude-mystery-1"])
        );
        assert_eq!(
            totals["models_dev_models"],
            serde_json::json!(["claude-next-9"])
        );
    }
    // The JSON has the split in each total, and the kinds add up to it.
    let totals = usage_json(&env, "model")["totals"].clone();
    let kinds = &totals["by_kind"];
    assert_eq!(kinds["input"]["tokens"], 3_000_000);
    assert_eq!(kinds["input"]["priced_dollars"], totals["priced_dollars"]);
    assert_eq!(kinds["input"]["dollars"], Value::Null);
    assert_eq!(kinds["output"]["dollars"], 0.0);
    let text = env.ok(&["usage", "report"]);
    assert!(
        text.contains("3000000 tokens     $6.00 priced   100.0%  new input"),
        "{text}"
    );
    assert!(
        text.contains("Priced from models.dev: claude-next-9"),
        "{text}"
    );

    let now = chrono::Utc::now();
    let state = serde_json::json!({
        "failure":{"times":1,"at":now,"error":"no network"},
        "unknown":{"claude-mystery-1":{"first_miss":now,"misses":2,"last_try":now}}
    });
    fs::write(usage.join("models-dev-state.json"), state.to_string()).unwrap();
    let prices: Value = serde_json::from_str(&env.ok(&["usage", "prices", "--json"])).unwrap();
    let models = prices["models"].as_array().unwrap();
    let shown: Vec<_> = models
        .iter()
        .map(|m| (m["model"].as_str().unwrap(), m["source"].as_str().unwrap()))
        .collect();
    assert_eq!(
        shown,
        [
            ("claude-next-9", "models.dev"),
            ("claude-opus-5-5", "bundled")
        ]
    );
    let unknown = &prices["unknown"][0];
    assert_eq!(unknown["model"], "claude-mystery-1");
    assert_eq!(unknown["misses"], 2);
    assert_eq!(unknown["search"], "waiting");
    let next: chrono::DateTime<chrono::Utc> =
        unknown["next_search"].as_str().unwrap().parse().unwrap();
    assert_eq!(next, now + chrono::TimeDelta::hours(6));
    assert_eq!(prices["sources"]["failure"]["error"], "no network");

    let text = env.ok(&["usage", "prices"]);
    assert!(
        text.contains("claude-mystery-1  not on models.dev in 2 searches"),
        "{text}"
    );
    assert!(
        text.contains("models.dev could not be read just now: no network."),
        "{text}"
    );
    let all = env.ok(&["usage", "prices", "--all"]);
    assert!(
        all.contains("gemini-4-neon ") && !text.contains("gemini-4-neon "),
        "{all}"
    );
    // Automatic downloads are off here, so no next try or search is named.
    assert!(
        text.contains("Automatic price downloads are off."),
        "{text}"
    );
    assert!(
        !text.contains("ext try") && !text.contains("next search"),
        "{text}"
    );
}

#[test]
fn usage_prices_downloads_by_flag_or_by_the_older_subcommand() {
    let env = Env::new();
    let saved = || {
        fs::read_dir(env.cswap_home().join("usage"))
            .into_iter()
            .flatten()
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.contains("price") || name.contains("models-dev"))
            .collect::<Vec<_>>()
    };
    for args in [
        &["usage", "prices", "--refresh"][..],
        &["usage", "prices", "update"],
    ] {
        let refused = env.run(args);
        assert_eq!(refused.status.code(), Some(1), "{args:?}");
        let error = String::from_utf8_lossy(&refused.stderr).into_owned();
        assert!(error.contains("CSWAP_OFFLINE"), "{args:?}\n{error}");
        // Nothing was tried, so nothing is put off.
        assert_eq!(saved(), Vec::<String>::new(), "{args:?}");
    }
    for args in [
        &["usage", "prices", "--json", "update"][..],
        &["usage", "prices", "--refresh", "update"],
        &["usage", "prices", "update", "--unpriced=x"],
        &["usage", "prices", "update", "--directory=/tmp"],
    ] {
        assert_eq!(env.run(args).status.code(), Some(2), "{args:?}");
    }
    env.ok(&["usage", "prices", "update", "--help"]);
}

#[test]
fn usage_incremental_and_full_scans_agree_after_log_changes() {
    use std::io::Write;
    use std::os::unix::fs::symlink;
    let env = Env::new();
    let claude = env.home().join(".claude/projects/proj-a");
    let codex = env.home().join(".codex/sessions/fixture");
    let ledger = env.cswap_home().join("usage/ledger.json");
    let date = chrono::Utc::now().date_naive();
    let log = claude.join("session.jsonl");
    let subagents = claude.join("session/subagents");
    fs::create_dir_all(&subagents).unwrap();
    fs::create_dir_all(&codex).unwrap();
    let account = env.account_dir("claude-1");
    fs::create_dir_all(account.join("config_dir")).unwrap();
    fs::write(account.join("settings.json"), r#"{"label":"work"}"#).unwrap();
    symlink(
        env.home().join(".claude/projects"),
        account.join("config_dir/projects"),
    )
    .unwrap();
    let claude_event = |id: &str, output: u64, second| {
        serde_json::json!({
            "type":"assistant", "sessionId":"session", "requestId":"request", "cwd":"/work",
            "timestamp":format!("{date}T00:00:{second:02}Z"),
            "message":{"id":id,"model":"claude-opus-5-5","usage":{
                "input_tokens":10,"output_tokens":output,"cache_read_input_tokens":30,
                "cache_creation":{"ephemeral_5m_input_tokens":40,"ephemeral_1h_input_tokens":50},
                "speed":"fast"
            }}
        })
    };
    let initial = claude_event("message-1", 2, 1);
    let helper = claude_event("helper", 1, 1);
    // The two files share a message ID, and the parent's next version of
    // message-1 arrives after this distinct message.
    fs::write(&log, format!("{initial}\n{helper}\n")).unwrap();
    fs::write(subagents.join("agent-1.jsonl"), format!("{helper}\n")).unwrap();

    let rollout = codex.join("rollout-fixture.jsonl");
    let codex_count = |second, input, output, cached| {
        serde_json::json!({
            "type":"event_msg","timestamp":format!("{date}T00:00:{second:02}Z"),"payload":{
                "type":"token_count","info":{
                    "total_token_usage":{"input_tokens":input,"output_tokens":output,"cached_input_tokens":cached},
                    "last_token_usage":{"input_tokens":100,"output_tokens":50,"cached_input_tokens":20}
                }
            }
        })
    };
    let meta = serde_json::json!({"type":"session_meta","payload":{"id":"code","cwd":"/work"}});
    let context = serde_json::json!({"type":"turn_context","payload":{"model":"gpt-6.2-sol"}});
    let count = codex_count(1, 100, 50, 20);
    fs::write(&rollout, format!("{meta}\n{context}\n{count}\n")).unwrap();
    fs::create_dir_all(ledger.parent().unwrap()).unwrap();
    fs::write(&ledger, r#"{"version":1,"files":[],"daily":[]}"#).unwrap();
    let first = usage_json(&env, "agent");
    assert_eq!(first["totals"]["total_tokens"], 413);
    let first_state = fs::metadata(&ledger).unwrap();
    assert!(fs::read(&ledger)
        .unwrap()
        .starts_with(b"cswap usage ledger 4\n"));
    assert_eq!(first, usage_json(&env, "agent"));
    assert_eq!(
        first_state.modified().unwrap(),
        fs::metadata(&ledger).unwrap().modified().unwrap()
    );

    let updated = claude_event("message-1", 4, 2).to_string();
    let middle = updated.len() / 2;
    let mut app = fs::OpenOptions::new().append(true).open(&log).unwrap();
    app.write_all(&updated.as_bytes()[..middle]).unwrap();
    assert_eq!(first, usage_json(&env, "agent"));
    app.write_all(&updated.as_bytes()[middle..]).unwrap();
    writeln!(app).unwrap();
    let new_context = serde_json::json!({"type":"turn_context","payload":{
        "model":"gpt-6.2-astra","service_tier":"priority"
    }});
    let repeated = codex_count(2, 100, 50, 20);
    let second = codex_count(3, 160, 90, 45);
    let mut app = fs::OpenOptions::new().append(true).open(&rollout).unwrap();
    writeln!(app, "{repeated}\n{new_context}\n{second}").unwrap();
    let incremental = usage_json(&env, "agent");
    assert_eq!(incremental["totals"]["total_tokens"], 515);
    assert_eq!(incremental["totals"]["tokens"]["cache_read"], 105);
    env.ok(&["usage", "scan"]);
    assert_eq!(incremental, usage_json(&env, "agent"));

    // Archive a rollout, replace a file with the same size, and truncate
    // another. All three operations must remove the obsolete contribution.
    let archive = env.home().join(".codex/archived_sessions");
    fs::create_dir_all(&archive).unwrap();
    fs::rename(&rollout, archive.join(rollout.file_name().unwrap())).unwrap();
    fs::write(&log, format!("{initial}\n")).unwrap();
    let new_helper = claude_event("helper", 9, 1);
    let replacement = subagents.join("replacement");
    fs::write(&replacement, format!("{new_helper}\n")).unwrap();
    fs::rename(&replacement, subagents.join("agent-1.jsonl")).unwrap();
    let mut app = fs::OpenOptions::new().append(true).open(&log).unwrap();
    writeln!(app, r#"{{"type":"assistant","message":{{"usage":bad}}}}"#).unwrap();
    let incremental = usage_json(&env, "account");
    assert_eq!(incremental["skipped_records"], 1);
    assert_eq!(incremental["totals"]["total_tokens"], 521);
    assert!(incremental["rows"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["label"] == "claude (account unknown)"));
    env.ok(&["usage", "scan"]);
    assert_eq!(incremental, usage_json(&env, "account"));
    assert_eq!(incremental["activity"].as_array().unwrap().len(), 365);
    assert_eq!(incremental["streaks"]["current"], 1);
    assert_eq!(incremental["busiest_day"]["tokens"], 521);
}

#[test]
fn usage_reports_account_evidence_and_matches_grok_request_sizes() {
    use std::os::unix::fs::symlink;
    let env = Env::new();
    let date = chrono::Utc::now().date_naive();
    let grok = env.home().join(".grok");
    let usage = grok.join("sessions/%2Fwork/grok-session");
    fs::create_dir_all(&usage).unwrap();
    let usage_data = serde_json::json!({
        "sessionId":"grok-session","turns":[{
            "turnNumber":1,"endedAt":format!("{date}T00:00:03Z"),
            "primaryModelId":"grok-4.7-build","modelCalls":2,
            "modelUsage":{"grok-4.7-build":{"inputTokens":400000,"modelCalls":2}}
        }]
    });
    fs::write(usage.join("usage.json"), usage_data.to_string()).unwrap();
    let grok_profile = env.account_dir("grok-1");
    fs::create_dir_all(grok_profile.join("config_dir/logs")).unwrap();
    fs::write(grok_profile.join("settings.json"), r#"{"label":"work"}"#).unwrap();
    symlink(
        grok.join("sessions"),
        grok_profile.join("config_dir/sessions"),
    )
    .unwrap();
    let call = |second, count| {
        serde_json::json!({
            "src":"shell","msg":"shell.turn.inference_done","ts":format!("{date}T00:00:{second:02}Z"),
            "sid":"grok-session","ctx":{"prompt_tokens":count}
        })
    };
    let log = grok_profile.join("config_dir/logs/unified.jsonl");
    fs::write(log, format!("{}\n{}\n", call(1, 300000), call(2, 100000))).unwrap();

    let agy = env.home().join(".gemini/antigravity-cli");
    let agy_profile = env.account_dir("agy-1");
    let agy_config = agy_profile.join("config_dir/antigravity-cli");
    fs::create_dir_all(agy_config.join("cache")).unwrap();
    fs::write(agy_profile.join("settings.json"), r#"{"label":"work"}"#).unwrap();
    let transcript = serde_json::json!({
        "type":"PLANNER_RESPONSE","model":"gemini-4-neon-high","step_index":1,
        "created_at":format!("{date}T00:00:01Z"),"input_tokens":100,"output_tokens":100,
        "cache_read_tokens":300
    });
    let agy_other = serde_json::json!({
        "type":"PLANNER_RESPONSE","model":"unknown-model","step_index":1,
        "created_at":format!("{date}T00:00:01Z"),"input_tokens":100,"output_tokens":100
    });
    for (id, row) in [("agy-session", transcript), ("agy-other", agy_other)] {
        let dir = agy.join("brain").join(id).join(".system_generated/logs");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("transcript.jsonl"), format!("{row}\n")).unwrap();
    }
    symlink(agy.join("brain"), agy_config.join("brain")).unwrap();
    fs::write(agy_config.join("cache/conversation_metadata.json"),
        r#"{"conversations":{"agy-session":{"summary":{"WorkspaceURIs":["file:///work%20here"]}}}}"#).unwrap();

    let usage_dir = env.cswap_home().join("usage");
    fs::create_dir_all(&usage_dir).unwrap();
    let where_seen = serde_json::json!({
        "agent":"grok","session_id":"grok-session","account":"grok-1",
        "space":"Design","tab":"Tools","first_seen":1,"last_seen":2
    });
    fs::write(usage_dir.join("spaces.jsonl"), format!("{where_seen}\n")).unwrap();
    let report = usage_json(&env, "account");
    let rows = report["rows"].as_array().unwrap();
    assert_eq!(rows[0]["label"], "grok-1");
    assert_eq!(rows[0]["dollars"], 1.4);
    assert_eq!(rows[1]["label"], "agy (account unknown)");
    assert_eq!(rows[1]["total_tokens"], 700);
    assert_eq!(rows.len(), 2);
    assert_eq!(report["totals"]["dollars"], Value::Null);
    assert_eq!(report["totals"]["unpriced_models"][0], "unknown-model");
    assert_eq!(
        usage_json(&env, "project")["rows"][1]["label"],
        "/work here"
    );
    assert_eq!(usage_json(&env, "space")["rows"][0]["label"], "Design");
    // New herdr evidence applies to saved requests without changing the logs.
    let mut new_place = where_seen.clone();
    new_place["space"] = "Engineering".into();
    new_place["first_seen"] = 3.into();
    new_place["last_seen"] = 4.into();
    fs::write(
        usage_dir.join("spaces.jsonl"),
        format!("{where_seen}\n{new_place}\n"),
    )
    .unwrap();
    let moved = usage_json(&env, "space");
    assert_eq!(moved["rows"][0]["label"], "Engineering");
    env.ok(&["usage", "scan"]);
    assert_eq!(moved, usage_json(&env, "space"));

    assert!(env
        .fails(&["usage", "report", "--days", "3", "--since", "2026-01-01"])
        .contains("cannot be used"));
    assert!(env.ok(&["usage", "-h"]).contains("report"));
}

fn usage_fixture(path: &Path, records: &[Value]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut body = String::new();
    for record in records {
        body.push_str(&record.to_string());
        body.push('\n');
    }
    fs::write(path, body).unwrap();
}

fn usage_claude(id: &str, timestamp: &str, output: Value) -> Value {
    serde_json::json!({
        "type":"assistant", "sessionId":"parent", "requestId":id,
        "timestamp":timestamp,
        "message":{"id":id,"model":"claude-opus-5-5","usage":{"output_tokens":output}}
    })
}

fn usage_sighting(id: &str, account: &str, space: &str, first: i64, last: i64) -> Value {
    serde_json::json!({
        "agent":"claude", "session_id":id, "account":account,
        "space":space, "first_seen":first, "last_seen":last
    })
}

fn usage_today() -> String {
    format!(
        "{}T12:00:00Z",
        chrono::Utc::now().date_naive().pred_opt().unwrap()
    )
}

#[test]
fn usage_rebuilds_bad_manifests_and_keeps_readable_sightings() {
    let env = Env::new();
    let log = env.home().join(".claude/projects/proj-a/parent.jsonl");
    usage_fixture(&log, &[usage_claude("message", &usage_today(), 71.into())]);
    let usage = env.cswap_home().join("usage");
    fs::create_dir_all(&usage).unwrap();
    let where_seen = usage_sighting("parent", "claude-0", "Dev", 1, 2);
    fs::write(
        usage.join("spaces.jsonl"),
        format!("[broken]\n{where_seen}\n{{interrupted"),
    )
    .unwrap();
    for name in ["herdr-saved.json", "herdr-saved.prev.json"] {
        fs::write(env.cswap_home().join(name), "{broken").unwrap();
    }
    let manifest = usage.join("ledger.json");
    let corrupt = || {
        let mut bytes = b"cswap usage ledger 4\n".to_vec();
        bytes.extend_from_slice(&999u64.to_le_bytes());
        bytes.extend_from_slice(b"truncated");
        fs::write(&manifest, bytes).unwrap();
    };
    corrupt();
    let scan = env.run(&["usage", "scan", "--force"]);
    assert!(scan.status.success(), "{}", text(&scan.stderr));
    for file in [
        "ledger.json",
        "spaces.jsonl",
        "herdr-saved.json",
        "herdr-saved.prev.json",
    ] {
        assert!(
            text(&scan.stderr).contains(file),
            "missing diagnostic for {file}"
        );
    }
    assert!(text(&scan.stdout).contains("Scanned 1 files"));

    corrupt();
    let report = env.run(&[
        "usage", "report", "--days", "365", "--by", "space", "--json",
    ]);
    assert!(report.status.success(), "{}", text(&report.stderr));
    assert!(text(&report.stderr).contains("ledger.json"));
    let report: Value = serde_json::from_slice(&report.stdout).unwrap();
    assert_eq!(report["totals"]["total_tokens"], 71);
    assert_eq!(report["rows"][0]["label"], "Dev");
    assert_eq!(usage_json(&env, "space"), report);
}

#[test]
fn usage_repairs_missing_truncated_and_corrupt_request_shards() {
    let env = Env::new();
    let log = env.home().join(".claude/projects/proj-a/parent.jsonl");
    let row = usage_claude("first", &usage_today(), 41.into());
    usage_fixture(&log, std::slice::from_ref(&row));
    let blocks = env.cswap_home().join("usage/request-blocks");
    assert_eq!(usage_json(&env, "model")["totals"]["total_tokens"], 41);
    let shard = fs::read_dir(blocks)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let original = fs::read(&shard).unwrap();
    fs::remove_file(&shard).unwrap();
    assert_eq!(usage_json(&env, "model")["totals"]["total_tokens"], 41);
    assert_eq!(fs::read(&shard).unwrap(), original);
    fs::write(&shard, &original[..original.len() / 2]).unwrap();
    assert_eq!(usage_json(&env, "model")["totals"]["total_tokens"], 41);
    assert_eq!(fs::read(&shard).unwrap(), original);

    let mut corrupt = original.clone();
    corrupt[0] ^= 1;
    fs::write(&shard, &corrupt).unwrap();
    usage_fixture(
        &log,
        &[row, usage_claude("second", &usage_today(), 13.into())],
    );
    let report = env.run(&["usage", "report", "--by", "model", "--json"]);
    assert!(report.status.success(), "{}", text(&report.stderr));
    assert!(text(&report.stderr).contains("checksum mismatch"));
    let report: Value = serde_json::from_slice(&report.stdout).unwrap();
    assert_eq!(report["totals"]["total_tokens"], 54);
}

#[test]
fn usage_discovers_workflow_subagents_and_places_them_in_the_parent_space() {
    let env = Env::new();
    let nested = env
        .home()
        .join(".claude/projects/proj-a/parent/subagents/workflows/w1/agent-x.jsonl");
    let mut event = usage_claude("nested", &usage_today(), 70.into());
    event["sessionId"] = "child".into();
    usage_fixture(&nested, &[event]);
    usage_fixture(
        &env.cswap_home().join("usage/spaces.jsonl"),
        &[usage_sighting("parent", "claude-0", "Dev", 1, 1)],
    );
    let report = usage_json(&env, "space");
    assert_eq!(report["rows"][0]["label"], "Dev");
    assert_eq!(report["rows"][0]["total_tokens"], 70);
}

#[test]
fn usage_keeps_claude_charges_over_zero_copies_in_and_across_files() {
    let env = Env::new();
    let path = env.home().join(".claude/projects/proj-a/parent/subagents");
    let today = usage_today();
    let zero = usage_claude("message", &today, 0.into());
    usage_fixture(
        &path.join("agent-a.jsonl"),
        &[
            usage_claude("message", &today, 55.into()),
            usage_claude("other", &today, 17.into()),
            zero.clone(),
        ],
    );
    usage_fixture(&path.join("agent-z.jsonl"), &[zero]);
    assert_eq!(usage_json(&env, "agent")["totals"]["total_tokens"], 72);
}

#[test]
fn usage_uses_direct_account_evidence_and_attributes_entire_sighted_conversations() {
    use std::os::unix::fs::symlink;
    let env = Env::new();
    let today = usage_today();
    let now = chrono::DateTime::parse_from_rfc3339(&today)
        .unwrap()
        .timestamp();
    let log = env.home().join(".claude/projects/proj-a/shared.jsonl");
    let profile = env.account_dir("claude-1");
    fs::create_dir_all(profile.join("config_dir/projects/private")).unwrap();
    fs::write(profile.join("settings.json"), r#"{"label":"work"}"#).unwrap();
    // Share the native project tree with a managed profile so its account is
    // unknown without a sighting, while the profile's private file is direct.
    let private = profile.join("config_dir/projects/private/private.jsonl");
    let shared_profile = env.account_dir("claude-2");
    fs::create_dir_all(shared_profile.join("config_dir")).unwrap();
    fs::write(
        shared_profile.join("settings.json"),
        r#"{"label":"shared"}"#,
    )
    .unwrap();
    symlink(
        env.home().join(".claude/projects"),
        shared_profile.join("config_dir/projects"),
    )
    .unwrap();
    usage_fixture(
        &log,
        &[
            usage_claude("before", &today, 18.into()),
            usage_claude(
                "inside",
                &chrono::DateTime::from_timestamp(now + 60, 0)
                    .unwrap()
                    .to_rfc3339(),
                29.into(),
            ),
        ],
    );
    let mut direct = usage_claude("direct", &today, 40.into());
    direct["sessionId"] = "private".into();
    usage_fixture(&private, &[direct]);
    usage_fixture(
        &env.cswap_home().join("usage/spaces.jsonl"),
        &[
            usage_sighting("parent", "claude-2", "Shared", now + 50, now + 70),
            usage_sighting("private", "claude-2", "Shared", now - 10, now + 10),
        ],
    );
    let totals = |report: Value| {
        report["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["label"].as_str().unwrap().to_owned(),
                    r["total_tokens"].as_u64().unwrap(),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    assert_eq!(
        totals(usage_json(&env, "account")),
        [("claude-1".into(), 40), ("claude-2".into(), 47)].into()
    );

    // The previous save is older than the usage journal. Add its owner to
    // the warm ledger: the request at now precedes the switch midpoint,
    // while the one at now + 60 follows it.
    fs::write(
        env.cswap_home().join("herdr-saved.prev.json"),
        serde_json::json!({
            "saved_at": now - 10,
            "terminals": [{"agent":"claude","account":"claude-1","session":"parent"}]
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        totals(usage_json(&env, "account")),
        [("claude-1".into(), 58), ("claude-2".into(), 29)].into()
    );
    // Rotating the backup does not erase evidence already recovered from it.
    fs::write(
        env.cswap_home().join("herdr-saved.prev.json"),
        serde_json::json!({"saved_at": now + 100, "terminals": []}).to_string(),
    )
    .unwrap();
    assert_eq!(
        totals(usage_json(&env, "account")),
        [("claude-1".into(), 58), ("claude-2".into(), 29)].into()
    );
}

#[test]
fn usage_attributes_shared_antigravity_brain_by_conversation_sightings() {
    use std::os::unix::fs::symlink;

    let env = Env::new();
    let date = chrono::DateTime::parse_from_rfc3339(&usage_today()).unwrap();
    let brain = env.home().join(".gemini/antigravity-cli/brain");
    for key in ["agy-1", "agy-2"] {
        let account = env.account_dir(key);
        let cfg = account.join("config_dir/antigravity-cli");
        fs::create_dir_all(cfg.join("cache")).unwrap();
        fs::write(account.join("settings.json"), "{}").unwrap();
        symlink(&brain, cfg.join("brain")).unwrap();
        fs::write(
            cfg.join("cache/conversation_metadata.json"),
            r#"{"conversations":{"unseen":{"summary":{"WorkspaceURIs":["file:///project"]}}}}"#,
        )
        .unwrap();
    }
    let transcript = |session: &str, points: &[(i64, u64)]| {
        let events: Vec<_> = points
            .iter()
            .enumerate()
            .map(|(step, &(offset, tokens))| {
                serde_json::json!({
                    "type": "PLANNER_RESPONSE", "step_index": step,
                    "created_at": (date + chrono::Duration::seconds(offset)).to_rfc3339(),
                    "model": "gemini-3.8-flash-high", "input_tokens": tokens,
                })
            })
            .collect();
        usage_fixture(
            &brain
                .join(session)
                .join(".system_generated/logs/transcript.jsonl"),
            &events,
        );
    };
    transcript("switched", &[(0, 10), (60, 20), (180, 40)]);
    transcript("archive-only", &[(0, 7)]);
    transcript("unseen", &[(0, 13)]);
    let totals = |report: Value| {
        report["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                (
                    row["label"].as_str().unwrap().to_owned(),
                    row["total_tokens"].as_u64().unwrap(),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    assert_eq!(
        totals(usage_json(&env, "account")),
        [("agy (account unknown)".to_owned(), 90)].into(),
    );

    let saved = env.cswap_home().join("herdr-saved.prev.json");
    fs::write(
        &saved,
        serde_json::json!({
            "saved_at": date.timestamp() + 20,
            "terminals": [
                {"agent":"agy", "account":"agy-1", "session":"switched"},
                {"agent":"agy", "account":"agy-2", "session":"archive-only"},
            ]
        })
        .to_string(),
    )
    .unwrap();
    usage_fixture(
        &env.cswap_home().join("usage/spaces.jsonl"),
        &[serde_json::json!({
            "agent":"agy", "account":"agy-2", "session_id":"switched",
            "account_only": true,
            "first_seen": date.timestamp() + 100, "last_seen": date.timestamp() + 100,
        })],
    );
    let expected = [
        ("agy-1".to_owned(), 10),
        ("agy-2".to_owned(), 67),
        ("agy (account unknown)".to_owned(), 13),
    ]
    .into();
    assert_eq!(totals(usage_json(&env, "account")), expected);
    fs::write(saved, r#"{"saved_at":0,"terminals":[]}"#).unwrap();
    assert_eq!(totals(usage_json(&env, "account")), expected);
}

#[test]
fn usage_skips_malformed_payloads_and_continues_other_records() {
    let env = Env::new();
    let now = usage_today();
    usage_fixture(
        &env.home().join(".claude/projects/proj-a/test.jsonl"),
        &[
            usage_claude("malformed", &now, Value::Null),
            usage_claude("fine", &now, 15.into()),
        ],
    );
    let count = |input, cached, last_cached| {
        serde_json::json!({
            "type":"event_msg", "timestamp":now, "payload":{
                "type":"token_count", "info":{
                    "total_token_usage":{"input_tokens":input,"output_tokens":100,"cached_input_tokens":cached},
                    "last_token_usage":{"input_tokens":input,"output_tokens":100,"cached_input_tokens":last_cached}
                }
            }
        })
    };
    usage_fixture(
        &env.home().join(".codex/sessions/rollout-bad-counter.jsonl"),
        &[
            serde_json::json!({"type":"session_meta","payload":{"id":"counter","model":"gpt-6.2-sol"}}),
            count(1000, 800, 800),
            count(1200, 0, 200), // The new subtotal cannot establish a reset.
            count(1300, 10, 10), // Only the delta following the bad record is used.
        ],
    );
    let report = usage_json(&env, "agent");
    assert_eq!(report["skipped_records"], 2);
    assert_eq!(report["totals"]["total_tokens"], 1215);
    env.ok(&["usage", "scan"]);
    assert_eq!(report, usage_json(&env, "agent"));
}

#[test]
fn usage_prices_grok_separately_from_partial_log_account_evidence() {
    use std::os::unix::fs::symlink;
    let env = Env::new();
    let ts = usage_today();
    let grok = env.home().join(".grok");
    let shared = env.home().join("redirected-grok-logs");
    fs::create_dir_all(&shared).unwrap();
    fs::create_dir_all(&grok).unwrap();
    symlink(&shared, grok.join("logs")).unwrap();
    let event = serde_json::json!({
        "src":"shell","msg":"shell.turn.inference_done","ts":ts,"sid":"thread",
        "ctx":{"prompt_tokens":100}
    });
    usage_fixture(&shared.join("unified.jsonl"), &[event]);
    let usage = grok.join("sessions/%2Fwork/thread/usage.json");
    fs::create_dir_all(usage.parent().unwrap()).unwrap();
    fs::write(
        usage,
        serde_json::json!({
            "sessionId":"thread","turns":[{
                "turnNumber":1,"endedAt":ts,"modelCalls":2,
                "modelUsage":{
                    "grok-4.7-build":{"inputTokens":400000,"modelCalls":2,"cacheCreationTokens":1},
                    "composer-2.5":{"inputTokens":10000,"modelCalls":1}
                }
            }]
        })
        .to_string(),
    )
    .unwrap();
    let report = usage_json(&env, "account");
    assert_eq!(report["rows"][0]["label"], "grok-0");
    assert_eq!(report["rows"][0]["total_tokens"], 410000);
    assert_eq!(
        report["totals"]["unpriced_models"],
        serde_json::json!(["composer-2.5", "grok-4.7-build"])
    );
}

#[test]
fn usage_groups_days_at_local_midnight_and_invalidates_a_cached_timezone() {
    let env = Env::new();
    let ist = chrono::FixedOffset::east_opt(19800).unwrap();
    let today = chrono::Utc::now().with_timezone(&ist).date_naive();
    let yesterday = today.pred_opt().unwrap();
    let before = format!("{yesterday}T18:29:59Z");
    let after = format!("{yesterday}T18:30:00Z");
    usage_fixture(
        &env.home().join(".claude/projects/proj-a/new-day.jsonl"),
        &[
            usage_claude("before", &before, 1.into()),
            usage_claude("after", &after, 2.into()),
        ],
    );
    let report = |zone: &str, by: &str, args: &[&str]| {
        let output = env
            .cmd(&["usage", "report", "--by", by, "--json"])
            .args(args)
            .env("TZ", zone)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", text(&output.stderr));
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let utc = report("UTC", "day", &["--since", &yesterday.to_string()]);
    assert_eq!(utc["rows"][0]["total_tokens"], 3);
    let local = report("Asia/Kolkata", "day", &["--since", &yesterday.to_string()]);
    assert_eq!(local["rows"][0]["label"], yesterday.to_string());
    assert_eq!(local["rows"][1]["label"], today.to_string());
    assert_eq!(local["days"][1]["day"], today.to_string());
    assert_eq!(local["activity"][364]["day"], today.to_string());
    assert_eq!(local["activity"][364]["tokens"], 2);
    assert_eq!(local["streaks"]["current"], 2);
    assert_eq!(local["busiest_day"]["day"], today.to_string());
    assert_eq!(
        report("Asia/Kolkata", "day", &["--since", &today.to_string()])["totals"]["total_tokens"],
        2
    );
}

#[test]
fn usage_heartbeats_skip_regrouping_and_space_changes_reuse_request_shards() {
    let env = Env::new();
    let stamp = usage_today();
    let time = chrono::DateTime::parse_from_rfc3339(&stamp)
        .unwrap()
        .timestamp();
    let log = env.home().join(".claude/projects/proj-a/session.jsonl");
    usage_fixture(&log, &[usage_claude("message", &stamp, 100.into())]);
    for number in 0..8 {
        let id = format!("other-{number}");
        let mut other = usage_claude(&id, &stamp, 1.into());
        other["sessionId"] = id.clone().into();
        usage_fixture(
            &env.home()
                .join(format!(".claude/projects/proj-a/{id}.jsonl")),
            &[other],
        );
    }
    let usage = env.cswap_home().join("usage");
    let locations = usage.join("spaces.jsonl");
    let manifest = usage.join("ledger.json");
    let first = usage_sighting("parent", "claude-0", "Dev", time - 10, time + 10);
    usage_fixture(&locations, std::slice::from_ref(&first));
    assert_eq!(usage_json(&env, "space")["rows"][0]["label"], "Dev");
    let snapshot = || {
        fs::read_dir(usage.join("request-blocks"))
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    entry.file_name(),
                    entry.metadata().unwrap().modified().unwrap(),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let shards = snapshot();
    assert!(shards.len() > 1);
    let before = fs::metadata(&manifest).unwrap().modified().unwrap();
    usage_fixture(
        &locations,
        &[
            first.clone(),
            usage_sighting("parent", "claude-0", "Dev", time - 10, time + 20),
            serde_json::json!({
                "agent": "claude", "account": "claude-0", "session_id": "parent",
                "account_only": true, "first_seen": time, "last_seen": time,
            }),
        ],
    );
    assert_eq!(usage_json(&env, "space")["rows"][0]["label"], "Dev");
    assert_eq!(before, fs::metadata(&manifest).unwrap().modified().unwrap());
    usage_fixture(
        &locations,
        &[
            first,
            usage_sighting("parent", "claude-0", "Moved", time, time + 20),
        ],
    );
    assert_eq!(usage_json(&env, "space")["rows"][0]["label"], "Moved");
    assert_eq!(shards, snapshot());
    use std::io::Write;
    let mut app = fs::OpenOptions::new().append(true).open(&log).unwrap();
    writeln!(app, "{}", usage_claude("message", &stamp, 99.into())).unwrap();
    assert_eq!(usage_json(&env, "space")["totals"]["total_tokens"], 107);
    let after = snapshot();
    assert_eq!(shards.len(), after.len());
    assert_eq!(
        shards
            .iter()
            .filter(|(name, mtime)| after.get(*name) == Some(*mtime))
            .count(),
        shards.len() - 1
    );
}

/// `cswap herdr service on` writes the login unit and enables it, its status
/// says so, and `off` (or turning the setting off) stops and removes it.
#[cfg(target_os = "linux")]
#[test]
fn the_herdr_login_service_is_installed_and_removed_with_its_setting() {
    let env = Env::new();
    let unit = env.home().join(".config/systemd/user/cswap-herdr.service");
    let enabled = env.home().join("herdr-enabled");
    let settings = || -> Value {
        serde_json::from_str(&fs::read_to_string(env.cswap_home().join("settings.json")).unwrap())
            .unwrap()
    };

    env.ok(&["herdr", "service", "on"]);
    let text = fs::read_to_string(&unit).unwrap();
    assert!(text.contains(" herdr service run\n"), "{text}");
    assert!(text.contains("WantedBy=default.target"), "{text}");
    assert!(enabled.exists());
    assert_eq!(settings()["herdr_login_restore"], true);
    let status: Value =
        serde_json::from_str(&env.ok(&["herdr", "service", "status", "--json"])).unwrap();
    assert_eq!(status["installed"], true);
    assert_eq!(status["enabled"], true);
    assert_eq!(status["runs"], false);
    assert_eq!(status["last_restore"], Value::Null);

    env.ok(&["herdr", "service", "off"]);
    assert!(!unit.exists());
    assert!(!enabled.exists());
    assert_eq!(settings()["herdr_login_restore"], false);
    // Off and not set up: nothing is missing.
    env.ok(&["herdr", "service", "status"]);

    // On again, then uninstall takes it away with the rest.
    env.ok(&["herdr", "service", "on"]);
    assert!(unit.exists());
    env.ok(&["uninstall", "--yes"]);
    assert!(!unit.exists());
}

#[test]
fn global_resets_are_local_estimates_and_bad_files_are_never_replaced() {
    let env = Env::new();
    let add = ["resets", "global", "add", "codex", "21/07/2026 18:30"];
    assert!(env.fails(&add).contains("21/12/2026 18:30"));
    let with_zone = |zone| [add.as_slice(), &[zone]].concat();
    assert!(env.fails(&with_zone("CST")).contains("America/Chicago"));
    let message = env.ok(&[with_zone("PST"), vec!["--note", "test note"]].concat());
    for word in [
        "expected ~21/07/2026 18:30 PDT",
        "System",
        "22/07/2026 01:30 UTC",
    ] {
        assert!(message.contains(word), "{message}");
    }
    let list =
        || serde_json::from_str::<Value>(&env.ok(&["resets", "global", "list", "--json"])).unwrap();
    let old = list();
    assert_eq!(old[0]["zone"], "PST");
    assert_eq!(old[0]["agent"], "codex");
    assert_eq!(old[0]["expected"], "2026-07-22T01:30:00Z");
    let message = env.ok(&[
        "resets",
        "global",
        "edit",
        "1",
        "claude",
        "21/12/2090 12:00",
        "-08:00",
    ]);
    assert!(
        message.contains("21/12/2090 20:00 UTC") && message.contains("in "),
        "{message}"
    );
    env.ok(&[
        "resets",
        "global",
        "add",
        "agy",
        "01/01/2001 10:00",
        "System",
    ]);
    let rows = list();
    assert_eq!(rows[0]["state"], "missed");
    assert_eq!(rows[1]["added"], old[0]["added"]);
    assert_eq!(rows[1]["note"], "test note");
    assert_eq!(rows[1]["state"], "expected");
    let text = env.ok(&["resets"]);
    assert!(
        text.contains("test note") && !text.contains("overdue"),
        "{text}"
    );
    env.ok(&["resets", "global", "remove", "1"]);
    assert_eq!(list().as_array().unwrap().len(), 1);
    env.fails(&["resets", "global", "remove", "1"]);
    let path = env.cswap_home().join("global-resets.json");
    for bad in [
        "{",
        r#"{"schema":2,"next_id":1,"last_zone":"UTC","entries":[]}"#,
    ] {
        fs::write(&path, bad).unwrap();
        env.fails(&with_zone("UTC"));
        env.fails(&["resets", "global", "list"]);
        assert_eq!(fs::read_to_string(&path).unwrap(), bad);
    }
}

#[test]
fn global_reset_relabels_only_the_nearest_unscheduled_drop_for_that_agent() {
    use chrono::Duration;
    let env = Env::new();
    env.add_agy();
    let t = chrono::Utc::now() - Duration::hours(6);
    let due = t + Duration::days(7);
    read_week(
        &env,
        &[
            (t - Duration::minutes(5), 90., t),
            (t, 1., due),
            (t + Duration::minutes(30), 95., due),
            (t + Duration::minutes(40), 45., due),
            (t + Duration::hours(2), 80., due),
            (t + Duration::minutes(130), 30., due),
        ],
    );
    let date = (t + Duration::minutes(45))
        .format("%d/%m/%Y %H:%M")
        .to_string();
    let add = |agent| env.ok(&["resets", "global", "add", agent, &date, "UTC"]);
    add("codex");
    let history =
        || serde_json::from_str::<Value>(&env.ok(&["usage", "resets", "agy-1", "--json"])).unwrap();
    let before = history();
    assert_eq!(before[0]["resets"][1]["cause"], "partial");
    add("agy");
    let after = history();
    assert_eq!(after[0]["resets"][0]["cause"], "weekly");
    assert_eq!(after[0]["resets"][1]["cause"], "global");
    assert_eq!(after[0]["resets"][2]["cause"], "partial");
    assert_eq!(after[0]["cycles"][0]["cause"], "weekly");
    assert_eq!(after[0]["cycles"][1]["cause"], "global");
    assert_eq!(after[0]["cycles"][1]["ended"], "partial");
    let list: Value =
        serde_json::from_str(&env.ok(&["resets", "global", "list", "--json"])).unwrap();
    assert_eq!(list[0]["state"], "overdue");
    assert_eq!(list[1]["state"], "arrived");
    assert!(list[1]["delta_seconds"].as_i64().unwrap() < 0);
    assert!(!env.ok(&["resets"]).contains(" early"));
    assert!(env.ok(&["resets", "global", "list"]).contains(" early"));
}

#[test]
fn last_page_opens_the_dashboard_and_list_keeps_both_deadlines() {
    use chrono::Duration;
    let env = Env::new();
    assert!(env.ok(&["--help"]).contains("cswap --last-page"));
    assert!(env
        .fails(&["--last-page"])
        .contains("dashboard needs a terminal"));
    env.add_agy();
    let now = chrono::Utc::now();
    let due = now + Duration::days(5);
    read_week(&env, &[(now, 60., due)]);
    let window = || env.account("agy-1")["windows"][0].clone();
    assert_eq!(window()["expected_reset"], Value::Null);
    assert!(window().get("expected_reset").is_some());
    let add = |agent, days| {
        let date = (now + Duration::days(days))
            .format("%d/%m/%Y %H:%M")
            .to_string();
        env.ok(&["resets", "global", "add", agent, &date, "UTC"]);
    };
    add("codex", 1);
    add("agy", -1);
    add("agy", 6);
    assert_eq!(window()["expected_reset"], Value::Null);
    add("agy", 4);
    add("agy", 2);
    let row = window();
    assert_eq!(row["resets_at"], serde_json::json!(due));
    assert_eq!(
        row["expected_reset"],
        serde_json::json!({
            "id":5,"at":(now+Duration::days(2)).format("%Y-%m-%dT%H:%M:00Z").to_string()
        })
    );
}

#[test]
fn global_account_choices_survive_renames_and_skip_reused_ids() {
    use chrono::{Duration, Utc};
    use serde_json::json;
    let env = Env::new();
    env.add_agy();
    let now = Utc::now();
    let due = now + Duration::days(4);
    let date = (now + Duration::minutes(90))
        .format("%d/%m/%Y %H:%M")
        .to_string();
    let create = |id, name: &str, created: Time| {
        let dir = env.account_dir(&format!("agy-{id}"));
        fs::create_dir_all(&dir).unwrap();
        let saved = json!({"label":name,"created_at":created,"refresh":{"data":{
            "fetched_at":now,"windows":[
                {"kind":"session","label":"5h","used_pct":61,"window_secs":18000,"resets_at":now+Duration::hours(2)},
                {"kind":"weekly","label":"week","used_pct":32,"window_secs":604800,"resets_at":due}
            ]
        }}});
        fs::write(dir.join("settings.json"), saved.to_string()).unwrap();
    };
    create(1, "amber", now);
    create(2, "indigo", now);
    create(3, "mint", now);
    let add = ["resets", "global", "add", "agy", &date, "UTC"];
    env.fails(&[&add[..], &["--account", "claude-1"]].concat());
    env.ok(&[&add[..], &["--account", "amber", "--account", "indigo"]].concat());
    let rows =
        || serde_json::from_str::<Value>(&env.ok(&["resets", "global", "list", "--json"])).unwrap();
    assert_eq!(rows()[0]["accounts"], json!(["agy-1", "agy-2"]));
    let affected = |key| {
        let a = env.account(key);
        let w = a["windows"].as_array().unwrap();
        assert_eq!(w.len(), 2);
        assert_eq!(w[0]["resets_at"], json!(due));
        assert_eq!(w[0]["expected_reset"], w[1]["expected_reset"]);
        w[0]["expected_reset"]["id"] == 1
    };
    assert!(affected("agy-1") && affected("agy-2") && !affected("agy-3"));
    assert!(env.ok(&["usage", "agy-1"]).contains("in ~1h"));
    assert!(env.ok(&["list"]).contains("in ~1h"));
    env.ok(&["rename", "agy-1", "ochre"]);
    assert!(env.ok(&["resets", "global", "list"]).contains("ochre"));
    let edit = ["resets", "global", "edit", "1", "agy", &date, "UTC"];
    env.ok(&edit);
    assert!(affected("agy-1") && !affected("agy-3"));
    create(2, "violet", now + Duration::seconds(2));
    assert!(!affected("agy-2"));
    assert_eq!(rows()[0]["accounts"], json!(["agy-1"]));
    env.ok(&[&edit[..], &["--account", "mint"]].concat());
    assert!(!affected("agy-1") && affected("agy-3"));
    env.ok(&[&edit[..], &["--all"]].concat());
    create(4, "blue", now);
    assert!(rows()[0]["accounts"].is_null());
    assert!(affected("agy-1") && affected("agy-2") && affected("agy-4"));
}

#[test]
fn an_unselected_account_cannot_trigger_global_arrival_or_relabelling() {
    use chrono::{Duration, Utc};
    let env = Env::new();
    env.add_agy();
    let path = env.account_dir("agy-2");
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("settings.json"), r#"{"label":"second"}"#).unwrap();
    let now = Utc::now();
    let deadline = now + Duration::days(2);
    read_week(
        &env,
        &[
            (now - Duration::hours(1), 80., deadline),
            (now - Duration::minutes(50), 40., deadline),
        ],
    );
    let date = now.format("%d/%m/%Y %H:%M").to_string();
    let show = || {
        let list: Value =
            serde_json::from_str(&env.ok(&["resets", "global", "list", "--json"])).unwrap();
        let history: Value =
            serde_json::from_str(&env.ok(&["usage", "resets", "agy-1", "--json"])).unwrap();
        (
            list[0]["state"].clone(),
            history[0]["resets"][0]["cause"].clone(),
        )
    };
    env.ok(&[
        "resets",
        "global",
        "add",
        "agy",
        &date,
        "UTC",
        "--account",
        "second",
    ]);
    assert_eq!(show(), ("overdue".into(), "partial".into()));
    env.ok(&[
        "resets", "global", "edit", "1", "agy", &date, "UTC", "--all",
    ]);
    assert_eq!(show(), ("arrived".into(), "global".into()));
}

#[test]
fn global_history_lists_the_arrivals_and_only_waiting_accounts_keep_the_timer() {
    use chrono::{Duration, Utc};
    let env = Env::new();
    env.add_claude("amber", "amber@example.com");
    env.add_claude("violet", "violet@example.com");
    let now = Utc::now();
    let deadline = now + Duration::days(3);
    let date = (now + Duration::hours(2))
        .format("%d/%m/%Y %H:%M")
        .to_string();
    let before = now - Duration::hours(4);
    let after = now - Duration::hours(1);
    for (key, used) in [("claude-1", 5.), ("claude-2", 85.)] {
        read_week_for(
            &env,
            key,
            &[(before, 80., deadline), (after, used, deadline)],
        );
    }
    env.ok(&[
        "resets",
        "global",
        "add",
        "claude",
        &date,
        "UTC",
        "--account",
        "amber",
        "--account",
        "violet",
    ]);
    let read = || {
        serde_json::from_str::<Value>(&env.ok(&["resets", "global", "list", "--json"])).unwrap()[0]
            .clone()
    };
    let window = |key| env.account(key)["windows"][0]["expected_reset"].clone();
    let partial = read();
    assert_eq!(partial["state"], "partial");
    assert_eq!(partial["waiting"][0]["name"], "violet");
    let first = &partial["arrivals"][0];
    assert_eq!(first["name"], "amber");
    assert_eq!(first["after"], serde_json::json!(before));
    assert_eq!(first["by"], serde_json::json!(after));
    assert_eq!(first["exact"], false);
    assert!(first["delta_seconds"].as_i64().unwrap() < 0);
    assert!(window("claude-1").is_null());
    assert_eq!(window("claude-2")["id"], 1);
    let text = env.ok(&["resets", "global", "list"]);
    assert!(
        text.contains("amber · ~") && text.contains("Between") && text.contains("violet · waiting"),
        "{text}"
    );
    env.ok(&["rename", "claude-1", "ochre"]);
    read_week_for(&env, "claude-2", &[(now, 5., deadline)]);
    let done = read();
    assert_eq!(done["state"], "arrived");
    assert_eq!(done["arrivals"][0]["name"], "amber");
    assert_eq!(done["arrivals"][1]["name"], "violet");
    assert!(window("claude-2").is_null());
    assert!(!env.ok(&["resets"]).contains("Global reset ·"));
    let removed = env.ok(&["resets", "global", "remove", "1"]);
    assert!(removed.contains("history"));
    assert_eq!(env.ok(&["resets", "global", "list", "--json"]).trim(), "[]");
}

#[test]
fn global_history_names_a_standalone_root_and_distinguishes_an_expired_login() {
    use chrono::{Duration, Utc};
    let env = Env::new();
    env.add_agy();
    let now = Utc::now();
    let deadline = now + Duration::days(3);
    let root = env.account_dir("agy-0");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("settings.json"), "{}").unwrap();
    read_week_for(
        &env,
        "agy-0",
        &[
            (now - Duration::hours(2), 88., deadline),
            (now, 3., deadline),
        ],
    );
    read_week(&env, &[(now - Duration::days(3), 64., deadline)]);
    let file = env.account_dir("agy-1").join("settings.json");
    let mut settings: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    settings["refresh"]["needs_user"] = true.into();
    fs::write(file, settings.to_string()).unwrap();
    let date = (now + Duration::hours(1))
        .format("%d/%m/%Y %H:%M")
        .to_string();
    env.ok(&["resets", "global", "add", "agy", &date, "UTC"]);
    let list: Value =
        serde_json::from_str(&env.ok(&["resets", "global", "list", "--json"])).unwrap();
    assert_eq!(
        list[0]["account_names"],
        serde_json::json!(["root", "agy-work"])
    );
    assert_eq!(list[0]["state"], "arrived");
    assert_eq!(list[0]["arrivals"][0]["name"], "root");
    assert_eq!(list[0]["unseen"][0]["name"], "agy-work");
    let text = env.ok(&["resets", "global", "list"]);
    assert!(
        text.contains("agy-work · not seen · its login needs renewing")
            && !text.contains("never came"),
        "{text}"
    );
}

#[test]
fn global_reset_reports_no_data_without_waiting_for_the_unread_profile() {
    let env = Env::new();
    env.add_agy();
    let date = (chrono::Utc::now() + chrono::Duration::hours(1))
        .format("%d/%m/%Y %H:%M")
        .to_string();
    env.ok(&[
        "resets",
        "global",
        "add",
        "agy",
        &date,
        "UTC",
        "--account",
        "agy-work",
    ]);
    let output = env.ok(&["resets", "global", "list"]);
    assert!(output.contains("agy-work · no data"), "{output}");
    assert!(env.ok(&["resets"]).contains("agy-work · no data"));
    let rows: Value =
        serde_json::from_str(&env.ok(&["resets", "global", "list", "--json"])).unwrap();
    assert_eq!(rows[0]["waiting"], serde_json::json!([]));
    assert_eq!(rows[0]["account_names"], serde_json::json!(["agy-work"]));
    assert_eq!(rows[0]["no_data"][0]["key"], "agy-1");
}
