use crate::harness::launch::{self, Choice, NativeDefaults, NativeValue, Safety};
use crate::harness::Harness;
use crate::store::HarnessSettings;
use crate::tui::app::{Action, App, ChoiceItem, Modal, Tone};

use super::{toggle, Id, Kind, Row};

#[derive(Debug, Clone)]
pub struct PermissionMark {
    pub safety: Option<Safety>,
    pub ai: bool,
    pub needs_sandbox: bool,
    pub profile: Option<String>,
    /// What the agent itself calls the choice, shown beside cswap's name.
    pub native: Option<&'static str>,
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
            sandbox_label(h, &hs, &native),
            SANDBOX_HELP,
        ));
    }
    rows
}

fn mode(h: Harness, id: Option<&str>) -> Option<&'static Choice> {
    launch::modes(h).iter().find(|choice| Some(choice.id) == id)
}

fn sandbox_label(h: Harness, hs: &HarnessSettings, native: &NativeDefaults) -> String {
    let choices = launch::sandboxes(h);
    if let Some(value) = native.sandbox_env.as_ref() {
        let stored = match hs.sandbox.as_deref() {
            Some(id) => format!("saved {}", chosen_label(choices, Some(id), &native.sandbox)),
            None => format!("default {}", native.sandbox.label),
        };
        return format!("{} via GROK_SANDBOX · {stored}", value.label);
    }
    if let Some(id) = mode(h, hs.start_mode.as_deref()).and_then(|m| m.bundled_sandbox) {
        return format!(
            "{} · set by mode",
            chosen_label(choices, Some(id), &native.sandbox)
        );
    }
    chosen_label(choices, hs.sandbox.as_deref(), &native.sandbox)
}

fn sandbox_reason(
    h: Harness,
    mode: Option<&Choice>,
    option: Option<&str>,
    native: Option<&str>,
) -> Option<String> {
    let mode = mode?;
    let bundled = mode.bundled_sandbox;
    let needed = bundled.or(mode.needs_sandbox)?;
    let selected = if bundled.is_some() {
        option
    } else {
        option.or(native)
    };
    if selected == Some(needed) {
        return None;
    }
    let sandbox = launch::sandboxes(h).iter().find(|c| c.id == needed)?.label;
    Some(if bundled.is_some() {
        format!(
            "{} sets {sandbox}. Change Start in to choose a different sandbox.",
            mode.label
        )
    } else {
        format!("{} needs the sandbox set to {sandbox}.", mode.label)
    })
}

pub(super) fn open(app: &mut App, id: Id, h: Harness) {
    let hs = app.hs.get(&h).cloned().unwrap_or_default();
    let native = app.permission_defaults.get(&h).cloned().unwrap_or_default();
    let mode = mode(h, hs.start_mode.as_deref());
    let sandbox_env = native
        .sandbox_env
        .as_ref()
        .filter(|_| matches!(id, Id::Sandbox(_)));
    let bundled = mode.and_then(|mode| mode.bundled_sandbox);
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
            bundled.or(hs.sandbox.as_deref()),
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
        let mut detail = choice
            .map_or(value.detail.as_str(), |c| c.detail)
            .to_string();
        let needs_sandbox = choice.is_some_and(|c| c.needs_sandbox.is_some());
        let reason = match id {
            Id::Sandbox(_) => sandbox_reason(h, mode, option, value.choice),
            _ => None,
        };
        if let Some(reason) = reason.as_ref() {
            detail = format!("{reason}\n{detail}");
        } else if let Some(env) = sandbox_env {
            detail = format!(
                "This shell uses {} from GROK_SANDBOX.\nWith the override unset: {detail}",
                crate::text::replace_controls(&env.label)
            );
        } else if matches!(id, Id::Sandbox(_)) && bundled.is_some() {
            detail.push_str(" The current start mode sets this sandbox temporarily.");
        }
        if let Some(c) = choice {
            detail = format!(
                "{} shows: {}\n{detail}\ncswap adds: {}",
                h.name(),
                c.native,
                c.flags()
            );
        } else {
            detail.push_str("\ncswap adds nothing. The agent's own settings decide.");
        }
        let enabled = reason.is_none();
        items.push(ChoiceItem {
            heading: None,
            label: choice.map_or_else(|| default_label(value), |c| c.label.to_string()),
            detail,
            enabled,
            key: None,
            action: if matches!(id, Id::Sandbox(_)) && bundled.is_some() {
                Action::ModalCancel
            } else {
                Action::PermissionChoice(id, option)
            },
        });
        marks.push(PermissionMark {
            safety: choice.map_or(value.safety, |c| Some(c.safety)),
            ai: choice.map_or(value.ai, |c| c.ai),
            needs_sandbox,
            native: choice
                .map(|c| c.native)
                .filter(|n| !n.eq_ignore_ascii_case(choice.map_or("", |c| c.label))),
            profile: (choice.is_none() && value.custom_profile).then(|| value.label.clone()),
        });
    }
    app.hits.clear();
    app.modal = Some(Modal::Permissions {
        title: format!("{} · {title}", h.name()),
        items,
        marks,
        sel: selected,
        current: selected,
        inherited_sandbox: sandbox_env.is_some(),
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
            let Some(m) = mode(h, value) else { return };
            let Some(needed) = m.needs_sandbox else {
                return;
            };
            if hs.sandbox.as_deref().or(sandbox.choice) == Some(needed) {
                return;
            }
            let label = launch::sandboxes(h)
                .iter()
                .find(|c| c.id == needed)
                .map(|c| c.label)
                .unwrap_or(needed);
            if m.bundled_sandbox.is_some() {
                adjusted = Some(format!("{label} applies while this mode is selected."));
            } else {
                hs.sandbox = Some(needed.to_string());
                adjusted = Some(format!("Sandbox set to {label} for this mode."));
            }
        } else {
            let mode = mode(h, hs.start_mode.as_deref());
            blocked = sandbox_reason(h, mode, value, sandbox.choice);
            if blocked.is_none() && mode.is_none_or(|m| m.bundled_sandbox.is_none()) {
                hs.sandbox = value.map(str::to_string);
            }
        }
    });
    match result {
        Ok(_) => {
            app.reload();
            if let Some(note) = adjusted {
                app.say(Tone::Info, note);
            }
            if let Some(reason) = blocked {
                app.say(Tone::Warn, reason);
            }
        }
        Err(e) => app.say(Tone::Bad, format!("{e:#}")),
    }
}
