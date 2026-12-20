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
either way marks its arrival. Spending a spare does not count. Each account
keeps its own arrival and the name it had then. A ~ means an estimate.
Each drop counts once per account. Shared root logins count only once.
Resets clears the entry after delivery to all eligible accounts or after
24 hours. A login needing renewal is marked not seen and cannot hold up
delivery. Press H in Analytics for history. Use list --json for arrivals,
waiting, missed and unseen accounts.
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
    /// List all promises and per-account arrivals, including missed resets
    List {
        #[arg(long)]
        json: bool,
    },
    /// Remove a local announcement and its Analytics history by ID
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

fn history(now: DateTime<Utc>) -> Result<(Registry, Vec<Status>)> {
    let mut registry = Registry::load()?;
    let (signed_in, _) = crate::view::facts(&mut registry);
    let rows = Book::load()?.statuses(&registry, &signed_in, &Settings::load()?, now)?;
    Ok((registry, rows))
}

impl Command {
    pub fn run(self) -> Result<()> {
        let Self::Global { action } = self;
        match action {
            Action::Add(fields) => fields.save(None)?,
            Action::Edit { id, fields } => fields.save(Some(id))?,
            Action::Remove { id } => {
                Book::remove(id)?;
                println!("Removed global reset #{id} and its Analytics history.");
            }
            Action::List { json } => {
                let now = Utc::now();
                let (registry, rows) = history(now)?;
                if json {
                    let list: Vec<_> = rows
                        .iter()
                        .map(|r| {
                            let mut value = serde_json::json!(r);
                            // Keep explicit selections even while a profile is signed out.
                            value["accounts"] =
                                serde_json::json!(r.entry.accounts.as_ref().map(|_| registry
                                    .accounts
                                    .iter()
                                    .filter(|a| r.entry.covers(a))
                                    .map(Account::key)
                                    .collect::<Vec<_>>()));
                            value["account_names"] = serde_json::json!(r
                                .accounts(&registry)
                                .map(Account::title)
                                .collect::<Vec<_>>());
                            value["state"] = r.state(now).into();
                            let latest = r.latest();
                            value["arrived"] = serde_json::json!(latest.map(|a| a.at));
                            value["delta_seconds"] = latest
                                .map(|a| (a.at - r.entry.expected).num_seconds())
                                .into();
                            value["arrivals"] = serde_json::json!(r
                                .entry
                                .arrivals
                                .iter()
                                .map(|a| {
                                    let mut item = serde_json::json!(a);
                                    item["delta_seconds"] =
                                        (a.at - r.entry.expected).num_seconds().into();
                                    item
                                })
                                .collect::<Vec<_>>());
                            value
                        })
                        .collect();
                    println!("{}", serde_json::to_string_pretty(&list)?);
                } else if rows.is_empty() {
                    println!("No global resets registered.");
                } else {
                    for row in rows {
                        let names = row
                            .accounts(&registry)
                            .map(Account::title)
                            .collect::<Vec<_>>()
                            .join(", ");
                        let scope = match (&row.entry.accounts, names.is_empty()) {
                            (None, true) => "all accounts".to_string(),
                            (None, false) => format!("all accounts ({names})"),
                            (Some(_), true) => "no visible accounts".to_string(),
                            _ => names,
                        };
                        println!(
                            "{} · {}",
                            row.line(now),
                            crate::text::replace_controls(&scope)
                        );
                        for line in row.account_lines(now) {
                            println!("  {line}");
                        }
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
        // Backfill a past promise immediately, before its readings can be pruned.
        let now = Utc::now();
        if e.expected - now <= Duration::hours(24) {
            history(now).context("Saved the reminder but could not update its history")?;
        }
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
