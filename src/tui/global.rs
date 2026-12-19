//! Editing local reminders never calls a vendor or spends a spare.
use super::app::{Action, App, ChoiceItem, Modal, Tone};
use super::widgets::{self, card, Chip, Hits};
use crate::global::{
    countdown,
    zone::{Zone, DEFAULTS},
    Book, Entry,
};
use crate::harness::Harness;
use anyhow::{Context, Result};
use chrono::{DateTime, Datelike, Duration, Months, NaiveDate, NaiveDateTime, Utc};
use ratatui::{
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    text::Span,
    widgets::Paragraph,
    Frame,
};

const AGENT: usize = 0;
const ZONE: usize = 6;
const NOTE: usize = 7;
const LABELS: [&str; 8] = [
    "Agent", "Day", "Month", "Year", "Hour", "Minute", "Zone", "Note",
];

#[derive(Clone, Debug)]
pub struct Form {
    id: Option<u64>,
    fields: [String; 8],
    zones: Vec<String>,
    focus: usize,
    typing: bool,
    // Until the first date edit, show the starting instant in each chosen zone.
    anchor: Option<DateTime<Utc>>,
    error: Option<String>,
}

impl Form {
    fn new(
        entry: Option<Entry>,
        last: String,
        settings: &[String],
        now: DateTime<Utc>,
    ) -> Result<Self> {
        let mut zones = Vec::new();
        for z in DEFAULTS
            .into_iter()
            .chain(settings.iter().map(String::as_str))
        {
            if !zones
                .iter()
                .any(|name: &String| name.eq_ignore_ascii_case(z))
            {
                zones.push(z.to_string());
            }
        }
        let mut form = Self {
            id: entry.as_ref().map(|e| e.id),
            fields: Default::default(),
            zones,
            focus: 0,
            typing: false,
            anchor: Some(entry.as_ref().map_or(now, |e| e.expected)),
            error: None,
        };
        form.fields[AGENT] = "codex".into();
        form.fields[ZONE] = last;
        if let Some(e) = entry {
            form.fields[AGENT] = e.agent;
            form.fields[ZONE] = e.zone;
            form.fields[NOTE] = e.note.unwrap_or_default();
        }
        form.sync_zone()?;
        Ok(form)
    }
    fn sync_zone(&mut self) -> Result<()> {
        let zone = Zone::parse(&self.fields[ZONE])?;
        if let Some(at) = self.anchor {
            self.set_date(zone.local(at));
        }
        Ok(())
    }
    fn set_date(&mut self, t: NaiveDateTime) {
        for (field, fmt) in self.fields[1..ZONE]
            .iter_mut()
            .zip(["%d", "%m", "%Y", "%H", "%M"])
        {
            *field = t.format(fmt).to_string();
        }
    }
    fn date(&self) -> String {
        let f = &self.fields;
        if f[1..ZONE].iter().any(String::is_empty) {
            return String::new();
        }
        format!(
            "{:0>2}/{:0>2}/{} {:0>2}:{:0>2}",
            f[1], f[2], f[3], f[4], f[5]
        )
    }
    fn expected(&self) -> Result<DateTime<Utc>> {
        Zone::parse(&self.fields[ZONE])?.resolve(&self.date())
    }
    fn save(&self) -> Result<Entry> {
        Book::save(
            self.id,
            Harness::from_id(&self.fields[AGENT]).context("choose an agent")?,
            &self.date(),
            &self.fields[ZONE],
            Some(self.fields[NOTE].clone()),
        )
    }
    fn select(&mut self, i: usize) {
        self.focus = i;
        self.typing = false;
        self.error = None;
    }
    pub fn editing_text(&self) -> bool {
        matches!(self.focus, ZONE | NOTE)
    }

    // Use the first of the month so a day typed before its month (31/02)
    // can still move to March. Clamp only against the destination month.
    fn step_month(&self, up: bool) -> Option<NaiveDate> {
        let day: u32 = self.fields[1].parse().ok()?;
        let first = NaiveDate::from_ymd_opt(
            self.fields[3].parse().ok()?,
            self.fields[2].parse().ok()?,
            1,
        )?;
        let months = Months::new(if self.focus == 2 { 1 } else { 12 });
        let target = if up {
            first.checked_add_months(months)?
        } else {
            first.checked_sub_months(months)?
        };
        if !(0..=9999).contains(&target.year()) {
            return None;
        }
        let last = target.checked_add_months(Months::new(1))?.pred_opt()?;
        target.with_day(day.clamp(1, last.day()))
    }

    pub fn step(&mut self, up: bool) {
        self.typing = false;
        self.error = None;
        let dir = if up { 1 } else { -1 };
        let next = |index: usize, n: usize| (index as i64 + dir).rem_euclid(n as i64) as usize;
        match self.focus {
            AGENT => {
                let index = Harness::from_id(&self.fields[AGENT]).unwrap().order();
                self.fields[AGENT] = Harness::ALL[next(index, Harness::ALL.len())].id().into();
            }
            ZONE => {
                let index = self
                    .zones
                    .iter()
                    .position(|z| z.eq_ignore_ascii_case(&self.fields[ZONE]))
                    .map_or(0, |i| next(i, self.zones.len()));
                self.fields[ZONE] = self.zones[index].clone();
                let _ = self.sync_zone();
            }
            NOTE => {}
            2 | 3 => {
                if let Some(date) = self.step_month(up) {
                    self.anchor = None;
                    self.fields[1] = format!("{:02}", date.day());
                    self.fields[2] = format!("{:02}", date.month());
                    self.fields[3] = format!("{:04}", date.year());
                } else {
                    self.error = Some("Enter a valid month and year first".into());
                }
            }
            i => {
                let Ok(t) = Zone::wall(&self.date()) else {
                    self.error = Some("Enter a valid date and time first".into());
                    return;
                };
                let changed = match i {
                    1 => t.checked_add_signed(Duration::days(dir)),
                    4 => t.checked_add_signed(Duration::hours(dir)),
                    _ => t.checked_add_signed(Duration::minutes(dir)),
                };
                if let Some(value) = changed {
                    self.anchor = None;
                    self.set_date(value);
                }
            }
        }
    }

    pub fn input(&mut self, key: KeyEvent) {
        let i = self.focus;
        self.error = None;
        match key.code {
            KeyCode::Left | KeyCode::BackTab => self.select((i + 7) % 8),
            KeyCode::Right | KeyCode::Tab => self.select((i + 1) % 8),
            KeyCode::Up => self.step(true),
            KeyCode::Down => self.step(false),
            KeyCode::Char(c) if i == AGENT => {
                if let Some(h) = Harness::ALL.iter().find(|h| h.id().starts_with(c)) {
                    self.fields[i] = h.id().into();
                }
            }
            KeyCode::Char(c) if i < ZONE && c.is_ascii_digit() => {
                self.anchor = None;
                let len = if i == 3 { 4 } else { 2 };
                if !self.typing || self.fields[i].len() >= len {
                    self.fields[i].clear();
                }
                self.fields[i].push(c);
                self.typing = true;
            }
            KeyCode::Backspace | KeyCode::Delete | KeyCode::Char(_) if i >= ZONE => {
                let field = &mut self.fields[i];
                match key.code {
                    KeyCode::Backspace | KeyCode::Delete => {
                        field.pop();
                    }
                    KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        field.clear()
                    }
                    KeyCode::Char(c) if !c.is_control() => {
                        if i == ZONE && !self.typing {
                            field.clear();
                        }
                        field.push(c);
                    }
                    _ => {}
                }
                self.typing = true;
                if i == ZONE {
                    let _ = self.sync_zone();
                }
            }
            KeyCode::Backspace if i != AGENT => {
                self.anchor = None;
                self.fields[i].pop();
                self.typing = true;
            }
            _ => {}
        }
    }
}

pub fn reload(app: &mut App) {
    app.globals = Book::load()
        .and_then(|b| b.statuses(&app.all, &app.settings, Utc::now()))
        .map_err(|e| format!("{e:#}"));
    if let Err(why) = &app.globals {
        app.say(Tone::Bad, why.clone());
    }
}

pub fn manage(app: &mut App) {
    reload(app);
    let Ok(rows) = &app.globals else { return };
    let items = rows
        .iter()
        .map(|r| ChoiceItem {
            heading: None,
            label: r.line(Utc::now()),
            detail: String::new(),
            enabled: true,
            key: None,
            action: Action::GlobalEdit(Some(r.entry.id)),
        })
        .collect();
    if rows.is_empty() {
        app.say(Tone::Info, "No global resets yet. Press g to add one.");
        return;
    }
    app.modal = Some(Modal::Choice {
        title: "Global resets".into(),
        hint: "Enter to edit or remove".into(),
        items,
        sel: 0,
    });
}

pub fn open(app: &mut App, id: Option<u64>) {
    let read = || -> Result<Form> {
        let book = Book::load()?;
        let entry = id
            .map(|id| {
                book.entries
                    .into_iter()
                    .find(|e| e.id == id)
                    .context("announcement no longer exists")
            })
            .transpose()?;
        Form::new(entry, book.last_zone, &app.settings.reset_zones, Utc::now())
    };
    match read() {
        Ok(form) => app.modal = Some(Modal::Global(Box::new(form))),
        Err(e) => app.fail(e),
    }
}

pub fn select(app: &mut App, i: usize) {
    if let Some(Modal::Global(form)) = &mut app.modal {
        form.select(i);
    }
}

pub fn save(app: &mut App) {
    let Some(Modal::Global(form)) = &mut app.modal else {
        return;
    };
    match form.save() {
        Ok(e) => {
            app.modal = None;
            reload(app);
            if app.globals.is_ok() {
                app.say(
                    Tone::Good,
                    format!(
                        "Global reset #{} expected ~{}",
                        e.id,
                        Zone::System.show(e.expected)
                    ),
                );
            }
        }
        Err(e) => form.error = Some(e.to_string()),
    }
}

pub fn confirm(app: &mut App) {
    if let Some(Modal::Global(form)) = &app.modal {
        if let Some(id) = form.id {
            let on_cancel = app.modal.take().map(Box::new);
            app.modal = Some(Modal::Confirm {
                on_cancel,
                title: format!("Remove global reset #{id}?"),
                body: vec!["Only this local reminder will be removed.".into()],
                yes: "remove".into(),
                danger: true,
                action: Box::new(Action::GlobalRemove(id)),
            });
        }
    }
}

pub fn draw(f: &mut Frame, screen: Rect, app: &App, hits: &mut Hits, form: &Form) {
    let t = &app.theme;
    let rect = super::ui::dialog(f, screen, 78, 17);
    let title = form.id.map_or("Add global reset".into(), |id| {
        format!("Edit global reset #{id}")
    });
    let inner = card(f, rect, &title, t, Some(t.accent()));
    if inner.height < 12 || inner.width < 20 {
        f.render_widget(Paragraph::new("Enlarge the terminal to edit"), inner);
        return;
    }
    let now = Utc::now();
    let row = |y| Rect::new(inner.x + 1, inner.y + y, inner.width - 2, 1);
    for (i, label) in LABELS.iter().enumerate() {
        let r = row(i as u16);
        let mut value = crate::text::replace_controls(&form.fields[i]).into_owned();
        if i == ZONE {
            if let Ok(zone) = Zone::parse(&value) {
                let label = zone.label(form.expected().unwrap_or(now));
                if label != value {
                    value += &format!(" · {label}");
                }
            }
        }
        let value = crate::text::truncate_start(&value, r.width.saturating_sub(11) as usize);
        let style = if i == form.focus {
            t.s(t.on_accent()).bg(t.accent())
        } else {
            t.s_text().bg(t.raised())
        };
        let line = widgets::fit(&format!(" {label:<8} {value}"), r.width as usize);
        f.render_widget(Paragraph::new(Span::styled(line, style)), r);
        hits.add(r, Action::GlobalField(i));
    }
    let preview = form.expected().map(|at| {
        format!(
            "System ~{} · {} UTC · {}",
            Zone::System.show(at),
            at.format("%d/%m %H:%M"),
            countdown(at, now)
        )
    });
    let (line, style) = match (&form.error, preview) {
        (Some(e), _) => (e.clone(), t.s(t.bad())),
        (_, Err(e)) => (e.to_string(), t.s(t.bad())),
        (_, Ok(s)) => (s, t.s_accent()),
    };
    let y = if inner.height >= 14 { 9 } else { 8 };
    f.render_widget(
        Paragraph::new(Span::styled(line, style)).wrap(ratatui::widgets::Wrap { trim: true }),
        Rect {
            height: 2,
            ..row(y)
        },
    );
    if inner.height >= 14 {
        let hint = if form.focus == ZONE {
            "↑↓ zones or type e.g. Europe/Berlin or +05:30"
        } else {
            "Tab ←→ field   ↑↓ wheel change   type digits or text"
        };
        f.render_widget(Paragraph::new(Span::styled(hint, t.s_dim())), row(11));
    }
    let mut chips = vec![
        Chip {
            key: "⏎",
            label: "save",
            action: Action::GlobalSave,
        },
        Chip {
            key: "esc",
            label: "cancel",
            action: Action::ModalCancel,
        },
    ];
    if form.id.is_some() {
        chips.push(Chip {
            key: if form.editing_text() { "×" } else { "Del" },
            label: "remove",
            action: Action::GlobalConfirm,
        });
    }
    widgets::chips(f, row(inner.height - 1), &chips, hits, t);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_partially_typed_day_clamps_against_the_destination_month() {
        let at = Zone::parse("UTC")
            .unwrap()
            .resolve("15/02/2027 08:30")
            .unwrap();
        let mut f = Form::new(None, "UTC".into(), &[], at).unwrap();
        let type_day = |form: &mut Form, day: &str| {
            form.select(1);
            for c in day.chars() {
                form.input(KeyEvent::from(KeyCode::Char(c)));
            }
        };
        type_day(&mut f, "31");
        assert!(f.expected().is_err());
        f.select(2);
        f.step(true);
        assert_eq!(f.date(), "31/03/2027 08:30");
        f.step(false);
        assert_eq!(f.date(), "28/02/2027 08:30");
        type_day(&mut f, "29");
        f.select(3);
        f.step(true);
        assert_eq!(f.date(), "29/02/2028 08:30");
        f.step(false);
        assert_eq!(f.date(), "28/02/2027 08:30");
    }

    #[test]
    fn stepping_fields_carries_and_typing_a_zone_converts_the_initial_clock() {
        let at = Zone::parse("UTC")
            .unwrap()
            .resolve("31/12/2026 23:59")
            .unwrap();
        let mut f = Form::new(None, "UTC".into(), &[], at).unwrap();
        f.select(5);
        f.step(true);
        assert_eq!(f.date(), "01/01/2027 00:00");
        f.select(1);
        f.step(false);
        assert_eq!(f.date(), "31/12/2026 00:00");
        f.select(2);
        f.step(true);
        assert_eq!(f.date(), "31/01/2027 00:00");
        f.step(true);
        assert_eq!(f.date(), "28/02/2027 00:00");
        let mut f = Form::new(None, "UTC".into(), &[], at).unwrap();
        f.select(ZONE);
        for c in "Asia/Kolkata".chars() {
            f.input(KeyEvent::from(KeyCode::Char(c)));
        }
        assert_eq!(f.date(), "01/01/2027 05:29");
        assert_eq!(f.expected().unwrap(), at);
        f.select(5);
        for c in "31".chars() {
            f.input(KeyEvent::from(KeyCode::Char(c)));
        }
        assert_eq!(f.expected().unwrap(), at + Duration::minutes(2));
    }
}
