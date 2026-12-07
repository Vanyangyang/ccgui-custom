//! Mount the installed Cua Driver for an authorized CCGUI turn.
//! Cua Driver owns screenshots, input, the agent cursor and platform permissions.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use serde_json::{json, Value};

pub const ESCAPE_EVENT: &str = "computeruse://escape";
pub(crate) const MCP_SERVER_NAME: &str = "cua-driver";
const LEGACY_MCP_SERVER_NAME: &str = "ccgui-computer";
pub(crate) const RETIRED_MCP_MODE: &str = "--computer-use-mcp";
pub(crate) const DRIVER_ARGS: &[&str] = &["mcp"];

fn driver_program() -> Result<PathBuf, String> {
    crate::engine::resolve::find_cli_binary(MCP_SERVER_NAME, None)
        .ok_or_else(|| "CUA_DRIVER_NOT_FOUND: Install Cua Driver from https://cua.ai/docs/cua-driver/quickstart and retry.".into())
}

pub(crate) fn check_installed() -> Result<(), String> {
    driver_program().map(|_| ())
}

pub(crate) fn mcp_command() -> String {
    // prepare_launch checks installation for actual sends. Keep descriptor
    // construction usable anywhere with an engine-owned executable search path.
    crate::engine::resolve::resolve_launchable_cli_binary(MCP_SERVER_NAME)
}

pub(crate) fn mcp_server() -> Value {
    json!({ "type": "stdio", "command": mcp_command(), "args": DRIVER_ARGS })
}

#[cfg(all(test, feature = "test-harness"))]
pub(crate) fn test_driver_fixture() -> (crate::test_harness::TestHarness, String) {
    let fixture = crate::test_harness::TestHarness::new().unwrap();
    let executable = fixture.root().join("bin").join(if cfg!(windows) {
        "cua-driver.exe"
    } else {
        "cua-driver"
    });
    std::fs::write(&executable, b"fixture descriptor only").unwrap();
    fixture.register_cli(MCP_SERVER_NAME, &executable).unwrap();
    let command = dunce::canonicalize(executable).unwrap().to_string_lossy().into_owned();
    (fixture, command)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionStatus {
    pub accessibility: bool,
    pub screen_recording: bool,
    pub os_permissions_required: bool,
}

#[tauri::command]
pub async fn computer_use_permission_status() -> Result<PermissionStatus, String> {
    let program = driver_program()?;
    #[cfg(target_os = "macos")]
    {
        let mut command = tokio::process::Command::new(program);
        command.args(["permissions", "status", "--json"]).kill_on_drop(true);
        let output = tokio::time::timeout(std::time::Duration::from_secs(5), command.output())
            .await.map_err(|_| "Cua Driver permission check timed out".to_string())?
            .map_err(|error| format!("check Cua Driver permissions: {error}"))?;
        let status: Value = serde_json::from_slice(&output.stdout)
            .map_err(|_| format!("Cua Driver did not report permissions ({})", output.status))?;
        Ok(PermissionStatus {
            accessibility: status["accessibility"].as_bool() == Some(true),
            screen_recording: status["screen_recording"].as_bool() == Some(true),
            os_permissions_required: true,
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = program;
        Ok(PermissionStatus {
            accessibility: true,
            screen_recording: true,
            os_permissions_required: false,
        })
    }
}

#[tauri::command]
pub async fn computer_use_open_permission_settings(kind: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        if !matches!(kind.as_str(), "accessibility" | "screenRecording") {
            return Err(format!("unknown permission pane: {kind}"));
        }
        let mut child = tokio::process::Command::new(driver_program()?)
            .args(["permissions", "grant"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn().map_err(|error| format!("open Cua Driver permission guide: {error}"))?;
        tokio::spawn(async move { let _ = child.wait().await; });
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = kind;
        Err("Cua Driver has no separate system permission guide on this platform".into())
    }
}


static ESC_ARMED: AtomicBool = AtomicBool::new(false);

pub fn esc_armed() -> bool {
    ESC_ARMED.load(Ordering::SeqCst)
}

/// Arm/disarm the global Esc-to-stop while a computer-use run is active.
/// Registration failure only loses the convenience hotkey (e.g. the OS
/// refused without Accessibility) — it never blocks the run itself.
#[tauri::command]
pub fn computer_use_set_active(app: tauri::AppHandle, active: bool) -> Result<(), String> {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};
    ESC_ARMED.store(active, Ordering::SeqCst);
    let shortcut = "Escape"
        .parse::<Shortcut>()
        .map_err(|e| format!("parse Escape shortcut: {e}"))?;
    let gs = app.global_shortcut();
    if active {
        let _ = gs.register(shortcut);
    } else {
        let _ = gs.unregister(shortcut);
    }
    Ok(())
}

/// Drop the armed state and the global registration (window teardown).
pub fn disarm_esc(app: &tauri::AppHandle) {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};
    ESC_ARMED.store(false, Ordering::SeqCst);
    if let Ok(shortcut) = "Escape".parse::<Shortcut>() {
        let _ = app.global_shortcut().unregister(shortcut);
    }
}

/// omp discovers MCP servers only from fixed files (mcp.json / .mcp.json /
/// .omp/mcp.json / ~/.omp/agent/mcp.json — there is no launch flag), so a
/// computer-use send merge-writes the workspace's `.omp/mcp.json` and
/// restores it when the run ends. The journal survives a crash mid-run: the
/// next app start restores every recorded injection (sweep_mcp_injections).
const MCP_SCHEMA_URL: &str = "https://raw.githubusercontent.com/can1357/oh-my-pi/main/packages/coding-agent/src/config/mcp-schema.json";

/// Handle restoring one workspace's `.omp/mcp.json` once its run ends.
#[derive(Debug, Clone)]
pub struct McpRestore {
    path: PathBuf,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct InjectionRecord {
    path: PathBuf,
    created_file: bool,
    /// Concurrent computer-use runs in one workspace share one injection.
    count: u32,
    #[serde(default = "legacy_mcp_server_name")]
    server_name: String,
    /// Older journals owned the CCGUI launcher rather than the direct driver.
    #[serde(default)]
    server: Option<Value>,
}

fn legacy_mcp_server_name() -> String {
    LEGACY_MCP_SERVER_NAME.to_string()
}

static JOURNAL_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

fn injections_path() -> PathBuf {
    crate::paths::app_home().join("computer-use-injections.json")
}

fn journal_read() -> Vec<InjectionRecord> {
    std::fs::read_to_string(injections_path())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn journal_write(records: &[InjectionRecord]) {
    let path = injections_path();
    let Ok(json) = serde_json::to_string_pretty(records) else {
        return;
    };
    // The app home exists in production (ensure_dirs at startup); tests and
    // odd environments get it created on demand.
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Merge our driver into the workspace's `.omp/mcp.json`. Returns None when
/// the file already names our server — the user's own entry always wins and
/// nothing then needs restoring.
pub fn inject_workspace_mcp(workspace: &Path) -> Result<Option<McpRestore>, String> {
    let _guard = JOURNAL_LOCK.lock();
    let path = workspace.join(".omp").join("mcp.json");
    // Already injected by a concurrent run in this workspace: just take a
    // reference; the file write happened on the first inject.
    let mut records = journal_read();
    if let Some(index) = records.iter().position(|record| record.path == path) {
        let record = &mut records[index];
        if record.server.is_some() && record.count > 0 {
            record.count += 1;
            journal_write(&records);
            return Ok(Some(McpRestore { path }));
        }
        remove_server_entry(record)?;
        records.remove(index);
        journal_write(&records);
    }
    let created_file = !path.exists();
    let mut doc: serde_json::Value = if created_file {
        serde_json::json!({ "$schema": MCP_SCHEMA_URL, "mcpServers": {} })
    } else {
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("parse {}: {e}", path.display()))?
    };
    let server = mcp_server();
    {
        let servers = doc
            .get_mut("mcpServers")
            .and_then(serde_json::Value::as_object_mut)
            .ok_or_else(|| format!("{}: mcpServers is not an object", path.display()))?;
        if servers.contains_key(MCP_SERVER_NAME) {
            return Ok(None);
        }
        servers.insert(MCP_SERVER_NAME.to_string(), server.clone());
    }
    if created_file {
        let parent = path.parent().unwrap();
        std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension("json.ccgui-tmp");
    let json = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, json).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("replace {}: {e}", path.display()))?;
    records.push(InjectionRecord {
        path: path.clone(),
        created_file,
        count: 1,
        server_name: MCP_SERVER_NAME.to_string(),
        server: Some(server),
    });
    journal_write(&records);
    Ok(Some(McpRestore { path }))
}

impl McpRestore {
    /// Release this run's reference; the last one out removes our entry
    /// from the workspace file (deleting it when we created it and nothing
    /// else remains).
    pub fn restore(&self) {
        let _guard = JOURNAL_LOCK.lock();
        let mut records = journal_read();
        let Some(index) = records.iter().position(|record| record.path == self.path) else {
            return;
        };
        let record = &mut records[index];
        record.count = record.count.saturating_sub(1);
        if record.count == 0 {
            match remove_server_entry(record) {
                Ok(()) => { records.remove(index); }
                Err(error) => eprintln!("[computer-use] {error}"),
            }
        }
        journal_write(&records);
    }
}

fn remove_server_entry(record: &InjectionRecord) -> Result<(), String> {
    let path = &record.path;
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("read {}: {error}", path.display())),
    };
    let mut doc: Value = serde_json::from_str(&text)
        .map_err(|error| format!("parse {}: {error}", path.display()))?;
    let Some(servers) = doc
        .get_mut("mcpServers")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return Ok(());
    };
    let Some(server) = servers.get(&record.server_name) else {
        return Ok(());
    };
    let owned = match &record.server {
        Some(original) => server == original,
        None => server["args"].as_array()
            .is_some_and(|args| args.iter().any(|arg| arg.as_str() == Some(RETIRED_MCP_MODE))),
    };
    if !owned {
        return Ok(());
    }
    servers.remove(&record.server_name);
    // A file we created goes away once it carries nothing but the skeleton;
    // the user's file keeps everything else it ever had, edits included.
    let skeleton_only = servers.is_empty()
        && doc
            .as_object()
            .map(|o| o.keys().all(|k| k == "$schema" || k == "mcpServers"))
            .unwrap_or(false);
    if record.created_file && skeleton_only {
        std::fs::remove_file(path).map_err(|error| format!("remove {}: {error}", path.display()))?;
        // The .omp dir we created for it goes too; non-empty is a no-op.
        if let Some(parent) = path.parent() {
            let _ = std::fs::remove_dir(parent);
        }
        return Ok(());
    }
    let json = serde_json::to_string_pretty(&doc).map_err(|error| error.to_string())?;
    let tmp = path.with_extension("json.ccgui-tmp");
    std::fs::write(&tmp, json).map_err(|error| format!("write {}: {error}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|error| format!("replace {}: {error}", path.display()))
}

/// Crash recovery: the app died between inject and restore, so every
/// journaled workspace file still carries our entry. Restore them all at
/// startup; runs never outlive the app, so none can still be active.
pub fn sweep_mcp_injections() {
    let _guard = JOURNAL_LOCK.lock();
    let mut records = journal_read();
    records.retain_mut(|record| match remove_server_entry(record) {
        Ok(()) => false,
        Err(error) => {
            eprintln!("[computer-use] {error}");
            record.count = 0;
            true
        }
    });
    journal_write(&records);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "test-harness")]
    fn journal_fixture(_tag: &str) -> crate::test_harness::TestHarness {
        test_driver_fixture().0
    }

    #[cfg(not(feature = "test-harness"))]
    fn journal_fixture(tag: &str) -> impl Drop {
        struct HomeGuard {
            previous: Option<std::ffi::OsString>,
            _lock: parking_lot::MutexGuard<'static, ()>,
        }
        impl Drop for HomeGuard {
            fn drop(&mut self) {
                if let Some(previous) = &self.previous {
                    std::env::set_var("HOME", previous);
                } else {
                    std::env::remove_var("HOME");
                }
            }
        }
        let lock = crate::paths::HOME_ENV_LOCK.lock();
        let guard = HomeGuard { previous: std::env::var_os("HOME"), _lock: lock };
        let home = std::env::temp_dir().join(format!("ccgui-cu-home-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("HOME", &home);
        guard
    }

    fn temp_workspace(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ccgui-cu-ws-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn mcp_json(workspace: &Path) -> serde_json::Value {
        serde_json::from_str(
            &std::fs::read_to_string(workspace.join(".omp").join("mcp.json")).unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn inject_creates_then_restore_deletes_workspace_file() {
        let _fixture = journal_fixture("create");
        let ws = temp_workspace("create");
        let restore = inject_workspace_mcp(&ws).unwrap().expect("must inject");
        let doc = mcp_json(&ws);
        let server = &doc["mcpServers"][MCP_SERVER_NAME];
        assert_eq!(server["type"], "stdio");
        assert_eq!(server["args"], serde_json::json!(["mcp"]));
        restore.restore();
        assert!(!ws.join(".omp").join("mcp.json").exists());
        assert!(journal_read().is_empty());
    }

    #[test]
    fn inject_merges_and_restore_preserves_user_servers() {
        let _fixture = journal_fixture("merge");
        let ws = temp_workspace("merge");
        std::fs::create_dir_all(ws.join(".omp")).unwrap();
        std::fs::write(
            ws.join(".omp").join("mcp.json"),
            r#"{"mcpServers":{"mine":{"type":"stdio","command":"user-tool"}}}"#,
        )
        .unwrap();
        let restore = inject_workspace_mcp(&ws).unwrap().expect("must inject");
        let doc = mcp_json(&ws);
        assert!(doc["mcpServers"].get("mine").is_some());
        assert!(doc["mcpServers"].get(MCP_SERVER_NAME).is_some());
        restore.restore();
        let doc = mcp_json(&ws);
        assert!(doc["mcpServers"].get("mine").is_some());
        assert!(doc["mcpServers"].get(MCP_SERVER_NAME).is_none());
    }

    #[test]
    fn user_defined_server_entry_wins_untouched() {
        let _fixture = journal_fixture("win");
        let ws = temp_workspace("win");
        std::fs::create_dir_all(ws.join(".omp")).unwrap();
        let original = r#"{"mcpServers":{"cua-driver":{"type":"stdio","command":"mine"}}}"#;
        std::fs::write(ws.join(".omp").join("mcp.json"), original).unwrap();
        assert!(inject_workspace_mcp(&ws).unwrap().is_none());
        assert_eq!(
            std::fs::read_to_string(ws.join(".omp").join("mcp.json")).unwrap(),
            original
        );
        assert!(journal_read().is_empty());
    }

    #[test]
    fn concurrent_runs_share_one_injection_by_refcount() {
        let _fixture = journal_fixture("shared");
        let ws = temp_workspace("shared");
        let first = inject_workspace_mcp(&ws).unwrap().unwrap();
        let second = inject_workspace_mcp(&ws).unwrap().unwrap();
        // 两次注入只写一次文件、只留一条记录。
        assert_eq!(journal_read().len(), 1);
        first.restore();
        assert!(mcp_json(&ws)["mcpServers"].get(MCP_SERVER_NAME).is_some());
        second.restore();
        assert!(!ws.join(".omp").join("mcp.json").exists());
        assert!(journal_read().is_empty());
    }

    #[test]
    fn sweep_restores_crash_leftovers() {
        let _fixture = journal_fixture("sweep");
        let ws = temp_workspace("sweep");
        let _restore = inject_workspace_mcp(&ws).unwrap().unwrap();
        // 模拟崩溃:不 restore 直接扫尾。
        sweep_mcp_injections();
        assert!(!ws.join(".omp").join("mcp.json").exists());
        assert!(journal_read().is_empty());
    }

    #[test]
    fn old_journal_cleans_up_only_the_legacy_launcher() {
        let _fixture = journal_fixture("legacy");
        let ws = temp_workspace("legacy");
        let path = ws.join(".omp").join("mcp.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let user_server = json!({"command": "user-driver", "args": ["mcp"]});
        std::fs::write(&path, json!({"mcpServers": {
            "ccgui-computer": {"command": "old-ccgui", "args": ["--computer-use-mcp"]},
            "cua-driver": user_server.clone(),
        }}).to_string()).unwrap();
        let journal = injections_path();
        std::fs::create_dir_all(journal.parent().unwrap()).unwrap();
        std::fs::write(&journal, json!([{
            "path": path,
            "createdFile": false,
            "count": 1,
        }]).to_string()).unwrap();

        sweep_mcp_injections();

        let servers = mcp_json(&ws)["mcpServers"].clone();
        assert!(servers.get(LEGACY_MCP_SERVER_NAME).is_none());
        assert_eq!(servers[MCP_SERVER_NAME], user_server);
        assert!(journal_read().is_empty());
    }

    #[test]
    fn previous_cua_launcher_journal_is_retired_before_a_direct_run() {
        let _fixture = journal_fixture("retired-launcher");
        let ws = temp_workspace("retired-launcher");
        let path = ws.join(".omp").join("mcp.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, json!({"mcpServers": {
            "cua-driver": {"command": "old-ccgui", "args": [RETIRED_MCP_MODE]},
        }}).to_string()).unwrap();
        let journal = injections_path();
        std::fs::create_dir_all(journal.parent().unwrap()).unwrap();
        std::fs::write(&journal, json!([{
            "path": path,
            "createdFile": true,
            "count": 1,
            "serverName": MCP_SERVER_NAME,
        }]).to_string()).unwrap();

        let restore = inject_workspace_mcp(&ws).unwrap().unwrap();
        assert_eq!(mcp_json(&ws)["mcpServers"][MCP_SERVER_NAME], mcp_server());
        restore.restore();
        assert!(!path.exists());
        assert!(journal_read().is_empty());
    }

    #[test]
    fn cleanup_preserves_a_user_replacement_for_the_direct_driver() {
        let _fixture = journal_fixture("user-replacement");
        let ws = temp_workspace("user-replacement");
        let restore = inject_workspace_mcp(&ws).unwrap().unwrap();
        let path = ws.join(".omp").join("mcp.json");
        let user_server = json!({"command": "user-driver", "args": ["mcp"]});
        std::fs::write(&path, json!({"mcpServers": {"cua-driver": user_server.clone()}}).to_string()).unwrap();

        restore.restore();

        assert_eq!(mcp_json(&ws)["mcpServers"][MCP_SERVER_NAME], user_server);
        assert!(journal_read().is_empty());
    }
}
