//! Offline Windows Codex app-server probe. Each test runs in a separate test
//! process and an explicitly selected temporary desktop profile. A pinned Node
//! fixture emits real stdio protocol frames, including a 400 KiB response split
//! across pipe reads. No engine credentials or installed application are used.
#![cfg(target_os = "windows")]

use ccgui_next_lib::db::Db;
use ccgui_next_lib::engine::{self, ProcessRegistry};
use ccgui_next_lib::event_sink::{BroadcastEmit, Emit, EventSink, ENGINE_EVENT_NAME};
use ccgui_next_lib::AppState;
use serde_json::Value;
use std::sync::{Arc, Mutex};
#[path = "fixtures/offline_profile.rs"]
mod offline_profile;
use offline_profile::isolated;

/// Collects the batched `engine://event` payloads the reader emits.
struct Capture(Mutex<Vec<Value>>);

impl Emit for Capture {
    fn emit_json(&self, name: &str, raw_json: &str) {
        if name != ENGINE_EVENT_NAME {
            return;
        }
        if let Ok(batch) = serde_json::from_str::<Vec<Value>>(raw_json) {
            self.0.lock().unwrap().extend(batch);
        }
    }
}

fn fixture(scenario: &str) -> std::path::PathBuf {
    let home = offline_profile::initialize();
    std::env::set_var("HOME", &home);
    std::env::set_var("APPDATA", home.join("appdata"));
    std::env::set_var("USERPROFILE", &home);
    std::env::set_var("LOCALAPPDATA", home.join("localappdata"));
    std::env::set_var("CODEX_HOME", home.join("codex-home"));
    let bin_dir = home.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::write(bin_dir.join("scenario"),scenario).unwrap();
    let shim = bin_dir.join("codex.cmd");
    std::fs::write(&shim,"@echo off\r\nnode \"%~dp0codex_probe.cjs\" %*\r\n").unwrap();
    std::fs::write(bin_dir.join("codex_probe.cjs"), include_bytes!("fixtures/codex_probe.cjs")).unwrap();
    std::fs::write(ccgui_next_lib::paths::settings_path(), serde_json::json!({"codexBin":shim}).to_string()).unwrap();
    assert_eq!(ccgui_next_lib::settings::read_settings().unwrap().bin_override("codex"), shim.to_str());
    home
}

fn build_state(home: &std::path::Path) -> (AppState, Arc<Capture>) {
    ccgui_next_lib::paths::ensure_dirs().unwrap();
    let capture = Arc::new(Capture(Mutex::new(Vec::new())));
    let emitter = Arc::clone(&capture) as Arc<dyn Emit>;
    let sink = EventSink::new(Arc::clone(&emitter));
    let state = AppState {
        db: Arc::new(Db::open_at(&home.join("app.db")).unwrap()),
        sink,
        plugin_sink: EventSink::with_name(Arc::clone(&emitter), ccgui_next_lib::event_sink::PLUGIN_AGENT_EVENT_NAME),
        mission_sink: EventSink::with_name(Arc::clone(&emitter), ccgui_next_lib::event_sink::MISSION_AGENT_EVENT_NAME),
        terminal_sink: EventSink::with_name(
            Arc::clone(&emitter),
            ccgui_next_lib::terminal::TERMINAL_OUTPUT_EVENT,
        ),
        terminals: ccgui_next_lib::terminal::TerminalRegistry::default(),
        processes: Arc::new(ProcessRegistry::default()),
        emitters: BroadcastEmit::new(emitter),
        web: ccgui_next_lib::web::WebAccessState::default(),
        relay: ccgui_next_lib::relay::RelayState::default(),
        dsh_host: Arc::new(ccgui_next_lib::dsh_host::DshHostState::default()),
        agy_acp: Arc::default(),
        opencode_server: std::sync::Arc::new(
            ccgui_next_lib::engine::opencode_server::OpencodeServerState::default(),
        ),
        worktree_creations: ccgui_next_lib::git_worktree::CreationRegistry::default(),
    };
    (state, capture)
}

async fn send_codex_and_wait(
    state: &AppState,
    events: &Arc<Capture>,
    deadline_ms: u64,
) -> Vec<Value> {
    let workspace = offline_profile::home().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let result = engine::send_message_inner(
        state,
        "codex".to_string(),
        workspace.to_string_lossy().to_string(),
        None,
        "hi".to_string(),
        None,
        None,
        None,
        None,
        None,
        Some("run-client-probe".into()),
        None,
        None,
    )
    .await
    .expect("send_message must succeed");
    assert_eq!(result.run_id, "run-client-probe");

    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(deadline_ms);
    loop {
        let kinds: Vec<String> = events
            .0
            .lock()
            .unwrap()
            .iter()
            .filter_map(|e| e.get("kind").and_then(Value::as_str).map(str::to_string))
            .collect();
        if kinds.iter().any(|k| k == "done") || kinds.iter().any(|k| k == "error") {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no done/error within {deadline_ms}ms; kinds={kinds:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let collected = events.0.lock().unwrap().clone();
    assert!(collected
        .iter()
        .all(|event| event["runId"] == "run-client-probe"));
    collected
}

fn collected_text(events: &[Value]) -> String {
    events.iter().filter(|event| event["kind"] == "delta")
        .filter_map(|event| event["data"].as_str()).collect()
}

#[tokio::test]
async fn codex_error_before_session_id_keeps_the_client_run_id() {
    if isolated("codex_error_before_session_id_keeps_the_client_run_id") { return; }
    let home = fixture("early-error");
    let (state, events) = build_state(&home);
    let collected = send_codex_and_wait(&state, &events, 15_000).await;
    let error = collected.iter().find(|e| e["kind"] == "error").unwrap();
    assert!(error["sessionId"].is_null());
    assert_eq!(error["data"], "failed before thread started");
}

#[tokio::test]
async fn codex_normal_turn_settles_with_done() {
    if isolated("codex_normal_turn_settles_with_done") { return; }
    let home = fixture("normal");

    let (state, events) = build_state(&home);
    let collected = send_codex_and_wait(&state, &events, 15_000).await;
    let kinds: Vec<&str> = collected
        .iter()
        .filter_map(|e| e.get("kind").and_then(Value::as_str))
        .collect();
    assert!(
        kinds.contains(&"done"),
        "codex normal turn never settled: {kinds:?}"
    );
    let text = collected_text(&collected);
    assert!(
        text.contains("hello from fake codex"),
        "agent text missing: {text:?}"
    );
    // Registry drains after the run.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while state.processes.0.lock().unwrap().len() > 0 {
        assert!(std::time::Instant::now() < deadline, "registry not drained");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn codex_long_final_message_settles_and_keeps_text() {
    if isolated("codex_long_final_message_settles_and_keeps_text") { return; }
    let home = fixture("long");

    let (state, events) = build_state(&home);
    let collected = send_codex_and_wait(&state, &events, 20_000).await;
    let kinds: Vec<&str> = collected
        .iter()
        .filter_map(|e| e.get("kind").and_then(Value::as_str))
        .collect();
    assert!(
        kinds.contains(&"done"),
        "codex long turn never settled: {kinds:?}"
    );
    let text = collected_text(&collected);
    assert!(
        text.contains("LONG-ANSWER-START") && text.contains("LONG-ANSWER-END"),
        "long agent message corrupted/dropped: len={} head={:?}",
        text.len(),
        &text[..text.len().min(80)]
    );
    let body = text.strip_prefix("LONG-ANSWER-START|").unwrap().strip_suffix("|LONG-ANSWER-END").unwrap();
    assert_eq!(body.len(),400 * 1024);
    assert!(body.bytes().all(|byte| byte == b'x'));
}
