use crate::harness::launch::{self, Choice, NativeDefaults, NativeValue, Safety};
use crate::harness::Harness;
use crate::store::HarnessSettings;
use crate::tui::app::{Action, App, ChoiceItem, Modal, Tone};

use super::{toggle, Id, Kind, Row};

#[derive(Debug, Clone, Copy)]
pub struct PermissionMark {
    pub safety: Option<Safety>,
    pub ai: bool,
}

const MODE_HELP: &str = "Enter shows the permission choices. A mode you give on the command line comes first. Project settings can change the agent's default.";
const SANDBOX_HELP: &str = "Enter shows the sandbox choices. A sandbox you give on the command line comes first. Project settings can change the agent's default.";

fn default_label(value: &NativeValue) -> String {
    format!("{} · {}", launch::DEFAULT_LABEL, value.label)
}

fn chosen_label(choices: &[Choice], id: Option<&str>, native: &NativeValue) -> String {
    match id {
        Some(id) => choices
            .iter()
            .find(|c| c.id == id)
            .map_or("unknown", |c| c.label)
            .to_string(),
        None => default_label(native),
    }
}

pub(super) fn rows(app: &App) -> Vec<Row> {
    let mut rows = Vec::new();
    for h in Harness::ALL {
        let hs = app.hs.get(&h).cloned().unwrap_or_default();
        let native = app.permission_defaults.get(&h).cloned().unwrap_or_default();
        if let Some(help) = launch::trust_help(h) {
            rows.push(
                toggle(
                    Id::TrustFolder(h),
                    "Trust the folder it starts in",
                    hs.trust_folder,
                    help,
                )
                .under(h.name(), Some(h)),
            );
        }
        rows.push(Row::new(
            Some(Id::StartMode(h)),
            Kind::Picker,
            "Start in",
            chosen_label(launch::modes(h), hs.start_mode.as_deref(), &native.mode),
            MODE_HELP,
        ));
        rows.push(Row::new(
            Some(Id::Sandbox(h)),
            Kind::Picker,
            "Sandbox",
            chosen_label(launch::sandboxes(h), hs.sandbox.as_deref(), &native.sandbox),
            SANDBOX_HELP,
        ));
    }
    rows
}

fn needed_sandbox(h: Harness, mode: Option<&str>) -> Option<&'static str> {
    mode.and_then(|mode| launch::modes(h).iter().find(|choice| choice.id == mode))
        .and_then(|choice| choice.needs_sandbox)
}

fn sandbox_reason(h: Harness, mode: Option<&str>, sandbox: Option<&str>) -> Option<String> {
    let needed = needed_sandbox(h, mode)?;
    if sandbox == Some(needed) {
        return None;
    }
    let name = launch::modes(h).iter().find(|c| Some(c.id) == mode)?.label;
    let sandbox = launch::sandboxes(h).iter().find(|c| c.id == needed)?.label;
    Some(format!("{name} needs the sandbox set to {sandbox}."))
}

pub(super) fn open(app: &mut App, id: Id, h: Harness) {
    let hs = app.hs.get(&h).cloned().unwrap_or_default();
    let native = app.permission_defaults.get(&h).cloned().unwrap_or_default();
    let (title, choices, current, value) = match id {
        Id::StartMode(_) => (
            "Start in",
            launch::modes(h),
            hs.start_mode.as_deref(),
            &native.mode,
        ),
        Id::Sandbox(_) => (
            "Sandbox",
            launch::sandboxes(h),
            hs.sandbox.as_deref(),
            &native.sandbox,
        ),
        _ => return,
    };
    let mut items = Vec::new();
    let mut marks = Vec::new();
    let mut selected = 0;
    for (i, choice) in std::iter::once(None)
        .chain(choices.iter().map(Some))
        .enumerate()
    {
        let option = choice.map(|c| c.id);
        if option == current {
            selected = i;
        }
        let mut detail = choice.map_or(value.detail, |c| c.detail).to_string();
        if choice.is_some_and(|c| c.needs_sandbox.is_some()) {
            detail.push_str(" Needs sandbox.");
        }
        let reason = match id {
            Id::Sandbox(_) => sandbox_reason(h, hs.start_mode.as_deref(), option.or(value.choice)),
            _ => None,
        };
        let enabled = reason.is_none();
        items.push(ChoiceItem {
            heading: None,
            label: choice.map_or_else(|| default_label(value), |c| c.label.to_string()),
            detail: reason.unwrap_or(detail),
            enabled,
            key: None,
            action: Action::PermissionChoice(id, option),
        });
        marks.push(PermissionMark {
            safety: choice.map_or(value.safety, |c| Some(c.safety)),
            ai: choice.map_or(value.ai, |c| c.ai),
        });
    }
    app.modal = Some(Modal::Permissions {
        title: format!("{} · {title}", h.name()),
        items,
        marks,
        sel: selected,
        current: selected,
    });
}

pub fn choose(app: &mut App, id: Id, value: Option<&'static str>) {
    let h = match id {
        Id::StartMode(h) | Id::Sandbox(h) => h,
        _ => return,
    };
    let NativeDefaults { sandbox, .. } =
        app.permission_defaults.get(&h).cloned().unwrap_or_default();
    let mut adjusted = None;
    let mut blocked = None;
    let result = HarnessSettings::update(h, |hs| {
        if matches!(id, Id::StartMode(_)) {
            hs.start_mode = value.map(str::to_string);
            if let Some(needed) = needed_sandbox(h, value) {
                if hs.sandbox.as_deref().or(sandbox.choice) != Some(needed) {
                    hs.sandbox = Some(needed.to_string());
                    adjusted = launch::sandboxes(h)
                        .iter()
                        .find(|c| c.id == needed)
                        .map(|c| c.label);
                }
            }
        } else {
            blocked = sandbox_reason(h, hs.start_mode.as_deref(), value.or(sandbox.choice));
            if blocked.is_none() {
                hs.sandbox = value.map(str::to_string);
            }
        }
    });
    match result {
        Ok(_) => {
            app.reload();
            if let Some(label) = adjusted {
                app.say(Tone::Info, format!("Sandbox set to {label} for this mode."));
            }
            if let Some(reason) = blocked {
                app.say(Tone::Warn, reason);
            }
        }
        Err(e) => app.say(Tone::Bad, format!("{e:#}")),
    }
}
