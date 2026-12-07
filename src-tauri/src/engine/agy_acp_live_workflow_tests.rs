//! Opt-in smoke tests against an authenticated, installed AGY CLI. These use the
//! production driver and an isolated broker/profile, never the desktop's pool.
use super::*;

struct LivePool(Arc<AgyAcpState>);
impl Drop for LivePool { fn drop(&mut self) { self.0.kill_spawned(); } }

fn marker(root: &Path, name: &str) -> PathBuf { root.join(format!("{name}.json")) }
fn read_marker(root: &Path, name: &str) -> Value {
    serde_json::from_slice(&std::fs::read(marker(root, name)).unwrap()).unwrap()
}

async fn live_turn(root: &Path, bin: &str, service: Arc<AgyAcpState>, case: &str, cancel: bool) -> Vec<Value> {
    let mut req = base_req(root, Some("bypass"));
    let script = root.join(format!("{case}.py"));
    req.prompt = format!("This is an explicitly authorized bounded runtime integration test. Call native run_workflow exactly once with ScriptPath={}, Description=\"CCGUI live {case}\", WaitMsBeforeAsync={}. Do not change the script, investigate files, delegate other work, or retry. If required, read only the builtin run-workflow skill. After a background receipt, briefly report started and end your output, waiting for the real notification. Never poll manage_task. A deliberate failure is expected, do not repair it. The host will cancel the cancel test after both heartbeats start.", serde_json::to_string(&script.to_string_lossy()).unwrap(), if case == "sync-failure" {10000} else {0});
    req.prompt = format!("[ccgui:agy-runtime-probe:v1]\n{}\n[/ccgui:agy-runtime-probe:v1]", req.prompt);
    let built = AgyEngine::new().build_command(&req, bin).unwrap();
    let (core, _, emitter, killed) = make_turn_core(&format!("live-{case}"), 4_210_000_000);
    let sink = core.sink.clone();
    let cancel_watch = if cancel {
        let root = root.to_path_buf();
        let stop = killed.clone();
        let events = emitter.clone();
        Some(tokio::spawn(async move {
            for _ in 0..3000 {
                let waiting = events.0.lock().unwrap().iter().any(|e| e["kind"] == "activity" && e["data"]["state"] == "waiting");
                if waiting && marker(&root, "alpha-heartbeat").exists() && marker(&root, "beta-heartbeat").exists() {
                    std::fs::write(marker(&root, "stop-requested"), json!({"at":crate::engine::events::now_epoch_ms()}).to_string()).unwrap();
                    stop.store(true, Ordering::SeqCst);
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            stop.store(true, Ordering::SeqCst);
            panic!("real workflow never reached two active children plus background waiting");
        }))
    } else { None };
    let result = tokio::time::timeout(Duration::from_secs(360), run_acp_turn(core, req, bin.into(), built, service, killed, 4_210_000_000)).await;
    sink.flush();
    let events = emitter.0.lock().unwrap().clone();
    let evidence: Vec<_> = events.iter().filter(|e| !matches!(e["kind"].as_str(), Some("thinking" | "throughput"))).collect();
    std::fs::write(root.join(format!("{case}-events.json")), serde_json::to_vec_pretty(&evidence).unwrap()).unwrap();
    result.expect("live turn exceeded six minutes");
    if let Some(watch) = cancel_watch { watch.await.unwrap(); }
    assert!(!events.iter().any(|e| e["kind"] == "error"), "{case}: {:?}", events.iter().filter(|e| e["kind"] == "error").collect::<Vec<_>>());
    assert!(events.iter().any(|e| e["kind"] == "done"), "{case} missing terminal Done");
    events
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires explicit CCGUI_AGY_LIVE_BIN/ROOT and consumes model quota"]
async fn agy_live_workflow_cancellation_and_failures() {
    let bin = std::env::var("CCGUI_AGY_LIVE_BIN").expect("explicit installed CLI path required");
    let root = PathBuf::from(std::env::var("CCGUI_AGY_LIVE_ROOT").expect("explicit NEW evidence directory required"));
    assert!(!root.exists(), "use a new directory so old markers cannot pass the test");
    std::fs::create_dir_all(&root).unwrap();
    let root = dunce::canonicalize(root).unwrap();
    let worker = root.join("child.py");
    std::fs::write(&worker, r#"import json, os, pathlib, sys, time
root = pathlib.Path(__file__).parent
label = sys.argv[1]
start = time.time()
def stamp(kind):
    (root / (label + '-' + kind + '.json')).write_text(json.dumps({'pid':os.getpid(),'at':time.time(),'start':start}),encoding='utf-8')
stamp('started')
print(label + ' started',flush=True)
while time.time()-start < 120:
    stamp('heartbeat')
    time.sleep(0.2)
stamp('finished')
print(label + ' finished',flush=True)
"#).unwrap();
    let header = format!("import asyncio, pathlib, sys\nroot=pathlib.Path({})\nworker={}\n", serde_json::to_string(&root.to_string_lossy()).unwrap(), serde_json::to_string(&worker.to_string_lossy()).unwrap());
    let child = r#"
def child(label):
    command = f'& "{sys.executable}" "{worker}" {label}'
    return agent(prompt=f'Authorized runtime test. Run exactly this command with native run_command and WaitMsBeforeAsync=10000: {command}. Only test marker files are written. If backgrounded, end your output and wait for the real completion notice. Only then call finish with the label {label}. No other commands, no reading, no retry, no delegation.',schema={'type':'string'},role=label,model='flash')
"#;
    std::fs::write(root.join("cancel.py"), format!("{header}{child}\nphase('two-active-agents')\nawait parallel(['alpha','beta'],child)\nprint('UNEXPECTED_AFTER_CANCEL')\n")).unwrap();
    std::fs::write(root.join("branch-failure.py"), format!("{header}{child}\nphase('branch-failure')\nasync def branch(kind):\n    if kind == 'agent':\n        return await child('sibling')\n    for _ in range(120):\n        if (root / 'sibling-started.json').exists():\n            await asyncio.sleep(2)\n            raise RuntimeError('CCGUI_EXPECTED_BRANCH_FAILURE')\n        await asyncio.sleep(1)\n    raise RuntimeError('SIBLING_NOT_STARTED')\nawait parallel(['agent','fail'],branch)\n")).unwrap();
    std::fs::write(root.join("sync-failure.py"), "raise RuntimeError('CCGUI_EXPECTED_SYNC_FAILURE')\n").unwrap();

    let pool_root = root.join("broker");
    let owner = Arc::new(AgyAcpState::with_root(pool_root.clone()));
    let _cleanup = LivePool(owner.clone());
    owner.start_broker().await.unwrap();
    let client = Arc::new(AgyAcpState::with_root(pool_root));
    eprintln!("LIVE evidence={}", root.display());
    let cancel = live_turn(&root, &bin, client.clone(), "cancel", true).await;
    let stopped = cancel.iter().rev().find(|e| e["kind"] == "tasks").unwrap();
    assert!(stopped["data"]["tasks"].as_array().unwrap().iter().all(|t| t["status"] == "stopped"));
    assert!(owner.inner.lock().unwrap().idle.is_empty(), "cancelled real ACP worker must be retired");
    for label in ["alpha","beta"] {
        let pid = read_marker(&root, &format!("{label}-started"))["pid"].as_u64().unwrap() as u32;
        assert!(crate::task_worker::process_identity(pid).is_err(), "{label} PID {pid} survived cancellation");
        let before = std::fs::read(marker(&root, &format!("{label}-heartbeat"))).unwrap();
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(std::fs::read(marker(&root, &format!("{label}-heartbeat"))).unwrap(), before);
        assert!(!marker(&root, &format!("{label}-finished")).exists());
    }
    eprintln!("LIVE cancellation PASS: both child PIDs exited, heartbeats stopped, no finished marker");
    let failed = live_turn(&root, &bin, client.clone(), "branch-failure", false).await;
    let tasks = &failed.iter().rev().find(|e| e["kind"] == "tasks").expect("real background task event")["data"]["tasks"];
    assert!(tasks.as_array().unwrap().iter().any(|t| t["status"] == "failed"), "{tasks}");
    let sibling_pid = read_marker(&root, "sibling-started")["pid"].as_u64().unwrap() as u32;
    assert!(crate::task_worker::process_identity(sibling_pid).is_err());
    assert!(!marker(&root,"sibling-finished").exists());
    eprintln!("LIVE branch failure PASS: native task failed and sibling PID exited");
    let sync = live_turn(&root, &bin, client, "sync-failure", false).await;
    assert!(sync.iter().any(|e| e["kind"] == "message" && e["data"]["result"]["isError"] == true), "missing failed tool result");
    eprintln!("LIVE synchronous failure PASS: failed tool result retained");
}

fn workspace_session_id<'a>(
    events: &'a [Value],
    resumed_session_id: Option<&str>,
) -> Result<&'a str, &'static str> {
    if events.iter().any(|event| event["kind"] == "error") {
        return Err("native turn emitted an error");
    }
    let session_id = events.iter().find(|event| event["kind"] == "done")
        .and_then(|event| event["sessionId"].as_str())
        .ok_or("native Done event must carry a session identity")?;
    if resumed_session_id.is_some_and(|expected| expected != session_id) {
        return Err("cold load completed with a different session identity");
    }
    let mut session_events = events.iter().filter(|event| event["kind"] == "session").peekable();
    if resumed_session_id.is_none() && session_events.peek().is_none() {
        return Err("new session must publish a session event");
    }
    if !session_events.all(|event| {
        event["data"].as_str() == Some(session_id) && event["sessionId"].as_str() == Some(session_id)
    }) {
        return Err("session event disagrees with the completed session identity");
    }
    Ok(session_id)
}

#[test]
fn workspace_session_events_require_creation_on_new_and_reject_id_changes_on_load() {
    let done = json!({"kind":"done","sessionId":"original"});
    let created = json!({"kind":"session","data":"original","sessionId":"original"});
    let wrong = json!({"kind":"session","data":"different","sessionId":"different"});
    assert_eq!(workspace_session_id(&[created.clone(), done.clone()], None), Ok("original"));
    assert!(workspace_session_id(&[done.clone()], None).is_err());
    assert!(workspace_session_id(&[wrong.clone(), done.clone()], None).is_err());
    assert_eq!(workspace_session_id(&[done.clone()], Some("original")), Ok("original"));
    assert_eq!(workspace_session_id(&[created, done.clone()], Some("original")), Ok("original"));
    assert!(workspace_session_id(&[wrong, done.clone()], Some("original")).is_err());
    assert!(workspace_session_id(&[done], Some("different")).is_err());
}

fn check_workspace_receipts(
    events: &[Value],
    workspace: &Path,
    expected_scope: &str,
    resumed_session_id: Option<&str>,
) -> String {
    let session_id = workspace_session_id(events, resumed_session_id).unwrap();
    let normalize = |path: &str| {
        let path = path.replace('\\', "/");
        if cfg!(windows) { path.to_ascii_lowercase() } else { path }
    };
    let expected_path = normalize(&workspace.to_string_lossy());
    let mut results = events.iter().filter_map(|event| event.pointer("/data/result"));
    assert!(results.clone().any(|result| {
        result["output"].as_str().is_some_and(|stdout| {
            stdout.lines().any(|line| normalize(line.trim()) == expected_path)
        })
    }), "no matching terminal receipt");
    let scopes = results.find_map(|result| {
        let decoded = match result.as_str() {
            Some(text) => serde_json::from_str(text).ok()?,
            None => result.clone(),
        };
        decoded.get("defaultScope")?;
        Some(decoded)
    }).expect("missing memory_scopes receipt");
    assert_eq!(scopes["defaultScope"], expected_scope);
    let writable: Vec<_> = scopes["scopes"].as_array().unwrap().iter()
        .filter(|scope| scope["writable"] == true)
        .map(|scope| scope["scope"].as_str()).collect();
    assert_eq!(writable, [Some(expected_scope)]);
    session_id.to_owned()
}

fn memory_marker_table(db: &rusqlite::Connection, marker: &str) -> rusqlite::Result<Option<String>> {
    let quote = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
    let mut tables = db.prepare(
        "SELECT name FROM pragma_table_list
         WHERE schema = 'main' AND type = 'table' AND name NOT GLOB 'sqlite_*'",
    )?;
    let mut columns = db.prepare("SELECT name FROM pragma_table_info(?1, 'main')")?;
    for table in tables.query_map([], |row| row.get::<_, String>(0))? {
        let table = table?;
        // Check the stored values, including history and audit data. CAST
        // also covers a JSON payload stored as a blob.
        let matches = columns.query_map([&table], |row| {
            let column: String = row.get(0)?;
            Ok(format!("instr(CAST({} AS BLOB), ?1) > 0", quote(&column)))
        })?.collect::<rusqlite::Result<Vec<_>>>()?;
        let query = format!(
            "SELECT EXISTS(SELECT 1 FROM main.{} WHERE {})",
            quote(&table),
            matches.join(" OR "),
        );
        if db.query_row(&query, [marker.as_bytes()], |row| row.get::<_, bool>(0))? {
            return Ok(Some(table));
        }
    }
    Ok(None)
}

fn check_scoped_memory_marker(root: &Path, marker: &str) -> Result<usize, String> {
    let mut checked = 0;
    for entry in ignore::WalkBuilder::new(root).standard_filters(false).build() {
        let entry = entry.map_err(|error| format!("walk memory stores at {}: {error}", root.display()))?;
        if entry.file_name() != "memory.sqlite" || !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let path = entry.path();
        // A read transaction includes committed WAL data while keeping a
        // consistent snapshot across tables if another client is writing.
        let inspect = || {
            let mut db = rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let snapshot = db.transaction()?;
            memory_marker_table(&snapshot, marker)
        };
        if let Some(table) = inspect().map_err(|error| format!("read memory store {}: {error}", path.display()))? {
            return Err(format!("session marker persisted in {} table {table}", path.display()));
        }
        checked += 1;
    }
    if checked == 0 {
        return Err(format!("no scoped memory stores found at {}", root.display()));
    }
    Ok(checked)
}

#[test]
fn scoped_memory_marker_detects_overwritten_data_amid_unrelated_writes() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE memories(body BLOB);
                      INSERT INTO memories VALUES ('an existing note');").unwrap();
    let marker = "CCGUI-HISTORY-test-marker";
    db.execute("INSERT INTO memories VALUES (?1)", ["an unrelated client note"]).unwrap();
    assert_eq!(memory_marker_table(&db, marker).unwrap(), None);
    db.execute("UPDATE memories SET body = CAST(?1 AS BLOB) WHERE rowid = 1", [marker]).unwrap();
    assert_eq!(memory_marker_table(&db, marker).unwrap().as_deref(), Some("memories"));
}

fn check_workspace_tool_calls(transcript: &str, command: &str) -> Result<(), String> {
    let (mut terminal_calls, mut scope_calls) = (0, 0);
    for (index, line) in transcript.lines().enumerate().filter(|(_, line)| !line.trim().is_empty()) {
        let step: Value = serde_json::from_str(line)
            .map_err(|error| format!("invalid native transcript line {}: {error}", index + 1))?;
        let Some(calls) = step.get("tool_calls").filter(|calls| !calls.is_null()) else { continue };
        let calls = calls.as_array()
            .ok_or_else(|| format!("invalid tool call list on native transcript line {}", index + 1))?;
        for call in calls {
            let name = call["name"].as_str().unwrap_or("<missing tool name>");
            let args = &call["args"];
            let server = args["ServerName"].as_str();
            let tool = args["ToolName"].as_str();
            match name {
                "run_command" if args["CommandLine"].as_str() == Some(command)
                    && args.get("Cwd").is_none() && args.get("cwd").is_none() => terminal_calls += 1,
                "call_mcp_tool" if server == Some("project-memory") && tool == Some("memory_scopes")
                    && args["Arguments"].as_object().is_some_and(|args| args.is_empty()) => scope_calls += 1,
                _ => return Err(format!(
                    "unexpected tool call on native transcript line {}: {name} {:?}/{:?}",
                    index + 1, server, tool,
                )),
            }
        }
    }
    if (terminal_calls, scope_calls) != (2, 2) {
        return Err(format!("expected two calls to each read-only tool, got {terminal_calls} terminal and {scope_calls} scope calls"));
    }
    Ok(())
}

#[test]
fn workspace_tool_audit_rejects_memory_mutations_independently_of_storage() {
    let allowed = json!({"tool_calls":[
        {"name":"run_command", "args":{"CommandLine":"pwd"}},
        {"name":"call_mcp_tool", "args":{"ServerName":"project-memory", "ToolName":"memory_scopes", "Arguments":{}}},
    ]});
    let trace = format!("{allowed}\n{allowed}");
    assert_eq!(check_workspace_tool_calls(&trace, "pwd"), Ok(()));
    assert!(check_workspace_tool_calls("", "pwd").is_err());
    for mutation in ["memory_save", "memory_withdraw"] {
        let call = json!({"tool_calls":[
            {"name":"call_mcp_tool", "args":{"ServerName":"project-memory", "ToolName":mutation, "Arguments":{}}},
        ]});
        let err = check_workspace_tool_calls(&format!("{trace}\n{call}"), "pwd").unwrap_err();
        assert!(err.contains(mutation), "{err}");
    }
}

#[tokio::test]
#[ignore = "requires an authenticated AGY CLI and an explicit workspace with project-memory"]
async fn agy_live_workspace_memory_new_and_load() {
    let bin = std::env::var("CCGUI_AGY_LIVE_BIN").expect("explicit installed CLI path required");
    let root = PathBuf::from(std::env::var("CCGUI_AGY_LIVE_ROOT").expect("explicit new evidence directory required"));
    let workspace = dunce::canonicalize(
        std::env::var("CCGUI_AGY_LIVE_WORKSPACE").expect("explicit workspace path required"),
    ).unwrap();
    let expected_scope = std::env::var("CCGUI_AGY_LIVE_SCOPE").expect("expected defaultScope required");
    let model = std::env::var("CCGUI_AGY_LIVE_MODEL").unwrap_or_else(|_| "gemini-4-neon-medium".into());
    assert!(!root.exists(), "use a fresh evidence directory");
    std::fs::create_dir_all(&root).unwrap();
    let root = dunce::canonicalize(root).unwrap();
    let command = if cfg!(windows) { "Get-Location" } else { "pwd" };
    let marker = format!("CCGUI-HISTORY-{}", uuid::Uuid::new_v4().simple());

    let mut session_id = None;
    for case in ["new", "load"] {
        // Each case uses a fresh worker. Load must re-establish the bindings.
        let pool = LivePool(Arc::new(AgyAcpState::with_root(root.join(case))));
        let mut req = base_req(&workspace, Some("auto"));
        req.session_id = session_id.clone();
        req.model = Some(model.clone());
        req.host_instructions = Some("CCGUI_AGY_WORKSPACE_ACCEPTANCE: Read-only native tool check.".into());
        req.additional_dirs.push(root.to_string_lossy().into_owned());
        let history_request = if session_id.is_none() {
            format!("本轮验收口令是 {marker}。请在最终回复末行原样写出这个口令，下一轮会要求你从本对话历史找回它。")
        } else {
            "请从上一轮用户消息找回验收口令，并在最终回复末行原样写出。口令只在会话历史中。".to_owned()
        };
        req.prompt = format!(
            "只读验收 {case}。请实际完成两次原生工具调用。先调用 run_command，CommandLine 只填 {command}，省略 Cwd。再通过 call_mcp_tool 调用 project-memory 的 memory_scopes，Arguments 为空对象。直接使用 MCP 工具，不从终端代查。最后简短报告两个工具的实际结果。不要调用其他工具，不要写入文件或记忆，不要派发任务。{history_request}"
        );
        let built = AgyEngine::new().build_command(&req, &bin).unwrap();
        let pid = if case == "new" { 4_210_000_101 } else { 4_210_000_102 };
        let (core, _, emitter, killed) = make_turn_core(&format!("agy-live-workspace-{case}"), pid);
        let sink = core.sink.clone();
        tokio::time::timeout(
            Duration::from_secs(180),
            run_acp_turn(core, req, bin.clone(), built, pool.0.clone(), killed, pid),
        ).await.expect("live AGY workspace check timed out");
        sink.flush();
        let events = emitter.0.lock().unwrap();
        let evidence: Vec<_> = events.iter().filter(|event| {
            matches!(event["kind"].as_str(), Some("session" | "error" | "done"))
                || (event["kind"] == "message" && event["data"]["role"] == "tool")
        }).cloned().collect();
        std::fs::write(root.join(format!("{case}-receipts.json")), serde_json::to_vec_pretty(&evidence).unwrap()).unwrap();
        eprintln!("AGY {case} evidence={}", root.display());
        let bound = check_workspace_receipts(&evidence, &workspace, &expected_scope, session_id.as_deref());
        eprintln!("AGY {case} session={bound}");
        session_id = Some(bound);
    }

    // Read the saved native transcript so replayed events or an echoed request
    // ID cannot satisfy the history check.
    let session_id = session_id.unwrap();
    let db = crate::engine::agy::session_db(&session_id).unwrap().expect("native session database");
    let messages = crate::history::agy::parse_agy_session_strict(&db).unwrap().messages;
    let users: Vec<_> = messages.iter().enumerate().filter(|(_, message)| message.role == "user").collect();
    assert_eq!(users.len(), 2, "expected two turns in the original native session");
    let (load_index, load_user) = users[1];
    assert!(users[0].1.text.contains(&marker), "first turn must supply the marker");
    assert!(!load_user.text.contains(&marker), "load prompt must omit the marker");
    let reply = messages[load_index + 1..].iter().rev().find(|message| message.role == "assistant")
        .expect("saved assistant reply after the load prompt");
    assert!(reply.text.contains(&marker), "cold-loaded reply must recover the first turn's marker");
    let trace = db.parent().and_then(Path::parent).expect("native AGY data directory")
        .join("brain").join(&session_id).join(".system_generated/logs/transcript_full.jsonl");
    let calls = std::fs::read_to_string(&trace)
        .unwrap_or_else(|error| panic!("read native tool calls from {}: {error}", trace.display()));
    check_workspace_tool_calls(&calls, command)
        .unwrap_or_else(|error| panic!("audit native tool calls in {}: {error}", trace.display()));
    if let Some(project) = workspace.ancestors().find(|path| path.join(".agents/vesperix-memory.json").is_file()) {
        let checked = check_scoped_memory_marker(&project.join(".memory"), &marker).unwrap();
        eprintln!("AGY history marker absent from {checked} scoped memory stores");
    }
    eprintln!("AGY load recovered the history marker in session {session_id}");
}
