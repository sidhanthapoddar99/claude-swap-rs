//! Everything cswap keeps on disk, as typed JSON: the global settings, one
//! settings file per harness and one per account.
//!
//! Every write goes through a locked read-modify-write (`update_*`), because
//! the dashboard and a wrapped launch may touch the same file at once.

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Datelike, Months, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::harness::Harness;
use crate::model::{Grant, Snapshot, Source};
use crate::{fsx, paths};

pub const SCHEMA: u32 = 1;

// ------------------------------------------------------------ global settings

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub schema: u32,
    /// How often the open dashboard refetches usage. Wrapped launches never
    /// fetch; they read what the dashboard last stored.
    pub refresh_minutes: u64,
    /// Fetch stale accounts as soon as the dashboard opens.
    pub refresh_on_open: bool,
    pub mouse: bool,
    pub clock_24h: bool,
    pub reset_zones: Vec<String>,
    /// Paint cswap's own dark background. Off keeps the terminal's.
    pub paint_background: bool,
    /// The dashboard's colours: a name from `tui::theme::Scheme`.
    pub theme: String,
    /// Days of usage samples kept for the analytics page.
    pub history_days: u32,
    pub usage_sample_minutes: u64,
    pub usage_near_reset_minutes: u64,
    pub usage_near_reset_hours: u64,
    /// Auto-pick skips an account whose weekly usage is at or above this.
    pub auto_skip_above_pct: f64,
    /// Check GitHub for a newer cswap, at most once a day.
    pub update_check: bool,
    /// The agents each shell wraps, by shell name. A shell that is not here
    /// has no list of its own yet: see `shell::chosen`.
    pub shells: BTreeMap<String, Vec<String>>,
    /// Minutes between the saves of what runs in herdr that the layout asks
    /// for. 0: no save unless you ask.
    pub herdr_save_minutes: u64,
    /// The layout puts herdr right by itself when herdr's core started
    /// without the shims first on its `PATH`. Off: it only says so.
    pub herdr_fix_path: bool,
    /// Minutes an agent in herdr sits idle before the cswap layout puts it
    /// to sleep. 0: cswap puts none to sleep by itself, and brings none back
    /// asleep. See `herdr_sleep::by_itself`.
    pub herdr_sleep_minutes: u64,
    /// An agent pinned in the layout's agents list is not put to sleep, or
    /// brought back asleep, unless a person asks for it on that agent.
    pub herdr_pinned_awake: bool,
    /// After a stop of herdr, the saved agents come back asleep, so nothing
    /// loads until it is woken.
    pub herdr_restore_asleep: bool,
    /// A login service (`cswap herdr service`) brings the agents back after
    /// a reboot without a herdr window, and keeps the save current. Off: the
    /// service is removed, and only the layout does either.
    pub herdr_login_restore: bool,
    /// The layout's sidebar has a fastgate row, where fastgate is installed.
    pub herdr_fastgate: bool,
    /// The agents that have a PATH shim, by id. Empty: the feature is off.
    pub shims: Vec<String>,
    /// Login files cswap made itself to hold the shims' `PATH` line, so
    /// turning shims off can remove them again.
    pub shim_files_made: Vec<std::path::PathBuf>,
    /// PowerShell's profile, as the Windows installer found it. cswap cannot
    /// name it by itself: it moves with the version and the host program.
    pub powershell_profile: Option<std::path::PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            schema: SCHEMA,
            refresh_minutes: 10,
            refresh_on_open: true,
            mouse: true,
            clock_24h: true,
            reset_zones: crate::global::zone::DEFAULTS.map(String::from).into(),
            paint_background: true,
            theme: "violet".to_string(),
            history_days: 365,
            usage_sample_minutes: 30,
            usage_near_reset_minutes: 10,
            usage_near_reset_hours: 6,
            auto_skip_above_pct: 97.0,
            update_check: true,
            shells: BTreeMap::new(),
            herdr_save_minutes: 10,
            herdr_fix_path: true,
            herdr_sleep_minutes: 30,
            herdr_pinned_awake: true,
            herdr_restore_asleep: true,
            herdr_login_restore: true,
            herdr_fastgate: true,
            shims: Vec::new(),
            shim_files_made: Vec::new(),
            powershell_profile: None,
        }
    }
}

/// The lowest refresh interval offered. The usage endpoints are rate limited
/// per token, so the dashboard does not poll faster than this.
pub const MIN_REFRESH_MINUTES: u64 = 2;

impl Settings {
    fn clamp_intervals(&mut self) {
        self.refresh_minutes = self.refresh_minutes.max(MIN_REFRESH_MINUTES);
        self.usage_sample_minutes = self.usage_sample_minutes.max(MIN_REFRESH_MINUTES);
        self.usage_near_reset_minutes = self.usage_near_reset_minutes.max(MIN_REFRESH_MINUTES);
    }

    pub fn load() -> Result<Settings> {
        let mut s: Settings = fsx::read_json(&paths::settings_file())?.unwrap_or_default();
        s.clamp_intervals();
        Ok(s)
    }

    pub fn update(f: impl FnOnce(&mut Settings)) -> Result<Settings> {
        fsx::with_lock(&paths::root(), || {
            let mut s = Settings::load()?;
            f(&mut s);
            s.clamp_intervals();
            fsx::write_json(&paths::settings_file(), &s)?;
            Ok(s)
        })
    }
}

// ----------------------------------------------------------- harness settings

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncSettings {
    /// Mirror the native config dir into each account before every launch.
    pub enabled: bool,
    /// Extra names kept private to each account, on top of the built-in list.
    pub exclude: Vec<String>,
    pub last_synced: Option<DateTime<Utc>>,
    pub last_checked: Option<DateTime<Utc>>,
}

impl Default for SyncSettings {
    fn default() -> Self {
        SyncSettings {
            enabled: true,
            exclude: Vec::new(),
            last_synced: None,
            last_checked: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HarnessSettings {
    pub schema: u32,
    /// From before wrapping was chosen per shell. It is only the starting
    /// point for a shell that has no list of its own: see `shell::chosen`.
    pub wrapped: bool,
    /// The default: which account a launch that names none starts on. `root`
    /// (the agent's own login), `auto`, or an account id.
    #[serde(alias = "default")]
    pub start: String,
    /// Path to the real binary, when it is not the first one on `PATH`.
    pub binary: Option<String>,
    /// Print one line on stderr saying which account a launch uses.
    pub announce: bool,
    /// Identify as the agent's own CLI on the one read that needs it. Claude
    /// lists reset grants only to its CLI; off means no grant details.
    pub cli_identity: bool,
    /// Trust a folder at launch where the agent supports it.
    pub trust_folder: bool,
    /// The permission mode and sandbox cswap adds when the launch leaves them open.
    pub start_mode: Option<String>,
    pub sandbox: Option<String>,
    pub sync: SyncSettings,
    /// The agent's instruction file is a link to `~/.cswap/instructions.md`.
    pub share_instructions: bool,
}

impl Default for HarnessSettings {
    fn default() -> Self {
        HarnessSettings {
            schema: SCHEMA,
            wrapped: true,
            start: "root".to_string(),
            binary: None,
            announce: true,
            cli_identity: true,
            trust_folder: false,
            start_mode: None,
            sandbox: None,
            sync: SyncSettings::default(),
            share_instructions: false,
        }
    }
}

impl HarnessSettings {
    pub fn load(h: Harness) -> Result<HarnessSettings> {
        let mut s: HarnessSettings =
            fsx::read_json(&paths::harness_settings(h.id()))?.unwrap_or_default();
        // The words earlier builds stored for the agent's own login.
        if matches!(s.start.as_str(), "native" | "default" | "") {
            s.start = "root".to_string();
        }
        Ok(s)
    }

    /// Read, change and save under the agent's settings lock, for a change
    /// that must read other files first. Saved only when `f` succeeds and
    /// changed something.
    pub fn locked<T>(h: Harness, f: impl FnOnce(&mut HarnessSettings) -> Result<T>) -> Result<T> {
        let file = paths::harness_settings(h.id());
        let dir = file.parent().expect("has a parent").to_path_buf();
        fsx::with_lock(&dir, || {
            let mut s = HarnessSettings::load(h)?;
            let before = serde_json::to_value(&s)?;
            let out = f(&mut s)?;
            if serde_json::to_value(&s)? != before {
                fsx::write_json(&file, &s)?;
            }
            Ok(out)
        })
    }

    pub fn update(h: Harness, f: impl FnOnce(&mut HarnessSettings)) -> Result<HarnessSettings> {
        let file = paths::harness_settings(h.id());
        let dir = file.parent().expect("has a parent").to_path_buf();
        fsx::with_lock(&dir, || {
            let mut s = HarnessSettings::load(h)?;
            f(&mut s);
            fsx::write_json(&file, &s)?;
            Ok(s)
        })
    }
}

// -------------------------------------------------------------------- account

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Identity {
    pub email: Option<String>,
    /// Claude's person UUID, Codex's workspace ID, or Grok's user ID.
    pub account_id: Option<String>,
    /// Codex's person ID, independent of the selected workspace.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    /// Claude's organization UUID, including for personal logins.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub org_id: Option<String>,
    pub org: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cycle {
    Monthly,
    Yearly,
    #[serde(other)]
    Unknown,
}

impl Cycle {
    pub fn label(self) -> &'static str {
        match self {
            Cycle::Monthly => "monthly",
            Cycle::Yearly => "yearly",
            Cycle::Unknown => "unknown",
        }
    }
}

/// The subscription behind an account. No vendor reports all of this, so the
/// parts a fetch cannot fill are typed in by hand and kept.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Billing {
    #[serde(default, deserialize_with = "known_cycle")]
    pub cycle: Option<Cycle>,
    /// A renewal date. When it has passed and the plan renews, the next one is
    /// worked out from the cycle.
    pub renews_on: Option<NaiveDate>,
    /// False for a cancelled plan: `renews_on` is then the day it ends.
    pub cancelled: bool,
    pub source: Source,
}

fn known_cycle<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Cycle>, D::Error> {
    Ok(Option::<Cycle>::deserialize(deserializer)?.filter(|cycle| *cycle != Cycle::Unknown))
}

impl Billing {
    /// The next renewal (or end) date on or after `today`.
    pub fn next(&self, today: NaiveDate) -> Option<NaiveDate> {
        let mut date = self.renews_on?;
        if self.cancelled {
            return Some(date);
        }
        let step = match self.cycle {
            Some(Cycle::Monthly) => Months::new(1),
            Some(Cycle::Yearly) => Months::new(12),
            _ => return (date >= today).then_some(date),
        };
        // Step from the original date each time, so the 31st does not drift to
        // the 28th for the rest of the year after one February.
        let anchor = date;
        let mut n = 0u32;
        while date < today && n < 2400 {
            n += 1;
            date = anchor.checked_add_months(Months::new(step.as_u32() * n))?;
        }
        Some(date)
    }

    /// Has a cancelled plan already run out?
    pub fn ended(&self, today: NaiveDate) -> bool {
        self.cancelled && self.renews_on.is_some_and(|d| d < today)
    }
}

/// The outcome of the last usage fetch, kept so every other part of cswap can
/// work offline.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Refresh {
    pub last_attempt: Option<DateTime<Utc>>,
    pub last_success: Option<DateTime<Utc>>,
    pub error: Option<String>,
    /// The last failure needs the user (an expired or rejected login). The
    /// dashboard stops polling until the login changes.
    pub needs_user: bool,
    /// Do not ask again before this time (set after a rate limit).
    pub retry_at: Option<DateTime<Utc>>,
    pub data: Option<Snapshot>,
}

/// The outcome of the last link sync for this account.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncState {
    pub last_synced: Option<DateTime<Utc>>,
    pub last_checked: Option<DateTime<Utc>>,
    pub linked: usize,
    pub private: usize,
    /// Names where a real file sits in the way of a link.
    pub shadowed: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountMeta {
    pub schema: u32,
    pub harness: String,
    /// 0 is the agent's own login, its default; cswap accounts count from 1.
    pub id: u32,
    /// The account's name. Every cswap account has one. The default has none.
    pub label: String,
    /// More names the account answers to.
    pub aliases: Vec<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub last_used: Option<DateTime<Utc>>,
    pub identity: Identity,
    pub plan: Option<String>,
    pub plan_source: Source,
    pub billing: Billing,
    /// Resets entered by hand. Ones the API reports live in `refresh.data`.
    pub grants: Vec<Grant>,
    pub refresh: Refresh,
    pub sync: SyncState,
    /// Off: never picked, launched or refreshed by itself. See `access`.
    pub enabled: bool,
    /// The dashboard pages that leave this account out. See `access`.
    #[serde(skip_serializing_if = "crate::access::Hidden::is_none")]
    pub hidden_in: crate::access::Hidden,
    /// Fields only a newer cswap knows, written back as they were.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for AccountMeta {
    fn default() -> Self {
        AccountMeta {
            schema: SCHEMA,
            harness: String::new(),
            id: 0,
            label: String::new(),
            aliases: Vec::new(),
            created_at: None,
            last_used: None,
            identity: Identity::default(),
            plan: None,
            plan_source: Source::Api,
            billing: Billing::default(),
            grants: Vec::new(),
            refresh: Refresh::default(),
            sync: SyncState::default(),
            enabled: true,
            hidden_in: Default::default(),
            extra: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Account {
    pub harness: Harness,
    pub meta: AccountMeta,
}

pub fn key_of(h: Harness, id: u32) -> String {
    format!("{}-{id}", h.id())
}

impl Account {
    fn read_meta(file: &Path, harness: Harness) -> Result<Option<AccountMeta>> {
        let mut meta = fsx::read_json::<AccountMeta>(file)?;
        if harness == Harness::Agy {
            if let Some(snapshot) = meta.as_mut().and_then(|m| m.refresh.data.as_mut()) {
                crate::harness::agy::clear_unused_windows(snapshot);
            }
        }
        Ok(meta)
    }

    pub fn key(&self) -> String {
        key_of(self.harness, self.meta.id)
    }

    pub fn is_native(&self) -> bool {
        self.meta.id == 0
    }

    pub fn dir(&self) -> PathBuf {
        paths::account_dir(&self.key())
    }

    /// The directory the harness reads: the native one for account 0, the
    /// account's own `config_dir` otherwise.
    pub fn config_dir(&self) -> PathBuf {
        if self.is_native() {
            self.harness.native_dir()
        } else {
            self.dir().join("config_dir")
        }
    }

    /// Is there a login in the directory the agent reads? Disk only. The one
    /// check a launch, the lists and the dashboard all use, so a list never
    /// calls an account ready that a launch calls signed out.
    pub fn signed_in(&self) -> bool {
        self.harness.logged_in(&self.config_dir())
    }

    /// What to call this account in a list: its name. The agent's own login
    /// is `root`.
    pub fn title(&self) -> String {
        if self.is_native() {
            "root".to_string()
        } else if !self.meta.label.is_empty() {
            self.meta.label.clone()
        } else if let Some(e) = &self.meta.identity.email {
            e.clone()
        } else {
            self.key()
        }
    }

    pub fn email(&self) -> &str {
        self.meta.identity.email.as_deref().unwrap_or("")
    }

    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.meta.refresh.data.as_ref()
    }

    /// Every unexpired reset this account can still spend: the ones entered by
    /// hand and the ones the API reported.
    pub fn grants(&self, now: DateTime<Utc>) -> Vec<Grant> {
        let api = self
            .snapshot()
            .map(|s| s.grants.clone())
            .unwrap_or_default();
        self.meta
            .grants
            .iter()
            .cloned()
            .chain(api)
            .filter(|g| !g.expired(now) && g.count > 0)
            .collect()
    }

    /// Does `sel` name this account? Matches the id, the key, the label, an
    /// alias or the email, ignoring case.
    pub fn matches(&self, sel: &str) -> bool {
        let sel = sel.trim().to_lowercase();
        if sel.is_empty() {
            return false;
        }
        // `root` is the word; the other two are what earlier builds called it.
        if self.is_native() && matches!(sel.as_str(), "root" | "native" | "default") {
            return true;
        }
        sel == self.meta.id.to_string()
            || sel == self.key()
            || (!self.meta.label.is_empty() && sel == self.meta.label.to_lowercase())
            || self.meta.aliases.iter().any(|a| a.to_lowercase() == sel)
            || self.email().to_lowercase() == sel
    }

    fn file(&self) -> PathBuf {
        self.dir().join("settings.json")
    }

    /// Re-read this account from disk, change it and write it back, all under
    /// the account's lock. `self` is replaced with what was written.
    pub fn update(&mut self, f: impl FnOnce(&mut AccountMeta)) -> Result<()> {
        let (dir, file, harness, id) = (self.dir(), self.file(), self.harness, self.meta.id);
        // A cswap account lives in its directory. If that is gone the account
        // was removed, perhaps while a fetch for it was still in flight, and
        // writing now would bring an empty shell of it back. (The native
        // login has no directory until something is stored about it.)
        if !self.is_native() && !dir.is_dir() {
            anyhow::bail!("{} no longer exists", self.key());
        }
        let meta = fsx::with_lock(&dir, || {
            let mut meta = Self::read_meta(&file, harness)?.unwrap_or_else(|| self.meta.clone());
            f(&mut meta);
            meta.schema = SCHEMA;
            meta.harness = harness.id().to_string();
            meta.id = id;
            fsx::write_json(&file, &meta)?;
            Ok(meta)
        })?;
        self.meta = meta;
        Ok(())
    }
}

/// A label has to be typeable after `--cswap=`, and must not read as an id or
/// a reserved word.
pub fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 32
        && label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !label.chars().all(|c| c.is_ascii_digit())
        && !matches!(
            label.to_lowercase().as_str(),
            "root" | "native" | "default" | "auto" | "select"
        )
}

// ------------------------------------------------------------------- registry

/// Every account cswap knows, native ones included, ordered by harness then id.
#[derive(Debug, Clone, Default)]
pub struct Registry {
    pub accounts: Vec<Account>,
    unreadable: BTreeSet<(Harness, u32)>,
}

#[derive(Debug)]
pub struct UnreadableAccount(String);

impl std::fmt::Display for UnreadableAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "cannot use account {}: its settings.json could not be loaded",
            self.0
        )
    }
}

impl std::error::Error for UnreadableAccount {}

fn warn_unreadable(name: &str, file: &Path, error: &anyhow::Error) {
    // Refresh, usage and the dashboard may all load the registry more than
    // once in one process. Keep the diagnostic on stderr and print it once.
    static WARNED: OnceLock<Mutex<BTreeSet<PathBuf>>> = OnceLock::new();
    let first = WARNED
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|lock| lock.into_inner())
        .insert(file.to_owned());
    if first {
        let _ = writeln!(
            std::io::stderr().lock(),
            "cswap: skipping account {name}: {error:#}"
        );
    }
}

impl Registry {
    pub fn from_accounts(accounts: Vec<Account>) -> Registry {
        Registry {
            accounts,
            ..Registry::default()
        }
    }

    pub fn load() -> Result<Registry> {
        let mut reg = Registry::default();
        if let Ok(rd) = fs::read_dir(paths::accounts_dir()) {
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                let Some((h, id)) = parse_key(&name) else {
                    continue;
                };
                let file = entry.path().join("settings.json");
                let meta = match Account::read_meta(&file, h) {
                    Ok(Some(meta)) => Ok(meta),
                    Ok(None) if id != 0 && entry.path().join("config_dir").is_dir() => {
                        Err(anyhow::anyhow!("{} is missing", file.display()))
                    }
                    Ok(None) => continue,
                    Err(error) => Err(error),
                };
                let mut meta = match meta {
                    Ok(meta) => meta,
                    Err(error) => {
                        reg.unreadable.insert((h, id));
                        warn_unreadable(&name, &file, &error);
                        continue;
                    }
                };
                meta.harness = h.id().to_string();
                meta.id = id;
                reg.accounts.push(Account { harness: h, meta });
            }
        }
        // The native login of each installed harness is account 0, whether or
        // not cswap has stored anything about it yet.
        for h in Harness::ALL {
            let known = reg.unreadable.contains(&(h, 0)) || reg.of(h).any(Account::is_native);
            if !known && h.native_dir().is_dir() {
                reg.accounts.push(Account {
                    harness: h,
                    meta: AccountMeta {
                        harness: h.id().to_string(),
                        ..AccountMeta::default()
                    },
                });
            }
        }
        reg.accounts.sort_by_key(|a| (a.harness.order(), a.meta.id));
        Ok(reg)
    }

    pub fn unreadable_keys(&self, harness: Harness) -> impl Iterator<Item = String> + '_ {
        self.unreadable
            .iter()
            .filter(move |(h, _)| *h == harness)
            .map(|&(h, id)| key_of(h, id))
    }

    pub fn of(&self, h: Harness) -> impl Iterator<Item = &Account> {
        self.accounts.iter().filter(move |a| a.harness == h)
    }

    /// The folder `sub` of every account of `h` that has one, each folder
    /// once: the accounts of an agent usually share one through a link.
    /// `own`'s comes first, when it is an account of `h`.
    pub fn shared_dirs(&self, h: Harness, sub: &str, own: Option<&Account>) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = Vec::new();
        let first = own.filter(|a| a.harness == h);
        for acc in first.into_iter().chain(self.of(h)) {
            if let Ok(dir) = acc.config_dir().join(sub).canonicalize() {
                if !dirs.contains(&dir) {
                    dirs.push(dir);
                }
            }
        }
        dirs
    }

    /// The accounts cswap holds: every one but the agents' own logins.
    pub fn profiles(&self) -> impl Iterator<Item = &Account> {
        self.accounts.iter().filter(|a| !a.is_native())
    }

    /// The agents' own logins, one per installed agent.
    pub fn roots(&self) -> impl Iterator<Item = &Account> {
        self.accounts.iter().filter(|a| a.is_native())
    }

    pub fn get(&self, key: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.key() == key)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Account> {
        self.accounts.iter_mut().find(|a| a.key() == key)
    }

    /// Resolve what the user typed to one account of `h`.
    pub fn find(&self, h: Harness, sel: &str) -> Result<&Account> {
        let key = sel.trim().to_ascii_lowercase();
        let id = match key.as_str() {
            "root" | "native" | "default" => Some(0),
            _ => key.parse::<u32>().ok().or_else(|| {
                let (agent, id) = parse_key(&key)?;
                (agent == h).then_some(id)
            }),
        };
        if let Some(id) = id.filter(|id| self.unreadable.contains(&(h, *id))) {
            return Err(UnreadableAccount(key_of(h, id)).into());
        }
        let hits: Vec<&Account> = self.of(h).filter(|a| a.matches(sel)).collect();
        match hits.as_slice() {
            [one] => Ok(one),
            [] => {
                let known: Vec<String> = self
                    .of(h)
                    .map(|a| format!("{} ({})", a.meta.id, a.title()))
                    .collect();
                bail!(
                    "no {} account matches '{sel}'. Known: {}",
                    h.name(),
                    if known.is_empty() {
                        "none".to_string()
                    } else {
                        known.join(", ")
                    }
                )
            }
            // An exact id always wins over a label or email that also matches.
            many => many
                .iter()
                .find(|a| a.meta.id.to_string() == sel.trim())
                .copied()
                .with_context(|| format!("'{sel}' matches more than one {} account", h.name())),
        }
    }

    /// Resolve `<harness>-<id>`, or a selector qualified as `<harness>:<sel>`,
    /// or a bare selector that matches exactly one account across harnesses.
    pub fn find_any(&self, text: &str) -> Result<&Account> {
        if let Some(acc) = self.get(text) {
            return Ok(acc);
        }
        if let Some((h, id)) = parse_key(&text.trim().to_ascii_lowercase()) {
            if self.unreadable.contains(&(h, id)) {
                return Err(UnreadableAccount(key_of(h, id)).into());
            }
        }
        if let Some((h, sel)) = text.split_once(':') {
            if let Some(h) = Harness::from_id(h) {
                return self.find(h, sel);
            }
        }
        let hits: Vec<&Account> = self.accounts.iter().filter(|a| a.matches(text)).collect();
        match hits.as_slice() {
            [one] => Ok(one),
            [] => bail!("no account matches '{text}' (see `cswap list`)"),
            _ => bail!(
                "'{text}' matches several accounts; name one as <harness>-<id>, such as {}",
                hits[0].key()
            ),
        }
    }

    pub fn next_id(&self, h: Harness) -> u32 {
        self.of(h)
            .map(|a| a.meta.id)
            .chain(
                self.unreadable
                    .iter()
                    .filter(|(agent, _)| *agent == h)
                    .map(|(_, id)| *id),
            )
            .max()
            .unwrap_or(0)
            + 1
    }

    /// Is `label` free within `h` (ignoring the account `except`)?
    pub fn label_free(&self, h: Harness, label: &str, except: Option<u32>) -> bool {
        !self
            .of(h)
            .filter(|a| Some(a.meta.id) != except)
            .any(|a| a.matches(label))
    }
}

pub fn parse_key(key: &str) -> Option<(Harness, u32)> {
    let (h, id) = key.rsplit_once('-')?;
    Some((Harness::from_id(h)?, id.parse().ok()?))
}

/// Today's date in the local timezone.
pub fn today() -> NaiveDate {
    let now = chrono::Local::now();
    NaiveDate::from_ymd_opt(now.year(), now.month(), now.day()).expect("valid date")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn monthly_renewal_rolls_forward_without_drifting() {
        let b = Billing {
            cycle: Some(Cycle::Monthly),
            renews_on: Some(d(2026, 1, 31)),
            ..Billing::default()
        };
        assert_eq!(b.next(d(2026, 2, 10)), Some(d(2026, 2, 28)));
        // Still anchored on the 31st after February.
        assert_eq!(b.next(d(2026, 3, 1)), Some(d(2026, 3, 31)));
        assert_eq!(b.next(d(2026, 1, 31)), Some(d(2026, 1, 31)));
    }

    #[test]
    fn yearly_renewal_and_cancelled_plans() {
        let mut b = Billing {
            cycle: Some(Cycle::Yearly),
            renews_on: Some(d(2025, 6, 15)),
            ..Billing::default()
        };
        assert_eq!(b.next(d(2026, 11, 11)), Some(d(2027, 6, 15)));
        b.cancelled = true;
        assert_eq!(b.next(d(2026, 11, 11)), Some(d(2025, 6, 15)));
        assert!(b.ended(d(2026, 11, 11)));
    }

    #[test]
    fn labels_cannot_look_like_ids_or_reserved_words() {
        assert!(valid_label("work"));
        assert!(valid_label("max-20x"));
        assert!(!valid_label("2"));
        assert!(!valid_label("auto"));
        assert!(!valid_label("Native"));
        assert!(!valid_label("has space"));
    }

    #[test]
    fn keys_parse_back() {
        assert_eq!(parse_key("claude-2"), Some((Harness::Claude, 2)));
        assert_eq!(parse_key("nope-2"), None);
        assert_eq!(parse_key("claude-x"), None);
    }

    #[test]
    fn future_enum_values_do_not_make_account_settings_unreadable() {
        let meta: AccountMeta = serde_json::from_value(serde_json::json!({
            "plan_source": "future_source",
            "billing": {"cycle": "every_quarter", "renews_on": "2026-12-31", "source": "future_source"},
            "grants": [{"scope": "weekly", "source": "future_source"}],
            "refresh": {"data": {
                "fetched_at": "2026-12-01T00:00:00Z",
                "windows": [{"kind": "future_quota_window", "label": "later", "used_pct": 90.0}],
                "grants": [{"scope": "week", "source": "future_source"}],
                "renewal_hint": {"cycle": "every_quarter", "source": "future_source"}
            }}
        })).unwrap();
        assert_eq!(meta.plan_source, Source::Manual);
        assert_eq!(meta.billing.cycle, None);
        assert_eq!(meta.billing.source, Source::Manual);
        assert_eq!(meta.billing.next(d(2026, 12, 30)), Some(d(2026, 12, 31)));
        assert_eq!(meta.billing.next(d(2027, 1, 1)), None);
        assert_eq!(meta.grants[0].source, Source::Manual);
        let snap = meta.refresh.data.unwrap();
        assert_eq!(snap.windows[0].kind, crate::model::WindowKind::Other);
        assert!(snap.blocking(snap.fetched_at).is_none());
        assert_eq!(snap.grants[0].source, Source::Manual);
        let renewal = snap.renewal_hint.unwrap();
        assert_eq!(renewal.cycle, None);
        assert_eq!(renewal.source, Source::Manual);
    }

    /// A settings file from before a herdr setting gets its default, and
    /// keeps it and what else was in the file when something is saved.
    #[test]
    fn a_settings_file_without_the_fastgate_setting_shows_the_row() {
        let _sb = crate::testutil::Sandbox::new();
        fsx::write_json(
            &paths::settings_file(),
            &serde_json::json!({"herdr_sleep_minutes": 60}),
        )
        .unwrap();
        assert!(Settings::load().unwrap().herdr_fastgate);
        Settings::update(|s| s.herdr_fastgate = false).unwrap();
        let s = Settings::load().unwrap();
        assert!(!s.herdr_fastgate);
        assert_eq!(s.herdr_sleep_minutes, 60);
    }
}
