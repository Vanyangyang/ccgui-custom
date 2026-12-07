use super::{run_probe, EngineCatalog, EngineModel};

/// Codex's active model from its own config: `$CODEX_HOME/config.toml`
/// (default ~/.codex). Channel overrides remain scoped to their child process.
pub(super) fn codex_config_model() -> Option<EngineModel> {
    let home = crate::engine::codex_home();
    let content = std::fs::read_to_string(home.join("config.toml")).ok()?;
    parse_codex_config_model(&content)
}

fn parse_codex_config_model(content: &str) -> Option<EngineModel> {
    let config: toml::Value = toml::from_str(content).ok()?;
    let model = config.get("model")?.as_str()?.trim().to_string();
    if model.is_empty() {
        return None;
    }
    Some(EngineModel {
        id: model,
        name: None,
        description: None,
        provider: "codex".to_string(),
        context_window: config
            .get("model_context_window")
            .and_then(toml::Value::as_integer)
            .filter(|window| *window > 0)
            .map(|window| window as u64),
    })
}
/// `codex debug models` → {"models":[{slug,display_name,visibility,
/// context_window,…}]}; `visibility: "list"` marks exactly the entries the
/// interactive picker offers ("hide" = internal/deprecated).
pub(super) async fn run_codex_debug_models(bin: &str) -> Result<EngineCatalog, String> {
    parse_codex_models_json(&run_probe(bin, &["debug", "models"], "debug models").await?)
}

pub(super) fn parse_codex_models_json(stdout: &str) -> Result<EngineCatalog, String> {
    let value: serde_json::Value =
        serde_json::from_str(stdout).map_err(|e| format!("invalid codex models json: {e}"))?;
    let rows = value
        .get("models")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "codex models json has no models array".to_string())?;
    let mut catalog = EngineCatalog::authoritative(Vec::new());
    let mut seen = std::collections::HashSet::new();
    for row in rows {
        if row.get("visibility").and_then(serde_json::Value::as_str) != Some("list") {
            continue;
        }
        let Some(slug) = row.get("slug").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if slug.is_empty() || !seen.insert(slug.to_string()) {
            continue;
        }
        if let Some(tiers) = row["service_tiers"].as_array() {
            let supports = |id| tiers.iter().any(|tier| tier["id"].as_str() == Some(id));
            if supports("priority") {
                catalog.codex_fast_models.push(slug.to_string());
            }
            if supports("ultrafast") {
                catalog.codex_ultrafast_models.push(slug.to_string());
            }
        }
        catalog.models.push(EngineModel {
            id: slug.to_string(),
            name: row
                .get("display_name")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            description: None,
            provider: "codex".to_string(),
            context_window: row
                .get("context_window")
                .and_then(serde_json::Value::as_u64),
        });
    }
    Ok(catalog)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_explicit_one_million_context_from_native_config() {
        let model =
            parse_codex_config_model("model = 'large'\nmodel_context_window = 1000000").unwrap();
        assert_eq!(model.context_window, Some(1_000_000));
        assert_eq!(
            parse_codex_config_model("model = 'default'")
                .unwrap()
                .context_window,
            None
        );
    }

    #[test]
    fn codex_catalog_keeps_only_picker_visible_entries() {
        let stdout = r#"{"models":[
          {"slug":"gpt-6.2-sol","display_name":"GPT-6.2-Sol","visibility":"list","context_window":272000,"service_tiers":[{"id":"priority"},{"id":"ultrafast"}]},
          {"slug":"hidden","visibility":"hide","service_tiers":[{"id":"ultrafast"}]},
          {"slug":"gpt-6.2-astra","display_name":"GPT-6.2-Astra","visibility":"list","service_tiers":[{"id":"priority"}]},
          {"slug":"gpt-6.2-astra","visibility":"list","service_tiers":[{"id":"ultrafast"}]},
          {"slug":"older-model","visibility":"list"}
        ]}"#;
        let catalog = parse_codex_models_json(stdout).unwrap();
        assert_eq!(catalog.codex_fast_models, ["gpt-6.2-sol", "gpt-6.2-astra"]);
        assert_eq!(catalog.codex_ultrafast_models, ["gpt-6.2-sol"]);
        assert_eq!(serde_json::to_value(&catalog).unwrap()["codexFastModels"], serde_json::json!(["gpt-6.2-sol", "gpt-6.2-astra"]));
        assert_eq!(serde_json::to_value(&catalog).unwrap()["codexUltrafastModels"], serde_json::json!(["gpt-6.2-sol"]));
        assert!(catalog.supports_codex_service_tier("gpt-6.2-astra", "priority"));
        assert!(!catalog.supports_codex_service_tier("gpt-6.2-astra", "ultrafast"));
        assert!(!catalog.supports_codex_service_tier("older-model", "priority"));
        let models = catalog.models;
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].id, "gpt-6.2-sol");
        assert_eq!(models[0].name.as_deref(), Some("GPT-6.2-Sol"));
        assert_eq!(models[0].context_window, Some(272_000));
        assert_eq!(models[1].id, "gpt-6.2-astra");
    }
}
