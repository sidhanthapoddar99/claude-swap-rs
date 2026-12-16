//! Whether an account is switched on, and which dashboard pages show it. The
//! rules live here alone: launches, auto-pick, the refreshes and the pages
//! all ask these functions and keep no copy of them.
//!
//! A disabled account:
//! - is never picked by itself: not as the default, not by `auto`, not from
//!   a list such as `--cswap=a,b,c`, not as the target of a switch;
//! - refuses a launch that names it, and says how to enable it;
//! - is not refreshed or sampled unless it is asked for by name; the usage
//!   history it has stays on disk;
//! - shows on the Accounts page only, dimmed, so it can be enabled again:
//!   no other page, picker or list of the dashboard has it.
//!
//! Agents already running on it are left alone.
//!
//! Hiding is a separate choice, one per page, for an enabled account: it is
//! left out of that page's list and its totals, and the page says how many
//! it left out. Its usage is still fetched and sampled. A disabled account
//! keeps its choices, unused, for when it is enabled again.
//!
//! The agents' own logins (root) are always enabled and shown: root is where
//! a launch falls back to when nothing else is left.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

use crate::store::Account;

/// A dashboard page that lists accounts and can leave one out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tab {
    Overview,
    Analytics,
    Usage,
    Resets,
}

impl Tab {
    /// In the order the visibility dialog lists them.
    pub const ALL: [Tab; 4] = [Tab::Overview, Tab::Analytics, Tab::Usage, Tab::Resets];

    pub fn title(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Analytics => "Analytics",
            Tab::Usage => "Usage",
            Tab::Resets => "Resets",
        }
    }

    /// The word the command line and the JSON use: `usage`.
    pub fn id(self) -> &'static str {
        match self {
            Tab::Overview => "overview",
            Tab::Analytics => "analytics",
            Tab::Usage => "usage",
            Tab::Resets => "resets",
        }
    }

    pub fn named(word: &str) -> Option<Tab> {
        Tab::ALL
            .into_iter()
            .find(|t| t.id().eq_ignore_ascii_case(word.trim()))
    }
}

/// The pages an account is left out of, as `hidden_in` stores them. It is
/// used as the set of pages this build knows; a page name only a newer cswap
/// knows is kept aside and written back as it was, so saving here never
/// shows the account again on that page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hidden {
    known: BTreeSet<Tab>,
    unknown: BTreeSet<String>,
}

impl Hidden {
    /// Nothing hidden, not even on a page this build does not know.
    pub fn is_none(&self) -> bool {
        self.known.is_empty() && self.unknown.is_empty()
    }
}

impl std::ops::Deref for Hidden {
    type Target = BTreeSet<Tab>;
    fn deref(&self) -> &BTreeSet<Tab> {
        &self.known
    }
}

impl std::ops::DerefMut for Hidden {
    fn deref_mut(&mut self) -> &mut BTreeSet<Tab> {
        &mut self.known
    }
}

impl IntoIterator for Hidden {
    type Item = Tab;
    type IntoIter = std::collections::btree_set::IntoIter<Tab>;
    fn into_iter(self) -> Self::IntoIter {
        self.known.into_iter()
    }
}

impl Serialize for Hidden {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let words: Vec<&str> = self
            .known
            .iter()
            .map(|t| t.id())
            .chain(self.unknown.iter().map(String::as_str))
            .collect();
        words.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Hidden {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let words = Option::<Vec<String>>::deserialize(deserializer)?.unwrap_or_default();
        let mut hidden = Hidden::default();
        for word in words {
            match Tab::named(&word) {
                Some(tab) => {
                    hidden.known.insert(tab);
                }
                None => {
                    hidden.unknown.insert(word);
                }
            }
        }
        Ok(hidden)
    }
}

/// Is the account switched on? Root always is.
pub fn enabled(acc: &Account) -> bool {
    acc.is_native() || acc.meta.enabled
}

/// May a launch that names this account start on it?
pub fn may_launch(acc: &Account) -> bool {
    enabled(acc)
}

/// May cswap choose this account by itself: as the default, by `auto`, from
/// a list of names, as a switch target, as the next free account?
pub fn may_auto_pick(acc: &Account) -> bool {
    enabled(acc)
}

/// May its usage be fetched without anyone naming it: the dashboard's
/// rounds, a refresh of every account, the background sampler?
pub fn may_refresh_unasked(acc: &Account) -> bool {
    enabled(acc)
}

/// Does the account's own choice show it on `tab`? What the dialog ticks;
/// it counts only while the account is enabled.
pub fn chosen_on(acc: &Account, tab: Tab) -> bool {
    acc.is_native() || !acc.meta.hidden_in.contains(&tab)
}

/// Is the account listed, and counted, on `tab`? Not when it is disabled,
/// whatever it chose.
pub fn shown_on(acc: &Account, tab: Tab) -> bool {
    enabled(acc) && chosen_on(acc, tab)
}

/// How many of `accounts` `tab` leaves out: hidden there by choice, and
/// disabled.
pub fn left_out<'a>(accounts: impl IntoIterator<Item = &'a Account>, tab: Tab) -> (usize, usize) {
    accounts
        .into_iter()
        .filter(|a| !shown_on(a, tab))
        .fold((0, 0), |(hidden, off), a| {
            if enabled(a) {
                (hidden + 1, off)
            } else {
                (hidden, off + 1)
            }
        })
}

/// The short note a page with accounts left out shows, so its totals are
/// never partial without saying so: `2 hidden · 1 disabled`.
pub fn left_out_note<'a>(
    accounts: impl IntoIterator<Item = &'a Account>,
    tab: Tab,
) -> Option<String> {
    let (hidden, off) = left_out(accounts, tab);
    let parts: Vec<String> = [(hidden, "hidden"), (off, "disabled")]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, word)| format!("{n} {word}"))
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The refusal for a launch, a default or a switch that names a disabled
/// account.
pub fn refusal(acc: &Account) -> String {
    let key = acc.key();
    format!(
        "{key} ({}) is disabled. Enable it in the dashboard or run: cswap enable {key}",
        acc.title()
    )
}

/// `Ok` when a launch may start on `acc`, the refusal otherwise.
pub fn check_launch(acc: &Account) -> Result<()> {
    if !may_launch(acc) {
        bail!("{}", refusal(acc));
    }
    Ok(())
}

/// Root cannot be disabled or hidden: say so.
pub fn check_changeable(acc: &Account) -> Result<()> {
    if acc.is_native() {
        bail!(
            "{}'s root login is always enabled and shown: it is where a launch goes when nothing else is left",
            acc.harness.name()
        );
    }
    Ok(())
}

/// Where "Show in Tabs" stands for an account: on every page, on some, on
/// none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    All,
    Some,
    None,
}

/// From the account's own choices: a disabled account keeps them.
pub fn shown(acc: &Account) -> Shown {
    match Tab::ALL.iter().filter(|t| chosen_on(acc, **t)).count() {
        0 => Shown::None,
        n if n == Tab::ALL.len() => Shown::All,
        _ => Shown::Some,
    }
}

/// The pages the account chose to stay off, in the dialog's order.
pub fn hidden_tabs(acc: &Account) -> Vec<Tab> {
    Tab::ALL
        .into_iter()
        .filter(|t| !chosen_on(acc, *t))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Harness;
    use crate::store::AccountMeta;

    fn account(id: u32) -> Account {
        Account {
            harness: Harness::Claude,
            meta: AccountMeta {
                id,
                label: format!("a{id}"),
                ..AccountMeta::default()
            },
        }
    }

    #[test]
    fn a_new_or_old_account_is_on_and_shown_everywhere() {
        let acc = account(1);
        assert!(may_launch(&acc) && may_auto_pick(&acc) && may_refresh_unasked(&acc));
        assert!(Tab::ALL.iter().all(|t| shown_on(&acc, *t)));
        assert_eq!(shown(&acc), Shown::All);
        // A file from before the feature has neither field.
        let meta: AccountMeta = serde_json::from_value(serde_json::json!({"label": "x"})).unwrap();
        assert!(meta.enabled && meta.hidden_in.is_empty());
    }

    #[test]
    fn a_disabled_account_is_not_launched_picked_or_refreshed() {
        let mut acc = account(2);
        acc.meta.enabled = false;
        assert!(!may_launch(&acc));
        assert!(!may_auto_pick(&acc));
        assert!(!may_refresh_unasked(&acc));
        // It is on no page, but its own choices are kept for later.
        assert!(Tab::ALL.iter().all(|t| !shown_on(&acc, *t)));
        assert!(Tab::ALL.iter().all(|t| chosen_on(&acc, *t)));
        assert_eq!(shown(&acc), Shown::All);
        assert_eq!(left_out([&acc], Tab::Usage), (0, 1));
        assert_eq!(
            left_out_note([&acc], Tab::Usage).as_deref(),
            Some("1 disabled")
        );
        assert_eq!(
            check_launch(&acc).unwrap_err().to_string(),
            "claude-2 (a2) is disabled. Enable it in the dashboard or run: cswap enable claude-2"
        );
    }

    #[test]
    fn root_is_always_on_and_shown() {
        let mut root = account(0);
        root.meta.enabled = false;
        root.meta.hidden_in.insert(Tab::Usage);
        assert!(may_launch(&root) && may_auto_pick(&root) && may_refresh_unasked(&root));
        assert!(shown_on(&root, Tab::Usage));
        assert!(check_changeable(&root).is_err());
        assert!(check_changeable(&account(1)).is_ok());
    }

    #[test]
    fn each_page_is_asked_on_its_own_and_counted() {
        let mut a = account(1);
        a.meta.hidden_in.insert(Tab::Usage);
        let mut b = account(2);
        b.meta.hidden_in.extend(Tab::ALL);
        let c = account(3);
        assert!(!shown_on(&a, Tab::Usage) && shown_on(&a, Tab::Resets));
        assert_eq!(shown(&a), Shown::Some);
        assert_eq!(shown(&b), Shown::None);
        assert_eq!(hidden_tabs(&a), vec![Tab::Usage]);
        assert_eq!(left_out([&a, &b, &c], Tab::Usage), (2, 0));
        assert_eq!(left_out([&a, &b, &c], Tab::Overview), (1, 0));
        assert_eq!(
            left_out_note([&a, &b, &c], Tab::Usage).as_deref(),
            Some("2 hidden")
        );
        assert_eq!(left_out_note([&c], Tab::Usage), None);
        // Hidden but enabled: still fetched and sampled.
        assert!(may_refresh_unasked(&b) && may_auto_pick(&b));
        let mut d = account(4);
        d.meta.enabled = false;
        assert_eq!(
            left_out_note([&a, &b, &c, &d], Tab::Usage).as_deref(),
            Some("2 hidden · 1 disabled")
        );
    }

    #[test]
    fn what_a_newer_build_wrote_is_kept_through_a_save_here() {
        let mut meta: AccountMeta = serde_json::from_value(serde_json::json!({
            "enabled": false,
            "hidden_in": ["usage", "someday", "Resets"],
            "a_newer_field": {"on": true}
        }))
        .unwrap();
        assert!(!meta.enabled);
        assert_eq!(
            meta.hidden_in.clone().into_iter().collect::<Vec<_>>(),
            vec![Tab::Usage, Tab::Resets]
        );
        // Shown again on Usage here: the page only a newer build knows stays
        // hidden, and its field stays as it was.
        meta.hidden_in.remove(&Tab::Usage);
        let saved = serde_json::to_value(&meta).unwrap();
        assert_eq!(saved["hidden_in"], serde_json::json!(["resets", "someday"]));
        assert_eq!(saved["a_newer_field"], serde_json::json!({"on": true}));
        assert_eq!(saved["enabled"], serde_json::json!(false));
        let back: AccountMeta = serde_json::from_value(saved).unwrap();
        assert_eq!(back.hidden_in, meta.hidden_in);
        // Nothing hidden: no field at all.
        let plain = serde_json::to_value(AccountMeta::default()).unwrap();
        assert!(plain.get("hidden_in").is_none(), "{plain}");
        assert_eq!(Tab::named(" ANALYTICS "), Some(Tab::Analytics));
        assert_eq!(Tab::named("all"), None);
    }
}
