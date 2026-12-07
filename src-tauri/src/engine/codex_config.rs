//! Unified fail-closed parser for Codex `config/read` responses.
use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::engine) enum FeatureState {
    Disabled,
    Enabled,
    Unknown,
}

#[derive(Clone, Copy, Debug)]
pub(in crate::engine) struct CodexConfig<'a>(&'a Value);

impl<'a> CodexConfig<'a> {
    pub(in crate::engine) fn from_read_response(
        response: &'a Value,
        missing_error: &str,
    ) -> Result<Self, String> {
        let config = response
            .get("config")
            .filter(|value| value.is_object())
            .ok_or_else(|| missing_error.to_string())?;
        Ok(Self(config))
    }

    pub(in crate::engine) fn feature_state(&self, feature: &str) -> FeatureState {
        let Some(setting) = self
            .0
            .get("features")
            .and_then(Value::as_object)
            .and_then(|features| features.get(feature))
        else {
            return FeatureState::Unknown;
        };
        match setting {
            Value::Bool(false) => FeatureState::Disabled,
            Value::Bool(true) => FeatureState::Enabled,
            Value::Object(table) => match table.get("enabled") {
                Some(Value::Bool(false)) => FeatureState::Disabled,
                Some(Value::Bool(true)) => FeatureState::Enabled,
                _ => FeatureState::Unknown,
            },
            _ => FeatureState::Unknown,
        }
    }

    pub(in crate::engine) fn is_feature_disabled(&self, feature: &str) -> bool {
        self.feature_state(feature) == FeatureState::Disabled
    }

    pub(in crate::engine) fn require_features_disabled(
        &self,
        features: &[&str],
        error: impl Fn(&str) -> String,
    ) -> Result<(), String> {
        for &feature in features {
            if !self.is_feature_disabled(feature) {
                return Err(error(feature));
            }
        }
        Ok(())
    }

    pub(in crate::engine) fn require_settings(
        &self,
        expected: &[(&str, Value)],
        error: impl Fn(&str) -> String,
    ) -> Result<(), String> {
        for (key, value) in expected {
            if self.0.get(*key) != Some(value) {
                return Err(error(key));
            }
        }
        Ok(())
    }

    pub(in crate::engine) fn mcp_servers_raw(&self) -> Option<&'a Value> {
        self.0.get("mcp_servers")
    }

    pub(in crate::engine) fn mcp_servers_object(&self) -> Option<&'a Map<String, Value>> {
        self.mcp_servers_raw().and_then(Value::as_object)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn from_read_response_requires_config_object() {
        for invalid in [
            json!({}),
            json!({"config": null}),
            json!({"config": []}),
            json!({"config": false}),
            json!({"config": "invalid"}),
            json!(null),
            json!([]),
        ] {
            let err = CodexConfig::from_read_response(&invalid, "missing config").unwrap_err();
            assert_eq!(err, "missing config");
        }
        let valid = json!({"config": {}});
        assert!(CodexConfig::from_read_response(&valid, "missing config").is_ok());
    }

    #[test]
    fn feature_state_handles_bool_table_and_fails_closed_on_unknown() {
        let response = json!({
            "config": {
                "features": {
                    "bool_false": false,
                    "bool_true": true,
                    "table_false": {
                        "enabled": false,
                        "direct_only_tool_namespaces": ["example"]
                    },
                    "table_true": {
                        "enabled": true
                    },
                    "empty_table": {},
                    "null_enabled": {"enabled": null},
                    "string_enabled": {"enabled": "false"},
                    "int_enabled": {"enabled": 0},
                    "null_value": null,
                    "array_value": [],
                    "string_value": "false"
                }
            }
        });
        let config = CodexConfig::from_read_response(&response, "missing").unwrap();

        assert_eq!(config.feature_state("bool_false"), FeatureState::Disabled);
        assert!(config.is_feature_disabled("bool_false"));

        assert_eq!(config.feature_state("bool_true"), FeatureState::Enabled);
        assert!(!config.is_feature_disabled("bool_true"));

        assert_eq!(config.feature_state("table_false"), FeatureState::Disabled);
        assert!(config.is_feature_disabled("table_false"));

        assert_eq!(config.feature_state("table_true"), FeatureState::Enabled);
        assert!(!config.is_feature_disabled("table_true"));

        for unknown in [
            "empty_table",
            "null_enabled",
            "string_enabled",
            "int_enabled",
            "null_value",
            "array_value",
            "string_value",
            "missing_key",
        ] {
            assert_eq!(
                config.feature_state(unknown),
                FeatureState::Unknown,
                "{unknown}"
            );
            assert!(!config.is_feature_disabled(unknown), "{unknown}");
        }

        let no_features = json!({"config": {}});
        let no_features_cfg = CodexConfig::from_read_response(&no_features, "missing").unwrap();
        assert_eq!(
            no_features_cfg.feature_state("code_mode"),
            FeatureState::Unknown
        );
        assert!(!no_features_cfg.is_feature_disabled("code_mode"));

        let non_object_features = json!({"config": {"features": []}});
        let non_object_cfg =
            CodexConfig::from_read_response(&non_object_features, "missing").unwrap();
        assert_eq!(
            non_object_cfg.feature_state("code_mode"),
            FeatureState::Unknown
        );
    }

    #[test]
    fn require_features_disabled_reports_first_unverified_feature() {
        let response = json!({
            "config": {
                "features": {
                    "a": false,
                    "b": {"enabled": false, "direct_only_tool_namespaces": ["example"]},
                    "c": {"enabled": true}
                }
            }
        });
        let config = CodexConfig::from_read_response(&response, "missing").unwrap();
        assert!(config
            .require_features_disabled(&["a", "b"], |f| format!("bad:{f}"))
            .is_ok());
        assert_eq!(
            config.require_features_disabled(&["a", "b", "c"], |f| format!("bad:{f}")),
            Err("bad:c".into())
        );
        assert_eq!(
            config.require_features_disabled(&["a", "missing"], |f| format!("bad:{f}")),
            Err("bad:missing".into())
        );
    }

    #[test]
    fn require_settings_checks_exact_values_and_reports_mismatch() {
        let response = json!({
            "config": {
                "notify": [],
                "approval_policy": "never",
                "sandbox_mode": "read-only",
                "allow_login_shell": false
            }
        });
        let config = CodexConfig::from_read_response(&response, "missing").unwrap();

        assert!(config
            .require_settings(
                &[
                    ("notify", json!([])),
                    ("approval_policy", json!("never")),
                    ("sandbox_mode", json!("read-only")),
                    ("allow_login_shell", json!(false)),
                ],
                |k| format!("mismatch:{k}"),
            )
            .is_ok());

        assert_eq!(
            config.require_settings(
                &[
                    ("notify", json!([])),
                    ("sandbox_mode", json!("workspace-write")),
                ],
                |k| format!("mismatch:{k}"),
            ),
            Err("mismatch:sandbox_mode".into())
        );

        assert_eq!(
            config.require_settings(&[("web_search", json!("disabled"))], |k| {
                format!("mismatch:{k}")
            }),
            Err("mismatch:web_search".into())
        );
    }

    #[test]
    fn mcp_servers_accessors_preserve_raw_and_object_views() {
        let missing = json!({"config": {}});
        let cfg = CodexConfig::from_read_response(&missing, "missing").unwrap();
        assert!(cfg.mcp_servers_raw().is_none());
        assert!(cfg.mcp_servers_object().is_none());

        let null_servers = json!({"config": {"mcp_servers": null}});
        let cfg = CodexConfig::from_read_response(&null_servers, "missing").unwrap();
        assert_eq!(cfg.mcp_servers_raw(), Some(&Value::Null));
        assert!(cfg.mcp_servers_object().is_none());

        let object_servers = json!({"config": {"mcp_servers": {"ccgui": {"enabled": true}}}});
        let cfg = CodexConfig::from_read_response(&object_servers, "missing").unwrap();
        assert!(cfg.mcp_servers_raw().is_some());
        assert!(cfg
            .mcp_servers_object()
            .is_some_and(|servers| servers.contains_key("ccgui")));
    }
}
