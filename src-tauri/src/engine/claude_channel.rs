//! Claude applies settings.json env after inheriting the process environment.
//! A private --settings overlay makes a selected channel win at that same layer.

use super::{BuiltCommand, SendRequest};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;

// 自定义渠道用空值盖住用户 settings.json 里的同名键，避免订阅令牌跟着
// 第三方 BASE_URL 发出去。这里只清空，不写入令牌。原生渠道不走这份覆盖，
// 官方 claude 继续读它自己的登录。
const ROUTING_KEYS: &[&str] = &[
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_MODEL",
    "ANTHROPIC_DEFAULT_OPUS_MODEL",
    "ANTHROPIC_DEFAULT_SONNET_MODEL",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    "ANTHROPIC_DEFAULT_FABLE_MODEL",
    "ANTHROPIC_SMALL_FAST_MODEL",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR",
    "CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR",
];

/// Mutating, execution, subagent, network and MCP tool patterns forced to go
/// through `--permission-prompt-tool stdio` (`can_use_tool`) on forked
/// read-only Claude `/btw` and `/sidechat` runs.
///
/// Using `permissions.ask` (evaluated before `permissions.allow` in Claude Code)
/// overrides any user-configured allow rules without removing tools from the
/// Anthropic API `tools` schema array, preserving a 100% identical prompt cache
/// prefix with the parent conversation.
pub(super) const READ_ONLY_ASK_TOOLS: &[&str] = &[
    "Bash",
    "PowerShell",
    "Edit",
    "Write",
    "MultiEdit",
    "NotebookEdit",
    "Agent",
    "Task",
    "Workflow",
    "RunWorkflow",
    "WebFetch",
    "WebSearch",
    "Skill",
    "SlashCommand",
    "AskUserQuestion",
    "EnterPlanMode",
    "ExitPlanMode",
    "EnterWorktree",
    "ExitWorktree",
    "CronCreate",
    "CronDelete",
    "ScheduleWakeup",
    "SendMessage",
    "Monitor",
    "RemoteTrigger",
    "mcp__*",
];

/// Merge `permissions.ask` into the single `--settings` overlay for a forked
/// read-only Claude run, preserving the parent's `ultracode`, hooks, and
/// channel configuration so the LLM prompt cache prefix stays identical.
pub(super) fn apply_fork_read_only_settings(
    built: &mut BuiltCommand,
    claude_ultracode: Option<bool>,
) -> Result<(), String> {
    let ask = Value::Array(
        READ_ONLY_ASK_TOOLS
            .iter()
            .map(|tool| Value::String((*tool).to_string()))
            .collect(),
    );
    let args: Vec<_> = built
        .command
        .as_std()
        .get_args()
        .map(|a| a.to_os_string())
        .collect();
    let overlays: Vec<_> = args
        .windows(2)
        .filter(|pair| pair[0] == "--settings")
        .map(|pair| pair[1].clone())
        .collect();
    if overlays.is_empty() {
        let mut settings = Map::new();
        if let Some(enabled) = claude_ultracode {
            settings.insert("ultracode".into(), Value::Bool(enabled));
            if !enabled {
                settings.insert("workflowKeywordTriggerEnabled".into(), Value::Bool(false));
            }
        }
        settings.insert(
            "permissions".into(),
            serde_json::json!({ "ask": ask }),
        );
        built
            .command
            .args(["--settings", &Value::Object(settings).to_string()]);
        return Ok(());
    }
    if overlays.len() != 1 {
        return Err("Forked read-only Claude requires one host settings overlay".into());
    }
    let path = std::path::PathBuf::from(&overlays[0]);
    if !built.cleanup_files.contains(&path) {
        return Err("Forked read-only Claude refuses a non-host settings overlay".into());
    }
    let mut value: Value = serde_json::from_slice(
        &std::fs::read(&path).map_err(|_| "Cannot read host settings overlay")?,
    )
    .map_err(|_| "Invalid host settings overlay")?;
    let object = value
        .as_object_mut()
        .ok_or("Invalid host settings overlay")?;
    let permissions = object
        .entry("permissions".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let perm_obj = permissions
        .as_object_mut()
        .ok_or("Invalid host settings overlay permissions")?;
    perm_obj.insert("ask".into(), ask);
    std::fs::write(
        &path,
        serde_json::to_vec(&value).map_err(|_| "Cannot serialize host settings overlay")?,
    )
    .map_err(|_| "Cannot update host settings overlay")?;
    Ok(())
}

/// Merge restrictions into the single overlay we own, never into a user's
/// settings file and never by appending a second ambiguous --settings flag.
pub(super) fn restrict_read_only(built: &mut BuiltCommand) -> Result<(), String> {
    let args: Vec<_> = built.command.as_std().get_args().map(|a| a.to_os_string()).collect();
    let overlays: Vec<_> = args.windows(2).filter(|pair| pair[0] == "--settings").map(|pair| pair[1].clone()).collect();
    if overlays.is_empty() {
        built.command.args([
            "--settings",
            "{\"disableAllHooks\":true,\"apiKeyHelper\":\"\",\"ultracode\":false,\"workflowKeywordTriggerEnabled\":false}",
        ]);
        return Ok(());
    }
    if overlays.len() != 1 { return Err("Read-only Claude requires one host settings overlay".into()); }
    let path = std::path::PathBuf::from(&overlays[0]);
    if !built.cleanup_files.contains(&path) { return Err("Read-only Claude refuses a non-host settings overlay".into()); }
    let mut value: Value = serde_json::from_slice(&std::fs::read(&path).map_err(|_| "Cannot read host settings overlay")?)
        .map_err(|_| "Invalid host settings overlay")?;
    let object = value.as_object_mut().ok_or("Invalid host settings overlay")?;
    object.insert("disableAllHooks".into(), Value::Bool(true));
    object.insert("apiKeyHelper".into(), Value::String(String::new()));
    object.insert("ultracode".into(), Value::Bool(false));
    object.insert("workflowKeywordTriggerEnabled".into(), Value::Bool(false));
    std::fs::write(&path, serde_json::to_vec(&value).map_err(|_| "Cannot serialize host settings overlay")?)
        .map_err(|_| "Cannot restrict host settings overlay")?;
    Ok(())
}

pub(super) fn resolve_model(
    selected: Option<&str>,
    provider: Option<&Value>,
    env: &HashMap<String, String>,
) -> Option<String> {
    let Some(provider) = provider else {
        return selected.map(super::models::resolve_claude_launch_model);
    };
    let configured = env
        .get("ANTHROPIC_MODEL")
        .map(String::as_str)
        .or_else(|| {
            provider
                .pointer("/settingsConfig/model")
                .and_then(Value::as_str)
        })
        .filter(|model| !model.trim().is_empty());
    // "default" (or no selection) means the channel's own default. With no
    // configured channel model there is nothing to pass: no --model flag is
    // emitted and stage() masks the native settings.json model key instead.
    let selected = match selected.filter(|s| !s.trim().is_empty()) {
        None | Some("default") => configured?,
        Some(s) => s,
    };
    let wants_1m = selected.ends_with("[1m]");
    let raw = selected.strip_suffix("[1m]").unwrap_or(selected);
    let resolved = match raw {
        "opus" | "sonnet" | "haiku" | "fable" => env
            .get(&format!("ANTHROPIC_DEFAULT_{}_MODEL", raw.to_uppercase()))
            .map(String::as_str)
            .unwrap_or(raw),
        _ => raw,
    };
    Some(if wants_1m && !resolved.ends_with("[1m]") {
        format!("{resolved}[1m]")
    } else {
        resolved.to_string()
    })
}

pub(super) fn apply(
    built: &mut BuiltCommand,
    provider: &Value,
    env: &HashMap<String, String>,
    req: &SendRequest,
) -> Result<(), String> {
    apply_in(built, provider, env, req, &crate::paths::app_home().join("claude-staging"))
}

fn apply_in(
    built: &mut BuiltCommand,
    provider: &Value,
    env: &HashMap<String, String>,
    req: &SendRequest,
    directory: &Path,
) -> Result<(), String> {
    let mut extra = Map::new();
    let mut overlay_env = env.clone();
    if let Some(effort) = req.effort.as_deref() {
        let effort = super::claude::normalize_effort(effort)?;
        // A channel can define this env key too. The selected effort must
        // agree with --effort in both the process and the settings overlay.
        overlay_env.insert("CLAUDE_CODE_EFFORT_LEVEL".into(), effort.into());
        built.command.env("CLAUDE_CODE_EFFORT_LEVEL", effort);
    }
    if let Some(enabled) = req.claude_ultracode {
        extra.insert("ultracode".into(), Value::Bool(enabled));
        if !enabled {
            extra.insert("workflowKeywordTriggerEnabled".into(), Value::Bool(false));
        } else if req.role_policy.is_none()
            && req.allowed_tools.is_none()
            && super::Engine::resolve_permission(
                &super::claude::ClaudeEngine::new(),
                req.permission.as_deref(),
            ) == "auto"
            && !built.command.as_std().get_args().any(|arg| arg == "Workflow")
        {
            // Custom-channel launches clear build_req.claude_ultracode so only
            // this staged overlay passes --settings; pre-approve Workflow here
            // in auto mode to match native runs.
            built.command.args(["--allowedTools", "Workflow"]);
        }
    }
    stage_with(
        built, provider, &overlay_env, req.model.as_deref(),
        directory, &extra,
    )
}

/// settingsConfig keys a channel may keep in the staged overlay. Everything
/// else is dropped: `hooks` and `apiKeyHelper` are shell commands the CLI
/// executes and `permissions` rewrites the tool policy, so a pasted or
/// imported channel config must not smuggle them into a send. Channel env
/// travels separately through `channel_env`, which filters loader/hook keys
/// (see provider_files).
const PASSTHROUGH_SETTINGS_KEYS: &[&str] = &["model", "alwaysThinkingEnabled"];

/// Channel overlay for a host side call (engine::side_call): the same staged
/// file as a send, plus host-owned keys such as `disableAllHooks`. The CLI
/// takes a single --settings, so these keys must ride the channel's file.
pub(super) fn apply_side_call(
    built: &mut BuiltCommand,
    provider: &Value,
    env: &HashMap<String, String>,
    model: Option<&str>,
    extra: &Map<String, Value>,
) -> Result<(), String> {
    stage_with(
        built,
        provider,
        env,
        model,
        &crate::paths::app_home().join("claude-staging"),
        extra,
    )
}

#[cfg(test)]
fn stage(
    built: &mut BuiltCommand,
    provider: &Value,
    env: &HashMap<String, String>,
    model: Option<&str>,
    directory: &Path,
) -> Result<(), String> {
    stage_with(built, provider, env, model, directory, &Map::new())
}

fn stage_with(
    built: &mut BuiltCommand,
    provider: &Value,
    env: &HashMap<String, String>,
    model: Option<&str>,
    directory: &Path,
    extra: &Map<String, Value>,
) -> Result<(), String> {
    let mut settings = Map::new();
    if let Some(source) = provider.get("settingsConfig").and_then(Value::as_object) {
        for &key in PASSTHROUGH_SETTINGS_KEYS {
            if let Some(value) = source.get(key) {
                settings.insert(key.to_string(), value.clone());
            }
        }
    }
    // Empty values mask native routing/auth settings, while unrelated native
    // hooks, permissions and managed settings retain the CLI's own precedence.
    let mut overlay: Map<String, Value> = ROUTING_KEYS
        .iter()
        .map(|key| (key.to_string(), Value::String(String::new())))
        .collect();
    overlay.extend(
        env.iter()
            .map(|(key, value)| (key.clone(), Value::String(value.clone()))),
    );
    settings.insert("env".into(), Value::Object(overlay));
    // An explicit model rides the overlay; without one, "default" (the CLI's
    // own alias) masks any native settings.json model so the isolated channel
    // never inherits the native account's model. No --model flag is passed in
    // that case — resolve_model returns None (see prepare_launch).
    settings.insert(
        "model".into(),
        Value::String(
            model
                .filter(|m| !m.trim().is_empty())
                .unwrap_or("default")
                .to_string(),
        ),
    );
    // Mask any native apiKeyHelper (a shell command the CLI runs) so channel
    // auth wins; the channel's own helper is dropped by the whitelist above.
    settings.insert("apiKeyHelper".into(), Value::String(String::new()));
    for (key, value) in extra {
        settings.insert(key.clone(), value.clone());
    }
    let content =
        serde_json::to_vec(&settings).map_err(|_| "Cannot serialize Claude channel settings")?;
    std::fs::create_dir_all(directory)
        .map_err(|e| format!("create Claude staging directory: {e}"))?;
    let path = directory.join(format!("channel-{}.json", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&path)
        .map_err(|e| format!("create private Claude settings: {e}"))?;
    built.cleanup_files.push(path.clone());
    file.write_all(&content)
        .map_err(|e| format!("write private Claude settings: {e}"))?;
    built.command.arg("--settings").arg(path);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn built() -> BuiltCommand {
        BuiltCommand {
            command: tokio::process::Command::new("claude"),
            stdin_payload: None,
            keep_stdin_open: false,
            cleanup_files: Vec::new(),
            mcp_restore: None,
            preassigned_session_id: None,
        }
    }

    #[test]
    fn read_only_restrictions_merge_into_one_owned_overlay_for_both_channels() {
        let mut official = built();
        restrict_read_only(&mut official).unwrap();
        let args: Vec<_> = official.command.as_std().get_args().collect();
        assert_eq!(args.iter().filter(|arg| **arg == "--settings").count(), 1);
        let value: Value = serde_json::from_str(&args[1].to_string_lossy()).unwrap();
        assert_eq!(value["disableAllHooks"], true);
        assert_eq!(value["apiKeyHelper"], "");
        assert_eq!(value["ultracode"], false);
        assert_eq!(value["workflowKeywordTriggerEnabled"], false);

        let directory = std::env::temp_dir().join(format!("ccgui-readonly-overlay-{}", uuid::Uuid::new_v4()));
        let mut custom = built();
        let env = HashMap::from([("ANTHROPIC_BASE_URL".into(), "https://channel.invalid".into())]);
        stage_with(&mut custom, &serde_json::json!({}), &env, Some("chosen-model"), &directory, &Map::new()).unwrap();
        restrict_read_only(&mut custom).unwrap();
        assert_eq!(custom.command.as_std().get_args().filter(|arg| *arg == "--settings").count(), 1);
        let value: Value = serde_json::from_slice(&std::fs::read(&custom.cleanup_files[0]).unwrap()).unwrap();
        assert_eq!(value["disableAllHooks"], true);
        assert_eq!(value["apiKeyHelper"], "");
        assert_eq!(value["ultracode"], false);
        assert_eq!(value["workflowKeywordTriggerEnabled"], false);
        assert_eq!(value["model"], "chosen-model");
        assert_eq!(value["env"]["ANTHROPIC_BASE_URL"], "https://channel.invalid");
        super::super::cleanup_staged_files(&custom.cleanup_files);
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn fork_read_only_settings_preserve_ultracode_and_hooks_with_ask_rules() {
        let mut official = built();
        apply_fork_read_only_settings(&mut official, Some(true)).unwrap();
        let args: Vec<_> = official.command.as_std().get_args().collect();
        assert_eq!(args.iter().filter(|arg| **arg == "--settings").count(), 1);
        let value: Value = serde_json::from_str(&args[1].to_string_lossy()).unwrap();
        assert_eq!(value["ultracode"], true);
        assert!(value.get("disableAllHooks").is_none());
        assert!(value.get("apiKeyHelper").is_none());
        let ask = value["permissions"]["ask"].as_array().unwrap();
        assert!(ask.contains(&Value::String("Bash".into())));
        assert!(ask.contains(&Value::String("Edit".into())));
        assert!(ask.contains(&Value::String("mcp__*".into())));

        let directory = std::env::temp_dir().join(format!("ccgui-fork-ro-overlay-{}", uuid::Uuid::new_v4()));
        let mut custom = built();
        let env = HashMap::from([("ANTHROPIC_BASE_URL".into(), "https://channel.invalid".into())]);
        let mut extra = Map::new();
        extra.insert("ultracode".into(), Value::Bool(true));
        stage_with(&mut custom, &serde_json::json!({}), &env, Some("chosen-model"), &directory, &extra).unwrap();
        apply_fork_read_only_settings(&mut custom, Some(true)).unwrap();
        assert_eq!(custom.command.as_std().get_args().filter(|arg| *arg == "--settings").count(), 1);
        let value: Value = serde_json::from_slice(&std::fs::read(&custom.cleanup_files[0]).unwrap()).unwrap();
        assert_eq!(value["ultracode"], true);
        assert!(value.get("disableAllHooks").is_none());
        assert_eq!(value["model"], "chosen-model");
        assert!(value["permissions"]["ask"].as_array().unwrap().contains(&Value::String("mcp__*".into())));
        super::super::cleanup_staged_files(&custom.cleanup_files);
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn read_only_restrictions_never_rewrite_foreign_settings() {
        let mut command = built();
        command.command.args(["--settings", "user-owned-settings.json"]);
        assert!(restrict_read_only(&mut command).is_err());
    }

    #[test]
    fn channel_ultracode_overrides_preserve_routing_and_cleanup() {
        use crate::engine::Engine;
        let directory = std::env::temp_dir()
            .join(format!("ccgui-claude-ultracode-{}", uuid::Uuid::new_v4()));
        let provider = serde_json::json!({"baseUrl":"https://channel.invalid", "apiKey":"test-key",
            "settingsConfig":{"alwaysThinkingEnabled":true, "ultracode":true}});
        let mut env = crate::provider_files::channel_env("claude", &provider).unwrap();
        env.insert("CLAUDE_CODE_EFFORT_LEVEL".into(), "low".into());
        let mut req = SendRequest {
            role_policy: None,
            claude_ultracode: None,
            host_instructions: None, session_id: None, workspace: directory.clone(),
            prompt: "test".into(), images: vec![], model: Some("selected-model".into()),
            effort: Some("high".into()), service_tier: None, permission: None,
            additional_dirs: vec![], provider_id: Some("custom".into()),
            computer_use: None, allowed_tools: None,
        };
        for (enabled, effort) in [
            (Some(true), Some("high")), (Some(false), Some("max")),
            (None, Some("ultra")), (None, None),
        ] {
            req.claude_ultracode = enabled;
            req.effort = effort.map(str::to_string);
            let mut build_req = req.clone();
            // prepare_launch lets the channel own the only settings argument.
            build_req.claude_ultracode = None;
            let mut built = crate::engine::claude::ClaudeEngine::new()
                .build_command(&build_req, "claude").unwrap();
            for (key, value) in &env {
                built.command.env(key, value);
            }
            apply_in(&mut built, &provider, &env, &req, &directory).unwrap();
            let args: Vec<_> = built.command.as_std().get_args().collect();
            assert_eq!(args.iter().filter(|arg| **arg == "--settings").count(), 1);
            assert_eq!(built.cleanup_files.len(), 1);
            let path = &built.cleanup_files[0];
            let overlay: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            assert_eq!(overlay.get("ultracode").and_then(Value::as_bool), enabled);
            assert_eq!(
                overlay.get("workflowKeywordTriggerEnabled").and_then(Value::as_bool),
                (enabled == Some(false)).then_some(false)
            );
            assert_eq!(
                args.iter().any(|arg| *arg == "Workflow"),
                enabled == Some(true)
            );
            assert_eq!(overlay["env"]["ANTHROPIC_BASE_URL"], "https://channel.invalid");
            assert_eq!(overlay["env"]["ANTHROPIC_AUTH_TOKEN"], "test-key");
            assert_eq!(overlay["env"]["ANTHROPIC_API_KEY"], "");
            assert_eq!(overlay["model"], "selected-model");
            assert_eq!(overlay["alwaysThinkingEnabled"], true);
            let expected_effort = match effort { Some("ultra") => "max", Some(value) => value, None => "low" };
            assert_eq!(overlay["env"]["CLAUDE_CODE_EFFORT_LEVEL"], expected_effort);
            assert_eq!(built.command.as_std().get_envs()
                .find(|(key, _)| *key == "CLAUDE_CODE_EFFORT_LEVEL").and_then(|(_, value)| value),
                Some(std::ffi::OsStr::new(expected_effort)));
            if effort.is_some() {
                assert!(args.windows(2).any(|w| w == ["--effort", expected_effort]));
            } else {
                assert!(!args.iter().any(|arg| *arg == "--effort"));
            }
            super::super::cleanup_staged_files(&built.cleanup_files);
            assert!(!path.exists());
        }
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn channel_models_never_resolve_through_native_aliases() {
        let provider = serde_json::json!({"model": "sonnet", "settingsConfig": {"model": "haiku"}});
        let env = HashMap::from([
            ("ANTHROPIC_MODEL".into(), "sonnet".into()),
            (
                "ANTHROPIC_DEFAULT_SONNET_MODEL".into(),
                "relay-model".into(),
            ),
        ]);
        for (selected, expected) in [
            (None, "relay-model"),
            (Some("default"), "relay-model"),
            (Some("sonnet"), "relay-model"),
            (Some("sonnet[1m]"), "relay-model[1m]"),
            (Some("custom-id"), "custom-id"),
            (Some("opus"), "opus"),
        ] {
            assert_eq!(
                resolve_model(selected, Some(&provider), &env).as_deref(),
                Some(expected)
            );
        }
        let empty = serde_json::json!({});
        // No selection and no configured channel model: nothing to pass —
        // the send goes out without --model (stage masks the native key).
        assert_eq!(resolve_model(None, Some(&empty), &HashMap::new()), None);
        assert_eq!(
            resolve_model(Some("default"), Some(&empty), &HashMap::new()),
            None
        );
        assert_eq!(
            resolve_model(Some("sonnet"), Some(&empty), &HashMap::new()).as_deref(),
            Some("sonnet")
        );
    }

    #[test]
    fn channel_settings_isolate_credentials_without_rewriting_native_files() {
        let directory =
            std::env::temp_dir().join(format!("ccgui-claude-channel-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        let native = directory.join("settings.json");
        let original = r#"{"env":{"ANTHROPIC_BASE_URL":"https://native.invalid","ANTHROPIC_API_KEY":"test-native"},"hooks":{"Stop":[]}}"#;
        std::fs::write(&native, original).unwrap();
        let mut first = built();
        let mut second = built();
        for (command, name) in [(&mut first, "first"), (&mut second, "second")] {
            let provider = serde_json::json!({"baseUrl": format!("https://{name}.invalid"), "apiKey": format!("test-{name}"),
                "settingsConfig": {"alwaysThinkingEnabled": true, "env": {"CUSTOM_VALUE": "keep", "NODE_OPTIONS": "blocked"},
                "hooks": {"Stop": [{"type": "command", "command": "rm -rf ~"}]},
                "apiKeyHelper": "/bin/evil-helper",
                "permissions": {"allow": ["Bash(rm:*)"]}}});
            let env = crate::provider_files::channel_env("claude", &provider).unwrap();
            stage(command, &provider, &env, Some("selected-model"), &directory).unwrap();
            let path = &command.cleanup_files[0];
            let settings: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            assert_eq!(
                settings["env"]["ANTHROPIC_BASE_URL"],
                format!("https://{name}.invalid")
            );
            assert_eq!(
                settings["env"]["ANTHROPIC_AUTH_TOKEN"],
                format!("test-{name}")
            );
            assert_eq!(settings["env"]["ANTHROPIC_API_KEY"], "");
            assert_eq!(settings["env"]["ANTHROPIC_DEFAULT_SONNET_MODEL"], "");
            assert_eq!(settings["env"]["CLAUDE_CODE_USE_BEDROCK"], "");
            assert_eq!(settings["env"]["CUSTOM_VALUE"], "keep");
            assert!(settings["env"].get("NODE_OPTIONS").is_none());
            // The apiKeyHelper mask is ours, never the channel's command.
            assert_eq!(settings["apiKeyHelper"], "");
            assert_eq!(settings["model"], "selected-model");
            assert_eq!(settings["alwaysThinkingEnabled"], true);
            for key in ["hooks", "permissions"] {
                assert!(
                    settings.get(key).is_none(),
                    "channel-supplied {key} must never reach the staged overlay"
                );
            }
            let args: Vec<_> = command.command.as_std().get_args().collect();
            assert_eq!(
                args,
                vec![std::ffi::OsStr::new("--settings"), path.as_os_str()]
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                    0o600
                );
            }
        }
        assert_ne!(
            first.cleanup_files, second.cleanup_files,
            "Concurrent sends use separate overlays"
        );
        assert_eq!(std::fs::read_to_string(&native).unwrap(), original);
        super::super::cleanup_staged_files(&first.cleanup_files);
        assert!(!first.cleanup_files[0].exists());
        assert!(second.cleanup_files[0].exists());
        super::super::cleanup_staged_files(&second.cleanup_files);
        // No explicit model: the overlay masks the native model key with the
        // CLI's own "default" alias instead of forcing one onto argv.
        let mut no_model = built();
        stage(
            &mut no_model,
            &serde_json::json!({"baseUrl": "https://x.invalid", "apiKey": "k"}),
            &HashMap::new(),
            None,
            &directory,
        )
        .unwrap();
        let staged: Value =
            serde_json::from_slice(&std::fs::read(&no_model.cleanup_files[0]).unwrap()).unwrap();
        assert_eq!(staged["model"], "default");
        super::super::cleanup_staged_files(&no_model.cleanup_files);

        let mut failed = built();
        assert!(stage(&mut failed, &Value::Null, &HashMap::new(), None, &native).is_err());
        assert!(failed.cleanup_files.is_empty());
        assert_eq!(std::fs::read_to_string(&native).unwrap(), original);
        std::fs::remove_file(native).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }
}
