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
    pub detail: String,
    pub safety: Option<Safety>,
    pub ai: bool,
    pub custom_profile: bool,
}

impl NativeValue {
    fn from_choice(choices: &[Choice], id: &str) -> Self {
        choices
            .iter()
            .find(|c| c.id == id)
            .map_or_else(Self::unknown, |c| Self {
                label: c.label.to_string(),
                choice: Some(c.id),
                detail: c.detail.to_string(),
                safety: Some(c.safety),
                ai: c.ai,
                custom_profile: false,
            })
    }

    fn named(label: impl Into<String>, detail: impl Into<String>, safety: Option<Safety>) -> Self {
        Self {
            label: label.into(),
            choice: None,
            detail: detail.into(),
            safety,
            ai: false,
            custom_profile: false,
        }
    }

    fn profile(id: &str, detail: &str) -> Self {
        Self {
            custom_profile: true,
            ..Self::named(id, detail, None)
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
    pub sandbox_env: Option<NativeValue>,
}

impl Default for NativeDefaults {
    fn default() -> Self {
        Self {
            mode: NativeValue::unknown(),
            sandbox: NativeValue::unknown(),
            sandbox_env: None,
        }
    }
}

pub fn agent_defaults(h: Harness, reg: &Registry) -> NativeDefaults {
    let mut out = read(h, &crate::manage::root_launch_config_dir(h)).unwrap_or_default();
    for account in reg.of(h).filter(|a| !a.is_native()) {
        let next = read(h, &account.config_dir()).unwrap_or_default();
        out.mode.combine(next.mode);
        out.sandbox.combine(next.sandbox);
    }
    if h == Harness::Grok {
        out.sandbox_env = crate::harness::grok::launch::inherited_sandbox()
            .map(|value| grok_profile(&value.to_string_lossy()));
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
    let permissions = match cfg.get("permissions") {
        Some(Value::Object(permissions)) => Some(permissions),
        Some(_) => return Ok(NativeDefaults::default()),
        None => None,
    };
    let mode = permissions.and_then(|p| p.get("defaultMode"));
    let no_auto = [
        cfg.get("disableAutoMode"),
        permissions.and_then(|p| p.get("disableAutoMode")),
    ]
    .into_iter()
    .any(|value| value.and_then(Value::as_str) == Some("disable"));
    let mode = match mode.map(Value::as_str) {
        Some(Some("default" | "manual")) => NativeValue::from_choice(modes, "manual"),
        None | Some(Some("auto")) => {
            if no_auto {
                NativeValue::from_choice(modes, "manual")
            } else {
                NativeValue::named(
                    "Auto if available",
                    "Uses model review when Auto is available. Otherwise starts in Manual.",
                    None,
                )
            }
        }
        _ => choice(modes, mode, "manual"),
    };
    let sandbox = match cfg.get("sandbox") {
        Some(Value::Object(settings)) => toggle(sandbox, settings.get("enabled")),
        Some(_) => NativeValue::unknown(),
        None => toggle(sandbox, None),
    };
    Ok(NativeDefaults {
        mode,
        sandbox,
        sandbox_env: None,
    })
}

#[derive(serde::Deserialize)]
struct GranularApprovals {
    sandbox_approval: bool,
    rules: bool,
    mcp_elicitations: bool,
    #[serde(default)]
    request_permissions: bool,
    #[serde(default)]
    skill_approval: bool,
}

fn granular_approvals(table: &toml::Table, ai: bool) -> NativeValue {
    let Some(policy) = table
        .get("granular")
        .cloned()
        .and_then(|v| v.try_into::<GranularApprovals>().ok())
    else {
        return NativeValue::unknown();
    };
    let interactive = policy.sandbox_approval
        || policy.rules
        || policy.mcp_elicitations
        || policy.request_permissions
        || policy.skill_approval;
    let mut value = NativeValue::named(
        "Granular approvals",
        if interactive {
            "Approvals follow your configured rules."
        } else {
            "All approval prompt categories are disabled."
        },
        Some(if interactive && ai {
            Safety::AiReview
        } else if interactive {
            Safety::Asks
        } else {
            Safety::Writes
        }),
    );
    value.ai = interactive && ai;
    value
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
        Some(toml::Value::Table(table)) if table.len() == 1 => granular_approvals(table, ai),
        Some(_) => NativeValue::unknown(),
        None => NativeValue::named(
            "By folder trust",
            if ai {
                "Model review when the folder's approval policy allows it."
            } else {
                "On request when trusted. Stricter when untrusted."
            },
            None,
        ),
    };
    let sandbox = match cfg.get("sandbox_mode") {
        Some(toml::Value::String(id)) => NativeValue::from_choice(sandboxes, id),
        Some(_) => NativeValue::unknown(),
        None => match cfg.get("default_permissions") {
            Some(toml::Value::String(id)) => match id.as_str() {
                ":read-only" => NativeValue::from_choice(sandboxes, "read-only"),
                ":workspace" => NativeValue::from_choice(sandboxes, "workspace-write"),
                ":danger-full-access" => NativeValue::from_choice(sandboxes, "danger-full-access"),
                _ => NativeValue::profile(id, "Uses this configured permission profile."),
            },
            Some(_) => NativeValue::unknown(),
            None => NativeValue::named(
                "By folder trust",
                "Read only or workspace write, by trust.",
                None,
            ),
        },
    };
    Ok(NativeDefaults {
        mode,
        sandbox,
        sandbox_env: None,
    })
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
            Some(Safety::Asks),
        ),
        (_, Some(Value::String(id))) if id.is_empty() || id == "default" => NativeValue::named(
            "Manual",
            "Asks before edits and commands.",
            Some(Safety::Asks),
        ),
        (_, _) if auto => NativeValue::named(
            "Auto if available",
            "Otherwise uses manual approvals.",
            Some(Safety::Writes),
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
    Ok(NativeDefaults {
        mode,
        sandbox,
        sandbox_env: None,
    })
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
        Some(toml::Value::String(id)) => grok_profile(id),
        Some(_) => NativeValue::unknown(),
        None => NativeValue::from_choice(sandboxes, "off"),
    };
    Ok(NativeDefaults {
        mode,
        sandbox,
        sandbox_env: None,
    })
}

fn grok_profile(id: &str) -> NativeValue {
    let value = NativeValue::from_choice(sandboxes(Harness::Grok), id);
    if value.choice.is_some() {
        value
    } else {
        NativeValue::profile(id, "Uses this configured sandbox profile.")
    }
}

fn read(h: Harness, dir: &Path) -> Result<NativeDefaults> {
    match h {
        Harness::Claude => claude(dir),
        Harness::Codex => codex(dir),
        Harness::Agy => agy(dir),
        Harness::Grok => grok(dir),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Sandbox;

    #[test]
    fn root_defaults_follow_user_redirects_but_ignore_cswap_redirects() {
        let sb = Sandbox::new();
        let h = Harness::Codex;
        fs::write(
            sb.native(h).join("config.toml"),
            "sandbox_mode = 'read-only'",
        )
        .unwrap();
        let external = sb.root().join("external-codex");
        let injected = crate::paths::root().join("injected-codex");
        for dir in [&external, &injected] {
            fs::create_dir_all(dir).unwrap();
            fs::write(
                dir.join("config.toml"),
                "sandbox_mode = 'danger-full-access'",
            )
            .unwrap();
        }
        let reg = Registry::default();
        std::env::set_var("CODEX_HOME", &external);
        assert_eq!(
            agent_defaults(h, &reg).sandbox.choice,
            Some("danger-full-access")
        );
        std::env::set_var("CODEX_HOME", &injected);
        assert_eq!(agent_defaults(h, &reg).sandbox.choice, Some("read-only"));
        std::env::remove_var("CODEX_HOME");
    }

    #[test]
    fn claude_only_shows_a_confirmed_mode_with_plain_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        for (json, expected) in [
            (r#"{}"#, "Auto if available"),
            (
                r#"{"permissions":{"defaultMode":"auto"}}"#,
                "Auto if available",
            ),
            (r#"{"permissions":{"disableAutoMode":"disable"}}"#, "Manual"),
            (
                r#"{"disableAutoMode":"disable","permissions":{"defaultMode":"auto"}}"#,
                "Manual",
            ),
            (
                r#"{"disableAutoMode":"disable","permissions":{"defaultMode":"plan"}}"#,
                "Plan only",
            ),
        ] {
            fs::write(&path, json).unwrap();
            let mode = claude(dir.path()).unwrap().mode;
            assert_eq!(mode.label, expected);
            assert!(!mode.ai);
        }
    }

    #[test]
    fn agy_reports_a_sandbox_request_as_conditional() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("antigravity-cli");
        fs::create_dir(&config).unwrap();
        fs::write(
            config.join("settings.json"),
            r#"{"enableTerminalSandbox":true}"#,
        )
        .unwrap();
        let sandbox = agy(dir.path()).unwrap().sandbox;
        assert_eq!(sandbox.label, "On (if supported)");
        assert!(sandbox.detail.contains("Needs host support"));
        assert_eq!(sandbox.choice, Some("on"));
    }

    #[test]
    fn codex_auto_review_requires_an_eligible_approval_policy() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("config.toml");
        let mode_for = |policy: &str| {
            fs::write(
                &settings,
                format!("approvals_reviewer = 'auto_review'\n{policy}"),
            )
            .unwrap();
            codex(dir.path()).unwrap().mode
        };
        let disabled = "approval_policy.granular = { sandbox_approval = false, rules = false, mcp_elicitations = false, request_permissions = false, skill_approval = false }";
        let inactive = mode_for(disabled);
        assert_eq!(inactive.label, "Granular approvals");
        assert!(!inactive.ai);
        assert!(mode_for(&disabled.replace("rules = false", "rules = true")).ai);
        assert_eq!(
            mode_for("approval_policy = { granular = false }"),
            NativeValue::unknown()
        );
        assert_eq!(
            mode_for("approval_policy.granular = { rules = true }"),
            NativeValue::unknown()
        );
        assert!(!mode_for("").ai);
        assert!(mode_for("")
            .detail
            .contains("when the folder's approval policy allows it"));
        assert!(mode_for("approval_policy = 'on-request'").ai);
        assert!(!mode_for("approval_policy = 'never'").ai);
    }
}
