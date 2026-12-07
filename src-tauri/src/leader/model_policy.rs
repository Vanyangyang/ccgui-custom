use crate::settings::{normalize_leader_allowed_models, AppSettings};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaskEngineCapability {
    pub engine: String,
    pub available: bool,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    /// `None` means unrestricted (any valid model ID accepted); `Some([])` means spawning is disabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_models: Option<Vec<String>>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaskSpawnCapabilities {
    pub engines: Vec<TaskEngineCapability>,
}

pub(crate) fn capabilities_from(
    settings: &AppSettings,
    engines: &[(String, bool, bool)],
) -> Result<TaskSpawnCapabilities, String> {
    let policy = snapshot(settings)?;
    let policy_for = |id: &str| match id {
        "claude" => Some(&policy.claude),
        "codex" => Some(&policy.codex),
        "agy" => Some(&policy.agy),
        "cursor" => Some(&policy.cursor),
        _ => None,
    };
    let mut result = Vec::new();
    for id in ["claude", "codex", "agy", "cursor"] {
        let Some(p) = policy_for(id) else { continue };
        let (available, enabled) = engines
            .iter()
            .find(|(e, _, _)| e == id)
            .map(|(_, avail, en)| (*avail, *en))
            .unwrap_or((true, true));
        result.push(TaskEngineCapability {
            engine: id.to_string(),
            available,
            enabled,
            default_model: p.default_model.clone(),
            allowed_models: p.allowed_models.clone(),
        });
    }
    Ok(TaskSpawnCapabilities { engines: result })
}

pub(crate) async fn task_spawn_capabilities() -> Option<TaskSpawnCapabilities> {
    let settings = crate::settings::read_settings().ok()?;
    let engines: Vec<(String, bool, bool)> = crate::engine::list_engines()
        .await
        .ok()
        .map(|list| list.into_iter().map(|e| (e.id, e.available, e.enabled)).collect())
        .unwrap_or_default();
    capabilities_from(&settings, &engines).ok()
}

pub(crate) fn format_task_spawn_capabilities_hint(caps: &TaskSpawnCapabilities) -> String {
    let mut parts = Vec::new();
    for item in &caps.engines {
        let disabled_by_policy = item.allowed_models.as_ref().is_some_and(|m| m.is_empty());
        if !item.available || !item.enabled || disabled_by_policy {
            continue;
        }
        let mut details = Vec::new();
        if let Some(def) = &item.default_model {
            details.push(format!("default={def}"));
        }
        if let Some(allowed) = &item.allowed_models {
            let preview: Vec<&str> = allowed.iter().take(6).map(String::as_str).collect();
            let suffix = if allowed.len() > 6 { ",..." } else { "" };
            details.push(format!("allowed=[{}{suffix}]", preview.join(",")));
        }
        if details.is_empty() {
            parts.push(item.engine.clone());
        } else {
            parts.push(format!("{}({})", item.engine, details.join("; ")));
        }
    }
    if parts.is_empty() {
        return "Currently no collaboration session engines are enabled in Settings.".to_string();
    }
    let mut summary = format!("Available engines now: {}.", parts.join(", "));
    if summary.chars().count() > 420 {
        summary = format!("{}...", summary.chars().take(417).collect::<String>());
    }
    summary
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct EngineModelPolicy {
    allowed_models: Option<Vec<String>>,
    default_model: Option<String>,
}

#[derive(Debug, Serialize)]
pub(super) struct ModelPolicy {
    claude: EngineModelPolicy,
    codex: EngineModelPolicy,
    agy: EngineModelPolicy,
    cursor: EngineModelPolicy,
}

impl EngineModelPolicy {
    fn resolve(&self, engine: &str, requested: Option<&str>) -> Result<Option<String>, String> {
        let Some(allowed) = &self.allowed_models else {
            return Ok(requested
                .map(str::to_owned)
                .or_else(|| self.default_model.clone()));
        };
        let choices = serde_json::to_string(allowed).map_err(|e| e.to_string())?;
        if allowed.is_empty() {
            return Err(format!(
                "Collaboration session spawning is disabled for {engine}; allowed models: {choices}"
            ));
        }
        if let Some(model) = requested {
            if !allowed.iter().any(|id| id == model) {
                return Err(format!(
                    "Collaboration session model is not allowed for {engine}; allowed models: {choices}"
                ));
            }
            return Ok(Some(model.to_owned()));
        }
        Ok(self.default_model.clone())
    }
}

pub(super) fn snapshot(settings: &AppSettings) -> Result<ModelPolicy, String> {
    let policy = normalize_leader_allowed_models(&settings.leader_allowed_models)?;
    let engine = |id: &str| {
        let app_default = settings
            .default_models
            .get(id)
            .filter(|model| !model.trim().is_empty())
            .cloned();
        let allowed_models = if id == "cursor" {
            Some(policy.get(id).cloned().flatten().unwrap_or_default().into_iter()
                .filter(|model| !model.eq_ignore_ascii_case("auto") && !model.eq_ignore_ascii_case("default"))
                .collect())
        } else {
            policy.get(id).cloned().flatten()
        };
        let default_model = match &allowed_models {
            None => app_default,
            Some(allowed) => app_default
                .map(|model| model.trim().to_owned())
                .filter(|model| allowed.contains(model))
                .or_else(|| allowed.first().cloned()),
        };
        EngineModelPolicy {
            allowed_models,
            default_model,
        }
    };
    Ok(ModelPolicy {
        claude: engine("claude"),
        codex: engine("codex"),
        agy: engine("agy"),
        cursor: engine("cursor"),
    })
}

pub(super) fn resolve(
    settings: &AppSettings,
    engine: &str,
    requested: Option<&str>,
) -> Result<Option<String>, String> {
    let policy = snapshot(settings)?;
    match engine {
        "claude" => policy.claude.resolve(engine, requested),
        "codex" => policy.codex.resolve(engine, requested),
        "agy" => policy.agy.resolve(engine, requested),
        "cursor" => policy.cursor.resolve(engine, requested),
        _ => Err("Collaboration sessions support local Claude, Codex, AGY and Cursor chats only".into()),
    }
}

pub(super) fn configured_codex_spawn_tier<'a>(settings: &'a AppSettings, model: &str) -> Option<&'a str> {
    let allowed = settings.leader_allowed_models.get("codex")?.as_ref()?;
    if !allowed.iter().any(|id| id.trim() == model) {
        return None;
    }
    settings.leader_codex_service_tiers.get(model).map(String::as_str)
}

/// A human-confirmed handoff carries an already resolved fixed model. Resolve
/// allowed selectors on that same provider, without changing task_spawn's exact
/// selector policy or inferring equivalence from model names.
pub(super) fn validate_handoff(
    settings: &AppSettings, engine: &str, model: &str, provider_id: &str,
) -> Result<(), String> {
    validate_handoff_with(settings, engine, model, provider_id, crate::engine::resolve_discussion_model)
}

fn validate_handoff_with(
    settings: &AppSettings, engine: &str, model: &str, provider_id: &str,
    resolve_selector: impl Fn(&str, &str, &str) -> Result<String, String>,
) -> Result<(), String> {
    let denied = || "HANDOFF_TARGET_NOT_ALLOWED".to_owned();
    let policy = snapshot(settings).map_err(|_| denied())?;
    let allowed = match engine {
        "claude" => policy.claude.allowed_models,
        "codex" => policy.codex.allowed_models,
        "agy" => policy.agy.allowed_models,
        _ => return Err(denied()),
    };
    let Some(allowed) = allowed else { return Ok(()); };
    if allowed.iter().any(|selector| selector == model ||
        resolve_selector(engine, selector, provider_id).is_ok_and(|resolved| resolved == model)) {
        Ok(())
    } else {
        Err(denied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings(policy: serde_json::Value, defaults: serde_json::Value) -> AppSettings {
        serde_json::from_value(json!({"leaderAllowedModels":policy,"defaultModels":defaults}))
            .unwrap()
    }

    #[test]
    fn leader_codex_spawn_speed_matches_the_resolved_allowed_model() {
        let mut config: AppSettings = serde_json::from_value(json!({
            "defaultModels": {"codex": "gpt-6.2-astra"},
            "codexServiceTier": "ultrafast",
            "leaderAllowedModels": {"codex": ["gpt-6.2-sol", "gpt-6.2-astra"]},
            "leaderCodexServiceTiers": {"gpt-6.2-sol": "ultrafast", "gpt-6.2-astra": "priority", "removed": "priority"}
        })).unwrap();
        let default_model = resolve(&config, "codex", None).unwrap().unwrap();
        assert_eq!(configured_codex_spawn_tier(&config, &default_model), Some("priority"));
        assert_eq!(configured_codex_spawn_tier(&config, "gpt-6.2-sol"), Some("ultrafast"));
        assert_eq!(configured_codex_spawn_tier(&config, "removed"), None);
        config.leader_allowed_models.insert("codex".into(), None);
        assert_eq!(configured_codex_spawn_tier(&config, "gpt-6.2-sol"), None);
        assert_eq!(configured_codex_spawn_tier(&AppSettings::default(), "gpt-6.2-sol"), None);
    }

    #[test]
    fn explicitly_unrestricted_policy_preserves_explicit_and_engine_defaults() {
        let settings = settings(json!({"claude":null,"codex":null}), json!({"claude":"sonnet","codex":" "}));
        assert_eq!(
            resolve(&settings, "claude", Some("custom-id"))
                .unwrap()
                .as_deref(),
            Some("custom-id")
        );
        assert_eq!(
            resolve(&settings, "claude", None).unwrap().as_deref(),
            Some("sonnet")
        );
        assert_eq!(resolve(&settings, "codex", None).unwrap(), None);
        assert_eq!(
            serde_json::to_value(snapshot(&settings).unwrap()).unwrap(),
            json!({
                "claude":{"allowedModels":null,"defaultModel":"sonnet"},
                "codex":{"allowedModels":null,"defaultModel":null},
                "agy":{"allowedModels":null,"defaultModel":null},
                "cursor":{"allowedModels":[],"defaultModel":null}
            })
        );
    }

    #[test]
    fn unconfigured_non_cursor_policy_preserves_explicit_and_default_models() {
        let mut settings = settings(json!({}), json!({"claude":"sonnet","codex":"gpt-default","agy":"gemini-default"}));
        for engine in ["agy", "claude", "codex"] {
            assert_eq!(resolve(&settings, engine, Some("custom-id")).unwrap().as_deref(), Some("custom-id"));
            assert_eq!(resolve(&settings, engine, None).unwrap(), settings.default_models.get(engine).cloned());
            let snapshot = serde_json::to_value(snapshot(&settings).unwrap()).unwrap();
            assert_eq!(snapshot[engine]["allowedModels"], serde_json::Value::Null);
            assert_eq!(snapshot[engine]["defaultModel"], json!(settings.default_models.get(engine)));
            assert!(snapshot[engine].get("configured").is_none());
        }
        settings.default_models.clear();
        for engine in ["claude", "codex", "agy"] {
            assert_eq!(resolve(&settings, engine, None).unwrap(), None);
        }
    }

    #[test]
    fn cursor_has_no_unrestricted_bypass_for_saved_model_selections() {
        for policy in [json!({}), json!({"cursor":null}), json!({"cursor":[]})] {
            let settings = settings(policy, json!({"cursor":"grok-4.7"}));
            assert!(resolve(&settings, "cursor", None).is_err());
            assert!(resolve(&settings, "cursor", Some("grok-4.7")).is_err());
            let snapshot = serde_json::to_value(snapshot(&settings).unwrap()).unwrap();
            assert_eq!(snapshot["cursor"]["allowedModels"], json!([]));
            assert_eq!(snapshot["cursor"]["defaultModel"], serde_json::Value::Null);
        }
        let selected = settings(json!({"cursor":["grok-4.7"]}), json!({"cursor":"gemini-4-argon"}));
        assert_eq!(resolve(&selected, "cursor", None).unwrap().as_deref(), Some("grok-4.7"));
        assert!(resolve(&selected, "cursor", Some("gemini-4-argon")).is_err());
        let automatic = settings(json!({"cursor":["auto","default","grok-4.7"]}), json!({"cursor":"auto"}));
        assert_eq!(resolve(&automatic, "cursor", None).unwrap().as_deref(), Some("grok-4.7"));
        assert!(resolve(&automatic, "cursor", Some("auto")).is_err());
        assert!(resolve(&automatic, "cursor", Some("default")).is_err());
    }

    #[test]
    fn restricted_policy_permits_exact_ids_and_rejects_alias_equivalence() {
        let settings = settings(json!({"claude":["sonnet","claude-opus-4-6"]}), json!({}));
        assert_eq!(
            resolve(&settings, "claude", Some("sonnet"))
                .unwrap()
                .as_deref(),
            Some("sonnet")
        );
        for denied in ["claude-sonnet-4-6", "Sonnet", " sonnet ", "opus"] {
            let error = resolve(&settings, "claude", Some(denied)).unwrap_err();
            assert!(error.contains("not allowed"));
            assert!(error.contains("[\"sonnet\",\"claude-opus-4-6\"]"));
        }
    }

    #[test]
    fn handoff_allowed_alias_matches_its_fixed_model_without_changing_spawn_policy() {
        let settings = settings(json!({"claude":["opus"]}), json!({}));
        let resolved = "claude-explicit-opus";
        assert!(resolve(&settings, "claude", Some(resolved)).is_err(), "task_spawn remains exact");
        assert!(validate_handoff_with(&settings, "claude", resolved, "channel-a", |engine, selector, provider| {
            assert_eq!((engine, selector, provider), ("claude", "opus", "channel-a"));
            Ok(resolved.into())
        }).is_ok());
    }

    #[test]
    fn handoff_policy_resolves_only_the_selected_provider_and_exact_model() {
        let settings = settings(json!({"claude":["opus"]}), json!({}));
        let resolver = |engine: &str, selector: &str, provider: &str| {
            assert_eq!((engine, selector), ("claude", "opus"));
            match provider {
                "a" => Ok("fixed-a".into()),
                "b" => Ok("fixed-b".into()),
                _ => Err("private configuration detail".into()),
            }
        };
        assert!(validate_handoff_with(&settings, "claude", "fixed-a", "a", resolver).is_ok());
        assert!(validate_handoff_with(&settings, "claude", "fixed-b", "b", resolver).is_ok());
        for (model, provider) in [("fixed-a", "b"), ("another-model", "a"), ("fixed-a", "unresolved")] {
            assert_eq!(validate_handoff_with(&settings, "claude", model, provider, resolver).unwrap_err(),
                "HANDOFF_TARGET_NOT_ALLOWED");
        }
    }

    #[test]
    fn handoff_policy_preserves_fixed_ids_unrestricted_and_disabled_policies() {
        let no_resolution = |_: &str, _: &str, _: &str| -> Result<String, String> { panic!("exact/unrestricted policy must not resolve aliases") };
        let fixed = settings(json!({"claude":["fixed-model"]}), json!({}));
        assert!(validate_handoff_with(&fixed, "claude", "fixed-model", "channel", no_resolution).is_ok());
        for policy in [json!({}), json!({"claude":null})] {
            assert!(validate_handoff_with(&settings(policy, json!({})), "claude", "fixed-model", "channel", no_resolution).is_ok());
        }
        assert_eq!(validate_handoff_with(&settings(json!({"claude":[]}), json!({})), "claude", "fixed-model", "channel", no_resolution).unwrap_err(),
            "HANDOFF_TARGET_NOT_ALLOWED");
        assert_eq!(validate_handoff_with(&settings(json!({"claude":[""]}), json!({})), "claude", "fixed-model", "channel", no_resolution).unwrap_err(),
            "HANDOFF_TARGET_NOT_ALLOWED");
    }

    #[test]
    fn omitted_model_uses_allowed_default_then_ordered_fallback() {
        let mut settings = settings(
            json!({"codex":["gpt-first","gpt-default"]}),
            json!({"codex":"gpt-default"}),
        );
        assert_eq!(
            resolve(&settings, "codex", None).unwrap().as_deref(),
            Some("gpt-default")
        );
        settings.default_models.insert("codex".into(), " gpt-default\n".into());
        assert_eq!(
            resolve(&settings, "codex", None).unwrap().as_deref(),
            Some("gpt-default")
        );
        settings
            .default_models
            .insert("codex".into(), "denied".into());
        assert_eq!(
            resolve(&settings, "codex", None).unwrap().as_deref(),
            Some("gpt-first")
        );
        settings.default_models.clear();
        assert_eq!(
            resolve(&settings, "codex", None).unwrap().as_deref(),
            Some("gpt-first")
        );
    }

    #[test]
    fn disabled_engine_rejects_explicit_and_omitted_models() {
        let settings = settings(json!({"claude":[],"codex":null}), json!({"claude":"sonnet"}));
        for requested in [None, Some("sonnet")] {
            let error = resolve(&settings, "claude", requested).unwrap_err();
            assert!(error.contains("disabled for claude"));
            assert!(error.contains("allowed models: []"));
        }
        assert_eq!(
            resolve(&settings, "codex", Some("custom-id"))
                .unwrap()
                .as_deref(),
            Some("custom-id")
        );
    }

    #[test]
    fn task_spawn_capabilities_summary_reflects_policy_and_availability() {
        let settings = settings(
            json!({"claude": ["opus", "sonnet"], "codex": null, "agy": [], "cursor": ["grok-4.7"]}),
            json!({"claude": "opus", "codex": "gpt-5.4"}),
        );
        let engines = vec![
            ("claude".to_string(), true, true),
            ("codex".to_string(), true, true),
            ("agy".to_string(), true, true),
            ("cursor".to_string(), false, true),
        ];
        let caps = capabilities_from(&settings, &engines).unwrap();
        let hint = format_task_spawn_capabilities_hint(&caps);
        assert!(hint.contains("claude(default=opus; allowed=[opus,sonnet])"));
        assert!(hint.contains("codex(default=gpt-5.4)"));
        assert!(!hint.contains("agy"), "policy-disabled engine omitted");
        assert!(!hint.contains("cursor"), "unavailable engine omitted");
    }

    #[test]
    fn agy_policy_preserves_exact_variants_defaults_and_disable() {
        let mut settings = settings(
            json!({"agy":["gemini-3.8-flash-high","claude-opus-4-6"]}),
            json!({"agy":"claude-opus-4-6"}),
        );
        assert_eq!(resolve(&settings, "agy", None).unwrap().as_deref(), Some("claude-opus-4-6"));
        assert_eq!(resolve(&settings, "agy", Some("gemini-3.8-flash-high")).unwrap().as_deref(), Some("gemini-3.8-flash-high"));
        assert!(resolve(&settings, "agy", Some("gemini-3.8-flash")).unwrap_err().contains("not allowed"));
        settings.default_models.insert("agy".into(), "outside-policy".into());
        assert_eq!(resolve(&settings, "agy", None).unwrap().as_deref(), Some("gemini-3.8-flash-high"));
        settings.leader_allowed_models.insert("agy".into(), Some(vec![]));
        assert!(resolve(&settings, "agy", None).unwrap_err().contains("disabled for agy"));
        assert!(resolve(&settings, "agy", Some("claude-opus-4-6")).is_err());
        settings.leader_allowed_models.remove("agy");
        assert_eq!(resolve(&settings, "agy", Some("custom-model")).unwrap().as_deref(), Some("custom-model"));
        assert_eq!(resolve(&settings, "agy", None).unwrap().as_deref(), Some("outside-policy"));
        settings.leader_allowed_models.insert("agy".into(), None);
        assert_eq!(resolve(&settings, "agy", Some("custom-model")).unwrap().as_deref(), Some("custom-model"));
    }

    #[test]
    fn response_defaults_match_resolver_and_fail_closed_on_invalid_policy() {
        for (models, app_default) in [
            (json!({}), json!({})),
            (json!({}), json!({"claude":"sonnet"})),
            (json!({"claude":[],"codex":[]}), json!({"claude":"sonnet"})),
            (
                json!({"claude":["sonnet","opus"],"codex":["gpt-first"]}),
                json!({"claude":"opus","codex":"denied"}),
            ),
        ] {
            let settings = settings(models, app_default);
            let response = serde_json::to_value(snapshot(&settings).unwrap()).unwrap();
            for engine in ["claude", "codex", "agy", "cursor"] {
                let expected = resolve(&settings, engine, None).ok().flatten();
                assert_eq!(response[engine]["defaultModel"], json!(expected));
            }
        }
        let invalid = settings(json!({"claude":["valid", ""]}), json!({}));
        assert!(snapshot(&invalid).is_err());
        assert!(resolve(&invalid, "codex", Some("anything")).is_err());
    }
}
