//! Which Codex account paid for a request, told by its weekly limit.
//!
//! Codex logs the limits of the account that made each request, with the
//! second at which the week ends. cswap keeps the same time in the readings of
//! each account. No two accounts start their weeks together, so the time names
//! the account: for a subagent too, and after a conversation moved to another
//! account, which the session's header never shows.

use std::collections::BTreeSet;

use crate::model::WindowKind;
use crate::store::parse_key;
use crate::usage::samples::{self, Sample};

use super::CodexLogins;

/// How far apart, in seconds, two answers about one week can be. In its first
/// minutes OpenAI's answers differ by up to about a minute and a half. Two
/// accounts whose weeks end this close together both fit.
const SLACK: i64 = 120;
const WEEK: i64 = 7 * 24 * 60 * 60;

/// The ends of every week cswap read, sorted, each with its account.
#[derive(Default)]
struct Ends(Vec<(i64, String)>);

impl Ends {
    fn fit(&self, end: i64) -> BTreeSet<&str> {
        let from = self.0.partition_point(|(at, _)| *at < end - SLACK);
        self.0[from..]
            .iter()
            .take_while(|(at, _)| *at <= end + SLACK)
            .map(|(_, account)| account.as_str())
            .collect()
    }
}

#[derive(Default)]
pub(in crate::usage::ledger) struct Weeks {
    saved: Ends,
    /// The root login's readings. It may have been signed in to what is now a
    /// saved account, so they count only where no saved account fits.
    root: Ends,
}

/// The ends of the weeks in an account's readings. An account that has not
/// begun its week is told one that ends a week from now, whenever it is asked:
/// such a time names nobody.
fn ends(samples: &[Sample]) -> BTreeSet<i64> {
    samples
        .iter()
        .flat_map(|sample| {
            sample
                .windows
                .iter()
                .filter(|w| w.id.kind == WindowKind::Weekly)
                .filter_map(|w| Some(w.resets_at?.timestamp()))
                .filter(|end| end - sample.t.timestamp() < WEEK - SLACK)
        })
        .collect()
}

impl Weeks {
    pub fn load(logins: &CodexLogins) -> Self {
        let mut weeks = Self::default();
        for key in logins.workspaces.values().flatten().chain(&logins.unknown) {
            let samples = match samples::samples(key, None) {
                Ok(samples) => samples,
                Err(error) => {
                    eprintln!("cswap: skipped the usage readings of {key}: {error:#}");
                    continue;
                }
            };
            let native = parse_key(key).is_some_and(|(_, id)| id == 0);
            let list = if native {
                &mut weeks.root
            } else {
                &mut weeks.saved
            };
            list.0
                .extend(ends(&samples).into_iter().map(|end| (end, key.clone())));
        }
        weeks.saved.0.sort_unstable();
        weeks.root.0.sort_unstable();
        weeks
    }

    /// The accounts whose week ends at `end`: one as a rule, none when cswap
    /// has no reading of that week.
    pub fn fit(&self, end: i64) -> BTreeSet<&str> {
        let saved = self.saved.fit(end);
        if saved.is_empty() {
            self.root.fit(end)
        } else {
            saved
        }
    }

    /// Everything the answers depend on.
    pub fn evidence(&self) -> [&[(i64, String)]; 2] {
        [&self.saved.0, &self.root.0]
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;

    use chrono::{DateTime, Duration, Utc};
    use serde_json::{json, Value};

    use super::{SLACK, WEEK};
    use crate::harness::Harness;
    use crate::store::{Account, Registry};
    use crate::testutil::Sandbox;
    use crate::usage::ledger::{entries, CycleTotals};

    /// Ann and Bob share a workspace, as people of one business do, so the
    /// workspace in a log's header names neither. Cat has their own. One
    /// folder of conversations serves all three and the root login.
    struct Office {
        sandbox: Sandbox,
        now: DateTime<Utc>,
    }

    const ANN: &str = "codex-1";
    const BOB: &str = "codex-2";
    const CAT: &str = "codex-3";

    impl Office {
        fn new() -> Self {
            let sandbox = Sandbox::new();
            let native = sandbox.native(Harness::Codex);
            crate::testutil::codex_login(&native, "personal", "root", "root@example.com");
            fs::create_dir_all(native.join("sessions")).unwrap();
            for (name, workspace) in [("ann", "business"), ("bob", "business"), ("cat", "own")] {
                let account = crate::manage::create(Harness::Codex, name).unwrap();
                account
                    .clone()
                    .update(|m| {
                        m.identity.account_id = Some(workspace.into());
                        m.identity.user_id = Some(name.into());
                        // Older than what the tests let herdr see.
                        m.created_at = Some(Utc::now() - Duration::days(30));
                    })
                    .unwrap();
                let linked = account.config_dir().join("sessions");
                let _ = fs::remove_dir_all(&linked);
                let _ = fs::remove_file(&linked);
                std::os::unix::fs::symlink(native.join("sessions"), &linked).unwrap();
            }
            Self {
                sandbox,
                now: Utc::now(),
            }
        }

        fn account(&self, key: &str) -> Account {
            Registry::load().unwrap().get(key).unwrap().clone()
        }

        /// A reading of `key`, `ago` minutes ago: its week ends in `end` seconds.
        fn reading(&self, key: &str, ago: i64, end: i64) {
            let time = self.now - Duration::minutes(ago);
            let mut snapshot = crate::harness::codex::parse(&json!({"rate_limit":{
                "primary_window":{"used_percent":10,"limit_window_seconds":WEEK,"reset_at":self.end(end)}
            }}));
            snapshot.fetched_at = time;
            let source = crate::usage::samples::SampleSource::Background;
            crate::usage::samples::record(&self.account(key), &snapshot, source, 365).unwrap();
        }

        fn end(&self, seconds: i64) -> i64 {
            self.now.timestamp() + seconds
        }

        /// A request `ago` minutes ago that brought the conversation to `total`
        /// tokens, `own` of them its own. `week`: when the week of the account
        /// that paid ends, in seconds from now.
        fn request(&self, ago: i64, total: u64, own: u64, week: Option<i64>) -> Value {
            let limits = week.map(|end| {
                json!({"limit_id":"codex","primary":{
                    "used_percent":10,"window_minutes":WEEK / 60,"resets_at":self.end(end)
                }})
            });
            json!({
                "type":"event_msg","timestamp":self.now - Duration::minutes(ago),
                "payload":{"type":"token_count","rate_limits":limits,"info":{
                    "total_token_usage":{"input_tokens":total},"last_token_usage":{"input_tokens":own}
                }}
            })
        }

        fn log(&self, id: &str, header: Value, requests: &[Value]) {
            let mut meta = json!({"id":id,"cwd":"/work","account_scoped":true,"creator_account_id":"business"});
            meta.as_object_mut()
                .unwrap()
                .extend(header.as_object().unwrap().clone());
            let mut lines = format!("{}\n", json!({"type":"session_meta","payload":meta}));
            for request in requests {
                lines += &format!("{request}\n");
            }
            let dir = self
                .sandbox
                .native(Harness::Codex)
                .join("sessions/2026/12/13");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(format!("rollout-{id}.jsonl")), lines).unwrap();
        }

        /// herdr saw `session` on `key` from `from` until `to` minutes ago.
        fn seen(&self, session: &str, key: &str, from: i64, to: i64) {
            let at = |ago| (self.now - Duration::minutes(ago)).timestamp();
            let line = json!({
                "agent":"codex","session_id":session,"account":key,"space":"work","tab":"1",
                "first_seen":at(from),"last_seen":at(to)
            });
            let dir = self.sandbox.root().join("ledger");
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join("spaces.jsonl");
            let old = fs::read_to_string(&path).unwrap_or_default();
            fs::write(path, format!("{old}{line}\n")).unwrap();
        }

        /// The tokens the ledger credits to each account.
        fn credited(&self) -> BTreeMap<String, u64> {
            let registry = Registry::load().unwrap();
            let mut cycles = CycleTotals::new(self.now);
            let dir = self.sandbox.root().join("ledger");
            let mut out = BTreeMap::new();
            for entry in entries(&dir, &registry, &mut cycles).unwrap().0 {
                *out.entry(entry.account).or_default() += entry.totals.total_tokens;
            }
            out
        }
    }

    fn sums<const N: usize>(sums: [(&str, u64); N]) -> BTreeMap<String, u64> {
        sums.map(|(key, tokens)| (key.to_owned(), tokens)).into()
    }

    const DAY: i64 = 24 * 60 * 60;
    const NOBODY: &str = "codex (account unknown)";

    #[test]
    fn a_subagent_is_credited_to_the_account_whose_week_it_used() {
        let office = Office::new();
        office.reading(ANN, 60, DAY);
        office.reading(BOB, 60, 2 * DAY);
        office.log(
            "child",
            json!({"parent_thread_id":"lead","source":{"subagent":{"thread_spawn":{}}}}),
            // Answers about one week differ by a second or so.
            &[
                office.request(30, 100, 100, Some(2 * DAY)),
                office.request(20, 250, 150, Some(2 * DAY + 1)),
            ],
        );
        assert_eq!(office.credited(), sums([(BOB, 250)]));
    }

    #[test]
    fn a_conversation_that_moves_to_another_account_is_split_between_them() {
        // Its header names the one account in the workspace it began in.
        let office = Office::new();
        office.reading(CAT, 90, DAY);
        office.reading(BOB, 90, 2 * DAY);
        office.log(
            "moved",
            json!({"creator_account_id":"own"}),
            &[
                office.request(60, 100, 100, Some(DAY)),
                office.request(30, 300, 200, Some(2 * DAY)),
                office.request(20, 700, 400, Some(2 * DAY)),
            ],
        );
        assert_eq!(office.credited(), sums([(BOB, 600), (CAT, 100)]));
        // A global reset gives the account a new week in mid-conversation.
        office.reading(BOB, 5, 6 * DAY);
        office.log(
            "reset",
            json!({}),
            &[
                office.request(30, 10, 10, Some(2 * DAY)),
                office.request(6, 30, 20, Some(6 * DAY)),
            ],
        );
        assert_eq!(office.credited(), sums([(BOB, 630), (CAT, 100)]));
    }

    #[test]
    fn weeks_that_end_minutes_apart_are_told_apart() {
        let office = Office::new();
        office.reading(ANN, 90, DAY);
        office.reading(BOB, 90, DAY + 9 * 60);
        // OpenAI's first answers about a week can be over a minute off.
        office.log(
            "near",
            json!({}),
            &[
                office.request(60, 100, 100, Some(DAY + 73)),
                office.request(50, 300, 200, Some(DAY + 9 * 60 - 40)),
            ],
        );
        assert_eq!(office.credited(), sums([(ANN, 100), (BOB, 200)]));
    }

    #[test]
    fn two_accounts_that_both_fit_are_not_guessed_between() {
        let office = Office::new();
        office.reading(ANN, 90, DAY);
        office.reading(BOB, 90, DAY + SLACK / 2);
        office.log(
            "both",
            json!({}),
            &[office.request(60, 100, 100, Some(DAY))],
        );
        assert_eq!(office.credited(), sums([(NOBODY, 100)]));
        // Where herdr saw it decides between the two, and names no third.
        office.seen("both", BOB, 70, 50);
        assert_eq!(office.credited(), sums([(BOB, 100)]));
        fs::remove_file(office.sandbox.root().join("ledger/spaces.jsonl")).unwrap();
        office.seen("both", CAT, 70, 50);
        assert_eq!(office.credited(), sums([(NOBODY, 100)]));
    }

    #[test]
    fn a_request_without_a_week_takes_its_parents_account_at_that_time() {
        let office = Office::new();
        office.reading(ANN, 90, DAY);
        office.reading(BOB, 90, 2 * DAY);
        // The lead moved from Ann to Bob. Its subagent's own subagent follows.
        office.log(
            "lead",
            json!({}),
            &[
                office.request(60, 1, 1, Some(DAY)),
                office.request(30, 3, 2, Some(2 * DAY)),
            ],
        );
        office.log("child", json!({"parent_thread_id":"lead"}), &[]);
        office.log(
            "grandchild",
            json!({"parent_thread_id":"child"}),
            &[
                office.request(50, 10, 10, None),
                office.request(20, 30, 20, None),
            ],
        );
        assert_eq!(office.credited(), sums([(ANN, 11), (BOB, 22)]));
        // A parent without one either was seen by herdr.
        office.log("quiet", json!({}), &[]);
        office.log(
            "helper",
            json!({"parent_thread_id":"quiet"}),
            &[office.request(40, 100, 100, None)],
        );
        office.seen("quiet", ANN, 45, 35);
        assert_eq!(office.credited(), sums([(ANN, 111), (BOB, 22)]));
        // No parent: who made it, then where herdr saw it, as before.
        office.log(
            "made",
            json!({"creator_account_id":"own"}),
            &[office.request(40, 1000, 1000, None)],
        );
        office.log("alone", json!({}), &[office.request(40, 5000, 5000, None)]);
        assert_eq!(
            office.credited(),
            sums([(ANN, 111), (BOB, 22), (CAT, 1000), (NOBODY, 5000)])
        );
    }

    #[test]
    fn a_week_that_has_not_begun_names_nobody() {
        // Ann has used nothing yet: her week ends seven days from any reading.
        // Bob's really began at that minute.
        let office = Office::new();
        office.reading(ANN, 60, WEEK - 60 * 60);
        office.reading(BOB, 30, WEEK - 60 * 60);
        office.log(
            "first",
            json!({}),
            &[office.request(60, 100, 100, Some(WEEK - 60 * 60))],
        );
        assert_eq!(office.credited(), sums([(BOB, 100)]));
    }

    #[test]
    fn a_ledger_read_by_an_older_cswap_is_read_again_with_its_sightings_kept() {
        let office = Office::new();
        office.reading(BOB, 60, DAY);
        office.log("one", json!({}), &[office.request(30, 100, 100, Some(DAY))]);
        office.log("two", json!({}), &[office.request(30, 7, 7, None)]);
        let saved = office.sandbox.root().join("herdr-saved.json");
        let at = (office.now - Duration::minutes(30)).timestamp();
        let terminal = json!({"agent":"codex","account":ANN,"session":"two"});
        fs::write(
            &saved,
            json!({"saved_at":at,"terminals":[terminal]}).to_string(),
        )
        .unwrap();
        let right = sums([(ANN, 7), (BOB, 100)]);
        assert_eq!(office.credited(), right);

        // An older cswap keeps the sightings it knows and drops the weeks.
        fs::remove_file(saved).unwrap();
        let path = office.sandbox.root().join("ledger/ledger.json");
        crate::usage::ledger::scan::as_an_older_parser_left_it(&path);
        assert_eq!(office.credited(), right);
    }
}
