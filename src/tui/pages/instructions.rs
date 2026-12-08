//! Instructions: one instruction file that every agent reads.
//!
//! The main file is `~/.cswap/instructions.md`. Each agent that shares it
//! reads it through a link at its own instruction file; accounts follow
//! their agent's file through sync. The page shows the file and who reads
//! it. It never edits the text, except cswap's own marked section, which a
//! switch on the page turns on and off.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;

use super::{paint_row, row_style, scroll_start};
use crate::harness::Harness;
use crate::instructions::{self as ins, Agent, State};
use crate::paths::tilde;
use crate::tui::app::{Action, App, Focus};
use crate::tui::markdown;
use crate::tui::theme::{Theme, CHECK, DOT, RING, WARN};
use crate::tui::widgets::{card, card_note, fit, truncate, width, Hits};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Main,
    /// cswap's own section in the main file: the switch.
    Section,
    Agent(Harness),
    /// An account, by key, under its agent.
    Account(String),
}

/// The rows of the list: the main file, then each agent with its accounts.
pub fn rows(app: &App) -> Vec<Row> {
    let s = &app.derived.instructions;
    let mut out = vec![Row::Main];
    if s.main.is_some() {
        out.push(Row::Section);
    }
    for a in &s.agents {
        out.push(Row::Agent(a.harness));
        if s.main.is_some() {
            out.extend(
                s.accounts
                    .iter()
                    .filter(|acc| acc.harness == a.harness)
                    .map(|acc| Row::Account(acc.key.clone())),
            );
        }
    }
    out
}

/// How many agents need a look: they share the main file but do not read
/// it, or the main file is gone.
pub fn attention(app: &App) -> usize {
    let s = &app.derived.instructions;
    if s.main.is_none() {
        return usize::from(s.in_use());
    }
    s.agents.iter().filter(|a| a.drifted()).count()
}

/// `s` has something to do: an agent could read the main file and does
/// not, and it is not one that is left alone for its newer copy.
pub fn can_sync(app: &App) -> bool {
    let s = &app.derived.instructions;
    s.sync_count() > 0 && (s.main.is_some() || s.source().is_some())
}

/// The glyph, colour and words for an agent or account file.
fn state_look(t: &Theme, state: State, share: bool) -> (&'static str, ratatui::style::Color) {
    match state {
        State::NoAgent | State::FollowsClaude => (DOT, t.faint()),
        State::NoFolder => (RING, t.dim()),
        State::Linked if share => (CHECK, t.ok()),
        _ if !share => (RING, t.dim()),
        _ => (WARN, t.warn()),
    }
}

/// What an agent's file is before there is a main file to compare with.
fn plain_file(path: &std::path::Path) -> String {
    match std::fs::symlink_metadata(path) {
        Ok(md) if md.file_type().is_symlink() => std::fs::read_link(path)
            .map(|t| format!("→ {}", tilde(&t)))
            .unwrap_or_else(|_| "a link".to_string()),
        Ok(md) => format!("own file, {}", ins::size(md.len())),
        Err(_) => "none".to_string(),
    }
}

pub fn draw(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let t = &app.theme;
    let s = &app.derived.instructions;
    let rows = rows(app);
    let list_w = (area.width * 2 / 5).clamp(32, 46);
    let [left, right] =
        Layout::horizontal([Constraint::Length(list_w), Constraint::Min(20)]).areas(area);

    let focused = app.focus == Focus::Main;
    let inner = card(f, left, "", t, focused.then(|| t.accent()));
    let w = inner.width as usize;
    let sel = app.row().min(rows.len() - 1);
    let list_h = inner.height as usize;
    let start = scroll_start(sel, rows.len(), list_h);
    let has_main = s.main.is_some();
    for (i, row) in rows.iter().enumerate().skip(start).take(list_h) {
        let rect = Rect::new(inner.x, inner.y + (i - start) as u16, inner.width, 1);
        let (mark, bg) = row_style(app, i == sel);
        if i == sel {
            paint_row(f, rect, bg);
        }
        let bold = if i == sel && focused {
            t.s_bold()
        } else {
            t.s_text()
        };
        let mut spans = vec![mark];
        let (label, glyph, color, state): (String, &str, _, String) = match row {
            Row::Main => match &s.main {
                Some(m) => ("Main file".to_string(), DOT, t.accent(), ins::size(m.size)),
                None if s.in_use() => ("Main file".to_string(), WARN, t.bad(), "gone".to_string()),
                None => (
                    "Main file".to_string(),
                    RING,
                    t.faint(),
                    "not set up".to_string(),
                ),
            },
            Row::Section => {
                let (glyph, color, state) = if app.derived.instructions_error.is_some() {
                    (WARN, t.bad(), "unreadable")
                } else {
                    match section(app) {
                        Ok(ins::Section::On { current: true }) => (DOT, t.ok(), "on"),
                        Ok(ins::Section::On { current: false }) => (WARN, t.warn(), "out of date"),
                        Ok(ins::Section::Off) => (RING, t.faint(), "off"),
                        Err(_) => (WARN, t.bad(), "broken markers"),
                    }
                };
                (
                    " cswap section".to_string(),
                    glyph,
                    color,
                    state.to_string(),
                )
            }
            Row::Agent(h) => {
                let Some(a) = s.agent(*h) else { continue };
                let state = match (has_main, a.path.as_deref()) {
                    (false, Some(p)) if !matches!(a.state, State::NoAgent | State::NoFolder) => {
                        plain_file(p)
                    }
                    _ => a.state.short().to_string(),
                };
                let (glyph, color) = if has_main {
                    state_look(t, a.state, a.share)
                } else {
                    (DOT, t.harness(*h))
                };
                (format!(" {}", h.name()), glyph, color, state)
            }
            Row::Account(key) => {
                let Some(acc) = s.accounts.iter().find(|a| &a.key == key) else {
                    continue;
                };
                let share = s.agent(acc.harness).is_some_and(|a| a.share);
                let (glyph, color) = state_look(t, acc.state, share);
                (
                    format!("   {}", acc.title),
                    glyph,
                    color,
                    acc.state.word().to_string(),
                )
            }
        };
        let state_w = (w / 2).min(width(&state) + 1).max(8);
        let label_w = w.saturating_sub(3 + state_w);
        spans.push(Span::styled(
            format!("{glyph} "),
            Style::default().fg(color),
        ));
        let label_style = if matches!(row, Row::Account(_)) && i != sel {
            t.s_dim()
        } else {
            bold
        };
        spans.push(Span::styled(fit(&label, label_w), label_style));
        spans.push(Span::styled(
            fit(&format!(" {state}"), state_w),
            Style::default().fg(color),
        ));
        f.render_widget(Paragraph::new(Line::from(spans)), rect);
        hits.add(rect, Action::Row(i));
    }

    match &rows[sel] {
        Row::Main => main_pane(f, right, app),
        Row::Section => section_pane(f, right, app),
        Row::Agent(h) => {
            if let Some(a) = s.agent(*h) {
                agent_pane(f, right, app, a);
            }
        }
        Row::Account(key) => account_pane(f, right, app, key),
    }
}

/// Fill `area` with `lines`, then as much of `text` as Markdown as fits.
fn with_preview(f: &mut Frame, area: Rect, app: &App, mut lines: Vec<Line<'static>>, text: &str) {
    let t = &app.theme;
    lines.extend(markdown::wrap(
        markdown::render(text, t),
        area.width as usize,
    ));
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}

fn main_pane(f: &mut Frame, area: Rect, app: &App) {
    let t = &app.theme;
    let s = &app.derived.instructions;
    let main = ins::main_file();
    let title = truncate(&tilde(&main), (area.width as usize).saturating_sub(24));
    let inner = card(f, area, &title, t, None);
    let Some(m) = &s.main else {
        let mut lines = Vec::new();
        if s.in_use() {
            lines.push(Line::from(Span::styled(
                "The main file is gone, so the agents that share it read nothing.",
                t.s(t.bad()),
            )));
            lines.push(Line::from(Span::styled(
                if s.backup {
                    "Enter restores it from instructions.backup.md."
                } else {
                    "There is no backup copy. Put a file back at this path."
                },
                t.s_text(),
            )));
        } else {
            let from = ins::default_source()
                .map(|p| tilde(&p))
                .unwrap_or_else(|| "an agent's file".to_string());
            for text in [
                "No main file yet. Each agent reads its own instructions.".to_string(),
                String::new(),
                format!("Enter or s sets it up: {from} is copied here, with a backup copy beside it, and Claude Code, Codex and Antigravity read it through a link at their own file. Grok reads Claude Code's file, so it follows."),
                String::new(),
                "An agent that is installed but has no folder yet gets one, so it reads the file from its first run.".to_string(),
                String::new(),
                "A file in the way moves to ~/.cswap/parked/instructions/. Nothing is deleted."
                    .to_string(),
            ] {
                lines.push(Line::from(Span::styled(text, t.s_text())));
            }
        }
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
        return;
    };
    let mut note = vec![Span::styled(ins::size(m.size), t.s_dim())];
    if let Some(at) = m.modified {
        note.push(Span::styled(
            format!(
                " · changed {}",
                crate::model::ago(at.into(), chrono::Utc::now())
            ),
            t.s_dim(),
        ));
    }
    card_note(f, area, Line::from(note), t);
    let (near, budget) = ins::codex_budget(m.size);
    let readers: Vec<&str> = s
        .agents
        .iter()
        .filter(|a| a.share && a.state == State::Linked)
        .map(|a| a.harness.name())
        .collect();
    let mut lines = vec![
        Line::from(Span::styled(
            if readers.is_empty() {
                "No agent reads it.".to_string()
            } else {
                format!("Read by {}.", readers.join(", "))
            },
            t.s_text(),
        )),
        Line::from(Span::styled(
            budget,
            if near { t.s(t.warn()) } else { t.s_faint() },
        )),
        Line::from(Span::styled(
            if s.backup {
                format!("Backup copy: {}", tilde(&ins::backup_file()))
            } else {
                "No backup copy yet.".to_string()
            },
            t.s_faint(),
        )),
    ];
    // Who could read it and does not, and the one key that links them.
    let out: Vec<&str> = s
        .gaps()
        .iter()
        .filter(|(a, _)| !s.left_alone(a))
        .map(|(a, _)| a.harness.name())
        .collect();
    if !out.is_empty() {
        let warn = s.agents.iter().any(|a| a.drifted());
        lines.push(Line::from(Span::styled(
            format!(
                "{} {} not read it. s links {}.",
                out.join(", "),
                if out.len() == 1 { "does" } else { "do" },
                if out.len() == 1 { "it" } else { "them all" },
            ),
            if warn { t.s(t.warn()) } else { t.s_text() },
        )));
    }
    lines.push(Line::from(Span::styled(
        "─".repeat(inner.width as usize),
        t.s_faint(),
    )));
    if app.derived.instructions_text.is_none() {
        lines.push(Line::from(Span::styled("Cannot read it.", t.s(t.bad()))));
    }
    let [body, foot] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner);
    with_preview(
        f,
        body,
        app,
        std::mem::take(&mut lines),
        app.derived.instructions_text.as_deref().unwrap_or(""),
    );
    f.render_widget(
        Paragraph::new(Span::styled(
            "⏎ read it all · edit it in your own editor",
            t.s_faint(),
        )),
        foot,
    );
}

/// Where cswap's own block stands in the main file.
fn section(app: &App) -> anyhow::Result<ins::Section> {
    if let Some(err) = &app.derived.instructions_error {
        anyhow::bail!("{err}");
    }
    ins::section_state(app.derived.instructions_text.as_deref().unwrap_or(""))
}

fn section_pane(f: &mut Frame, area: Rect, app: &App) {
    let t = &app.theme;
    let inner = card(f, area, "cswap section", t, None);
    let text = |s: &str| Line::from(Span::styled(s.to_string(), t.s_text()));
    let mut lines = vec![
        text("A short block that tells your agents what cswap is and how to use it."),
        text("It sits between <!-- cswap:begin … --> and <!-- cswap:end --> in the main file. It is the only text cswap writes there, and only while it is on."),
        Line::default(),
    ];
    let (state, hint) = if let Some(err) = &app.derived.instructions_error {
        (err.as_str(), "Fix or replace the file in your editor.")
    } else {
        match section(app) {
            Ok(ins::Section::Off) => ("Off.", "⏎ add it at the end of the main file"),
            Ok(ins::Section::On { current: true }) => ("On.", "⏎ take it out"),
            Ok(ins::Section::On { current: false }) => (
                "On, from another cswap version.",
                "⏎ bring it up to date, or take it out",
            ),
            Err(_) => (
                "Its markers are broken, so cswap cannot tell which text is its own.",
                "Fix them by hand in your editor.",
            ),
        }
    };
    lines.push(text(state));
    lines.push(Line::from(Span::styled(hint.to_string(), t.s_faint())));
    lines.push(Line::from(Span::styled(
        "─".repeat(inner.width as usize),
        t.s_faint(),
    )));
    with_preview(f, inner, app, lines, &ins::section_text());
}

fn agent_pane(f: &mut Frame, area: Rect, app: &App, a: &Agent) {
    let t = &app.theme;
    let s = &app.derived.instructions;
    let h = a.harness;
    let path = a.path.as_deref().map(tilde).unwrap_or_default();
    let title = if path.is_empty() {
        h.name().to_string()
    } else {
        format!("{} · {path}", h.name())
    };
    let inner = card(f, area, &truncate(&title, area.width as usize - 4), t, None);
    let text = |s: String| Line::from(Span::styled(s, t.s_text()));
    let faint = |s: String| Line::from(Span::styled(s, t.s_faint()));
    let mut lines = Vec::new();
    match a.state {
        State::FollowsClaude => {
            lines.push(text(format!(
                "{} has no instruction file of its own. It reads ~/.claude/CLAUDE.md",
                h.name()
            )));
            lines.push(text(
                "through its Claude support, so it follows Claude Code's choice here.".to_string(),
            ));
            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
            return;
        }
        State::NoAgent => {
            lines.push(text(format!(
                "{} is not installed here, and {} does not exist.",
                h.name(),
                tilde(&h.native_dir()),
            )));
            lines.push(faint(
                "cswap makes an agent's folder only once the agent is installed.".to_string(),
            ));
            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
            return;
        }
        State::NoFolder => {
            lines.push(text(format!(
                "{} is installed, but {} does not exist yet, so it would start without your instructions.",
                h.name(),
                tilde(&h.native_dir()),
            )));
            lines.push(faint(if s.main.is_some() {
                format!("⏎ make the folder and link {path} to the main file")
            } else {
                "Set up the main file first: Enter on the Main file row, or s.".to_string()
            }));
            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
            return;
        }
        _ => {}
    }
    let Some(file) = a.path.as_deref() else {
        return;
    };
    if s.main.is_none() {
        lines.push(text(format!("{path}: {}", plain_file(file))));
        lines.push(faint(
            "Set up the main file first: Enter on the Main file row.".to_string(),
        ));
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
        return;
    }
    let (glyph, color) = state_look(t, a.state, a.share);
    lines.push(Line::from(vec![
        Span::styled(format!("{glyph} "), Style::default().fg(color)),
        Span::styled(a.state.word().to_string(), Style::default().fg(color)),
        Span::styled(format!("   {}", plain_file(file)), t.s_faint()),
    ]));
    lines.push(text(if a.share {
        "Shares the main file.".to_string()
    } else {
        "Keeps a file of its own; changes to the main file do not reach it.".to_string()
    }));
    lines.push(faint(match (a.share, a.state) {
        (false, _) => "⏎ share the main file".to_string(),
        (true, State::Linked) => "⏎ stop sharing".to_string(),
        (true, State::Copy { .. }) => {
            "⏎ put the link back (R), or use its copy as the main file".to_string()
        }
        (true, _) => "⏎ put the link back (R)".to_string(),
    }));
    // Its own text, when it is not the main file's.
    let own = matches!(a.state, State::Copy { same: false, .. })
        .then(|| std::fs::read_to_string(file).ok())
        .flatten();
    match own {
        Some(own) => {
            lines.push(Line::from(Span::styled(
                format!(
                    "─ its own copy {}",
                    "─".repeat((inner.width as usize).saturating_sub(15))
                ),
                t.s_faint(),
            )));
            with_preview(f, inner, app, lines, &own);
        }
        None => f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner),
    }
}

fn account_pane(f: &mut Frame, area: Rect, app: &App, key: &str) {
    let t = &app.theme;
    let s = &app.derived.instructions;
    let Some(acc) = s.accounts.iter().find(|a| a.key == key) else {
        return;
    };
    let inner = card(
        f,
        area,
        &truncate(&format!("{} · {key}", acc.title), area.width as usize - 4),
        t,
        None,
    );
    let agent_reads = s
        .agent(acc.harness)
        .is_some_and(|a| a.share && a.state == State::Linked);
    let file = app
        .all
        .get(key)
        .zip(ins::file_name(acc.harness))
        .map(|(a, name)| a.config_dir().join(name));
    let mut lines = Vec::new();
    let share = s.agent(acc.harness).is_some_and(|a| a.share);
    let (glyph, color) = state_look(t, acc.state, share);
    lines.push(Line::from(vec![
        Span::styled(format!("{glyph} "), Style::default().fg(color)),
        Span::styled(acc.state.word().to_string(), Style::default().fg(color)),
    ]));
    if let Some(file) = &file {
        lines.push(Line::from(Span::styled(
            format!("{}   {}", tilde(file), plain_file(file)),
            t.s_faint(),
        )));
    }
    lines.push(Line::default());
    let explain = if acc.state == State::Linked {
        format!(
            "It reads the main file through {}'s own file, which sync links. Nothing to set here.",
            acc.harness.name()
        )
    } else if !agent_reads {
        format!(
            "It follows {}'s file, which does not read the main file. Share the main file with {} first.",
            acc.harness.name(),
            acc.harness.name()
        )
    } else if acc.state == State::Missing {
        "Its link is missing. ⏎ syncs the account.".to_string()
    } else {
        "A file of its own sits where sync's link belongs. ⏎ repairs it like Sync's R: the file moves to ~/.cswap/parked/, never deleted.".to_string()
    };
    lines.push(Line::from(Span::styled(explain, t.s_text())));
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}
