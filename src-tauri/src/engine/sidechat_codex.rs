//! Sidechat-only Codex process configuration. Never writes native config files.
use crate::engine::codex_config::CodexConfig;
use serde_json::{json, Value};
use tokio::process::Command;

const DISABLED_FEATURES: &[&str] = &[
    "apps",
    "plugins",
    "remote_plugin",
    "hooks",
    "shell_tool",
    "code_mode",
    "code_mode_only",
    "code_mode_host",
    "code_mode_prewarm",
    "multi_agent",
    "multi_agent_v2",
    "browser_use",
    "computer_use",
    "in_app_browser",
    "in_app_local_automation",
    "memories",
    "skill_mcp_dependency_install",
    "tool_suggest",
    "recommended_plugins",
    "workspace_dependencies",
    "image_generation",
    "artifact",
    "remote_control",
    "standalone_web_search",
];

pub(super) fn configure(command: &mut Command) {
    for name in DISABLED_FEATURES {
        command.args(["-c", &format!("features.{name}=false")]);
    }
    for value in [
        "notify=[]",
        "allow_login_shell=false",
        "sandbox_mode=\"read-only\"",
        "approval_policy=\"never\"",
        "web_search=\"disabled\"",
    ] {
        command.args(["-c", value]);
    }
}

pub(super) fn disable_mcp(command: &mut Command, response: &Value) -> Result<(), String> {
    let config =
        CodexConfig::from_read_response(response, "Missing Codex sidechat configuration")?;
    if let Some(servers) = config.mcp_servers_raw().filter(|v| !v.is_null()) {
        for name in servers
            .as_object()
            .ok_or("Invalid Codex MCP configuration")?
            .keys()
        {
            // Codex CLI dotted overrides do not unquote TOML key segments.
            // Reject ambiguous names rather than targeting a different key.
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Err("Codex Sidechat cannot safely disable an MCP server with this configuration key".into());
            }
            command.args(["-c", &format!("mcp_servers.{name}.enabled=false")]);
        }
    }
    Ok(())
}

pub(super) fn validate_config(response: &Value) -> Result<(), String> {
    let config =
        CodexConfig::from_read_response(response, "Missing Codex sidechat configuration")?;
    config.require_features_disabled(DISABLED_FEATURES, |feature| {
        format!("Codex Sidechat cannot verify features.{feature}=false")
    })?;
    config.require_settings(
        &[
            ("notify", json!([])),
            ("allow_login_shell", json!(false)),
            ("sandbox_mode", json!("read-only")),
            ("approval_policy", json!("never")),
            ("web_search", json!("disabled")),
        ],
        |key| format!("Codex Sidechat cannot verify {key}"),
    )?;
    if let Some(servers) = config.mcp_servers_raw().filter(|v| !v.is_null()) {
        if servers
            .as_object()
            .ok_or("Invalid Codex MCP configuration")?
            .values()
            .any(|server| server.get("enabled") != Some(&json!(false)))
        {
            return Err("Codex Sidechat refuses an enabled MCP server".into());
        }
    }
    Ok(())
}

pub(super) fn validate_thread(response: &Value) -> Result<(), String> {
    if response.get("approvalPolicy") != Some(&json!("never"))
        || response.pointer("/sandbox/type") != Some(&json!("readOnly"))
        || response.pointer("/sandbox/networkAccess") != Some(&json!(false))
    {
        return Err(
            "Codex Sidechat did not activate a read-only sandbox without network access".into(),
        );
    }
    Ok(())
}

pub(super) fn validate_forked_read_only_thread(response: &Value) -> Result<(), String> {
    if response.get("approvalPolicy") != Some(&json!("on-request"))
        || response.pointer("/sandbox/type") != Some(&json!("readOnly"))
        || response.pointer("/sandbox/networkAccess") != Some(&json!(false))
    {
        return Err(
            "Codex Sidechat did not activate a read-only sandbox without network access".into(),
        );
    }
    Ok(())
}

pub(super) fn apply_thread_read_only(params: &mut Value) {
    params["sandbox"] = json!("read-only");
    params["approvalPolicy"] = json!("never");
}

pub(super) fn apply_turn_read_only(params: &mut Value) {
    params["approvalPolicy"] = json!("never");
    params["sandboxPolicy"] = json!({"type":"readOnly","networkAccess":false});
}

/// Forked read-only Codex runs keep the parent's features and MCP definitions
/// intact for prompt-cache prefix parity, while enforcing an OS read-only
/// sandbox without network access and `on-request` approvals (declined in
/// `codex_app` because `auto_review` is disabled).
pub(super) fn apply_forked_thread_read_only(params: &mut Value) {
    params["sandbox"] = json!("read-only");
    params["approvalPolicy"] = json!("on-request");
}

pub(super) fn apply_forked_turn_read_only(params: &mut Value) {
    params["approvalPolicy"] = json!("on-request");
    params["sandboxPolicy"] = json!({"type":"readOnly","networkAccess":false});
}

pub(super) fn fork_params(parent_id: &str, ephemeral: bool) -> Value {
    // The fork retains its context; only the reply omits the copied history.
    // Returning every old turn in one JSON line can exceed the reader's cap.
    let mut params = json!({"threadId": parent_id, "excludeTurns": true});
    // Native forks reject deferGoalContinuation with ephemeral threads,
    // which cannot store goals. Persistent branches still need deferral
    // until the inherited goal is cleared before the first side turn.
    if ephemeral {
        params["ephemeral"] = json!(true);
    } else {
        params["deferGoalContinuation"] = json!(true);
    }
    params
}

pub(super) fn requires_goal_clear(response: &Value, ephemeral: bool) -> Result<bool, String> {
    if response.pointer("/thread/ephemeral") != Some(&json!(ephemeral)) {
        return Err("Codex did not create the requested Sidechat persistence mode".into());
    }
    // Native goal RPCs reject ephemeral threads, which cannot store goals.
    Ok(!ephemeral)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_only_overlays_replace_previous_execution_permissions_on_resume() {
        let mut thread = json!({"threadId":"owned-side-session","sandbox":"danger-full-access","approvalPolicy":"on-request"});
        apply_thread_read_only(&mut thread);
        assert_eq!(thread, json!({"threadId":"owned-side-session","sandbox":"read-only","approvalPolicy":"never"}));
        let mut turn = json!({"threadId":"owned-side-session","sandboxPolicy":{"type":"dangerFullAccess"},"approvalPolicy":"on-request"});
        apply_turn_read_only(&mut turn);
        assert_eq!(turn["sandboxPolicy"], json!({"type":"readOnly","networkAccess":false}));
        assert_eq!(turn["approvalPolicy"], "never");
        assert_eq!(turn["threadId"], "owned-side-session");

        let mut forked_thread = json!({"threadId":"parent-session","sandbox":"danger-full-access","approvalPolicy":"never"});
        apply_forked_thread_read_only(&mut forked_thread);
        assert_eq!(forked_thread["sandbox"], "read-only");
        assert_eq!(forked_thread["approvalPolicy"], "on-request");
        let mut forked_turn = json!({"threadId":"forked-session"});
        apply_forked_turn_read_only(&mut forked_turn);
        assert_eq!(forked_turn["sandboxPolicy"], json!({"type":"readOnly","networkAccess":false}));
        assert_eq!(forked_turn["approvalPolicy"], "on-request");
        assert!(validate_forked_read_only_thread(
            &json!({"approvalPolicy":"on-request","sandbox":{"type":"readOnly","networkAccess":false}})
        ).is_ok());
        assert!(validate_forked_read_only_thread(
            &json!({"approvalPolicy":"never","sandbox":{"type":"readOnly","networkAccess":false}})
        ).is_err());
        assert!(validate_forked_read_only_thread(
            &json!({"approvalPolicy":"on-request","sandbox":{"type":"workspaceWrite","networkAccess":false}})
        ).is_err());
    }
    fn config() -> Value {
        let mut features = serde_json::Map::new();
        for name in DISABLED_FEATURES {
            features.insert((*name).into(), json!(false));
        }
        json!({"config":{"features":features,"notify":[],"allow_login_shell":false,
            "sandbox_mode":"read-only","approval_policy":"never","web_search":"disabled",
            "mcp_servers":{"one":{"enabled":false}}}})
    }
    #[test]
    fn rejects_missing_or_enabled_capabilities() {
        let mut value = config();
        assert!(validate_config(&value).is_ok());
        value["config"]["features"]["code_mode"] =
            json!({"enabled":false,"direct_only_tool_namespaces":["example"]});
        assert!(validate_config(&value).is_ok());
        value["config"]["mcp_servers"]["one"]["enabled"] = json!(true);
        assert!(validate_config(&value).is_err());
        value = config();
        value["config"]["features"]["shell_tool"] = Value::Null;
        assert!(validate_config(&value).is_err());
        assert!(validate_config(&json!({})).is_err());
    }
    #[test]
    fn handles_object_feature_shapes_and_fails_closed() {
        let mut value = config();
        value["config"]["features"]["hooks"] = json!({"enabled":false});
        value["config"]["features"]["shell_tool"] = json!({"enabled":false,"profile":"off"});
        assert!(validate_config(&value).is_ok());
        for feature in ["code_mode", "hooks", "shell_tool"] {
            for invalid in [json!({"enabled":true}), json!({})] {
                let mut value = config();
                value["config"]["features"][feature] = invalid;
                assert!(validate_config(&value).is_err(), "{feature}");
            }
        }
    }
    #[test]
    fn validates_mcp_names_and_rejects_weaker_sandbox() {
        let mut command = Command::new("codex");
        assert!(disable_mcp(&mut command, &json!({"config":{"mcp_servers":{"a.b":{}}}})).is_err());
        disable_mcp(&mut command, &json!({"config":{"mcp_servers":{"a-b":{}}}})).unwrap();
        assert!(command
            .as_std()
            .get_args()
            .any(|arg| arg == "mcp_servers.a-b.enabled=false"));
        assert!(validate_thread(
            &json!({"approvalPolicy":"never","sandbox":{"type":"readOnly","networkAccess":false}})
        )
        .is_ok());
        assert!(validate_thread(
            &json!({"approvalPolicy":"never","sandbox":{"type":"readOnly","networkAccess":true}})
        )
        .is_err());
    }

    #[test]
    fn btw_fork_does_not_defer_goal_continuation() {
        let params = fork_params("parent", true);
        assert_eq!(params["threadId"], "parent");
        assert_eq!(params["ephemeral"], true);
        assert!(params.get("deferGoalContinuation").is_none());
    }

    #[test]
    fn persistent_sidechat_fork_defers_inherited_goals() {
        let params = fork_params("parent", false);
        assert_eq!(params["threadId"], "parent");
        assert_eq!(params["deferGoalContinuation"], true);
        assert!(params.get("ephemeral").is_none());
    }

    #[test]
    fn sidechat_persistence_selects_the_supported_goal_isolation_path() {
        assert!(!requires_goal_clear(&json!({"thread":{"ephemeral":true}}), true).unwrap());
        assert!(requires_goal_clear(&json!({"thread":{"ephemeral":false}}), false).unwrap());
        assert!(requires_goal_clear(&json!({"thread":{"ephemeral":false}}), true).is_err());
        assert!(requires_goal_clear(&json!({"thread":{"ephemeral":true}}), false).is_err());
        assert!(requires_goal_clear(&json!({"thread":{}}), true).is_err());
    }
}
