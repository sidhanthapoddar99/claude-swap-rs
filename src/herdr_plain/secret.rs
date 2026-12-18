//! A command line can hold a secret: in a flag, a header, a link, a query,
//! a setting, or as a token on its own. cswap writes one down only when
//! nothing in it looks like one. When in doubt it is not written down, and
//! the terminal comes back as a shell, with a note that says why.
//!
//! A command line that hands a whole command to a shell or a wrapper
//! (`bash -c "…"`, `watch "…"`, `env -S "…"`) is never written down: what
//! runs is in one word, and no list of patterns can read every such word.

/// Words that say a secret is in the word that holds them, anywhere.
const SECRET_WORDS: [&str; 14] = [
    "token",
    "passw",
    "secret",
    "apikey",
    "api-key",
    "api_key",
    "credential",
    "private-key",
    "private_key",
    "privatekey",
    // A PEM block: "-----BEGIN PRIVATE KEY-----".
    "private key",
    "bearer",
    "authorization",
    "cookie",
];

/// Words that say a secret follows when they are in a name: a flag's, a
/// setting's (`k=v`, every one in a word), a query parameter's or a
/// header's.
const KEY_WORDS: [&str; 10] = [
    "auth", "session", "sess", "key", "pass", "pwd", "sig", "jwt", "otp", "cred",
];

/// How common tokens start, matched wherever a word starts inside a word.
const TOKEN_PREFIXES: [&str; 32] = [
    "ghp_",
    "gho_",
    "ghs_",
    "ghu_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "glrt-",
    "xoxa-",
    "xoxb-",
    "xoxp-",
    "xoxr-",
    "xoxs-",
    "AKIA",
    "ASIA",
    "AIza",
    "sk-",
    "sk_live_",
    "sk_test_",
    "rk_live_",
    "rk_test_",
    "whsec_",
    "xai-",
    "gsk_",
    "tskey-",
    "dckr_pat_",
    "sbp_",
    "dop_v1_",
    "eyJ",
    "npm_",
    "pypi-",
    "hf_",
];

/// Programs that take a password on their command line.
const PASSWORD_TOOLS: [&str; 14] = [
    "sshpass",
    "mysql",
    "mysqldump",
    "mysqladmin",
    "mariadb",
    "mariadb-dump",
    "redis-cli",
    "valkey-cli",
    "mongosh",
    "mongo",
    "mongodump",
    "mongorestore",
    "htpasswd",
    // Its -u takes "user,password".
    "lftp",
];

/// Shells, whose `-c` takes a whole command in one word.
const SHELLS: [&str; 10] = [
    "sh", "bash", "zsh", "dash", "ksh", "mksh", "fish", "csh", "tcsh", "busybox",
];

/// Programs that run a command they are given, in one word or as a line
/// they build: whatever they run is out of sight.
const COMMAND_RUNNERS: [&str; 3] = ["watch", "xargs", "parallel"];

/// Programs that send a request: their `-H` is a header.
const HTTP_TOOLS: [&str; 8] = [
    "curl", "curlie", "wget", "http", "https", "xh", "xhs", "httpie",
];

/// Flags whose value is a header: with an HTTP program, or when the value
/// reads like one (`Name: value`). Not `ls -lH`.
const HEADER_FLAGS: [&str; 3] = ["-H", "--header", "--proxy-header"];
/// Flags whose next word, or the rest of the word, names a user, maybe
/// with a password.
const USER_FLAGS: [&str; 4] = ["-u", "--user", "-U", "--proxy-user"];
/// Flags that take a password, in a line that also names a user.
const PASSWORD_FLAGS: [&str; 2] = ["-p", "-P"];
/// Flags a program reads a secret from: a cookie, a certificate's password,
/// an archive's password.
const TOOL_FLAGS: [(&str, &[&str]); 8] = [
    ("curl", &["-b", "--cookie", "-E", "--cert", "--proxy-cert"]),
    ("http", &["-a", "--auth"]),
    ("https", &["-a", "--auth"]),
    ("openssl", &["-k", "-pass", "-passin", "-passout"]),
    ("zip", &["-P", "--password"]),
    ("unzip", &["-P"]),
    ("7z", &["-p"]),
    ("7za", &["-p"]),
];

fn stem(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// Does `prefix` start a word inside `word`: at its start, or after a mark
/// that is not a letter or a digit?
fn starts_inside(word: &str, prefix: &str) -> bool {
    word.match_indices(prefix).any(|(at, _)| {
        word[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_ascii_alphanumeric())
    })
}

/// Every flag in `parts`, with the value it may take: the rest of its word
/// (`--flag=v`, or `-uv`), else the next word. A short-flag cluster counts
/// as each of its flags, each with the rest of the cluster as its value:
/// `-fsSLu admin:pw` is `-f`, `-s`, `-S`, `-L` and `-u admin:pw`. A
/// single-dash word counts whole too, for tools such as openssl (`-pass`).
fn flags<'a>(parts: &[&'a str]) -> Vec<(String, Option<&'a str>)> {
    let mut out = Vec::new();
    for (i, w) in parts.iter().enumerate() {
        let next = parts.get(i + 1).copied();
        if let Some(long) = w.strip_prefix("--").filter(|l| !l.is_empty()) {
            match long.split_once('=') {
                Some((name, value)) => out.push((format!("--{name}"), Some(value))),
                None => out.push((format!("--{long}"), next)),
            }
        } else if let Some(cluster) = w.strip_prefix('-').filter(|c| !c.is_empty()) {
            for (j, c) in cluster.char_indices() {
                let rest = &cluster[j + c.len_utf8()..];
                out.push((
                    format!("-{c}"),
                    if rest.is_empty() { next } else { Some(rest) },
                ));
            }
            if cluster.chars().count() > 1 {
                out.push(((*w).to_string(), next));
            }
        }
    }
    out
}

/// The name before each `=` and each `:` in `word`, lowercase, quotes
/// dropped: a flag's, a setting's, a query parameter's, a header's, a JSON
/// field's. And the flag's own name.
fn keys(word: &str) -> Vec<String> {
    let lower = word.to_ascii_lowercase();
    let mut out = Vec::new();
    if let Some(flag) = lower.strip_prefix('-') {
        let name = flag.trim_start_matches('-');
        out.push(name.split('=').next().unwrap_or_default().to_string());
    }
    for (at, _) in lower.match_indices(['=', ':']) {
        let name = lower[..at]
            .trim_end_matches(['"', '\'', ' '])
            .rsplit(|c: char| !(c.is_ascii_alphanumeric() || "_-.".contains(c)))
            .next()
            .unwrap_or_default();
        out.push(name.to_string());
    }
    out
}

/// Why this word may hold a secret, if it may.
fn secret_in(word: &str) -> Option<String> {
    let lower = word.to_ascii_lowercase();
    if let Some(s) = SECRET_WORDS.iter().find(|s| lower.contains(*s)) {
        return Some(format!("\"{s}\""));
    }
    if let Some(k) = keys(word)
        .into_iter()
        .find(|k| KEY_WORDS.iter().any(|w| k.contains(w)))
    {
        return Some(format!("\"{k}\""));
    }
    if TOKEN_PREFIXES.iter().any(|p| starts_inside(word, p)) {
        return Some("a token".into());
    }
    // A user, with or without a password, in any link in the word.
    let user_in_link = word.match_indices("://").any(|(at, _)| {
        word[at + 3..]
            .split(['/', '?', '#', ' '])
            .next()
            .is_some_and(|host| host.contains('@'))
    });
    if user_in_link {
        return Some("a user in a link".into());
    }
    None
}

/// The words after `env` that are the command: its options and settings
/// gone. An error for `-S`, which hides a whole command line in one word,
/// and for an option cswap does not know, which may take a word.
fn after_env(mut words: &[String]) -> Result<&[String], String> {
    let split = || Err("it runs a command line given in one word (env -S)".to_string());
    loop {
        let Some(w) = words.first().map(String::as_str) else {
            return Ok(words);
        };
        let skip = if w == "--" {
            return Ok(&words[1..]);
        } else if let Some(long) = w.strip_prefix("--") {
            let (name, value) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (long, None),
            };
            match name {
                "split-string" => return split(),
                // These take a value: the next word when not after `=`.
                "unset" | "chdir" | "argv0" => {
                    if value.is_none() {
                        2
                    } else {
                        1
                    }
                }
                "ignore-environment"
                | "null"
                | "debug"
                | "default-signal"
                | "ignore-signal"
                | "block-signal"
                | "list-signal-handling" => 1,
                _ => return Err(format!("env's option --{name} is not one cswap knows")),
            }
        } else if let Some(cluster) = w.strip_prefix('-').filter(|c| !c.is_empty()) {
            // Short options, maybe bundled: -i, -0, -v, -u NAME, -C DIR,
            // -a NAME, -S STRING. One that takes a value takes the rest of
            // the word, or the next word.
            let mut take = 1;
            for (i, c) in cluster.char_indices() {
                match c {
                    'S' => return split(),
                    'u' | 'C' | 'a' => {
                        if i + 1 == cluster.len() {
                            take = 2;
                        }
                        break;
                    }
                    'i' | '0' | 'v' => {}
                    _ => return Err(format!("env's option -{c} is not one cswap knows")),
                }
            }
            take
        } else if w.contains('=') && !w.starts_with('=') {
            1
        } else {
            return Ok(words);
        };
        words = words.get(skip..).unwrap_or_default();
    }
}

/// Why this line hands a whole command to a shell or a wrapper, if it does.
fn command_string(words: &[&str]) -> Option<String> {
    for (i, w) in words.iter().enumerate() {
        let name = stem(w);
        if COMMAND_RUNNERS.contains(&name) {
            return Some(format!("{name} runs a command it is given"));
        }
        // env anywhere, as behind nohup: -S, alone or in a cluster.
        if name == "env" {
            let split = words[i + 1..]
                .iter()
                .take_while(|a| a.starts_with('-') || a.contains('='))
                .any(|a| {
                    a.starts_with("--split-string")
                        || a.strip_prefix('-')
                            .is_some_and(|c| !c.starts_with('-') && c.contains('S'))
                });
            if split {
                return Some("env -S runs a command line given in one word".into());
            }
        }
        if SHELLS.contains(&name) {
            let gives_command = words[i + 1..].iter().any(|a| {
                *a == "--command"
                    || a.starts_with("--command=")
                    || a.strip_prefix('-')
                        .is_some_and(|c| !c.starts_with('-') && c.contains('c'))
            });
            if gives_command {
                return Some(format!("{name} -c runs a command given in one word"));
            }
        }
    }
    None
}

fn refused(why: &str) -> String {
    format!("its command was not saved: it may hold a secret ({why})")
}

/// The command line as it may be written down: `env` and its settings
/// gone. An error, with the reason in a few words, when it may hold a
/// secret, or when cswap cannot tell.
pub(crate) fn clean_argv(argv: &[String]) -> Result<Vec<String>, String> {
    let words = if argv.first().is_some_and(|w| stem(w) == "env") {
        after_env(&argv[1..]).map_err(|why| refused(&why))?
    } else {
        argv
    };
    // Every word, and each part of a word with spaces in it: a command in
    // one word, as `ssh host "…"` takes, is read as its parts too.
    let mut parts: Vec<&str> = Vec::new();
    for w in words {
        parts.push(w);
        if w.contains(char::is_whitespace) {
            parts.extend(w.split_whitespace());
        }
    }
    if let Some(why) = command_string(&parts) {
        return Err(refused(&why));
    }
    let stems: Vec<&str> = parts.iter().map(|w| stem(w)).collect();
    if let Some(tool) = stems.iter().find(|w| PASSWORD_TOOLS.contains(w)) {
        return Err(refused(&format!("{tool} takes a password")));
    }
    let flags = flags(&parts);
    let has = |list: &[&str], f: &str| list.contains(&f);
    let http = stems.iter().any(|t| HTTP_TOOLS.contains(t));
    let names_user = flags.iter().any(|(f, _)| has(&USER_FLAGS, f));
    for (f, value) in &flags {
        let value = value.unwrap_or_default();
        if has(&HEADER_FLAGS, f) && (http || value.contains(':')) {
            return Err(refused("a header"));
        }
        if has(&USER_FLAGS, f) && value.contains(':') {
            return Err(refused("a user and password"));
        }
        if names_user && has(&PASSWORD_FLAGS, f) {
            return Err(refused("a user and a password flag"));
        }
        let tool = TOOL_FLAGS
            .iter()
            .find(|(tool, list)| stems.contains(tool) && has(list, f));
        if let Some((tool, _)) = tool {
            return Err(refused(&format!("{tool} {f}")));
        }
    }
    for w in &parts {
        if let Some(why) = secret_in(w) {
            return Err(refused(&why));
        }
    }
    Ok(words.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(ws: &[&str]) -> Vec<String> {
        ws.iter().map(|w| (*w).to_string()).collect()
    }

    /// `env`'s settings and options go, with the words they take, bundled
    /// or not.
    #[test]
    fn env_and_its_settings_are_left_out() {
        for (line, kept) in [
            (
                &[
                    "env",
                    "PATH=/x:/y",
                    "-u",
                    "HOME",
                    "FOO=1",
                    "agent-ks",
                    "start",
                ][..],
                &["agent-ks", "start"][..],
            ),
            (
                &["env", "-C", "/app", "tail", "-f", "log"],
                &["tail", "-f", "log"],
            ),
            (
                &["env", "-iC", "/app", "tail", "-f", "log"],
                &["tail", "-f", "log"],
            ),
            (
                &["env", "-iC/app", "tail", "-f", "log"],
                &["tail", "-f", "log"],
            ),
            (&["env", "-iu", "HOME", "leaf", "x.md"], &["leaf", "x.md"]),
            (
                &["env", "--chdir=/app", "-i", "tail", "-f", "log"],
                &["tail", "-f", "log"],
            ),
            (&["env", "--unset", "A", "leaf"], &["leaf"]),
            (&["/usr/bin/env", "--", "leaf", "x.md"], &["leaf", "x.md"]),
        ] {
            assert_eq!(clean_argv(&words(line)), Ok(words(kept)), "{line:?}");
        }
        for hidden in [
            &["env", "-S", "FOO=secret cmd"][..],
            &["env", "-SFOO=1 cmd"],
            &["env", "-iS", "curl -u admin:hunter2 https://x"],
            &["env", "-vS", "cmd"],
            &["env", "--split-string=cmd"],
            &["env", "--split-string", "cmd"],
            // An option cswap does not know may take a word: refused.
            &["env", "-Z", "x", "leaf"],
            &["env", "--what", "leaf"],
        ] {
            assert!(clean_argv(&words(hidden)).is_err(), "{hidden:?}");
        }
    }

    /// Ordinary viewers and servers are written down as they are.
    #[test]
    fn a_command_without_secrets_is_kept() {
        for line in [
            &["leaf", "-w", "/home/me/notes/todo.md"][..],
            &["tail", "-f", "/var/log/app.log"],
            &["npm", "run", "dev", "--", "--port=3000"],
            &["htop", "-d", "10"],
            &["fastgate", "tui"],
            &["less", "+F", "https://example.com/page?id=7"],
            &["git", "checkout", "-b", "work"],
            &["cargo", "run", "-p", "app"],
            &["ssh", "-p", "2222", "host"],
            &["unzip", "a.zip"],
            // -H without an HTTP program or a header value.
            &["ls", "-lH", "/srv"],
            &["grep", "-rH", "todo", "src"],
            &["openssl", "x509", "-in", "cert.pem", "-noout", "-text"],
            &["curl", "-fsSL", "https://example.com/install.sh"],
        ] {
            assert_eq!(clean_argv(&words(line)), Ok(words(line)), "{line:?}");
        }
    }

    /// Every form Neon found, in both reviews, and the rest of each family.
    #[test]
    fn a_command_that_may_hold_a_secret_is_not_kept() {
        for line in [
            // Headers, alone, joined or with `=`.
            &["curl", "-H", "Authorization: Bearer abc", "https://x"][..],
            &["curl", "--header", "X-Thing: 1", "https://x"],
            &["curl", "--header=Accept: json", "https://x"],
            &["curl", "-HX-Custom: mysecret", "https://x"],
            &["curl", "--proxy-header=X-Proxy: mysecret", "https://x"],
            &["curl", "--proxy-header", "X-Proxy: 1", "https://x"],
            // A user with a password, and a user beside a password flag.
            &["curl", "-u", "admin:supersecret", "https://x"],
            &["curl", "-uadmin:supersecret", "https://x"],
            &["curl", "--user=admin:pw", "https://x"],
            &["docker", "login", "-u", "me", "-p", "hunter2", "ghcr.io"],
            &["mosquitto_sub", "-u", "me", "-P", "hunter2", "-t", "x"],
            &["psql", "-U", "me", "-phunter2"],
            // Programs that take a password.
            &["sshpass", "-p", "hunter2", "ssh", "host"],
            &["mysql", "-pHunter2"],
            &["redis-cli", "-a", "x"],
            &["valkey-cli", "-a", "hunter2"],
            &["mongosh", "-u", "admin", "-p", "hunter2"],
            &["mongodump", "--uri", "x"],
            // A program's own secret flags.
            &["curl", "-b", "PHPSESSID=abc123", "https://x"],
            &["curl", "-bPHPSESSID=abc123", "https://x"],
            &["curl", "-E", "client.p12:MyCertPass", "https://x"],
            &["curl", "--cert", "client.p12:MyCertPass", "https://x"],
            &["unzip", "-P", "hunter2", "a.zip"],
            &["7z", "x", "-phunter2", "a.7z"],
            // Every query parameter, every setting in a word.
            &["curl", "https://api.example.com/v1?page=1&token=SECRET"],
            &["curl", "https://api.example.com/v1?a=1&api_key=SECRET"],
            &["curl", "https://x/y?a=1;sig=abc"],
            &["curl", "https://x/y?page=2&auth=abc"],
            &["run", "A=1,DB_PASS=hunter2"],
            // Links with a user, every link in a word.
            &[
                "git",
                "clone",
                "https://ghp_1234567890@github.com/org/repo.git",
            ],
            &["psql", "postgres://me:hunter2@db/x"],
            &["git", "fetch", "https://deploy@host/repo"],
            &[
                "curl",
                "https://example.com?next=https://admin:hunter2@internal/api",
            ],
            // Tokens inside words.
            &["call", "Bearer ghp_abc"],
            &["call", "--opt=sk-abc123"],
            &["call", "x,eyJhbGciOi.payload.sig"],
            &["call", "AIzaSyABC"],
            &["publish", "npm_abcdef"],
            &["upload", "pypi-AgEIcHlwaS5vcmc"],
            &["hook", "whsec_abc"],
            &["pay", "sk_test_abc"],
            &["pay", "rk_test_abc"],
            &["ask", "xai-abc"],
            &["ask", "gsk_abc"],
            &["join", "tskey-abc"],
            &["push", "dckr_pat_abc"],
            &["db", "sbp_abc"],
            &["do", "dop_v1_abc"],
            &["runner", "glrt-abc"],
            // Flags, settings and words that say so.
            &["deploy", "--token", "abc"],
            &["cli", "--api-key=abc"],
            &["run", "GITHUB_TOKEN=abc"],
            &["cli", "--private_key", "x"],
            &["cli", "--session", "abc"],
            &["cli", "COOKIE=x"],
            &["login", "--password"],
            // A command in one word, to a shell or a wrapper.
            &[
                "watch",
                "-n",
                "5",
                "curl -u admin:hunter2 https://api.example.com",
            ],
            &["watch", "-n", "2", "ls"],
            &["bash", "-c", "mysql -pHunter2 mydb"],
            &["sh", "-c", "sshpass -p hunter2 ssh host"],
            &["bash", "-c", "A=1 DB_PASS=hunter2 ./srv"],
            &["zsh", "-lc", "make serve"],
            &["fish", "--command", "make serve"],
            &["nohup", "bash", "-c", "make serve"],
            &["timeout", "60", "sh", "-c", "make serve"],
            &["nice", "-n", "5", "/bin/bash", "-c", "make"],
            &["stdbuf", "-oL", "dash", "-c", "make"],
            &["xargs", "-n1", "echo"],
            &["ssh", "host", "mysql -pHunter2 db"],
            // Re-check 2: flags in a cluster, every key in a word, and the
            // forms named.
            &["curl", "-su", "admin:hunter2", "https://api.example.com"],
            &["curl", "-fsSLu", "admin:hunter2", "https://api.example.com"],
            &["curl", "-fsSLuadmin:hunter2", "https://api.example.com"],
            &[
                "curl",
                "-sH",
                "X-Custom: mysecret",
                "https://api.example.com",
            ],
            &[
                "curl",
                "-sb",
                "sid=mysecretcookie",
                "https://api.example.com",
            ],
            &[
                "curl",
                "-sE",
                "client.p12:MyCertPass",
                "https://api.example.com",
            ],
            &["zip", "-rP", "hunter2", "out.zip", "dir/"],
            &["unzip", "-qP", "hunter2", "a.zip"],
            &[
                "curl",
                "-X",
                "POST",
                "https://api.example.com/login",
                "-d",
                r#"{"email":"me@x.com","pass":"hunter2"}"#,
            ],
            &[
                "curl",
                "--json",
                r#"{"user":"me", "otp": "123456"}"#,
                "https://x",
            ],
            &["tool", "id:1 pwd:hunter2"],
            &[
                "http",
                "-a",
                "admin:hunter2",
                "GET",
                "https://api.example.com",
            ],
            &[
                "https",
                "-a",
                "admin:hunter2",
                "GET",
                "https://api.example.com",
            ],
            &[
                "openssl",
                "enc",
                "-aes-256-cbc",
                "-k",
                "hunter2",
                "-in",
                "a",
                "-out",
                "b",
            ],
            &["openssl", "enc", "-aes-256-cbc", "-pass", "pass:hunter2"],
            &["htpasswd", "-nb", "alice", "hunter2"],
            &["lftp", "-u", "alice,hunter2", "ftp.example.com"],
            &["tool", "foo\n-----BEGIN PRIVATE KEY-----\nMIIE"],
            &["nohup", "env", "-S", "cmd"],
            &["nohup", "env", "-i", "-vS", "cmd"],
            &["timeout", "9", "env", "--split-string=cmd"],
        ] {
            let why = clean_argv(&words(line)).unwrap_err();
            assert!(
                why.starts_with("its command was not saved: it may hold a secret"),
                "{line:?}: {why}"
            );
        }
    }

    /// A cluster of short flags is each of its flags, the last with the rest
    /// of the word or the next word as its value.
    #[test]
    fn a_cluster_of_short_flags_counts_as_each_flag() {
        let parts = ["-fsu", "me:pw", "--data=x", "--json", "{}"];
        let got = flags(&parts);
        let has = |f: &str, v: Option<&str>| got.contains(&(f.to_string(), v));
        assert!(has("-f", Some("su")) && has("-s", Some("u")) && has("-u", Some("me:pw")));
        assert!(has("--data", Some("x")) && has("--json", Some("{}")));
        assert!(flags(&["-uadmin:pw"]).contains(&("-u".to_string(), Some("admin:pw"))));
    }

    /// A token prefix inside a longer word is no token.
    #[test]
    fn a_token_prefix_counts_only_where_a_word_starts() {
        assert!(starts_inside("Bearer ghp_x", "ghp_"));
        assert!(starts_inside("x=sk-1", "sk-"));
        assert!(!starts_inside("task-list", "sk-"));
        assert!(!starts_inside("disk-usage", "sk-"));
    }
}
