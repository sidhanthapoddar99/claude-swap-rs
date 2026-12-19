use super::*;
use clap::{Args, Subcommand};

pub const HELP: &str = "Examples:
  cswap resets global add codex \"21/12/2026 18:30\" PST --note \"vendor estimate\"
  cswap resets global list --json
  cswap resets global edit 1 codex \"22/12/2026 08:30\" IST
  cswap resets global edit 1 codex \"22/12/2026 08:30\" IST --account work
  cswap resets global remove 1

Use DD/MM/YYYY HH:MM and a zone. System, UTC, PST/PT/PDT (Los Angeles),
IST (Kolkata), IANA names and offsets from -12:00 to +14:00 work.
Use an offset for a repeated hour. Past estimates work too.
The nearest unscheduled reset on a covered account within 24 hours
either way marks arrival. Spending a spare does not count. Arrived and
overdue entries leave the page after three days. The full list keeps both.
On Resets use g to add and e to edit or remove. Set zones in Settings.
The % usage chart marks expected and overdue global resets with ~.
Repeat --account NAME on add or edit. Add defaults to all accounts.
Edit keeps the selection unless you give --account or --all.
An earlier estimate shortens displayed pace and timers until it passes.
Suggestions and automatic account choice always use vendor times.";

#[derive(Subcommand)]
pub enum Command {
    /// Note an expected reset for one agent or selected accounts
    #[command(after_help=HELP)]
    Global {
        #[command(subcommand)]
        action: Action,
    },
}

#[derive(Subcommand)]
pub enum Action {
    /// Register an approximate reset, including one in the past
    #[command(after_help=HELP,override_usage="cswap resets global add <AGENT> <DATE> <ZONE> [OPTIONS]")]
    Add(Fields),
    /// Change an announcement, keeping its note unless --note is given
    #[command(after_help=HELP,override_usage="cswap resets global edit <ID> <AGENT> <DATE> <ZONE> [OPTIONS]")]
    Edit {
        id: u64,
        #[command(flatten)]
        fields: Fields,
    },
    /// List all announcements, including older arrivals and overdue ones
    List {
        #[arg(long)]
        json: bool,
    },
    /// Remove a local announcement by ID
    Remove { id: u64 },
}

#[derive(Args)]
pub struct Fields {
    /// claude, codex, agy or grok
    agent: String,
    /// "DD/MM/YYYY HH:MM"
    date: String,
    /// Required, e.g. PST, Europe/Berlin or -08:00
    #[arg(allow_hyphen_values = true)]
    zone: Option<String>,
    /// Limit the reset to this account. Repeat for more accounts
    #[arg(long, conflicts_with = "all")]
    account: Vec<String>,
    /// Include all accounts, including future ones
    #[arg(long, alias = "all-accounts")]
    all: bool,
    /// Short reminder. An empty string clears it
    #[arg(long)]
    note: Option<String>,
}

impl Command {
    pub fn run(self) -> Result<()> {
        let Self::Global { action } = self;
        match action {
            Action::Add(fields) => fields.save(None)?,
            Action::Edit { id, fields } => fields.save(Some(id))?,
            Action::Remove { id } => {
                Book::remove(id)?;
                println!("Removed global reset #{id}.");
            }
            Action::List { json } => {
                let now = Utc::now();
                let registry = Registry::load()?;
                let rows = Book::load()?.statuses(&registry, &Settings::load()?, now)?;
                let covered = |e: &Entry| {
                    registry
                        .accounts
                        .iter()
                        .filter(|a| e.covers(a) && (!a.is_native() || e.accounts.is_some()))
                        .collect::<Vec<_>>()
                };
                if json {
                    let list: Vec<_> = rows
                        .iter()
                        .map(|r| {
                            let mut value = serde_json::json!(r);
                            let accounts = covered(&r.entry);
                            value["accounts"] = serde_json::json!(r
                                .entry
                                .accounts
                                .as_ref()
                                .map(|_| accounts.iter().map(|a| a.key()).collect::<Vec<_>>()));
                            value["account_names"] = serde_json::json!(accounts
                                .iter()
                                .map(|a| a.title())
                                .collect::<Vec<_>>());
                            value["state"] = r.state(now).into();
                            value["delta_seconds"] = r
                                .arrived
                                .map(|t| (t - r.entry.expected).num_seconds())
                                .into();
                            value
                        })
                        .collect();
                    println!("{}", serde_json::to_string_pretty(&list)?);
                } else if rows.is_empty() {
                    println!("No global resets registered.");
                } else {
                    for row in rows {
                        let names = covered(&row.entry)
                            .iter()
                            .map(|a| a.title())
                            .collect::<Vec<_>>()
                            .join(", ");
                        let scope = match (&row.entry.accounts, names.is_empty()) {
                            (None, true) => "all accounts".to_string(),
                            (None, false) => format!("all accounts ({names})"),
                            (Some(_), true) => "no remaining accounts".to_string(),
                            _ => names,
                        };
                        println!(
                            "{} · {}",
                            row.line(now),
                            crate::text::replace_controls(&scope)
                        );
                    }
                }
            }
        }
        Ok(())
    }
}

impl Fields {
    fn save(self, id: Option<u64>) -> Result<()> {
        let zone = self.zone.context(
            "zone required, e.g. cswap resets global add codex \"21/12/2026 18:30\" PST",
        )?;
        let agent = Harness::from_id(&self.agent).context("choose claude, codex, agy or grok")?;
        let audience = if self.all {
            Audience::All
        } else if self.account.is_empty() {
            Audience::Keep
        } else {
            let registry = Registry::load()?;
            let mut targets = Vec::new();
            for name in self.account {
                let account = registry.find(agent, &name)?;
                let target = Target::of(account);
                if !targets.contains(&target) {
                    targets.push(target);
                }
            }
            Audience::Only(targets)
        };
        let e = Book::save(id, agent, &self.date, &zone, self.note, audience)?;
        let entered = Zone::parse(&zone)?;
        let name = if entered.label(e.expected) == zone {
            String::new()
        } else {
            format!(" ({zone})")
        };
        println!(
            "#{} {} global reset expected ~{}{name} · System {} · {} UTC · {}",
            e.id,
            e.agent,
            entered.show(e.expected),
            Zone::System.show(e.expected),
            e.expected.format(zone::FORMAT),
            countdown(e.expected, Utc::now())
        );
        Ok(())
    }
}
