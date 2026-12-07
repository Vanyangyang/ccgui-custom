//! Versioned lifecycle contracts established by the isolated 1.5.10 probe.
use super::*;
use super::super::{AgyAcpVersion, CheckoutResponse};

#[test]
fn stable_agent_version_gates_close_semantics_conservatively() {
    for (raw, expected) in [("1.5.9", false), ("1.5.10", true), ("1.5.11", true),
        ("1.6.0", true), ("2.0.0", true), ("0.9.99", false)] {
        assert_eq!(AgyAcpVersion::parse(raw).unwrap().close_stops_background_tasks(), expected, "{raw}");
    }
    for raw in ["", "unknown", "1.5", "1.5.10.0", "v1.5.10", "1.5.10-beta", "1.05.10", "1.5.-10", "1.5.10 ", "18446744073709551616.0.0"] {
        assert_eq!(AgyAcpVersion::parse(raw), None, "{raw}");
    }
}

#[test]
fn older_broker_without_version_keeps_legacy_semantics() {
    let reply: CheckoutResponse = serde_json::from_value(json!({"ok":true,"slotPluginRoot":"slot"})).unwrap();
    assert_eq!(reply.agent_version, None);
    let reply: CheckoutResponse = serde_json::from_value(json!({"ok":true,"agentVersion":[1,5,10]})).unwrap();
    assert!(reply.agent_version.unwrap().close_stops_background_tasks());
}

async fn check_ambient_close(remote: bool) {
    for (version, close_error, expected) in [
        (None, false, "running"),
        (Some("unknown"), false, "running"),
        (Some("1.5.9"), false, "running"),
        (Some("1.5.10"), false, "stopped"),
        (Some("1.6.0"), false, "stopped"),
        (Some("1.5.10"), true, "unknown"),
    ] {
        let mut behavior = json!({"ambientTask":true,"closeError":close_error});
        if let Some(version) = version { behavior["agentVersion"] = json!(version); }
        let fixture = FakeAcpFixture::with_behavior(behavior).expect("node fixture required");
        let owner = Arc::new(AgyAcpState::with_root(fixture.root.clone()));
        let service = if remote {
            owner.start_broker().await.unwrap();
            Arc::new(AgyAcpState::with_root(fixture.root.clone()))
        } else { owner.clone() };
        let req = base_req(&fixture.root.join("ws"), Some("auto"));
        let events = run_optimization_fixture(&fixture, &service, req, Some(&fixture.root)).await;
        let last_tasks = events.iter().rposition(|e| e["kind"] == "tasks").expect("ambient task must be tracked");
        assert_eq!(events[last_tasks]["data"]["tasks"][0]["ambient"], true);
        assert_eq!(events[last_tasks]["data"]["tasks"][0]["status"], expected, "version={version:?}, close_error={close_error}, remote={remote}: {events:?}");
        let done = events.iter().position(|e| e["kind"] == "done").expect("terminal Done");
        assert!(last_tasks < done, "close settlement must arrive before Done");
        assert_eq!(events.iter().filter(|e| e["kind"] == "done").count(), 1);
        assert!(!events.iter().any(|e| e["kind"] == "error"), "{events:?}");
        let requests = fixture.requests();
        assert_eq!(requests.iter().filter(|r| r["method"] == "session/prompt").count(), 1);
        assert_eq!(requests.iter().filter(|r| r["method"] == "session/close").count(), 1);
        if close_error { assert!(owner.inner.lock().unwrap().idle.is_empty()); }
        service.kill_spawned();
        owner.kill_spawned();
    }
}

#[tokio::test]
async fn versioned_ambient_close_local() { check_ambient_close(false).await; }

#[tokio::test]
async fn versioned_ambient_close_broker() { check_ambient_close(true).await; }

async fn native_wakeup_fixture(mode: &str, remote: bool, cancel: bool) -> (Vec<Value>, Vec<Value>) {
    // Deliberately omit agentVersion: this must also work through old brokers.
    let fixture = FakeAcpFixture::with_behavior(json!({"nativeWakeup":mode})).expect("node fixture");
    let owner = Arc::new(AgyAcpState::with_root(fixture.root.clone()));
    let service = if remote {
        owner.start_broker().await.unwrap();
        Arc::new(AgyAcpState::with_root(fixture.root.clone()))
    } else { owner.clone() };
    let bin = fixture.bin_path.to_string_lossy().to_string();
    let req = base_req(&fixture.root.join("ws"), Some("auto"));
    let mut built = AgyEngine::new().build_command(&req, &bin).unwrap();
    built.command.env("ANTIGRAVITY_APP_DATA_DIR", &fixture.root);
    let (core, registry, emitter, killed) = make_turn_core("native-wakeup", 4_210_000_011);
    let sink = core.sink.clone();
    let responder = if mode == "question" {
        let app = question_test_app(registry, service.clone(), &emitter);
        let emitter = emitter.clone();
        Some(tokio::spawn(async move {
            for _ in 0..200 {
                let id = emitter.0.lock().unwrap().iter().find(|event| event["kind"] == "question")
                    .and_then(|event| event["data"]["requestId"].as_str().map(str::to_string));
                if let Some(id) = id {
                    tokio::time::sleep(Duration::from_millis(1100)).await;
                    assert!(!emitter.0.lock().unwrap().iter().any(|event| event["kind"] == "done"));
                    crate::engine::answer_question_inner(&app, "native-wakeup".into(), id, Some(json!({"Continue?":"yes"}))).await.unwrap();
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("native question did not arrive");
        }))
    } else { None };
    let cancellation = if cancel {
        let emitter = emitter.clone(); let killed = killed.clone();
        Some(tokio::spawn(async move {
            for _ in 0..200 {
                if emitter.0.lock().unwrap().iter().any(|event| event["kind"] == "thinking") {
                    killed.store(true, Ordering::SeqCst); return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("native continuation did not start");
        }))
    } else { None };
    tokio::time::timeout(Duration::from_secs(45), run_acp_turn(core, req, bin, built, service.clone(), killed, 4_210_000_011)).await.expect("native fixture must converge");
    sink.flush();
    if let Some(cancellation) = cancellation { cancellation.await.unwrap(); }
    if let Some(responder) = responder { responder.await.unwrap(); }
    let events = emitter.0.lock().unwrap().clone();
    assert!(!events.iter().any(|event| event["kind"] == "error"), "{events:?}");
    assert_eq!(events.iter().filter(|event| event["kind"] == "done").count(), 1);
    if cancel { assert!(owner.inner.lock().unwrap().idle.is_empty()); }
    let requests = fixture.requests();
    service.kill_spawned(); owner.kill_spawned();
    (events, requests)
}

#[tokio::test]
async fn native_wakeup_without_version_handles_permission_and_drains_tail() {
    for remote in [false, true] {
        let (events, requests) = native_wakeup_fixture("normal", remote, false).await;
        assert_eq!(requests.iter().filter(|r| r["method"] == "session/prompt").count(), 1);
        let text: String = events.iter().filter(|e| e["kind"] == "delta").filter_map(|e| e["data"].as_str()).collect();
        assert_eq!(text, "Started.Native answer.");
        let completions: Vec<_> = events.iter().filter(|e| e["kind"] == "turn_complete").collect();
        assert_eq!(completions.len(), 2);
        assert_eq!(completions[1]["data"]["usage"]["output_tokens"], 12);
        assert_eq!(completions[1]["data"]["usage"]["cache_read_input_tokens"], 7);
        let done_usage = &events.iter().find(|e| e["kind"] == "done").unwrap()["data"]["usage"];
        assert!(done_usage.get("output_tokens").is_none(), "Done must not repeat turn billing");
        assert_eq!(done_usage["context_usage_kind"], "current_context");
        assert_eq!(done_usage["context_usage"]["input_tokens"], 100);
    }
}

#[tokio::test]
async fn native_wakeup_waits_for_new_background_task_and_second_continuation() {
    let (events, requests) = native_wakeup_fixture("new-task", false, false).await;
    assert_eq!(requests.iter().filter(|r| r["method"] == "session/prompt").count(), 1);
    let completions: Vec<_> = events.iter().filter(|e| e["kind"] == "turn_complete").collect();
    assert_eq!(completions.len(), 3);
    assert_eq!(completions[1]["data"]["usage"]["output_tokens"], 12);
    assert_eq!(completions[2]["data"]["usage"]["output_tokens"], 5);
    let tasks = events.iter().rev().find(|e| e["kind"] == "tasks").unwrap();
    assert!(tasks["data"]["tasks"].as_array().unwrap().iter().all(|t| t["status"] == "completed"));
}

#[tokio::test]
async fn no_native_evidence_falls_back_after_bounded_grace() {
    let started = std::time::Instant::now();
    let (events, requests) = native_wakeup_fixture("fallback", false, false).await;
    assert!(started.elapsed() >= Duration::from_secs(30));
    assert_eq!(requests.iter().filter(|r| r["method"] == "session/prompt").count(), 2);
    assert_eq!(events.iter().filter(|e| e["kind"] == "turn_complete").count(), 2);
}

#[tokio::test]
async fn stop_during_native_continuation_retires_worker_without_synthetic_prompt() {
    let (_, requests) = native_wakeup_fixture("stop", true, true).await;
    assert_eq!(requests.iter().filter(|r| r["method"] == "session/prompt").count(), 1);
    assert!(requests.iter().any(|r| r["method"] == "session/cancel"));
}

#[tokio::test]
async fn native_terminal_step_does_not_close_a_parked_question() {
    let (events, requests) = native_wakeup_fixture("question", true, false).await;
    assert_eq!(requests.iter().filter(|r| r["method"] == "session/prompt").count(), 1);
    assert_eq!(events.iter().filter(|e| e["kind"] == "turn_complete").count(), 2);
    assert!(events.iter().any(|e| e["kind"] == "activity" && e["data"]["state"] == "requires_action"));
    let complete = events.iter().rev().find(|e| e["kind"] == "throughput" && e["data"]["status"] == "complete").unwrap();
    assert!(complete["data"]["breakdown"]["waitMs"].as_f64().unwrap() >= 1000.0);
}

async fn native_error_fixture(mode: &str) -> (Vec<Value>, Vec<Value>) {
    let fixture = FakeAcpFixture::with_behavior(json!({"nativeWakeup":mode})).expect("node fixture");
    let owner = Arc::new(AgyAcpState::with_root(fixture.root.clone()));
    owner.start_broker().await.unwrap();
    let service = Arc::new(AgyAcpState::with_root(fixture.root.clone()));
    let bin = fixture.bin_path.to_string_lossy().to_string();
    let req = base_req(&fixture.root.join("ws"), Some("auto"));
    let mut built = AgyEngine::new().build_command(&req, &bin).unwrap();
    built.command.env("ANTIGRAVITY_APP_DATA_DIR", &fixture.root);
    let (core, _, emitter, killed) = make_turn_core("native-error", 4_210_000_012);
    let sink = core.sink.clone();
    let stop = killed.clone();
    let run = tokio::spawn(run_acp_turn(core, req, bin, built, service.clone(), killed, 4_210_000_012));
    async fn await_retry(emitter: &CollectingEmitter, sink: &EventSink, attempt: u64) {
        for _ in 0..200 {
            sink.flush();
            if emitter.0.lock().unwrap().iter().any(|e| e["kind"] == "retry" && e["data"]["attempt"] == attempt) {
                // Let the production loop consume the already-written transcript.
                tokio::time::sleep(Duration::from_millis(100)).await;
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("native retry frame did not arrive");
    }
    await_retry(&emitter, &sink, 1).await;
    // Run the real 11-minute production window with a virtual Tokio clock;
    // never shorten a production/live constant or wait eleven wall-clock minutes.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(10 * 60)).await;
    tokio::task::yield_now().await;
    sink.flush();
    assert!(!run.is_finished(), "ten-minute silent response must remain recoverable");
    assert!(!emitter.0.lock().unwrap().iter().any(|e| e["kind"] == "error"));
    match mode {
        "error-abandon" => {
            tokio::time::advance(Duration::from_secs(61)).await;
            tokio::task::yield_now().await;
            tokio::time::resume();
        }
        "error-stop" => {
            stop.store(true, Ordering::SeqCst);
            tokio::time::resume();
        }
        "error-recover" => {
            tokio::time::resume();
            std::fs::write(fixture.root.join("native-progress.release"), "").unwrap();
            await_retry(&emitter, &sink, 2).await;
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(10 * 60)).await;
            tokio::task::yield_now().await;
            sink.flush();
            assert!(!run.is_finished(), "a new native frame must restart the error window");
            assert!(!emitter.0.lock().unwrap().iter().any(|e| e["kind"] == "error"));
            tokio::time::resume();
            std::fs::write(fixture.root.join("native-recover.release"), "").unwrap();
        }
        _ => unreachable!(),
    }
    tokio::time::timeout(Duration::from_secs(8), run).await.expect("native error case must converge").unwrap();
    sink.flush();
    let events = emitter.0.lock().unwrap().clone();
    let requests = fixture.requests();
    if mode != "error-recover" { assert!(owner.inner.lock().unwrap().idle.is_empty()); }
    service.kill_spawned(); owner.kill_spawned();
    (events, requests)
}

#[tokio::test]
async fn native_error_retry_frames_and_model_success_prevent_false_failure() {
    let (events, requests) = native_error_fixture("error-recover").await;
    assert!(!events.iter().any(|e| e["kind"] == "error"));
    assert_eq!(events.iter().filter(|e| e["kind"] == "turn_complete").count(), 2);
    assert_eq!(events.iter().filter(|e| e["kind"] == "done").count(), 1);
    assert_eq!(requests.iter().filter(|r| r["method"] == "session/prompt").count(), 1);
    assert_eq!(requests.iter().filter(|r| r["method"] == "session/close").count(), 1);
}

#[tokio::test]
async fn native_error_abandonment_closes_and_reports_sanitized_failure() {
    let (events, requests) = native_error_fixture("error-abandon").await;
    let errors: Vec<_> = events.iter().filter(|e| e["kind"] == "error").collect();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0]["data"], super::super::outcome::NativePromptFailure::UsageLimit.to_string());
    assert!(!errors[0].to_string().contains("secret-payload"));
    assert!(!events.iter().any(|e| e["kind"] == "done"));
    assert_eq!(events.iter().filter(|e| e["kind"] == "turn_complete").count(), 1);
    let tasks = events.iter().rev().find(|e| e["kind"] == "tasks").unwrap();
    assert_eq!(tasks["data"]["tasks"].as_array().unwrap().iter().find(|t| t["id"] == "task-native-pending").unwrap()["status"], "unknown");
    assert_eq!(requests.iter().filter(|r| r["method"] == "session/close").count(), 1);
    assert_eq!(requests.iter().filter(|r| r["method"] == "session/prompt").count(), 1);
}

#[tokio::test]
async fn stop_during_native_error_wait_cancels_without_error_or_synthetic_prompt() {
    let (events, requests) = native_error_fixture("error-stop").await;
    assert!(!events.iter().any(|e| e["kind"] == "error"));
    assert_eq!(events.iter().filter(|e| e["kind"] == "done").count(), 1);
    assert!(requests.iter().any(|r| r["method"] == "session/cancel"));
    assert_eq!(requests.iter().filter(|r| r["method"] == "session/prompt").count(), 1);
}

/// Acceptance probe using the production driver and an isolated pool. Native
/// completion is established by transcript steps plus draining the ACP tail.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires explicit CCGUI_AGY_LIVE_BIN/ROOT and consumes model quota"]
async fn agy_live_1510_native_wakeup_without_synthetic_prompt() {
    struct LivePool(Arc<AgyAcpState>);
    impl Drop for LivePool { fn drop(&mut self) { self.0.kill_spawned(); } }
    let bin = std::env::var("CCGUI_AGY_LIVE_BIN").expect("explicit installed CLI path required");
    let root = PathBuf::from(std::env::var("CCGUI_AGY_LIVE_ROOT").expect("explicit NEW evidence directory required"));
    assert!(!root.exists(), "use a new directory so old evidence cannot pass");
    std::fs::create_dir_all(root.join("scratch")).unwrap();
    let root = dunce::canonicalize(root).unwrap();
    let owner = Arc::new(AgyAcpState::with_root(root.join("broker")));
    let _cleanup = LivePool(owner.clone());
    owner.start_broker().await.unwrap();
    let client = Arc::new(AgyAcpState::with_root(root.join("broker")));
    let mut req = base_req(&root.join("scratch"), Some("bypass"));
    let model = std::env::var("CCGUI_AGY_LIVE_MODEL").unwrap_or_else(|_| "gemini-3.8-flash-low".into());
    assert!(matches!(model.as_str(), "gemini-3.8-flash-low" | "gemini-4-hydrogen-low" | "gemini-4-carbon-low"), "use an explicitly authorized low-effort native subscription model");
    req.model = Some(model.clone());
    req.effort = Some("low".into());
    req.prompt = "Authorized bounded ACP lifecycle test. Call native run_command exactly once with CommandLine=\"Start-Sleep -Seconds 20; Write-Output CCGUI_NATIVE_WAKE_MARKER\", WaitMsBeforeAsync=500, IsDaemon=false. Immediately say STARTED and end your output. Do not poll, read files, delegate, or run other tools. When the real background completion notice wakes you, reply exactly NATIVE_WAKE_DONE and end output.".into();
    let built = AgyEngine::new().build_command(&req, &bin).unwrap();
    let (core, _, emitter, killed) = make_turn_core("live-1510-wakeup", 4_210_000_010);
    let sink = core.sink.clone();
    // Six minutes allows the documented four-minute retry delay plus startup
    // and the command. Production deadlines and the strict tuple stay unchanged.
    std::fs::write(root.join("live-config.json"), json!({"model":model,"timeoutSeconds":360}).to_string()).unwrap();
    let capacity_watch = if std::env::var("CCGUI_AGY_LIVE_ABORT_ON_CAPACITY").ok().as_deref() == Some("1") {
        let events = emitter.clone(); let killed = killed.clone(); let root = root.clone(); let sink = sink.clone();
        Some(tokio::spawn(async move {
            loop {
                sink.flush();
                let capacity = events.0.lock().unwrap().iter().any(|event| event["kind"] == "retry"
                    && event["data"]["message"].as_str().is_some_and(|message| message.contains("503") || message.to_ascii_lowercase().contains("no capacity")));
                if capacity {
                    std::fs::write(root.join("capacity-stop.json"), json!({"at":crate::engine::events::now_epoch_ms(),"reason":"native model unavailable (503/capacity)"}).to_string()).unwrap();
                    killed.store(true, Ordering::SeqCst); return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }))
    } else { None };
    let result = tokio::time::timeout(Duration::from_secs(360), run_acp_turn(
        core, req, bin, built, client, killed, 4_210_000_010,
    )).await;
    if let Some(watch) = capacity_watch { watch.abort(); let _ = watch.await; }
    sink.flush();
    let events = emitter.0.lock().unwrap().clone();
    std::fs::write(root.join("events.json"), serde_json::to_vec_pretty(&events).unwrap()).unwrap();
    let sid = events.iter().find(|e| e["kind"] == "session")
        .and_then(|e| e["data"].as_str()).expect("production session id");
    let transcript = std::fs::read_to_string(crate::engine::agy::agy_home().join("brain")
        .join(sid).join(".system_generated/logs/transcript.jsonl")).expect("native transcript");
    std::fs::write(root.join("transcript.jsonl"), &transcript).unwrap();
    result.expect("production driver did not settle within six minutes");
    let synthesized = transcript.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|step| step["type"] == "USER_INPUT" && step["content"].as_str()
            .is_some_and(|text| text.contains("[ccgui:agy-background-task-wakeup]"))).count();
    let text: String = events.iter().filter(|e| e["kind"] == "delta")
        .filter_map(|e| e["data"].as_str()).collect();
    let replies = text.matches("NATIVE_WAKE_DONE").count();
    let turn_completes = events.iter().filter(|e| e["kind"] == "turn_complete").count();
    eprintln!("LIVE 1.5.10 model={model} evidence={} synthetic_prompts={synthesized} native_replies={replies} turn_completes={turn_completes}", root.display());
    assert!(!events.iter().any(|e| e["kind"] == "error"), "production driver reported an error");
    assert_eq!(events.iter().filter(|e| e["kind"] == "done").count(), 1);
    assert_eq!((synthesized, replies, turn_completes), (0, 1, 2),
        "native wakeup must produce one complete continuation without a synthesized prompt");
    let history = crate::history::agy::parse_agy_session_strict(
        &crate::engine::agy::agy_home().join("conversations").join(format!("{sid}.db")),
    ).expect("reload native continuation history");
    std::fs::write(root.join("history.json"), serde_json::to_vec_pretty(&history.messages).unwrap()).unwrap();
    assert_eq!(history.messages.iter().filter(|message| message.role == "user").count(), 1);
    assert_eq!(history.messages.iter().filter(|message| message.role == "assistant")
        .map(|message| message.text.matches("NATIVE_WAKE_DONE").count()).sum::<usize>(), 1);
}
