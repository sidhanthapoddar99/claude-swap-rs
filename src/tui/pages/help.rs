//! Help: how to start an agent on an account, what cswap's words mean, and
//! every key of the dashboard. It is one column of text that scrolls.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::tui::app::App;
use crate::tui::widgets::{card, kv_wrapped};
use crate::wrap;

/// The width of the left column: a command or a key.
const LEFT_W: usize = 27;

/// One block of the page: a title, and rows of a thing and what it does.
struct Section {
    title: &'static str,
    rows: Vec<(String, String)>,
}

fn section(title: &'static str, rows: &[(&str, &str)]) -> Section {
    Section {
        title,
        rows: rows
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
    }
}

/// Every key of the dashboard, by where it works.
fn keys() -> Vec<Section> {
    vec![
        section(
            "Keys · moving",
            &[
                ("1 – 9, i, 0", "jump to a page"),
                ("?", "this page; again goes back to where you were"),
                ("Tab / Shift-Tab", "next / previous page"),
                ("↑ ↓  j k", "move in the menu or the list"),
                ("PgUp / PgDn", "move eight rows at a time"),
                (
                    "→ Enter",
                    "from the menu into the page; open the selected row",
                ),
                ("←", "back to the menu"),
                (
                    "Esc",
                    "one step back: close a dialog, leave the page, then quit",
                ),
                ("mouse", "click anything; the wheel scrolls"),
            ],
        ),
        section(
            "Keys · everywhere",
            &[
                ("r", "refresh usage for every signed-in account"),
                ("a", "add an account"),
            ],
        ),
        section(
            "Keys · on an account",
            &[
                ("Enter", "all actions for the account, in groups"),
                ("o", "open the agent on it (closes the dashboard)"),
                ("d", "make it the default of its agent"),
                ("l", "sign in, or sign in again"),
                ("e  E", "rename · set aliases"),
                ("p  b", "plan name · renewal date"),
                ("n", "note a reset the vendor does not report"),
                ("u", "refresh just this account"),
                ("v", "enable or disable it, and pick the pages that show it"),
                ("x", "remove"),
            ],
        ),
        section(
            "Keys · Root page",
            &[
                ("c", "make an account from the selected login"),
                ("o  d  u", "open · make it the default · refresh"),
            ],
        ),
        section(
            "Keys · Resets page",
            &[
                ("g", "add a global reset here or in the account menu. The tree shows each account’s original vendor deadline"),
                ("Accounts", "↑ ↓ choose an account, Space ticks it, a selects all. Click a name to toggle it"),
                ("~", "earlier estimates shorten timers and pace until they pass. Suggestions and automatic account choice use vendor times. The chart keeps overdue marks"),
                ("e", "choose a reminder to edit, or click its row. Delete edits Note and Zone. In other fields Del then y removes the reminder"),
                ("Tab  ← →", "move between fields. Type digits, use ↑ ↓ or turn the wheel. Enter saves"),
                ("zone", "System, UTC, PST (Los Angeles), IST (Kolkata), an IANA name or +05:30. Choose favourites in Settings. Use an offset for a repeated hour"),
                ("arrival", "nearest unscheduled reset on a covered account within 24 hours either way, excluding a spent spare. Each drop counts once per account. A shared root login counts once. Logins needing renewal show as not seen. Entries leave when all eligible accounts receive the reset or 24 hours after the promise. Removing a reminder deletes its history"),
            ],
        ),
        section(
            "Keys · Analytics page",
            &[
                (
                    "↑ ↓",
                    "pick Overview (every account) or one account; the five usage tabs show the pick",
                ),
                (
                    "Tab / Shift-Tab",
                    "next / previous tab: Summary, % usage, Tokens, Spaces, Activity, Global resets",
                ),
                ("t T  [ ]", "next / previous tab, as in Settings"),
                ("H", "Global resets · all announcements, newest first with waiting resets on top. ↑ ↓ or wheel to move, Enter or click for accounts and reading times. g adds a reset"),
                ("~ and ◆", "An estimated arrival lies between readings. ◆ left of the promised time means early, right means late. The summary uses the final arrival of each completed reset"),
                (
                    "r",
                    "the time filter for usage tabs: 24hr (one day, midnight to midnight), 7d, 30d, 3mo, all, or cycle, the one going on now: since the latest reset",
                ),
                (
                    "← →",
                    "earlier / later: a day at a time, a week on 30 days, two on 3 months, or the cycle before or after",
                ),
                ("Home / End", "to the oldest data, and back to now"),
                (
                    "c",
                    "move through the cycle table; Enter shows only that cycle, on all usage tabs. With Overview picked it has every account's cycles",
                ),
                (
                    "Esc",
                    "leave the cycle table, then drop the crosshair, then leave the cycle, then back to the menu",
                ),
                ("h", "back to the menu at once"),
                (
                    ",  .",
                    "% usage: move the crosshair · Tokens: pick a bar; Shift with ← → does the same",
                ),
                (
                    "w",
                    "count by the day or by the week: the averages, and the bars on Tokens",
                ),
                (
                    "g",
                    "Tokens: split by model, account, agent, space or kind of token (model, space or kind for one account)",
                ),
                (
                    "PgUp / PgDn",
                    "scroll the cycle table · Spaces: eight folders at a time · % usage of Overview: the accounts",
                ),
                (
                    "mouse",
                    "% usage: point at the chart to read it, click to pin, wheel or drag on a chart: earlier / later (Activity: the wheel) · wheel on a list: scroll it · double-click a cycle: show only that one",
                ),
                ("Enter  o d l …", "the account keys, on the account picked"),
                ("R", "read the agents' logs and the samples again"),
            ],
        ),
        section(
            "Cycles · Analytics page",
            &[
                (
                    "a cycle",
                    "from one reset to the next, of any kind. A week given back on Monday is two cycles, though it still resets on Friday",
                ),
                ("USED  PEAK", "how full it was at its end, and at its fullest"),
                (
                    "GAINED",
                    "every rise in the cycle added up; with readings missing it is the least it was",
                ),
                (
                    "ENDED",
                    "W weekly · M monthly · S scheduled at another deadline · G global for covered accounts · B banked spare spent · P partial drop · R reset when unclear. Older readings use estimates",
                ),
                (
                    "AT RESET  ~",
                    "where the use lands at the reset if it goes on as it has in this cycle, so since the latest reset of any kind",
                ),
                (
                    "CACHE",
                    "how much of what this computer sent came from the cache: cache read ÷ (new input + cache read + cache write). A dash when nothing was sent",
                ),
                (
                    "$ PER 1%",
                    "this computer's value for each point gained",
                ),
            ],
        ),
        section(
            "Tokens · Analytics page",
            &[(
                "KIND",
                "an agent sends the whole conversation again with each request. What the vendor still has is a cache read, billed at about a tenth of new input, so most tokens are cache reads and they cost little each. Cache write is what it stores for the next request, new input is what was sent without the cache, and output is what the model wrote, its reasoning included",
            )],
        ),
        section(
            "Keys · Sync page",
            &[
                ("s", "sync every account"),
                ("Enter", "sync the selected account"),
                ("R", "move shadowing files aside and relink"),
            ],
        ),
        section(
            "Keys · Instructions page",
            &[
                (
                    "Enter",
                    "read the main file · an agent's choices: share, stop, repair",
                ),
                (
                    "s",
                    "link every agent in one go, making the main file and folders that are missing",
                ),
                (
                    "R",
                    "put back the link of an agent whose file is a copy now",
                ),
            ],
        ),
        section(
            "Keys · Settings page",
            &[
                ("t  T", "next / previous tab; [ and ] do the same"),
                (
                    "← → Enter",
                    "change the selected value, or do what the row says",
                ),
                (
                    "Space, Enter",
                    "in a list of boxes: tick one, save them all",
                ),
            ],
        ),
    ]
}

fn sections() -> Vec<Section> {
    let mut start = vec![
        (
            "claude".to_string(),
            "start on the agent's default. Needs the shell to wrap claude: Settings, Shell tab"
                .to_string(),
        ),
        (
            "cswap claude".to_string(),
            "the same, in any shell, wrapped or not. Every flag below works after either"
                .to_string(),
        ),
    ];
    start.extend(
        wrap::FLAGS
            .iter()
            .map(|(flag, what)| (format!("claude {flag}"), what.to_string())),
    );
    start.extend(
        [
            ("claude --cswap=work", "by name or alias"),
            ("claude --cswap=2", "by its number within the agent"),
            ("claude --cswap=root", "the agent's own login"),
            ("claude --cswap=auto", "the best account right now"),
            ("cswap start", "pick the agent, then the account"),
            (
                "export CSWAP_CLAUDE=work",
                "pin every launch from this terminal to one account",
            ),
        ]
        .map(|(a, b)| (a.to_string(), b.to_string())),
    );
    start.push((
        String::new(),
        "The same goes for codex, agy and grok. Everything else on the line goes to the agent untouched."
            .to_string(),
    ));

    let mut out = vec![
        Section {
            title: "Starting an agent",
            rows: start,
        },
        section(
            "Which account a launch uses",
            &[
                ("1. the flag", "--cswap or --cswap=… on the command line"),
                (
                    "2. the pin",
                    "CSWAP_CLAUDE, CSWAP_CODEX, CSWAP_AGY or CSWAP_GROK in the environment",
                ),
                (
                    "3. the default",
                    "the agent's default, or the best account when auto-pick is on",
                ),
            ],
        ),
        section(
            "Words",
            &[
                (
                    "account",
                    "a login cswap holds for you, under a name you choose. It also answers to its aliases, its number and its email",
                ),
                (
                    "root",
                    "an agent's own login, the one it had before cswap. Each agent has one, on the Root page",
                ),
                (
                    "default",
                    "where a launch that names no account starts: the root login or one account. The Accounts page puts a ★ before its name, the Overview has one in its DEFAULT column. Set it with d",
                ),
                (
                    "auto-pick",
                    "no default: cswap takes the best account at every launch. Settings, Harness tab",
                ),
                (
                    "integrated",
                    "a shell wraps an agent when typing its name there goes through cswap. Settings, Shell tab",
                ),
                (
                    "spare reset",
                    "a reset of the weekly limit you hold and have not spent yet",
                ),
            ],
        ),
    ];
    out.extend(keys());
    out
}

/// The page as lines, wrapped to `w` cells.
fn lines(app: &App, w: usize) -> Vec<Line<'static>> {
    let t = &app.theme;
    let room = w.saturating_sub(LEFT_W + 1).max(10);
    let mut out: Vec<Line> = Vec::new();
    for s in sections() {
        if !out.is_empty() {
            out.push(Line::default());
        }
        out.push(Line::from(Span::styled(
            s.title.to_uppercase(),
            Style::default().fg(t.faint()).add_modifier(Modifier::BOLD),
        )));
        for (left, right) in s.rows {
            let mut rows = kv_wrapped(t, &left, LEFT_W, vec![Span::styled(right, t.s_dim())], room);
            // The command or the key stands out; what it does is said dimly.
            if let Some(first) = rows.first_mut().and_then(|l| l.spans.first_mut()) {
                first.style = t.s(t.accent());
            }
            out.extend(rows);
        }
    }
    out
}

/// How many lines the page has when its card is `w` cells wide inside.
pub fn len(app: &App, w: usize) -> usize {
    lines(app, w).len()
}

pub fn draw(f: &mut Frame, area: Rect, app: &App) {
    let t = &app.theme;
    let inner = card(f, area, "", t, None);
    if inner.height == 0 || inner.width < 12 {
        return;
    }
    let all = lines(app, inner.width as usize);
    let view = inner.height as usize;
    let start = app.row().min(all.len().saturating_sub(view));
    let shown: Vec<Line> = all.iter().skip(start).take(view).cloned().collect();
    f.render_widget(Paragraph::new(shown), inner);
    if all.len() > view {
        super::range_note(
            f,
            area,
            app,
            start + 1,
            start + view.min(all.len()),
            all.len(),
        );
    }
}
