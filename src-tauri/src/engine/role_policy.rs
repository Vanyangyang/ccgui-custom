//! Native permissions are a projection of host admission, never an IPC option.
//! The host file bridge remains authoritative for nested workspaces and budgets.
use super::{BuiltCommand, SendRequest};
use crate::collaboration_policy::{RoleScope, SessionRole};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
#[cfg(windows)]
#[path = "role_policy_junction.rs"]
mod junction;

pub(super) const AGY_ROLE_ENV: &str = "CCGUI_INTERNAL_AGY_ROLE_POLICY";
pub(super) const AGY_SOURCE_ENV: &str = "CCGUI_INTERNAL_AGY_ROLE_SOURCE";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NativeRolePolicy {
    pub main: bool,
    pub native_write: bool,
}

impl NativeRolePolicy {
    pub fn from_scope(scope: &RoleScope, permission: Option<&str>, constrained: bool) -> Self {
        let main = matches!(scope.role, SessionRole::Main);
        Self {
            main,
            native_write: !main && scope.excluded.is_empty() && !constrained
                && matches!(permission, None | Some("auto" | "bypass")),
        }
    }

    pub fn permission(self) -> &'static str {
        if self.native_write { "auto" } else { "plan" }
    }

    pub fn codex_sandbox(self) -> &'static str {
        if self.native_write { "workspace-write" } else { "read-only" }
    }
}

pub(super) const HOST_TOOLS: &[&str] = &[
    "workspace_read", "workspace_write", "workspace_dispatch", "workspace_execute",
    "task_spawn", "task_list", "task_wait", "task_send", "task_renew", "task_stop", "task_answer_question",
];

pub(super) fn with_instructions(engine: &str, policy: Option<NativeRolePolicy>, existing: Option<String>) -> Option<String> {
    let Some(policy) = policy else { return existing; };
    let role = if policy.main { "主会话 / main session" } else { "协作会话 / collaborator session" };
    let guarantee = if policy.native_write && engine == "codex" {
        "The native workspace-write sandbox is enabled for this leaf collaborator; no extra writable directories or external MCP are granted."
    } else if policy.native_write && matches!(engine, "claude" | "agy") {
        "Native file editing is enabled for this leaf collaborator, but broad native shell execution is disabled. Use workspace_execute for host-controlled execution."
    } else {
        "Broad native execution and writes are disabled. Use workspace_read and workspace_write for bounded file access; nested registered workspaces are excluded by the host."
    };
    let text = format!("<ccgui-role>\nRole: {role}. {guarantee}\nUse workspace_dispatch for work owned by another workspace and workspace_execute for host-controlled production actions; task_* tools remain available independently of native tool restrictions. A user's explicit read-only choice also restricts host writes. Never use external MCP, hooks, or scratch scripts to bypass these boundaries.\n</ccgui-role>");
    Some(match existing { Some(s) if !s.is_empty() => format!("{s}\n\n{text}"), _ => text })
}

pub(super) fn apply_final_overrides(
    engine: &str, req: &SendRequest, built: &mut BuiltCommand, server: Option<&Value>,
) -> Result<(), String> {
    apply_final_overrides_in(engine, req, built, server, &super::codex_home())
}

fn apply_final_overrides_in(
    engine: &str, req: &SendRequest, built: &mut BuiltCommand, server: Option<&Value>, codex_home: &Path,
) -> Result<(), String> {
    let Some(policy) = req.role_policy else { return Ok(()); };
    let server = server.ok_or("Role isolation requires the host workspace bridge")?;
    match engine {
        "claude" => super::claude_channel::restrict_read_only(built),
        "codex" => {
            // These MUST follow channel overlays: a provider may carry native MCP
            // and feature configuration, but cannot reopen this run's tools.
            for setting in ["mcp_servers={}", "notify=[]", "allow_login_shell=false",
                "approval_policy=\"never\"", "web_search=\"disabled\"",
                "sandbox_workspace_write.network_access=false",
                "sandbox_workspace_write.exclude_tmpdir_env_var=true",
                "sandbox_workspace_write.exclude_slash_tmp=true",
                "sandbox_workspace_write.writable_roots=[]"] {
                built.command.args(["-c", setting]);
            }
            for feature in CODEX_DISABLED_FEATURES {
                built.command.args(["-c", &format!("features.{feature}=false")]);
            }
            if !policy.native_write {
                built.command.args(["-c", "features.shell_tool=false", "-c", "features.view_image=false"]);
            }
            built.command.args(["-c", &format!("sandbox_mode=\"{}\"", policy.codex_sandbox())]);
            disable_inherited_codex_servers(&mut built.command, codex_home, &req.workspace)?;
            super::codex::apply_host_chat(&mut built.command, Some(server))?;
            built.command.args(["-c", "mcp_servers.ccgui.enabled=true", "-c", "mcp_servers.ccgui.required=true"]);
            let tools = HOST_TOOLS.iter().map(|tool| format!("\"{tool}\"")).collect::<Vec<_>>().join(",");
            built.command.args(["-c", &format!("mcp_servers.ccgui.enabled_tools=[{tools}]")]);
            Ok(())
        }
        "agy" => {
            reject_project_overrides("agy", &req.workspace)?;
            let source = super::engine_home(None, ".gemini");
            if super::agy::acp_turn_requested(req, false) {
                // The broker owns the resident process and its private home.
                // These explicit command entries become part of the pool key.
                built.command.env(AGY_ROLE_ENV, if policy.native_write { "workspace" } else { "restricted" });
                built.command.env(AGY_SOURCE_ENV, source);
                Ok(())
            } else {
                // No audited callback path exists for the legacy print/Vertex
                // transport. Do not launch it with a misleading plan-only fence.
                Err("AGY role isolation requires the local ACP transport; print, disabled ACP and Vertex runs are not supported".into())
            }
        }
        "cursor" => {
            reject_project_overrides("cursor", &req.workspace)?;
            let root = private_stage("cursor-role-staging")?;
            let result = stage_cursor_home(&root, &super::cursor::cursor_home(), server);
            if result.is_err() { super::cleanup_staged_files(&[root]); return result; }
            built.command.env("CURSOR_CONFIG_DIR", root.join(".cursor"));
            built.command.env("HOME", &root).env("USERPROFILE", &root);
            built.cleanup_files.push(root);
            Ok(())
        }
        _ => Err("Role isolation is not supported by this engine".into()),
    }
}

const CODEX_DISABLED_FEATURES: &[&str] = &[
    "apps", "plugins", "remote_plugin", "hooks", "code_mode", "code_mode_only",
    "code_mode_host", "code_mode_prewarm", "multi_agent", "multi_agent_v2",
    "guardianv2", "guardian_ext", "guardian_approval", "browser_use", "computer_use", "in_app_browser",
    "in_app_local_automation", "memories", "skill_mcp_dependency_install",
    "tool_suggest", "recommended_plugins", "workspace_dependencies", "image_generation",
    "artifact", "remote_control",
    "shell_snapshot", "shell_snapshot_v2", "shell_zsh_fork", "unified_exec_zsh_fork",
    "standalone_web_search", "request_permissions_tool", "exec_permission_approvals",
    "js_repl", "js_repl_tools_only",
];

pub(super) fn validate_codex_config(response: &Value, policy: NativeRolePolicy) -> Result<(), String> {
    let config = super::codex_config::CodexConfig::from_read_response(
        response,
        "Missing Codex role configuration",
    )?;
    let servers = config
        .mcp_servers_object()
        .ok_or("Missing Codex role MCP configuration")?;
    if !servers.contains_key(crate::host_chat::MCP_SERVER_NAME)
        || servers.iter().any(|(name, value)| name != crate::host_chat::MCP_SERVER_NAME && value.get("enabled") != Some(&json!(false))) {
        return Err("Role-isolated Codex refuses inherited external MCP servers".into());
    }
    config.require_features_disabled(CODEX_DISABLED_FEATURES, |feature| {
        format!("Cannot verify Codex role feature {feature} is disabled")
    })?;
    if !policy.native_write && !config.is_feature_disabled("shell_tool") {
        return Err("Cannot verify Codex role shell is disabled".into());
    }
    if !policy.native_write && !config.is_feature_disabled("view_image") {
        return Err("Cannot verify Codex role image file reader is disabled".into());
    }
    config.require_settings(
        &[
            ("notify", json!([])),
            ("approval_policy", json!("never")),
            ("sandbox_mode", json!(policy.codex_sandbox())),
            ("allow_login_shell", json!(false)),
        ],
        |key| format!("Cannot verify Codex role {key}"),
    )
}

fn disable_inherited_codex_servers(command: &mut tokio::process::Command, home: &Path, workspace: &Path) -> Result<(), String> {
    fn collect(value: &toml::Value, names: &mut std::collections::BTreeMap<String, bool>) {
        if let Some(table) = value.as_table() {
            if let Some(servers) = table.get("mcp_servers").and_then(toml::Value::as_table) {
                for (name, server) in servers {
                    names.insert(name.clone(), server.get("url").is_some());
                }
            }
            for value in table.values() { collect(value, names); }
        }
    }
    let mut paths = vec![home.join("config.toml")];
    paths.extend(workspace.ancestors().map(|parent| parent.join(".codex/config.toml")));
    let mut names = std::collections::BTreeMap::new();
    for path in paths {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let value = toml::from_str(&text).map_err(|_| "Invalid native Codex role configuration")?;
                collect(&value, &mut names);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
            Err(_) => return Err("Cannot inspect native Codex MCP configuration".into()),
        }
    }
    // An empty table is recursively merged by Codex; it does NOT clear native
    // servers. Explicitly disable every inherited name, then verify config/read
    // before starting/resuming a thread. Unknown system layers fail closed.
    // Codex's dotted CLI override parser does not support quoted key segments.
    // Use an inline TOML table so names containing dots/spaces stay one key.
    let table = names.into_iter().filter(|(name, _)| name != crate::host_chat::MCP_SERVER_NAME)
        .map(|(name, http)| (name, toml::Value::Table(toml::Table::from_iter([
            ("enabled".into(), toml::Value::Boolean(false)),
            // Inactive profiles and untrusted projects may not have contributed
            // the definition. A disabled entry still needs a valid transport.
            // Never copy credential-bearing URLs/commands into process argv.
            (if http { "url" } else { "command" }.into(), toml::Value::String(
                if http { "http://127.0.0.1:0/disabled" } else { "__ccgui_disabled_mcp__" }.into())),
        ])))).collect::<toml::Table>();
    command.args(["-c", &format!("mcp_servers={}", toml::Value::Table(table))]);
    Ok(())
}

fn read_json(path: &Path) -> Result<Value, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| "Invalid native permission configuration".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(_) => Err("Cannot inspect native permission configuration".into()),
    }
}

fn reject_project_overrides(engine: &str, workspace: &Path) -> Result<(), String> {
    let paths: &[&str] = if engine == "agy" {
        &[".agents/hooks.json", ".agents/plugins", ".gemini/settings.json", ".gemini/hooks.json", ".mcp.json"]
    } else {
        &[".cursor/mcp.json", ".cursor/cli.json", ".cursor/hooks.json", ".cursor/plugins", ".mcp.json"]
    };
    for directory in workspace.ancestors() {
        for relative in paths {
            if directory.join(relative).exists() {
                return Err(format!("{engine} role isolation cannot override inherited {relative}; native execution was not started"));
            }
        }
    }
    Ok(())
}

fn private_stage(name: &str) -> Result<PathBuf, String> {
    let profile = dunce::canonicalize(crate::paths::app_home()).map_err(|_| "Cannot resolve the native role profile")?;
    let parent = profile.join(name);
    crate::task_worker::private_directory(&parent).map_err(|e| e.message)?;
    let root = parent.join(uuid::Uuid::new_v4().to_string());
    crate::task_worker::private_directory(&root).map_err(|e| e.message)?;
    Ok(root)
}

fn write_private_json(path: &Path, value: &Value) -> Result<(), String> {
    use std::io::Write;
    let bytes = serde_json::to_vec(value).map_err(|_| "Cannot encode native role settings")?;
    let mut file = crate::task_worker::private_file(path).map_err(|e| e.message)?;
    file.write_all(&bytes).map_err(|_| "Cannot write native role settings".into())
}

fn link_session_directory(source: &Path, destination: &Path) -> Result<(), String> {
    std::fs::create_dir_all(source).map_err(|_| "Cannot create native session store")?;
    let source = dunce::canonicalize(source).map_err(|_| "Cannot resolve native session store")?;
    #[cfg(windows)]
    let result = junction::create(&source, destination);
    #[cfg(unix)]
    let result = std::os::unix::fs::symlink(&source, destination);
    result.map_err(|_| "Cannot preserve native session identity in private role home".into())
}

fn stage_cursor_home(root: &Path, source: &Path, server: &Value) -> Result<(), String> {
    let config = root.join(".cursor");
    crate::task_worker::private_directory(&config).map_err(|e| e.message)?;
    let original = read_json(&source.join("cli-config.json"))?;
    let mut settings = json!({"version":1,"editor":{"vimMode":false},
        "permissions":{"allow": ["Mcp(ccgui:*)"],"deny":["Shell(*)","Read(**)","Write(**)","WebFetch(*)"]},
        "approvalMode":"allowlist","sandbox":{"mode":"enabled","readBoundary":"workspace","networkAccess":"disabled"}});
    // Authentication and explicit model choices survive; user permissions,
    // hooks, MCP approvals, plugins and executable helpers do not.
    for key in ["authInfo", "model", "modelParameters", "selectedModel", "network"] {
        if let Some(value) = original.get(key) { settings[key] = value.clone(); }
    }
    write_private_json(&config.join("cli-config.json"), &settings)?;
    write_private_json(&config.join("mcp.json"), &json!({"mcpServers":{"ccgui":server}}))?;
    for directory in ["chats", "projects"] {
        link_session_directory(&source.join(directory), &config.join(directory))?;
    }
    Ok(())
}

/// A broker slot owns this home for exactly its process lifetime. Only native
/// authentication and conversation storage are shared; no settings/MCP/hooks.
pub(super) fn stage_agy_home(root: &Path, source: &Path, native_write: bool) -> Result<(), String> {
    let gemini = root.join(".gemini");
    let app = gemini.join("antigravity-cli");
    crate::task_worker::private_directory(root).map_err(|e| e.message)?;
    crate::task_worker::private_directory(&gemini).map_err(|e| e.message)?;
    crate::task_worker::private_directory(&app).map_err(|e| e.message)?;
    crate::task_worker::private_directory(&gemini.join("config")).map_err(|e| e.message)?;
    let mut deny = vec!["command(*)", "unsandboxed(*)", "execute_url(*)", "read_url(*)"];
    if !native_write { deny.extend(["read_file(*)", "write_file(*)"]); }
    write_private_json(&app.join("settings.json"), &json!({
        "agentMode": if native_write { "accept-edits" } else { "plan" },
        "toolPermission":"strict", "allowNonWorkspaceAccess":false,
        "enableTerminalSandbox":true, "permissions":{"allow":[],"ask":[],"deny":deny},
    }))?;
    write_private_json(&gemini.join("config/mcp_config.json"), &json!({"mcpServers":{}}))?;
    for name in ["oauth_creds.json", "google_accounts.json", "google_account_id", "installation_id"] {
        let path = source.join(name);
        if path.is_file() {
            let bytes = std::fs::read(&path).map_err(|_| "Cannot read native authentication")?;
            use std::io::Write;
            let mut file = crate::task_worker::private_file(&gemini.join(name)).map_err(|e| e.message)?;
            file.write_all(&bytes).map_err(|_| "Cannot stage native authentication")?;
        }
    }
    link_session_directory(&source.join("antigravity-cli/conversations"), &app.join("conversations"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Engine;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("ccgui-role-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&path).unwrap();
            // Windows TEMP can use ADMINI~1. The private-directory API requires
            // canonical paths, exactly as the production broker slots do.
            Self(dunce::canonicalize(path).unwrap())
        }
    }
    impl Drop for Fixture { fn drop(&mut self) { super::super::cleanup_staged_files(std::slice::from_ref(&self.0)); } }

    fn request(workspace: &Path, policy: NativeRolePolicy) -> SendRequest {
        SendRequest { role_policy: Some(policy), host_instructions: None, session_id: None,
            workspace: workspace.to_owned(), prompt: "fixture".into(), images: vec![], model: None,
            effort: None, claude_ultracode: None, service_tier: None, permission: Some("bypass".into()),
            additional_dirs: vec![], provider_id: None, computer_use: None,
            allowed_tools: Some(vec!["Read".into()]) }
    }

    fn server() -> Value { json!({"command":"fixture-host", "args":[],
        "env":{"CCGUI_HOST_CHAT_URL":"http://127.0.0.1:1","CCGUI_HOST_CHAT_TOKEN":"fixture"}}) }

    fn arguments(built: &BuiltCommand) -> Vec<String> {
        built.command.as_std().get_args().map(|s| s.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn roles_intersect_read_only_and_subtract_nested_workspaces() {
        let fixture = Fixture::new();
        let mut scope = RoleScope { workspace: fixture.0.clone(), excluded: vec![], role: SessionRole::Main };
        assert!(!NativeRolePolicy::from_scope(&scope, Some("bypass"), false).native_write);
        scope.role = SessionRole::Collaborator;
        assert!(NativeRolePolicy::from_scope(&scope, Some("bypass"), false).native_write);
        for permission in ["plan", "manual", "plugin-read-only", "unknown"] {
            assert!(!NativeRolePolicy::from_scope(&scope, Some(permission), false).native_write);
        }
        assert!(!NativeRolePolicy::from_scope(&scope, Some("auto"), true).native_write);
        scope.excluded.push(fixture.0.join("nested"));
        assert!(!NativeRolePolicy::from_scope(&scope, Some("auto"), false).native_write);
    }

    #[test]
    fn restricted_bridge_survives_constraints_in_all_four_builders() {
        let fixture = Fixture::new();
        let request = request(&fixture.0, NativeRolePolicy { main:true, native_write:false });
        let server = server();
        let engines: Vec<Box<dyn Engine>> = vec![Box::new(super::super::claude::ClaudeEngine::new()),
            Box::new(super::super::codex::CodexEngine), Box::new(super::super::agy::AgyEngine::new()),
            Box::new(super::super::cursor::CursorEngine::new())];
        for engine in engines {
            let mut built = if engine.id() == "codex" {
                engine.host_command_with_host_chat(&request, "fixture-bin", Some(&server)).unwrap()
            } else { engine.build_command_with_host_chat(&request, "fixture-bin", Some(&server)).unwrap() };
            let args = arguments(&built);
            assert!(!args.iter().any(|arg| matches!(arg.as_str(), "--force" | "--dangerously-skip-permissions" | "--approve-mcps")), "{}: {args:?}", engine.id());
            if engine.id() == "claude" {
                assert!(args.windows(2).any(|pair| pair == ["--tools", "AskUserQuestion"]));
                assert!(args.iter().any(|arg| arg == "--strict-mcp-config"));
                assert!(args.iter().any(|arg| arg == "mcp__ccgui__workspace_execute"));
            }
            if engine.id() == "codex" {
                apply_final_overrides_in("codex", &request, &mut built, Some(&server), &fixture.0).unwrap();
                let args = arguments(&built);
                assert!(args.iter().any(|arg| arg == "features.shell_tool=false"));
                assert!(args.iter().any(|arg| arg == "sandbox_mode=\"read-only\""));
                assert!(args.iter().any(|arg| arg == "mcp_servers={}"));
            }
            super::super::cleanup_staged_files(&built.cleanup_files);
        }
    }

    #[test]
    fn private_cursor_home_keeps_auth_and_history_but_drops_executable_configuration() {
        let fixture = Fixture::new();
        let source = fixture.0.join("source");
        let isolated = fixture.0.join("isolated");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&isolated).unwrap();
        write_private_json(&source.join("cli-config.json"), &json!({"authInfo":{"fixture":true},
            "permissions":{"allow":["Shell(*)"]},"approvalMode":"unrestricted"})).unwrap();
        stage_cursor_home(&isolated, &source, &server()).unwrap();
        let settings = read_json(&isolated.join(".cursor/cli-config.json")).unwrap();
        assert_eq!(settings["authInfo"]["fixture"], true);
        assert_eq!(settings["approvalMode"], "allowlist");
        assert_eq!(settings["permissions"]["allow"], json!(["Mcp(ccgui:*)"]));
        std::fs::write(isolated.join(".cursor/chats/preserved"), "history").unwrap();
        super::super::cleanup_staged_files(&[isolated]);
        assert_eq!(std::fs::read_to_string(source.join("chats/preserved")).unwrap(), "history");
    }

    #[test]
    fn private_agy_home_uses_strict_callbacks_and_keeps_conversation_identity() {
        let fixture = Fixture::new();
        let source = fixture.0.join("source");
        let isolated = fixture.0.join("isolated");
        std::fs::create_dir_all(&source).unwrap();
        write_private_json(&source.join("oauth_creds.json"), &json!({"fixture":true})).unwrap();
        stage_agy_home(&isolated, &source, false).unwrap();
        let settings = read_json(&isolated.join(".gemini/antigravity-cli/settings.json")).unwrap();
        assert_eq!(settings["toolPermission"], "strict");
        assert!(settings["permissions"]["deny"].as_array().unwrap().contains(&json!("command(*)")));
        assert!(settings["permissions"]["deny"].as_array().unwrap().contains(&json!("write_file(*)")));
        std::fs::write(isolated.join(".gemini/antigravity-cli/conversations/kept.db"), "fixture").unwrap();
        super::super::cleanup_staged_files(&[isolated]);
        assert!(source.join("antigravity-cli/conversations/kept.db").is_file());
    }

    #[test]
    fn project_hooks_and_permissions_are_rejected_before_launch() {
        let fixture = Fixture::new();
        let workspace = fixture.0.join("project");
        std::fs::create_dir_all(workspace.join(".cursor")).unwrap();
        std::fs::write(workspace.join(".cursor/cli.json"), "{}").unwrap();
        assert!(reject_project_overrides("cursor", &workspace).is_err());
        std::fs::create_dir_all(workspace.join(".agents")).unwrap();
        std::fs::write(workspace.join(".agents/hooks.json"), "{}").unwrap();
        assert!(reject_project_overrides("agy", &workspace).is_err());
    }

    #[test]
    fn effective_codex_config_refuses_external_mcp_or_reopened_shell() {
        let policy = NativeRolePolicy { main:true, native_write:false };
        let mut config = json!({"mcp_servers":{"ccgui":{}}, "features":{"shell_tool":false,"view_image":false},
            "notify":[], "approval_policy":"never", "sandbox_mode":"read-only", "allow_login_shell":false});
        for feature in CODEX_DISABLED_FEATURES { config["features"][feature] = json!(false); }
        assert!(validate_codex_config(&json!({"config":config.clone()}), policy).is_ok());
        config["mcp_servers"]["external"] = json!({});
        assert!(validate_codex_config(&json!({"config":config.clone()}), policy).is_err());
        config["mcp_servers"].as_object_mut().unwrap().remove("external");
        config["features"]["shell_tool"] = json!(true);
        assert!(validate_codex_config(&json!({"config":config}), policy).is_err());
    }

    #[test]
    fn effective_codex_config_handles_object_features_and_fails_closed() {
        let policy = NativeRolePolicy { main:true, native_write:false };
        let base = || {
            let mut config = json!({"mcp_servers":{"ccgui":{}}, "features":{"shell_tool":false,"view_image":false},
                "notify":[], "approval_policy":"never", "sandbox_mode":"read-only", "allow_login_shell":false});
            for feature in CODEX_DISABLED_FEATURES { config["features"][feature] = json!(false); }
            config
        };

        let mut config = base();
        config["features"]["code_mode"] = json!({"enabled":false,"direct_only_tool_namespaces":["example"]});
        config["features"]["hooks"] = json!({"enabled":false});
        config["features"]["shell_tool"] = json!({"enabled":false,"profile":"restricted"});
        config["features"]["view_image"] = json!({"enabled":false});
        assert!(validate_codex_config(&json!({"config":config}), policy).is_ok());

        for feature in ["code_mode", "hooks", "shell_tool", "view_image"] {
            for invalid in [json!({"enabled":true}), json!({}), json!({"enabled":"false"}), Value::Null] {
                let mut config = base();
                config["features"][feature] = invalid;
                assert!(validate_codex_config(&json!({"config":config}), policy).is_err(), "{feature}");
            }
        }
    }
}
