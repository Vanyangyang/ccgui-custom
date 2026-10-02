//! Hermetic send-path tests: explicitly registered fake CLIs emitting stream-json
//! NDJSON, real send_message command, real EventSink, events captured via
//! listen_any. Run: cargo test --features test-harness --test send_path

use ccgui_next_lib::config::ConfigStore;
use ccgui_next_lib::db::Db;
use ccgui_next_lib::engine::{self, ProcessRegistry};
use ccgui_next_lib::event_sink::{Emit, EventSink, ENGINE_EVENT_NAME};
use ccgui_next_lib::test_harness::TestHarness;
use ccgui_next_lib::AppState;
use serde_json::Value;
use std::sync::{Arc, Mutex, Weak};
use tauri::{Listener, Manager};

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

fn write_fake_cli(fixture: &TestHarness, name: &str, hang: bool) -> std::path::PathBuf {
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
    #[cfg(windows)]
    let (path, script) = {
        let path = fixture.root().join("bin").join(format!("{name}.ps1"));
        let mut script = format!(
            "[IO.File]::WriteAllText('fixture-started.txt', '{name}')\r\n[IO.File]::WriteAllText('fixture-home.txt', $env:HOME)\r\n"
        );
        if name == "omp" {
            script.push_str("[IO.File]::WriteAllLines('omp-args.txt', [string[]]$args)\r\n");
        } else {
            script.push_str("$null = [Console]::In.ReadLine()\r\n");
        }
        for line in &lines {
            script.push_str(&format!("[Console]::Out.WriteLine('{}')\r\n", line));
        }
        script.push_str("[Console]::Out.Flush()\r\n");
        if hang {
            script.push_str("Start-Sleep -Seconds 60\r\n");
        }
        (path, script)
    };
    #[cfg(unix)]
    let (path, script) = {
        let path = fixture.root().join("bin").join(name);
        let mut script = format!(
            "#!/bin/sh\nprintf '%s' '{name}' > fixture-started.txt\nprintf '%s' \"$HOME\" > fixture-home.txt\n"
        );
        if name == "omp" {
            script.push_str("printf '%s\\n' \"$@\" > omp-args.txt\n");
        } else {
            script.push_str("read -r line\n");
        }
        for line in &lines {
            script.push_str(&format!("printf '%s\\n' '{}'\n", line));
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
        opencode_server: std::sync::Arc::new(
            ccgui_next_lib::engine::opencode_server::OpencodeServerState::default(),
        ),
        worktree_creations: ccgui_next_lib::git_worktree::CreationRegistry::default(),
    };
    app.manage(state);
    app.manage(ConfigStore::default());
    fixture.track_processes(Arc::clone(&app.state::<AppState>().processes));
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
