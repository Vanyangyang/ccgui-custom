//! Hermetic send-path tests: explicitly registered fake CLIs emitting stream-json
//! NDJSON, real send_message command, real EventSink, events captured via
//! listen_any. Run: cargo test --features test-harness --test send_path

use ccgui_next_lib::config::ConfigStore;
use ccgui_next_lib::auto_title::test_support as title_origins;
use ccgui_next_lib::db::Db;
use ccgui_next_lib::engine::{self, ProcessRegistry};
use ccgui_next_lib::engine::isolated_send_test_support::Source;
use ccgui_next_lib::event_sink::{Emit, EventSink, ENGINE_EVENT_NAME};
use ccgui_next_lib::test_harness::TestHarness;
use ccgui_next_lib::AppState;
use serde_json::Value;
use std::sync::{Arc, Mutex, Weak};
use tauri::{Listener, Manager};

#[path = "send_path/managed_images.rs"]
mod managed_images;

// Managed AppState must not retain its owning AppHandle through its sinks:
// that cycle keeps the SQLite connection open after the mock App is dropped.
// The fixture owns the strong handle, while delivery still uses the actual
// AppHandle Emit implementation and the application's listen_any listeners.
struct FixtureEmitter(Weak<tauri::AppHandle<tauri::test::MockRuntime>>);

impl Emit for FixtureEmitter {
    fn emit_json(&self, name: &str, raw_json: &str) {
        if let Some(handle) = self.0.upgrade() {
            Emit::emit_json(handle.as_ref(), name, raw_json);
        }
    }
}

fn leader_marks_path(fixture: &TestHarness) -> std::path::PathBuf {
    fixture.root().join("leader-marks.txt")
}

/// Script line that appends `<cli>:[<CCGUI_LEADER_CHILD>]` for each launch.
fn record_leader_mark(marks: &std::path::Path, name: &str) -> String {
    let marks = marks.to_string_lossy();
    if cfg!(windows) {
        format!("[IO.File]::AppendAllText('{marks}', '{name}:[' + $env:CCGUI_LEADER_CHILD + ']' + [Environment]::NewLine)\r\n")
    } else {
        format!("printf '%s:[%s]\\n' '{name}' \"$CCGUI_LEADER_CHILD\" >> '{marks}'\n")
    }
}

fn leader_marks(fixture: &TestHarness) -> Vec<String> {
    std::fs::read_to_string(leader_marks_path(fixture))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn write_fake_cli(fixture: &TestHarness, name: &str, hang: bool) -> std::path::PathBuf {
    write_fake_cli_with_origin_gate(fixture, name, hang, false)
}

fn write_fake_haiku_cli(fixture: &TestHarness, supports_agents: bool) {
    let path = write_fake_cli(fixture, "claude", false);
    let script = std::fs::read_to_string(&path).unwrap();
    let probes = fixture.root().join("help-probes.txt");
    let help = if supports_agents { "  --agents <json-or-file> Define custom agents" } else { "  --model <model> Main model" };
    #[cfg(windows)]
    let script = format!("if ($args.Count -eq 1 -and $args[0] -eq '--help') {{ [IO.File]::AppendAllText('{}', 'help' + [Environment]::NewLine); [Console]::Out.WriteLine('{help}'); exit 0 }}\r\n{script}", probes.display());
    #[cfg(unix)]
    let script = format!("#!/bin/sh\nif [ \"$1\" = '--help' ]; then printf 'help\\n' >> '{}'; printf '%s\\n' '{help}'; exit 0; fi\n{}", probes.display(), script.strip_prefix("#!/bin/sh\n").unwrap());
    std::fs::write(path, script).unwrap();
}

fn haiku_cli_args(fixture: &TestHarness) -> Vec<String> {
    let raw = std::fs::read_to_string(fixture.root().join("ws/claude-args.json")).unwrap();
    #[cfg(windows)]
    { serde_json::from_str(&raw).unwrap() }
    #[cfg(unix)]
    { raw.lines().map(str::to_string).collect() }
}

#[tokio::test]
async fn fixed_instructions_claude_are_staged_on_fresh_and_resumed_turns() {
    let fixture = TestHarness::new().unwrap();
    write_fake_cli(&fixture, "claude", false);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    let state = app.state::<AppState>();
    let mut ledger = serde_json::json!({"version":1,"entries":[{
        "receipt":{"requestId":"root","runId":"policy-first","workspacePath":workspace,"session":null},
        "newEngine":"claude","conversationOwner":true,
        "fixedInstructions":{"version":"v1","text":"KEEP_FIXED_POLICY_中文😀"}
    }]});
    state.db.plugin_kv_set("workbench", "__host_tasks_v1:index", &ledger).unwrap();
    for (run, session) in [("policy-first", None), ("policy-resume", Some("fake-session-123"))] {
        events.lock().unwrap().clear();
        if session.is_some() {
            let reference = serde_json::json!({"engine":"claude","sessionId":"fake-session-123","workspacePath":workspace});
            ledger["entries"][0]["receipt"]["session"] = reference.clone();
            ledger["entries"][0]["conversationSession"] = reference;
            ledger["entries"][0]["sessionProven"] = Value::Bool(true);
            state.db.plugin_kv_set("workbench", "__host_tasks_v1:index", &ledger).unwrap();
        }
        engine::send_message(app.state::<AppState>(), "claude".into(), workspace.clone(), session.map(str::to_owned), "user-original".into(),
            None, Some("opus".into()), None, Some("manual".into()), None, Some(run.into()), None, None, None, None,).await.unwrap();
        wait_for_settlement(&app, &events).await;
        let system = std::fs::read_to_string(fixture.root().join("ws/claude-system.txt")).unwrap();
        assert_eq!(system.matches("KEEP_FIXED_POLICY_中文😀").count(), 1);
        assert!(system.contains("ccgui-html"), "native presentation must remain composed");
        let args = haiku_cli_args(&fixture);
        let at = args.iter().position(|a| a == "--append-system-prompt-file").unwrap();
        assert_eq!(args.iter().filter(|a| *a == "--append-system-prompt-file").count(), 1);
        assert!(!std::path::Path::new(&args[at + 1]).exists(), "staging must be cleaned after settlement");
    }
    let input = std::fs::read_to_string(fixture.root().join("ws/claude-tasks.ndjson")).unwrap();
    assert_eq!(input.lines().count(), 2);
    assert!(input.lines().all(|line| line.contains("user-original") && !line.contains("KEEP_FIXED_POLICY")));
}

#[tokio::test]
async fn fixed_instructions_claude_discussion_keeps_read_only_flags() {
    let fixture = TestHarness::new().unwrap();
    write_fake_cli(&fixture, "claude", false);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    let run = "sidechat-policy-discussion";
    app.state::<AppState>().db.plugin_kv_set("workbench", "__host_conversations_v1:discussion", &serde_json::json!({
        "snapshot":{"threadId":"discussion","workspacePath":workspace,"selection":{"engine":"claude"},"sessionRef":null},
        "runId":run,"fixedInstructions":{"version":"chat-v1","text":"DISCUSSION_FIXED_POLICY"}
    })).unwrap();
    engine::send_side_message(app.state::<AppState>(), "claude".into(), workspace, None, None, "read-only-question".into(),
        None, false, None, Some("opus".into()), None, None, Some(run.into()), None, None, None, None).await.unwrap();
    wait_for_settlement(&app, &events).await;
    let system = std::fs::read_to_string(fixture.root().join("ws/claude-system.txt")).unwrap();
    assert_eq!(system.matches("DISCUSSION_FIXED_POLICY").count(), 1);
    let args = haiku_cli_args(&fixture);
    assert!(args.windows(2).any(|pair| pair == ["--tools", "Read,Grep,Glob"]));
    assert!(args.iter().any(|arg| arg == "--strict-mcp-config"));
    assert!(!args.iter().any(|arg| arg == "--dangerously-skip-permissions"));
    let input = std::fs::read_to_string(fixture.root().join("ws/claude-tasks.ndjson")).unwrap();
    assert!(input.contains("read-only-question") && !input.contains("DISCUSSION_FIXED_POLICY"));
}

#[tokio::test]
async fn claude_sidechat_uses_the_parent_channel_and_its_native_history() {
    let fixture = TestHarness::new().unwrap();
    let bin = write_fake_cli(&fixture, "claude", false);
    let side_id = uuid::Uuid::new_v4().to_string();
    let script = std::fs::read_to_string(&bin).unwrap();
    std::fs::write(&bin, script.replace("fake-session-123", &side_id)).unwrap();
    let workspace = fixture.root().join("ws").to_string_lossy().into_owned();
    let parent = "sidechat-parent";
    let channel = "parent-claude-channel";
    let channel_home = fixture.root().join("custom-claude");
    let project_dir = channel_home.join("projects/fixture");
    std::fs::create_dir_all(&project_dir).unwrap();
    let source = project_dir.join(format!("{parent}.jsonl"));
    let original = "{\"type\":\"user\"}\n";
    std::fs::write(&source, original).unwrap();
    let local = ccgui_next_lib::config::LOCAL_PROVIDER_ID;
    std::fs::write(
        fixture.root().join(".ccgui-next/config.json"),
        serde_json::json!({ "claude": { "current": local, "providers": {
            (channel): { "name": "Parent", "env": { "CLAUDE_CONFIG_DIR": channel_home } }
        }}}).to_string(),
    ).unwrap();
    std::fs::write(
        fixture.root().join(".ccgui-next/settings.json"),
        serde_json::json!({ "leaderClaudeAccount": local }).to_string(),
    ).unwrap();
    let (app, events) = build_app(&fixture);
    let state = app.state::<AppState>();
    state.db.remember_session_provider("claude", parent, channel, 1).unwrap();

    engine::send_side_message(
        app.state::<AppState>(), "claude".into(), workspace.clone(), Some(parent.into()), None,
        "first side question".into(), None, false, Some("lossy fallback".into()),
        Some("opus".into()), Some("high".into()), Some(local.into()), Some("sidechat-fork-first".into()), None,
        Some("auto".into()), Some(true), None,
    ).await.unwrap();
    wait_for_settlement(&app, &events).await;
    let args = haiku_cli_args(&fixture);
    assert!(args.windows(2).any(|args| args == ["--resume", parent]));
    assert!(args.iter().any(|arg| arg == "--fork-session"));
    assert!(!args.iter().any(|arg| arg == "--tools"), "forked sidechat must keep native tools schema: {args:?}");
    assert!(!args.iter().any(|arg| arg == "--strict-mcp-config"), "forked sidechat must keep ambient MCP schema: {args:?}");
    let input = std::fs::read_to_string(fixture.root().join("ws/claude-tasks.ndjson")).unwrap();
    assert!(!input.contains("lossy fallback"));
    assert_eq!(std::fs::read_to_string(&source).unwrap(), original);
    let provider: String = state.db.0.lock().query_row(
        "SELECT provider_id FROM session_providers WHERE engine='claude' AND session_id=?1",
        [&side_id],
        |row| row.get(0),
    ).unwrap();
    assert_eq!(provider, channel);
    assert_eq!(
        state.db.session_claude_ultracode(&side_id).unwrap(),
        Some(true),
        "adopted forked sidechat must persist parent ultracode flag"
    );

    std::fs::remove_file(&source).unwrap();
    let error = engine::send_side_message(
        app.state::<AppState>(), "claude".into(), workspace.clone(), Some(parent.into()), None,
        "another side question".into(), None, false, Some("lossy fallback".into()),
        Some("opus".into()), Some("high".into()), Some(local.into()), Some("sidechat-fork-missing".into()), None,
        Some("auto".into()), None, None,
    ).await.err().expect("a native fork with no source history must fail");
    assert!(error.contains("parent history"), "{error}");
    assert_eq!(leader_marks(&fixture).len(), 1);
    engine::cleanup_side_session(
        app.state::<AppState>(), "claude".into(), side_id, workspace, Some(parent.into()),
    ).await.unwrap();
}

#[tokio::test]
async fn claude_btw_and_forked_sidechat_match_parent_cache_prefix_and_keep_read_only_guards() {
    if !in_coordinator_child("claude_btw_and_forked_sidechat_match_parent_cache_prefix_and_keep_read_only_guards") {
        return;
    }
    let fixture = TestHarness::new().unwrap();
    let bin = write_fake_cli(&fixture, "claude", false);
    let base_script = std::fs::read_to_string(&bin).unwrap();
    #[cfg(windows)]
    let capture = "$settingsIdx = [Array]::IndexOf([string[]]$args, '--settings')\r\n$settingsText = if ($settingsIdx -ge 0) { [IO.File]::ReadAllText($args[$settingsIdx + 1]) } else { '' }\r\n[IO.File]::WriteAllText('claude-settings.json', $settingsText)\r\n";
    #[cfg(unix)]
    let capture = "settings_file=''\nfor a in \"$@\"; do if [ \"$prev_s\" = 1 ]; then settings_file=\"$a\"; prev_s=0; elif [ \"$a\" = '--settings' ]; then prev_s=1; fi; done\nif [ -n \"$settings_file\" ]; then cat \"$settings_file\" > claude-settings.json; else : > claude-settings.json; fi\n";
    let patched = if cfg!(windows) {
        format!("{capture}{base_script}")
    } else {
        format!("#!/bin/sh\n{capture}{}", base_script.strip_prefix("#!/bin/sh\n").unwrap())
    };
    let parent = format!("parent-cache-{}", uuid::Uuid::new_v4());
    let btw_id = uuid::Uuid::new_v4().to_string();
    let side_id = uuid::Uuid::new_v4().to_string();
    std::fs::write(&bin, patched.replace("fake-session-123", &parent)).unwrap();

    let workspace = fixture.root().join("ws").to_string_lossy().into_owned();
    let channel = "parent-claude-channel";
    let channel_home = fixture.root().join("custom-claude");
    let project_dir = channel_home.join("projects/fixture");
    std::fs::create_dir_all(&project_dir).unwrap();
    let source = project_dir.join(format!("{parent}.jsonl"));
    std::fs::write(&source, "{\"type\":\"user\"}\n").unwrap();
    let local = ccgui_next_lib::config::LOCAL_PROVIDER_ID;
    std::fs::write(
        fixture.root().join(".ccgui-next/config.json"),
        serde_json::json!({ "claude": { "current": local, "providers": {
            (channel): { "name": "Parent", "env": { "CLAUDE_CONFIG_DIR": channel_home } }
        }}}).to_string(),
    ).unwrap();
    let (app, events) = build_app(&fixture);
    let state = app.state::<AppState>();
    register_root_workspace(state.inner(), &workspace);
    install_recording_coordinator(&app);
    state.db.remember_session_provider("claude", &parent, channel, 1).unwrap();
    state.db.remember_claude_ultracode(&parent, true, 1).unwrap();

    // 1. Run parent main chat turn and capture its exact system prompt prefix.
    engine::send_message(
        app.state::<AppState>(), "claude".into(), workspace.clone(), Some(parent.clone()),
        "main prompt".into(), None, Some("opus".into()), Some("high".into()),
        Some("auto".into()), Some(channel.into()), Some("main-turn".into()),
        None, Some(true), None, None,
    ).await.unwrap();
    wait_for_settlement(&app, &events).await;
    let parent_system = std::fs::read_to_string(fixture.root().join("ws/claude-system.txt")).unwrap();
    assert!(parent_system.contains("ccgui-html"), "parent system prompt should include presentation block");

    // 2. Run /btw (`ephemeral=true`) with a different provider arg (`local`) and omitted ultracode:
    //    must inherit parent channel, parent ultracode, exact system prompt, native tools & MCP,
    //    and enforce read-only via `permissions.ask` without `disableAllHooks`.
    std::fs::write(&bin, patched.replace("fake-session-123", &btw_id)).unwrap();
    events.lock().unwrap().clear();
    engine::send_side_message(
        app.state::<AppState>(), "claude".into(), workspace.clone(), Some(parent.clone()), None,
        "quick btw question".into(), None, true, Some("lossy fallback".into()),
        Some("opus".into()), Some("high".into()), Some(local.into()),
        Some("btw-cache-prefix".into()), None, Some("auto".into()), None, None,
    ).await.unwrap();
    wait_for_settlement(&app, &events).await;
    let btw_system = std::fs::read_to_string(fixture.root().join("ws/claude-system.txt")).unwrap();
    assert_eq!(btw_system, parent_system, "/btw system prompt must match parent byte-for-byte");
    let btw_args = haiku_cli_args(&fixture);
    assert!(btw_args.windows(2).any(|w| w == ["--resume", parent.as_str()]));
    assert!(btw_args.iter().any(|a| a == "--fork-session"));
    assert!(btw_args.iter().any(|a| a == "--no-session-persistence"));
    assert!(btw_args.windows(2).any(|w| w == ["--permission-mode", "default"]));
    assert!(btw_args.windows(2).any(|w| w == ["--permission-prompt-tool", "stdio"]));
    assert!(btw_args.iter().any(|a| a == "--mcp-config"), "/btw must mount host ccgui MCP to match parent tools schema");
    assert!(!btw_args.iter().any(|a| a == "--tools"));
    assert!(!btw_args.iter().any(|a| a == "--strict-mcp-config"));
    assert!(!btw_args.iter().any(|a| a == "--dangerously-skip-permissions"));
    assert_eq!(btw_args.iter().filter(|a| *a == "--settings").count(), 1);
    let btw_settings: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture.root().join("ws/claude-settings.json")).unwrap()
    ).unwrap();
    assert_eq!(btw_settings["ultracode"], true);
    assert!(btw_settings.get("disableAllHooks").is_none());
    let ask = btw_settings["permissions"]["ask"].as_array().expect("permissions.ask array");
    assert!(ask.iter().any(|v| v == "Bash") && ask.iter().any(|v| v == "Edit") && ask.iter().any(|v| v == "mcp__*"));

    // 3. Persistent read-only sidechat when parent is in `plan` mode keeps `--permission-mode plan`.
    std::fs::write(&bin, patched.replace("fake-session-123", &side_id)).unwrap();
    events.lock().unwrap().clear();
    engine::send_side_message(
        app.state::<AppState>(), "claude".into(), workspace.clone(), Some(parent.clone()), None,
        "plan side question".into(), None, false, None,
        Some("opus".into()), Some("high".into()), Some(local.into()),
        Some("sidechat-plan-prefix".into()), None, Some("plan".into()), Some(true), None,
    ).await.unwrap();
    wait_for_settlement(&app, &events).await;
    let plan_system = std::fs::read_to_string(fixture.root().join("ws/claude-system.txt")).unwrap();
    assert_eq!(plan_system, parent_system);
    let plan_args = haiku_cli_args(&fixture);
    assert!(plan_args.windows(2).any(|w| w == ["--permission-mode", "plan"]));
    assert!(!plan_args.iter().any(|a| a == "--no-session-persistence"));
    assert!(!plan_args.iter().any(|a| a == "--tools"));
    assert!(!plan_args.iter().any(|a| a == "--strict-mcp-config"));

    // 4. /btw must fail loudly when parent history is absent (no silent lossy fallback).
    std::fs::remove_file(&source).unwrap();
    let error = engine::send_side_message(
        app.state::<AppState>(), "claude".into(), workspace.clone(), Some(parent.clone()), None,
        "btw missing parent".into(), None, true, Some("lossy fallback".into()),
        Some("opus".into()), Some("high".into()), Some(local.into()),
        Some("btw-missing-parent".into()), None, Some("auto".into()), None, None,
    ).await.err().expect("/btw with missing parent history must fail closed");
    assert!(error.contains("parent history"), "{error}");
    engine::cleanup_side_session(
        app.state::<AppState>(), "claude".into(), side_id, workspace, Some(parent),
    ).await.unwrap();
}

#[tokio::test]
async fn sidechat_does_not_start_a_new_agy_or_cursor_thread_when_the_native_fork_is_missing() {
    let fixture = TestHarness::new().unwrap();
    let workspace = fixture.root().join("ws").to_string_lossy().into_owned();
    let (app, events) = build_app(&fixture);
    let parent = uuid::Uuid::new_v4().to_string();
    for ephemeral in [false, true] {
        for (engine, missing) in [("agy", "parent conversation file not found"), ("cursor", "parent chat store.db not found")] {
            let kind = if ephemeral { "btw" } else { "sidechat" };
            let error = engine::send_side_message(
                app.state::<AppState>(), engine.into(), workspace.clone(), Some(parent.clone()), None,
                "side question".into(), None, ephemeral, Some("lossy fallback".into()),
                None, None, None, Some(format!("sidechat-missing-{kind}-{engine}")), None,
                None, None, None,
            ).await.err().expect("a native fork with no source history must fail");
            assert!(error.contains(missing), "{error}");
        }
    }
    assert!(events.lock().unwrap().is_empty());
    assert!(app.state::<AppState>().processes.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn codex_sidechat_asks_the_native_server_to_fork_without_a_local_index_entry() {
    let fixture = TestHarness::new().unwrap();
    write_fake_codex_responses(&fixture, vec![
        ("thread/fork", vec![serde_json::json!({
            "id": REPLY_ID, "error": { "code": -32602, "message": "parent thread unavailable" }
        })]),
    ]);
    let workspace = fixture.root().join("ws").to_string_lossy().into_owned();
    let (app, events) = build_app(&fixture);
    let parent = "unindexed-parent";
    for (ephemeral, run_id, permission) in [
        (false, "sidechat-codex-fork", Some("bypass".into())),
        (true, "sidechat-codex-btw-fork", None),
    ] {
        events.lock().unwrap().clear();
        engine::send_side_message(
            app.state::<AppState>(), "codex".into(), workspace.clone(), Some(parent.into()), None,
            "side question".into(), None, ephemeral, Some("lossy fallback".into()),
            Some("gpt-6".into()), None, None, Some(run_id.into()), permission,
            Some("bypass".into()), None, None,
        ).await.unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let settled = events.lock().unwrap().iter().any(|event| event["kind"] == "error")
                && app.state::<AppState>().processes.0.lock().unwrap().is_empty();
            if settled { break; }
            assert!(std::time::Instant::now() < deadline, "native fork error did not settle");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }
    let requests = fake_requests(&fixture);
    let forks: Vec<_> = requests.iter().filter(|request| request["method"] == "thread/fork").collect();
    assert_eq!(forks.len(), 2);
    assert_eq!(forks[0]["params"]["threadId"], parent);
    assert_eq!(forks[0]["params"]["excludeTurns"], true);
    assert_eq!(forks[1]["params"]["threadId"], parent);
    assert_eq!(forks[1]["params"]["ephemeral"], true);
    assert!(!requests.iter().any(|request| request["method"] == "thread/start" || request["method"] == "turn/start"));
}

#[tokio::test]
async fn codex_btw_and_forked_sidechat_match_parent_cache_prefix_and_sandbox() {
    if !in_coordinator_child("codex_btw_and_forked_sidechat_match_parent_cache_prefix_and_sandbox") {
        return;
    }
    let fixture = TestHarness::new().unwrap();
    let forked_id = format!("forked-codex-{}", uuid::Uuid::new_v4());
    let config_resp = serde_json::json!({
        "id": REPLY_ID,
        "result": {
            "config": {
                "web_search": null,
                "mcp_servers": { "fastctx": { "command": "fastctx" } }
            }
        }
    });
    write_fake_codex_responses(&fixture, vec![("config/read", vec![config_resp.clone()])]);
    let workspace = fixture.root().join("ws").to_string_lossy().into_owned();
    let (app, events) = build_app(&fixture);
    register_root_workspace(app.state::<AppState>().inner(), &workspace);
    install_recording_coordinator(&app);

    // 1. Main parent turn with bypass + priority tier -> capture exact developerInstructions.
    engine::send_message(
        app.state::<AppState>(), "codex".into(), workspace.clone(), None,
        "parent turn".into(), None, Some("gpt-6".into()), Some("high".into()),
        Some("bypass".into()), None, Some("codex-parent-turn".into()),
        None, None, None, Some("priority".into()),
    ).await.unwrap();
    wait_for_settlement(&app, &events).await;
    let parent_start = fake_requests(&fixture)
        .into_iter()
        .find(|r| r["method"] == "thread/start")
        .expect("parent thread/start");
    let parent_dev = parent_start["params"]["developerInstructions"]
        .as_str()
        .expect("parent developerInstructions")
        .to_string();
    assert!(parent_dev.contains("ccgui-html"));

    // 2. Forked /btw from that bypass parent -> must preserve features, user MCP, ccgui MCP,
    //    exact developerInstructions, priority tier, and web_search="live", while enforcing
    //    readOnly sandbox + on-request approval on both thread/fork and turn/start.
    write_fake_codex_responses(&fixture, vec![
        ("config/read", vec![config_resp]),
        ("thread/fork", vec![serde_json::json!({
            "id": REPLY_ID,
            "result": {
                "thread": { "id": forked_id, "ephemeral": true },
                "model": "gpt-6",
                "reasoningEffort": "high",
                "approvalPolicy": "on-request",
                "sandbox": { "type": "readOnly", "networkAccess": false }
            }
        })]),
        ("turn/start", vec![
            serde_json::json!({"id": REPLY_ID, "result": {"turn": {"id": "forked-codex-turn"}}}),
            serde_json::json!({"method": "item/agentMessage/delta", "params": {"threadId": forked_id, "turnId": "forked-codex-turn", "delta": "btw reply"}}),
            serde_json::json!({"method": "turn/completed", "params": {"threadId": forked_id, "turn": {"id": "forked-codex-turn", "status": "completed"}}}),
        ]),
    ]);
    events.lock().unwrap().clear();
    let req_path = fixture.root().join("ws/codex-requests.ndjson");
    let _ = std::fs::remove_file(&req_path);
    engine::send_side_message(
        app.state::<AppState>(), "codex".into(), workspace, Some("fake-codex-thread".into()), None,
        "btw question".into(), None, true, Some("lossy fallback".into()),
        Some("gpt-6".into()), Some("high".into()), None,
        Some("btw-codex-prefix".into()), None,
        Some("bypass".into()), None, Some("priority".into()),
    ).await.unwrap();
    wait_for_settlement(&app, &events).await;
    let raw_args = std::fs::read_to_string(fixture.root().join("ws/codex-args.json")).unwrap();
    #[cfg(windows)]
    let codex_args: Vec<String> = serde_json::from_str(&raw_args).unwrap();
    #[cfg(unix)]
    let codex_args: Vec<String> = raw_args.lines().map(str::to_string).collect();
    assert!(!codex_args.iter().any(|a| a.starts_with("features.") && a.ends_with("=false")),
        "forked Codex must not disable features: {codex_args:?}");
    assert!(!codex_args.iter().any(|a| a == "web_search=\"disabled\""),
        "forked Codex must not disable web_search: {codex_args:?}");
    assert!(!codex_args.iter().any(|a| a.contains("mcp_servers.fastctx.enabled=false")),
        "forked Codex must not disable user MCP servers: {codex_args:?}");
    assert!(codex_args.iter().any(|a| a.starts_with("mcp_servers.ccgui.command=")),
        "forked Codex must mount host ccgui MCP to match parent schema: {codex_args:?}");
    assert_codex_service_tier(&fixture, "priority");

    let btw_requests = fake_requests(&fixture);
    let fork = btw_requests.iter().find(|r| r["method"] == "thread/fork").expect("thread/fork");
    assert_eq!(fork["params"]["threadId"], "fake-codex-thread");
    assert_eq!(fork["params"]["excludeTurns"], true);
    assert_eq!(fork["params"]["ephemeral"], true);
    assert_eq!(fork["params"]["developerInstructions"], parent_dev);
    assert_eq!(fork["params"]["model"], "gpt-6");
    assert_eq!(fork["params"]["config"]["model_reasoning_effort"], "high");
    assert_eq!(fork["params"]["config"]["service_tier"], "priority");
    assert_eq!(fork["params"]["config"]["web_search"], "live");
    assert_eq!(fork["params"]["sandbox"], "read-only");
    assert_eq!(fork["params"]["approvalPolicy"], "on-request");
    let turn = btw_requests.iter().find(|r| r["method"] == "turn/start").expect("turn/start");
    assert_eq!(turn["params"]["approvalPolicy"], "on-request");
    assert_eq!(turn["params"]["sandboxPolicy"], serde_json::json!({"type": "readOnly", "networkAccess": false}));
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn haiku_assist_disabled_ignores_legacy_choices_without_changing_launch() {
    let fixture = TestHarness::new().unwrap();
    write_fake_haiku_cli(&fixture, true);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    let mut original = Vec::new();
    let mut original_system = String::new();
    for (index, (enabled, session)) in [(None, "session-a"), (Some(true), "session-a"), (None, "session-b"), (Some(false), "session-a")].into_iter().enumerate() {
        events.lock().unwrap().clear();
        engine::send_message(app.state::<AppState>(), "claude".into(), workspace.clone(), Some(session.into()), "fake task".into(),
            None, Some("opus".into()), Some("high".into()), Some("manual".into()), None, Some(format!("haiku-{index}")), None, None, enabled, None,).await.unwrap();
        wait_for_settlement(&app, &events).await;
        let mut args = haiku_cli_args(&fixture);
        let prompt_positions: Vec<_> = args.iter().enumerate()
            .filter_map(|(index, arg)| (arg == "--append-system-prompt-file").then_some(index))
            .collect();
        assert_eq!(prompt_positions.len(), 1, "expected exactly one staged system prompt flag");
        let prompt_index = prompt_positions[0] + 1;
        let prompt_path = std::path::Path::new(args.get(prompt_index).expect("system prompt flag requires a path"));
        assert_eq!(prompt_path.parent().unwrap(), fixture.root().join(".ccgui-next/leader-role-staging"),
            "system prompt must remain in fixture-owned staging");
        assert_eq!(prompt_path.extension().and_then(|value| value.to_str()), Some("txt"));
        uuid::Uuid::parse_str(prompt_path.file_stem().unwrap().to_str().unwrap()).expect("staged prompt filename must be a UUID");
        let system = std::fs::read_to_string(fixture.root().join("ws/claude-system.txt")).unwrap();
        if index == 0 {
            assert!(!system.is_empty(), "fake CLI must capture the staged system prompt");
            original_system = system;
        } else {
            assert_eq!(system, original_system, "Haiku toggles and session isolation must preserve system instructions");
        }
        // Only the per-send UUID path varies; compare every other argument unchanged.
        args[prompt_index] = "<fixture-staged-system-prompt>".into();
        assert!(args.windows(2).any(|w| w == ["--model", "opus"]));
        assert!(args.windows(2).any(|w| w == ["--permission-mode", "default"]));
        assert!(args.windows(2).any(|w| w == ["--effort", "high"]));
        assert!(!args.iter().any(|arg| arg == "--dangerously-skip-permissions"));
        assert!(!args.iter().any(|arg| arg == "--agents"), "legacy opt-in must not inject Haiku agents");
        if index == 0 { original = args.clone(); }
        if session == "session-a" { assert_eq!(args, original, "legacy choices must not change the launch arguments"); }
    }
    assert!(!fixture.root().join("help-probes.txt").exists(), "disabled assistance must not probe the CLI");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn haiku_assist_disabled_does_not_probe_or_reject_an_unsupported_cli() {
    let fixture = TestHarness::new().unwrap();
    write_fake_haiku_cli(&fixture, false);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    engine::send_message(app.state::<AppState>(), "claude".into(), workspace.clone(), None, "fake task".into(),
        None, Some("opus".into()), None, Some("manual".into()), None, Some("haiku-unsupported".into()), None, None, Some(true), None,).await.unwrap();
    wait_for_settlement(&app, &events).await;
    assert!(!haiku_cli_args(&fixture).iter().any(|arg| arg == "--agents"));
    events.lock().unwrap().clear();
    engine::send_message(app.state::<AppState>(), "claude".into(), workspace, None, "fake recovery".into(),
        None, Some("opus".into()), None, Some("manual".into()), None, Some("haiku-off-recovery".into()), None, None, Some(false), None,).await.unwrap();
    wait_for_settlement(&app, &events).await;
    assert!(!haiku_cli_args(&fixture).iter().any(|arg| arg == "--agents"));
    assert!(!fixture.root().join("help-probes.txt").exists(), "disabled assistance must not probe the CLI");
}

/// Holds the first protocol event and the final process exit independently,
/// allowing assertions while the actual reader's origin registration is live.
fn write_fake_cli_with_origin_gate(
    fixture: &TestHarness,
    name: &str,
    hang: bool,
    origin_gate: bool,
) -> std::path::PathBuf {
    let lines: Vec<Value> = if name == "omp" {
        vec![
            serde_json::json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"ok"}}),
            serde_json::json!({"type":"agent_end"}),
        ]
    } else if hang {
        vec![serde_json::json!({"type":"system","subtype":"init","session_id":"fake-hang-1"})]
    } else {
        vec![
            serde_json::json!({"type":"system","subtype":"init","session_id":"fake-session-123"}),
            serde_json::json!({"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hello "}}}),
            serde_json::json!({"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"from fake"}}}),
            serde_json::json!({"type":"result","subtype":"success","session_id":"fake-session-123","usage":{"input_tokens":10,"output_tokens":5}}),
        ]
    };
    let marks = leader_marks_path(fixture);
    #[cfg(windows)]
    let (path, script) = {
        let path = fixture.root().join("bin").join(format!("{name}.ps1"));
        let mut script = format!(
            "[IO.File]::WriteAllText('fixture-started.txt', '{name}')\r\n[IO.File]::WriteAllText('fixture-home.txt', $env:HOME)\r\n{}",
            record_leader_mark(&marks, name)
        );
        if name == "omp" {
            script.push_str("[IO.File]::WriteAllLines('omp-args.txt', [string[]]$args)\r\n");
        } else {
            script.push_str("[IO.File]::WriteAllText('claude-args.json', (ConvertTo-Json -Compress -InputObject @($args)))\r\n$roleIndex = [Array]::IndexOf([string[]]$args, '--append-system-prompt-file')\r\n$roleText = if ($roleIndex -ge 0) { [IO.File]::ReadAllText($args[$roleIndex + 1]) } else { '' }\r\n[IO.File]::WriteAllText('claude-system.txt', $roleText)\r\n$firstTask = [Console]::In.ReadLine()\r\n[IO.File]::AppendAllText('claude-tasks.ndjson', $firstTask + [Environment]::NewLine)\r\n");
        }
        if origin_gate {
            script.push_str("while (!(Test-Path 'origin-first-release')) { Start-Sleep -Milliseconds 10 }\r\n");
        }
        for line in &lines {
            script.push_str(&format!("[Console]::Out.WriteLine('{}')\r\n", line));
        }
        script.push_str("[Console]::Out.Flush()\r\n");
        if origin_gate {
            script.push_str("while (!(Test-Path 'origin-exit-release')) { Start-Sleep -Milliseconds 10 }\r\n");
        }
        if hang {
            script.push_str("Start-Sleep -Seconds 60\r\n");
        }
        (path, script)
    };
    #[cfg(unix)]
    let (path, script) = {
        let path = fixture.root().join("bin").join(name);
        let mut script = format!(
            "#!/bin/sh\nprintf '%s' '{name}' > fixture-started.txt\nprintf '%s' \"$HOME\" > fixture-home.txt\n{}",
            record_leader_mark(&marks, name)
        );
        if name == "omp" {
            script.push_str("printf '%s\\n' \"$@\" > omp-args.txt\n");
        } else {
            script.push_str("printf '%s\\n' \"$@\" > claude-args.json\nrolefile=''\nwhile [ \"$#\" -gt 0 ]; do\ncase \"$1\" in --append-system-prompt-file) shift; rolefile=\"$1\";; esac\nshift\ndone\nif [ -n \"$rolefile\" ]; then cat \"$rolefile\" > claude-system.txt; else : > claude-system.txt; fi\nread -r line\nprintf '%s\\n' \"$line\" >> claude-tasks.ndjson\n");
        }
        if origin_gate {
            script.push_str("while [ ! -f origin-first-release ]; do sleep 0.01; done\n");
        }
        for line in &lines {
            script.push_str(&format!("printf '%s\\n' '{}'\n", line));
        }
        if origin_gate {
            script.push_str("while [ ! -f origin-exit-release ]; do sleep 0.01; done\n");
        }
        if hang {
            script.push_str("sleep 60\n");
        }
        (path, script)
    };
    std::fs::write(&path, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    fixture.register_cli(name, &path).unwrap();
    path
}

// Fake app-server replies carry REPLY_ID, swapped for the request's own id: a
// managed role turn reads `config/read` before `thread/start`, shifting the
// sequence.
const REPLY_ID: u64 = 900_001;

fn auto_review_thread_reply() -> Value {
    serde_json::json!({"id":REPLY_ID,"result":{
        "thread":{"id":"fake-codex-thread"},
        "approvalPolicy":"on-request","approvalsReviewer":"auto_review",
        "sandbox":{"type":"workspaceWrite","writableRoots":[],"networkAccess":false,
            "excludeTmpdirEnvVar":false,"excludeSlashTmp":false},
        "activePermissionProfile":{"id":":workspace","extends":null},
    }})
}

fn write_fake_codex_app_server(fixture: &TestHarness) {
    write_fake_codex_responses(fixture, Vec::new());
}

fn write_fake_role_cursor(fixture: &TestHarness) {
    let root = dunce::simplified(fixture.root()).to_string_lossy();
    #[cfg(windows)]
    let (path,script) = (fixture.root().join("bin/cursor-agent.ps1"),format!(r#"
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$role = if ($env:CCGUI_LEADER_CHILD -eq '1') {{ 'collaborator' }} else {{ 'main' }}
$session = 'fixture-cursor-' + $role
[IO.File]::WriteAllText('{root}/cursor-' + $role + '-args.json', (ConvertTo-Json -Compress -InputObject @($args)))
[IO.File]::WriteAllText('{root}/cursor-' + $role + '-home.txt', $env:HOME)
[IO.File]::Copy((Join-Path $env:CURSOR_CONFIG_DIR 'cli-config.json'), '{root}/cursor-' + $role + '-settings.json', $true)
[IO.File]::Copy((Join-Path $env:CURSOR_CONFIG_DIR 'mcp.json'), '{root}/cursor-' + $role + '-mcp.json', $true)
[IO.File]::WriteAllText('{root}/cursor-' + $role + '-prompt.txt', [Console]::In.ReadToEnd())
[Console]::Out.WriteLine(('{{"type":"system","subtype":"init","session_id":"' + $session + '"}}'))
[Console]::Out.WriteLine('{{"type":"assistant","message":{{"content":[{{"type":"text","text":"role fixture reply"}}]}}}}')
[Console]::Out.Flush()
while (!(Test-Path ('{root}/release-cursor-' + $role))) {{ Start-Sleep -Milliseconds 20 }}
[Console]::Out.WriteLine(('{{"type":"result","subtype":"success","session_id":"' + $session + '","usage":{{"inputTokens":10,"outputTokens":5}}}}'))
[Console]::Out.Flush()
"#));
    #[cfg(unix)]
    let (path,script) = (fixture.root().join("bin/cursor-agent"),format!(r#"#!/bin/sh
role=main
[ "$CCGUI_LEADER_CHILD" = 1 ] && role=collaborator
printf '%s\n' "$@" > '{root}/cursor-'"$role"'-args.json'
printf '%s' "$HOME" > '{root}/cursor-'"$role"'-home.txt'
cat "$CURSOR_CONFIG_DIR/cli-config.json" > '{root}/cursor-'"$role"'-settings.json'
cat "$CURSOR_CONFIG_DIR/mcp.json" > '{root}/cursor-'"$role"'-mcp.json'
cat > '{root}/cursor-'"$role"'-prompt.txt'
printf '%s\n' '{{"type":"system","subtype":"init","session_id":"fixture-cursor-'"$role"'"}}'
printf '%s\n' '{{"type":"assistant","message":{{"content":[{{"type":"text","text":"role fixture reply"}}]}}}}'
while [ ! -f '{root}/release-cursor-'"$role" ]; do sleep 0.02; done
printf '%s\n' '{{"type":"result","subtype":"success","session_id":"fixture-cursor-'"$role"'","usage":{{"inputTokens":10,"outputTokens":5}}}}'
"#));
    std::fs::write(&path,script).unwrap();
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o755)).unwrap(); }
    fixture.register_cli("cursor-agent",&path).unwrap();
}

/// A real ACP peer: it negotiates supported config options and waits for the
/// host's filesystem callback response before completing the prompt. It never
/// writes the requested native output itself or invokes any installed model.
#[cfg(windows)]
fn write_fake_role_agy(fixture: &TestHarness) {
    let root=dunce::simplified(fixture.root()).to_string_lossy();
    let path=fixture.root().join("bin/agy.ps1");
    let script=format!(r#"
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$role = if ($env:CCGUI_LEADER_CHILD -eq '1') {{ 'collaborator' }} else {{ 'main' }}
$session = 'fixture-agy-' + $role
$mode='default'; $model='gemini-4-argon'; $thought='high'
[IO.File]::WriteAllText('{root}/agy-' + $role + '-home.txt', $env:HOME)
[IO.File]::Copy((Join-Path $env:HOME '.gemini/antigravity-cli/settings.json'), '{root}/agy-' + $role + '-settings.json', $true)
function Send-Frame($value) {{ [Console]::Out.WriteLine(($value | ConvertTo-Json -Compress -Depth 30)); [Console]::Out.Flush() }}
function Config-Options {{ return @(
    @{{id='mode';currentValue=$script:mode;options=@(@{{value='default'}},@{{value='plan'}},@{{value='accept-edits'}})}},
    @{{id='model';currentValue=$script:model;options=@(@{{value='gemini-4-argon'}})}},
    @{{id='thought_level';currentValue=$script:thought;options=@(@{{value='low'}},@{{value='medium'}},@{{value='high'}})}}
) }}
while ($null -ne ($line=[Console]::In.ReadLine())) {{
    [IO.File]::AppendAllText('{root}/agy-' + $role + '-requests.ndjson', $line + [Environment]::NewLine)
    $frame=$line | ConvertFrom-Json
    switch ($frame.method) {{
        'initialize' {{ Send-Frame @{{jsonrpc='2.0';id=$frame.id;result=@{{protocolVersion=1;agentCapabilities=@{{loadSession=$true;promptCapabilities=@{{image=$true}};_meta=@{{antigravity=@{{systemPrompt=@{{append=$true}}}}}}}}}}}} }}
        'session/new' {{ Send-Frame @{{jsonrpc='2.0';id=$frame.id;result=@{{sessionId=$session;configOptions=(Config-Options)}}}} }}
        'session/set_config_option' {{
            switch ($frame.params.configId) {{ 'mode' {{$script:mode=$frame.params.value}} 'model' {{$script:model=$frame.params.value}} 'thought_level' {{$script:thought=$frame.params.value}} }}
            Send-Frame @{{jsonrpc='2.0';id=$frame.id;result=@{{configOptions=(Config-Options)}}}}
        }}
        'session/prompt' {{
            Send-Frame @{{jsonrpc='2.0';id='fixture-native-write';method='fs/write_text_file';params=@{{sessionId=$session;path=('{root}/ws/native-' + $role + '.txt');content=('native ' + $role)}}}}
            $permission=[Console]::In.ReadLine()
            [IO.File]::WriteAllText('{root}/agy-' + $role + '-permission.json',$permission)
            Send-Frame @{{jsonrpc='2.0';method='session/update';params=@{{sessionId=$session;update=@{{sessionUpdate='agent_message_chunk';content=@{{type='text';text='role fixture reply'}}}}}}}}
            while (!(Test-Path ('{root}/release-agy-' + $role))) {{ Start-Sleep -Milliseconds 20 }}
            Send-Frame @{{jsonrpc='2.0';id=$frame.id;result=@{{stopReason='end_turn';usage=@{{inputTokens=10;outputTokens=5}}}}}}
        }}
        'session/close' {{ Send-Frame @{{jsonrpc='2.0';id=$frame.id;result=@{{}}}} }}
        default {{ if ($null -ne $frame.id) {{ Send-Frame @{{jsonrpc='2.0';id=$frame.id;error=@{{code=-32601;message='Unexpected fixture method'}}}} }} }}
    }}
}}
"#);
    std::fs::write(&path,script).unwrap();
    fixture.register_cli("agy",&path).unwrap();
}

/// Resuming fails the way Codex does while another process holds the thread.
fn write_fake_codex_held_elsewhere(fixture: &TestHarness, thread: &str) {
    write_fake_codex_responses(
        fixture,
        vec![(
            "thread/resume",
            vec![serde_json::json!({"id":REPLY_ID,"error":{"code":-32600,
                "message":format!("thread {thread} already has an active writer")}})],
        )],
    );
}

fn write_fake_codex_responses(fixture: &TestHarness, extra: Vec<(&str, Vec<Value>)>) {
    let mut responses = vec![
        ("initialize", vec![serde_json::json!({"id":REPLY_ID,"result":{}})]),
        ("config/read", vec![serde_json::json!({"id":REPLY_ID,"result":{"config":{}}})]),
        ("model/list", vec![serde_json::json!({"id":REPLY_ID,"result":{"data":[]}})]),
        ("thread/start", vec![auto_review_thread_reply()]),
        ("experimentalFeature/list", vec![serde_json::json!({"id":REPLY_ID,"result":{
            "data":[{"name":"guardian_approval","enabled":true}],"nextCursor":null,
        }})]),
        ("turn/start", vec![
            serde_json::json!({"id":REPLY_ID,"result":{"turn":{"id":"fake-codex-turn"}}}),
            serde_json::json!({"method":"item/agentMessage/delta","params":{"threadId":"fake-codex-thread","turnId":"fake-codex-turn","delta":"isolated codex"}}),
            serde_json::json!({"method":"turn/completed","params":{"threadId":"fake-codex-thread","turn":{"id":"fake-codex-turn","status":"completed"}}}),
        ]),
    ];
    responses.retain(|(method, _)| !extra.iter().any(|(override_method, _)| method == override_method));
    responses.extend(extra);
    let mark = record_leader_mark(&leader_marks_path(fixture), "codex");
    // Discovery may invoke this shim from Cargo's own cwd. Keep its evidence
    // inside this test's workspace and capture only actual app-server launches.
    let trace_path = fixture.root().join("ws");
    let trace_dir = dunce::simplified(&trace_path).to_string_lossy();
    #[cfg(windows)]
    let trace_dir = trace_dir.replace('\'', "''");
    #[cfg(unix)]
    let trace_dir = trace_dir.replace('\'', "'\"'\"'");
    #[cfg(windows)]
    let mark = format!("{mark}if ($args -notcontains 'app-server') {{ exit 0 }}\r\n");
    #[cfg(unix)]
    let mark = format!("{mark}fixture_server=0\nfor arg in \"$@\"; do [ \"$arg\" = app-server ] && fixture_server=1; done\n[ \"$fixture_server\" = 1 ] || exit 0\n");
    // The mock's config/read must reflect the actual CLI overrides, including
    // their last-value-wins ordering. Returning an unconditional "safe" config
    // would conceal a missing final role restriction in the real launch path.
    #[cfg(windows)]
    let config_reader = r#"
$launchOverrides = @()
for ($i = 0; $i -lt ($args.Count - 1); $i++) {
    if ($args[$i] -eq '-c') { $launchOverrides += $args[$i + 1]; $i++ }
}
function Apply-FixtureConfig($config) {
    foreach ($override in $launchOverrides) {
        $parts = $override -split '=', 2
        $key = $parts[0]
        if ($parts.Count -ne 2) { throw 'invalid fixture CLI config override' }
        # Only protocol-visible scalar/array overrides are needed by this fake.
        # Inline MCP env tables remain in the recorded argv; the ccgui command
        # and individual enabled/tool entries below establish its actual mount.
        if ($key -notmatch '^(features\.[^.]+|notify|approval_policy|sandbox_mode|allow_login_shell|mcp_servers\.ccgui\.(command|args|enabled|required|enabled_tools))$') { continue }
        $raw = $parts[1]
        if ($raw -eq '[]') { $value = @() } else { $value = ConvertFrom-Json -InputObject $raw -ErrorAction Stop }
        $keys = $key.Split('.')
        $node = $config
        for ($j = 0; $j -lt $keys.Count - 1; $j++) {
            $part = $keys[$j]
            if ($null -eq $node.PSObject.Properties[$part]) { $node | Add-Member -NotePropertyName $part -NotePropertyValue ([pscustomobject]@{}) }
            $node = $node.$part
        }
        $node | Add-Member -NotePropertyName $keys[-1] -NotePropertyValue $value -Force
    }
}
"#;
    #[cfg(unix)]
    let config_reader = r#"
fixture_config=''
fixture_features=''
fixture_server=''
fixture_override=0
for fixture_arg in "$@"; do
    if [ "$fixture_override" = 1 ]; then
        fixture_override=0
        fixture_key=${fixture_arg%%=*}
        fixture_value=${fixture_arg#*=}
        case "$fixture_key" in
            features.*) fixture_features="$fixture_features\"${fixture_key#features.}\":$fixture_value," ;;
            notify|approval_policy|sandbox_mode|allow_login_shell) fixture_config="$fixture_config\"$fixture_key\":$fixture_value," ;;
            mcp_servers.ccgui.command|mcp_servers.ccgui.args|mcp_servers.ccgui.enabled|mcp_servers.ccgui.required|mcp_servers.ccgui.enabled_tools)
                fixture_server="$fixture_server\"${fixture_key#mcp_servers.ccgui.}\":$fixture_value," ;;
        esac
    elif [ "$fixture_arg" = '-c' ]; then fixture_override=1; fi
done
if [ -n "$fixture_features" ]; then fixture_config="$fixture_config\"features\":{${fixture_features%,}},"; fi
if [ -n "$fixture_server" ]; then fixture_config="$fixture_config\"mcp_servers\":{\"ccgui\":{${fixture_server%,}}},"; fi
"#;
    #[cfg(windows)]
    let (path, mut script) = (
        fixture.root().join("bin/codex.ps1"),
        // The app-server protocol is UTF-8 even when Windows defaults stdin to
        // CP936. A multibyte prompt must not consume a JSON escape character.
        format!("[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)\r\n[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)\r\n{mark}[IO.File]::WriteAllText('{trace_dir}/codex-args.json', (ConvertTo-Json -Compress -InputObject @($args)))\r\n{config_reader}\r\nwhile ($null -ne ($line = [Console]::In.ReadLine())) {{\r\n[IO.File]::AppendAllText('{trace_dir}/codex-requests.ndjson', $line + [Environment]::NewLine)\r\n$frame = $line | ConvertFrom-Json\r\nswitch ($frame.method) {{\r\n"),
    );
    #[cfg(unix)]
    let (path, mut script) = (
        fixture.root().join("bin/codex"),
        format!("#!/bin/sh\n{mark}printf '%s\\n' \"$@\" > '{trace_dir}/codex-args.json'\n{config_reader}\nwhile IFS= read -r line; do\nprintf '%s\\n' \"$line\" >> '{trace_dir}/codex-requests.ndjson'\nid=$(printf '%s' \"$line\" | sed -n 's/.*\"id\":\\([^,}}]*\\).*/\\1/p')\ncase \"$line\" in\n"),
    );
    for (method, frames) in responses {
        #[cfg(windows)]
        script.push_str(&format!("'{method}' {{\r\n"));
        #[cfg(unix)]
        script.push_str(&format!("*'\"method\":\"{method}\"'*)\n"));
        for frame in frames {
            if method == "config/read" && frame.pointer("/result/config").is_some() {
                #[cfg(windows)]
                script.push_str(&format!("$reply = '{frame}' | ConvertFrom-Json\r\n$reply.id = $frame.id\r\nApply-FixtureConfig $reply.result.config\r\n[Console]::Out.WriteLine(($reply | ConvertTo-Json -Compress -Depth 30))\r\n"));
                #[cfg(unix)]
                {
                    let frame = frame.to_string().replacen("\"config\":{", "\"config\":{FIXTURE_CONFIG_PREFIX", 1);
                    script.push_str(&format!("printf '%s\\n' '{frame}' | sed \"s|FIXTURE_CONFIG_PREFIX|$fixture_config|; s/\\\"id\\\":{REPLY_ID}/\\\"id\\\":$id/\"\n"));
                }
                continue;
            }
            if matches!(method,"thread/start"|"thread/resume") && frame.pointer("/result/thread").is_some() {
                let role_reply=|sandbox: &str| {
                    let mut reply=frame.clone();
                    reply["result"]["approvalPolicy"]=serde_json::json!("never");
                    reply["result"]["approvalsReviewer"]=serde_json::json!("user");
                    reply["result"]["sandbox"]=if sandbox=="read-only" {
                        serde_json::json!({"type":"readOnly","networkAccess":false})
                    } else {
                        serde_json::json!({"type":"workspaceWrite","writableRoots":[],"networkAccess":false,
                            "excludeTmpdirEnvVar":true,"excludeSlashTmp":true})
                    };
                    reply["result"]["activePermissionProfile"]["id"]=serde_json::json!(if sandbox=="read-only" {":read-only"} else {":workspace"});
                    reply
                };
                let read_only=role_reply("read-only");
                let writable=role_reply("workspace-write");
                #[cfg(windows)]
                script.push_str(&format!("$replyText = if ($frame.params.sandbox -eq 'read-only') {{ '{read_only}' }} elseif ($frame.params.sandbox -eq 'workspace-write') {{ '{writable}' }} else {{ '{frame}' }}\r\n[Console]::Out.WriteLine($replyText.Replace('\"id\":{REPLY_ID}', '\"id\":' + ($frame.id | ConvertTo-Json -Compress)))\r\n"));
                #[cfg(unix)]
                script.push_str(&format!("case \"$line\" in\n*'\"sandbox\":\"read-only\"'*) reply='{read_only}';;\n*'\"sandbox\":\"workspace-write\"'*) reply='{writable}';;\n*) reply='{frame}';;\nesac\nprintf '%s\\n' \"$reply\" | sed \"s/\\\"id\\\":{REPLY_ID}/\\\"id\\\":$id/\"\n"));
                continue;
            }
            #[cfg(windows)]
            script.push_str(&format!(
                "[Console]::Out.WriteLine('{frame}'.Replace('\"id\":{REPLY_ID}', '\"id\":' + ($frame.id | ConvertTo-Json -Compress)))\r\n"
            ));
            #[cfg(unix)]
            script.push_str(&format!(
                "printf '%s\\n' '{frame}' | sed \"s/\\\"id\\\":{REPLY_ID}/\\\"id\\\":$id/\"\n"
            ));
        }
        #[cfg(windows)]
        script.push_str("[Console]::Out.Flush()\r\n}\r\n");
        #[cfg(unix)]
        script.push_str(";;\n");
    }
    #[cfg(windows)]
    script.push_str("}\r\n}\r\n");
    #[cfg(unix)]
    script.push_str("esac\ndone\n");
    std::fs::write(&path, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    fixture.register_cli("codex", &path).unwrap();
}

fn assert_fixture_started(fixture: &TestHarness, name: &str) {
    let workspace = fixture.root().join("ws");
    assert_eq!(
        std::fs::read_to_string(workspace.join("fixture-started.txt")).unwrap(),
        name
    );
    let child_home = std::fs::read_to_string(workspace.join("fixture-home.txt")).unwrap();
    assert_eq!(std::fs::canonicalize(child_home).unwrap(), fixture.root());
    assert_eq!(
        ccgui_next_lib::paths::settings_path(),
        fixture.root().join(".ccgui-next/settings.json")
    );
}

async fn wait_for_settlement(
    app: &tauri::App<tauri::test::MockRuntime>,
    events: &Arc<Mutex<Vec<Value>>>,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let collected = events.lock().unwrap().clone();
        assert!(
            !collected.iter().any(|event| event["kind"] == "error"),
            "unexpected engine error: {collected:?}"
        );
        let done = collected.iter().any(|event| event["kind"] == "done");
        if done
            && app
                .state::<AppState>()
                .processes
                .0
                .lock()
                .unwrap()
                .is_empty()
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "run did not publish done and drain its process registry"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

fn build_app(
    fixture: &TestHarness,
) -> (tauri::App<tauri::test::MockRuntime>, Arc<Mutex<Vec<Value>>>) {
    let home = fixture.root();
    let app = tauri::test::mock_builder()
        .invoke_handler(tauri::generate_handler![engine::send_message])
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    let handle = Arc::new(app.handle().clone());
    let emitter: Arc<dyn Emit> = Arc::new(FixtureEmitter(Arc::downgrade(&handle)));
    fixture.keep_alive(Arc::clone(&handle));
    let state = AppState {
        db: Arc::new(Db::open_at(&home.join("app.db")).unwrap()),
        sink: EventSink::new(Arc::clone(&emitter)),
        terminal_sink: EventSink::with_name(
            Arc::clone(&emitter),
            ccgui_next_lib::terminal::TERMINAL_OUTPUT_EVENT,
        ),
        plugin_sink: EventSink::with_name(
            Arc::clone(&emitter),
            ccgui_next_lib::event_sink::PLUGIN_AGENT_EVENT_NAME,
        ),
        mission_sink: EventSink::with_name(
            Arc::clone(&emitter),
            ccgui_next_lib::event_sink::MISSION_AGENT_EVENT_NAME,
        ),
        terminals: ccgui_next_lib::terminal::TerminalRegistry::default(),
        processes: Arc::new(ProcessRegistry::default()),
        emitters: ccgui_next_lib::event_sink::BroadcastEmit::new(emitter),
        web: ccgui_next_lib::web::WebAccessState::default(),
        relay: ccgui_next_lib::relay::RelayState::default(),
        dsh_host: Arc::new(ccgui_next_lib::dsh_host::DshHostState::default()),
        agy_acp: Arc::new(ccgui_next_lib::engine::agy_acp::AgyAcpState::default()),
        opencode_server: std::sync::Arc::new(
            ccgui_next_lib::engine::opencode_server::OpencodeServerState::default(),
        ),
        worktree_creations: ccgui_next_lib::git_worktree::CreationRegistry::default(),
    };
    app.manage(state);
    app.manage(ConfigStore::default());
    fixture.track_processes(Arc::clone(&app.state::<AppState>().processes));
    fixture.track_agy_service(Arc::clone(&app.state::<AppState>().agy_acp));
    fixture
        .track_database(Arc::clone(&app.state::<AppState>().db))
        .unwrap();

    let events: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&events);
    handle.listen_any(ENGINE_EVENT_NAME, move |event: tauri::Event| {
        if let Ok(batch) = serde_json::from_str::<Vec<Value>>(event.payload()) {
            captured.lock().unwrap().extend(batch);
        }
    });
    (app, events)
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn isolated_agents_cannot_resume_managed_task_sessions() {
    let fixture = TestHarness::new().unwrap();
    write_fake_cli(&fixture, "claude", false);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    let state = app.state::<AppState>();
    ccgui_next_lib::leader::prepare_run(&state.db, "schema-only", "pi", None, &workspace, None).unwrap();
    state.db.0.lock().execute(
        "INSERT INTO leader_branches(id,parent_engine,parent_session_id,workspace_path,engine,session_id,state,record_json,permission)
         VALUES('root-owned-child','claude','managed-root',?1,'claude','another-managed-child','completed','{}','manual')",
        [&workspace],
    ).unwrap();
    state.db.0.lock().execute(
        "INSERT INTO leader_branches(id,parent_engine,parent_session_id,workspace_path,engine,session_id,state,record_json,permission)
         VALUES('fixture-child','claude','root-with-children',?1,'claude','managed-child','completed','{}','manual')",
        [&workspace],
    ).unwrap();
    // A constrained GUI chat is now an ordinary local source with reduced native
    // tools and an authenticated host bridge. Independent plugin/mission sources
    // still cannot adopt any managed main or collaboration identity.
    for source in [Source::Plugin, Source::Mission] {
        for branch_state in ["completed", "running", "waiting", "reclaiming", "reclaimed"] {
            state.db.0.lock().execute("UPDATE leader_branches SET state=?1 WHERE id='fixture-child'", [branch_state]).unwrap();
            for session in ["managed-root", "managed-child", "root-with-children"] {
                if session == "root-with-children" && branch_state == "reclaimed" { continue; }
                let result = engine::isolated_send_test_support::send(
                    state.inner(), source, "claude".into(), format!("{workspace}/."), Some(session.into()),
                    format!("isolated-managed-{source:?}-{branch_state}-{session}"),
                ).await;
                let error = result.err().unwrap_or_else(|| panic!("isolated source {source:?} resumed {session}/{branch_state}"));
                assert!(error.contains("managed"), "wrong rejection: {error}");
                assert_eq!(state.processes.active_run_count(), 0);
                assert!(!fixture.root().join("ws/fixture-started.txt").exists());
            }
        }
    }
    assert!(events.lock().unwrap().is_empty());
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn ordinary_isolated_agents_keep_their_own_events_and_ignore_legacy_role_markers() {
    let fixture = TestHarness::new().unwrap();
    write_fake_cli(&fixture, "claude", false);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, chat_events) = build_app(&fixture);
    let state = app.state::<AppState>();
    ccgui_next_lib::leader::prepare_run(&state.db, "schema-only", "pi", None, &workspace, None).unwrap();
    state.db.0.lock().execute(
        "INSERT INTO leader_roles(engine,session_id,workspace_path,enabled) VALUES('claude','disabled-root',?1,0)", [&workspace],
    ).unwrap();
    state.db.0.lock().execute(
        "INSERT INTO leader_roles(engine,session_id,workspace_path,enabled) VALUES('claude','legacy-enabled-root',?1,1)", [&workspace],
    ).unwrap();
    for (source, event_name) in [(Source::Plugin, ccgui_next_lib::event_sink::PLUGIN_AGENT_EVENT_NAME),
        (Source::Mission, ccgui_next_lib::event_sink::MISSION_AGENT_EVENT_NAME)] {
        let events = Arc::new(Mutex::new(Vec::<Value>::new()));
        let captured = Arc::clone(&events);
        let listener = app.listen_any(event_name, move |event| {
            if let Ok(batch) = serde_json::from_str::<Vec<Value>>(event.payload()) {
                captured.lock().unwrap().extend(batch);
            }
        });
        for session in [None, Some("disabled-root".into()), Some("legacy-enabled-root".into())] {
            let run = format!("isolated-normal-{source:?}-{}", session.as_deref().unwrap_or("fresh"));
            engine::isolated_send_test_support::send(state.inner(), source, "claude".into(), workspace.clone(), session, run.clone()).await
                .unwrap_or_else(|error| panic!("normal isolated send failed: {error}"));
            wait_for_settlement(&app, &events).await;
            assert_fixture_started(&fixture, "claude");
            let collected = events.lock().unwrap();
            assert!(collected.iter().any(|event| event["runId"] == run && event["kind"] == "done"));
            assert!(collected.iter().all(|event| event.get("leader").is_none()));
        }
        app.unlisten(listener);
    }
    assert!(chat_events.lock().unwrap().is_empty());
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn cancelling_an_isolated_launch_releases_its_reservation() {
    let fixture = TestHarness::new().unwrap();
    write_fake_cli(&fixture, "claude", true);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, chat_events) = build_app(&fixture);
    let state = app.state::<AppState>();
    let events = Arc::new(Mutex::new(Vec::<Value>::new()));
    let captured = Arc::clone(&events);
    app.listen_any(ccgui_next_lib::event_sink::PLUGIN_AGENT_EVENT_NAME, move |event| {
        if let Ok(batch) = serde_json::from_str::<Vec<Value>>(event.payload()) {
            captured.lock().unwrap().extend(batch);
        }
    });
    engine::isolated_send_test_support::send(state.inner(), Source::Plugin, "claude".into(), workspace.clone(), None, "isolated-previous".into()).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if events.lock().unwrap().iter().any(|event| event["kind"] == "session") { break; }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }).await.expect("fake previous process did not announce its session");
    let result = tokio::time::timeout(std::time::Duration::from_millis(100),
        engine::isolated_send_test_support::send(state.inner(), Source::Plugin, "claude".into(), workspace,
            Some("fake-hang-1".into()), "isolated-cancelled".into())).await;
    assert!(result.is_err(), "launch did not wait for the previous fake process");
    assert!(!state.processes.0.lock().unwrap().contains_key("isolated-cancelled"));
    assert_eq!(state.processes.active_run_count(), 1);
    assert!(chat_events.lock().unwrap().is_empty());
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn own_transport_isolated_agents_do_not_emit_chat_events() {
    let fixture = TestHarness::new().unwrap();
    write_fake_codex_app_server(&fixture);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, chat_events) = build_app(&fixture);
    for (source, event_name) in [(Source::Plugin, ccgui_next_lib::event_sink::PLUGIN_AGENT_EVENT_NAME),
        (Source::Mission, ccgui_next_lib::event_sink::MISSION_AGENT_EVENT_NAME)] {
        let events = Arc::new(Mutex::new(Vec::<Value>::new()));
        let mut listeners = Vec::new();
        for name in [ENGINE_EVENT_NAME, event_name] {
            let captured = Arc::clone(&events);
            listeners.push(app.listen_any(name, move |event| {
                if let Ok(batch) = serde_json::from_str::<Vec<Value>>(event.payload()) {
                    captured.lock().unwrap().extend(batch);
                }
            }));
        }
        let run = format!("isolated-own-{source:?}");
        engine::isolated_send_test_support::send(app.state::<AppState>().inner(), source, "codex".into(), workspace.clone(), None, run.clone()).await
            .unwrap_or_else(|error| panic!("fake app-server launch failed: {error}"));
        wait_for_settlement(&app, &events).await;
        assert!(chat_events.lock().unwrap().is_empty(), "isolated app-server events reached the chat sink");
        assert!(events.lock().unwrap().iter().any(|event| event["runId"] == run && event["kind"] == "delta"));
        for listener in listeners { app.unlisten(listener); }
    }
    engine::send_message(
        app.state::<AppState>(), "codex".into(), workspace, None, "ordinary fixture".into(),
        None, None, None, None, None, Some("ordinary-own-chat".into()), None,
        None, None, None,
    ).await.unwrap_or_else(|error| panic!("ordinary fake app-server launch failed: {error}"));
    wait_for_settlement(&app, &chat_events).await;
    assert!(chat_events.lock().unwrap().iter().any(|event| event["runId"] == "ordinary-own-chat" && event["kind"] == "delta"));
}

const COORDINATOR_CHILD: &str = "CCGUI_SEND_PATH_COORDINATOR_CHILD";

/// The Leader coordinator is a process-global OnceLock. A case that installs
/// it re-runs itself alone in a fresh copy of this test binary, so the real
/// coordinator never leaks into other send-path cases. True inside that child.
fn in_coordinator_child(name: &str) -> bool {
    in_coordinator_child_with_env(name, &[])
}

fn in_isolated_role_child(name: &str) -> bool {
    in_coordinator_child_with_env(name, &[("CCGUI_TEST_AUTO_NATIVE_ROLE_ISOLATION", "1")])
}

fn in_coordinator_child_with_env(name: &str, envs: &[(&str, &str)]) -> bool {
    if std::env::var(COORDINATOR_CHILD).as_deref() == Ok(name) {
        return true;
    }
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    cmd.args([name, "--exact", "--nocapture", "--test-threads=1"])
        .env(COORDINATOR_CHILD, name);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let output = cmd.output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "isolated coordinator case {name} failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

/// Real coordinator over fixture state; reclamation only records deletions.
fn install_recording_coordinator(app: &tauri::App<tauri::test::MockRuntime>) -> Arc<Mutex<Vec<String>>> {
    let state = app.state::<AppState>();
    let deleted = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&deleted);
    let fixture_db = Arc::clone(&state.db);
    ccgui_next_lib::leader::install_test_coordinator(
        state.inner(),
        Arc::new(move |engine: &str, session: &str| {
            seen.lock().unwrap().push(format!("{engine}/{session}"));
            // Simulate the production deletion's cache removal in this fake
            // database; no native transcript or real HOME is touched.
            let conn = fixture_db.0.lock();
            conn.execute("DELETE FROM session_archives WHERE engine=?1 AND session_id=?2", [engine, session]).map_err(|e| e.to_string())?;
            conn.execute("DELETE FROM sessions WHERE engine=?1 AND session_id=?2", [engine, session]).map_err(|e| e.to_string())?;
            Ok(())
        }),
    )
    .unwrap();
    ccgui_next_lib::test_harness::init_host_relay(app.handle()).unwrap();
    deleted
}

fn capture(
    app: &tauri::App<tauri::test::MockRuntime>,
    name: &str,
) -> (Arc<Mutex<Vec<Value>>>, tauri::EventId) {
    let events = Arc::new(Mutex::new(Vec::<Value>::new()));
    let captured = Arc::clone(&events);
    let listener = app.listen_any(name, move |event| {
        if let Ok(batch) = serde_json::from_str::<Vec<Value>>(event.payload()) {
            captured.lock().unwrap().extend(batch);
        }
    });
    (events, listener)
}

async fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        while !ready() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

fn count(events: &Arc<Mutex<Vec<Value>>>, run: &str, kinds: &[&str]) -> usize {
    events
        .lock()
        .unwrap()
        .iter()
        .filter(|event| event["runId"] == run && kinds.iter().any(|kind| event["kind"] == *kind))
        .count()
}

fn routed_entry(run_id: &str, pid: u32) -> engine::ChildEntry {
    engine::ChildEntry::test_route(run_id, pid)
}

fn retired(run: &str) -> Option<bool> {
    ccgui_next_lib::leader::test_run_retired(run)
}

fn stored_branch(state: &AppState, branch: &str) -> Value {
    let raw: String = state.db.0.lock().query_row(
        "SELECT record_json FROM leader_branches WHERE id=?1", [branch], |row| row.get(0),
    ).unwrap();
    serde_json::from_str(&raw).unwrap()
}

fn register_root_workspace(state: &AppState, workspace: &str) {
    state.db.0.lock().execute("INSERT INTO workspaces(id,path,name) VALUES('first-root-ws',?1,'ws')", [workspace]).unwrap();
}

fn fake_requests(fixture: &TestHarness) -> Vec<Value> {
    std::fs::read_to_string(fixture.root().join("ws/codex-requests.ndjson"))
        .unwrap_or_default().lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

fn captured_host_server(fixture: &TestHarness, engine: &str, role: &str) -> Value {
    match engine {
        "claude" => {
            let args=haiku_cli_args(fixture);
            let config=args.windows(2).find(|pair|pair[0]=="--mcp-config").expect("native CLI lost its MCP bridge");
            let config:Value=serde_json::from_str(&config[1]).unwrap();
            config["mcpServers"]["ccgui"].clone()
        }
        "cursor" => {
            let config:Value=serde_json::from_str(&std::fs::read_to_string(fixture.root().join(format!("cursor-{role}-mcp.json"))).unwrap()).unwrap();
            config["mcpServers"]["ccgui"].clone()
        }
        "agy" => {
            let frames:Vec<Value>=std::fs::read_to_string(fixture.root().join(format!("agy-{role}-requests.ndjson")))
                .unwrap().lines().map(|line|serde_json::from_str(line).unwrap()).collect();
            let attach=frames.iter().find(|frame|frame["method"]=="session/new").unwrap();
            let token_path=attach["params"]["mcpServers"][0]["env"][0]["value"].as_str().unwrap();
            let token_path=dunce::canonicalize(token_path).unwrap();
            assert!(token_path.starts_with(dunce::simplified(fixture.root())),"MCP token file escaped its fixture");
            let config:Value=serde_json::from_str(&std::fs::read_to_string(token_path).unwrap()).unwrap();
            serde_json::json!({"env":{"CCGUI_HOST_CHAT_URL":config["url"],"CCGUI_HOST_CHAT_TOKEN":config["token"]}})
        }
        _=>panic!("unsupported captured MCP transport"),
    }
}

async fn host_rpc(server: &Value, method: &str, arguments: Value) -> (reqwest::StatusCode, Value) {
    // Use exactly the token delivered to the native CLI. Re-registering a run
    // here would mint authority after a revoked/failed native identity binding.
    let url = server["env"]["CCGUI_HOST_CHAT_URL"].as_str().unwrap();
    assert!(url.starts_with("http://127.0.0.1:"), "fixture must remain loopback-only");
    let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(5)).build().unwrap();
    let response = client.post(url)
        .bearer_auth(server["env"]["CCGUI_HOST_CHAT_TOKEN"].as_str().unwrap())
        .json(&serde_json::json!({"method":method,"arguments":arguments})).send().await.unwrap();
    let status = response.status();
    (status,response.json().await.unwrap())
}

#[tokio::test]
async fn constrained_gui_retains_collaboration_without_gaining_write_or_foreign_identity() {
    if !in_isolated_role_child("constrained_gui_retains_collaboration_without_gaining_write_or_foreign_identity") { return; }
    let fixture = TestHarness::new().unwrap();
    write_fake_cli(&fixture,"claude",true);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app,events) = build_app(&fixture);
    let state = app.state::<AppState>();
    register_root_workspace(state.inner(),&workspace);
    install_recording_coordinator(&app);
    let root_run="constrained-main";
    engine::isolated_send_test_support::send(state.inner(),Source::ConstrainedChat,"claude".into(),
        workspace.clone(),None,root_run.into()).await.unwrap();
    wait_until("constrained main native identity",||count(&events,root_run,&["session"])==1).await;
    let root_server=captured_host_server(&fixture,"claude","main");
    let (status,listed)=host_rpc(&root_server,"task_list",serde_json::json!({})).await;
    assert!(status.is_success(),"{listed}");
    assert_eq!(listed["result"]["branches"],serde_json::json!([]));
    let (_,write)=host_rpc(&root_server,"workspace_write",
        serde_json::json!({"path":"guarded.md","content":"must await authorized work"})).await;
    assert_eq!(write["result"]["status"],"dispatchRequired","{write}");
    assert!(!fixture.root().join("ws/guarded.md").exists(),"native tool allowlist reopened host writes");
    let args=haiku_cli_args(&fixture);
    assert!(args.windows(2).any(|pair|pair==["--tools","AskUserQuestion"]));
    assert!(!args.iter().any(|arg|arg=="--dangerously-skip-permissions"));

    // Reduced execution authority on the main session must not force its
    // explicitly assigned collaboration session into the same read-only mode.
    write_fake_cli(&fixture,"claude",false);
    let (status,spawned)=host_rpc(&root_server,"task_spawn",serde_json::json!({
        "request_id":"constrained-dispatch","engine":"claude","title":"bounded work","task":"Write only within the assigned fixture workspace"
    })).await;
    assert!(status.is_success(),"{spawned}");
    let run=spawned["result"]["branch"]["runId"].as_str().unwrap().to_string();
    wait_until("authorized collaborator retirement",||retired(&run)==Some(true)).await;
    let args=haiku_cli_args(&fixture);
    assert!(args.windows(2).any(|pair|pair==["--tools","Read,Grep,Glob,Edit,Write,AskUserQuestion"]),"authorized collaborator lost its bounded native file tools");
    assert!(args.windows(2).any(|pair|pair==["--permission-mode","acceptEdits"]));
    assert!(!args.iter().any(|arg|arg=="--dangerously-skip-permissions"));

    // An actual GUI continuation may resume its bound collaboration identity,
    // but its explicit allowlist still intersects both native and host writes.
    let cli=write_fake_cli(&fixture,"claude",true);
    let script=std::fs::read_to_string(&cli).unwrap().replace("fake-hang-1","fake-session-123");
    std::fs::write(&cli,script).unwrap();
    let child_run="constrained-collaboration";
    engine::isolated_send_test_support::send(state.inner(),Source::ConstrainedChat,"claude".into(),
        workspace.clone(),Some("fake-session-123".into()),child_run.into()).await.unwrap();
    wait_until("constrained collaborator identity",||count(&events,child_run,&["session"])==1).await;
    let child_server=captured_host_server(&fixture,"claude","collaborator");
    let (status,denied)=host_rpc(&child_server,"workspace_write",
        serde_json::json!({"path":"forbidden.txt","content":"no"})).await;
    assert!(!status.is_success(),"{denied}");
    assert!(!fixture.root().join("ws/forbidden.txt").exists());
    assert!(haiku_cli_args(&fixture).windows(2).any(|pair|pair==["--tools","AskUserQuestion"]));
    let before=leader_marks(&fixture).len();
    let foreign=fixture.root().join("foreign");
    std::fs::create_dir(&foreign).unwrap();
    let error=engine::isolated_send_test_support::send(state.inner(),Source::ConstrainedChat,"claude".into(),
        foreign.to_string_lossy().to_string(),Some("fake-session-123".into()),"forged-constrained-resume".into())
        .await.err().expect("a constrained GUI cannot adopt a collaboration session in another workspace");
    assert!(error.contains("identity")||error.contains("workspace"),"{error}");
    assert_eq!(leader_marks(&fixture).len(),before,"foreign identity launched a process");
    assert!(state.processes.0.lock().unwrap().contains_key(child_run),"rejected resume disturbed the legitimate run");
    for run in [root_run,child_run] {
        let processes=Arc::clone(&state.processes);
        assert!(tokio::task::spawn_blocking(move||processes.kill(run)).await.unwrap());
        wait_until("constrained run retirement",||retired(run)==Some(true)).await;
    }
}

async fn native_role_transport_case(name: &str, engine_name: &str) {
    if !in_isolated_role_child(name) { return; }
    let fixture=TestHarness::new().unwrap();
    match engine_name {
        "cursor" => write_fake_role_cursor(&fixture),
        #[cfg(windows)]
        "agy" => write_fake_role_agy(&fixture),
        _ => panic!("unsupported offline role fixture"),
    }
    let native_settings=fixture.root().join(if engine_name=="cursor" {
        ".cursor/cli-config.json"
    } else { ".gemini/antigravity-cli/settings.json" });
    std::fs::create_dir_all(native_settings.parent().unwrap()).unwrap();
    let permissive=serde_json::json!({"approvalMode":"unrestricted","agentMode":"yolo",
        "permissions":{"allow":["Shell(*)","Write(**)","command(*)"]}}).to_string();
    std::fs::write(&native_settings,&permissive).unwrap();
    let model=if engine_name=="agy" {"gemini-4-argon-high"} else {"fixture-cursor-model"};
    let mut settings=ccgui_next_lib::settings::read_settings().unwrap();
    settings.default_models.insert(engine_name.into(),model.into());
    settings.leader_allowed_models.insert(engine_name.into(),Some(vec![model.into()]));
    ccgui_next_lib::settings::persist_settings(&mut settings).unwrap();
    let workspace=fixture.root().join("ws").to_string_lossy().to_string();
    let (app,events)=build_app(&fixture);
    let state=app.state::<AppState>();
    register_root_workspace(state.inner(),&workspace);
    install_recording_coordinator(&app);
    let run=format!("role-main-{engine_name}");
    engine::ordinary_task_test_send(state.inner(),"main",engine_name.into(),workspace.clone(),None,run.clone()).await.unwrap();
    wait_until("native main role protocol",||count(&events,&run,&["delta","error"])>0).await;
    assert_eq!(count(&events,&run,&["error"]),0,"{:?}",events.lock().unwrap());
    let root_server=captured_host_server(&fixture,engine_name,"main");
    let (status,write)=host_rpc(&root_server,"workspace_write",
        serde_json::json!({"path":"role-plan.md","content":"本区文档验收 😀"})).await;
    assert!(status.is_success(),"{write}");
    assert_eq!(write["result"]["status"],"written","{write}");
    assert_eq!(std::fs::read_to_string(fixture.root().join("ws/role-plan.md")).unwrap(),"本区文档验收 😀");
    let (status,card)=host_rpc(&root_server,"workspace_execute",serde_json::json!({
        "path":"production.bin","program":"fixture-never-executed","args":[],
        "goal":"Create the synthetic production artifact","acceptance":"Only assigned workspace changes"
    })).await;
    assert!(status.is_success(),"{card}");
    assert_eq!(card["result"]["status"],"dispatchRequired","{card}");
    assert!(!fixture.root().join("ws/production.bin").exists());
    let (status,spawned)=host_rpc(&root_server,"task_spawn",serde_json::json!({
        "request_id":"native-role-assignment","engine":engine_name,"model":model,
        "title":"Native role fixture","task":"Return a bounded receipt from the assigned workspace"
    })).await;
    assert!(status.is_success(),"{spawned}");
    let branch=spawned["result"]["branch"]["id"].as_str().unwrap().to_string();
    let child_run=spawned["result"]["branch"]["runId"].as_str().unwrap().to_string();
    wait_until("native collaborator role protocol",||count(&events,&child_run,&["delta","error"])>0).await;
    assert_eq!(count(&events,&child_run,&["error"]),0,"{:?}",events.lock().unwrap());
    let child_server=captured_host_server(&fixture,engine_name,"collaborator");
    let permission:String=state.db.0.lock().query_row("SELECT permission FROM leader_branches WHERE id=?1",
        [&branch],|row|row.get(0)).unwrap();
    assert_eq!(permission,"auto","delegated execution must keep its independent raw authorization");
    let (status,write)=host_rpc(&child_server,"workspace_write",
        serde_json::json!({"path":"collaborator.rs","content":"// bounded collaborator artifact"})).await;
    assert!(status.is_success(),"engine={engine_name}; fixture={}; permission={permission}; branch={}; nativeCallback={}; result={write}",
        fixture.root().display(),stored_branch(state.inner(),&branch),
        std::fs::read_to_string(fixture.root().join("agy-collaborator-permission.json")).unwrap_or_default());
    assert_eq!(write["result"]["status"],"written");
    assert_eq!(std::fs::read_to_string(fixture.root().join("ws/collaborator.rs")).unwrap(),"// bounded collaborator artifact");
    let (status,rejected)=host_rpc(&child_server,"workspace_write",
        serde_json::json!({"path":"../outside.txt","content":"forbidden"})).await;
    // The authenticated relay accepted this request, then the workspace
    // operation returned a policy error in its durable response envelope.
    assert_eq!(status,reqwest::StatusCode::OK,"{rejected}");
    assert_eq!(rejected,serde_json::json!({"error":"The write target is outside this collaboration session's registered workspace"}));
    assert!(!fixture.root().join("outside.txt").exists());

    for role in ["main","collaborator"] {
        let captured:Value=serde_json::from_str(&std::fs::read_to_string(
            fixture.root().join(format!("{engine_name}-{role}-settings.json"))).unwrap()).unwrap();
        let home=std::fs::read_to_string(fixture.root().join(format!("{engine_name}-{role}-home.txt"))).unwrap();
        let home=dunce::canonicalize(home).unwrap();
        assert!(home.starts_with(dunce::simplified(fixture.root())));
        assert_ne!(home,dunce::simplified(fixture.root()));
        if engine_name=="cursor" {
            assert_eq!(captured["approvalMode"],"allowlist");
            assert_eq!(captured["sandbox"]["networkAccess"],"disabled");
            for denied in ["Shell(*)","Read(**)","Write(**)","WebFetch(*)"] {
                assert!(captured["permissions"]["deny"].as_array().unwrap().contains(&serde_json::json!(denied)));
            }
            let raw=std::fs::read_to_string(fixture.root().join(format!("cursor-{role}-args.json"))).unwrap();
            #[cfg(windows)] let args:Vec<String>=serde_json::from_str(&raw).unwrap();
            #[cfg(unix)] let args:Vec<String>=raw.lines().map(str::to_owned).collect();
            assert!(args.windows(2).any(|pair|pair==["--mode","plan"]));
            assert!(args.windows(2).any(|pair|pair==["--sandbox","enabled"]));
            assert!(!args.iter().any(|arg|matches!(arg.as_str(),"--force"|"--approve-mcps"|"--add-dir")));
            let prompt=std::fs::read_to_string(fixture.root().join(format!("cursor-{role}-prompt.txt"))).unwrap();
            assert!(prompt.contains(if role=="main" {"Role: 主会话 / main session"} else {"Role: 协作会话 / collaborator session"}));
            assert!(prompt.contains("workspace_execute"));
        } else {
            assert_eq!(captured["agentMode"],if role=="main" {"plan"} else {"accept-edits"});
            assert_eq!(captured["allowNonWorkspaceAccess"],false);
            assert_eq!(captured["enableTerminalSandbox"],true);
            assert!(captured["permissions"]["deny"].as_array().unwrap().contains(&serde_json::json!("command(*)")));
            let reply:Value=serde_json::from_str(&std::fs::read_to_string(fixture.root().join(format!("agy-{role}-permission.json"))).unwrap()).unwrap();
            assert_eq!(reply["id"],"fixture-native-write");
            let native=fixture.root().join(format!("ws/native-{role}.txt"));
            if role=="main" { assert!(reply.get("error").is_some(),"{reply}"); assert!(!native.exists()); }
            else { assert!(reply.get("result").is_some(),"{reply}"); assert_eq!(std::fs::read_to_string(native).unwrap(),"native collaborator"); }
            let requests:Vec<Value>=std::fs::read_to_string(fixture.root().join(format!("agy-{role}-requests.ndjson")))
                .unwrap().lines().map(|line|serde_json::from_str(line).unwrap()).collect();
            let new=requests.iter().find(|frame|frame["method"]=="session/new").unwrap();
            assert_eq!(new["params"]["mcpServers"].as_array().unwrap().len(),1);
            let rules=new["params"]["_meta"]["antigravity"]["systemPrompt"]["append"].as_str().unwrap();
            assert!(rules.contains(if role=="main" {"Role: 主会话 / main session"} else {"Role: 协作会话 / collaborator session"}));
            assert!(rules.contains("workspace_execute"));
        }
    }
    std::fs::write(fixture.root().join(format!("release-{engine_name}-collaborator")),"").unwrap();
    wait_until("native role collaborator retirement",||retired(&child_run)==Some(true)).await;
    let (status,waited)=host_rpc(&root_server,"task_wait",
        serde_json::json!({"branch_ids":[branch],"timeout_seconds":1})).await;
    assert!(status.is_success(),"{waited}");
    assert_eq!(waited["result"]["branches"][0]["receipt"]["summary"],"role fixture reply");
    assert!(waited["result"]["branches"][0]["returnBudget"]["textBytes"].as_u64().unwrap()>0);
    assert!(waited["result"]["branches"][0].get("result").is_none());
    std::fs::write(fixture.root().join(format!("release-{engine_name}-main")),"").unwrap();
    wait_until("native role main retirement",||retired(&run)==Some(true)).await;
    assert_eq!(std::fs::read_to_string(native_settings).unwrap(),permissive,
        "role isolation must not rewrite the user's native permission settings");
}

#[tokio::test]
async fn a_connected_main_session_cannot_drop_its_role_using_an_unregistered_directory() {
    if !in_isolated_role_child("a_connected_main_session_cannot_drop_its_role_using_an_unregistered_directory") { return; }
    let fixture = TestHarness::new().unwrap();
    write_fake_cli(&fixture,"claude",false);
    let (app,_) = build_app(&fixture);
    install_recording_coordinator(&app);
    let workspace = fixture.root().join("ws").to_string_lossy().into_owned();
    let result = engine::send_message_inner(app.state::<AppState>().inner(),"claude".into(),workspace,None,
        "bounded role probe".into(),None,None,None,Some("bypass".into()),None,Some("unregistered-main".into()),None,None).await;
    assert_eq!(result.err().expect("unregistered main session launched"),
        "Register this local workspace before starting a main session with host tools");
    assert!(leader_marks(&fixture).is_empty());
}

#[tokio::test]
async fn cursor_native_roles_keep_host_tools_and_private_permissions() {
    native_role_transport_case("cursor_native_roles_keep_host_tools_and_private_permissions","cursor").await;
}

#[cfg(windows)]
#[tokio::test]
async fn agy_native_roles_enforce_stdio_callbacks_and_private_permissions() {
    native_role_transport_case("agy_native_roles_enforce_stdio_callbacks_and_private_permissions","agy").await;
}

#[tokio::test]
async fn fixed_instructions_codex_resume_after_compaction_preserves_user_config_and_replaces_policy() {
    let fixture = TestHarness::new().unwrap();
    write_fake_codex_responses(&fixture, vec![
        ("config/read", vec![serde_json::json!({"id":REPLY_ID,"result":{"config":{"developer_instructions":"USER_CONFIG_GUIDANCE"}}})]),
        ("thread/resume", vec![auto_review_thread_reply()]),
        ("turn/start", vec![
            serde_json::json!({"id":REPLY_ID,"result":{"turn":{"id":"fake-codex-turn"}}}),
            serde_json::json!({"method":"item/started","params":{"threadId":"fake-codex-thread","turnId":"fake-codex-turn","item":{"id":"compact","type":"contextCompaction"}}}),
            serde_json::json!({"method":"item/completed","params":{"threadId":"fake-codex-thread","turnId":"fake-codex-turn","item":{"id":"compact","type":"contextCompaction"}}}),
            serde_json::json!({"method":"item/agentMessage/delta","params":{"threadId":"fake-codex-thread","turnId":"fake-codex-turn","delta":"after compact"}}),
            serde_json::json!({"method":"turn/completed","params":{"threadId":"fake-codex-thread","turn":{"id":"fake-codex-turn","status":"completed"}}}),
        ]),
    ]);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    let reference = serde_json::json!({"engine":"codex","sessionId":"fake-codex-thread","workspacePath":workspace});
    let mut ledger = serde_json::json!({"version":1,"entries":[{
        "receipt":{"requestId":"root","runId":"policy-codex-first","workspacePath":workspace,"session":null},
        "newEngine":"codex","conversationOwner":true,"fixedInstructions":{"version":"v1","text":"POLICY_V1"}
    }]});
    app.state::<AppState>().db.plugin_kv_set("workbench", "__host_tasks_v1:index", &ledger).unwrap();
    for (run, session) in [("policy-codex-first", None), ("policy-codex-next", Some("fake-codex-thread"))] {
        events.lock().unwrap().clear();
        if session.is_some() {
            ledger["entries"][0]["receipt"]["session"] = reference.clone();
            ledger["entries"][0]["conversationSession"] = reference.clone();
            ledger["entries"][0]["sessionProven"] = Value::Bool(true);
            app.state::<AppState>().db.plugin_kv_set("workbench", "__host_tasks_v1:index", &ledger).unwrap();
            app.state::<AppState>().db.plugin_kv_set("workbench", "__host_tasks_v1:conversations", &serde_json::json!({"version":1,"records":[{
                "requestId":"root","sessionRef":reference,"fixedInstructions":{"version":"v2","text":"POLICY_V2"},
                "inputs":[{"receipt":{"runId":run,"delivery":"turn","status":"starting","sessionRef":reference}}]
            }]})).unwrap();
        }
        engine::send_message(app.state::<AppState>(), "codex".into(), workspace.clone(), session.map(str::to_owned), "user-original".into(),
            None, None, None, None, None, Some(run.into()), None, None, None, None,).await.unwrap();
        wait_for_settlement(&app, &events).await;
        assert!(events.lock().unwrap().iter().any(|e| e["runId"] == run && e["kind"] == "compaction"));
    }
    let frames = fake_requests(&fixture);
    let startup_methods: Vec<_> = frames.iter().filter_map(|frame| frame["method"].as_str())
        .filter(|method| matches!(*method, "model/list" | "thread/start" | "thread/resume"))
        .collect();
    assert_eq!(startup_methods, ["model/list", "thread/start", "model/list", "thread/resume"]);
    let threads: Vec<_> = frames.iter().filter(|f| f["method"] == "thread/start" || f["method"] == "thread/resume").collect();
    assert_eq!(threads.len(), 2);
    for (index, frame) in threads.iter().enumerate() {
        let instructions = frame["params"]["developerInstructions"].as_str().unwrap();
        assert!(instructions.contains("USER_CONFIG_GUIDANCE") && instructions.contains("ccgui-html"));
        assert_eq!(instructions.matches(if index == 0 { "POLICY_V1" } else { "POLICY_V2" }).count(), 1);
        assert!(!instructions.contains(if index == 0 { "POLICY_V2" } else { "POLICY_V1" }));
    }
    let turns: Vec<_> = frames.iter().filter(|f| f["method"] == "turn/start").collect();
    assert_eq!(turns.len(), 2, "compaction events must not trigger an extra input or replay");
    assert!(turns.iter().all(|f| f["params"]["input"].to_string().contains("user-original") && !f["params"]["input"].to_string().contains("POLICY_")));
}

fn claude_args(fixture: &TestHarness) -> String {
    let raw = std::fs::read_to_string(fixture.root().join("ws/claude-args.json")).unwrap();
    #[cfg(windows)]
    { serde_json::from_str::<Vec<String>>(&raw).unwrap().join("\n") }
    #[cfg(unix)]
    { raw }
}

fn live_codex(fixture: &TestHarness) {
    write_fake_codex_responses(fixture, vec![
        ("thread/resume", vec![auto_review_thread_reply()]),
        ("turn/start", vec![serde_json::json!({"id":REPLY_ID,"result":{"turn":{"id":"fake-codex-turn"}}}),
            serde_json::json!({"method":"item/agentMessage/delta","params":{"threadId":"fake-codex-thread","turnId":"fake-codex-turn","delta":"first root still running"}})]),
    ]);
}

#[tokio::test]
async fn codex_auto_review_unavailable_stops_before_task_and_drains_run() {
    let fixture = TestHarness::new().unwrap();
    write_fake_codex_responses(&fixture, vec![("experimentalFeature/list", vec![
        serde_json::json!({"id":REPLY_ID,"result":{"data":[{"name":"guardian_approval","enabled":false}],"nextCursor":null}}),
    ])]);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    let run = "auto-review-disabled";
    engine::send_message(app.state::<AppState>(), "codex".into(), workspace, None, "must not reach model".into(),
        None, None, None, Some("auto".into()), None, Some(run.into()), None, None, None, None,).await.unwrap();
    wait_until("failed reviewer preflight", || count(&events, run, &["error"]) == 1).await;
    wait_until("failed reviewer process drain", || app.state::<AppState>().processes.0.lock().unwrap().is_empty()).await;
    assert_eq!(count(&events, run, &["done", "delta"]), 0);
    assert!(fake_requests(&fixture).iter().all(|frame| frame["method"] != "turn/start"));
    assert!(events.lock().unwrap().iter().any(|event| event["runId"] == run
        && event["data"].as_str().is_some_and(|error| error.starts_with("CODEX_AUTO_REVIEW_UNAVAILABLE:"))));
}

#[tokio::test]
async fn codex_steer_keeps_one_native_turn_and_waits_for_ack() {
    let fixture = TestHarness::new().unwrap();
    write_fake_codex_responses(&fixture, vec![
        ("turn/start", vec![
            serde_json::json!({"id":REPLY_ID,"result":{"turn":{"id":"fake-codex-turn"}}}),
            serde_json::json!({"method":"item/agentMessage/delta","params":{"threadId":"fake-codex-thread","turnId":"fake-codex-turn","delta":"initial "}}),
        ]),
        ("turn/steer", vec![
            serde_json::json!({"id":REPLY_ID,"result":{"turnId":"fake-codex-turn"}}),
            serde_json::json!({"method":"item/agentMessage/delta","params":{"threadId":"fake-codex-thread","turnId":"fake-codex-turn","delta":"steered response"}}),
            serde_json::json!({"method":"turn/completed","params":{"threadId":"fake-codex-thread","turn":{"id":"fake-codex-turn","status":"completed"}}}),
        ]),
    ]);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    let run = "codex-steer-live";
    engine::send_message(
        app.state::<AppState>(), "codex".into(), workspace.clone(), None, "initial task".into(),
        None, None, None, None, None, Some(run.into()), None, None, None, None,
    ).await.unwrap();
    wait_until("initial Codex delta", || count(&events, run, &["delta"]) == 1).await;
    assert_eq!(count(&events, run, &["done", "error"]), 0);
    assert!(engine::send_follow_up(
        app.state::<AppState>(), "fake-codex-thread".into(), "codex".into(), workspace.clone(),
        "adjust task".into(), Some(vec!["attachment.png".into()]),
    ).await.unwrap());
    wait_for_settlement(&app, &events).await;
    let requests = fake_requests(&fixture);
    let thread = requests.iter().find(|frame| frame["method"] == "thread/start").unwrap();
    assert_eq!(thread["params"]["permissions"], ":workspace");
    assert_eq!(thread["params"]["approvalPolicy"], "on-request");
    assert_eq!(thread["params"]["approvalsReviewer"], "auto_review");
    let verified = requests.iter().position(|frame| frame["method"] == "experimentalFeature/list").unwrap();
    let started = requests.iter().position(|frame| frame["method"] == "turn/start").unwrap();
    assert!(verified < started, "the reviewer must be verified before sending the task");
    let steer = requests.iter().find(|frame| frame["method"] == "turn/steer").unwrap();
    assert!(steer["id"].as_str().unwrap().starts_with("ccgui-steer:"));
    assert_eq!(steer["params"]["threadId"], "fake-codex-thread");
    assert_eq!(steer["params"]["expectedTurnId"], "fake-codex-turn");
    assert_eq!(steer["params"]["input"][0]["text"], "adjust task");
    assert_eq!(steer["params"]["input"][1]["type"], "localImage");
    assert_eq!(steer["params"]["input"][1]["path"], serde_json::json!(fixture.root().join("ws").join("attachment.png").to_string_lossy()));
    assert_eq!(requests.iter().filter(|frame| frame["method"] == "turn/start").count(), 1);
    assert_eq!(requests.iter().filter(|frame| frame["method"] == "turn/interrupt").count(), 0);
    let collected = events.lock().unwrap();
    let text: String = collected.iter().filter(|e| e["runId"] == run && e["kind"] == "delta")
        .filter_map(|e| e["data"].as_str()).collect();
    assert_eq!(text, "initial steered response");
    assert_eq!(collected.iter().filter(|e| e["runId"] == run && e["kind"] == "done").count(), 1);
    drop(collected);
    assert!(!engine::send_follow_up(app.state::<AppState>(), run.into(), "codex".into(), workspace, "late task".into(), None).await.unwrap());
}

#[tokio::test]
async fn codex_child_completion_keeps_parent_available_for_steering() {
    let fixture = TestHarness::new().unwrap();
    write_fake_codex_responses(&fixture, vec![
        ("turn/start", vec![
            serde_json::json!({"id":REPLY_ID,"result":{"turn":{"id":"fake-codex-turn"}}}),
            serde_json::json!({"method":"item/agentMessage/delta","params":{"threadId":"fake-codex-thread","turnId":"fake-codex-turn","delta":"parent waiting "}}),
            serde_json::json!({"method":"thread/started","params":{"thread":{"id":"child-thread"}}}),
            serde_json::json!({"method":"item/agentMessage/delta","params":{"threadId":"child-thread","turnId":"child-turn","delta":"child final"}}),
            serde_json::json!({"method":"thread/tokenUsage/updated","params":{"threadId":"child-thread","turnId":"child-turn","tokenUsage":{"last":{"outputTokens":471}}}}),
            serde_json::json!({"method":"turn/completed","params":{"threadId":"child-thread","turn":{"id":"child-turn","status":"completed"}}}),
            serde_json::json!({"method":"item/agentMessage/delta","params":{"threadId":"fake-codex-thread","turnId":"fake-codex-turn","delta":"still active "}}),
        ]),
        ("turn/steer", vec![
            serde_json::json!({"id":REPLY_ID,"result":{"turnId":"fake-codex-turn"}}),
            serde_json::json!({"method":"item/agentMessage/delta","params":{"threadId":"fake-codex-thread","turnId":"fake-codex-turn","delta":"parent final"}}),
            serde_json::json!({"method":"thread/tokenUsage/updated","params":{"threadId":"fake-codex-thread","turnId":"fake-codex-turn","tokenUsage":{"last":{"outputTokens":17}}}}),
            serde_json::json!({"method":"turn/completed","params":{"threadId":"fake-codex-thread","turn":{"id":"fake-codex-turn","status":"completed"}}}),
        ]),
    ]);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    let run = "codex-child-isolation";
    engine::send_message(app.state::<AppState>(), "codex".into(), workspace.clone(), None, "parent task".into(),
        None, None, None, None, None, Some(run.into()), None, None, None, None,).await.unwrap();
    wait_until("parent continued after child completion", || count(&events, run, &["delta"]) == 2).await;
    assert_eq!(count(&events, run, &["done", "error"]), 0);
    assert!(app.state::<AppState>().processes.0.lock().unwrap().contains_key(run));
    assert!(engine::send_follow_up(app.state::<AppState>(), "fake-codex-thread".into(), "codex".into(), workspace,
        "continue parent".into(), None).await.unwrap());
    wait_for_settlement(&app, &events).await;
    let collected = events.lock().unwrap();
    let own: Vec<_> = collected.iter().filter(|event| event["runId"] == run).collect();
    let text: String = own.iter().filter(|event| event["kind"] == "delta").filter_map(|event| event["data"].as_str()).collect();
    assert_eq!(text, "parent waiting still active parent final");
    assert_eq!(own.iter().filter(|event| event["kind"] == "done").count(), 1);
    assert!(own.iter().all(|event| event["sessionId"] != "child-thread"));
    assert_eq!(own.iter().find(|event| event["kind"] == "done").unwrap()["data"]["usage"]["output_tokens"], 17);
}

#[tokio::test]
async fn codex_steer_protocol_error_mismatch_and_terminal_never_report_success() {
    for reply in [
        Some(serde_json::json!({"id":REPLY_ID,"error":{"code":-32602,"message":"turn rejected"}})),
        Some(serde_json::json!({"id":REPLY_ID,"result":{"turnId":"wrong-turn"}})),
        None,
    ] {
        let fixture = TestHarness::new().unwrap();
        let mut frames: Vec<Value> = reply.into_iter().collect();
        frames.push(serde_json::json!({"method":"turn/completed","params":{"threadId":"fake-codex-thread","turn":{"id":"fake-codex-turn","status":"completed"}}}));
        write_fake_codex_responses(&fixture, vec![
            ("turn/start", vec![
                serde_json::json!({"id":REPLY_ID,"result":{"turn":{"id":"fake-codex-turn"}}}),
                serde_json::json!({"method":"item/agentMessage/delta","params":{"threadId":"fake-codex-thread","turnId":"fake-codex-turn","delta":"initial"}}),
            ]),
            ("turn/steer", frames),
        ]);
        let workspace = fixture.root().join("ws").to_string_lossy().to_string();
        let (app, events) = build_app(&fixture);
        let run = "codex-steer-rejected";
        engine::send_message(app.state::<AppState>(), "codex".into(), workspace.clone(), None, "initial task".into(),
            None, None, None, None, None, Some(run.into()), None, None, None, None,).await.unwrap();
        wait_until("initial Codex delta", || count(&events, run, &["delta"]) == 1).await;
        assert!(engine::send_follow_up(app.state::<AppState>(), run.into(), "codex".into(), workspace,
            "adjust task".into(), None).await.is_err());
        wait_for_settlement(&app, &events).await;
        let requests = fake_requests(&fixture);
        assert_eq!(requests.iter().filter(|frame| frame["method"] == "turn/start").count(), 1);
        assert_eq!(requests.iter().filter(|frame| frame["method"] == "turn/steer").count(), 1);
    }
}

#[tokio::test]
async fn codex_steer_cancel_wakes_pending_acknowledgement() {
    let fixture = TestHarness::new().unwrap();
    write_fake_codex_responses(&fixture, vec![
        ("turn/start", vec![
            serde_json::json!({"id":REPLY_ID,"result":{"turn":{"id":"fake-codex-turn"}}}),
            serde_json::json!({"method":"item/agentMessage/delta","params":{"threadId":"fake-codex-thread","turnId":"fake-codex-turn","delta":"initial"}}),
        ]),
        ("turn/steer", vec![]),
        ("turn/interrupt", vec![serde_json::json!({"method":"turn/completed","params":{"threadId":"fake-codex-thread","turn":{"id":"fake-codex-turn","status":"interrupted"}}})]),
    ]);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    let run = "codex-steer-cancel";
    engine::send_message(app.state::<AppState>(), "codex".into(), workspace.clone(), None, "initial task".into(),
        None, None, None, None, None, Some(run.into()), None, None, None, None,).await.unwrap();
    wait_until("initial Codex delta", || count(&events, run, &["delta"]) == 1).await;
    let (steered, ()) = tokio::join!(
        engine::send_follow_up(app.state::<AppState>(), run.into(), "codex".into(), workspace, "adjust task".into(), None),
        async {
            wait_until("pending steer request", || fake_requests(&fixture).iter().any(|frame| frame["method"] == "turn/steer")).await;
            let processes = Arc::clone(&app.state::<AppState>().processes);
            assert!(tokio::task::spawn_blocking(move || processes.kill(run)).await.unwrap());
        },
    );
    assert!(steered.unwrap_err().contains("before the steering request was acknowledged"));
    wait_for_settlement(&app, &events).await;
    let requests = fake_requests(&fixture);
    assert_eq!(requests.iter().filter(|frame| frame["method"] == "turn/start").count(), 1);
    assert_eq!(requests.iter().filter(|frame| frame["method"] == "turn/interrupt").count(), 1);
}

const ORDINARY_TASK_GUIDANCE: &str = concat!(
    "You are the main session. Solve tasks directly in your current workspace with native tools when they can be handled atomically here. ",
    "Only when work belongs to another atomic workspace (for its own skills, prompts, rules or files) or benefits from parallel/context isolation, ",
    "dispatch a collaboration session with task_spawn(workspace_path=...) and verify its delivered result. ",
    "Every collaboration session receives its assignment and shares workspace files in its assigned directory. ",
    "Specify each assignment's write scope and keep one writer per file or deliverable. Manage only collaboration sessions assigned by this session. ",
    "Existing chats remain independent. Use task_wait to collect results. TTL expiry prompts inspection. Completion preserves conversations.",
);

fn main_role_instructions() -> String {
    format!("{ORDINARY_TASK_GUIDANCE}\n\n{}",
        include_str!("../../src/features/html-answer/capability-instructions.txt"))
}

async fn first_root_live_case(name: &str, root_engine: &str) {
    if !in_coordinator_child(name) { return; }
    let fixture = TestHarness::new().unwrap();
    if root_engine == "claude" {
        write_fake_cli(&fixture, "claude", true);
        write_fake_codex_app_server(&fixture);
    } else {
        write_fake_cli(&fixture, "claude", false);
        live_codex(&fixture);
    }
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    let state = app.state::<AppState>();
    register_root_workspace(state.inner(), &workspace);
    install_recording_coordinator(&app);
    // Ordinary first sends must not write a mode marker, even when the legacy
    // table remains present for stored-data migration.
    state.db.0.lock().execute_batch("CREATE TRIGGER reject_legacy_role_write BEFORE INSERT ON leader_roles BEGIN SELECT RAISE(ABORT, 'ordinary task must not write a role'); END;").unwrap();
    let run = "ordinary-first-root";
    let session = if root_engine == "claude" { "fake-hang-1" } else { "fake-codex-thread" };
    let sent = engine::ordinary_task_test_send(state.inner(), "main", root_engine.into(), workspace.clone(), None, run.into()).await.unwrap();
    assert!(sent.session_id.is_none());
    wait_until("first genuine root identity", || count(&events, run, &["session"]) == 1).await;
    assert_eq!(count(&events, run, &["error", "done"]), 0);
    let caller = ccgui_next_lib::leader::Caller {
        run_id: run.into(), engine: root_engine.into(), session_id: session.into(), workspace_path: workspace.clone(),
    };
    let list = ccgui_next_lib::leader::dispatch(state.inner(), caller.clone(), "task_list", serde_json::json!({})).await.unwrap();
    assert_eq!(list["branches"].as_array().unwrap().len(), 0);
    assert_eq!(state.db.0.lock().query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    assert_eq!(state.db.0.lock().query_row("SELECT COUNT(*) FROM leader_roles", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    // Assert the full root contract, not merely a role label. The fake Claude
    // CLI captures its prompt file before reading the first task from stdin.
    if root_engine == "claude" {
        let args = claude_args(&fixture);
        let instructions = std::fs::read_to_string(fixture.root().join("ws/claude-system.txt")).unwrap();
        assert!(args.contains("--append-system-prompt-file"), "missing initial root prompt file");
        let expected_instructions = main_role_instructions();
        assert_eq!(instructions, expected_instructions, "incomplete initial root system guidance");
        let argv = haiku_cli_args(&fixture);
        // Under default AUTO_NATIVE_ROLE_ISOLATION=false, ordinary local chats keep
        // native tools and user settings while mounting the host MCP bridge.
        assert!(!argv.windows(2).any(|pair| pair == ["--tools", "AskUserQuestion"]));
        assert!(argv.windows(2).any(|pair| pair[0] == "--mcp-config"));
        let tasks = std::fs::read_to_string(fixture.root().join("ws/claude-tasks.ndjson")).unwrap();
        assert_eq!(tasks.lines().count(), 1);
        assert!(tasks.contains("first root task"));
    } else {
        wait_until("Codex first task", || fake_requests(&fixture).iter().any(|frame| frame["method"] == "turn/start")).await;
        let requests = fake_requests(&fixture);
        let thread = requests.iter().find(|frame| frame["method"] == "thread/start").unwrap();
        let expected_instructions = main_role_instructions();
        assert_eq!(thread["params"]["developerInstructions"].as_str().unwrap(), expected_instructions,
            "Codex must preserve the complete task role followed by the presentation capability text");
        // Under default AUTO_NATIVE_ROLE_ISOLATION=false, Codex is not forced into read-only lockdown.
        assert_ne!(thread["params"]["sandbox"], "read-only");
        let configured = requests.iter().position(|frame| frame["method"] == "thread/start").unwrap();
        let first_turn = requests.iter().position(|frame| frame["method"] == "turn/start").unwrap();
        assert!(configured < first_turn, "root guidance must precede the first model turn");
        assert_eq!(requests.iter().filter(|frame| frame["method"] == "turn/start").count(), 1);
        assert!(requests.iter().find(|frame| frame["method"] == "turn/start").unwrap().to_string().contains("first root task"));
    }
    let child = ccgui_next_lib::leader::dispatch(state.inner(), caller.clone(), "task_spawn", serde_json::json!({
        "request_id":"first-child", "engine":if root_engine == "claude" { "codex" } else { "claude" },
        "title":"Child on first turn", "task":"Report a bounded result", "ttl_seconds":60,
    })).await.unwrap();
    assert!(child["branch"]["id"].is_string(), "{child}");
    assert_eq!(count(&events, run, &["error", "done"]), 0, "root must remain live during spawn");
    let processes = Arc::clone(&state.processes);
    assert!(tokio::task::spawn_blocking(move || processes.kill(run)).await.unwrap());
    wait_until("first root retirement", || retired(run) == Some(true)).await;
    // Verified identity provenance supports the next trusted active turn even
    // while the fake CLI has not created history; no persisted mode is needed.
    let followup = "root-followup-before-index";
    engine::send_message_inner(state.inner(), root_engine.into(), workspace.clone(), Some(session.into()),
        "follow-up".into(), None, None, None, None, None, Some(followup.into()), None, None,
    ).await.unwrap();
    wait_until("follow-up task accepted", || {
        if root_engine == "claude" {
            std::fs::read_to_string(fixture.root().join("ws/claude-tasks.ndjson"))
                .unwrap_or_default().lines().count() >= 2
        } else {
            fake_requests(&fixture).iter().filter(|frame| frame["method"] == "turn/start").count() >= 2
        }
    }).await;
    let next_caller = ccgui_next_lib::leader::Caller { run_id: followup.into(), ..caller };
    ccgui_next_lib::leader::dispatch(state.inner(), next_caller, "task_list", serde_json::json!({})).await.unwrap();
    assert_eq!(state.db.0.lock().query_row("SELECT COUNT(*) FROM leader_roles", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    let processes = Arc::clone(&state.processes);
    tokio::task::spawn_blocking(move || processes.kill(followup)).await.unwrap();
    wait_until("follow-up retirement", || retired(followup) == Some(true)).await;
}

#[tokio::test]
async fn first_root_claude_guidance_and_tools_before_indexing() {
    first_root_live_case("first_root_claude_guidance_and_tools_before_indexing", "claude").await;
}

#[tokio::test]
async fn first_root_codex_guidance_and_tools_before_indexing() {
    first_root_live_case("first_root_codex_guidance_and_tools_before_indexing", "codex").await;
}

#[tokio::test]
async fn registered_codex_rejects_unverified_role_config_before_model_and_recovers() {
    if !in_isolated_role_child("registered_codex_rejects_unverified_role_config_before_model_and_recovers") { return; }
    let fixture=TestHarness::new().unwrap();
    write_fake_codex_app_server(&fixture);
    #[cfg(windows)] let cli=fixture.root().join("bin/codex.ps1");
    #[cfg(unix)] let cli=fixture.root().join("bin/codex");
    let script=std::fs::read_to_string(&cli).unwrap();
    #[cfg(windows)] let script=script.replace("Apply-FixtureConfig $reply.result.config",
        "Apply-FixtureConfig $reply.result.config\r\n$reply.result.config.features.PSObject.Properties.Remove('shell_tool')");
    #[cfg(unix)] let script=script.replace("features.*)","features.shell_tool) ;;\n            features.*)");
    std::fs::write(&cli,script).unwrap();
    let workspace=fixture.root().join("ws").to_string_lossy().to_string();
    let (app,events)=build_app(&fixture);
    let state=app.state::<AppState>();
    register_root_workspace(state.inner(),&workspace);
    install_recording_coordinator(&app);
    let rejected="unverified-role-config";
    engine::ordinary_task_test_send(state.inner(),"main","codex".into(),workspace.clone(),None,rejected.into()).await.unwrap();
    wait_until("Codex role configuration refusal",||retired(rejected)==Some(true)).await;
    assert_eq!(count(&events,rejected,&["error"]),1);
    assert_eq!(count(&events,rejected,&["session","delta","done"]),0);
    let requests=fake_requests(&fixture);
    assert!(requests.iter().any(|frame|frame["method"]=="config/read"));
    assert!(requests.iter().all(|frame|frame["method"]!="thread/start"&&frame["method"]!="turn/start"));
    assert!(state.processes.0.lock().unwrap().is_empty());
    write_fake_codex_app_server(&fixture);
    let retry="verified-role-config";
    engine::ordinary_task_test_send(state.inner(),"main","codex".into(),workspace,None,retry.into()).await.unwrap();
    wait_until("Codex verified configuration retry",||retired(retry)==Some(true)).await;
    assert_eq!(count(&events,retry,&["error"]),0,"{:?}",events.lock().unwrap());
    assert_eq!(count(&events,retry,&["done"]),1);
    assert_eq!(fake_requests(&fixture).iter().filter(|frame|frame["method"]=="turn/start").count(),1);
}

async fn first_root_rejection_case(name: &str, engine_name: &str, failure: &str) {
    if !in_coordinator_child(name) { return; }
    let fixture = TestHarness::new().unwrap();
    if engine_name == "claude" { write_fake_cli(&fixture, "claude", true); }
    else { live_codex(&fixture); }
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    let state = app.state::<AppState>();
    register_root_workspace(state.inner(), &workspace);
    install_recording_coordinator(&app);
    let session = if engine_name == "claude" { "fake-hang-1" } else { "fake-codex-thread" };
    if failure == "storage" {
        // New parents no longer persist roles. Make the authority lookup fail
        // instead: launch preparation uses its saved-session baseline, but
        // native identity binding must still read the branch ownership ledger.
        state.db.0.lock().execute_batch("ALTER TABLE leader_branches RENAME TO fixture_unavailable_branches;").unwrap();
    } else {
        state.processes.0.lock().unwrap().insert(session.into(), routed_entry("foreign-alias-owner", 0));
    }
    let run = "rejected-first-root";
    engine::ordinary_task_test_send(state.inner(), "main", engine_name.into(), workspace.clone(), None, run.into()).await.unwrap();
    wait_until("first-root rejection", || count(&events, run, &["error"]) == 1).await;
    wait_until("rejected-root retirement", || retired(run) == Some(true)).await;
    assert_eq!(count(&events, run, &["session", "done"]), 0, "no partial session grant");
    assert_eq!(state.db.0.lock().query_row("SELECT COUNT(*) FROM leader_roles", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    if engine_name == "codex" {
        assert_eq!(fake_requests(&fixture).iter().filter(|frame| frame["method"] == "turn/start").count(), 0, "rejected native identity must precede the first model task");
    }
    if failure == "storage" { state.db.0.lock().execute_batch("ALTER TABLE fixture_unavailable_branches RENAME TO leader_branches;").unwrap(); }
    else { state.processes.0.lock().unwrap().remove(session); }
    engine::ordinary_task_test_send(state.inner(), "main", engine_name.into(), workspace, None, "fresh-root-retry".into()).await.unwrap();
    wait_until("fresh draft retry identity", || count(&events, "fresh-root-retry", &["session"]) == 1).await;
    assert_eq!(state.db.0.lock().query_row("SELECT COUNT(*) FROM leader_roles", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
}

#[tokio::test]
async fn first_root_codex_storage_failure_stops_before_model_and_retries() {
    first_root_rejection_case("first_root_codex_storage_failure_stops_before_model_and_retries", "codex", "storage").await;
}

#[tokio::test]
async fn first_root_codex_alias_collision_stops_before_model_and_retries() {
    first_root_rejection_case("first_root_codex_alias_collision_stops_before_model_and_retries", "codex", "alias").await;
}

#[tokio::test]
async fn first_root_claude_storage_failure_revokes_and_retries() {
    first_root_rejection_case("first_root_claude_storage_failure_revokes_and_retries", "claude", "storage").await;
}

#[tokio::test]
async fn first_root_claude_alias_collision_revokes_and_retries() {
    first_root_rejection_case("first_root_claude_alias_collision_revokes_and_retries", "claude", "alias").await;
}

#[tokio::test]
async fn first_root_command_rejects_nonmain_resumed_remote_and_unregistered() {
    if !in_coordinator_child("first_root_command_rejects_nonmain_resumed_remote_and_unregistered") { return; }
    let fixture = TestHarness::new().unwrap();
    write_fake_cli(&fixture, "claude", false);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    let state = app.state::<AppState>();
    register_root_workspace(state.inner(), &workspace);
    install_recording_coordinator(&app);
    for (window, engine_name, path, session) in [
        ("web", "claude", workspace.clone(), None),
        ("main", "claude", workspace.clone(), Some("saved-session".into())),
        ("main", "claude", workspace.clone(), Some(String::new())),
        ("main", "pi", workspace.clone(), None),
        ("main", "claude", fixture.root().to_string_lossy().to_string(), None),
    ] {
        assert!(engine::ordinary_task_test_send(state.inner(), window, engine_name.into(), path, session, "invalid-root".into()).await.is_err());
    }
    state.db.0.lock().execute("UPDATE workspaces SET meta=?1", [r#"{"wsl":{"distro":"fake"}}"#]).unwrap();
    assert!(engine::ordinary_task_test_send(state.inner(), "main", "claude".into(), workspace.clone(), None, "remote-root".into()).await.err().expect("remote root must fail").contains("remote"));
    assert!(events.lock().unwrap().is_empty());
    assert!(leader_marks(&fixture).is_empty());
    state.db.0.lock().execute("UPDATE workspaces SET meta=NULL", []).unwrap();
    engine::send_message_inner(state.inner(), "claude".into(), workspace.clone(), None, "You are this chat's Leader".into(),
        None, None, None, None, None, Some("ordinary-trusted".into()), None, None,
    ).await.unwrap();
    wait_for_settlement(&app, &events).await;
    assert_eq!(state.db.0.lock().query_row("SELECT COUNT(*) FROM leader_roles", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    assert!(!claude_args(&fixture).contains("You are this chat's Leader"));
    let expected_instructions = main_role_instructions();
    assert_eq!(std::fs::read_to_string(fixture.root().join("ws/claude-system.txt")).unwrap(), expected_instructions);
}

async fn first_root_stop_before_identity_case(name: &str, engine_name: &str) {
    if !in_coordinator_child(name) { return; }
    let fixture = TestHarness::new().unwrap();
    if engine_name == "claude" {
        let path = write_fake_cli(&fixture, "claude", true);
        let script = std::fs::read_to_string(&path).unwrap();
        let script = if cfg!(windows) {
            script.replacen("[Console]::Out.WriteLine('", "Start-Sleep -Seconds 60\r\n[Console]::Out.WriteLine('", 1)
        } else {
            script.replacen("printf '%s\\n' '{", "sleep 60\nprintf '%s\\n' '{", 1)
        };
        std::fs::write(path, script).unwrap();
    } else {
        write_fake_codex_responses(&fixture, vec![("thread/start", Vec::new())]);
    }
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    let state = app.state::<AppState>();
    register_root_workspace(state.inner(), &workspace);
    install_recording_coordinator(&app);
    let run = "root-stopped-before-sid";
    engine::ordinary_task_test_send(state.inner(), "main", engine_name.into(), workspace.clone(), None, run.into()).await.unwrap();
    wait_until("engine waiting before native identity", || {
        if engine_name == "claude" { fixture.root().join("ws/fixture-started.txt").exists() }
        else { fake_requests(&fixture).iter().any(|frame| frame["method"] == "thread/start") }
    }).await;
    let processes = Arc::clone(&state.processes);
    assert!(tokio::task::spawn_blocking(move || processes.kill(run)).await.unwrap());
    wait_until("stopped root retirement", || retired(run) == Some(true)).await;
    assert_eq!(count(&events, run, &["session"]), 0);
    assert_eq!(state.db.0.lock().query_row("SELECT COUNT(*) FROM leader_roles", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    if engine_name == "claude" { write_fake_cli(&fixture, "claude", true); }
    else {
        assert_eq!(fake_requests(&fixture).iter().filter(|frame| frame["method"] == "turn/start").count(), 0);
        live_codex(&fixture);
    }
    engine::ordinary_task_test_send(state.inner(), "main", engine_name.into(), workspace, None, "retry-after-no-sid".into()).await.unwrap();
    wait_until("fresh retry after Stop before SID", || count(&events, "retry-after-no-sid", &["session"]) == 1).await;
}

#[tokio::test]
async fn first_root_claude_stop_before_identity_keeps_fresh_retry() {
    first_root_stop_before_identity_case("first_root_claude_stop_before_identity_keeps_fresh_retry", "claude").await;
}

#[tokio::test]
async fn first_root_codex_stop_before_identity_keeps_fresh_retry() {
    first_root_stop_before_identity_case("first_root_codex_stop_before_identity_keeps_fresh_retry", "codex").await;
}

#[tokio::test]
async fn first_root_real_scanner_indexes_own_transcript_before_native_header() {
    if !in_coordinator_child("first_root_real_scanner_indexes_own_transcript_before_native_header") { return; }
    let fixture = TestHarness::new().unwrap();
    let cli = write_fake_cli(&fixture, "claude", true);
    let script = std::fs::read_to_string(&cli).unwrap();
    let script = if cfg!(windows) {
        script.replacen("[Console]::Out.WriteLine('",
            "while (-not (Test-Path -LiteralPath 'release-native-id')) { Start-Sleep -Milliseconds 20 }\r\n[Console]::Out.WriteLine('", 1)
    } else {
        script.replacen("printf '%s\\n' '{", "while [ ! -f release-native-id ]; do sleep 0.02; done\nprintf '%s\\n' '{", 1)
    };
    std::fs::write(cli, script).unwrap();
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    let state = app.state::<AppState>();
    register_root_workspace(state.inner(), &workspace);
    install_recording_coordinator(&app);
    let run = "root-before-scanner-header";
    engine::ordinary_task_test_send(state.inner(), "main", "claude".into(), workspace.clone(), None, run.into()).await.unwrap();
    wait_until("fake CLI first task before native header", || {
        std::fs::read_to_string(fixture.root().join("ws/claude-tasks.ndjson"))
            .unwrap_or_default().lines().count() == 1
    }).await;
    let session = "fake-hang-1";
    let native_dir = fixture.root().join(".claude/projects")
        .join(ccgui_next_lib::history::claude_encode_project_path(&workspace));
    std::fs::create_dir_all(&native_dir).unwrap();
    let native_file = native_dir.join(format!("{session}.jsonl"));
    std::fs::write(&native_file, format!("{}\n", serde_json::json!({
        "type":"user", "sessionId":session, "cwd":workspace,
        "timestamp":"2026-10-04T00:00:00.000Z", "message":{"role":"user","content":"first root task"},
    }))).unwrap();
    let report = ccgui_next_lib::history::scanner::scan_with(&state.db, || {}).unwrap();
    assert_eq!(report.reparsed, 1);
    let indexed_workspace: String = state.db.0.lock().query_row(
        "SELECT workspace_path FROM sessions WHERE engine='claude' AND session_id=?1", [session], |row| row.get(0),
    ).unwrap();
    assert_eq!(indexed_workspace, workspace);
    assert_eq!(count(&events, run, &["session"]), 0, "scanner must win this interleave");
    state.db.0.lock().execute("UPDATE sessions SET custom_title='preserve-native-cache-row' WHERE engine='claude' AND session_id=?1", [session]).unwrap();
    std::fs::write(fixture.root().join("ws/release-native-id"), "release").unwrap();
    wait_until("root identity after real history scan", || count(&events, run, &["session"]) == 1).await;
    assert_eq!(count(&events, run, &["error"]), 0);
    ccgui_next_lib::leader::dispatch(state.inner(), ccgui_next_lib::leader::Caller {
        run_id: run.into(), engine:"claude".into(), session_id:session.into(), workspace_path:workspace,
    }, "task_list", serde_json::json!({})).await.unwrap();
    let retained: (String, String) = state.db.0.lock().query_row(
        "SELECT file_path,custom_title FROM sessions WHERE engine='claude' AND session_id=?1", [session], |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!(retained, (native_file.to_string_lossy().to_string(), "preserve-native-cache-row".into()));
    let processes = Arc::clone(&state.processes);
    tokio::task::spawn_blocking(move || processes.kill(run)).await.unwrap();
    wait_until("scanner-race root retirement", || retired(run) == Some(true)).await;
}

/// A client may reuse a completed isolated run id. The engine inserts the new
/// placeholder first; the coordinator admits the retry once the previous
/// round retired. Two real rounds each for plugin and mission sends.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn coordinator_accepts_real_retries_of_completed_isolated_run_ids() {
    if !in_coordinator_child("coordinator_accepts_real_retries_of_completed_isolated_run_ids") {
        return;
    }
    let fixture = TestHarness::new().unwrap();
    write_fake_cli(&fixture, "claude", false);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, chat_events) = build_app(&fixture);
    let state = app.state::<AppState>();
    let deleted = install_recording_coordinator(&app);
    for (source, event_name) in [
        (Source::Plugin, ccgui_next_lib::event_sink::PLUGIN_AGENT_EVENT_NAME),
        (Source::Mission, ccgui_next_lib::event_sink::MISSION_AGENT_EVENT_NAME),
    ] {
        let (events, listener) = capture(&app, event_name);
        let run = format!("retry-{source:?}");
        for round in 1..=2 {
            // Retirement trails the terminal event: until then the id still
            // belongs to the previous round and the retry is refused.
            tokio::time::timeout(std::time::Duration::from_secs(15), async {
                loop {
                    let sent = engine::isolated_send_test_support::send(
                        state.inner(), source, "claude".into(), workspace.clone(), None, run.clone(),
                    ).await;
                    match sent {
                        Ok(_) => break,
                        Err(error) if error.contains("already") => {
                            tokio::time::sleep(std::time::Duration::from_millis(20)).await
                        }
                        Err(error) => panic!("{source:?} round {round} rejected: {error}"),
                    }
                }
            })
            .await
            .expect("a completed run id was never accepted again");
            wait_until("round settlement", || count(&events, &run, &["done", "error"]) == round).await;
            assert_eq!(count(&events, &run, &["done"]), round);
        }
        wait_until("final retirement", || retired(&run) == Some(true)).await;
        app.unlisten(listener);
    }
    assert!(chat_events.lock().unwrap().is_empty());
    assert!(deleted.lock().unwrap().is_empty());
}

/// A retry refused while the previous run sits between registry removal and
/// its own finish must not retire that run's ledger entry: the next retry
/// would slip in, and the old finish would then retire the live replacement.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn coordinator_rejected_retry_cannot_retire_the_previous_run() {
    if !in_coordinator_child("coordinator_rejected_retry_cannot_retire_the_previous_run") {
        return;
    }
    let fixture = TestHarness::new().unwrap();
    write_fake_cli(&fixture, "claude", true);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, chat_events) = build_app(&fixture);
    let state = app.state::<AppState>();
    install_recording_coordinator(&app);
    let (events, _listener) = capture(&app, ccgui_next_lib::event_sink::PLUGIN_AGENT_EVENT_NAME);
    let run = "retry-window";
    let send = || engine::isolated_send_test_support::send(
        state.inner(), Source::Plugin, "claude".into(), workspace.clone(), None, run.into(),
    );
    send().await.unwrap();
    wait_until("previous session", || count(&events, run, &["session"]) == 1).await;
    // Hold the window open: the registry is drained, finish() has not run.
    let previous: Vec<engine::ChildEntry> = {
        let mut map = state.processes.0.lock().unwrap();
        let keys: Vec<String> =
            map.iter().filter(|(_, entry)| entry.run_id == run).map(|(key, _)| key.clone()).collect();
        keys.iter().filter_map(|key| map.remove(key)).collect()
    };
    let previous_child = previous.into_iter().find(|entry| entry.child.is_some()).expect("previous child");
    let Err(error) = send().await else { panic!("retry accepted before the previous finish") };
    assert!(error.contains("already"), "{error}");
    assert_eq!(retired(run), Some(false), "a refused retry retired the previous run");
    assert!(send().await.is_err(), "a second retry slipped in before the previous finish");
    // The reader's exit watcher owns the child lock: stop the tree the way the
    // registry does (by pid), without re-registering the previous run.
    let stopper = Arc::new(ProcessRegistry::default());
    stopper.0.lock().unwrap().insert("previous".into(), previous_child);
    assert!(stopper.kill("previous"));
    wait_until("previous retirement", || retired(run) == Some(true)).await;
    send().await.unwrap();
    wait_until("replacement session", || count(&events, run, &["session"]) == 2).await;
    assert_eq!(retired(run), Some(false), "the previous finish retired its replacement");
    state.processes.kill(run);
    wait_until("replacement retirement", || retired(run) == Some(true)).await;
    assert!(chat_events.lock().unwrap().is_empty());
}

/// A managed child whose engine announces a session another live run already
/// routes must not claim it. A model cannot delete either child; explicit user
/// group deletion skips the unowned identity, deletes the owned child and root,
/// and keeps tombstones fencing isolated resumes.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn coordinator_managed_child_never_claims_a_colliding_session() {
    if !in_coordinator_child("coordinator_managed_child_never_claims_a_colliding_session") {
        return;
    }
    let fixture = TestHarness::new().unwrap();
    write_fake_cli(&fixture, "claude", false);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, chat_events) = build_app(&fixture);
    let state = app.state::<AppState>();
    ccgui_next_lib::leader::prepare_run(&state.db, "schema-only", "pi", None, &workspace, None).unwrap();
    {
        let conn = state.db.0.lock();
        conn.execute("INSERT INTO workspaces(id,path,name) VALUES('fixture-ws',?1,'ws')", [&workspace]).unwrap();
        conn.execute(
            "INSERT INTO sessions(engine,session_id,workspace_path,file_path,file_size,file_mtime_ms)
             VALUES('claude','managed-root',?1,'fixture',0,0)",
            [&workspace],
        ).unwrap();
    }
    let deleted = install_recording_coordinator(&app);
    let caller = ccgui_next_lib::leader::Caller {
        run_id: "parent-run".into(),
        engine: "claude".into(),
        session_id: "managed-root".into(),
        workspace_path: workspace.clone(),
    };
    ccgui_next_lib::leader::prepare_run(&state.db, &caller.run_id, "claude", Some("managed-root"), &workspace, Some("auto")).unwrap();
    state.processes.0.lock().unwrap().insert(caller.run_id.clone(), routed_entry(&caller.run_id, 4100));
    let dispatch = |method: &'static str, arguments: Value| {
        ccgui_next_lib::leader::dispatch(state.inner(), caller.clone(), method, arguments)
    };
    let spawn = |request: &str| serde_json::json!({
        "request_id": request, "engine": "claude", "title": "fixture child", "task": "fixture task",
    });
    let listed = |id: &str, views: &Value| -> Value {
        views["branches"].as_array().unwrap().iter().find(|b| b["id"] == id).unwrap().clone()
    };

    // Another live run already routes the session the fake engine announces.
    state.processes.0.lock().unwrap().insert("fake-session-123".into(), routed_entry("foreign-run", 4242));
    let first = dispatch("task_spawn", spawn("collides")).await.unwrap();
    let first_id = first["branch"]["id"].as_str().unwrap().to_string();
    let first_run = first["branch"]["runId"].as_str().unwrap().to_string();
    wait_until("colliding child retirement", || retired(&first_run) == Some(true)).await;
    let branch = listed(&first_id, &dispatch("task_list", serde_json::json!({})).await.unwrap());
    assert!(branch["sessionId"].is_null(), "child claimed another run's session: {branch}");
    assert_eq!(branch["state"], "failed");
    assert_eq!(count(&chat_events, &first_run, &["error"]), 1);
    assert_eq!(count(&chat_events, &first_run, &["session"]), 0);
    assert_eq!(state.processes.0.lock().unwrap()["fake-session-123"].run_id, "foreign-run");
    for method in ["leader_spawn", "leader_list", "leader_wait", "leader_send", "leader_renew", "leader_stop", "leader_reclaim", "task_reclaim"] {
        let arguments = serde_json::json!({"branch_id": first_id});
        assert!(ccgui_next_lib::leader::validate_arguments(method, arguments.clone()).is_err(), "retired tool {method} was accepted");
        let rejected = dispatch(method, arguments).await.unwrap_err();
        assert!(rejected.to_ascii_lowercase().contains("unknown"), "{method}: {rejected}");
    }
    assert!(deleted.lock().unwrap().is_empty(), "model deletion reached another run's session");

    state.processes.0.lock().unwrap().remove("fake-session-123");
    let second = dispatch("task_spawn", spawn("owns")).await.unwrap();
    let second_id = second["branch"]["id"].as_str().unwrap().to_string();
    let second_run = second["branch"]["runId"].as_str().unwrap().to_string();
    wait_until("owning child retirement", || retired(&second_run) == Some(true)).await;
    let branch = listed(&second_id, &dispatch("task_list", serde_json::json!({})).await.unwrap());
    assert_eq!(branch["sessionId"], "fake-session-123");
    assert_eq!(branch["state"], "completed");
    for (run, phase) in [("plugin-on-child", "live child"), ("plugin-on-tombstone", "tombstone")] {
        if phase == "tombstone" {
            for method in ["leader_reclaim", "task_reclaim"] {
                let rejected = dispatch(method, serde_json::json!({"branch_id": second_id})).await.unwrap_err();
                assert!(rejected.to_ascii_lowercase().contains("unknown"), "{method}: {rejected}");
            }
            assert!(deleted.lock().unwrap().is_empty());
            // The user may delete the whole group after its root run retires.
            state.processes.0.lock().unwrap().remove(&caller.run_id);
            ccgui_next_lib::leader::finish_run(&caller.run_id);
            let remaining = ccgui_next_lib::leader::test_group_action(state.inner(), ccgui_next_lib::leader::LeaderIdentity {
                engine: caller.engine.clone(), session_id: caller.session_id.clone(), workspace_path: caller.workspace_path.clone(),
            }, "delete").await.unwrap();
            assert!(remaining.branches.is_empty());
            assert!(remaining.archived_groups.is_empty());
            assert_eq!(*deleted.lock().unwrap(), vec!["claude/fake-session-123".to_string(), "claude/managed-root".to_string()]);
        }
        let Err(error) = engine::isolated_send_test_support::send(
            state.inner(), Source::Plugin, "claude".into(), workspace.clone(),
            Some("fake-session-123".into()), run.into(),
        ).await else { panic!("{phase}: isolated agent resumed the managed child") };
        assert!(error.contains("managed"), "{phase}: {error}");
    }
}

/// Only a managed child's processes carry `CCGUI_LEADER_CHILD`: Claude and
/// Codex children the parent launches, and a turn sent from the child's own
/// tab. The ordinary parent stays unmarked, so local integrations such as
/// completion notices keep reporting the chat the user drives.
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn coordinator_marks_only_managed_child_processes() {
    if !in_coordinator_child("coordinator_marks_only_managed_child_processes") {
        return;
    }
    let fixture = TestHarness::new().unwrap();
    write_fake_cli(&fixture, "claude", false);
    write_fake_codex_app_server(&fixture);
    let mut settings = ccgui_next_lib::settings::read_settings().unwrap();
    settings.codex_service_tier = Some("priority".into());
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, chat_events) = build_app(&fixture);
    ccgui_next_lib::settings::update_app_settings(app.handle().clone(), settings).unwrap();
    let state = app.state::<AppState>();
    ccgui_next_lib::leader::prepare_run(&state.db, "schema-only", "pi", None, &workspace, None).unwrap();
    {
        let conn = state.db.0.lock();
        conn.execute("INSERT INTO workspaces(id,path,name) VALUES('fixture-ws',?1,'ws')", [&workspace]).unwrap();
        conn.execute(
            "INSERT INTO sessions(engine,session_id,workspace_path,file_path,file_size,file_mtime_ms)
             VALUES('claude','managed-root',?1,'fixture',0,0)",
            [&workspace],
        ).unwrap();
    }
    install_recording_coordinator(&app);
    let caller = ccgui_next_lib::leader::Caller {
        run_id: "parent-run".into(),
        engine: "claude".into(),
        session_id: "managed-root".into(),
        workspace_path: workspace.clone(),
    };
    ccgui_next_lib::leader::prepare_run(&state.db, &caller.run_id, "claude", Some("managed-root"), &workspace, Some("auto")).unwrap();
    state.processes.0.lock().unwrap().insert(caller.run_id.clone(), routed_entry(&caller.run_id, 4100));

    let mut codex_branch = String::new();
    for engine in ["claude", "codex"] {
        let spawned = ccgui_next_lib::leader::dispatch(state.inner(), caller.clone(), "task_spawn", serde_json::json!({
            "request_id": format!("mark-{engine}"), "engine": engine, "title": "fixture child", "task": "fixture task",
            "model": if engine == "codex" { "gpt-6-astra" } else { "sonnet" },
        })).await.unwrap();
        if engine == "codex" { codex_branch = spawned["branch"]["id"].as_str().unwrap().to_string(); }
        let run = spawned["branch"]["runId"].as_str().unwrap().to_string();
        wait_until(&format!("{engine} child retirement"), || retired(&run) == Some(true)).await;
        assert_eq!(count(&chat_events,&run,&["error"]),0,"{:?}",chat_events.lock().unwrap());
    }
    assert_eq!(leader_marks(&fixture), ["claude:[1]", "codex:[1]"]);
    assert_codex_service_tier(&fixture, "default");
    assert_eq!(fake_requests(&fixture).iter().find(|frame| frame["method"] == "thread/start").unwrap()["params"]["config"]["service_tier"], "default");

    // The user writes in the child's own tab, then in the ordinary parent.
    for (session, run) in [("fake-session-123", "child-tab-run"), ("managed-root", "root-run")] {
        engine::send_message_inner(
            state.inner(), "claude".into(), workspace.clone(), Some(session.into()), "fixture turn".into(),
            None, None, None, Some("auto".into()), None, Some(run.into()), None,
            None,
        ).await.unwrap();
        wait_until(run, || retired(run) == Some(true)).await;
    }
    assert_eq!(leader_marks(&fixture), ["claude:[1]", "codex:[1]", "claude:[1]", "claude:[]"]);

    // Resuming from the child's own tab must also override global Fast.
    write_fake_codex_responses(&fixture, vec![("thread/resume", vec![auto_review_thread_reply()])]);
    let continuation = ccgui_next_lib::leader::dispatch(state.inner(), caller.clone(), "task_send", serde_json::json!({
        "request_id":"codex-continue", "branch_id":codex_branch, "message":"parent follow-up",
    })).await.unwrap();
    let continued_run = continuation["branch"]["runId"].as_str().unwrap();
    wait_until("Codex task_send retirement", || retired(continued_run) == Some(true)).await;
    assert_codex_service_tier(&fixture, "default");

    // Null app preference must still emit an explicit default over CLI config when child tier is unset.
    let mut settings = ccgui_next_lib::settings::read_settings().unwrap();
    settings.codex_service_tier = None;
    ccgui_next_lib::settings::update_app_settings(app.handle().clone(), settings.clone()).unwrap();
    engine::send_message(
        app.state(), "codex".into(), workspace.clone(), Some("fake-codex-thread".into()),
        "child follow-up".into(), None, None, None, Some("auto".into()), None,
        Some("codex-child-tab".into()), None, None, None, None,
    ).await.unwrap();
    wait_until("Codex child tab retirement", || retired("codex-child-tab") == Some(true)).await;
    assert_codex_service_tier(&fixture, "default");
    assert!(fake_requests(&fixture).iter().filter(|frame| frame["method"] == "thread/resume")
        .all(|frame| frame["params"]["config"]["service_tier"] == "default"));
    assert_eq!(leader_marks(&fixture).last().unwrap(), "codex:[1]");
    assert_eq!(ccgui_next_lib::settings::read_settings().unwrap().codex_service_tier, None);

    // Collaborating Codex tab can independently enable Fast/priority without mutating global settings.
    ccgui_next_lib::history::reader::remember_codex_session_service_tier(
        app.state(), "fake-codex-thread".into(), Some("priority".into()),
    ).unwrap();
    engine::send_message(
        app.state(), "codex".into(), workspace.clone(), Some("fake-codex-thread".into()),
        "child priority follow-up".into(), None, None, None, Some("auto".into()), None,
        Some("codex-child-priority-tab".into()), None, None, None, Some("priority".into()),
    ).await.unwrap();
    wait_until("Codex child priority tab retirement", || retired("codex-child-priority-tab") == Some(true)).await;
    assert_codex_service_tier(&fixture, "priority");
    assert_eq!(fake_requests(&fixture).iter().rev().find(|frame| frame["method"] == "thread/resume").unwrap()["params"]["config"]["service_tier"], "priority");
    assert_eq!(leader_marks(&fixture).last().unwrap(), "codex:[1]");
    assert_eq!(ccgui_next_lib::settings::read_settings().unwrap().codex_service_tier, None);

    // task_send inherits the stored child tier, and explicit reset returns to default.
    let priority_send = ccgui_next_lib::leader::dispatch(state.inner(), caller.clone(), "task_send", serde_json::json!({
        "request_id":"codex-continue-priority", "branch_id":codex_branch, "message":"parent priority follow-up",
    })).await.unwrap();
    let priority_run = priority_send["branch"]["runId"].as_str().unwrap().to_string();
    wait_until("Codex task_send priority retirement", || retired(&priority_run) == Some(true)).await;
    assert_codex_service_tier(&fixture, "priority");
    ccgui_next_lib::history::reader::remember_codex_session_service_tier(
        app.state(), "fake-codex-thread".into(), Some("default".into()),
    ).unwrap();
    engine::send_message(
        app.state(), "codex".into(), workspace.clone(), Some("fake-codex-thread".into()),
        "child reset follow-up".into(), None, None, None, Some("auto".into()), None,
        Some("codex-child-reset-tab".into()), None, None, None, None,
    ).await.unwrap();
    wait_until("Codex child reset tab retirement", || retired("codex-child-reset-tab") == Some(true)).await;
    assert_codex_service_tier(&fixture, "default");
    assert_eq!(ccgui_next_lib::settings::read_settings().unwrap().codex_service_tier, None);

    // task_spawn supports optional Codex service_tier and validates unsupported/invalid values.
    let mut fast_reply = auto_review_thread_reply();
    fast_reply["result"]["thread"]["id"] = serde_json::json!("fake-codex-fast-thread");
    write_fake_codex_responses(&fixture, vec![
        ("thread/start", vec![fast_reply]),
        ("turn/start", vec![
            serde_json::json!({"id":REPLY_ID,"result":{"turn":{"id":"fast-turn"}}}),
            serde_json::json!({"method":"turn/completed","params":{"threadId":"fake-codex-fast-thread","turn":{"id":"fast-turn","status":"completed"}}}),
        ]),
    ]);
    let spawned_fast = ccgui_next_lib::leader::dispatch(state.inner(), caller.clone(), "task_spawn", serde_json::json!({
        "request_id": "mark-codex-fast", "engine": "codex", "title": "fast collab", "task": "fast task",
        "model": "gpt-6-astra", "service_tier": "priority",
    })).await.unwrap();
    let fast_run = spawned_fast["branch"]["runId"].as_str().unwrap().to_string();
    wait_until("Codex fast spawn retirement", || retired(&fast_run) == Some(true)).await;
    assert_codex_service_tier(&fixture, "priority");
    assert_eq!(fake_requests(&fixture).iter().rev().find(|frame| frame["method"] == "thread/start").unwrap()["params"]["config"]["service_tier"], "priority");
    assert_eq!(ccgui_next_lib::settings::read_settings().unwrap().codex_service_tier, None);

    for (req_id, payload) in [
        ("invalid-tier-claude", serde_json::json!({"request_id":"invalid-tier-claude","engine":"claude","title":"bad","task":"bad","model":"sonnet","service_tier":"priority"})),
        ("invalid-tier-value", serde_json::json!({"request_id":"invalid-tier-value","engine":"codex","title":"bad","task":"bad","model":"gpt-6-astra","service_tier":"fast"})),
        ("invalid-tier-ultrafast", serde_json::json!({"request_id":"invalid-tier-ultrafast","engine":"codex","title":"bad","task":"bad","model":"gpt-6-astra","service_tier":"ultrafast"})),
    ] {
        let err = ccgui_next_lib::leader::dispatch(state.inner(), caller.clone(), "task_spawn", payload)
            .await.err().unwrap_or_else(|| panic!("{req_id} should reject invalid service_tier"));
        assert!(err.contains("service_tier") || err.contains("ultrafast") || err.contains("Codex"), "{req_id}: {err}");
    }

    // The ordinary Codex root still honors the user's Fast selection.
    settings.codex_service_tier = Some("priority".into());
    ccgui_next_lib::settings::update_app_settings(app.handle().clone(), settings).unwrap();
    write_fake_codex_app_server(&fixture);
    let mut root_reply = auto_review_thread_reply();
    root_reply["result"]["thread"]["id"] = serde_json::json!("ordinary-codex-root");
    write_fake_codex_responses(&fixture, vec![
        ("thread/start", vec![root_reply]),
        ("turn/start", vec![
            serde_json::json!({"id":REPLY_ID,"result":{"turn":{"id":"root-turn"}}}),
            serde_json::json!({"method":"turn/completed","params":{"threadId":"ordinary-codex-root","turn":{"id":"root-turn","status":"completed"}}}),
        ]),
    ]);
    engine::send_message_inner(
        state.inner(), "codex".into(), workspace, None, "root turn".into(),
        None, None, None, Some("auto".into()), None, Some("codex-root-fast".into()), None, None,
    ).await.unwrap();
    wait_until("Codex root retirement", || retired("codex-root-fast") == Some(true)).await;
    assert_codex_service_tier(&fixture, "priority");
    assert_eq!(leader_marks(&fixture).last().unwrap(), "codex:[]");
    assert_eq!(fake_requests(&fixture).iter().rev().find(|frame| frame["method"] == "thread/start").unwrap()["params"]["config"]["service_tier"], "priority");
}

#[tokio::test]
async fn codex_service_tier_override_is_per_launch_and_validated() {
    let fixture = TestHarness::new().unwrap();
    write_fake_codex_app_server(&fixture);
    let (app, events) = build_app(&fixture);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    for (index, (global, requested, expected)) in [
        (Some("default"), Some("priority"), "priority"),
        (Some("default"), Some("ultrafast"), "ultrafast"),
        (Some("priority"), Some("default"), "default"),
        (Some("priority"), None, "priority"),
    ].into_iter().enumerate() {
        let mut settings = ccgui_next_lib::settings::read_settings().unwrap();
        settings.codex_service_tier = global.map(str::to_owned);
        ccgui_next_lib::settings::update_app_settings(app.handle().clone(), settings).unwrap();
        let run = format!("tier-override-{index}");
        engine::send_message(app.state(), "codex".into(), workspace.clone(), None, "fixture".into(),
            None, None, None, Some("auto".into()), None, Some(run.clone()), None, None, None,
            requested.map(str::to_owned)).await.unwrap();
        wait_until(&run, || count(&events, &run, &["done"]) == 1).await;
        wait_until("process drain", || app.state::<AppState>().processes.0.lock().unwrap().is_empty()).await;
        assert_codex_service_tier(&fixture, expected);
        assert_eq!(fake_requests(&fixture).iter().rev().find(|frame| frame["method"] == "thread/start").unwrap()["params"]["config"]["service_tier"], expected);
        assert_eq!(ccgui_next_lib::settings::read_settings().unwrap().codex_service_tier.as_deref(), global);
    }
    for (engine_id, tier) in [("codex", "fast"), ("codex", ""), ("claude", "priority")] {
        let error = engine::send_message(app.state(), engine_id.into(), workspace.clone(), None, "must not launch".into(),
            None, None, None, None, None, None, None, None, None, Some(tier.into())).await.err().expect("invalid tier must fail");
        assert!(error.contains("codexServiceTierOverride"), "{error}");
    }
}

fn assert_codex_service_tier(fixture: &TestHarness, expected: &str) {
    let raw = std::fs::read_to_string(fixture.root().join("ws/codex-args.json")).unwrap();
    #[cfg(windows)]
    let args: Vec<String> = serde_json::from_str(&raw).unwrap();
    #[cfg(unix)]
    let args: Vec<String> = raw.lines().map(str::to_string).collect();
    let tier = args.windows(2).filter(|pair| pair[0] == "-c")
        .filter_map(|pair| pair[1].strip_prefix("service_tier="))
        .last();
    assert_eq!(tier, Some(format!("\"{expected}\"").as_str()), "effective CLI tier must match the requested task tier");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn completed_delegation_remains_readable_while_human_continues_child() {
    if !in_coordinator_child("completed_delegation_remains_readable_while_human_continues_child") {
        return;
    }
    let fixture = TestHarness::new().unwrap();
    write_fake_codex_responses(&fixture, vec![
        ("turn/start", vec![
            serde_json::json!({"id":REPLY_ID,"result":{"turn":{"id":"fake-codex-turn"}}}),
            serde_json::json!({"method":"item/agentMessage/delta","params":{"threadId":"fake-codex-thread","turnId":"fake-codex-turn","delta":"delegated reply "}}),
        ]),
        ("turn/steer", vec![
            serde_json::json!({"id":REPLY_ID,"result":{"turnId":"fake-codex-turn"}}),
            serde_json::json!({"method":"item/agentMessage/delta","params":{"threadId":"fake-codex-thread","turnId":"fake-codex-turn","delta":"after guidance"}}),
            serde_json::json!({"method":"turn/completed","params":{"threadId":"fake-codex-thread","turn":{"id":"fake-codex-turn","status":"completed"}}}),
        ]),
    ]);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    let state = app.state::<AppState>();
    ccgui_next_lib::leader::prepare_run(&state.db, "schema-only", "pi", None, &workspace, None).unwrap();
    {
        let conn = state.db.0.lock();
        conn.execute("INSERT INTO workspaces(id,path,name) VALUES('fixture-ws',?1,'ws')", [&workspace]).unwrap();
        conn.execute("INSERT INTO sessions(engine,session_id,workspace_path,file_path,file_size,file_mtime_ms)
            VALUES('claude','delegating-parent',?1,'fixture',0,0)", [&workspace]).unwrap();
    }
    install_recording_coordinator(&app);
    let caller = ccgui_next_lib::leader::Caller {
        run_id: "parent-waiting".into(), engine: "claude".into(),
        session_id: "delegating-parent".into(), workspace_path: workspace.clone(),
    };
    ccgui_next_lib::leader::prepare_run(&state.db, &caller.run_id, &caller.engine,
        Some(&caller.session_id), &workspace, Some("auto")).unwrap();
    state.processes.0.lock().unwrap().insert(caller.run_id.clone(), routed_entry(&caller.run_id, 4100));
    let spawn_args = serde_json::json!({
        "request_id":"original-delegation", "engine":"codex", "model":"gpt-6-astra",
        "title":"bounded task", "task":"original parent assignment",
    });
    let spawned = ccgui_next_lib::leader::dispatch(state.inner(), caller.clone(), "task_spawn", spawn_args.clone()).await.unwrap();
    let branch_id = spawned["branch"]["id"].as_str().unwrap().to_string();
    let delegated_run = spawned["branch"]["runId"].as_str().unwrap().to_string();
    wait_until("delegated turn initial output", || count(&events, &delegated_run, &["delta","error"]) > 0).await;
    assert_eq!(count(&events,&delegated_run,&["error"]),0,"{:?}",events.lock().unwrap());
    let delegated_input = fake_requests(&fixture).into_iter().find(|request| request["method"] == "turn/start").unwrap()["params"]["input"][0]["text"].as_str().unwrap().to_string();
    assert!(delegated_input.contains("[Message from CC GUI "));
    assert!(delegated_input.contains("\"session_id\":\"delegating-parent\""));
    assert!(delegated_input.contains("original parent assignment"));
    // Human guidance stays in the active delegated turn and releases its parent's wait.
    let (waited, guided) = tokio::join!(
        ccgui_next_lib::leader::dispatch(state.inner(), caller.clone(), "task_wait",
            serde_json::json!({"branch_ids":[branch_id],"timeout_seconds":10})),
        engine::send_follow_up(app.state::<AppState>(), "fake-codex-thread".into(), "codex".into(),
            workspace.clone(), "human guidance within the assignment".into(), None),
    );
    assert!(guided.unwrap());
    let waited = waited.unwrap();
    assert_eq!(waited["timedOut"], false);
    assert_eq!(waited["branches"][0]["delegation"]["requestId"], "original-delegation");
    assert_eq!(waited["branches"][0]["delegation"]["state"], "completed");
    assert_eq!(waited["branches"][0]["receipt"]["summary"], "delegated reply after guidance");
    assert_eq!(waited["branches"][0]["receipt"]["hostVerified"], false);
    assert!(waited["branches"][0]["delegation"].get("result").is_none());
    let first_budget = waited["branches"][0]["returnBudget"]["textBytes"].as_u64().unwrap();
    assert!(first_budget > 0 && first_budget <= 32768);
    assert_eq!(fake_requests(&fixture).iter().filter(|request| request["method"] == "turn/start").count(), 1);
    wait_until("delegated turn finished", || retired(&delegated_run) == Some(true)).await;

    // A separate human turn stays alive, with different output on the same native thread.
    write_fake_codex_responses(&fixture, vec![
        ("thread/resume", vec![auto_review_thread_reply()]),
        ("turn/start", vec![
            serde_json::json!({"id":REPLY_ID,"result":{"turn":{"id":"human-turn"}}}),
            serde_json::json!({"method":"item/agentMessage/delta","params":{"threadId":"fake-codex-thread","turnId":"human-turn","delta":"human-only follow-up"}}),
        ]),
    ]);
    engine::send_message_inner(state.inner(), "codex".into(), workspace.clone(), Some("fake-codex-thread".into()),
        "independent human follow-up".into(), None, None, None, Some("auto".into()), None,
        Some("human-child-run".into()), None, None).await.unwrap();
    wait_until("human child output", || events.lock().unwrap().iter().any(|event|
        event["runId"] == "human-child-run" && event["kind"] == "delta"
        && event["data"] == "human-only follow-up")).await;
    let human_input = fake_requests(&fixture).into_iter().filter(|request| request["method"] == "turn/start").last().unwrap()["params"]["input"][0]["text"].as_str().unwrap().to_string();
    assert_eq!(human_input, "independent human follow-up");
    let waited = ccgui_next_lib::leader::dispatch(state.inner(), caller.clone(), "task_wait",
        serde_json::json!({"branch_ids":[branch_id],"timeout_seconds":1})).await.unwrap();
    assert_eq!(waited["timedOut"], false, "human work must not keep the original parent waiting: {waited}");
    let branch = &waited["branches"][0];
    assert_eq!(branch["state"], "running", "the child activity remains truthful");
    assert_eq!(branch["runId"], "human-child-run");
    assert_eq!(branch["delegation"]["requestId"], "original-delegation");
    assert_eq!(branch["delegation"]["runId"], delegated_run);
    assert_eq!(branch["delegation"]["state"], "completed");
    assert_eq!(branch["receipt"]["summary"], "delegated reply after guidance");
    for field in ["result", "task", "taskPreview", "images"] {
        assert!(branch["delegation"].get(field).is_none(), "model delivery leaked {field}");
    }
    assert!(branch["returnBudget"]["textBytes"].as_u64().unwrap() > first_budget,
        "repeated reads must consume the same cumulative task budget");
    // Projection removes raw content only from model delivery. Persisted chat
    // evidence and the original assignment remain available for human review.
    let stored = stored_branch(state.inner(), &branch_id);
    assert_eq!(stored["task"], "original parent assignment");
    assert!(stored.get("delegation").is_none(), "legacy branch-record shape must remain compatible");
    let raw: String = state.db.0.lock().query_row(
        "SELECT record_json FROM leader_requests WHERE request_id='original-delegation'", [], |row| row.get(0),
    ).unwrap();
    let stored_request: Value = serde_json::from_str(&raw).unwrap();
    let persisted = &stored_request["response"]["branch"]["$ccguiDelegation"]["delegation"];
    assert_eq!(persisted["result"], "delegated reply after guidance");
    assert_eq!(persisted["task"], "original parent assignment");

    let processes = Arc::clone(&state.processes);
    assert!(tokio::task::spawn_blocking(move || processes.kill("human-child-run")).await.unwrap());
    wait_until("human child retirement", || retired("human-child-run") == Some(true)).await;
    write_fake_codex_responses(&fixture, vec![("thread/resume", vec![auto_review_thread_reply()])]);
    let second = ccgui_next_lib::leader::dispatch(state.inner(), caller.clone(), "task_send", serde_json::json!({
        "request_id":"second-delegation", "branch_id":branch_id, "message":"second parent assignment",
    })).await.unwrap();
    let second_run = second["branch"]["runId"].as_str().unwrap().to_string();
    wait_until("second delegated turn finished", || retired(&second_run) == Some(true)).await;
    let latest = ccgui_next_lib::leader::dispatch(state.inner(), caller.clone(), "task_wait",
        serde_json::json!({"branch_ids":[branch_id],"timeout_seconds":1})).await.unwrap();
    assert_eq!(latest["branches"][0]["delegation"]["requestId"], "second-delegation");
    assert_eq!(latest["branches"][0]["delegation"]["runId"], second_run);
    assert_eq!(latest["branches"][0]["delegation"]["state"], "completed");
    let replay = ccgui_next_lib::leader::dispatch(state.inner(), caller, "task_spawn", spawn_args).await.unwrap();
    assert_eq!(replay["branch"]["delegation"]["requestId"], "original-delegation");
    assert_eq!(replay["branch"]["delegation"]["runId"], delegated_run);
    assert_eq!(replay["branch"]["delegation"]["state"], "completed");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn send_message_streams_events_end_to_end() {
    let fixture = TestHarness::new().unwrap();
    let home = fixture.root();
    write_fake_cli(&fixture, "claude", false);
    let workspace = home.join("ws");

    let (app, events) = build_app(&fixture);
    let state = app.state::<AppState>();

    let result = engine::send_message(
        state,
        "claude".to_string(),
        workspace.to_string_lossy().to_string(),
        None,
        "hi".to_string(),
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None, None, None,
    )
    .await
    .expect("send_message must succeed");
    assert!(!result.run_id.is_empty());

    wait_for_settlement(&app, &events).await;
    assert_fixture_started(&fixture, "claude");

    let collected = events.lock().unwrap();
    let kinds: Vec<&str> = collected
        .iter()
        .filter_map(|e| e.get("kind").and_then(Value::as_str))
        .collect();
    assert!(
        kinds.contains(&"session"),
        "session event missing: {kinds:?}"
    );
    assert!(kinds.contains(&"delta"), "delta events missing: {kinds:?}");

    let session_event = collected
        .iter()
        .find(|e| e.get("kind").and_then(Value::as_str) == Some("session"))
        .unwrap();
    assert_eq!(
        session_event.get("data").and_then(Value::as_str),
        Some("fake-session-123")
    );
    let delta_text: String = collected
        .iter()
        .filter(|e| e.get("kind").and_then(Value::as_str) == Some("delta"))
        .filter_map(|e| e.get("data").and_then(Value::as_str).map(str::to_string))
        .collect();
    assert_eq!(delta_text, "Hello from fake");
    assert!(
        kinds.iter().position(|kind| *kind == "session").unwrap()
            < kinds.iter().position(|kind| *kind == "delta").unwrap()
    );
    assert!(
        kinds.iter().rposition(|kind| *kind == "delta").unwrap()
            < kinds.iter().position(|kind| *kind == "done").unwrap()
    );

    let done = collected
        .iter()
        .find(|e| e.get("kind").and_then(Value::as_str) == Some("done"))
        .unwrap();
    assert_eq!(
        done.get("sessionId").and_then(Value::as_str),
        Some("fake-session-123")
    );

    // Process registry drained after exit.
    assert!(app
        .state::<AppState>()
        .processes
        .0
        .lock()
        .unwrap()
        .is_empty());
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn auto_title_origin_local_send_adopts_native_identity_and_retires_after_exit() {
    if !in_coordinator_child("auto_title_origin_local_send_adopts_native_identity_and_retires_after_exit") { return; }
    let fixture = TestHarness::new().unwrap();
    write_fake_cli_with_origin_gate(&fixture, "claude", false, true);
    let workspace = fixture.root().join("ws");
    let workspace_path = workspace.to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    let state = app.state::<AppState>();
    register_root_workspace(state.inner(), &workspace_path);
    install_recording_coordinator(&app);
    assert_ne!(
        ccgui_next_lib::settings::read_settings().unwrap_or_default().auto_title_enabled,
        Some(true),
        "this regression must not enable model-backed naming"
    );
    let run = "title-origin-local";
    assert!(title_origins::snapshot(run).is_none());
    let result = engine::send_message(
        state, "claude".into(), workspace_path.clone(), None, "fixture turn".into(),
        None, None, None, None, None, Some(run.into()), None,
        None, None, None,
    ).await.unwrap();
    assert_eq!(result.run_id, run);

    // The CLI has not emitted its first protocol frame. A fresh GUI send
    // must already be admitted, without mistaking its run id for a session.
    let registered = title_origins::snapshot(run).expect("local send did not register its source");
    assert_eq!(registered.engine, "claude");
    assert_eq!(registered.workspace_path, workspace_path);
    assert_eq!(registered.session_id, None);
    assert!(!registered.killed && !registered.interrupted);
    std::fs::write(workspace.join("origin-first-release"), b"release").unwrap();
    wait_until("local source successful result", || {
        events.lock().unwrap().iter().any(|event| event["runId"] == run && event["kind"] == "done")
    }).await;
    assert_fixture_started(&fixture, "claude");
    let adopted = title_origins::snapshot(run).expect("source retired before the real reader exited");
    assert_eq!(adopted.session_id.as_deref(), Some("fake-session-123"));
    assert!(!adopted.killed && !adopted.interrupted);
    {
        let collected = events.lock().unwrap();
        let emitted: Vec<_> = collected.iter().filter(|event| event["runId"] == run).collect();
        assert!(emitted.iter().all(|event| event["sourceRunId"] == run && event["engine"] == adopted.engine));
        let session = emitted.iter().find(|event| event["kind"] == "session").unwrap();
        assert_eq!(session["data"], "fake-session-123");
        let done = emitted.iter().find(|event| event["kind"] == "done").unwrap();
        assert_eq!(done["sessionId"].as_str(), adopted.session_id.as_deref());
        assert_eq!(done["data"]["usage"]["output_tokens"], 5);
        assert_ne!(done["data"]["interrupted"], true);
        assert!(!emitted.iter().any(|event| event["kind"] == "error"));
    }
    assert!(!app.state::<AppState>().processes.0.lock().unwrap().is_empty());
    std::fs::write(workspace.join("origin-exit-release"), b"release").unwrap();
    wait_for_settlement(&app, &events).await;
    wait_until("local source retirement", || title_origins::snapshot(run).is_none()).await;
    let title_rows: i64 = app.state::<AppState>().db.0.lock()
        .query_row("SELECT COUNT(*) FROM session_auto_titles", [], |row| row.get(0)).unwrap();
    assert_eq!(title_rows, 0, "disabled naming must not persist a title");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn auto_title_origin_isolated_sends_never_register_even_in_a_local_workspace() {
    if !in_coordinator_child("auto_title_origin_isolated_sends_never_register_even_in_a_local_workspace") { return; }
    let fixture = TestHarness::new().unwrap();
    write_fake_cli_with_origin_gate(&fixture, "claude", false, true);
    let workspace = fixture.root().join("ws");
    let workspace_path = workspace.to_string_lossy().to_string();
    let (app, chat_events) = build_app(&fixture);
    register_root_workspace(app.state::<AppState>().inner(), &workspace_path);
    install_recording_coordinator(&app);
    assert_ne!(
        ccgui_next_lib::settings::read_settings().unwrap_or_default().auto_title_enabled,
        Some(true)
    );
    for (source, event_name) in [
        (Source::Plugin, ccgui_next_lib::event_sink::PLUGIN_AGENT_EVENT_NAME),
        (Source::Mission, ccgui_next_lib::event_sink::MISSION_AGENT_EVENT_NAME),
        (Source::ConstrainedChat, ENGINE_EVENT_NAME),
    ] {
        // Each fresh native process owns a distinct session, as real CLIs do.
        // Reusing one fake ID would manufacture an isolated-to-GUI identity claim.
        let session=format!("title-fixture-{source:?}");
        let path=write_fake_cli_with_origin_gate(&fixture,"claude",false,true);
        let script=std::fs::read_to_string(&path).unwrap().replace("fake-session-123",&session);
        std::fs::write(path,script).unwrap();
        let events = Arc::new(Mutex::new(Vec::<Value>::new()));
        let captured = Arc::clone(&events);
        let listener = app.listen_any(event_name, move |event| {
            if let Ok(batch) = serde_json::from_str::<Vec<Value>>(event.payload()) {
                captured.lock().unwrap().extend(batch);
            }
        });
        let run = format!("title-origin-isolated-{source:?}");
        assert!(title_origins::snapshot(&run).is_none());
        engine::isolated_send_test_support::send(
            app.state::<AppState>().inner(), source, "claude".into(),
            workspace_path.clone(), None, run.clone(),
        ).await.unwrap();
        assert!(title_origins::snapshot(&run).is_none(), "isolated launch gained a title source: {source:?}");
        std::fs::write(workspace.join("origin-first-release"), b"release").unwrap();
        wait_until("isolated source successful result", || {
            events.lock().unwrap().iter().any(|event| event["runId"] == run && event["kind"] == "done")
        }).await;
        assert!(title_origins::snapshot(&run).is_none(), "native identity admitted an isolated source: {source:?}");
        {
            let collected = events.lock().unwrap();
            let session = collected.iter().find(|event| event["runId"] == run && event["kind"] == "session").unwrap();
            assert_eq!(session["data"],format!("title-fixture-{source:?}"));
            let done = collected.iter().find(|event| event["runId"] == run && event["kind"] == "done").unwrap();
            assert_eq!(done["sourceRunId"], run);
            assert_eq!(done["sessionId"],format!("title-fixture-{source:?}"));
            assert_eq!(done["data"]["usage"]["output_tokens"], 5);
            assert_ne!(done["data"]["interrupted"], true);
        }
        if matches!(source, Source::Plugin | Source::Mission) {
            assert!(chat_events.lock().unwrap().is_empty());
        }
        assert!(!app.state::<AppState>().processes.0.lock().unwrap().is_empty());
        std::fs::write(workspace.join("origin-exit-release"), b"release").unwrap();
        wait_for_settlement(&app, &events).await;
        assert!(title_origins::snapshot(&run).is_none());
        app.unlisten(listener);
        std::fs::remove_file(workspace.join("origin-first-release")).unwrap();
        std::fs::remove_file(workspace.join("origin-exit-release")).unwrap();
    }
    let title_rows: i64 = app.state::<AppState>().db.0.lock()
        .query_row("SELECT COUNT(*) FROM session_auto_titles", [], |row| row.get(0)).unwrap();
    assert_eq!(title_rows, 0);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn interrupt_kills_running_child() {
    let fixture = TestHarness::new().unwrap();
    let home = fixture.root();
    write_fake_cli(&fixture, "claude", true);
    let workspace = home.join("ws");

    let (app, events) = build_app(&fixture);
    let state = app.state::<AppState>();
    engine::send_message(
        state,
        "claude".to_string(),
        workspace.to_string_lossy().to_string(),
        None,
        "hi".to_string(),
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None, None, None,
    )
    .await
    .unwrap();

    // Wait for the session event (child registered under native id).
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let seen = events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e.get("kind").and_then(Value::as_str) == Some("session"));
        if seen {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no session event within 5s"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_fixture_started(&fixture, "claude");

    let killed = engine::interrupt_session(app.state::<AppState>(), "fake-hang-1".to_string())
        .await
        .unwrap();
    assert!(killed, "interrupt must find and kill the child");

    // Child exits shortly after start_kill.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if app
            .state::<AppState>()
            .processes
            .0
            .lock()
            .unwrap()
            .is_empty()
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "child still registered after kill"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !events
        .lock()
        .unwrap()
        .iter()
        .any(|event| matches!(event["kind"].as_str(), Some("done" | "error")))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "interrupt did not publish a terminal event"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// The JS side invokes with camelCase args (`workspacePath`, `sessionId`,
/// `imagePaths`) against snake_case Rust params; this drives the real IPC
/// router to prove that contract plus the command's presence in the handler.
#[test]
fn ipc_send_message_accepts_camel_case_args() {
    let fixture = TestHarness::new().unwrap();
    let home = fixture.root();
    write_fake_cli(&fixture, "claude", false);
    let workspace = home.join("ws");
    let (app, events) = build_app(&fixture);
    let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();

    let res = tauri::test::get_ipc_response(
        &webview,
        tauri::webview::InvokeRequest {
            cmd: "send_message".into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: if cfg!(windows) {
                "http://tauri.localhost"
            } else {
                "tauri://localhost"
            }
            .parse()
            .unwrap(),
            body: tauri::ipc::InvokeBody::Json(serde_json::json!({
                "engine": "claude",
                "workspacePath": workspace.to_string_lossy(),
                "sessionId": null,
                "prompt": "hi",
                "imagePaths": null,
                "model": null,
            })),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.to_string(),
        },
    );
    let body = res.unwrap_or_else(|e| panic!("IPC send_message failed: {e}"));
    let value = body.deserialize::<Value>().unwrap();
    let run_id = value.get("runId").and_then(Value::as_str).unwrap_or("");
    assert!(!run_id.is_empty(), "expected runId in response: {value}");
    tauri::async_runtime::block_on(wait_for_settlement(&app, &events));
    assert_fixture_started(&fixture, "claude");
    assert!(events
        .lock()
        .unwrap()
        .iter()
        .any(|event| event["kind"] == "session" && event["data"] == "fake-session-123"));
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn omp_send_uses_persisted_tier_and_model_without_touching_cli_config() {
    let fixture = TestHarness::new().unwrap();
    let home = fixture.root();
    write_fake_cli(&fixture, "omp", false);
    let workspace = home.join("ws");
    let (app, events) = build_app(&fixture);
    let mut settings = ccgui_next_lib::settings::AppSettings::default();
    for (model, tier) in [
        ("openai-codex/gpt-5.4", Some("priority")),
        ("openai-codex/gpt-5.4", Some("default")),
        ("openai-codex/gpt-5.4", None),
        ("openai/gpt-5.4", Some("priority")),
        ("anthropic/claude", Some("priority")),
        ("google/gemini", Some("priority")),
        ("openai-codex/gpt-5.4", Some("priority")),
    ] {
        settings.default_models.insert("omp".into(), model.into());
        settings.omp_openai_service_tier = tier.map(str::to_string);
        ccgui_next_lib::settings::update_app_settings(app.handle().clone(), settings.clone())
            .unwrap();
        let persisted: Value = serde_json::from_str(
            &std::fs::read_to_string(home.join(".ccgui-next/settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(persisted["defaultModels"]["omp"], model);
        assert_eq!(persisted["ompOpenaiServiceTier"].as_str(), tier);
        events.lock().unwrap().clear();
        for file in ["omp-args.txt", "fixture-started.txt", "fixture-home.txt"] {
            let path = workspace.join(file);
            if path.exists() {
                std::fs::remove_file(path).unwrap();
            }
        }
        engine::send_message(
            app.state(),
            "omp".into(),
            workspace.to_string_lossy().into(),
            None,
            "hi".into(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None, None, None,
        )
        .await
        .unwrap();
        wait_for_settlement(&app, &events).await;
        assert_fixture_started(&fixture, "omp");
        let text = std::fs::read_to_string(workspace.join("omp-args.txt")).unwrap();
        let args: Vec<_> = text.lines().collect();
        assert!(args.windows(2).any(|a| a == ["--model", model]));
        let actual = args
            .iter()
            .position(|a| *a == "--service-tier")
            .map(|i| args[i + 1]);
        let expected = if model.starts_with("openai-codex/") {
            tier
        } else {
            None
        };
        assert_eq!(actual, expected, "model {model}");
        assert!(events
            .lock()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "delta" && e["data"] == "ok"));
    }
    assert!(!home.join(".omp/agent/config.yml").exists());
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn missing_fake_cli_never_falls_back_to_installed_or_external_binaries() {
    let fixture = TestHarness::new().unwrap();
    let home = fixture.root().to_path_buf();
    let workspace = home.join("ws");
    let (app, events) = build_app(&fixture);
    let fake = write_fake_cli(&fixture, "claude", false);
    std::fs::remove_file(fake).unwrap();
    let external_binary = std::env::current_exe().unwrap();
    assert!(fixture.register_cli("claude", &external_binary).is_err());

    // Both a removed registered CLI and an absolute executable outside the
    // fixture must fail before spawn, even with the real process PATH intact.
    for custom_binary in [None, Some(external_binary)] {
        let mut settings = ccgui_next_lib::settings::AppSettings::default();
        if let Some(path) = custom_binary {
            settings.bin_overrides.insert(
                "claudeBin".into(),
                Value::String(path.to_string_lossy().into()),
            );
        }
        std::fs::write(
            home.join(".ccgui-next/settings.json"),
            serde_json::to_vec(&settings).unwrap(),
        )
        .unwrap();
        engine::resolve::clear_search_paths_cache();
        let error = engine::send_message(
            app.state(),
            "claude".into(),
            workspace.to_string_lossy().into(),
            None,
            "hi".into(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None, None, None,
        )
        .await
        .err()
        .expect("missing or external fake CLI must fail");
        assert!(
            error.contains("failed to spawn") && error.contains("missing-fake-cli"),
            "unexpected refusal: {error}"
        );
        assert!(app
            .state::<AppState>()
            .processes
            .0
            .lock()
            .unwrap()
            .is_empty());
        assert!(!workspace.join("fixture-started.txt").exists());
        assert!(!events
            .lock()
            .unwrap()
            .iter()
            .any(|event| event["kind"] == "delta"));
    }
    drop(app);
    drop(fixture);
    assert!(!home.exists(), "owned scratch root must be cleaned");
}

/// A stand-in for Codex Desktop's app-tools pipe, served by this test under a
/// fixture-only name. It records sends and scripts the thread's readings: the
/// `before` reading until something was sent, then each reading takes the
/// next scripted snapshot, the last one repeating.
#[cfg(windows)]
struct FakeDesktop {
    sends: Arc<Mutex<Vec<Value>>>,
}

#[cfg(windows)]
impl FakeDesktop {
    fn serve(fixture: &TestHarness, thread: &str, status: &str, after: Vec<Value>) -> Self {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::windows::named_pipe::ServerOptions;
        let name = format!(
            r"\\.\pipe\ccgui-fixture-desktop-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        );
        fixture.register_codex_desktop_pipe(&name).unwrap();
        let workspace = fixture.root().join("ws").to_string_lossy().to_string();
        let before = serde_json::json!({
            "schemaVersion": 1,
            "thread": {"id": thread, "status": {"type": status}, "cwd": workspace},
            "turns": [{"id": "desktop-turn-0", "status": "completed", "items": [
                {"type": "userMessage", "id": "u0"},
                {"type": "agentMessage", "id": "a0", "text": "earlier answer"}]}],
        });
        let sends = Arc::new(Mutex::new(Vec::new()));
        let readings = Arc::new(Mutex::new((before, after, 0usize)));
        let mut server = ServerOptions::new().first_pipe_instance(true).create(&name).unwrap();
        let recorded = Arc::clone(&sends);
        tokio::spawn(async move {
            loop {
                if server.connect().await.is_err() {
                    return;
                }
                let mut connection = server;
                server = match ServerOptions::new().create(&name) {
                    Ok(next) => next,
                    Err(_) => return,
                };
                let (recorded, readings) = (Arc::clone(&recorded), Arc::clone(&readings));
                tokio::spawn(async move {
                    while let Ok(length) = connection.read_u32_le().await {
                        let mut body = vec![0; length as usize];
                        if connection.read_exact(&mut body).await.is_err() {
                            return;
                        }
                        let request: Value = serde_json::from_slice(&body).unwrap();
                        let params = &request["params"];
                        let result = match (request["method"].as_str(), params["tool"].as_str()) {
                            (Some("tools/list"), _) => serde_json::json!({"tools": [
                                {"namespace": "codex_app", "name": "read_thread"},
                                {"namespace": "codex_app", "name": "send_message_to_thread"}]}),
                            (Some("tools/call"), Some(tool)) => {
                                let text = if tool == "send_message_to_thread" {
                                    recorded.lock().unwrap().push(params.clone());
                                    serde_json::json!({"threadId": params["arguments"]["threadId"]})
                                } else {
                                    let sent = !recorded.lock().unwrap().is_empty();
                                    let mut readings = readings.lock().unwrap();
                                    let (before, after, next) = &mut *readings;
                                    if !sent || after.is_empty() {
                                        before.clone()
                                    } else {
                                        let reading = after[(*next).min(after.len() - 1)].clone();
                                        *next += 1;
                                        reading
                                    }
                                };
                                serde_json::json!({"success": true, "contentItems": [
                                    {"type": "inputText", "text": text.to_string()}]})
                            }
                            _ => serde_json::json!({}),
                        };
                        let reply = serde_json::to_vec(&serde_json::json!({
                            "jsonrpc": "2.0", "id": request["id"], "result": result})).unwrap();
                        if connection.write_u32_le(reply.len() as u32).await.is_err()
                            || connection.write_all(&reply).await.is_err()
                        {
                            return;
                        }
                    }
                });
            }
        });
        FakeDesktop { sends }
    }
}

#[cfg(windows)]
fn desktop_reading(thread: &str, workspace: &str, thread_status: &str, turn_status: &str, items: Value) -> Value {
    serde_json::json!({
        "schemaVersion": 1,
        "thread": {"id": thread, "status": {"type": thread_status}, "cwd": workspace},
        "turns": [{"id": "desktop-turn-1", "status": turn_status, "items": items},
            {"id": "desktop-turn-0", "status": "completed", "items": []}],
    })
}

#[cfg(windows)]
async fn wait_for_terminal(events: &Arc<Mutex<Vec<Value>>>, run: &str) -> Value {
    let mut terminal = None;
    wait_until("the hand-off run to settle", || {
        terminal = events
            .lock()
            .unwrap()
            .iter()
            .find(|event| event["runId"] == run && matches!(event["kind"].as_str(), Some("done" | "error")))
            .cloned();
        terminal.is_some()
    })
    .await;
    terminal.unwrap()
}

#[cfg(windows)]
fn enable_desktop_handoff(fixture: &TestHarness) {
    let mut settings = ccgui_next_lib::settings::read_settings().unwrap_or_default();
    settings.codex_desktop_handoff_enabled = true;
    std::fs::write(
        fixture.root().join(".ccgui-next/settings.json"),
        serde_json::to_vec(&settings).unwrap(),
    )
    .unwrap();
}

/// Codex Desktop holds the thread, so the fake app-server cannot resume it:
/// the send fails closed by default; with explicit opt-in it goes to Desktop
/// and the run follows Desktop's turn to its end. A
/// request Desktop cannot honor and a stop during the turn each end with
/// their own banner and never resend.
#[cfg(windows)]
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_thread_held_by_codex_desktop_continues_there() {
    const THREAD: &str = "01a100bc-fdfa-7dd1-b02a-cf2a51383059";
    let fixture = TestHarness::new().unwrap();
    write_fake_codex_held_elsewhere(&fixture, THREAD);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    let running = desktop_reading(THREAD, &workspace, "active", "inProgress", serde_json::json!([
        {"type": "functionCallOutput", "id": "f1", "name": "send_message_to_thread", "namespace": "codex_app"},
        {"type": "agentMessage", "id": "a1", "text": "looking at it", "phase": "commentary"},
        {"type": "commandExecution", "id": "c1", "command": "git status", "cwd": workspace, "status": "inProgress"}]));
    let finished = desktop_reading(THREAD, &workspace, "idle", "completed", serde_json::json!([
        {"type": "functionCallOutput", "id": "f1", "name": "send_message_to_thread", "namespace": "codex_app"},
        {"type": "agentMessage", "id": "a1", "text": "looking at it", "phase": "commentary"},
        {"type": "commandExecution", "id": "c1", "command": "git status", "cwd": workspace,
            "status": "completed", "exitCode": 0},
        {"type": "agentMessage", "id": "a2", "text": "done from desktop", "phase": "final_answer"}]));
    let desktop = FakeDesktop::serve(&fixture, THREAD, "idle", vec![running.clone(), finished]);
    let send = |run: &str, images: Option<Vec<String>>| {
        engine::send_message(
            app.state::<AppState>(), "codex".into(), workspace.clone(), Some(THREAD.into()),
            "好的 🧭".into(), images, None, None, Some("bypass".into()), None, Some(run.into()), None,
            None, None, None,
        )
    };

    send("desktop-disabled", None).await.unwrap();
    let terminal = wait_for_terminal(&events, "desktop-disabled").await;
    assert_eq!(terminal["kind"], "error");
    assert!(
        terminal["data"]
            .as_str()
            .unwrap()
            .starts_with("[codex-desktop:disabled]"),
        "{terminal}"
    );
    assert!(desktop.sends.lock().unwrap().is_empty());
    assert!(!events.lock().unwrap().iter().any(|event| {
        event["runId"] == "desktop-disabled"
            && matches!(event["kind"].as_str(), Some("handoff" | "done"))
    }));
    wait_until("the disabled run to drain", || {
        app.state::<AppState>()
            .processes
            .0
            .lock()
            .unwrap()
            .is_empty()
    })
    .await;

    enable_desktop_handoff(&fixture);
    send("desktop-handoff", None).await.unwrap();
    let terminal = wait_for_terminal(&events, "desktop-handoff").await;
    assert_eq!(terminal["kind"], "done", "unexpected end: {terminal}");
    let collected: Vec<Value> = events
        .lock()
        .unwrap()
        .iter()
        .filter(|event| event["runId"] == "desktop-handoff")
        .cloned()
        .collect();
    let stages: Vec<&str> = collected
        .iter()
        .filter(|event| event["kind"] == "handoff")
        .filter_map(|event| event["data"]["stage"].as_str())
        .collect();
    assert_eq!(stages, ["delivering", "waiting", "running"]);
    let answers: Vec<&str> = collected
        .iter()
        .filter(|event| event["kind"] == "message" && event["data"]["role"] == "assistant")
        .filter_map(|event| event["data"]["text"].as_str())
        .collect();
    assert_eq!(answers, ["looking at it", "done from desktop"], "each item once, earlier turns never");
    assert!(collected.iter().any(|event| event["kind"] == "message" && event["data"]["role"] == "tool"));
    let sends = desktop.sends.lock().unwrap().clone();
    assert_eq!(sends.len(), 1);
    assert_eq!(
        sends[0]["arguments"],
        serde_json::json!({"threadId": THREAD, "hostId": "local", "prompt": "好的 🧭"})
    );
    assert_eq!(sends[0]["threadId"], THREAD);
    // Remembered as a digest only, so history can show this delivery, and no
    // other tool's, as the user's own row.
    use sha2::Digest as _;
    assert_eq!(
        app.state::<AppState>().db.codex_desktop_prompts(THREAD).unwrap(),
        std::collections::HashSet::from([format!("{:x}", sha2::Sha256::digest("好的 🧭".as_bytes()))])
    );

    // Images cannot travel to Desktop: refused before anything is sent.
    send("desktop-images", Some(vec!["shot.png".into()])).await.unwrap();
    let terminal = wait_for_terminal(&events, "desktop-images").await;
    assert!(terminal["data"].as_str().unwrap().starts_with("[codex-desktop:images]"), "{terminal}");
    assert_eq!(desktop.sends.lock().unwrap().len(), 1);

    // A stop after delivery ends following without asserting Desktop finished.
    // The fake now repeats the finished turn, which predates this delivery,
    // so the run is still waiting on Desktop when the stop arrives.
    send("desktop-stop", None).await.unwrap();
    wait_until("the second delivery", || desktop.sends.lock().unwrap().len() == 2).await;
    assert!(app.state::<AppState>().processes.kill("desktop-stop"));
    let terminal = wait_for_terminal(&events, "desktop-stop").await;
    assert!(
        terminal["data"].as_str().unwrap_or_default().starts_with("[codex-desktop:stopped]"),
        "{terminal}"
    );
    wait_until("the stopped run to drain", || {
        app.state::<AppState>().processes.0.lock().unwrap().is_empty()
    })
    .await;
}

/// Desktop answers but has not loaded the thread: another client holds it,
/// so the message is not handed over.
#[cfg(windows)]
#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_thread_held_by_another_client_is_not_handed_to_desktop() {
    const THREAD: &str = "01a100af-7c19-7ed0-89db-7751484da4db";
    let fixture = TestHarness::new().unwrap();
    write_fake_codex_held_elsewhere(&fixture, THREAD);
    let workspace = fixture.root().join("ws").to_string_lossy().to_string();
    let (app, events) = build_app(&fixture);
    let desktop = FakeDesktop::serve(&fixture, THREAD, "notLoaded", Vec::new());
    enable_desktop_handoff(&fixture);
    engine::send_message(
        app.state::<AppState>(), "codex".into(), workspace, Some(THREAD.into()), "继续".into(),
        None, None, None, Some("bypass".into()), None, Some("held-elsewhere".into()), None,
        None, None, None,
    )
    .await
    .unwrap();
    let terminal = wait_for_terminal(&events, "held-elsewhere").await;
    assert!(terminal["data"].as_str().unwrap().starts_with("[codex-desktop:elsewhere]"), "{terminal}");
    assert!(desktop.sends.lock().unwrap().is_empty());
}
