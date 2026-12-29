//! The dashboard's state, and everything a key press or a click can do to it.
//!
//! Disk is the source of truth. Every action writes through `store` or
//! `manage` and then reloads, so the dashboard, the command line and a wrapped
//! launch can never disagree for longer than one reload.

use anyhow::Result;
use chrono::{DateTime, Duration as ChronoDuration, NaiveDate, Utc};
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{mpsc::Sender, Arc};
use std::time::{Duration, Instant};

use super::pages;
use super::theme::Theme;
use super::widgets::Hits;
use crate::access::{self, Tab};
use crate::harness::{launch, Harness, Local};
use crate::health::{self, Check};
use crate::manage::SignIn;
use crate::model::{Grant, Source};
use crate::sessions::{self, Live};
use crate::store::{Account, Cycle, HarnessSettings, Registry, Settings};
use crate::suggest::{self, Pick};
use crate::sync::{self, Report};
use crate::{extensions, manage, paths, refresh, store, update};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Page {
    Overview,
    Usage,
    Resets,
    Accounts,
    Root,
    Sync,
    Instructions,
    Sessions,
    Analytics,
    Health,
    Integrations,
    Settings,
    Help,
}

impl Page {
    /// In the order of the menu, which is also the order of the number keys.
    pub const ALL: [Page; 13] = [
        Page::Overview,
        Page::Usage,
        Page::Resets,
        Page::Accounts,
        Page::Root,
        Page::Sync,
        Page::Instructions,
        Page::Sessions,
        Page::Analytics,
        Page::Health,
        Page::Integrations,
        Page::Settings,
        Page::Help,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Page::Overview => "Overview",
            Page::Usage => "Usage",
            Page::Accounts => "Accounts",
            Page::Root => "Root",
            Page::Sessions => "Sessions",
            Page::Resets => "Resets",
            Page::Sync => "Sync",
            Page::Instructions => "Instructions",
            Page::Analytics => "Analytics",
            Page::Health => "Health",
            Page::Integrations => "Integrations",
            Page::Settings => "Settings",
            Page::Help => "Help",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Page::Overview => "what to use next, and every account at a glance",
            Page::Usage => "how much of each limit is used, and when it resets",
            Page::Accounts => "add, sign in, name and remove accounts",
            Page::Root => "each agent's own login, the one it had before cswap",
            Page::Sessions => "the agents running right now",
            Page::Resets => "spares, deadlines and expected global resets",
            Page::Sync => "what each account shares with the agent's own config dir",
            Page::Instructions => "one instruction file that every agent reads · view only",
            Page::Analytics => "how much of each limit went, and what this computer got from it",
            Page::Health => "checks for the problems that are otherwise silent",
            Page::Integrations => {
                "cswap inside other programs · fetched from GitHub when you install one"
            }
            Page::Settings => "the dashboard, every agent's options, and the shells that wrap them",
            Page::Help => "starting an agent on an account, cswap's words, and every key",
        }
    }

    /// The key that jumps to this page: 1 to 9 down the menu, `I` for
    /// Instructions, `i` for Integrations, 0 for Settings and `?` for Help.
    pub fn hotkey(self) -> char {
        match self {
            Page::Help => '?',
            Page::Instructions => 'I',
            Page::Integrations => 'i',
            Page::Settings => '0',
            _ => {
                // The pages with a letter of their own do not use up a digit.
                let n = Page::ALL[..self.index()]
                    .iter()
                    .filter(|p| !matches!(p, Page::Instructions))
                    .count();
                char::from_digit(n as u32 + 1, 10).unwrap_or('1')
            }
        }
    }

    pub fn index(self) -> usize {
        Page::ALL.iter().position(|p| *p == self).unwrap_or(0)
    }

    /// The account choice of "Show in tabs" this page follows, if any.
    pub fn tab(self) -> Option<Tab> {
        match self {
            Page::Overview => Some(Tab::Overview),
            Page::Analytics => Some(Tab::Analytics),
            Page::Usage => Some(Tab::Usage),
            Page::Resets => Some(Tab::Resets),
            _ => None,
        }
    }

    /// The page a word on the command line names: its title, in any case.
    pub fn named(word: &str) -> Option<Page> {
        Page::ALL
            .into_iter()
            .find(|p| p.title().eq_ignore_ascii_case(word.trim()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Nav,
    Main,
}

/// Everything a key or a click can ask for.
#[derive(Debug, Clone)]
pub enum Action {
    GlobalEdit(Option<u64>),
    GlobalAccount(String),
    GlobalToggle(usize),
    GlobalManage,
    GlobalField(usize),
    GlobalSave,
    GlobalConfirm,
    GlobalRemove(u64),
    Go(Page),
    /// Select a row of the current page; a second click on it opens it.
    Row(usize),
    Activate,
    RefreshAll,
    Refresh(String),
    AddAccount,
    /// Ask for the new account's name; the text is a suggestion.
    NewAccountName(Harness, String),
    /// Make an account for the login an agent's root holds.
    NewFromRoot(String),
    AccountMenu(String),
    QuotaModels(String),
    Login(String),
    /// Ask where to sign in to this account.
    DoLogin(String),
    SignIn(String, SignIn),
    /// Create an account with this name and sign in to it.
    CreateAccount(Harness, String, SignIn),
    Remove(String),
    DoRemove(String),
    EditLabel(String),
    EditAliases(String),
    EditPlan(String),
    EditBilling(String),
    /// Open the dialog that enables an account and picks its pages.
    Visibility(String),
    BillingCycle(String, NaiveDate, Option<Cycle>),
    BillingSave(String, NaiveDate, Option<Cycle>, bool),
    AddGrant(String),
    ClearGrants(String),
    SetDefault(String),
    Launch(String),
    SyncAll,
    SyncOne(String),
    Repair(String),
    /// Enter on a row of the Instructions page.
    InstructionsOpen,
    /// What can be done about one agent's instruction file.
    InstructionsMenu(Harness),
    /// Ask before a change to the instruction files.
    InstructionsAsk(InstrOp),
    InstructionsDo(InstrOp),
    DoRepair(String),
    SettingsTab(usize),
    /// Show one of the Analytics page's tabs.
    AnalyticsTab(usize),
    GlobalDetail(usize),
    /// Pick the time filter every Analytics tab shows, by its place on the
    /// bar.
    AnalyticsFilter(usize),
    /// Count by the day or by the week.
    AnalyticsPer(usize),
    /// Move the window through time back to now.
    AnalyticsNow,
    /// The plot of a chart over time. The mouse handling reads the place in
    /// it; as a key hint it does nothing.
    AnalyticsChart,
    /// The cycle table, and one of its rows.
    AnalyticsCycles,
    AnalyticsCycle(usize),
    /// Filter to a cycle at once, as Enter on its row does.
    AnalyticsCyclePick(usize),
    /// The next of the time filters.
    AnalyticsNextFilter,
    /// Pick the Analytics selector's row from a list on a tab: a click picks
    /// as on the selector, while the wheel over it scrolls the tab's list.
    AnalyticsAccount(usize),
    /// Pick how the Tokens chart splits each day.
    AnalyticsGroup(usize),
    /// Pick a bar of the Tokens chart, counted back from the newest.
    AnalyticsPick(usize),
    /// Read the agents' logs and the samples again.
    AnalyticsReload,
    OpenSettingsPicker(usize),
    PermissionChoice(pages::settings::Id, Option<&'static str>),
    /// -1 and +1 step a value; 0 activates the row (toggle or edit).
    SettingChange(i32),
    ModalPick(usize),
    /// Tick or clear one box of a list of ticks.
    Tick(usize),
    /// A click that lands on a dialog and on nothing in it.
    Ignore,
    ModalOk,
    ModalCancel,
    Help,
    /// What can be done with the selected integration.
    IntegrationMenu,
    /// Fetch the herdr layout and put it into herdr's folder.
    InstallHerdr,
    /// Ask the running herdr to show the cswap layout.
    ShowHerdr,
    /// Restart herdr's core with cswap's shims first on its PATH.
    FixHerdrPath,
    /// Run an agent's installer or update command, in the terminal the
    /// dashboard steps away from. Carries the confirmed plan so what runs
    /// matches what was shown.
    InstallAgent(Harness, crate::agent_install::Plan),
    /// One step back: from the page to the menu, from the menu out.
    Back,
}

/// Menu items in groups: the first item of each group carries its title.
fn grouped(groups: Vec<(&'static str, Vec<ChoiceItem>)>) -> Vec<ChoiceItem> {
    groups
        .into_iter()
        .flat_map(|(heading, mut items)| {
            if let Some(first) = items.first_mut() {
                first.heading = Some(heading);
            }
            items
        })
        .collect()
}

/// What "Set as default" means, said beside it in a menu.
fn default_detail(bin: &str, is_default: bool) -> String {
    if is_default {
        "it already is".to_string()
    } else {
        format!("what `cswap {bin}` starts on")
    }
}

/// What to do with the text an input modal collected.
#[derive(Debug, Clone)]
pub enum Then {
    CreateAccount(Harness),
    Label(String),
    Aliases(String),
    Plan(String),
    BillingDate(String),
    GrantExpiry(String),
    Setting(pages::settings::Id),
}

#[derive(Debug, Clone)]
pub struct ChoiceItem {
    /// The title of the group this item starts. An empty one only sets the
    /// item apart from the group above it.
    pub heading: Option<&'static str>,
    pub label: String,
    pub detail: String,
    pub enabled: bool,
    pub key: Option<char>,
    pub action: Action,
}

/// One box in a list of ticks.
#[derive(Debug, Clone)]
pub struct TickItem {
    /// What the tick stands for, such as an agent's id.
    pub id: String,
    pub label: String,
    pub detail: String,
    pub enabled: bool,
    /// Ticked when the dialog opened: what is saved now.
    pub was: bool,
    pub on: bool,
}

/// What a list of ticks is for.
#[derive(Debug, Clone)]
pub enum Ticks {
    /// The agents a shell wraps.
    Shell(String),
    /// The agents that have a PATH shim.
    Shims,
}

/// A change to the shared instruction file or an agent's link to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstrOp {
    /// Link every agent in one go: the main file, missing folders, links.
    SyncAll,
    /// Link one agent; its folder is made first when it has none.
    Share(Harness),
    Unshare(Harness),
    Repair(Harness),
    Take(Harness),
    Restore,
    /// Put cswap's own section into the main file (or bring it up to
    /// date), or take it out.
    Section(bool),
}

#[derive(Debug, Clone)]
pub enum Modal {
    Global(Box<super::global::Form>),
    Choice {
        title: String,
        hint: String,
        items: Vec<ChoiceItem>,
        sel: usize,
    },
    Permissions {
        title: String,
        items: Vec<ChoiceItem>,
        marks: Vec<pages::settings::PermissionMark>,
        sel: usize,
        current: usize,
        inherited_sandbox: bool,
    },
    /// Boxes to tick. Nothing changes until it is saved.
    Ticks {
        title: String,
        hint: String,
        items: Vec<TickItem>,
        sel: usize,
        then: Ticks,
    },
    Input {
        title: String,
        prompt: String,
        value: String,
        hint: String,
        error: Option<String>,
        then: Then,
    },
    Confirm {
        title: String,
        body: Vec<String>,
        yes: String,
        danger: bool,
        action: Box<Action>,
        on_cancel: Option<Box<Modal>>,
    },
    Info {
        title: String,
        body: Vec<String>,
    },
    /// Enable an account and pick the pages that show it. Each toggle
    /// saves at once; the boxes are read from the account as it is now.
    Visibility {
        key: String,
        sel: usize,
    },
    Models {
        title: String,
        body: Vec<String>,
        offset: usize,
    },
    /// Text or Markdown to read, scrolled by `offset` lines.
    Doc {
        title: String,
        note: String,
        text: String,
        plain: bool,
        offset: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Info,
    Good,
    Warn,
    Bad,
}

pub struct Toast {
    pub text: String,
    pub tone: Tone,
    pub at: Instant,
}

pub enum Msg {
    Refreshed {
        key: String,
        error: Option<String>,
    },
    /// The answer to a check asked for in Settings: a newer version, or none.
    UpdateChecked(Result<Option<String>, String>),
    UpdateProgress(update::Progress),
    UpdateInstalled(Result<update::Installed, String>),
    ExtensionsRefreshed(Result<extensions::Report>),
    UsageService(Result<crate::usage::service::Status, String>),
    /// How installing the herdr layout went.
    Integrated(Result<crate::integration::Installed, String>),
    /// Each agent's `--version`, or `None` when it does not answer.
    Versions(HashMap<Harness, Option<String>>),
    /// What the Analytics page read on its thread.
    Analytics(Box<pages::analytics::data::Data>),
}

/// Where the check for a newer cswap asked for in Settings stands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateCheck {
    #[default]
    NotAsked,
    Checking,
    Newest,
    Newer(String),
    Failed(String),
}

#[derive(Default)]
pub enum UpdateInstall {
    #[default]
    Idle,
    Working(update::Progress),
    Done {
        version: String,
        exe: PathBuf,
    },
    Failed(String),
}

#[derive(Default)]
pub enum ExtensionRefresh {
    #[default]
    Idle,
    Working,
    Done(Result<extensions::Report>),
}

/// Work that needs the real terminal back: the agent's own sign-in.
pub enum Suspend {
    Login {
        key: String,
        created: bool,
        how: SignIn,
    },
    /// An agent's own installer or update command, with the confirmed plan.
    Install(Harness, crate::agent_install::Plan),
}

/// What to do after the dashboard closes.
pub enum Exit {
    Launch {
        key: String,
    },
    #[cfg(unix)]
    Restart {
        exe: PathBuf,
    },
}

/// One running agent, for the Sessions page.
#[derive(Debug, Clone)]
pub struct Session {
    pub key: String,
    pub pid: u32,
    pub cwd: Option<PathBuf>,
    pub started: Option<chrono::DateTime<Utc>>,
}

/// Facts read from disk on every reload, so drawing a frame touches no files.
#[derive(Default)]
pub struct Derived {
    pub local: HashMap<String, Local>,
    pub logged_in: HashSet<String>,
    pub picks: HashMap<Harness, Vec<Pick>>,
    pub bins: HashMap<Harness, Option<PathBuf>>,
    pub checks: Vec<Check>,
    /// A newer cswap release, when the last check found one.
    pub newer: Option<String>,
    /// The shells on this machine and the agents each one wraps.
    pub shells: Vec<crate::shell::Status>,
    /// The shared instruction file and who reads it.
    pub instructions: crate::instructions::Status,
    /// The main instruction file's text.
    pub instructions_text: Option<String>,
    /// Why the main instruction file could not be read as text, if reading failed.
    pub instructions_error: Option<String>,
}

pub struct App {
    pub settings: Settings,
    pub hs: HashMap<Harness, HarnessSettings>,
    pub permission_defaults: HashMap<Harness, launch::NativeDefaults>,
    /// The accounts cswap holds. Every list of accounts shows these.
    pub reg: Registry,
    /// The same, plus each agent's own login. Only the Root page and the
    /// work behind the scenes (refresh, health, sessions) look here.
    pub all: Registry,
    /// The accounts each page that follows "Show in tabs" lists: `reg`
    /// without the disabled ones and the ones hidden there. See `on`.
    shown: HashMap<Tab, Registry>,
    /// `reg` without the disabled accounts: what every list but the
    /// Accounts page's may hold.
    pub enabled: Registry,
    pub live: Live,
    pub sessions: Vec<Session>,
    pub derived: Derived,
    pub theme: Theme,

    pub page: Page,
    pub focus: Focus,
    /// Selected row per page.
    pub sel: [usize; Page::ALL.len()],
    /// The page `?` was pressed on, to go back to with a second `?`.
    pub before_help: Page,
    /// How wide and how tall the Help page's text was when last drawn, so
    /// the keys scroll it no further than its end.
    pub help_view: (usize, usize),
    /// The open Markdown reader: how many rows its text wraps to, and how
    /// many it shows at once. The draw step sets it.
    pub doc_view: (usize, usize),
    pub settings_tab: usize,
    pub usage_service: Option<Result<crate::usage::service::Status, String>>,
    pub usage_service_busy: bool,
    executable_at_open: Option<PathBuf>,
    pending_swap: Option<Arc<update::Swap>>,
    /// Where the herdr integration stands, read when its page is opened.
    pub integration: crate::integration::State,
    /// fastgate is on this machine, read when the Integrations tab of
    /// Settings is shown.
    pub fastgate_found: bool,
    /// An install is running on its thread.
    pub installing: bool,
    /// Each agent's version, read when the Harness tab of Settings is shown.
    /// Empty until then.
    pub versions: HashMap<Harness, Option<String>>,
    /// The versions were asked for, and are not to be asked for again until
    /// an agent is installed or updated.
    versions_asked: bool,
    /// The account the Resets page is narrowed to: every other account's
    /// rows are faded there. Enter or a second click on a row sets it.
    pub spot: Option<String>,
    pub globals: Result<Vec<crate::global::Status>, String>,
    pub update: UpdateCheck,
    pub update_install: UpdateInstall,
    pub extension_refresh: ExtensionRefresh,
    pub modal: Option<Modal>,
    pub toast: Option<Toast>,
    pub hits: Hits,

    pub busy: HashSet<String>,
    pub sync_reports: HashMap<String, Report>,
    /// The Analytics page: its tab, its choices and the last load.
    pub analytics: pages::analytics::State,

    pub suspend: Option<Suspend>,
    pub exit: Option<Exit>,
    pub quit: bool,

    tx: Sender<Msg>,
    workers: Vec<std::thread::JoinHandle<()>>,
    /// Where the cycle in progress of each limit began, for its pace.
    pub cycle_starts: crate::usage::pace::Starts,
    last_reload: Instant,
    last_scan: Instant,
    last_due_check: Instant,
    opened: Instant,
}

/// `2026-12-01`, or `30d` for thirty days from today. Empty is "none".
pub fn parse_date(text: &str) -> Result<Option<NaiveDate>, String> {
    let t = text.trim().to_lowercase();
    if t.is_empty() {
        return Ok(None);
    }
    if let Some(days) = t
        .strip_suffix('d')
        .and_then(|n| n.trim_start_matches('+').parse::<i64>().ok())
    {
        return Ok(Some(store::today() + ChronoDuration::days(days)));
    }
    NaiveDate::parse_from_str(&t, "%Y-%m-%d")
        .map(Some)
        .map_err(|_| "use YYYY-MM-DD, or a number of days such as 30d".to_string())
}

/// The end of a local day as a UTC time, for an expiry given as a date.
fn end_of_day(date: NaiveDate) -> DateTime<Utc> {
    use chrono::TimeZone;
    let naive = date.and_hms_opt(23, 59, 59).expect("valid time");
    chrono::Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|t| t.with_timezone(&Utc))
        .unwrap_or_else(|| naive.and_utc())
}

pub(super) fn run_usage_service(
    exe: &Path,
    action: crate::usage::service::Action,
) -> Result<crate::usage::service::Status> {
    let output = std::process::Command::new(exe)
        .args(["usage", "service", action.word(), "--json"])
        .output()?;
    if !output.status.success() {
        anyhow::bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}

impl App {
    pub fn new(tx: Sender<Msg>) -> Result<App> {
        let settings = Settings::load()?;
        let now = Instant::now();
        let mut app = App {
            theme: Theme::detect(settings.paint_background, &settings.theme),
            settings,
            hs: HashMap::new(),
            permission_defaults: HashMap::new(),
            reg: Registry::default(),
            all: Registry::default(),
            shown: HashMap::new(),
            enabled: Registry::default(),
            live: Live::new(),
            sessions: Vec::new(),
            derived: Derived::default(),
            page: Page::Overview,
            focus: Focus::Nav,
            sel: [0; Page::ALL.len()],
            before_help: Page::Overview,
            help_view: (0, 0),
            doc_view: (0, 0),
            settings_tab: 0,
            usage_service: None,
            usage_service_busy: false,
            // Keep the installed path while the dashboard is open. On Linux
            // current_exe() follows the old inode after an in-place update.
            executable_at_open: update::executable().ok(),
            pending_swap: None,
            update: UpdateCheck::default(),
            update_install: UpdateInstall::default(),
            extension_refresh: ExtensionRefresh::default(),
            integration: crate::integration::State::NotInstalled,
            fastgate_found: false,
            installing: false,
            versions: HashMap::new(),
            versions_asked: false,
            spot: None,
            globals: Ok(vec![]),
            modal: None,
            toast: None,
            hits: Hits::default(),
            busy: HashSet::new(),
            sync_reports: HashMap::new(),
            analytics: pages::analytics::State::default(),
            suspend: None,
            exit: None,
            quit: false,
            tx,
            workers: Vec::new(),
            cycle_starts: crate::usage::pace::Starts::default(),
            last_reload: now,
            last_scan: now,
            last_due_check: now - Duration::from_secs(60),
            opened: now,
        };
        // Who each login is, from disk. No network.
        let mut reg = Registry::load()?;
        for acc in reg.accounts.iter_mut() {
            let _ = refresh::refresh_local(acc);
        }
        // Every agent the skill is linked for reads this cswap's text.
        let _ = crate::skill::refresh();
        app.reload();
        Ok(app)
    }

    // ------------------------------------------------------------- loading

    pub fn reload(&mut self) {
        if let Ok(s) = Settings::load() {
            self.theme = Theme::detect(s.paint_background, &s.theme);
            self.settings = s;
        }
        if let Ok(reg) = Registry::load() {
            self.all = reg;
        }
        let mut notes = Vec::new();
        self.hs = Harness::ALL
            .into_iter()
            .map(|h| {
                let (hs, note) = crate::manage::settings_healed(&self.all, h).unwrap_or_default();
                notes.extend(note);
                (h, hs)
            })
            .collect();
        if !notes.is_empty() {
            self.say(Tone::Warn, notes.join(" "));
        }
        self.scan_sessions();

        let now = Utc::now();
        let mut d = Derived::default();
        (d.logged_in, d.local) = crate::view::facts(&mut self.all);
        self.reg = Registry::from_accounts(self.all.profiles().cloned().collect());
        self.derive_lists();
        self.cycle_starts.refresh(&self.all.accounts, now);
        for h in Harness::ALL {
            // A disabled account is never suggested.
            let accounts: Vec<&Account> = self.enabled.of(h).collect();

            d.picks
                .insert(h, suggest::rank(&accounts, &self.settings, now));
            d.bins.insert(h, manage::find_bin(h, &self.hs[&h]).ok());
        }
        d.checks = health::run(&self.all, &self.live);
        let _ = crate::instructions::refresh_backup();
        d.instructions = crate::instructions::status(&self.all);
        match crate::instructions::try_read_main() {
            Ok(text) => {
                d.instructions_text = text;
                d.instructions_error = None;
            }
            Err(err) => {
                d.instructions_text = None;
                d.instructions_error = Some(format!("{err:#}"));
            }
        }
        d.shells = crate::shell::all(&self.settings, &self.hs);
        // What the last check stored. The check itself runs on its own thread.
        d.newer = update::known_newer();
        self.derived = d;
        self.read_permission_defaults();
        self.look_for_fastgate();
        self.last_reload = Instant::now();
        self.last_scan = Instant::now();
        super::global::reload(self);
    }

    /// Work out the lists the pages show from `reg`: the enabled accounts,
    /// and the ones each page that follows "Show in tabs" shows.
    pub(crate) fn derive_lists(&mut self) {
        self.enabled = Registry::from_accounts(
            self.reg
                .accounts
                .iter()
                .filter(|a| access::enabled(a))
                .cloned()
                .collect(),
        );
        self.shown = Tab::ALL
            .into_iter()
            .map(|tab| {
                let on = self
                    .reg
                    .accounts
                    .iter()
                    .filter(|a| access::shown_on(a, tab));
                (tab, Registry::from_accounts(on.cloned().collect()))
            })
            .collect();
        self.analytics.left_out = self
            .reg
            .accounts
            .iter()
            .filter(|a| !access::shown_on(a, Tab::Analytics))
            .map(Account::key)
            .collect();
    }

    fn read_permission_defaults(&mut self) {
        use pages::settings::{tab, Tab};
        if self.page == Page::Settings && tab(self.settings_tab) == Tab::Permissions {
            self.permission_defaults = Harness::ALL
                .into_iter()
                .map(|h| (h, launch::agent_defaults(h, &self.all)))
                .collect();
        }
    }

    fn look_for_fastgate(&mut self) {
        use pages::settings::{tab, Tab};
        if self.page == Page::Settings && tab(self.settings_tab) == Tab::Integrations {
            self.fastgate_found = crate::integration::fastgate_bin().is_some();
        }
    }

    /// Find the running agents and what is known about each.
    fn scan_sessions(&mut self) {
        self.live = sessions::scan(&self.all);
        let mut list: Vec<Session> = Vec::new();
        for acc in &self.all.accounts {
            for pid in self.live.get(&acc.key()).into_iter().flatten() {
                let d = sessions::details(*pid);
                list.push(Session {
                    key: acc.key(),
                    pid: *pid,
                    cwd: d.cwd,
                    started: d.started,
                });
            }
        }
        // Newest first.
        list.sort_by_key(|s| std::cmp::Reverse(s.started));
        self.sessions = list;
        self.last_scan = Instant::now();
    }

    /// Read what the Analytics page shows, on a thread: the agents' logs
    /// can take seconds. The page keeps showing the last load meanwhile.
    /// How long the main loop may sleep: a second when nothing runs, a
    /// tenth while a fetch or a read of the logs is under way, so the spinner
    /// turns and the result shows as soon as it lands.
    pub fn poll_ms(&self) -> u64 {
        if self.busy.is_empty()
            && !self.analytics.loading
            && self.update != UpdateCheck::Checking
            && !self.extension_work_busy()
        {
            1000
        } else {
            100
        }
    }

    pub fn load_analytics(&mut self) {
        if self.analytics.loading {
            return;
        }
        self.analytics.loading = true;
        // Tests share one HOME per sandbox, so they read where they stand.
        if cfg!(test) {
            let data = pages::analytics::data::load(Utc::now());
            self.on_msg(Msg::Analytics(Box::new(data)));
            return;
        }
        let tx = self.tx.clone();
        self.workers.retain(|w| !w.is_finished());
        self.workers.push(std::thread::spawn(move || {
            let _ = tx.send(Msg::Analytics(Box::new(
                pages::analytics::data::load_caught(Utc::now()),
            )));
        }));
    }

    /// Compare every cswap account's links against its native dir and record
    /// what was seen.
    pub fn check_sync(&mut self) {
        let keys: Vec<String> = self.sync_keys();
        for key in keys {
            let Some(acc) = self.all.get_mut(&key) else {
                continue;
            };
            let hs = self.hs.get(&acc.harness).cloned().unwrap_or_default();
            if let Ok(report) = sync::check_account(acc, &hs) {
                self.sync_reports.insert(key, report);
            }
        }
        let now = Utc::now();
        for h in Harness::ALL {
            if self.reg.of(h).any(|a| !a.is_native()) {
                let _ = HarnessSettings::update(h, |s| s.sync.last_checked = Some(now));
            }
        }
    }

    // ---------------------------------------------------------------- rows

    pub fn pending(&self) -> impl Iterator<Item = &crate::global::Status> + Clone {
        crate::global::pending(self.globals.as_deref().unwrap_or_default())
    }

    pub fn window_end(
        &self,
        acc: &Account,
        w: &crate::model::Window,
        now: DateTime<Utc>,
    ) -> Option<crate::global::End> {
        crate::global::end(self.pending(), acc, w, now)
    }

    /// The accounts `page` lists: on a page that follows "Show in tabs",
    /// the enabled ones shown there; on the Accounts page, every one.
    pub fn on(&self, page: Page) -> &Registry {
        match page.tab().and_then(|tab| self.shown.get(&tab)) {
            Some(reg) => reg,
            None if page == Page::Accounts => &self.reg,
            None => &self.enabled,
        }
    }

    /// What `page` leaves out of its list and its totals, said in a few
    /// words: `2 hidden · 1 disabled`. None when it shows every account.
    pub fn left_out(&self, page: Page) -> Option<String> {
        access::left_out_note(&self.reg.accounts, page.tab()?)
    }

    /// Keys of the accounts `page` lists, in display order.
    pub fn account_keys(&self, page: Page) -> Vec<String> {
        self.on(page).accounts.iter().map(|a| a.key()).collect()
    }

    /// Keys of the accounts that have links to sync: cswap's own, enabled.
    pub fn sync_keys(&self) -> Vec<String> {
        self.enabled
            .accounts
            .iter()
            .filter(|a| !a.is_native())
            .map(|a| a.key())
            .collect()
    }

    /// Keys of the agents' own logins, in display order.
    pub fn root_keys(&self) -> Vec<String> {
        self.all.roots().map(|a| a.key()).collect()
    }

    pub fn rows_len(&self) -> usize {
        match self.page {
            Page::Overview | Page::Usage | Page::Accounts => self.on(self.page).accounts.len(),
            // The Overview row, then every account.
            Page::Analytics => self.on(Page::Analytics).accounts.len() + 1,
            Page::Root => self.root_keys().len(),
            Page::Sessions => self.sessions.len(),
            Page::Sync => self.sync_keys().len(),
            Page::Instructions => pages::instructions::rows(self).len(),
            Page::Resets => pages::resets::len(self),
            Page::Health => self.derived.checks.len(),
            Page::Integrations => crate::integration::ALL.len(),
            Page::Settings => pages::settings::rows(self).len(),
            // A row here is a line the text is scrolled by: one for every
            // line that does not fit the page.
            Page::Help => {
                let (w, h) = self.help_view;
                pages::help::len(self, w).saturating_sub(h) + 1
            }
        }
    }

    pub fn row(&self) -> usize {
        self.sel[self.page.index()]
    }

    pub(super) fn clamp(&mut self) {
        let len = self.rows_len();
        let i = self.page.index();
        self.sel[i] = self.sel[i].min(len.saturating_sub(1));
    }

    /// The account the current page's selection points at.
    pub fn selected_key(&self) -> Option<String> {
        match self.page {
            Page::Overview | Page::Usage | Page::Accounts => {
                self.account_keys(self.page).get(self.row()).cloned()
            }
            // The Overview row is every account, so no one account's.
            Page::Analytics if self.analytics.tab == pages::analytics::Tab::GlobalResets => None,
            Page::Analytics => pages::analytics::picked_account(self, self.row()).map(|a| a.key()),
            Page::Sync => self.sync_keys().get(self.row()).cloned(),
            Page::Root => self.root_keys().get(self.row()).cloned(),
            _ => None,
        }
    }

    pub fn is_live(&self, key: &str) -> bool {
        self.live.get(key).is_some_and(|p| !p.is_empty())
    }

    /// The best account to use next for `h`, when one is usable.
    pub fn best(&self, h: Harness) -> Option<&Pick> {
        self.derived.picks.get(&h)?.iter().find(|p| p.usable)
    }

    /// Is `acc` the default of its agent: where a launch that names no
    /// account starts?
    pub fn is_default(&self, acc: &Account) -> bool {
        self.hs
            .get(&acc.harness)
            .is_some_and(|hs| crate::view::is_default(acc, hs))
    }

    pub fn say(&mut self, tone: Tone, text: impl Into<String>) {
        self.toast = Some(Toast {
            text: text.into(),
            tone,
            at: Instant::now(),
        });
    }

    pub fn fail(&mut self, e: anyhow::Error) {
        self.say(Tone::Bad, format!("{e:#}"));
    }

    pub fn ask_usage_service(&mut self, action: crate::usage::service::Action) {
        if self.usage_service_busy || cfg!(test) {
            return;
        }
        let Some(exe) = self.executable_at_open.clone() else {
            self.say(Tone::Warn, "Cannot find the cswap executable.");
            return;
        };
        let tx = self.tx.clone();
        self.usage_service_busy = true;
        self.workers.retain(|w| !w.is_finished());
        self.workers.push(std::thread::spawn(move || {
            let result = run_usage_service(&exe, action);
            let _ = tx.send(Msg::UsageService(result.map_err(|e| format!("{e:#}"))));
        }));
    }

    fn read_usage_service(&mut self) {
        use pages::settings::{tab, Tab};
        if self.page == Page::Settings && tab(self.settings_tab) == Tab::General {
            self.ask_usage_service(crate::usage::service::Action::Status);
        }
    }

    // ------------------------------------------------------------ refreshes

    /// Fetch one account on its own thread. `scheduled` marks the dashboard's
    /// own round, which steps aside when another dashboard just fetched.
    fn spawn_refresh(&mut self, key: &str, scheduled: bool) {
        if !self.busy.insert(key.to_string()) {
            return;
        }
        let tx = self.tx.clone();
        let key = key.to_string();
        let settings = scheduled.then(|| self.settings.clone());
        self.workers.retain(|w| !w.is_finished());
        let worker = std::thread::spawn(move || {
            let error = refresh::fetch(
                &key,
                settings.as_ref().map(refresh::Schedule::Dashboard),
                crate::usage::samples::SampleSource::Dashboard,
            )
            .err();
            let _ = tx.send(Msg::Refreshed { key, error });
        });
        self.workers.push(worker);
    }

    /// Every signed-in login, once: a root login that an account also holds
    /// is answered by that account's fetch.
    fn refresh_all(&mut self) {
        let keys: Vec<String> = self
            .all
            .accounts
            .iter()
            .filter(|a| self.derived.logged_in.contains(&a.key()))
            .filter(|a| crate::access::may_refresh_unasked(a))
            .filter(|a| refresh::carrier(&self.all.accounts, a).is_none())
            .map(|a| a.key())
            .collect();
        if keys.is_empty() {
            self.say(Tone::Info, "No signed-in account to refresh.");
            return;
        }
        for key in &keys {
            self.spawn_refresh(key, false);
        }
    }

    /// Called a few times a second: start the fetches that are due and keep
    /// the picture current.
    pub fn tick(&mut self) {
        let now = Instant::now();
        if self
            .toast
            .as_ref()
            .is_some_and(|t| t.at.elapsed() > Duration::from_secs(6))
        {
            self.toast = None;
        }
        if now.duration_since(self.last_reload) > Duration::from_secs(20) && self.modal.is_none() {
            self.reload();
        } else if now.duration_since(self.last_scan) > Duration::from_secs(5) {
            self.scan_sessions();
            self.clamp();
        }
        self.ask_versions();
        if now.duration_since(self.last_due_check) < Duration::from_secs(2) {
            return;
        }
        self.last_due_check = now;
        // Nothing is fetched in the first moments, so opening the dashboard
        // just to change a setting does not fire a round of requests.
        let warm = self.opened.elapsed() > Duration::from_millis(400);
        if !warm
            || (!self.settings.refresh_on_open && self.opened.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        let on_open = self.settings.refresh_on_open;
        let due = refresh::round(
            &self.all.accounts,
            refresh::Schedule::Dashboard(&self.settings),
            Utc::now(),
            |a| self.busy.contains(&a.key()) || (a.meta.refresh.last_attempt.is_none() && !on_open),
        );
        for key in due {
            self.spawn_refresh(&key, true);
        }
    }

    pub fn on_msg(&mut self, msg: Msg) {
        match msg {
            Msg::UsageService(result) => {
                self.usage_service_busy = false;
                if let Err(error) = &result {
                    self.say(
                        Tone::Warn,
                        error
                            .lines()
                            .next()
                            .unwrap_or("Usage service command failed."),
                    );
                    if matches!(self.usage_service, Some(Ok(_))) {
                        return;
                    }
                }
                self.usage_service = Some(result);
            }
            Msg::Refreshed { key, error } => {
                self.busy.remove(&key);
                self.reload();
                // A fetch adds a sample and may show a reset: the Overview
                // and Resets tabs read them once the last fetch is in.
                if self.page == Page::Analytics && self.busy.is_empty() {
                    self.load_analytics();
                }
                if let Some(e) = error {
                    // Only speak up for a failure the user asked about; the
                    // page itself shows the state of every account.
                    if self.busy.is_empty() && self.toast.is_none() {
                        self.say(Tone::Warn, format!("{key}: {e}"));
                    }
                }
            }
            Msg::Integrated(done) => {
                self.installing = false;
                self.integration = crate::integration::state();
                match done {
                    Ok(d) if d.written == 0 && d.removed == 0 => self.say(
                        Tone::Good,
                        format!(
                            "The cswap layout {} is already current in herdr.",
                            d.version
                        ),
                    ),
                    Ok(d) if d.set_aside.is_empty() => self.say(
                        Tone::Good,
                        format!(
                            "Installed the cswap layout {} into herdr: {} files written.",
                            d.version, d.written
                        ),
                    ),
                    Ok(d) => self.say(
                        Tone::Info,
                        format!(
                            "Installed the cswap layout {}. Your own {} kept beside it as .mine.",
                            d.version,
                            if d.set_aside.len() == 1 {
                                "file was".to_string()
                            } else {
                                format!("{} files were", d.set_aside.len())
                            }
                        ),
                    ),
                    Err(e) => self.say(Tone::Warn, e),
                }
            }
            Msg::Versions(found) => self.versions = found,
            Msg::Analytics(data) => {
                self.analytics.loading = false;
                self.analytics.data = Some(*data);
            }
            Msg::UpdateChecked(found) => {
                let have = crate::update::CURRENT;
                match found {
                    Ok(Some(v)) => {
                        self.say(
                            Tone::Info,
                            format!(
                                "cswap {v} is out (you have {have}). Choose Install update in Settings."
                            ),
                        );
                        self.derived.newer = Some(v.clone());
                        self.update = UpdateCheck::Newer(v);
                    }
                    Ok(None) => {
                        self.say(Tone::Good, format!("cswap {have} is the newest release."));
                        self.derived.newer = None;
                        self.update = UpdateCheck::Newest;
                    }
                    Err(e) => {
                        self.say(Tone::Warn, e.clone());
                        self.update = UpdateCheck::Failed(e);
                    }
                }
            }
            Msg::UpdateProgress(phase) => self.update_install = UpdateInstall::Working(phase),
            Msg::UpdateInstalled(Ok(done)) => {
                self.pending_swap = None;
                self.update_install = UpdateInstall::Done {
                    version: done.version,
                    exe: done.exe,
                };
                self.record_extension_report(done.refresh);
            }
            Msg::UpdateInstalled(Err(error)) => {
                self.pending_swap = None;
                self.say(Tone::Bad, error.clone());
                self.update_install = UpdateInstall::Failed(error);
            }
            Msg::ExtensionsRefreshed(result) => self.record_extension_report(result),
        }
    }

    fn record_extension_report(&mut self, result: Result<extensions::Report>) {
        let failed = update::refresh_failed(&result);
        self.extension_refresh = ExtensionRefresh::Done(result);
        self.integration = crate::integration::state();
        if self.modal.is_none() {
            self.open_extension_report();
        } else {
            self.say(
                if failed { Tone::Warn } else { Tone::Good },
                "See Extension report in Settings for the result.",
            );
        }
    }

    pub fn open_extension_report(&mut self) {
        let ExtensionRefresh::Done(result) = &self.extension_refresh else {
            return;
        };
        let mut body = update::refresh_lines(result);
        if update::refresh_failed(result) {
            body.push("Run cswap extensions refresh to retry the failed extension refresh.".into());
        }
        if let UpdateInstall::Done { version, .. } = &self.update_install {
            body.push(format!("Restart cswap to use {version}."));
        }
        self.modal = Some(Modal::Doc {
            title: "Extension report".into(),
            note: String::new(),
            text: body.join("\n"),
            plain: true,
            offset: 0,
        });
    }

    fn request_exit(&mut self, exit: Option<Exit>) {
        if let Some(swap) = &self.pending_swap {
            swap.cancel();
        }
        self.exit = exit;
        self.quit = true;
    }

    fn installed_executable(&self) -> Result<PathBuf> {
        match &self.update_install {
            UpdateInstall::Done { exe, .. } => Ok(exe.clone()),
            _ => self
                .executable_at_open
                .clone()
                .map_or_else(update::executable, Ok),
        }
    }

    pub fn extension_work_busy(&self) -> bool {
        matches!(self.update_install, UpdateInstall::Working(_))
            || matches!(self.extension_refresh, ExtensionRefresh::Working)
    }

    pub fn available_update(&self) -> Option<&str> {
        if matches!(self.update_install, UpdateInstall::Done { .. }) {
            return None;
        }
        match &self.update {
            UpdateCheck::Newer(v) => Some(v.as_str()),
            UpdateCheck::Newest | UpdateCheck::Checking => None,
            _ => self.derived.newer.as_deref(),
        }
        .filter(|version| update::newer(version, update::CURRENT))
    }

    pub fn install_update(&mut self) {
        if self.extension_work_busy() {
            return;
        }
        #[cfg(unix)]
        if let UpdateInstall::Done { exe, .. } = &self.update_install {
            self.request_exit(Some(Exit::Restart { exe: exe.clone() }));
            return;
        }
        let Some(version) = self.available_update().map(str::to_owned) else {
            return;
        };
        let exe = self.installed_executable();
        let swap = Arc::new(update::Swap::default());
        self.pending_swap = Some(swap.clone());
        self.update_install = UpdateInstall::Working(update::Progress::Downloading);
        let tx = self.tx.clone();
        self.workers.retain(|w| !w.is_finished());
        self.workers.push(std::thread::spawn(move || {
            let result = exe
                .and_then(|exe| {
                    update::install(version, exe, &swap, |phase| {
                        let _ = tx.send(Msg::UpdateProgress(phase));
                    })
                })
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::UpdateInstalled(result));
        }));
    }

    pub fn refresh_extensions(&mut self) {
        if self.extension_work_busy() {
            return;
        }
        self.extension_refresh = ExtensionRefresh::Working;
        let exe = self.installed_executable();
        let tx = self.tx.clone();
        self.workers.retain(|w| !w.is_finished());
        self.workers.push(std::thread::spawn(move || {
            let result = exe.and_then(|path| extensions::run_child(&path));
            let _ = tx.send(Msg::ExtensionsRefreshed(result));
        }));
    }

    /// Ask GitHub for the newest release on a thread of its own. The answer
    /// comes back as a message, so the dashboard never waits on the network.
    pub fn check_update(&mut self) {
        if self.update == UpdateCheck::Checking || self.extension_work_busy() {
            return;
        }
        self.update = UpdateCheck::Checking;
        let tx = self.tx.clone();
        self.workers.retain(|w| !w.is_finished());
        self.workers.push(std::thread::spawn(move || {
            let found = crate::update::check_now().map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::UpdateChecked(found));
        }));
    }

    /// Read each agent's version on a thread, the first time the Harness tab
    /// of Settings is shown: `--version` starts every agent once.
    fn ask_versions(&mut self) {
        use pages::settings::{tab, Tab};
        if self.versions_asked
            || self.page != Page::Settings
            || tab(self.settings_tab) != Tab::Harness
        {
            return;
        }
        self.versions_asked = true;
        let tx = self.tx.clone();
        self.workers.retain(|w| !w.is_finished());
        self.workers.push(std::thread::spawn(move || {
            let found = std::thread::scope(|s| {
                let jobs: Vec<_> = Harness::ALL
                    .into_iter()
                    .map(|h| s.spawn(move || (h, crate::agent_install::version(h))))
                    .collect();
                jobs.into_iter().filter_map(|j| j.join().ok()).collect()
            });
            let _ = tx.send(Msg::Versions(found));
        }));
    }

    /// Show the exact command that installs or updates an agent, and ask.
    pub fn install_agent_ask(&mut self, h: Harness) {
        use crate::agent_install::{self as ai, Plan};
        let plan = ai::plan(h);
        let command = ai::command_text(h, &plan);
        let (title, first, yes) = match plan {
            Plan::Install => (
                format!("Install {}", h.name()),
                format!("{} is not installed. Its official installer:", h.name()),
                "Install",
            ),
            Plan::Update => (
                format!("Update {}", h.name()),
                format!("{}'s own update command:", h.name()),
                "Update",
            ),
        };
        let body = vec![
            first,
            String::new(),
            format!("  {command}"),
            String::new(),
            "The dashboard steps aside while it runs in this terminal,".to_string(),
            "and comes back when it ends.".to_string(),
            format!("Source: {}", ai::installer(h).source),
        ];
        self.confirm(&title, body, yes, false, Action::InstallAgent(h, plan));
    }

    /// The installer has ended and the dashboard is back.
    pub fn after_install(&mut self, h: Harness, outcome: crate::agent_install::Outcome) {
        use crate::agent_install::Outcome;
        self.versions_asked = false;
        self.versions.clear();
        self.reload();
        let tone = match outcome {
            Outcome::Ready(_) => Tone::Good,
            Outcome::NotOnPath => Tone::Warn,
            Outcome::Failed(_) => Tone::Bad,
        };
        self.say(tone, crate::agent_install::outcome_text(h, &outcome));
    }

    /// Fetch and install the herdr layout on a thread of its own: the files
    /// come from GitHub, and the dashboard never waits on the network.
    pub fn install_herdr(&mut self) {
        if self.installing {
            return;
        }
        self.installing = true;
        let tx = self.tx.clone();
        self.workers.retain(|w| !w.is_finished());
        self.workers.push(std::thread::spawn(move || {
            let done = crate::integration::install().map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::Integrated(done));
        }));
    }

    fn integration_menu(&mut self) {
        use crate::integration::State;
        if self.installing {
            return;
        }
        let state = &self.integration;
        let there = *state != State::NoHerdr;
        let installed = matches!(state, State::Installed { .. });
        // Always in the list, so it is plain where herdr stands. It can be
        // chosen when it would change something: shims are on and herdr
        // still starts an agent's own program for its bare name.
        let path = crate::herdr_path::state();
        let skips = match &path {
            crate::herdr_path::State::Skips(s) => s.clone(),
            _ => Vec::new(),
        };
        let mut items = vec![
            ChoiceItem {
                heading: None,
                label: if installed {
                    "Install again".to_string()
                } else {
                    "Install".to_string()
                },
                detail: if !there {
                    "herdr is not on this machine".to_string()
                } else if installed {
                    "fetch this version's files · your edits are kept as .mine".to_string()
                } else {
                    "install the bundled layout into herdr's folder".to_string()
                },
                enabled: there,
                key: Some('i'),
                action: Action::InstallHerdr,
            },
            ChoiceItem {
                heading: None,
                label: "Show it in herdr".to_string(),
                detail: if installed {
                    "switch the running herdr to the cswap layout".to_string()
                } else {
                    "install it first".to_string()
                },
                enabled: installed,
                key: Some('s'),
                action: Action::ShowHerdr,
            },
        ];
        let bins: Vec<&str> = skips.iter().map(|(h, _)| h.spec().bins[0]).collect();
        items.push(ChoiceItem {
            heading: None,
            label: "Start agents through cswap".to_string(),
            detail: match &path {
                crate::herdr_path::State::Skips(_) => format!(
                    "herdr skips cswap for {} · restarts its core, agents keep running",
                    bins.join(", ")
                ),
                crate::herdr_path::State::Fine => "herdr already does · nothing to fix".to_string(),
                crate::herdr_path::State::Off => {
                    "PATH shims are off · turn them on in Settings, under Shell".to_string()
                }
                crate::herdr_path::State::NoHerdr => "herdr does not answer".to_string(),
            },
            enabled: !skips.is_empty(),
            key: Some('p'),
            action: Action::FixHerdrPath,
        });
        self.modal = Some(Modal::Choice {
            title: "herdr".to_string(),
            hint: if skips.is_empty() {
                "herdr keeps your own layout · switch back in its settings, or with ctrl-shift-l"
            } else {
                "herdr's PATH misses cswap's shims: an agent it starts runs on the root login"
            }
            .to_string(),
            items,
            sel: 0,
        });
    }

    // ------------------------------------------------------------ navigation

    fn go(&mut self, page: Page) {
        self.page = page;
        if matches!(page, Page::Resets | Page::Analytics) {
            super::global::reload(self);
        }
        self.spot = None;
        self.analytics.let_go();
        match page {
            Page::Sync => self.check_sync(),
            Page::Instructions => self.load_instructions(),
            Page::Analytics => self.load_analytics(),
            Page::Health => self.reload(),
            Page::Integrations => self.integration = crate::integration::state(),
            Page::Settings => {
                self.read_permission_defaults();
                self.look_for_fastgate();
                self.read_usage_service();
            }
            _ => {}
        }
        self.clamp();
    }

    /// Read the instruction files again; cheaper than a whole reload.
    fn load_instructions(&mut self) {
        let _ = crate::instructions::refresh_backup();
        self.derived.instructions = crate::instructions::status(&self.all);
        match crate::instructions::try_read_main() {
            Ok(text) => {
                self.derived.instructions_text = text;
                self.derived.instructions_error = None;
            }
            Err(err) => {
                self.derived.instructions_text = None;
                self.derived.instructions_error = Some(format!("{err:#}"));
            }
        }
    }

    pub(super) fn move_row(&mut self, delta: i64) {
        let len = self.rows_len() as i64;
        if len == 0 {
            return;
        }
        let i = self.page.index();
        self.sel[i] = (self.sel[i] as i64 + delta).clamp(0, len - 1) as usize;
    }

    fn move_page(&mut self, delta: i64) {
        let n = Page::ALL.len() as i64;
        let i = (self.page.index() as i64 + delta).rem_euclid(n) as usize;
        self.go(Page::ALL[i]);
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.request_exit(None);
            return;
        }
        if self.modal.is_some() {
            self.modal_key(key);
            return;
        }
        if self.analytics_key(key) {
            return;
        }
        let on_settings = self.page == Page::Settings;
        match key.code {
            KeyCode::Esc => self.dispatch(Action::Back),
            KeyCode::Char('?') => self.dispatch(Action::Help),
            KeyCode::Char(c @ ('0'..='9' | 'i' | 'I')) => {
                if let Some(page) = Page::ALL.into_iter().find(|p| p.hotkey() == c) {
                    self.go(page);
                    self.focus = Focus::Main;
                }
            }
            KeyCode::Tab => self.move_page(1),
            KeyCode::BackTab => self.move_page(-1),
            KeyCode::Char('r') => self.dispatch(Action::RefreshAll),
            KeyCode::Char('a') => self.dispatch(Action::AddAccount),
            KeyCode::Char('g') if self.page == Page::Resets => {
                self.dispatch(Action::GlobalEdit(None))
            }
            KeyCode::Char('e') if self.page == Page::Resets => self.dispatch(Action::GlobalManage),
            _ if self.focus == Focus::Nav => match key.code {
                KeyCode::Up | KeyCode::Char('k') => self.move_page(-1),
                KeyCode::Down | KeyCode::Char('j') => self.move_page(1),
                KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => self.focus = Focus::Main,
                _ => {}
            },
            KeyCode::Left | KeyCode::Char('h') if on_settings => {
                self.dispatch(Action::SettingChange(-1))
            }
            KeyCode::Right if on_settings => self.dispatch(Action::SettingChange(1)),
            KeyCode::Char('[') | KeyCode::Char('T') if on_settings => {
                let n = pages::settings::TABS.len();
                self.dispatch(Action::SettingsTab((self.settings_tab + n - 1) % n));
            }
            KeyCode::Char(']') | KeyCode::Char('t') if on_settings => {
                let n = pages::settings::TABS.len();
                self.dispatch(Action::SettingsTab((self.settings_tab + 1) % n));
            }
            KeyCode::Left | KeyCode::Char('h') => self.focus = Focus::Nav,
            KeyCode::Up | KeyCode::Char('k') => self.move_row(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_row(1),
            KeyCode::PageUp => self.move_row(-8),
            KeyCode::PageDown => self.move_row(8),
            KeyCode::Home | KeyCode::Char('g') => self.move_row(-10_000),
            KeyCode::End | KeyCode::Char('G') => self.move_row(10_000),
            KeyCode::Enter | KeyCode::Char(' ') => self.dispatch(Action::Activate),
            KeyCode::Char(c) => self.page_key(c),
            _ => {}
        }
    }

    /// Keys that mean something only on some pages.
    fn page_key(&mut self, c: char) {
        let key = self.selected_key();
        let on_account = matches!(
            self.page,
            Page::Overview | Page::Usage | Page::Accounts | Page::Analytics
        );
        match (c, key) {
            ('s', _) if self.page == Page::Sync => self.dispatch(Action::SyncAll),
            ('R', Some(k)) if self.page == Page::Sync => self.dispatch(Action::Repair(k)),
            ('s', _) if self.page == Page::Instructions => {
                self.dispatch(Action::InstructionsAsk(InstrOp::SyncAll))
            }
            ('R', _) if self.page == Page::Instructions => {
                if let Some(pages::instructions::Row::Agent(h)) =
                    pages::instructions::rows(self).get(self.row())
                {
                    self.dispatch(Action::InstructionsAsk(InstrOp::Repair(*h)));
                }
            }
            ('o', Some(k)) if on_account => self.dispatch(Action::Launch(k)),
            ('d', Some(k)) if on_account => self.dispatch(Action::SetDefault(k)),
            ('l', Some(k)) if on_account => self.dispatch(Action::Login(k)),
            ('e', Some(k)) if on_account => self.dispatch(Action::EditLabel(k)),
            ('E', Some(k)) if on_account => self.dispatch(Action::EditAliases(k)),
            ('c', Some(k)) if self.page == Page::Root => self.dispatch(Action::NewFromRoot(k)),
            ('o', Some(k)) if self.page == Page::Root => self.dispatch(Action::Launch(k)),
            ('d', Some(k)) if self.page == Page::Root => self.dispatch(Action::SetDefault(k)),
            ('u', Some(k)) if self.page == Page::Root => self.dispatch(Action::Refresh(k)),
            ('p', Some(k)) if on_account => self.dispatch(Action::EditPlan(k)),
            ('b', Some(k)) if on_account => self.dispatch(Action::EditBilling(k)),
            ('n', Some(k)) if on_account => self.dispatch(Action::AddGrant(k)),
            ('x', Some(k)) if on_account => self.dispatch(Action::Remove(k)),
            ('v', Some(k)) if on_account => self.dispatch(Action::Visibility(k)),
            ('u', Some(k)) if on_account => self.dispatch(Action::Refresh(k)),
            ('m', Some(k)) if matches!(self.page, Page::Accounts | Page::Usage) => {
                self.dispatch(Action::QuotaModels(k))
            }
            _ => {}
        }
    }

    /// The terminal has another size: nothing is where the last frame drew
    /// it, so the mouse finds nothing until the next one.
    pub fn on_resize(&mut self) {
        self.hits = Hits::default();
        self.analytics.let_go();
    }

    pub fn on_mouse(&mut self, ev: MouseEvent) {
        if self.analytics_mouse(&ev) {
            return;
        }
        match ev.kind {
            MouseEventKind::Moved => {
                if let (Some(Modal::Permissions { sel, .. }), Some(Action::ModalPick(i))) =
                    (&mut self.modal, self.hits.at(ev.column, ev.row))
                {
                    *sel = i;
                }
            }
            MouseEventKind::Down(MouseButton::Left) if !self.hits.is_empty() => {
                let target = self.hits.at(ev.column, ev.row);
                if let (Some(Modal::Permissions { sel, .. }), Some(Action::ModalPick(i))) =
                    (&mut self.modal, &target)
                {
                    // A click also previews the option on terminals without hover events.
                    if *sel != *i {
                        *sel = *i;
                        return;
                    }
                }
                match target {
                    Some(action) => self.dispatch(action),
                    // A click outside a dialog closes it.
                    None if self.modal.is_some() => self.dispatch(Action::ModalCancel),
                    None => {}
                }
            }
            MouseEventKind::ScrollDown => self.scroll(1),
            MouseEventKind::ScrollUp => self.scroll(-1),
            _ => {}
        }
    }

    fn scroll(&mut self, delta: i64) {
        if let Some(Modal::Global(form)) = &mut self.modal {
            form.step(delta < 0);
            return;
        }
        let list = match &mut self.modal {
            Some(Modal::Choice { items, sel, .. } | Modal::Permissions { items, sel, .. }) => {
                Some((items.len(), sel))
            }
            Some(Modal::Ticks { items, sel, .. }) => Some((items.len(), sel)),
            Some(Modal::Visibility { sel, .. }) => Some((super::visibility::ROWS.len(), sel)),
            Some(Modal::Models { body, offset, .. }) => Some((body.len(), offset)),
            // The last offset is the one that shows the last row at the bottom.
            Some(Modal::Doc { offset, .. }) => {
                let (rows, shown) = self.doc_view;
                Some((rows.saturating_sub(shown) + 1, offset))
            }
            _ => None,
        };
        if let Some((n, sel)) = list {
            *sel = (*sel as i64 + delta).clamp(0, (n as i64 - 1).max(0)) as usize;
        } else if self.modal.is_none() {
            self.move_row(delta);
        }
    }

    // --------------------------------------------------------------- modals

    fn modal_key(&mut self, key: KeyEvent) {
        let Some(modal) = &mut self.modal else { return };
        match modal {
            Modal::Global(form) => match key.code {
                KeyCode::Esc => self.dispatch(Action::ModalCancel),
                KeyCode::Enter => self.dispatch(Action::GlobalSave),
                KeyCode::Delete if !form.editing_text() => self.dispatch(Action::GlobalConfirm),
                _ => form.input(key),
            },
            Modal::Info { .. } => self.modal = None,
            Modal::Doc { .. } => match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => self.modal = None,
                KeyCode::Up | KeyCode::Char('k') => self.scroll(-1),
                KeyCode::Down | KeyCode::Char('j') | KeyCode::Char(' ') => self.scroll(1),
                KeyCode::PageUp => self.scroll(-20),
                KeyCode::PageDown => self.scroll(20),
                KeyCode::Home | KeyCode::Char('g') => self.scroll(-100_000),
                KeyCode::End | KeyCode::Char('G') => self.scroll(100_000),
                _ => {}
            },
            Modal::Models { .. } => match key.code {
                KeyCode::Esc | KeyCode::Enter => self.modal = None,
                KeyCode::Up | KeyCode::Char('k') => self.scroll(-1),
                KeyCode::Down | KeyCode::Char('j') => self.scroll(1),
                KeyCode::PageUp => self.scroll(-8),
                KeyCode::PageDown => self.scroll(8),
                _ => {}
            },
            Modal::Confirm { danger, .. } => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => self.dispatch(Action::ModalOk),
                KeyCode::Enter if !*danger => self.dispatch(Action::ModalOk),
                KeyCode::Esc | KeyCode::Char('n') => self.dispatch(Action::ModalCancel),
                _ => {}
            },
            Modal::Choice { items, sel, .. } | Modal::Permissions { items, sel, .. } => {
                match key.code {
                    KeyCode::Esc => self.dispatch(Action::ModalCancel),
                    KeyCode::Up | KeyCode::Char('k') => *sel = sel.saturating_sub(1),
                    KeyCode::Down | KeyCode::Char('j') => {
                        *sel = (*sel + 1).min(items.len().saturating_sub(1))
                    }
                    KeyCode::Enter => {
                        let i = *sel;
                        self.dispatch(Action::ModalPick(i));
                    }
                    KeyCode::Char(c) => {
                        if let Some(i) = items.iter().position(|it| it.key == Some(c)) {
                            self.dispatch(Action::ModalPick(i));
                        }
                    }
                    _ => {}
                }
            }
            Modal::Ticks { items, sel, .. } => match key.code {
                KeyCode::Esc => self.modal = None,
                KeyCode::Up | KeyCode::Char('k') => *sel = sel.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => {
                    *sel = (*sel + 1).min(items.len().saturating_sub(1))
                }
                KeyCode::Char(' ') | KeyCode::Char('x') => {
                    let i = *sel;
                    self.dispatch(Action::Tick(i));
                }
                KeyCode::Enter | KeyCode::Char('s') => self.dispatch(Action::ModalOk),
                _ => {}
            },
            Modal::Visibility { sel, .. } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => self.modal = None,
                KeyCode::Up | KeyCode::Char('k') => *sel = sel.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => {
                    *sel = (*sel + 1).min(super::visibility::ROWS.len() - 1)
                }
                KeyCode::Char(' ') | KeyCode::Enter => {
                    let i = *sel;
                    self.dispatch(Action::Tick(i));
                }
                _ => {}
            },
            Modal::Input { value, error, .. } => match key.code {
                KeyCode::Esc => self.modal = None,
                KeyCode::Enter => self.dispatch(Action::ModalOk),
                KeyCode::Backspace => {
                    value.pop();
                    *error = None;
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    value.clear();
                    *error = None;
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    if value.chars().count() < 200 {
                        value.push(c);
                    }
                    *error = None;
                }
                _ => {}
            },
        }
    }

    fn input(&mut self, title: &str, prompt: &str, value: &str, hint: &str, then: Then) {
        self.modal = Some(Modal::Input {
            title: title.to_string(),
            prompt: prompt.to_string(),
            value: value.to_string(),
            hint: hint.to_string(),
            error: None,
            then,
        });
    }

    fn confirm(&mut self, title: &str, body: Vec<String>, yes: &str, danger: bool, action: Action) {
        self.modal = Some(Modal::Confirm {
            title: title.to_string(),
            body,
            yes: yes.to_string(),
            danger,
            action: Box::new(action),
            on_cancel: None,
        });
    }

    fn input_error(&mut self, text: String) {
        if let Some(Modal::Input { error, .. }) = &mut self.modal {
            *error = Some(text);
        }
    }

    /// Ask whether the browser of a sign-in is on this device or another one.
    fn ask_where(&mut self, title: &str, action: impl Fn(SignIn) -> Action) {
        let likely = SignIn::likely();
        self.modal = Some(Modal::Choice {
            title: title.to_string(),
            hint: "where is the browser you sign in with?".to_string(),
            items: SignIn::ALL
                .into_iter()
                .enumerate()
                .map(|(i, how)| ChoiceItem {
                    heading: None,
                    label: how.label().to_string(),
                    detail: how.detail().to_string(),
                    enabled: true,
                    key: char::from_digit(i as u32 + 1, 10),
                    action: action(how),
                })
                .collect(),
            sel: SignIn::ALL.iter().position(|h| *h == likely).unwrap_or(0),
        });
    }

    /// The text of an input modal was confirmed.
    fn submit(&mut self, then: Then, value: String) {
        let value = value.trim().to_string();
        match then {
            Then::CreateAccount(h) => match manage::check_new_name(h, &value) {
                Ok(()) => self.ask_where(&format!("Sign in to {value}"), |how| {
                    Action::CreateAccount(h, value.clone(), how)
                }),
                Err(e) => self.input_error(format!("{e:#}")),
            },
            Then::Label(key) => {
                let result = match self.all.get_mut(&key) {
                    Some(acc) => manage::rename(acc, &value),
                    None => Ok(()),
                };
                match result {
                    Ok(()) => {
                        self.modal = None;
                        self.reload();
                        self.say(Tone::Good, format!("Renamed to '{value}'."));
                    }
                    Err(e) => self.input_error(format!("{e:#}")),
                }
            }
            Then::Aliases(key) => {
                let list: Vec<String> = value
                    .split([',', ' '])
                    .map(|a| a.trim().to_string())
                    .filter(|a| !a.is_empty())
                    .collect();
                let result = match self.all.get_mut(&key) {
                    Some(acc) => manage::set_aliases(acc, &list).map(|_| acc.title()),
                    None => Ok(String::new()),
                };
                match result {
                    Ok(name) => {
                        self.modal = None;
                        self.reload();
                        let text = if list.is_empty() {
                            format!("{name} has no alias now.")
                        } else {
                            format!("{name} also answers to {}.", list.join(", "))
                        };
                        self.say(Tone::Good, text);
                    }
                    Err(e) => self.input_error(format!("{e:#}")),
                }
            }
            Then::Plan(key) => {
                self.modal = None;
                self.update_account(&key, |m| {
                    if value.is_empty() {
                        // Back to whatever the vendor reports.
                        m.plan_source = Source::Api;
                    } else {
                        m.plan = Some(value.clone());
                        m.plan_source = Source::Manual;
                    }
                });
            }
            Then::BillingDate(key) => match parse_date(&value) {
                Err(e) => self.input_error(e),
                Ok(None) => {
                    self.modal = None;
                    self.update_account(&key, |m| m.billing = Default::default());
                    self.say(Tone::Good, format!("{key}: renewal cleared"));
                }
                Ok(Some(date)) => {
                    let item = |label: &str, detail: &str, k: char, cycle| ChoiceItem {
                        heading: None,
                        label: label.to_string(),
                        detail: detail.to_string(),
                        enabled: true,
                        key: Some(k),
                        action: Action::BillingCycle(key.clone(), date, cycle),
                    };
                    self.modal = Some(Modal::Choice {
                        title: "How often does it renew?".to_string(),
                        hint: format!("renewal date {}", date.format("%-d %b %Y")),
                        items: vec![
                            item(
                                "Monthly",
                                "the date repeats every month",
                                'm',
                                Some(Cycle::Monthly),
                            ),
                            item(
                                "Yearly",
                                "the date repeats every year",
                                'y',
                                Some(Cycle::Yearly),
                            ),
                            item("Just this date", "no repeat", 'o', None),
                        ],
                        sel: 0,
                    });
                }
            },
            Then::GrantExpiry(key) => match parse_date(&value) {
                Err(e) => self.input_error(e),
                Ok(date) => {
                    self.modal = None;
                    let grant = Grant {
                        scope: "limits".to_string(),
                        count: 1,
                        expires_at: date.map(end_of_day),
                        note: "noted by hand".to_string(),
                        source: Source::Manual,
                        usable_now: None,
                    };
                    self.update_account(&key, |m| m.grants.push(grant));
                    self.say(Tone::Good, format!("{key}: reset noted"));
                }
            },
            Then::Setting(id) => match pages::settings::set_text(self, id, &value) {
                Ok(()) => {
                    self.modal = None;
                    self.reload();
                }
                Err(e) => self.input_error(e),
            },
        }
    }

    fn update_account(&mut self, key: &str, f: impl FnOnce(&mut store::AccountMeta)) {
        let result = match self.all.get_mut(key) {
            Some(acc) => {
                // The native login has no cswap dir until something is stored.
                let _ = crate::fsx::private_dir(&acc.dir());
                acc.update(f)
            }
            None => Ok(()),
        };
        match result {
            Ok(()) => self.reload(),
            Err(e) => self.fail(e),
        }
    }

    // -------------------------------------------------------------- actions

    pub fn dispatch(&mut self, action: Action) {
        match action {
            Action::GlobalEdit(id) => super::global::open(self, id, None),
            Action::GlobalAccount(key) => super::global::open(self, None, Some(&key)),
            Action::GlobalToggle(i) => super::global::toggle(self, i),
            Action::GlobalManage => super::global::manage(self),
            Action::GlobalField(i) => super::global::select(self, i),
            Action::GlobalSave => super::global::save(self),
            Action::GlobalConfirm => super::global::confirm(self),
            Action::GlobalRemove(id) => match crate::global::Book::remove(id) {
                Ok(()) => super::global::reload(self),
                Err(e) => self.fail(e),
            },
            // Escape steps back one level: out of the page to the menu, and
            // from the menu out of cswap.
            Action::Back => match self.focus {
                // A narrowed page shows everything again first.
                Focus::Main if self.spot.is_some() => self.spot = None,
                Focus::Main => self.focus = Focus::Nav,
                Focus::Nav => self.request_exit(None),
            },
            Action::Go(page) => {
                self.go(page);
                self.focus = Focus::Main;
            }
            Action::Row(i) => {
                self.focus = Focus::Main;
                if self.row() == i {
                    self.dispatch(Action::Activate);
                } else {
                    let p = self.page.index();
                    self.sel[p] = i;
                    self.clamp();
                    if self.page == Page::Analytics {
                        self.analytics.picked();
                    }
                }
            }
            Action::AnalyticsAccount(i) => self.dispatch(Action::Row(i)),
            Action::Activate => match self.page {
                Page::Overview | Page::Usage | Page::Accounts | Page::Analytics => {
                    if let Some(k) = self.selected_key() {
                        self.dispatch(Action::AccountMenu(k));
                    }
                }
                Page::Sync => {
                    if let Some(k) = self.selected_key() {
                        self.dispatch(Action::SyncOne(k));
                    }
                }
                Page::Instructions => self.dispatch(Action::InstructionsOpen),
                Page::Settings => self.dispatch(Action::SettingChange(0)),
                Page::Health => {
                    let fix = self.derived.checks.get(self.row()).and_then(|c| c.fix.clone());
                    if let Some(crate::health::Fix::SyncRepair(key)) = fix {
                        // The repair reads the account's latest sync report.
                        self.check_sync();
                        self.dispatch(Action::Repair(key));
                    } else if let Some(crate::health::Fix::Instructions(h)) = fix {
                        self.load_instructions();
                        // One thing to do: ask about it. A drifted file has
                        // more than one answer, so that opens the choices.
                        let drifted = self
                            .derived
                            .instructions
                            .agent(h)
                            .is_some_and(|a| a.drifted());
                        self.dispatch(if drifted {
                            Action::InstructionsMenu(h)
                        } else {
                            Action::InstructionsAsk(InstrOp::Share(h))
                        });
                    } else if let Some(crate::health::Fix::InstructionsSync) = fix {
                        self.dispatch(Action::InstructionsAsk(InstrOp::SyncAll));
                    } else if let Some(crate::health::Fix::InstructionsRestore) = fix {
                        self.dispatch(Action::InstructionsAsk(InstrOp::Restore));
                    } else if let Some(c) = self.derived.checks.get(self.row()) {
                        let mut body = vec![c.title.clone()];
                        if !c.detail.is_empty() {
                            body.push(String::new());
                            body.push(c.detail.clone());
                        }
                        self.modal = Some(Modal::Info {
                            title: c.area.clone(),
                            body,
                        });
                    }
                }
                Page::Root => {
                    if let Some(k) = self.selected_key() {
                        self.dispatch(Action::AccountMenu(k));
                    }
                }
                Page::Integrations => self.dispatch(Action::IntegrationMenu),
                Page::Resets => pages::resets::activate(self),
                Page::Sessions | Page::Help => {}
            },
            Action::IntegrationMenu => self.integration_menu(),
            Action::InstallHerdr => {
                self.modal = None;
                self.install_herdr();
            }
            Action::ShowHerdr => {
                self.modal = None;
                match crate::integration::show() {
                    Ok(()) => self.say(Tone::Good, "herdr shows the cswap layout now.".to_string()),
                    Err(e) => self.say(Tone::Warn, format!("{e:#}")),
                }
            }
            Action::FixHerdrPath => {
                self.modal = None;
                match crate::herdr_path::fix() {
                    Ok(_) => self.say(
                        Tone::Good,
                        "herdr starts the agents through cswap now. Running agents kept running."
                            .to_string(),
                    ),
                    Err(e) => self.say(Tone::Warn, format!("{e:#}")),
                }
                self.reload();
            }
            // To the Help page, and from it back to where `?` was pressed.
            Action::Help => {
                if self.page == Page::Help {
                    self.go(self.before_help);
                } else {
                    self.before_help = self.page;
                    self.go(Page::Help);
                    self.focus = Focus::Main;
                }
            }
            Action::RefreshAll => self.refresh_all(),
            Action::Refresh(key) => {
                if self.derived.logged_in.contains(&key) {
                    self.modal = None;
                    self.spawn_refresh(&key, false);
                } else {
                    self.say(Tone::Warn, format!("{key} is not signed in."));
                }
            }

            // ---- accounts
            Action::AddAccount => self.add_account(),
            Action::NewAccountName(h, suggestion) => self.input(
                &format!("New {} account", h.name()),
                "Name",
                &suggestion,
                "a short name such as work, used as --cswap=work · Enter goes on to the sign-in",
                Then::CreateAccount(h),
            ),
            Action::NewFromRoot(key) => self.new_from_root(&key),
            Action::AccountMenu(key) => self.account_menu(&key),
            Action::QuotaModels(key) => self.quota_models(&key),
            Action::Login(key) => self.login(&key),
            Action::DoLogin(key) => self.ask_where(&format!("Sign in to {key}"), |how| {
                Action::SignIn(key.clone(), how)
            }),
            Action::SignIn(key, how) => {
                self.modal = None;
                self.suspend = Some(Suspend::Login {
                    key,
                    created: false,
                    how,
                });
            }
            Action::CreateAccount(h, name, how) => {
                self.modal = None;
                match manage::create(h, &name) {
                    Ok(acc) => {
                        self.reload();
                        self.suspend = Some(Suspend::Login {
                            key: acc.key(),
                            created: true,
                            how,
                        });
                    }
                    Err(e) => self.fail(e),
                }
            }
            Action::Remove(key) => self.remove(&key),
            Action::DoRemove(key) => {
                self.modal = None;
                let result = match self.all.get(&key) {
                    Some(acc) => manage::remove(acc, &self.live),
                    None => Ok(()),
                };
                match result {
                    Ok(()) => {
                        self.reload();
                        self.say(Tone::Good, format!("{key} removed."));
                    }
                    Err(e) => self.fail(e),
                }
            }
            Action::EditLabel(key) => {
                let current = self.all.get(&key).map(|a| a.meta.label.clone()).unwrap_or_default();
                self.input(
                    &format!("Rename {current}"),
                    "Name",
                    &current,
                    "letters, digits, - _ . · used as --cswap=<name>",
                    Then::Label(key),
                );
            }
            Action::EditAliases(key) => {
                let (name, current) = self
                    .all
                    .get(&key)
                    .map(|a| (a.title(), a.meta.aliases.join(", ")))
                    .unwrap_or_default();
                self.input(
                    &format!("Aliases for {name}"),
                    "Aliases",
                    &current,
                    "extra names it answers to, separated by commas · empty clears them",
                    Then::Aliases(key),
                );
            }
            Action::EditPlan(key) => {
                let current = self
                    .reg
                    .get(&key)
                    .filter(|a| a.meta.plan_source == Source::Manual)
                    .and_then(|a| a.meta.plan.clone())
                    .unwrap_or_default();
                self.input(
                    &format!("Plan for {key}"),
                    "Plan name",
                    &current,
                    "such as Ultra · empty goes back to what the vendor reports",
                    Then::Plan(key),
                );
            }
            Action::Visibility(key) => {
                if self.all.get(&key).is_some_and(|a| !a.is_native()) {
                    self.modal = Some(Modal::Visibility { key, sel: 0 });
                }
            }
            Action::EditBilling(key) => {
                let current = self
                    .reg
                    .get(&key)
                    .and_then(|a| a.meta.billing.renews_on)
                    .map(|d| d.to_string())
                    .unwrap_or_default();
                self.input(
                    &format!("Renewal for {key}"),
                    "Next renewal date",
                    &current,
                    "YYYY-MM-DD, or 30d for thirty days from today · empty clears it",
                    Then::BillingDate(key),
                );
            }
            Action::BillingCycle(key, date, cycle) => {
                let item = |label: &str, detail: &str, k: char, cancelled| ChoiceItem {
                    heading: None,
                    label: label.to_string(),
                    detail: detail.to_string(),
                    enabled: true,
                    key: Some(k),
                    action: Action::BillingSave(key.clone(), date, cycle, cancelled),
                };
                self.modal = Some(Modal::Choice {
                    title: "What happens on that date?".to_string(),
                    hint: String::new(),
                    items: vec![
                        item("It renews", "the plan carries on", 'r', false),
                        item(
                            "It ends",
                            "cancelled: cswap will suggest using it up first",
                            'e',
                            true,
                        ),
                    ],
                    sel: 0,
                });
            }
            Action::BillingSave(key, date, cycle, cancelled) => {
                self.modal = None;
                self.update_account(&key, |m| {
                    m.billing = store::Billing {
                        cycle,
                        renews_on: Some(date),
                        cancelled,
                        source: Source::Manual,
                    }
                });
                self.say(Tone::Good, format!("{key}: renewal saved"));
            }
            Action::AddGrant(key) => self.input(
                &format!("Note a reset for {key}"),
                "It expires on",
                "",
                "YYYY-MM-DD, or 30d · empty if it does not expire · cswap only tracks it, it cannot spend it",
                Then::GrantExpiry(key),
            ),
            Action::ClearGrants(key) => {
                self.modal = None;
                self.update_account(&key, |m| m.grants.clear());
                self.say(Tone::Good, format!("{key}: hand-noted resets cleared"));
            }
            Action::SetDefault(key) => {
                self.modal = None;
                let Some(acc) = self.all.get(&key) else { return };
                let (h, id) = (acc.harness, acc.meta.id.to_string());
                let bin = h.spec().bins[0];
                let who = if acc.is_native() {
                    format!("{}'s root login", h.name())
                } else {
                    acc.title()
                };
                if self.is_default(acc) {
                    self.say(
                        Tone::Info,
                        format!("{who} is already the default for `cswap {bin}`."),
                    );
                    return;
                }
                match manage::set_start(h, &id) {
                    Ok(_) => {
                        self.reload();
                        self.say(
                            Tone::Good,
                            format!("{who} is now the default for `cswap {bin}`."),
                        );
                    }
                    Err(e) => self.fail(e),
                }
            }
            Action::Launch(key) => {
                self.modal = None;
                if let Some(Err(e)) = self.all.get(&key).map(access::check_launch) {
                    return self.fail(e);
                }
                if !self.derived.logged_in.contains(&key) {
                    self.say(Tone::Warn, format!("{key} is not signed in. Press l to sign in."));
                    return;
                }
                self.request_exit(Some(Exit::Launch { key }));
            }

            // ---- sync
            Action::SyncAll => self.sync_all(),
            Action::SyncOne(key) => {
                self.sync_one(&key);
                self.check_sync();
            }
            Action::Repair(key) => {
                let shadowed = self
                    .sync_reports
                    .get(&key)
                    .map(|r| r.names(sync::State::Shadowed))
                    .unwrap_or_default();
                if shadowed.is_empty() {
                    self.say(Tone::Info, format!("{key} has nothing to repair."));
                } else if self.is_live(&key) {
                    self.say(Tone::Warn, format!("{key} has a session running. Close it first."));
                } else {
                    self.confirm(
                        &format!("Repair {key}"),
                        vec![
                            format!("{} keeps its own copy of:", key),
                            format!("  {}", shadowed.join(", ")),
                            String::new(),
                            "They will be moved to ~/.cswap/parked/ and replaced by links to the"
                                .to_string(),
                            "agent's own files. Nothing is deleted and nothing is merged."
                                .to_string(),
                        ],
                        "Move aside and relink",
                        false,
                        Action::DoRepair(key),
                    );
                }
            }
            Action::InstallAgent(h, plan) => {
                self.modal = None;
                self.suspend = Some(Suspend::Install(h, plan));
            }
            Action::InstructionsOpen => self.instructions_open(),
            Action::InstructionsMenu(h) => self.instructions_menu(h),
            Action::InstructionsAsk(op) => self.instructions_ask(op),
            Action::InstructionsDo(op) => {
                self.modal = None;
                self.instructions_do(op);
            }
            Action::DoRepair(key) => {
                self.modal = None;
                let Some(acc) = self.all.get(&key) else { return };
                let hs = self.hs.get(&acc.harness).cloned().unwrap_or_default();
                match sync::repair(acc.harness, &key, &acc.config_dir(), &hs.sync.exclude) {
                    Ok(Some(park)) => {
                        self.check_sync();
                        self.reload();
                        self.say(
                            Tone::Good,
                            format!("Moved to {}", crate::paths::tilde(&park)),
                        );
                    }
                    Ok(None) => self.say(Tone::Info, "Nothing needed repair."),
                    Err(e) => self.fail(e),
                }
            }

            // ---- analytics
            Action::GlobalDetail(row) => self.global_detail(row),
            Action::AnalyticsTab(i) => {
                use pages::analytics::Tab;
                self.analytics.show(Tab::ALL[i.min(Tab::ALL.len() - 1)]);
                self.focus = Focus::Main;
            }
            Action::AnalyticsFilter(i) => self.choose_filter(i),
            Action::AnalyticsPer(i) => {
                use pages::analytics::Per;
                self.analytics.set_per(Per::ALL[i.min(Per::ALL.len() - 1)]);
            }
            Action::AnalyticsNow => self.analytics_now(),
            Action::AnalyticsChart => {}
            Action::AnalyticsCycles => self.focus_cycles(),
            Action::AnalyticsCycle(i) => self.click_cycle(i),
            Action::AnalyticsCyclePick(i) => self.filter_to_cycle(i),
            Action::AnalyticsNextFilter => self.next_filter(),
            Action::AnalyticsGroup(i) => {
                use pages::analytics::GroupBy;
                self.analytics.group = GroupBy::ALL[i.min(GroupBy::ALL.len() - 1)];
            }
            Action::AnalyticsPick(back) => {
                self.analytics.pick = back;
            }
            Action::AnalyticsReload => self.load_analytics(),

            // ---- settings
            Action::SettingsTab(i) => {
                self.settings_tab = i.min(pages::settings::TABS.len() - 1);
                self.sel[Page::Settings.index()] = 0;
                self.focus = Focus::Main;
                self.read_permission_defaults();
                self.look_for_fastgate();
                self.read_usage_service();
            }
            Action::SettingChange(dir) => pages::settings::change(self, dir),
            Action::OpenSettingsPicker(i) => {
                self.sel[Page::Settings.index()] = i;
                self.focus = Focus::Main;
                pages::settings::change(self, 0);
            }
            Action::PermissionChoice(id, value) => pages::settings::choose_permission(self, id, value),

            // ---- modal plumbing
            Action::ModalCancel => {
                if matches!(self.modal, Some(Modal::Permissions { .. })) {
                    self.hits.clear();
                }
                self.modal = match self.modal.take() {
                    Some(Modal::Confirm { on_cancel, .. }) => on_cancel.map(|modal| *modal),
                    _ => None,
                };
            }
            Action::ModalPick(i) => {
                if let Some(Modal::Choice { items, sel, .. } | Modal::Permissions { items, sel, .. }) = &mut self.modal {
                    *sel = i;
                    if let Some(item) = items.get(i).filter(|it| it.enabled).cloned() {
                        self.dispatch(Action::ModalCancel);
                        self.dispatch(item.action);
                    }
                }
            }
            Action::Ignore => {}
            Action::Tick(i) if matches!(self.modal, Some(Modal::Visibility { .. })) => {
                self.toggle_visibility(i)
            }
            Action::Tick(i) => {
                if let Some(Modal::Ticks { items, sel, .. }) = &mut self.modal {
                    if let Some(item) = items.get_mut(i) {
                        *sel = i;
                        if item.enabled {
                            item.on = !item.on;
                        }
                    }
                }
            }
            Action::ModalOk => match self.modal.clone() {
                Some(Modal::Confirm { action, .. }) => {
                    self.modal = None;
                    self.dispatch(*action);
                }
                Some(Modal::Input { then, value, .. }) => self.submit(then, value),
                Some(Modal::Choice { sel, .. } | Modal::Permissions { sel, .. }) => self.dispatch(Action::ModalPick(sel)),
                Some(Modal::Ticks { items, then, .. }) => {
                    self.modal = None;
                    self.save_ticks(then, items);
                }
                _ => self.modal = None,
            },
        }
    }

    fn add_account(&mut self) {
        let items = Harness::ALL
            .into_iter()
            .enumerate()
            .map(|(i, h)| {
                let installed = self.derived.bins.get(&h).is_some_and(|b| b.is_some());
                let count = self.reg.of(h).filter(|a| !a.is_native()).count();
                let detail = if !installed {
                    format!("`{}` is not installed", h.spec().bins[0])
                } else if count == 0 {
                    "no accounts yet".to_string()
                } else {
                    format!("{count} account{}", if count == 1 { "" } else { "s" })
                };
                ChoiceItem {
                    heading: None,
                    label: h.name().to_string(),
                    detail,
                    enabled: installed && h.wrappable(),
                    key: char::from_digit(i as u32 + 1, 10),
                    action: Action::NewAccountName(h, String::new()),
                }
            })
            .collect();
        self.modal = Some(Modal::Choice {
            title: "Add an account".to_string(),
            hint: "pick the agent · name the account · sign in here or remotely".to_string(),
            items,
            sel: 0,
        });
    }

    /// Start an account for the login an agent's root holds. The login is
    /// not copied: one login in two places stops working as soon as either
    /// side renews it. The agent's sign-in runs, and you sign in again.
    fn new_from_root(&mut self, key: &str) {
        let Some(acc) = self.all.get(key) else { return };
        let h = acc.harness;
        if !self.derived.logged_in.contains(key) {
            self.say(
                Tone::Warn,
                format!(
                    "{} is not signed in, so there is no login to make an account from.",
                    h.name()
                ),
            );
            return;
        }
        if let Some(twin) = manage::duplicate_of(&self.all, acc) {
            self.say(
                Tone::Info,
                format!("{} already holds this login.", twin.title()),
            );
            return;
        }
        if !h.wrappable() || self.derived.bins.get(&h).is_none_or(|b| b.is_none()) {
            self.say(
                Tone::Warn,
                format!("cswap cannot hold accounts for {}.", h.name()),
            );
            return;
        }
        let suggestion = manage::suggest_name(&self.all, h, acc.email());
        let who = match acc.email() {
            "" => "the same login".to_string(),
            e => e.to_string(),
        };
        self.input(
            &format!("Account from {}'s root login", h.name()),
            "Name",
            &suggestion,
            &format!("next you sign in as {who} again · cswap never copies a login"),
            Then::CreateAccount(h),
        );
    }

    /// Tick the agents a shell wraps. A tick is what the shell does now: an
    /// agent counts only once the shell's rc file loads cswap.
    pub fn shell_menu(&mut self, at: usize) {
        let Some(shell) = self.derived.shells.get(at) else {
            return;
        };
        let items = Harness::ALL
            .into_iter()
            .map(|h| {
                let installed = self.derived.bins.get(&h).is_some_and(|b| b.is_some());
                let shimmed = shell.shimmed.contains(&h);
                let on = shell.wraps(h);
                TickItem {
                    id: h.id().to_string(),
                    label: h.spec().bins[0].to_string(),
                    detail: if shimmed {
                        "PATH shim is on: every shell runs it through cswap".to_string()
                    } else if installed {
                        h.name().to_string()
                    } else {
                        format!("{} · not installed", h.name())
                    },
                    // A shim covers every shell: nothing to choose here.
                    enabled: installed && !shimmed,
                    was: on,
                    on,
                }
            })
            .collect();
        let hint = match (&shell.rc, shell.loaded) {
            (Some(rc), Some(true)) => format!("{} loads cswap", paths::tilde(rc)),
            (Some(rc), _) => format!("saving adds one line to {}", paths::tilde(rc)),
            (None, _) => {
                "cswap cannot write this shell's profile: it shows the line to add".to_string()
            }
        };
        self.modal = Some(Modal::Ticks {
            title: format!("Agents wrapped in {}", shell.name),
            hint,
            items,
            sel: 0,
            then: Ticks::Shell(shell.name.to_string()),
        });
    }

    /// The agents that go through cswap whatever starts them.
    pub fn shims_menu(&mut self) {
        let chosen = crate::shim::chosen(&self.settings);
        let items = Harness::ALL
            .into_iter()
            .map(|h| {
                let installed = self.derived.bins.get(&h).is_some_and(|b| b.is_some());
                let on = chosen.contains(&h);
                TickItem {
                    id: h.id().to_string(),
                    label: h.spec().bins[0].to_string(),
                    detail: if installed {
                        h.name().to_string()
                    } else {
                        format!("{} · not installed", h.name())
                    },
                    enabled: installed || on,
                    was: on,
                    on,
                }
            })
            .collect();
        self.modal = Some(Modal::Ticks {
            title: "Agents with a PATH shim".to_string(),
            hint: "saving adds one line to your login files · none ticked removes it again"
                .to_string(),
            items,
            sel: 0,
            then: Ticks::Shims,
        });
    }

    fn save_ticks(&mut self, then: Ticks, items: Vec<TickItem>) {
        if items.iter().all(|it| it.on == it.was) {
            self.say(Tone::Info, "Nothing changed.");
            return;
        }
        match then {
            Ticks::Shims => {
                let agents: Vec<Harness> = Harness::ALL
                    .into_iter()
                    .filter(|h| items.iter().any(|it| it.on && it.id == h.id()))
                    .collect();
                let saved = crate::shim::set(&agents);
                self.reload();
                let saved = match saved {
                    Ok(saved) => saved,
                    Err(e) => return self.fail(e),
                };
                if agents.is_empty() {
                    let files: Vec<String> =
                        saved.removed_from.iter().map(|f| paths::tilde(f)).collect();
                    let mut body = vec!["The links are removed.".to_string()];
                    if !files.is_empty() {
                        body.push(format!("The PATH line is out of {}.", files.join(" and ")));
                    }
                    body.push(String::new());
                    body.push(
                        "Programs that are running keep the PATH they have. A shim that is gone"
                            .to_string(),
                    );
                    body.push("is skipped, so the real agent starts.".to_string());
                    self.modal = Some(Modal::Info {
                        title: "PATH shims are off".to_string(),
                        body,
                    });
                    return;
                }
                let bins: Vec<&str> = agents.iter().map(|h| h.spec().bins[0]).collect();
                let mut body = Vec::new();
                for file in &saved.added_to {
                    body.push(format!("Added the PATH line to {}.", paths::tilde(file)));
                }
                if !body.is_empty() {
                    body.push(String::new());
                }
                body.extend(
                    [
                        "When it takes hold:",
                        "  · a new terminal: at once, when its shell loads cswap",
                        "  · every other program: after your next login",
                        "  · herdr, now: run this in a terminal outside herdr",
                        "      hc server restart --fresh",
                        "",
                        "These agents now run through cswap in every shell, so their",
                        "per-shell choice above is locked. Your lists are kept.",
                        "",
                        "Health says whether a bare launch reaches cswap from where the",
                        "dashboard runs. Undo: tick none here, or `cswap shims off`.",
                    ]
                    .map(str::to_string),
                );
                self.modal = Some(Modal::Info {
                    title: format!("PATH shims are on for {}", bins.join(", ")),
                    body,
                });
            }
            Ticks::Shell(name) => {
                // An agent with a PATH shim is locked in the dialog. Its place
                // on this shell's own list stays as it was, for when the shim
                // goes.
                let shimmed = crate::shim::chosen(&self.settings);
                let listed = self.settings.shells.get(&name).cloned().unwrap_or_default();
                let agents: Vec<Harness> = Harness::ALL
                    .into_iter()
                    .filter(|h| {
                        if shimmed.contains(h) {
                            listed.iter().any(|id| id == h.id())
                        } else {
                            items.iter().any(|it| it.on && it.id == h.id())
                        }
                    })
                    .collect();
                let saved = crate::shell::set_chosen(&name, &agents);
                self.reload();
                let saved = match saved {
                    Ok(saved) => saved,
                    Err(e) => return self.fail(e),
                };
                let bins: Vec<&str> = agents.iter().map(|h| h.spec().bins[0]).collect();
                let what = if bins.is_empty() {
                    format!("{name} wraps no agent now.")
                } else {
                    format!("{name} now wraps {}.", bins.join(", "))
                };
                if let Some(line) = saved.by_hand {
                    self.modal = Some(Modal::Info {
                        title: what,
                        body: vec![
                            format!("Add this line to {name}'s profile, then open a new terminal:"),
                            String::new(),
                            line,
                        ],
                    });
                    return;
                }
                let added = match saved.added_to {
                    Some(rc) => format!(" Added the cswap line to {}.", paths::tilde(&rc)),
                    None => String::new(),
                };
                self.say(
                    Tone::Good,
                    format!("{what}{added} Open a new terminal to use it."),
                );
            }
        }
    }

    /// What can be done with an agent's own login.
    fn root_menu(&mut self, key: &str) {
        let Some(acc) = self.all.get(key) else { return };
        let h = acc.harness;
        let bin = h.spec().bins[0];
        let signed_in = self.derived.logged_in.contains(key);
        let is_default = self.is_default(acc);
        let twin = manage::duplicate_of(&self.all, acc).map(|t| t.title());
        let k = key.to_string();
        let item =
            |label: String, detail: String, key: char, enabled: bool, action: Action| ChoiceItem {
                heading: None,
                label,
                detail,
                enabled,
                key: Some(key),
                action,
            };
        let items = grouped(vec![
            (
                "LAUNCH",
                vec![
                    item(
                        format!("Open {bin} on its root login"),
                        "closes the dashboard and starts the agent".to_string(),
                        'o',
                        signed_in,
                        Action::Launch(k.clone()),
                    ),
                    item(
                        "Set as default".to_string(),
                        default_detail(bin, is_default),
                        'd',
                        !is_default,
                        Action::SetDefault(k.clone()),
                    ),
                ],
            ),
            (
                "USAGE",
                vec![item(
                    "Refresh usage".to_string(),
                    String::new(),
                    'u',
                    signed_in,
                    Action::Refresh(k.clone()),
                )],
            ),
            (
                "ACCOUNT",
                vec![item(
                    "Create an account from this login".to_string(),
                    match &twin {
                        Some(t) => format!("{t} already holds it"),
                        None if !signed_in => "not signed in".to_string(),
                        None => "name it, then sign in again".to_string(),
                    },
                    'c',
                    signed_in && twin.is_none() && h.wrappable(),
                    Action::NewFromRoot(k),
                )],
            ),
        ]);
        let mut hint = acc.email().to_string();
        if hint.is_empty() {
            hint = "not signed in".to_string();
        }
        self.modal = Some(Modal::Choice {
            title: format!("{} · root login", h.name()),
            hint,
            items,
            sel: 0,
        });
    }

    // ---------------------------------------------------------- instructions

    fn instructions_open(&mut self) {
        use crate::instructions::State;
        use pages::instructions::Row;
        self.load_instructions();
        match pages::instructions::rows(self).get(self.row()).cloned() {
            Some(Row::Main) => match &self.derived.instructions_text {
                Some(text) => {
                    let main = &self.derived.instructions.main;
                    let mut note = main
                        .as_ref()
                        .map(|m| crate::instructions::size(m.size))
                        .unwrap_or_default();
                    if let Some(t) = main.as_ref().and_then(|m| m.modified) {
                        note.push_str(&format!(
                            " · changed {}",
                            crate::model::ago(t.into(), Utc::now())
                        ));
                    }
                    self.modal = Some(Modal::Doc {
                        title: crate::paths::tilde(&crate::instructions::main_file()),
                        note,
                        text: text.clone(),
                        plain: false,
                        offset: 0,
                    });
                }
                None if self.derived.instructions.in_use() => {
                    self.dispatch(Action::InstructionsAsk(InstrOp::Restore))
                }
                None => self.dispatch(Action::InstructionsAsk(InstrOp::SyncAll)),
            },
            Some(Row::Agent(h)) => self.instructions_menu(h),
            Some(Row::Section) => self.section_menu(),
            Some(Row::Account(key)) => {
                let s = &self.derived.instructions;
                let Some(acc) = s.accounts.iter().find(|a| a.key == key) else {
                    return;
                };
                let agent_reads = s
                    .agent(acc.harness)
                    .is_some_and(|a| a.state == State::Linked);
                if acc.state == State::Linked {
                    self.say(
                        Tone::Info,
                        format!(
                            "{key} reads the main file through {}'s own file.",
                            acc.harness.name()
                        ),
                    );
                } else if !agent_reads {
                    self.say(
                        Tone::Info,
                        format!(
                            "{key} follows {}'s file, which does not read the main file. Share it with the agent first.",
                            acc.harness.name()
                        ),
                    );
                } else if acc.state == State::Missing {
                    self.dispatch(Action::SyncOne(key));
                } else {
                    // A file of its own where sync's link belongs.
                    self.check_sync();
                    self.dispatch(Action::Repair(key));
                }
            }
            None => {}
        }
    }

    /// Enter on the cswap section's row: the switch, or both choices when
    /// the block there is from another cswap.
    fn section_menu(&mut self) {
        use crate::instructions::{self as ins, Section};
        if let Some(err) = self.derived.instructions_error.clone() {
            self.say(Tone::Bad, err);
            return;
        }
        let Some(text) = self.derived.instructions_text.clone() else {
            self.say(Tone::Bad, "There is no main instructions file yet.");
            return;
        };
        match ins::section_state(&text) {
            Ok(Section::Off) => self.dispatch(Action::InstructionsAsk(InstrOp::Section(true))),
            Ok(Section::On { current: true }) => {
                self.dispatch(Action::InstructionsAsk(InstrOp::Section(false)))
            }
            Ok(Section::On { current: false }) => {
                let item = |label: &str, detail: &str, on: bool| ChoiceItem {
                    heading: None,
                    label: label.to_string(),
                    detail: detail.to_string(),
                    enabled: true,
                    key: None,
                    action: Action::InstructionsAsk(InstrOp::Section(on)),
                };
                self.modal = Some(Modal::Choice {
                    title: "The cswap section".to_string(),
                    hint: "from another cswap version".to_string(),
                    items: vec![
                        item("Bring it up to date", "this cswap's text replaces it", true),
                        item("Take it out", "the block between the markers goes", false),
                    ],
                    sel: 0,
                });
            }
            Err(e) => self.fail(e),
        }
    }

    fn instructions_menu(&mut self, h: Harness) {
        use crate::instructions::State;
        let s = &self.derived.instructions;
        if s.main.is_none() {
            let op = if s.in_use() {
                InstrOp::Restore
            } else {
                InstrOp::SyncAll
            };
            self.dispatch(Action::InstructionsAsk(op));
            return;
        }
        let Some(a) = s.agent(h).cloned() else { return };
        match a.state {
            State::NoAgent => {
                self.say(
                    Tone::Info,
                    format!(
                        "{} is not installed here, so cswap does not make {}. Install it first.",
                        h.name(),
                        crate::paths::tilde(&h.native_dir())
                    ),
                );
                return;
            }
            State::NoFolder => {
                // One thing to do, so ask about it straight away.
                self.dispatch(Action::InstructionsAsk(InstrOp::Share(h)));
                return;
            }
            State::FollowsClaude => {
                self.say(
                    Tone::Info,
                    format!(
                        "{} has no instruction file of its own: it reads Claude Code's.",
                        h.name()
                    ),
                );
                return;
            }
            _ => {}
        }
        let item = |label: &str, detail: &str, op: InstrOp| ChoiceItem {
            heading: None,
            label: label.to_string(),
            detail: detail.to_string(),
            enabled: true,
            key: None,
            action: Action::InstructionsAsk(op),
        };
        let mut items = Vec::new();
        if !a.share {
            items.push(item(
                "Share the main file",
                "its own file moves to ~/.cswap/parked/instructions/ first",
                InstrOp::Share(h),
            ));
        } else if a.state == State::Linked {
            items.push(item(
                "Stop sharing",
                "it keeps a copy of today's text; later changes do not reach it",
                InstrOp::Unshare(h),
            ));
        } else {
            items.push(item(
                "Put the link back",
                "its file moves to ~/.cswap/parked/instructions/ first",
                InstrOp::Repair(h),
            ));
            if matches!(a.state, State::Copy { .. }) {
                items.push(item(
                    "Use its copy as the main file",
                    "the main file moves to ~/.cswap/parked/instructions/ first",
                    InstrOp::Take(h),
                ));
            }
            items.push(item(
                "Stop sharing",
                "it keeps the file it has now",
                InstrOp::Unshare(h),
            ));
        }
        let path = a
            .path
            .as_deref()
            .map(crate::paths::tilde)
            .unwrap_or_default();
        self.modal = Some(Modal::Choice {
            title: format!("{} · {path}", h.name()),
            hint: a.state.word().to_string(),
            items,
            sel: 0,
        });
    }

    fn instructions_ask(&mut self, op: InstrOp) {
        use crate::instructions::{self as ins, State};
        use crate::paths::tilde;
        let main = tilde(&ins::main_file());
        let parked = "~/.cswap/parked/instructions/";
        let agent = |h: Harness| {
            self.derived
                .instructions
                .agent(h)
                .cloned()
                .map(|a| (a.path.as_deref().map(tilde).unwrap_or_default(), a))
        };
        let (title, body, yes) = match op {
            InstrOp::SyncAll => {
                self.load_instructions();
                let s = &self.derived.instructions;
                let first = s.main.is_none();
                let mut body = match s.sync_plan() {
                    Ok(plan) if plan.is_empty() => {
                        self.say(
                            Tone::Info,
                            "Every agent reads the main file. Nothing to link.",
                        );
                        return;
                    }
                    Ok(plan) => plan,
                    Err(why) => {
                        self.say(Tone::Warn, why);
                        return;
                    }
                };
                body.push(String::new());
                body.push(format!(
                    "Files in the way move to {parked}. Nothing is deleted."
                ));
                if first {
                    body.push("Grok reads Claude Code's file, so it follows.".to_string());
                    ("Share one instruction file", body, "Set up")
                } else {
                    ("Link every agent to the main file", body, "Link all")
                }
            }
            InstrOp::Share(h) => {
                let Some((path, a)) = agent(h) else { return };
                if a.state == State::NoAgent {
                    self.say(
                        Tone::Info,
                        format!("{} is not installed here. Install it first.", h.name()),
                    );
                    return;
                }
                if a.state == State::NoFolder {
                    (
                        "Make its folder and share the main file",
                        vec![
                            format!(
                                "{} is installed, but {} does not exist yet.",
                                h.name(),
                                tilde(&h.native_dir())
                            ),
                            "The folder is made, and".to_string(),
                            format!("{path} becomes a link to {main}."),
                        ],
                        "Make and link",
                    )
                } else {
                    (
                        "Share the main file",
                        vec![
                            format!("{path} becomes a link to {main}."),
                            format!("A file there now moves to {parked} first."),
                        ],
                        "Share",
                    )
                }
            }
            InstrOp::Unshare(h) => {
                let Some((path, a)) = agent(h) else { return };
                let first = if a.state == State::Linked {
                    format!("{path} becomes a plain copy of today's main file.")
                } else {
                    format!("{path} stays as it is.")
                };
                (
                    "Stop sharing",
                    vec![
                        first,
                        format!("Later changes to {main} no longer reach {}.", h.name()),
                    ],
                    "Stop sharing",
                )
            }
            InstrOp::Repair(h) => {
                let Some((path, a)) = agent(h) else { return };
                if !a.drifted() {
                    self.say(
                        Tone::Info,
                        format!("{} reads the main file. Nothing to repair.", h.name()),
                    );
                    return;
                }
                let mut body = vec![
                    format!("{path} is {}.", a.state.word()),
                    format!("It moves to {parked} and becomes a link to {main} again."),
                ];
                if matches!(a.state, State::Copy { newer: true, .. }) {
                    body.push(String::new());
                    body.push(
                        "Its copy is newer than the main file. To keep that text, use its copy as the main file instead."
                            .to_string(),
                    );
                }
                ("Put the link back", body, "Move aside and relink")
            }
            InstrOp::Take(h) => {
                let Some((path, _)) = agent(h) else { return };
                (
                    "Use its copy as the main file",
                    vec![
                        format!("The text of {path} becomes {main},"),
                        "and the backup copy follows it.".to_string(),
                        format!("The main file as it is now moves to {parked} first."),
                        format!("Then {path} is a link to the main file again."),
                    ],
                    "Use its copy",
                )
            }
            InstrOp::Section(true) => {
                let mut body = vec![
                    format!("This block goes at the end of {main}, or replaces"),
                    "the one there now. Nothing outside its markers changes.".to_string(),
                    format!("The file as it is now is kept in {parked} first."),
                    String::new(),
                ];
                body.extend(ins::section_text().lines().map(str::to_string));
                ("Add the cswap section", body, "Add it")
            }
            InstrOp::Section(false) => (
                "Take the cswap section out",
                vec![
                    format!("The block between the cswap markers leaves {main}."),
                    "Nothing outside the markers changes.".to_string(),
                    format!("The file as it is now is kept in {parked} first."),
                ],
                "Take it out",
            ),
            InstrOp::Restore => (
                "Restore the main file",
                vec![
                    format!("Copy {} back to {main}.", tilde(&ins::backup_file())),
                    "The agents that share it read it again at once.".to_string(),
                ],
                "Restore",
            ),
        };
        self.confirm(title, body, yes, false, Action::InstructionsDo(op));
    }

    fn instructions_do(&mut self, op: InstrOp) {
        use crate::instructions as ins;
        use crate::paths::tilde;
        let kept = |d: &ins::Done| {
            d.park_dir()
                .map(|p| format!(" · the old files are in {}", tilde(p)))
                .unwrap_or_default()
        };
        let result: anyhow::Result<String> = match op {
            InstrOp::SyncAll => ins::sync_all().map(|d| {
                // One line at the foot of the screen, so few words.
                let mut parts = Vec::new();
                match &d.made {
                    Some(ins::Source::Backup) => {
                        parts.push("Restored the main file from its backup".to_string())
                    }
                    Some(ins::Source::Agent(_)) => parts.push("Set up the main file".to_string()),
                    None => {}
                }
                let n = d.linked.len();
                if n > 0 {
                    parts.push(format!("{n} agent{} linked", if n == 1 { "" } else { "s" }));
                }
                if !d.created.is_empty() {
                    let made: Vec<_> = d.created.iter().map(|p| tilde(p)).collect();
                    parts.push(format!("made {}", made.join(", ")));
                }
                if !d.skipped.is_empty() {
                    let left: Vec<_> = d.skipped.iter().map(|h| h.name()).collect();
                    parts.push(format!("{} left alone: a newer copy", left.join(", ")));
                }
                parts.join(" · ") + &kept(&d)
            }),
            InstrOp::Share(h) => ins::share(h, true)
                .map(|d| format!("{} reads the main file now{}", h.name(), kept(&d))),
            InstrOp::Unshare(h) => {
                ins::unshare(h).map(|_| format!("{} keeps a copy of its own now.", h.name()))
            }
            InstrOp::Repair(h) => ins::repair(Some(h))
                .map(|d| format!("{} reads the main file again{}", h.name(), kept(&d))),
            InstrOp::Take(h) => ins::take(h)
                .map(|d| format!("{}'s copy is the main file now{}", h.name(), kept(&d))),
            InstrOp::Restore => {
                ins::restore().map(|_| "Restored the main file from its backup.".to_string())
            }
            InstrOp::Section(on) => ins::set_section(on).map(|d| match (d.unchanged, on) {
                (true, _) => "Nothing to change.".to_string(),
                (false, true) => "The cswap section is in the main file.".to_string(),
                (false, false) => "Took the cswap section out of the main file.".to_string(),
            }),
        };
        match result {
            Ok(text) => {
                self.reload();
                self.say(Tone::Good, text);
            }
            Err(e) => self.fail(e),
        }
    }

    fn quota_models(&mut self, key: &str) {
        let Some(acc) = self.all.get(key) else { return };
        let Some(snap) = acc.snapshot() else { return };
        let body: Vec<_> = snap
            .model_groups()
            .flat_map(|group| {
                std::iter::once(group.label.clone())
                    .chain(group.models.iter().map(|model| format!("  {model}")))
            })
            .collect();
        if !body.is_empty() {
            self.modal = Some(Modal::Models {
                title: format!("Models · {}", acc.title()),
                body,
                offset: 0,
            });
        }
    }

    fn account_menu(&mut self, key: &str) {
        let Some(acc) = self.all.get(key) else { return };
        if acc.is_native() {
            self.root_menu(key);
            return;
        }
        let h = acc.harness;
        let signed_in = self.derived.logged_in.contains(key);
        let is_default = self.is_default(acc);
        let on = access::enabled(acc);
        let bin = h.spec().bins[0];
        let k = key.to_string();
        let visibility = if !on {
            "disabled · on the Accounts page only".to_string()
        } else {
            match access::hidden_tabs(acc).as_slice() {
                [] => "on, on every page".to_string(),
                hidden if hidden.len() == Tab::ALL.len() => "on, on no page".to_string(),
                hidden => format!(
                    "on, not on {}",
                    hidden
                        .iter()
                        .map(|t| t.title())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            }
        };
        let item =
            |label: &str, detail: &str, key: char, enabled: bool, action: Action| ChoiceItem {
                heading: None,
                label: label.to_string(),
                detail: detail.to_string(),
                enabled,
                key: Some(key),
                action,
            };
        let mut usage = vec![
            item(
                "Refresh usage",
                "",
                'u',
                signed_in,
                Action::Refresh(k.clone()),
            ),
            item(
                "Note an available reset",
                "for resets the vendor does not report",
                'n',
                true,
                Action::AddGrant(k.clone()),
            ),
            item(
                "Add a global reset",
                "for this account or others",
                'g',
                true,
                Action::GlobalAccount(k.clone()),
            ),
        ];
        if acc
            .snapshot()
            .is_some_and(|snap| snap.model_groups().next().is_some())
        {
            usage.insert(
                1,
                item(
                    "Models by quota group",
                    "",
                    'm',
                    true,
                    Action::QuotaModels(k.clone()),
                ),
            );
        }
        if !acc.meta.grants.is_empty() {
            usage.push(item(
                "Clear hand-noted resets",
                "",
                'c',
                true,
                Action::ClearGrants(k.clone()),
            ));
        }
        let items = grouped(vec![
            (
                "LAUNCH",
                vec![
                    item(
                        &format!("Open {bin} on this account"),
                        if on {
                            "closes the dashboard and starts the agent"
                        } else {
                            "it is disabled"
                        },
                        'o',
                        signed_in && on,
                        Action::Launch(k.clone()),
                    ),
                    item(
                        "Set as default",
                        &if on {
                            default_detail(bin, is_default)
                        } else {
                            "it is disabled".to_string()
                        },
                        'd',
                        !is_default && on,
                        Action::SetDefault(k.clone()),
                    ),
                ],
            ),
            ("USAGE", usage),
            (
                "ACCOUNT",
                vec![
                    item(
                        if signed_in {
                            "Sign in again"
                        } else {
                            "Sign in"
                        },
                        "",
                        'l',
                        true,
                        Action::Login(k.clone()),
                    ),
                    item("Rename", "", 'e', true, Action::EditLabel(k.clone())),
                    item(
                        "Set aliases",
                        "extra names it answers to",
                        'E',
                        true,
                        Action::EditAliases(k.clone()),
                    ),
                    item("Set plan name", "", 'p', true, Action::EditPlan(k.clone())),
                    item(
                        "Set renewal date",
                        "monthly or yearly",
                        'b',
                        true,
                        Action::EditBilling(k.clone()),
                    ),
                ],
            ),
            // On its own: it changes where the account shows up and whether
            // anything starts on it.
            (
                "",
                vec![item(
                    "Enable and show in tabs…",
                    &visibility,
                    'v',
                    true,
                    Action::Visibility(k.clone()),
                )],
            ),
            // Set apart, so it is not picked by a slip.
            (
                "",
                vec![item(
                    "Remove account",
                    "deletes its login",
                    'x',
                    true,
                    Action::Remove(k),
                )],
            ),
        ]);
        let mut hint = acc.email().to_string();
        if hint.is_empty() {
            hint = key.to_string();
        }
        self.modal = Some(Modal::Choice {
            title: format!("{} · {}", h.name(), acc.title()),
            hint,
            items,
            sel: 0,
        });
    }

    /// Toggle row `i` of the visibility dialog and save it at once.
    fn toggle_visibility(&mut self, i: usize) {
        let Some(Modal::Visibility { key, sel }) = &mut self.modal else {
            return;
        };
        let Some(row) = super::visibility::ROWS.get(i).copied() else {
            return;
        };
        *sel = i;
        let key = key.clone();
        let Some(acc) = self.all.get_mut(&key) else {
            return;
        };
        let done = super::visibility::toggle(acc, row);
        self.reload();
        match done {
            Ok(Some(note)) => self.say(Tone::Info, note),
            Ok(None) => {}
            Err(e) => self.fail(e),
        }
    }

    fn login(&mut self, key: &str) {
        let Some(acc) = self.all.get(key) else { return };
        if acc.is_native() {
            self.say(
                Tone::Info,
                format!(
                    "{key} is {}'s own login. Run `{}` and sign in there.",
                    acc.harness.name(),
                    acc.harness.spec().bins[0]
                ),
            );
            return;
        }
        if self.is_live(key) {
            self.say(
                Tone::Warn,
                format!("{key} has a session running. Close it first."),
            );
            return;
        }
        if self.derived.logged_in.contains(key) {
            self.confirm(
                &format!("Sign in to {key} again"),
                vec![
                    format!("{} is signed in as {}.", acc.title(), display_email(acc)),
                    String::new(),
                    format!(
                        "The dashboard steps aside for {}'s own sign-in.",
                        acc.harness.name()
                    ),
                    "Signing in as someone else replaces this login.".to_string(),
                ],
                "Sign in",
                false,
                Action::DoLogin(key.to_string()),
            );
        } else {
            self.dispatch(Action::DoLogin(key.to_string()));
        }
    }

    fn remove(&mut self, key: &str) {
        let Some(acc) = self.all.get(key) else { return };
        if acc.is_native() {
            self.say(
                Tone::Info,
                format!(
                    "{key} is {}'s own login; cswap cannot remove it.",
                    acc.harness.name()
                ),
            );
            return;
        }
        if self.is_live(key) {
            self.say(
                Tone::Warn,
                format!("{key} has a session running. Close it first."),
            );
            return;
        }
        self.confirm(
            &format!("Remove {key}"),
            vec![
                format!("{} ({})", acc.title(), display_email(acc)),
                String::new(),
                "Its login is deleted; you would have to sign in again.".to_string(),
                format!(
                    "Your {} data is not touched: the account only links to it.",
                    crate::paths::tilde(&acc.harness.native_dir())
                ),
            ],
            "Remove",
            true,
            Action::DoRemove(key.to_string()),
        );
    }

    fn sync_one(&mut self, key: &str) -> Option<Report> {
        let acc = self.all.get_mut(key)?;
        let hs = self.hs.get(&acc.harness).cloned().unwrap_or_default();
        let h = acc.harness;
        match sync::sync_account(acc, &hs) {
            Ok(report) => {
                let _ = HarnessSettings::update(h, |s| s.sync.last_synced = Some(Utc::now()));
                let left = report.count(sync::State::Shadowed);
                let text = if left == 0 {
                    format!("{key}: {} links in sync", report.count(sync::State::Linked))
                } else {
                    format!("{key}: synced, {left} file(s) need a repair (R)")
                };
                self.say(if left == 0 { Tone::Good } else { Tone::Warn }, text);
                Some(report)
            }
            Err(e) => {
                self.fail(e);
                None
            }
        }
    }

    fn sync_all(&mut self) {
        let keys = self.sync_keys();
        if keys.is_empty() {
            self.say(
                Tone::Info,
                "No cswap accounts to sync yet. Press a to add one.",
            );
            return;
        }
        let (mut links, mut shadowed) = (0, 0);
        for key in &keys {
            if let Some(r) = self.sync_one(key) {
                links += r.count(sync::State::Linked);
                shadowed += r.count(sync::State::Shadowed);
            }
        }
        self.check_sync();
        self.reload();
        let text = format!(
            "Synced {} account{}: {links} links{}",
            keys.len(),
            if keys.len() == 1 { "" } else { "s" },
            if shadowed > 0 {
                format!(", {shadowed} file(s) need a repair")
            } else {
                String::new()
            }
        );
        self.say(if shadowed > 0 { Tone::Warn } else { Tone::Good }, text);
    }

    /// The agent's sign-in has finished and the dashboard is back.
    pub fn after_login(&mut self, key: &str, created: bool, result: Result<bool>) {
        self.reload();
        match result {
            Ok(true) => {
                let Some(acc) = self.all.get(key) else { return };
                let name = acc.title();
                let who = match acc.email() {
                    "" => String::new(),
                    e => format!(" as {e}"),
                };
                let twin = manage::duplicate_of(&self.all, acc).map(|d| d.title());
                match twin {
                    // One account per login. The agent's own default is the
                    // one place the same login may also sit.
                    Some(other) if created => {
                        let _ = manage::take_back(acc);
                        self.reload();
                        self.say(
                            Tone::Bad,
                            format!("{other} already holds that login, so '{name}' was not added."),
                        );
                        return;
                    }
                    Some(other) => self.say(
                        Tone::Bad,
                        format!("{name} is signed in{who}, the login {other} already holds. Remove one of the two."),
                    ),
                    None => self.say(Tone::Good, format!("{name} is signed in{who}.")),
                }
                self.page = Page::Accounts;
                self.focus = Focus::Main;
                if let Some(i) = self
                    .account_keys(Page::Accounts)
                    .iter()
                    .position(|k| k == key)
                {
                    self.sel[Page::Accounts.index()] = i;
                }
                self.spawn_refresh(key, false);
            }
            Ok(false) if created => {
                if let Some(acc) = self.all.get(key) {
                    let _ = manage::take_back(acc);
                }
                self.reload();
                self.say(Tone::Warn, "Sign-in was not completed. Nothing was added.");
            }
            Ok(false) => self.say(
                Tone::Warn,
                format!("Sign-in was not completed. {key} is unchanged."),
            ),
            Err(e) => {
                if created {
                    if let Some(acc) = self.all.get(key) {
                        let _ = manage::take_back(acc);
                    }
                    self.reload();
                }
                self.fail(e);
            }
        }
    }
}

/// A test's fabricated home goes away with the test, so its fetches have to
/// finish first. The real dashboard never waits: quitting must be instant.
#[cfg(test)]
impl Drop for App {
    fn drop(&mut self) {
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

/// An account's email, or a plain word when it is not known.
pub fn display_email(acc: &Account) -> String {
    match acc.email() {
        "" => "an unknown login".to_string(),
        e => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quitting_during_each_update_phase_exits_without_a_pending_launch() {
        let _sandbox = crate::testutil::Sandbox::new();
        let (tx, _) = std::sync::mpsc::channel();
        let mut app = App::new(tx).unwrap();

        for phase in [
            update::Progress::Downloading,
            update::Progress::Verifying,
            update::Progress::Installing,
            update::Progress::Refreshing,
        ] {
            app.quit = false;
            app.exit = Some(Exit::Launch {
                key: "stale launch".into(),
            });
            app.pending_swap = Some(Arc::new(update::Swap::default()));
            app.on_msg(Msg::UpdateProgress(phase));
            app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
            assert!(app.quit);
            assert!(app.exit.is_none());
        }
    }

    #[cfg(unix)]
    #[test]
    fn manual_refresh_uses_the_path_saved_before_an_external_replacement() {
        use std::os::unix::fs::PermissionsExt;

        let sandbox = crate::testutil::Sandbox::new();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut app = App::new(tx).unwrap();
        let exe = sandbox.root().join("cswap");
        let new_exe = sandbox.root().join("replacement");
        std::fs::write(&exe, "#!/bin/sh\nexit 99\n").unwrap();
        std::fs::write(
            &new_exe,
            r#"#!/bin/sh
[ "$*" = "extensions refresh --json" ] || exit 99
echo '{"extensions":[{"extension":"replacement","status":"current"}]}'
"#,
        )
        .unwrap();
        std::fs::set_permissions(&new_exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        app.executable_at_open = Some(exe.clone());
        std::fs::rename(new_exe, exe).unwrap();

        app.refresh_extensions();
        let msg = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        app.on_msg(msg);
        assert!(matches!(
            &app.extension_refresh,
            ExtensionRefresh::Done(Ok(report)) if report.lines() == ["replacement: already current"]
        ));
    }

    #[test]
    fn dates_parse_as_iso_or_days_ahead() {
        assert_eq!(parse_date("").unwrap(), None);
        assert_eq!(
            parse_date("2026-12-01").unwrap(),
            NaiveDate::from_ymd_opt(2026, 12, 1)
        );
        assert_eq!(
            parse_date("30d").unwrap(),
            Some(store::today() + ChronoDuration::days(30))
        );
        assert!(parse_date("next week").is_err());
    }
}
