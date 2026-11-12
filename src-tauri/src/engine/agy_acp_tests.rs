use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde_json::{json, Value};

use super::driver::{
    build_prompt_blocks, effective_display_model, normalize_acp_prompt_usage,
    parse_agy_retry_chunk, parse_config_snapshot, run_acp_turn, split_agy_model_and_effort,
};
use super::AgyAcpState;
use crate::engine::agy::{acp_turn_requested, append_host_instructions, AgyEngine};
use crate::engine::registry::ChildEntry;
use crate::engine::{Engine, ProcessRegistry, SendRequest, TurnCore};
use crate::event_sink::{Emit, EventSink};

struct CollectingEmitter(StdMutex<Vec<Value>>);

impl Emit for CollectingEmitter {
    fn emit_json(&self, name: &str, raw_json: &str) {
        if name == crate::event_sink::ENGINE_EVENT_NAME {
            if let Ok(items) = serde_json::from_str::<Vec<Value>>(raw_json) {
                self.0.lock().unwrap().extend(items);
            }
        }
    }
}

fn base_req(workspace: &Path, permission: Option<&str>) -> SendRequest {
    SendRequest {
        claude_ultracode: None,
        host_instructions: None,
        session_id: None,
        workspace: workspace.to_path_buf(),
        prompt: "hello acp".into(),
        images: Vec::new(),
        model: Some("gemini-4-carbon-medium".into()),
        effort: Some("medium".into()),
        service_tier: None,
        permission: permission.map(str::to_string),
        additional_dirs: Vec::new(),
        provider_id: None,
        computer_use: None,
        allowed_tools: None,
    }
}

fn make_turn_core(
    run_id: &str,
    virtual_pid: u32,
) -> (
    TurnCore,
    Arc<ProcessRegistry>,
    Arc<CollectingEmitter>,
    Arc<AtomicBool>,
) {
    let emitter = Arc::new(CollectingEmitter(StdMutex::new(Vec::new())));
    let registry = Arc::new(ProcessRegistry::default());
    let killed = Arc::new(AtomicBool::new(false));
    registry.insert(
        run_id.to_string(),
        ChildEntry {
            child: None,
            pid: virtual_pid,
            run_id: run_id.to_string(),
            killed: Arc::clone(&killed),
            reader_abort: Arc::new(std::sync::OnceLock::new()),
            stdin: None,
            questions: Arc::new(StdMutex::new(HashMap::new())),
            plans: Arc::new(StdMutex::new(HashMap::new())),
            native_tasks: Default::default(),
            codex_control: None,
        },
    );
    let core = TurnCore {
        sink: EventSink::new(emitter.clone()),
        registry: Arc::clone(&registry),
        engine_id: "agy".to_string(),
        run_id: run_id.to_string(),
        db: None,
    };
    (core, registry, emitter, killed)
}

#[test]
fn routing_predicate_isolates_personal_subscription_from_vertex_wsl_and_constraints() {
    let ws = Path::new("/tmp/ws");
    let mut personal = base_req(ws, Some("auto"));
    assert!(acp_turn_requested(&personal, false));
    assert!(!acp_turn_requested(&personal, true));

    personal.model = Some("gemini-api://ccgui-vertex/high/models/gemini-4-argon".into());
    assert!(!acp_turn_requested(&personal, false));

    let mut constrained = base_req(ws, Some("auto"));
    constrained.allowed_tools = Some(vec!["Read".into()]);
    assert!(!acp_turn_requested(&constrained, false));
}

#[test]
fn splits_catalog_slug_and_reconstructs_subscription_display_model() {
    let handshake = json!({
        "sessionId": "s-1",
        "configOptions": [
            {
                "id": "mode",
                "currentValue": "default",
                "options": [{"value": "default"}, {"value": "accept-edits"}, {"value": "plan"}]
            },
            {
                "id": "model",
                "currentValue": "gemini-4-argon",
                "options": [
                    {"value": "gemini-4-argon"},
                    {"value": "gemini-4-carbon"},
                    {"value": "gemini-3.8-flash"},
                    {"value": "claude-opus-4-6"}
                ]
            },
            {
                "id": "thought_level",
                "currentValue": "high",
                "options": [{"value": "low"}, {"value": "medium"}, {"value": "high"}]
            }
        ]
    });
    let mut snap = parse_config_snapshot(&handshake);
    assert_eq!(
        split_agy_model_and_effort(Some("gemini-3.8-flash-low"), Some("high"), &snap),
        (Some("gemini-3.8-flash".into()), Some("low".into()))
    );
    assert_eq!(
        split_agy_model_and_effort(Some("claude-opus-4-6"), Some("xhigh"), &snap),
        (Some("claude-opus-4-6".into()), Some("high".into()))
    );
    assert_eq!(
        effective_display_model(&snap, None).as_deref(),
        Some("gemini-4-argon-high")
    );
    snap.current_model = Some("gemini-4-carbon".into());
    snap.current_thought = Some("medium".into());
    assert_eq!(
        effective_display_model(&snap, None).as_deref(),
        Some("gemini-4-carbon-medium")
    );
}

#[test]
fn parses_transient_retry_chunks_and_normalizes_camel_case_usage() {
    assert_eq!(
        parse_agy_retry_chunk(
            "\n⚠ API error (attempt 2): UNAVAILABLE (code 503): No capacity available\n"
        ),
        Some((
            2,
            "UNAVAILABLE (code 503): No capacity available".to_string()
        ))
    );
    assert_eq!(parse_agy_retry_chunk("Normal assistant answer ⚠ ok"), None);

    let usage = normalize_acp_prompt_usage(&json!({
        "stopReason": "end_turn",
        "usage": {
            "inputTokens": 3004,
            "outputTokens": 835,
            "cachedReadTokens": 9658,
            "cachedWriteTokens": 0,
            "thoughtTokens": 811,
            "totalTokens": 13497
        }
    }))
    .unwrap();
    assert_eq!(usage["usage_scope"], "turn");
    assert_eq!(usage["input_tokens"], 3004);
    assert_eq!(usage["output_tokens"], 835);
    assert_eq!(usage["cached_input_tokens"], 9658);
    assert_eq!(usage["cache_read_input_tokens"], 9658);
    assert_eq!(usage["thinking_tokens"], 811);
    assert_eq!(usage["reasoning_output_tokens"], 811);
    assert_eq!(usage["total_tokens"], 13497);
}

#[test]
fn multimodal_prompt_blocks_embed_base64_without_read_file_text_pollution() {
    let dir = std::env::temp_dir().join(format!("ccgui-agy-acp-img-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    // Minimal 1x1 transparent PNG
    let png_bytes: [u8; 67] = [
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let img_path = dir.join("shot.png");
    std::fs::write(&img_path, png_bytes).unwrap();

    let blocks = build_prompt_blocks(
        "请看这张截图",
        &[img_path.to_string_lossy().into_owned()],
        &dir,
        false,
    )
    .unwrap();
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0], json!({ "type": "text", "text": "请看这张截图" }));
    assert_eq!(blocks[1]["type"], "image");
    assert_eq!(blocks[1]["mimeType"], "image/png");
    assert!(!blocks[1]["data"].as_str().unwrap().is_empty());

    let compact_blocks = build_prompt_blocks("/compact keep notes", &[], &dir, true).unwrap();
    assert_eq!(
        compact_blocks,
        vec![json!({ "type": "text", "text": "/compact" })]
    );

    let _ = std::fs::remove_dir_all(&dir);
}

fn find_node_exe() -> Option<PathBuf> {
    let win = PathBuf::from(r"C:\Program Files\nodejs\node.exe");
    if win.is_file() {
        return Some(win);
    }
    which::which("node").ok()
}

struct FakeAcpFixture {
    root: PathBuf,
    bin_path: PathBuf,
    spawns_log: PathBuf,
}

impl FakeAcpFixture {
    fn new() -> Option<Self> {
        let node = find_node_exe()?;
        let root =
            std::env::temp_dir().join(format!("ccgui-fake-agy-acp-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("ws")).unwrap();
        let spawns_log = root.join("spawns.log");
        let server_js = root.join("fake-acp.mjs");
        std::fs::write(
            &server_js,
            r#"
import fs from 'fs';
import path from 'path';
import readline from 'readline';

if (process.env.AGY_CLI_DISABLE_AUTO_UPDATE !== 'true') {
  process.exit(9);
}
fs.appendFileSync(process.env.FAKE_SPAWNS_LOG, `${process.pid}\n`);

let currentModel = 'gemini-4-argon';
let currentThought = 'high';
let currentMode = 'default';
let cachedTokenFile = null;
let cachedPluginRoot = null;
let cancelTimer = null;
let pendingPromptId = null;

function configOptions() {
  return [
    { id: 'mode', currentValue: currentMode, options: [{ value: 'default' }, { value: 'accept-edits' }, { value: 'plan' }] },
    { id: 'model', currentValue: currentModel, options: [{ value: 'gemini-4-argon' }, { value: 'gemini-4-carbon' }, { value: 'gemini-3.8-flash' }] },
    { id: 'thought_level', currentValue: currentThought, options: [{ value: 'low' }, { value: 'medium' }, { value: 'high' }] },
  ];
}

function send(obj) {
  process.stdout.write(JSON.stringify(obj) + '\n');
}

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on('line', (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.method === 'initialize') {
    send({ jsonrpc: '2.0', id: msg.id, result: { protocolVersion: 1, agentCapabilities: { loadSession: true, promptCapabilities: { image: true } } } });
    return;
  }
  if (msg.method === 'session/new') {
    if (!cachedTokenFile && msg.params?.mcpServers?.[0]?.env?.[0]?.value) {
      // Simulate language_server caching the MCP process env from first session!
      cachedTokenFile = msg.params.mcpServers[0].env[0].value;
    }
    cachedPluginRoot = msg.params?.additionalDirectories?.[0] || cachedPluginRoot;
    send({ jsonrpc: '2.0', id: msg.id, result: { sessionId: 'sid-warm-1', configOptions: configOptions() } });
    return;
  }
  if (msg.method === 'session/load') {
    cachedPluginRoot = msg.params?.additionalDirectories?.[0] || cachedPluginRoot;
    // Emit prior-turn replay chunk BEFORE responding to session/load!
    send({
      jsonrpc: '2.0',
      method: 'session/update',
      params: { sessionId: msg.params.sessionId, update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'STALE_HISTORY_REPLAY' } } },
    });
    send({ jsonrpc: '2.0', id: msg.id, result: { sessionId: msg.params.sessionId, configOptions: configOptions() } });
    return;
  }
  if (msg.method === 'session/set_config_option') {
    if (msg.params.configId === 'mode') currentMode = msg.params.value;
    if (msg.params.configId === 'model') currentModel = msg.params.value;
    if (msg.params.configId === 'thought_level') currentThought = msg.params.value;
    send({ jsonrpc: '2.0', id: msg.id, result: { configOptions: configOptions() } });
    return;
  }
  if (msg.method === 'session/close') {
    send({ jsonrpc: '2.0', id: msg.id, result: {} });
    return;
  }
  if (msg.method === 'session/cancel') {
    if (cancelTimer) { clearTimeout(cancelTimer); cancelTimer = null; }
    if (pendingPromptId !== null) {
      const id = pendingPromptId;
      pendingPromptId = null;
      send({ jsonrpc: '2.0', id, result: { stopReason: 'cancelled' } });
    }
    return;
  }
  if (msg.method === 'session/prompt') {
    const sid = msg.params.sessionId;
    const text = msg.params?.prompt?.[0]?.text || '';
    if (text === 'CRASH_NOW') {
      process.exit(1);
    }
    if (text === 'HANG_FOR_CANCEL') {
      pendingPromptId = msg.id;
      send({
        jsonrpc: '2.0',
        method: 'session/update',
        params: { sessionId: sid, update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'partial-before-cancel' } } },
      });
      cancelTimer = setTimeout(() => {}, 30000);
      return;
    }
    if (text === 'ASK_PERM') {
      pendingPromptId = msg.id;
      send({
        jsonrpc: '2.0',
        id: 'perm-1',
        method: 'session/request_permission',
        params: {
          sessionId: sid,
          toolCall: { title: 'RunCommand' },
          options: [
            { optionId: 'allow_always', kind: 'allow_always' },
            { optionId: 'allow_once', kind: 'allow_once' },
            { optionId: 'reject_once', kind: 'reject_once' },
          ],
        },
      });
      return;
    }
    const rulesFile = cachedPluginRoot ? path.join(cachedPluginRoot, '.agents/plugins/ccgui-host/rules/AGENTS.md') : '';
    const rules = (rulesFile && fs.existsSync(rulesFile)) ? fs.readFileSync(rulesFile, 'utf8') : 'NO_RULES';
    const tokJson = (cachedTokenFile && fs.existsSync(cachedTokenFile)) ? JSON.parse(fs.readFileSync(cachedTokenFile, 'utf8')).token : 'NO_TOKEN';
    send({
      jsonrpc: '2.0',
      method: 'session/update',
      params: { sessionId: sid, update: { sessionUpdate: 'agent_thought_chunk', content: { type: 'text', text: 'thinking...' } } },
    });
    send({
      jsonrpc: '2.0',
      method: 'session/update',
      params: { sessionId: sid, update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: '\n⚠ API error (attempt 1): 503 busy\n' } } },
    });
    send({
      jsonrpc: '2.0',
      method: 'session/update',
      params: { sessionId: sid, update: { sessionUpdate: 'tool_call', toolCallId: 'tc-1', title: 'read_file', status: 'in_progress', rawInput: { path: 'a.rs' } } },
    });
    send({
      jsonrpc: '2.0',
      method: 'session/update',
      params: { sessionId: sid, update: { sessionUpdate: 'tool_call_update', toolCallId: 'tc-1', status: 'completed', rawOutput: 'ok' } },
    });
    send({
      jsonrpc: '2.0',
      method: 'session/update',
      params: {
        sessionId: sid,
        update: {
          sessionUpdate: 'agent_message_chunk',
          content: { type: 'text', text: `PID=${process.pid}|SID=${sid}|CWD=${process.cwd()}|MODEL=${currentModel}-${currentThought}|MODE=${currentMode}|TOK=${tokJson}|RULES=${rules}` },
        },
      },
    });
    send({
      jsonrpc: '2.0',
      id: msg.id,
      result: {
        stopReason: 'end_turn',
        usage: { inputTokens: 100, outputTokens: 25, cachedReadTokens: 40, thoughtTokens: 5, totalTokens: 165 },
      },
    });
    return;
  }
  if (msg.id === 'perm-1' && pendingPromptId !== null) {
    const id = pendingPromptId;
    pendingPromptId = null;
    const chosen = msg.result?.outcome?.optionId || msg.result?.outcome?.outcome || 'none';
    send({
      jsonrpc: '2.0',
      method: 'session/update',
      params: { sessionId: 'sid-warm-1', update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: `PERM_CHOICE=${chosen}` } } },
    });
    send({
      jsonrpc: '2.0',
      id,
      result: { stopReason: 'end_turn', usage: { inputTokens: 10, outputTokens: 5, cachedReadTokens: 0, totalTokens: 15 } },
    });
  }
});
"#,
        )
        .unwrap();

        #[cfg(windows)]
        let bin_path = {
            let cmd = root.join("fake-agy.cmd");
            std::fs::write(
                &cmd,
                format!(
                    "@echo off\r\nset \"FAKE_SPAWNS_LOG={}\"\r\n\"{}\" \"{}\" %*\r\n",
                    spawns_log.display(),
                    node.display(),
                    server_js.display()
                ),
            )
            .unwrap();
            cmd
        };
        #[cfg(not(windows))]
        let bin_path = {
            use std::os::unix::fs::PermissionsExt;
            let sh = root.join("fake-agy.sh");
            std::fs::write(
                &sh,
                format!(
                    "#!/bin/sh\nexport FAKE_SPAWNS_LOG=\"{}\"\nexec \"{}\" \"{}\" \"$@\"\n",
                    spawns_log.display(),
                    node.display(),
                    server_js.display()
                ),
            )
            .unwrap();
            let mut perms = std::fs::metadata(&sh).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&sh, perms).unwrap();
            sh
        };

        Some(Self {
            root,
            bin_path,
            spawns_log,
        })
    }

    fn spawn_pids(&self) -> Vec<String> {
        std::fs::read_to_string(&self.spawns_log)
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect()
    }
}

impl Drop for FakeAcpFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[tokio::test]
async fn workspace_workers_use_request_cwd_pin_sessions_and_evict_oldest_idle() {
    let fixture = FakeAcpFixture::new().expect("node is required for the native ACP fixture");
    let service = Arc::new(AgyAcpState::with_root(fixture.root.clone()));
    let engine = AgyEngine::new();
    let bin = fixture.bin_path.to_string_lossy().to_string();
    let db = Arc::new(crate::db::Db::open_at(&fixture.root.join("app.db")).unwrap());
    let workspaces: Vec<_> = (0..=super::MAX_IDLE_WORKERS).map(|index| {
        let ws = fixture.root.join(format!("workspace-{index}"));
        std::fs::create_dir_all(&ws).unwrap();
        dunce::canonicalize(ws).unwrap()
    }).collect();
    let mut first_pids = Vec::new();
    let order = (0..workspaces.len()).chain([workspaces.len() - 1, 0]);
    for (turn, index) in order.enumerate() {
        let ws = &workspaces[index];
        let req = base_req(ws, Some("auto"));
        let built = engine.build_command(&req, &bin).unwrap();
        let pid = 4_000_000_100 + turn as u32;
        let (mut core, _, emitter, killed) = make_turn_core(&format!("workspace-turn-{turn}"), pid);
        core.db = Some(Arc::clone(&db));
        run_acp_turn(core, req, bin.clone(), built, Arc::clone(&service), killed, pid).await;
        let events = emitter.0.lock().unwrap();
        assert!(!events.iter().any(|e| e["kind"] == "error"), "{events:?}");
        assert!(events.iter().any(|e| e["kind"] == "done"));
        let text: String = events.iter().filter(|e| e["kind"] == "delta").filter_map(|e| e["data"].as_str()).collect();
        let cwd = text.split("|CWD=").nth(1).unwrap().split('|').next().unwrap();
        assert_eq!(Path::new(cwd), ws);
        assert_eq!(db.agy_session_workspaces().unwrap().get("sid-warm-1"), Some(&ws.to_string_lossy().to_string()));
        let actual_pid = text.split("PID=").nth(1).unwrap().split('|').next().unwrap().to_string();
        if turn < workspaces.len() {
            assert!(!first_pids.contains(&actual_pid), "different workspaces must use different workers");
            first_pids.push(actual_pid);
        } else if index == workspaces.len() - 1 {
            assert_eq!(actual_pid, first_pids[index], "newest worker must survive pool overflow");
        } else {
            assert_ne!(actual_pid, first_pids[0], "oldest idle worker must be evicted");
        }
    }
    assert_eq!(fixture.spawn_pids().len(), super::MAX_IDLE_WORKERS + 2);
    service.kill_spawned();
}

#[tokio::test]
async fn broker_reuses_single_warm_daemon_across_workers_refreshes_tokens_and_suppresses_replay() {
    let Some(fixture) = FakeAcpFixture::new() else {
        return;
    };
    let desktop_state = Arc::new(AgyAcpState::with_root(fixture.root.clone()));
    desktop_state.start_desktop_broker().await.unwrap();

    // Separate worker state pointing at the same profile root simulates per-turn `--task-worker`.
    let worker_state_1 = Arc::new(AgyAcpState::with_root(fixture.root.clone()));
    let worker_state_2 = Arc::new(AgyAcpState::with_root(fixture.root.clone()));

    let engine = AgyEngine::new();
    let bin = fixture.bin_path.to_string_lossy().to_string();
    let ws = fixture.root.join("ws");

    // Turn 1 (`session/new`)
    let tok1 = uuid::Uuid::new_v4().to_string();
    let srv1 = json!({
        "command": "fake-host-mcp",
        "args": ["--host-chat-mcp"],
        "env": { "CCGUI_HOST_CHAT_URL": "http://127.0.0.1:43210/host-chat", "CCGUI_HOST_CHAT_TOKEN": tok1 }
    });
    let mut req1 = base_req(&ws, Some("auto"));
    req1.model = Some("gemini-4-carbon-low".into());
    req1.host_instructions = Some("POLICY_TURN_ONE".into());
    let mut built1 = engine
        .build_command_with_host_chat(&req1, &bin, Some(&srv1))
        .unwrap();
    append_host_instructions(&mut built1, "POLICY_TURN_ONE").unwrap();

    let (core1, _reg1, emit1, killed1) = make_turn_core("run-1", 4_000_000_001);
    run_acp_turn(
        core1,
        req1,
        bin.clone(),
        built1,
        worker_state_1,
        killed1,
        4_000_000_001,
    )
    .await;

    let ev1 = emit1.0.lock().unwrap().clone();
    let delta1: String = ev1
        .iter()
        .filter(|e| e["kind"] == "delta")
        .filter_map(|e| e["data"].as_str())
        .collect();
    assert!(delta1.contains("MODEL=gemini-4-carbon-low"), "{delta1}");
    assert!(delta1.contains("MODE=accept-edits"), "{delta1}");
    assert!(delta1.contains(&format!("TOK={tok1}")), "{delta1}");
    assert!(delta1.contains("RULES=POLICY_TURN_ONE"), "{delta1}");
    assert!(ev1.iter().any(|e| e["kind"] == "thinking"));
    assert!(ev1.iter().any(|e| e["kind"] == "retry"));
    assert!(ev1.iter().any(|e| e["kind"] == "throughput"));
    assert!(ev1.iter().any(|e| e["kind"] == "done"));
    assert!(!desktop_state.has_active_turns());

    // Verify host-chat.json was scrubbed immediately when Turn 1 ended!
    let slots_dir = fixture.root.join("agy-acp-slots");
    for entry in std::fs::read_dir(&slots_dir).unwrap().flatten() {
        assert!(!entry.path().join("host-chat.json").exists());
    }

    // Turn 2 (`session/load` on the SAME warm daemon via a second worker!)
    let tok2 = uuid::Uuid::new_v4().to_string();
    let srv2 = json!({
        "command": "fake-host-mcp",
        "args": ["--host-chat-mcp"],
        "env": { "CCGUI_HOST_CHAT_URL": "http://127.0.0.1:43210/host-chat", "CCGUI_HOST_CHAT_TOKEN": tok2 }
    });
    let mut req2 = base_req(&ws, Some("plan"));
    req2.session_id = Some("sid-warm-1".into());
    req2.model = Some("gemini-3.8-flash-high".into());
    req2.host_instructions = Some("POLICY_TURN_TWO".into());
    let mut built2 = engine
        .build_command_with_host_chat(&req2, &bin, Some(&srv2))
        .unwrap();
    append_host_instructions(&mut built2, "POLICY_TURN_TWO").unwrap();

    let (core2, _reg2, emit2, killed2) = make_turn_core("run-2", 4_000_000_002);
    run_acp_turn(
        core2,
        req2,
        bin,
        built2,
        worker_state_2,
        killed2,
        4_000_000_002,
    )
    .await;

    let ev2 = emit2.0.lock().unwrap().clone();
    let delta2: String = ev2
        .iter()
        .filter(|e| e["kind"] == "delta")
        .filter_map(|e| e["data"].as_str())
        .collect();
    assert!(!delta2.contains("STALE_HISTORY_REPLAY"), "{delta2}");
    assert!(delta2.contains("MODEL=gemini-3.8-flash-high"), "{delta2}");
    assert!(delta2.contains("MODE=plan"), "{delta2}");
    assert!(delta2.contains(&format!("TOK={tok2}")), "{delta2}");
    assert!(delta2.contains("RULES=POLICY_TURN_TWO"), "{delta2}");

    // Spawn count MUST be 1 across both worker turns!
    let pids = fixture.spawn_pids();
    assert_eq!(pids.len(), 1, "expected 1 warm daemon spawn, got {pids:?}");

    desktop_state.kill_spawned();
}

#[tokio::test]
async fn broker_auth_change_restarts_daemon_and_loads_original_session() {
    let fixture = FakeAcpFixture::new().expect("node is required for the native ACP fixture");
    let auth = Arc::new(StdMutex::new(Some("account-a".to_string())));
    let mut desktop = AgyAcpState::with_root(fixture.root.clone());
    let auth_reader = Arc::clone(&auth);
    desktop.auth_fingerprint_reader = Arc::new(move |_| auth_reader.lock().unwrap().clone());
    let desktop = Arc::new(desktop);
    desktop.start_desktop_broker().await.unwrap();
    let bin = fixture.bin_path.to_string_lossy().to_string();
    let engine = AgyEngine::new();

    for (index, credential) in [Some("account-a"), Some("account-a"), Some("account-b"), Some("account-b")].into_iter().enumerate() {
        *auth.lock().unwrap() = credential.map(str::to_owned);
        let mut req = base_req(&fixture.root.join("ws"), Some("auto"));
        req.session_id = Some("original-account-a-session".into());
        let built = engine.build_command(&req, &bin).unwrap();
        let pid = 4_000_001_000 + index as u32;
        let (core, _, emitter, killed) = make_turn_core(&format!("auth-turn-{index}"), pid);
        // Every request has a separate client; only the desktop can verify the
        // current login, and it must not trust a fingerprint supplied by clients.
        let worker = Arc::new(AgyAcpState::with_root(fixture.root.clone()));
        run_acp_turn(core, req, bin.clone(), built, worker, killed, pid).await;
        let events = emitter.0.lock().unwrap();
        assert!(!events.iter().any(|e| e["kind"] == "error"), "{events:?}");
        assert!(events.iter().any(|e| e["kind"] == "done"));
        let text: String = events.iter().filter(|e| e["kind"] == "delta").filter_map(|e| e["data"].as_str()).collect();
        assert!(text.contains("|SID=original-account-a-session|"), "{text}");
        assert!(!text.contains("STALE_HISTORY_REPLAY"), "{text}");
        let expected_spawns = if index < 2 { 1 } else { 2 };
        assert_eq!(fixture.spawn_pids().len(), expected_spawns, "auth changed before turn {index}");
    }
    desktop.kill_spawned();
}

fn auth_fixture_profile(fixture: &FakeAcpFixture) -> super::WorkerProfileKey {
    let req = base_req(&fixture.root.join("ws"), Some("auto"));
    let bin = fixture.bin_path.to_string_lossy().to_string();
    let built = AgyEngine::new().build_command(&req, &bin).unwrap();
    super::driver::extract_launch("auth-fixture", &req, &bin, built).unwrap().profile
}

#[tokio::test]
async fn auth_unavailable_never_reuses_a_daemon_including_after_logout() {
    let fixture = FakeAcpFixture::new().expect("node is required for the native ACP fixture");
    let profile = auth_fixture_profile(&fixture);
    let auth = Arc::new(StdMutex::new(Some("account-a".to_string())));
    let mut service = AgyAcpState::with_root(fixture.root.clone());
    let auth_reader = Arc::clone(&auth);
    service.auth_fingerprint_reader = Arc::new(move |_| auth_reader.lock().unwrap().clone());
    let mut first_slot = None;
    for (index, credential) in [Some("account-a"), None, None, Some("account-b"), Some("account-b")].into_iter().enumerate() {
        *auth.lock().unwrap() = credential.map(str::to_owned);
        let (worker, _guard, _, _, _) = service.checkout_local(&profile, "", None).await.unwrap();
        let slot = worker.slot_dir.clone();
        if index == 0 { first_slot = Some(slot.clone()); }
        service.release_local(worker, true).await;
        if credential.is_none() { assert!(!slot.exists(), "unverified login must not enter the idle pool"); }
        if index > 0 { assert!(!first_slot.as_ref().unwrap().exists(), "logged-out process must be retired"); }
        assert_eq!(fixture.spawn_pids().len(), (index + 1).min(4));
    }
    service.kill_spawned();
}

#[tokio::test]
async fn auth_change_during_active_turn_retires_only_the_old_lease_on_return() {
    let fixture = FakeAcpFixture::new().expect("node is required for the native ACP fixture");
    let profile = auth_fixture_profile(&fixture);
    let auth = Arc::new(StdMutex::new(Some("account-a".to_string())));
    let mut service = AgyAcpState::with_root(fixture.root.clone());
    let auth_reader = Arc::clone(&auth);
    service.auth_fingerprint_reader = Arc::new(move |_| auth_reader.lock().unwrap().clone());
    let (mut old, old_guard, _, _, _) = service.checkout_local(&profile, "", None).await.unwrap();
    let old_slot = old.slot_dir.clone();
    *auth.lock().unwrap() = Some("account-b".into());
    let (new, new_guard, _, _, _) = service.checkout_local(&profile, "", None).await.unwrap();
    assert!(old.child.try_wait().unwrap().is_none(), "account changes must not interrupt an active request");
    service.release_local(new, true).await;
    service.release_local(old, true).await;
    drop((old_guard, new_guard));
    assert!(!old_slot.exists(), "old account process must not be pooled after a late return");
    let (current, _guard, _, _, _) = service.checkout_local(&profile, "", None).await.unwrap();
    assert_eq!(fixture.spawn_pids().len(), 2, "new account's warm process should survive");
    service.release_local(current, true).await;
    service.kill_spawned();
}

#[tokio::test]
async fn auth_change_during_startup_restarts_before_leasing_the_process() {
    let fixture = FakeAcpFixture::new().expect("node is required for the native ACP fixture");
    let profile = auth_fixture_profile(&fixture);
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut service = AgyAcpState::with_root(fixture.root.clone());
    service.auth_fingerprint_reader = Arc::new(move |_| {
        Some(if reads.fetch_add(1, Ordering::SeqCst) == 0 { "account-a" } else { "account-b" }.into())
    });
    let (worker, _guard, _, _, _) = service.checkout_local(&profile, "", None).await.unwrap();
    assert_eq!(fixture.spawn_pids().len(), 2, "startup auth changes must be settled before session/prompt");
    service.release_local(worker, true).await;
    service.kill_spawned();
}

#[tokio::test]
async fn auth_changes_during_both_startups_fail_without_an_unbounded_retry() {
    let fixture = FakeAcpFixture::new().expect("node is required for the native ACP fixture");
    let profile = auth_fixture_profile(&fixture);
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut service = AgyAcpState::with_root(fixture.root.clone());
    service.auth_fingerprint_reader = Arc::new(move |_| Some(format!("auth-{}", reads.fetch_add(1, Ordering::SeqCst))));
    let result = service.checkout_local(&profile, "", None).await;
    match result {
        Ok((worker, _, _, _, _)) => {
            service.release_local(worker, false).await;
            panic!("continuously changing authentication must fail before leasing");
        }
        Err(error) => assert!(error.contains("authentication changed"), "{error}"),
    }
    assert_eq!(fixture.spawn_pids().len(), 2);
    assert_eq!(std::fs::read_dir(service.slots_parent()).unwrap().count(), 0);
}

#[tokio::test]
async fn auth_login_and_logout_during_startup_both_replace_the_process() {
    for (initial, final_auth) in [(None, Some("account-b")), (Some("account-a"), None)] {
        let fixture = FakeAcpFixture::new().expect("node is required for the native ACP fixture");
        let profile = auth_fixture_profile(&fixture);
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut service = AgyAcpState::with_root(fixture.root.clone());
        service.auth_fingerprint_reader = Arc::new(move |_| {
            if reads.fetch_add(1, Ordering::SeqCst) == 0 { initial } else { final_auth }.map(str::to_owned)
        });
        let (worker, _guard, _, _, _) = service.checkout_local(&profile, "", None).await.unwrap();
        assert_eq!(fixture.spawn_pids().len(), 2);
        service.release_local(worker, true).await;
        service.kill_spawned();
    }
}

#[tokio::test]
async fn broker_auth_rejection_does_not_fall_back_and_send_the_prompt_locally() {
    let fixture = FakeAcpFixture::new().expect("node is required for the native ACP fixture");
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut desktop = AgyAcpState::with_root(fixture.root.clone());
    desktop.auth_fingerprint_reader = Arc::new(move |_| Some(format!("auth-{}", reads.fetch_add(1, Ordering::SeqCst))));
    let desktop = Arc::new(desktop);
    desktop.start_desktop_broker().await.unwrap();
    let client = Arc::new(AgyAcpState::with_root(fixture.root.clone()));
    let req = base_req(&fixture.root.join("ws"), Some("auto"));
    let bin = fixture.bin_path.to_string_lossy().to_string();
    let built = AgyEngine::new().build_command(&req, &bin).unwrap();
    let (core, _, emitter, killed) = make_turn_core("auth-rejected", 4_000_002_000);
    run_acp_turn(core, req, bin, built, client, killed, 4_000_002_000).await;
    let events = emitter.0.lock().unwrap();
    assert!(events.iter().any(|e| e["kind"] == "error" && e["data"].as_str().is_some_and(|s| s.contains("authentication changed"))), "{events:?}");
    assert!(!events.iter().any(|e| matches!(e["kind"].as_str(), Some("delta" | "done"))), "{events:?}");
    assert_eq!(fixture.spawn_pids().len(), 2, "broker rejection must not spawn a third local process");
    assert!(!desktop.has_active_turns());
    desktop.kill_spawned();
}

#[test]
fn auth_overrides_cannot_be_identified_by_the_shared_native_keyring() {
    let fixture = FakeAcpFixture::new().expect("node is required for the native ACP fixture");
    let mut profile = auth_fixture_profile(&fixture);
    for name in ["ANTIGRAVITY_HOME", "ANTIGRAVITY_GEMINI_DIR", "ANTIGRAVITY_CONFIG_REL_DIR", "ANTIGRAVITY_APP_DATA_DIR", "SSH_TTY", "SSH_CONNECTION", "GEMINI_API_KEY", "GOOGLE_API_KEY", "AGY_ADC_AUTH", "GOOGLE_APPLICATION_CREDENTIALS", "GOOGLE_GENAI_USE_VERTEXAI", "HOME", "USERPROFILE", "HOMEDRIVE", "HOMEPATH"] {
        profile.env_pairs = vec![(name.to_ascii_lowercase(), "fixture-override".into())];
        assert!(super::native_worker_auth_fingerprint(&profile).is_none(), "{name}");
    }
}

#[tokio::test]
async fn permission_modes_cancel_keep_daemon_warm_and_crash_respawns() {
    let Some(fixture) = FakeAcpFixture::new() else {
        return;
    };
    let service = Arc::new(AgyAcpState::with_root(fixture.root.clone()));
    let engine = AgyEngine::new();
    let bin = fixture.bin_path.to_string_lossy().to_string();
    let ws = fixture.root.join("ws");

    // 1. `auto` mode denies `session/request_permission` (no silent escalation to bypass!)
    let mut req_auto = base_req(&ws, Some("auto"));
    req_auto.prompt = "ASK_PERM".into();
    let built_auto = engine.build_command(&req_auto, &bin).unwrap();
    let (core_a, _reg_a, emit_a, killed_a) = make_turn_core("run-auto", 4_000_000_010);
    run_acp_turn(
        core_a,
        req_auto,
        bin.clone(),
        built_auto,
        Arc::clone(&service),
        killed_a,
        4_000_000_010,
    )
    .await;
    let ev_a = emit_a.0.lock().unwrap().clone();
    let text_a: String = ev_a
        .iter()
        .filter(|e| e["kind"] == "delta")
        .filter_map(|e| e["data"].as_str())
        .collect();
    assert!(text_a.contains("PERM_CHOICE=reject_once"), "{text_a}");
    assert!(ev_a.iter().any(|e| e["kind"] == "permission_denied"));

    // 2. `bypass` mode selects `allow_once` (never mutating persistent `allow_always`!)
    let mut req_bypass = base_req(&ws, Some("bypass"));
    req_bypass.prompt = "ASK_PERM".into();
    let built_bypass = engine.build_command(&req_bypass, &bin).unwrap();
    let (core_b, _reg_b, emit_b, killed_b) = make_turn_core("run-bypass", 4_000_000_011);
    run_acp_turn(
        core_b,
        req_bypass,
        bin.clone(),
        built_bypass,
        Arc::clone(&service),
        killed_b,
        4_000_000_011,
    )
    .await;
    let ev_b = emit_b.0.lock().unwrap().clone();
    let text_b: String = ev_b
        .iter()
        .filter(|e| e["kind"] == "delta")
        .filter_map(|e| e["data"].as_str())
        .collect();
    assert!(text_b.contains("PERM_CHOICE=allow_once"), "{text_b}");
    assert!(!ev_b.iter().any(|e| e["kind"] == "permission_denied"));

    // 3. Cancel mid-stream keeps the same warm daemon alive!
    let mut req_cancel = base_req(&ws, Some("auto"));
    req_cancel.prompt = "HANG_FOR_CANCEL".into();
    let built_cancel = engine.build_command(&req_cancel, &bin).unwrap();
    let (core_c, _reg_c, emit_c, killed_c) = make_turn_core("run-cancel", 4_000_000_012);
    let cancel_trigger = Arc::clone(&killed_c);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        cancel_trigger.store(true, Ordering::SeqCst);
    });
    run_acp_turn(
        core_c,
        req_cancel,
        bin.clone(),
        built_cancel,
        Arc::clone(&service),
        killed_c,
        4_000_000_012,
    )
    .await;
    let ev_c = emit_c.0.lock().unwrap().clone();
    assert!(!ev_c.iter().any(|e| e["kind"] == "error"), "{ev_c:?}");
    assert!(ev_c.iter().any(|e| e["kind"] == "done"));
    assert_eq!(
        fixture.spawn_pids().len(),
        1,
        "cancel should preserve warm daemon"
    );

    // 4. Simulated crash triggers clean error and auto-respawns on next turn!
    let mut req_crash = base_req(&ws, Some("auto"));
    req_crash.prompt = "CRASH_NOW".into();
    let built_crash = engine.build_command(&req_crash, &bin).unwrap();
    let (core_d, _reg_d, emit_d, killed_d) = make_turn_core("run-crash", 4_000_000_013);
    run_acp_turn(
        core_d,
        req_crash,
        bin.clone(),
        built_crash,
        Arc::clone(&service),
        killed_d,
        4_000_000_013,
    )
    .await;
    assert!(emit_d
        .0
        .lock()
        .unwrap()
        .iter()
        .any(|e| e["kind"] == "error"));

    let req_recover = base_req(&ws, Some("auto"));
    let built_recover = engine.build_command(&req_recover, &bin).unwrap();
    let (core_e, _reg_e, emit_e, killed_e) = make_turn_core("run-recover", 4_000_000_014);
    run_acp_turn(
        core_e,
        req_recover,
        bin,
        built_recover,
        Arc::clone(&service),
        killed_e,
        4_000_000_014,
    )
    .await;
    assert!(emit_e
        .0
        .lock()
        .unwrap()
        .iter()
        .any(|e| e["kind"] == "done"));
    assert_eq!(
        fixture.spawn_pids().len(),
        2,
        "expected fresh daemon spawn after crash"
    );

    service.kill_spawned();
}
