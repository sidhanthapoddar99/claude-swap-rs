//! Plain config values for the Permissions page. These reads never launch
//! an agent or open its login files.

use std::fs;
use std::path::Path;

use anyhow::Result;
use serde_json::{Map, Value};

use super::{modes, sandboxes, Choice, Harness, Safety};
use crate::store::Registry;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeValue {
    pub label: String,
    pub choice: Option<&'static str>,
    pub detail: &'static str,
    pub safety: Option<Safety>,
    pub ai: bool,
}

impl NativeValue {
    fn from_choice(choices: &[Choice], id: &str) -> Self {
        choices
            .iter()
            .find(|c| c.id == id)
            .map_or_else(Self::unknown, |c| Self {
                label: c.label.to_string(),
                choice: Some(c.id),
                detail: c.detail,
                safety: Some(c.safety),
                ai: c.ai,
            })
    }

    fn named(label: impl Into<String>, detail: &'static str, safety: Option<Safety>) -> Self {
        Self {
            label: label.into(),
            choice: None,
            detail,
            safety,
            ai: false,
        }
    }

    fn unknown() -> Self {
        Self::named("unknown", "The agent's setting could not be read.", None)
    }

    fn combine(&mut self, next: Self) {
        if self.label == "unknown" || next.label == "unknown" {
            *self = Self::unknown();
        } else if *self != next {
            *self = Self::named(
                "differs by account",
                "Accounts have different defaults.",
                None,
            );
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeDefaults {
    pub mode: NativeValue,
    pub sandbox: NativeValue,
}

impl Default for NativeDefaults {
    fn default() -> Self {
        Self {
            mode: NativeValue::unknown(),
            sandbox: NativeValue::unknown(),
        }
    }
}

pub fn agent_defaults(h: Harness, reg: &Registry) -> NativeDefaults {
    let mut out = read(h, &h.native_dir()).unwrap_or_default();
    for account in reg.of(h).filter(|a| !a.is_native()) {
        let next = read(h, &account.config_dir()).unwrap_or_default();
        out.mode.combine(next.mode);
        out.sandbox.combine(next.sandbox);
    }
    out
}

fn load<T: Default>(path: &Path, parse: impl FnOnce(&str) -> Result<T>) -> Result<T> {
    match fs::read_to_string(path) {
        Ok(text) => parse(text.trim_start_matches('\u{feff}')),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e.into()),
    }
}

fn json(path: &Path) -> Result<Map<String, Value>> {
    load(path, |s| Ok(serde_json::from_str(s)?))
}

fn toml(path: &Path) -> Result<toml::Table> {
    load(path, |s| Ok(s.parse()?))
}

fn choice(choices: &[Choice], value: Option<&Value>, fallback: &str) -> NativeValue {
    let id = match value {
        Some(Value::String(text)) => text.as_str(),
        None => fallback,
        Some(_) => return NativeValue::unknown(),
    };
    NativeValue::from_choice(choices, id)
}

fn toggle(choices: &[Choice], value: Option<&Value>) -> NativeValue {
    match value {
        None | Some(Value::Bool(false)) => NativeValue::from_choice(choices, "off"),
        Some(Value::Bool(true)) => NativeValue::from_choice(choices, "on"),
        Some(_) => NativeValue::unknown(),
    }
}

fn claude(dir: &Path) -> Result<NativeDefaults> {
    let cfg = json(&dir.join("settings.json"))?;
    let modes = modes(Harness::Claude);
    let sandbox = sandboxes(Harness::Claude);
    let mode = match cfg.get("permissions") {
        Some(Value::Object(permissions)) => permissions.get("defaultMode"),
        Some(_) => return Ok(NativeDefaults::default()),
        None => None,
    };
    let no_auto = cfg.get("disableAutoMode").and_then(Value::as_str) == Some("disable");
    // Installed Claude Code 2.1.333 starts interactive sessions in Auto.
    let mode = match mode.and_then(Value::as_str) {
        Some("default" | "manual") => NativeValue::from_choice(modes, "manual"),
        Some("auto") | None if no_auto && mode.is_none_or(Value::is_string) => {
            NativeValue::from_choice(modes, "manual")
        }
        _ => choice(modes, mode, "auto"),
    };
    let sandbox = match cfg.get("sandbox") {
        Some(Value::Object(settings)) => toggle(sandbox, settings.get("enabled")),
        Some(_) => NativeValue::unknown(),
        None => toggle(sandbox, None),
    };
    Ok(NativeDefaults { mode, sandbox })
}

fn codex(dir: &Path) -> Result<NativeDefaults> {
    let cfg = toml(&dir.join("config.toml"))?;
    let modes = modes(Harness::Codex);
    let sandboxes = sandboxes(Harness::Codex);
    let ai = cfg.get("approvals_reviewer").and_then(toml::Value::as_str) == Some("auto_review");
    let mode = match cfg.get("approval_policy") {
        Some(toml::Value::String(id)) if id == "on-request" && ai => {
            NativeValue::from_choice(modes, "approve-for-me")
        }
        Some(toml::Value::String(id)) => NativeValue::from_choice(modes, id),
        Some(toml::Value::Table(table)) if table.contains_key("granular") => {
            let mut value = NativeValue::named(
                "Granular approvals",
                "Approvals follow your configured rules.",
                Some(Safety::Yellow),
            );
            value.ai = ai;
            value
        }
        Some(_) => NativeValue::unknown(),
        None => {
            let mut value = NativeValue::named(
                "By folder trust",
                "On request when trusted. Stricter when untrusted.",
                None,
            );
            value.ai = ai;
            value
        }
    };
    let sandbox = match cfg.get("sandbox_mode") {
        Some(toml::Value::String(id)) => NativeValue::from_choice(sandboxes, id),
        Some(_) => NativeValue::unknown(),
        None => match cfg.get("default_permissions") {
            Some(toml::Value::String(id)) => match id.as_str() {
                ":read-only" => NativeValue::from_choice(sandboxes, "read-only"),
                ":workspace" => NativeValue::from_choice(sandboxes, "workspace-write"),
                ":danger-full-access" => NativeValue::from_choice(sandboxes, "danger-full-access"),
                _ => NativeValue::named(id, "Uses a configured permission profile.", None),
            },
            Some(_) => NativeValue::unknown(),
            None => NativeValue::named(
                "By folder trust",
                "Read only or workspace write, by trust.",
                None,
            ),
        },
    };
    Ok(NativeDefaults { mode, sandbox })
}

fn agy(dir: &Path) -> Result<NativeDefaults> {
    let cfg = json(&dir.join("antigravity-cli/settings.json"))?;
    let modes = modes(Harness::Agy);
    let sandboxes = sandboxes(Harness::Agy);
    let configured = cfg.get("agentMode");
    let auto = configured.is_none_or(|v| v.as_str() == Some("auto"));
    let mode = match (
        cfg.get("toolPermission").and_then(Value::as_str),
        configured,
    ) {
        (Some("always-proceed"), _) => NativeValue::from_choice(modes, "skip-permissions"),
        (Some("strict"), _) => NativeValue::named(
            "Strict",
            "Asks before every tool action.",
            Some(Safety::Green),
        ),
        (_, Some(Value::String(id))) if id.is_empty() || id == "default" => NativeValue::named(
            "Manual",
            "Asks before edits and commands.",
            Some(Safety::Green),
        ),
        (_, _) if auto => NativeValue::named(
            "Auto if available",
            "Otherwise uses manual approvals.",
            Some(Safety::Yellow),
        ),
        _ => choice(modes, configured, "auto"),
    };
    let enabled = cfg.get("enableTerminalSandbox");
    let sandbox = if auto && enabled.is_none_or(|v| v.as_bool() == Some(false)) {
        NativeValue::named(
            "On in Auto",
            "Auto enables the sandbox when it is available.",
            None,
        )
    } else {
        toggle(sandboxes, enabled)
    };
    Ok(NativeDefaults { mode, sandbox })
}

fn grok(dir: &Path) -> Result<NativeDefaults> {
    let cfg = toml(&dir.join("config.toml"))?;
    let modes = modes(Harness::Grok);
    let sandboxes = sandboxes(Harness::Grok);
    let auto_enabled = cfg
        .get("auto_mode")
        .and_then(|mode| mode.get("enabled"))
        .and_then(toml::Value::as_bool)
        .unwrap_or(true);
    let mode = match cfg.get("ui").and_then(|ui| {
        ui.get("permission_mode")
            .or_else(|| ui.get("approval_mode"))
    }) {
        Some(toml::Value::String(id)) if id == "ask" || (id == "auto" && !auto_enabled) => {
            NativeValue::from_choice(modes, "default")
        }
        Some(toml::Value::String(id)) => NativeValue::from_choice(modes, id),
        Some(_) => NativeValue::unknown(),
        None => NativeValue::from_choice(modes, if auto_enabled { "auto" } else { "default" }),
    };
    let sandbox = match cfg.get("sandbox").and_then(|s| s.get("profile")) {
        Some(toml::Value::String(id)) => {
            let value = NativeValue::from_choice(sandboxes, id);
            if value.choice.is_some() {
                value
            } else {
                NativeValue::named(id, "Uses a configured sandbox profile.", None)
            }
        }
        Some(_) => NativeValue::unknown(),
        None => NativeValue::from_choice(sandboxes, "off"),
    };
    Ok(NativeDefaults { mode, sandbox })
}

fn read(h: Harness, dir: &Path) -> Result<NativeDefaults> {
    match h {
        Harness::Claude => claude(dir),
        Harness::Codex => codex(dir),
        Harness::Agy => agy(dir),
        Harness::Grok => grok(dir),
    }
}
