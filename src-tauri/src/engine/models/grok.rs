use super::{alias_table_catalog, promote_default, AliasFields, EngineModel};
use std::collections::HashSet;

pub(super) fn parse_cli_major(output: &str) -> Option<u32> {
    output.lines().find_map(|line| {
        let version = line.trim().strip_prefix("grok ")?.split_whitespace().next()?;
        version.split_once('.')?.0.parse().ok()
    })
}

pub(super) fn parse_live_models(output: &str) -> Result<Vec<EngineModel>, String> {
    if output.lines().any(|line| line.trim() == "You are not authenticated.") {
        return Err("grok_auth_required: Sign in with grok login before refreshing models".into());
    }
    let (header, rows) = output
        .split_once("Available models:")
        .ok_or("Grok Build model catalog is unavailable")?;
    let default = header.lines().find_map(|line| line.trim().strip_prefix("Default model: "));
    let mut seen = HashSet::new();
    let mut models = rows
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            let text = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* "))?;
            let id = text.strip_suffix(" (default)").unwrap_or(text).trim();
            if !id.starts_with(|c: char| c.is_ascii_alphanumeric())
                || !id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:/".contains(c))
                || !seen.insert(id)
            {
                return None;
            }
            Some(EngineModel {
                id: id.to_owned(),
                name: None,
                description: None,
                provider: "grok".to_owned(),
                context_window: None,
            })
        })
        .collect::<Vec<_>>();
    if models.is_empty() {
        return Err("Grok Build model catalog is empty".into());
    }
    promote_default(&mut models, default);
    Ok(models)
}

pub(super) fn merge_live_models(mut models: Vec<EngineModel>, local: Vec<EngineModel>) -> Vec<EngineModel> {
    for entry in local {
        if let Some(listed) = models.iter_mut().find(|model| model.id == entry.id) {
            listed.name = entry.name;
            listed.context_window = entry.context_window;
        } else {
            models.push(entry);
        }
    }
    models
}

/// Grok's local catalog: the `[model."<alias>"]` tables in
/// $GROK_HOME/config.toml — id = alias, which is exactly what `grok -m`
/// resolves and what the CLI's own /model menu lists.
pub(super) fn grok_local_models() -> Vec<EngineModel> {
    let home = crate::engine::engine_home(Some("GROK_HOME"), ".grok");
    let Ok(content) = std::fs::read_to_string(home.join("config.toml")) else {
        return Vec::new();
    };
    parse_grok_config_models(&content)
}

/// `[model."<alias>"]` tables → catalog entries (id = alias, label = the
/// table's `name`, context window from `context_window`). The CLI's current
/// pick — `[models].default`, or the top-level `model` scalar — leads the
/// list; remaining aliases follow sorted. A bare top-level `model` with no
/// tables still yields that single entry. Malformed TOML yields an empty
/// catalog (the frontend falls back to provider-config models).
pub fn parse_grok_config_models(content: &str) -> Vec<EngineModel> {
    const FIELDS: AliasFields = AliasFields {
        name_keys: &["name"],
        context_keys: &["context_window"],
        provider_key: None,
    };
    let Ok(root) = content.parse::<toml::Value>() else {
        return Vec::new();
    };
    let current = root
        .get("models")
        .and_then(|v| v.get("default"))
        .and_then(toml::Value::as_str)
        .or_else(|| root.get("model").and_then(toml::Value::as_str))
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    let mut models = alias_table_catalog(&root, "model", "grok", &FIELDS);
    if models.is_empty() {
        // Scalar `model = "…"` and no tables: that id alone is what runs.
        return current
            .into_iter()
            .map(|id| EngineModel {
                id,
                name: None,
                description: None,
                provider: "grok".to_string(),
                context_window: None,
            })
            .collect();
    }
    promote_default(&mut models, current.as_deref());
    models
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_grok_build_versions_without_matching_legacy_cursor() {
        assert_eq!(parse_cli_major("grok 2.0.5 (d7d7ffad0170, public 1.0.96) [unified]"), Some(2));
        assert_eq!(parse_cli_major("grok 1.0.96 (d7d7ffad0170)"), Some(1));
        assert_eq!(parse_cli_major("2026.11.22-e9042b2"), None);
    }

    #[test]
    fn signed_in_catalog_preserves_selectors_and_the_cli_default() {
        let models = parse_live_models(concat!(
            "You are logged in with cursor.com.\r\n\r\nDefault model: grok-4.6\r\n",
            "\r\nAvailable models:\r\n  - default\r\n  - grok-4.7\r\n",
            "  * grok-4.6 (default)\r\n  - composer-2.5\r\n  - claude-opus-5-5\r\n",
            "  - grok-4.7\r\n  - not a model selector\r\n"
        )).unwrap();
        let ids = models.iter().map(|model| model.id.as_str()).collect::<Vec<_>>();
        assert_eq!(ids, ["grok-4.6", "default", "grok-4.7", "composer-2.5", "claude-opus-5-5"]);
    }

    #[test]
    fn unauthenticated_fallback_model_does_not_become_the_catalog() {
        let output = "You are not authenticated.\n\nDefault model: grok-4.6\n\nAvailable models:\n  * grok-4.6 (default)\n";
        assert!(parse_live_models(output).unwrap_err().starts_with("grok_auth_required:"));
        assert!(parse_live_models("Available models:\n").is_err());
    }

    #[test]
    fn grok_config_models_default_first_then_sorted() {
        let toml = "\
[models]
default = \"grok-4.6\"

[model.\"grok-4.5\"]
name = \"Grok 4.5\"
context_window = 131072

[model.\"grok-4.6\"]
name = \"Grok 4.6\"
api_backend = \"responses\"
context_window = 200000
";
        let models = parse_grok_config_models(toml);
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["grok-4.6", "grok-4.5"]);
        assert_eq!(models[0].name.as_deref(), Some("Grok 4.6"));
        assert_eq!(models[0].context_window, Some(200_000));
        assert_eq!(models[1].context_window, Some(131_072));
    }

    #[test]
    fn grok_config_models_scalar_model_is_single_entry() {
        // No [model.*] tables: the top-level scalar is all the CLI can run.
        let models = parse_grok_config_models("model = \"grok-4.6\"\n");
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "grok-4.6");
        assert!(parse_grok_config_models("not [valid").is_empty());
        assert!(parse_grok_config_models("[session]\n").is_empty());
    }

    #[test]
    fn grok_config_models_name_matching_alias_is_dropped() {
        let toml = "\
[model.\"grok-4.6\"]
name = \"grok-4.6\"
";
        let models = parse_grok_config_models(toml);
        assert_eq!(models.len(), 1);
        // name identical to the alias carries no information — dropped.
        assert_eq!(models[0].name, None);
    }
}
