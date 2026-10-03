//! Native-process regression: real stdin, asynchronous background child,
//! notification continuation, a control reply, and the Windows Job guard.
use super::{
    claude::ClaudeEngine,
    reader::*,
    registry::{ChildEntry, ProcessRegistry},
    Engine, SendRequest,
};
use crate::event_sink::{Emit, EventSink};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{BufRead, Write},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::Mutex as TokioMutex;

/// The pre-fix adapter's result boundary, retained only to demonstrate that
/// the process fixture detects the original loss rather than mirroring a fix.
struct ResultOnlyEngine(ClaudeEngine);
impl Engine for ResultOnlyEngine {
    fn id(&self) -> &'static str {
        "claude"
    }
    fn supports_images(&self) -> bool {
        true
    }
    fn build_command(&self, req: &SendRequest, bin: &str) -> Result<super::BuiltCommand, String> {
        self.0.build_command(req, bin)
    }
    fn parse_line(&self, line: &str, out: &mut Vec<super::EngineEvent>) {
        if serde_json::from_str::<Value>(line)
            .ok()
            .is_some_and(|v| v["type"] == "result")
        {
            out.push(super::EngineEvent::Done {
                session_id: None,
                usage: None,
            });
        } else {
            self.0.parse_line(line, out);
        }
    }
}

#[derive(Default)]
struct Capture(Mutex<Vec<Value>>);
impl Emit for Capture {
    fn emit_json(&self, _: &str, raw: &str) {
        if let Ok(events) = serde_json::from_str::<Vec<Value>>(raw) {
            self.0.lock().unwrap().extend(events);
        }
    }
}
fn emit(value: Value) {
    println!("{value}");
    std::io::stdout().flush().unwrap();
}
fn system(subtype: &str, extra: Value) {
    let mut value = json!({"type":"system","subtype":subtype,"session_id":"native-fixture"});
    value
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    emit(value);
}
fn result(text: &str) {
    emit(
        json!({"type":"result","subtype":"success","session_id":"native-fixture","result":text,"usage":{"output_tokens":1}}),
    );
}

#[test]
#[ignore = "subprocess fixture, invoked by lifecycle regressions"]
fn background_child_fixture() {
    let Some(dir) = std::env::var_os("CCGUI_NATIVE_LIFECYCLE_FIXTURE") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let ms = if matches!(
        std::env::var("CCGUI_NATIVE_LIFECYCLE_MODE")
            .unwrap()
            .as_str(),
        "continue" | "clean"
    ) {
        500
    } else {
        30_000
    };
    std::thread::sleep(Duration::from_millis(ms));
    std::fs::write(dir.join("background-completed"), b"completed").unwrap();
}

#[test]
#[ignore = "subprocess fixture, invoked by lifecycle regressions"]
fn native_cli_fixture() {
    let Some(dir) = std::env::var_os("CCGUI_NATIVE_LIFECYCLE_FIXTURE") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let mode = std::env::var("CCGUI_NATIVE_LIFECYCLE_MODE").unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else {
                break;
            };
            let _ = tx.send(Some(line));
        }
        let _ = tx.send(None);
    });
    // The parent assigns its Job before writing the initial user message.
    assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap().is_some());
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "engine::claude_lifecycle_tests::background_child_fixture",
            "--ignored",
            "--nocapture",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut background = command.spawn().unwrap();
    std::fs::write(dir.join("background-pid"), background.id().to_string()).unwrap();
    system("session_state_changed", json!({"state":"running"}));
    if mode == "crash-run" {
        // A native run is open but no task is tracked: only the run-level
        // banner can describe this failure.
        std::process::exit(43);
    }
    system(
        "background_tasks_changed",
        json!({"tasks":[{"task_id":"bg","task_type":"local_bash","description":"Native background test"}]}),
    );
    result("PENDING");
    system("session_state_changed", json!({"state":"idle"}));
    // Old reader closes stdin here: fail immediately, before background work
    // can finish. Its Windows Job then kills that child too.
    if let Ok(None) = rx.recv_timeout(Duration::from_millis(150)) {
        std::process::exit(41);
    }
    if mode == "crash" {
        std::process::exit(42);
    }
    if mode == "stop" {
        std::thread::sleep(Duration::from_secs(30));
        return;
    }
    assert!(background.wait().unwrap().success());
    system("background_tasks_changed", json!({"tasks":[]}));
    system(
        "task_notification",
        json!({"task_id":"bg","status":"completed","summary":"timer completed"}),
    );
    system("session_state_changed", json!({"state":"running"}));
    if mode == "clean" {
        emit(
            json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"partial notification reply"}}}),
        );
        std::process::exit(0);
    }
    emit(
        json!({"type":"control_request","request_id":"late-question","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","tool_use_id":"question-tool","input":{"questions":[{"question":"Continue?","header":"Next","options":[{"label":"Yes","description":"Continue"}]}]}}}),
    );
    system("session_state_changed", json!({"state":"requires_action"}));
    let reply = rx
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .expect("stdin must survive for the late control reply");
    let reply: Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(reply["type"], "control_response");
    assert_eq!(reply["response"]["request_id"], "late-question");
    system("session_state_changed", json!({"state":"running"}));
    emit(
        json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"COMPLETE 中文 🧪"}}}),
    );
    result("COMPLETE");
    system("session_state_changed", json!({"state":"idle"}));
    assert!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap().is_none(),
        "the fully drained native run must receive EOF"
    );
}

async fn exercise(mode: &str) -> Vec<Value> {
    let real_native = matches!(mode, "native" | "native-agent");
    let dir = std::env::temp_dir().join(format!("ccgui-native-lifecycle-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let engine = ClaudeEngine::new();
    let (mut command, payload) = if real_native {
        let bin = std::env::var("CCGUI_NATIVE_CLAUDE_SMOKE_BIN").expect(
            "set an explicitly authorized authenticated Claude binary for this opt-in test",
        );
        let mut req = SendRequest {
            host_instructions: None, session_id: None, workspace: dir.clone(), images: vec![],
            model: None, effort: None, service_tier: None, permission: Some("auto".into()),
            additional_dirs: vec![], provider_id: None, computer_use: None, allowed_tools: None,
            prompt: "This is an isolated native CLI lifecycle regression. Launch exactly two Bash commands with run_in_background=true: (1) node -e \"setTimeout(()=>{console.log('NATIVE_FAILURE');process.exit(7)},8000)\" and (2) node -e \"setTimeout(()=>console.log('NATIVE_SUCCESS'),12000)\". Immediately finish your first reply with PENDING. Do not poll, read output, wait, edit files or call other tools. When native completion notifications arrive, acknowledge their actual outcomes. Finish with COMPLETE after both are done.".into(),
        };
        if mode == "native-agent" {
            req.prompt = "This is an isolated native CLI lifecycle regression. Launch exactly one Agent (general-purpose) with run_in_background=true. Its prompt: Run exactly one Bash command: node -e \"setTimeout(()=>console.log('AGENT_COMPLETE'),12000)\". Then reply AGENT_COMPLETE. Do not edit files, read other files, contact services, or delegate. As the parent, immediately finish your first reply with PENDING after launching the Agent. Do not poll, wait, or call other tools. When the native Agent completion notification arrives, reply COMPLETE.".into();
        }
        let mut built = engine.build_command(&req, &bin).unwrap();
        built.command.args([
            "--safe-mode",
            "--no-session-persistence",
            "--strict-mcp-config",
            "--mcp-config",
            "{\"mcpServers\":{}}",
            "--tools",
            "Bash,Agent,Read",
            "--allowedTools",
            "Bash(node *)",
            "Read",
            "Agent",
        ]);
        (built.command, built.stdin_payload)
    } else {
        let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
        command.args([
            "--exact",
            "engine::claude_lifecycle_tests::native_cli_fixture",
            "--ignored",
            "--nocapture",
        ]);
        (command, Some(json!({"type":"user"}).to_string()))
    };
    command
        .current_dir(&dir)
        .env("CCGUI_NATIVE_LIFECYCLE_FIXTURE", &dir)
        .env(
            "CCGUI_NATIVE_LIFECYCLE_MODE",
            if mode == "old" { "continue" } else { mode },
        )
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn().unwrap();
    #[cfg(windows)]
    let tree_guard = super::job::assign_kill_on_close(&child)
        .expect("regression requires the production Job guard");
    let pid = child.id().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = spawn_stderr_capture(child.stderr.take().unwrap());
    let stdin = spawn_stdin_writer(&mut child, payload, true);
    let child = Arc::new(TokioMutex::new(child));
    let registry = Arc::new(ProcessRegistry::default());
    let killed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    registry.insert(
        "native-run".into(),
        ChildEntry {
            child: Some(child.clone()),
            pid,
            run_id: "native-run".into(),
            killed: killed.clone(),
            reader_abort: Arc::new(std::sync::OnceLock::new()),
            stdin,
            questions: Arc::new(Mutex::new(HashMap::new())),
            plans: Arc::new(Mutex::new(HashMap::new())),
        },
    );
    let capture = Arc::new(Capture::default());
    let sink = EventSink::new(capture.clone());
    let ctx = RunContext {
        core: TurnCore {
            sink: sink.clone(),
            registry: registry.clone(),
            engine_id: "claude".into(),
            run_id: "native-run".into(),
            db: None,
        },
        engine_impl: if mode == "old" {
            Box::new(ResultOnlyEngine(engine))
        } else {
            Box::new(engine)
        },
        pid,
        preassigned_session_id: None,
        initial_model: None,
        initial_effort: None,
        child,
        killed,
        cleanup_files: vec![],
        mcp_restore: None,
        stderr_buf: stderr,
        stdout_plain_buf: Arc::new(Mutex::new(String::new())),
        #[cfg(windows)]
        _tree_guard: Some(tree_guard),
    };
    let mut reader = tokio::spawn(run_reader(stdout, ctx));
    if matches!(mode, "stop" | "continue") {
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                sink.flush();
                let events = capture.0.lock().unwrap().clone();
                assert!(
                    !events
                        .iter()
                        .any(|e| e["kind"] == "done" || e["kind"] == "error"),
                    "native background prematurely ended: {events:#?}"
                );
                let ready = if mode == "stop" {
                    events.iter().any(|e| e["kind"] == "turn_complete")
                } else {
                    events.iter().any(|e| e["kind"] == "question")
                };
                if ready {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("native background/continuation arrived");
        if mode == "stop" {
            registry.kill("native-run");
        } else {
            registry.write_line("native-run", json!({"type":"control_response","response":{"subtype":"success","request_id":"late-question","response":{"behavior":"allow","updatedInput":{"answers":{"Continue?":"Yes"}}}}}).to_string()).await.unwrap();
        }
    }
    match tokio::time::timeout(
        Duration::from_secs(if real_native { 120 } else { 12 }),
        &mut reader,
    )
    .await
    {
        Ok(result) => result.expect("native reader must not panic"),
        Err(_) => {
            registry.kill("native-run");
            let _ = tokio::time::timeout(Duration::from_secs(12), &mut reader).await;
            panic!(
                "native reader did not settle; events: {:?}",
                capture.0.lock().unwrap()
            );
        }
    }
    sink.flush();
    let events = capture.0.lock().unwrap().clone();
    assert_eq!(
        registry.active_run_count(),
        0,
        "no leaked process/concurrency slots"
    );
    if mode == "continue" {
        assert!(
            dir.join("background-completed").exists(),
            "background child actually completed"
        );
    }
    if mode == "old" {
        assert!(
            !dir.join("background-completed").exists(),
            "old result boundary must reproduce the premature termination"
        );
    }
    #[cfg(windows)]
    if !real_native {
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
        let pid: u32 = std::fs::read_to_string(dir.join("background-pid"))
            .unwrap()
            .parse()
            .unwrap();
        let mut system = System::new();
        for _ in 0..50 {
            system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[Pid::from_u32(pid)]),
                true,
                ProcessRefreshKind::nothing(),
            );
            if system.process(Pid::from_u32(pid)).is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            system.process(Pid::from_u32(pid)).is_none(),
            "Job cleanup left a background child alive"
        );
    }
    // This exact UUID directory was created above, never a computed parent.
    std::fs::remove_dir_all(&dir).unwrap();
    events
}

#[tokio::test]
#[ignore = "opt-in authenticated native Claude CLI smoke test; makes model requests"]
async fn real_native_claude_background_smoke() {
    let events = exercise("native").await;
    for event in &events {
        if matches!(
            event["kind"].as_str(),
            Some("tasks" | "activity" | "turn_complete" | "done" | "error")
        ) {
            eprintln!("native lifecycle {}: {}", event["kind"], event["data"]);
        }
    }
    assert!(
        !events.iter().any(|e| e["kind"] == "error"),
        "native CLI reported an error"
    );
    // The model decides whether to launch background work; say what it did so
    // a run that never backgrounded anything is not mistaken for a lifecycle bug.
    let reply = events
        .iter()
        .filter(|e| e["kind"] == "delta")
        .filter_map(|e| e["data"].as_str())
        .collect::<String>();
    assert!(
        events
            .iter()
            .any(|e| e["kind"] == "activity" && e["data"]["state"] == "waiting"),
        "native CLI never entered the background wait; model reply: {reply}"
    );
    let tasks = events.iter().rev().find(|e| e["kind"] == "tasks").unwrap()["data"]["tasks"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        tasks.iter().any(|t| t["status"] == "failed"),
        "native failing background command outcome survives: {tasks:?}"
    );
    assert!(
        tasks.iter().any(|t| t["status"] == "completed"),
        "native successful background command finishes: {tasks:?}"
    );
    assert!(
        events
            .iter()
            .filter(|e| e["kind"] == "turn_complete")
            .count()
            >= 2,
        "notification continuation is delivered"
    );
    assert_eq!(events.iter().filter(|e| e["kind"] == "done").count(), 1);
    let text = events
        .iter()
        .filter(|e| e["kind"] == "delta")
        .filter_map(|e| e["data"].as_str())
        .collect::<String>();
    assert!(
        text.contains("PENDING") && text.contains("COMPLETE"),
        "both original reply and native followup survive: {text}"
    );
}

#[tokio::test]
#[ignore = "opt-in authenticated native Claude CLI smoke test; makes model requests"]
async fn real_native_claude_background_agent_smoke() {
    let events = exercise("native-agent").await;
    for event in &events {
        if matches!(
            event["kind"].as_str(),
            Some("tasks" | "activity" | "turn_complete" | "done" | "error")
        ) {
            eprintln!("native agent lifecycle {}: {}", event["kind"], event["data"]);
        }
    }
    assert!(
        !events.iter().any(|e| e["kind"] == "error"),
        "native CLI reported an error"
    );
    // The model decides whether to launch background work; say what it did so
    // a run that never backgrounded anything is not mistaken for a lifecycle bug.
    let reply = events
        .iter()
        .filter(|e| e["kind"] == "delta")
        .filter_map(|e| e["data"].as_str())
        .collect::<String>();
    assert!(
        events
            .iter()
            .any(|e| e["kind"] == "activity" && e["data"]["state"] == "waiting"),
        "native CLI never entered the background wait; model reply: {reply}"
    );
    let tasks = events.iter().rev().find(|e| e["kind"] == "tasks").unwrap()["data"]["tasks"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        tasks
            .iter()
            .any(|t| t["kind"] == "local_agent" && t["status"] == "completed"),
        "native background Agent reaches a real terminal outcome: {tasks:?}"
    );
    assert!(
        events
            .iter()
            .filter(|e| e["kind"] == "turn_complete")
            .count()
            >= 2,
        "Agent completion notification triggers a native continuation"
    );
    assert_eq!(events.iter().filter(|e| e["kind"] == "done").count(), 1);
    let text = events
        .iter()
        .filter(|e| e["kind"] == "delta")
        .filter_map(|e| e["data"].as_str())
        .collect::<String>();
    assert!(
        text.contains("PENDING") && text.contains("COMPLETE"),
        "both original reply and native followup survive: {text}"
    );
}

#[tokio::test]
async fn native_background_and_late_question_survive_response_completion() {
    let events = exercise("continue").await;
    assert_eq!(
        events
            .iter()
            .filter(|e| e["kind"] == "turn_complete")
            .count(),
        2
    );
    assert_eq!(events.iter().filter(|e| e["kind"] == "done").count(), 1);
    assert!(events
        .iter()
        .any(|e| e["kind"] == "delta" && e["data"] == "COMPLETE 中文 🧪"));
    assert!(events.iter().all(|e| e["runId"] == "native-run"));
    assert!(!events.iter().any(|e| e["kind"] == "error"));
}

#[tokio::test]
async fn original_result_only_boundary_loses_background_completion() {
    let events = exercise("old").await;
    assert_eq!(events.iter().filter(|e| e["kind"] == "done").count(), 1);
    assert!(!events
        .iter()
        .any(|e| e["kind"] == "question"
            || (e["kind"] == "delta" && e["data"] == "COMPLETE 中文 🧪")));
}

#[tokio::test]
async fn stop_cleans_native_background_and_reports_stopped() {
    let events = exercise("stop").await;
    assert!(events
        .iter()
        .any(|e| e["kind"] == "tasks" && e["data"]["tasks"][0]["status"] == "stopped"));
    assert_eq!(events.iter().filter(|e| e["kind"] == "done").count(), 1);
    assert!(!events.iter().any(|e| e["kind"] == "error"));
}

#[tokio::test]
async fn unexpected_exit_does_not_claim_native_background_success() {
    let events = exercise("crash").await;
    assert!(events
        .iter()
        .any(|e| e["kind"] == "tasks" && e["data"]["tasks"][0]["status"] == "unknown"));
    assert_eq!(events.iter().filter(|e| e["kind"] == "error").count(), 1);
    assert!(!events.iter().any(|e| e["kind"] == "done"));
}

#[tokio::test]
async fn clean_exit_during_notification_response_does_not_claim_complete_success() {
    let events = exercise("clean").await;
    assert!(events
        .iter()
        .any(|e| e["kind"] == "tasks" && e["data"]["tasks"][0]["status"] == "completed"));
    assert!(events.iter().any(|e| e["kind"] == "error"
        && e["data"]
            .as_str()
            .unwrap_or("")
            .contains("native run settled")));
    assert!(!events.iter().any(|e| e["kind"] == "done"));
    // A zero exit has no status to report: the wording stays as it was.
    let message = events.iter().find(|e| e["kind"] == "error").unwrap()["data"]
        .as_str()
        .unwrap();
    assert!(
        message.starts_with("claude exited before its native run settled"),
        "{message}"
    );
}

#[tokio::test]
async fn failed_exit_keeps_its_status_in_the_native_settle_banners() {
    for (mode, code, settled) in [
        ("crash", "42", "native tasks settled"),
        ("crash-run", "43", "native run settled"),
    ] {
        let events = exercise(mode).await;
        let errors: Vec<_> = events.iter().filter(|e| e["kind"] == "error").collect();
        assert_eq!(errors.len(), 1, "{mode}: {events:#?}");
        let message = errors[0]["data"].as_str().unwrap();
        assert!(
            message.starts_with("claude exited with status ")
                && message.contains(code)
                && message.contains(settled),
            "{mode}: {message}"
        );
        assert!(!events.iter().any(|e| e["kind"] == "done"), "{mode}");
    }
}
