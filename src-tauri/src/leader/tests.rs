use super::*;
use crate::engine::ChildEntry;
use std::sync::atomic::{AtomicI64, Ordering};

#[derive(Default)]
struct FakeEmitter(Mutex<Vec<String>>);
impl Emit for FakeEmitter {
    fn emit_json(&self, name: &str, _payload: &str) {
        self.0.lock().push(name.into());
    }
}

struct Fixture {
    manager: Arc<LeaderManager>,
    clock: Arc<AtomicI64>,
    emitter: Arc<FakeEmitter>,
    caller: Caller,
    parent: LeaderIdentity,
}

fn reservation(run_id: &str) -> ChildEntry {
    ChildEntry {
        child: None,
        pid: 0,
        run_id: run_id.into(),
        killed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        reader_abort: Arc::new(OnceLock::new()),
        stdin: None,
        questions: Arc::new(std::sync::Mutex::new(HashMap::new())),
        plans: Arc::new(std::sync::Mutex::new(HashMap::new())),
    }
}

fn fixture(delete: Arc<Delete>) -> Fixture {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE workspaces(id TEXT,path TEXT,meta TEXT);
        CREATE TABLE sessions(engine TEXT,session_id TEXT,workspace_path TEXT);
        CREATE TABLE session_archives(engine TEXT,session_id TEXT);",
    )
    .unwrap();
    let db = Arc::new(Db(Mutex::new(conn)));
    ensure_schema(&db).unwrap();
    let parent = identity("claude", "parent-session", "known-local-workspace");
    db.0.lock()
        .execute(
            "INSERT INTO leader_roles(engine,session_id,workspace_path) VALUES(?1,?2,?3)",
            params![parent.engine, parent.session_id, parent.workspace_path],
        )
        .unwrap();
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let clock_read = Arc::clone(&clock);
    let emitter = Arc::new(FakeEmitter::default());
    let processes = Arc::new(crate::engine::ProcessRegistry::default());
    let manager = Arc::new(
        LeaderManager::with_services(
            db,
            processes,
            emitter.clone(),
            Arc::new(move || clock_read.load(Ordering::SeqCst)),
            delete,
        )
        .unwrap(),
    );
    let caller = Caller {
        run_id: "parent-run".into(),
        engine: parent.engine.clone(),
        session_id: parent.session_id.clone(),
        workspace_path: parent.workspace_path.clone(),
    };
    manager
        .processes
        .insert(caller.run_id.clone(), reservation(&caller.run_id));
    assert!(manager
        .prepare(
            &caller.run_id,
            &caller.engine,
            Some(&caller.session_id),
            &caller.workspace_path,
            Some("manual")
        )
        .unwrap()
        .is_some());
    Fixture {
        manager,
        clock,
        emitter,
        caller,
        parent,
    }
}

fn basic() -> Fixture {
    fixture(Arc::new(|_, _, _| Ok(())))
}

fn args(request_id: &str) -> SpawnArgs {
    SpawnArgs {
        request_id: request_id.into(),
        engine: "codex".into(),
        title: "Inspect parsing".into(),
        task: "Check the parser and report concrete evidence.".into(),
        model: None,
        effort: None,
        ttl_seconds: Some(60),
    }
}

fn spawn(f: &Fixture, request_id: &str) -> (String, String) {
    let args = args(request_id);
    match f
        .manager
        .reserve_spawn(
            &f.caller,
            &f.parent,
            "manual",
            &args,
            encoded(&args).unwrap(),
            None,
            None,
        )
        .unwrap()
    {
        Reservation::Start(start) => start,
        Reservation::Replay(_) => panic!("unexpected replay"),
    }
}

fn event(run: &str, session: Option<&str>, kind: &str, data: Value, seq: u64) -> Value {
    json!({"runId":run,"engine":"codex","sessionId":session,"kind":kind,"data":data,"seq":seq,"ts":0})
}

fn observe(f: &Fixture, run: &str, session: &str, kind: &str, data: Value, seq: u64) -> Value {
    let mut event = event(run, Some(session), kind, data, seq);
    f.manager.observe(&mut event);
    event
}

fn branch(f: &Fixture, id: &str) -> LeaderBranch {
    f.manager
        .inner
        .lock()
        .branches
        .get(id)
        .unwrap()
        .branch
        .clone()
}

fn settle(f: &Fixture, id: &str, run: &str, session: &str) {
    observe(f, run, session, "session", json!(session), 1);
    observe(f, run, session, "done", json!({}), 2);
    f.manager.finish(run);
    assert_eq!(branch(f, id).state, "completed");
}

#[test]
fn argument_schemas_reject_parent_spoofing_permission_and_invalid_ttl() {
    let mut args = encoded(&args("one")).unwrap();
    args["parent_session_id"] = json!("someone-else");
    assert!(validate_arguments("leader_spawn", args).is_err());
    let mut args = encoded(&super::SpawnArgs {
        ttl_seconds: Some(59),
        ..self::args("two")
    })
    .unwrap();
    assert!(validate_arguments("leader_spawn", args.clone()).is_err());
    args["ttl_seconds"] = json!(60);
    args["permission"] = json!("bypass");
    assert!(validate_arguments("leader_spawn", args).is_err());
    assert!(validate_arguments("leader_wait", json!({"timeout_seconds":21})).is_err());
    assert!(validate_arguments("leader_wait", json!({"timeout_seconds":20})).is_ok());
}

#[test]
fn direct_parent_authority_rejects_forged_identity_self_and_siblings() {
    let f = basic();
    let (id, run) = spawn(&f, "one");
    observe(
        &f,
        &run,
        "child-session",
        "session",
        json!("child-session"),
        1,
    );
    let forged = Caller {
        session_id: "forged-session".into(),
        ..f.caller.clone()
    };
    assert!(f
        .manager
        .authorize(&f.manager.inner.lock(), &forged)
        .is_err());
    let child = identity("codex", "child-session", &f.parent.workspace_path);
    assert!(f
        .manager
        .child(&f.manager.inner.lock(), &child, &id)
        .is_err());
    let sibling = identity("codex", "sibling-session", &f.parent.workspace_path);
    assert!(f
        .manager
        .child(&f.manager.inner.lock(), &sibling, &id)
        .is_err());
    let wrong_workspace = LeaderIdentity {
        workspace_path: "different-local-workspace".into(),
        ..f.parent.clone()
    };
    assert!(f
        .manager
        .child(&f.manager.inner.lock(), &wrong_workspace, &id)
        .is_err());
    assert!(f
        .manager
        .child(&f.manager.inner.lock(), &f.parent, &id)
        .is_ok());
}

#[test]
fn child_may_delegate_and_cannot_reclaim_itself() {
    let f = basic();
    let (id, run) = spawn(&f, "one");
    observe(
        &f,
        &run,
        "child-session",
        "session",
        json!("child-session"),
        1,
    );
    f.manager.processes.insert(run.clone(), reservation(&run));
    let caller = Caller {
        run_id: run,
        engine: "codex".into(),
        session_id: "child-session".into(),
        workspace_path: f.parent.workspace_path.clone(),
    };
    let (parent, permission) = f
        .manager
        .authorize(&f.manager.inner.lock(), &caller)
        .unwrap();
    assert_eq!(permission, "manual");
    let mut args = args("nested");
    args.engine = "claude".into();
    let nested = f
        .manager
        .reserve_spawn(
            &caller,
            &parent,
            &permission,
            &args,
            encoded(&args).unwrap(),
            None,
            None,
        )
        .unwrap();
    let Reservation::Start((nested_id, _)) = nested else {
        panic!("expected child");
    };
    assert!(f
        .manager
        .child(&f.manager.inner.lock(), &parent, &nested_id)
        .is_ok());
    assert!(f
        .manager
        .child(&f.manager.inner.lock(), &parent, &id)
        .is_err());
}

#[test]
fn duplicate_requests_launch_once_and_conflicts_fail() {
    let f = basic();
    let (id, _run) = spawn(&f, "stable-key");
    let args = args("stable-key");
    let duplicate = f
        .manager
        .reserve_spawn(
            &f.caller,
            &f.parent,
            "manual",
            &args,
            encoded(&args).unwrap(),
            None,
            None,
        )
        .unwrap();
    let Reservation::Replay(response) = duplicate else {
        panic!("duplicate launched again");
    };
    assert_eq!(response["branch"]["id"], id);
    assert_eq!(response["mayHaveStarted"], true);
    assert_eq!(f.manager.inner.lock().branches.len(), 1);
    let mut changed = args.clone();
    changed.task = "A different assignment".into();
    assert!(f
        .manager
        .reserve_spawn(
            &f.caller,
            &f.parent,
            "manual",
            &changed,
            encoded(&changed).unwrap(),
            None,
            None
        )
        .is_err());
    let send = SendArgs {
        branch_id: id,
        request_id: "stable-key".into(),
        message: "next turn".into(),
    };
    assert!(f
        .manager
        .replay(
            &f.manager.inner.lock(),
            &f.parent,
            &send.request_id,
            "leader_send",
            &encoded(&send).unwrap()
        )
        .is_err());
}

#[test]
fn terminal_before_launch_ack_is_not_overwritten_and_wire_assignment_is_nested() {
    let f = basic();
    let (id, run) = spawn(&f, "one");
    let session = observe(
        &f,
        &run,
        "child-session",
        "session",
        json!("child-session"),
        1,
    );
    assert_eq!(session["leader"]["branchId"], id);
    assert_eq!(session["leader"]["workspacePath"], f.parent.workspace_path);
    assert_eq!(session["leader"]["assignment"], args("one").task);
    assert!(session.get("assignment").is_none());
    let delta = observe(&f, &run, "child-session", "delta", json!("ready"), 2);
    assert!(delta["leader"].get("assignment").is_none());
    observe(&f, &run, "child-session", "done", json!({}), 3);
    let reply = f
        .manager
        .acknowledge(
            &f.parent,
            "one",
            &run,
            Ok(crate::engine::SendResult {
                run_id: run.clone(),
                session_id: Some("child-session".into()),
            }),
        )
        .unwrap();
    assert_eq!(reply["branch"]["state"], "completed");
    assert_eq!(branch(&f, &id).result, "ready");
    f.manager.finish(&run);
    assert_eq!(branch(&f, &id).state, "completed");
}

#[test]
fn ttl_marks_attention_without_deleting_retrying_or_changing_waiting() {
    let f = basic();
    let (id, run) = spawn(&f, "one");
    observe(
        &f,
        &run,
        "child-session",
        "question",
        json!({"requestId":"q1"}),
        1,
    );
    assert_eq!(branch(&f, &id).state, "waiting");
    f.clock.fetch_add(61_000, Ordering::SeqCst);
    f.manager.checkpoint().unwrap();
    let waiting = branch(&f, &id);
    assert!(waiting.expired);
    assert_eq!(waiting.state, "waiting");
    assert_eq!(f.manager.inner.lock().branches.len(), 1);
    observe(
        &f,
        &run,
        "child-session",
        "question_settled",
        json!({"requestId":"q1"}),
        2,
    );
    observe(&f, &run, "child-session", "done", json!({}), 3);
    f.manager.finish(&run);
    f.clock.fetch_add(300_000, Ordering::SeqCst);
    f.manager.checkpoint().unwrap();
    assert_eq!(branch(&f, &id).state, "completed");
    assert!(branch(&f, &id).expired);
    f.manager.renew(&f.parent, &id, 120).unwrap();
    assert!(!branch(&f, &id).expired);
}

#[test]
fn restart_makes_inflight_unknown_and_never_replays_unacknowledged_launch() {
    let f = basic();
    let (id, _run) = spawn(&f, "stable-key");
    let recovered = LeaderManager::with_services(
        f.manager.db.clone(),
        Arc::new(crate::engine::ProcessRegistry::default()),
        f.emitter.clone(),
        Arc::new(|| 2_000_000),
        Arc::new(|_, _, _| Ok(())),
    )
    .unwrap();
    assert_eq!(
        recovered
            .inner
            .lock()
            .branches
            .get(&id)
            .unwrap()
            .branch
            .state,
        "unknown"
    );
    let args = args("stable-key");
    let reply = recovered
        .replay(
            &recovered.inner.lock(),
            &f.parent,
            &args.request_id,
            "leader_spawn",
            &encoded(&args).unwrap(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(reply["requestState"], "unknown");
    assert_eq!(reply["replayed"], false);
    assert_eq!(recovered.processes.active_run_count(), 0);
}

#[test]
fn unicode_stream_snapshot_duplicates_and_result_bounds_preserve_text() {
    let f = basic();
    let (id, run) = spawn(&f, "one");
    observe(&f, &run, "child-session", "delta", json!("中👩‍💻文"), 1);
    observe(
        &f,
        &run,
        "child-session",
        "message",
        json!({"role":"assistant","text":"中👩‍💻文"}),
        2,
    );
    observe(
        &f,
        &run,
        "child-session",
        "message",
        json!({"role":"assistant","text":"中👩‍💻文"}),
        2,
    );
    assert_eq!(branch(&f, &id).result, "中👩‍💻文");
    observe(
        &f,
        &run,
        "child-session",
        "message",
        json!({"role":"tool","text":"tool"}),
        4,
    );
    observe(&f, &run, "child-session", "delta", json!("第二段🙂"), 5);
    observe(
        &f,
        &run,
        "child-session",
        "message",
        json!({"role":"assistant","text":"第二段🙂"}),
        6,
    );
    assert_eq!(branch(&f, &id).result, "中👩‍💻文第二段🙂");
    // Duplicate sequence is ignored even if content differs.
    observe(&f, &run, "child-session", "delta", json!("重复"), 6);
    assert_eq!(branch(&f, &id).result, "中👩‍💻文第二段🙂");
    let large = "界🙂".repeat(MAX_RESULT_CHARS);
    observe(&f, &run, "child-session", "delta", json!(large), 7);
    observe(
        &f,
        &run,
        "child-session",
        "message",
        json!({"role":"assistant","text":large}),
        8,
    );
    let result = branch(&f, &id);
    assert_eq!(result.result.chars().count(), MAX_RESULT_CHARS);
    assert!(result.result_truncated);
    assert!(result.result.starts_with("中👩‍💻文第二段🙂"));
}

#[test]
fn deltas_remain_in_memory_until_checkpoint_and_unrelated_events_unchanged() {
    let f = basic();
    let (id, run) = spawn(&f, "one");
    observe(
        &f,
        &run,
        "child-session",
        "session",
        json!("child-session"),
        1,
    );
    let emissions = f.emitter.0.lock().len();
    observe(
        &f,
        &run,
        "child-session",
        "delta",
        json!("unsaved stream"),
        2,
    );
    assert_eq!(f.emitter.0.lock().len(), emissions);
    let raw: String = f
        .manager
        .db
        .0
        .lock()
        .query_row(
            "SELECT record_json FROM leader_branches WHERE id=?1",
            [&id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(serde_json::from_str::<LeaderBranch>(&raw)
        .unwrap()
        .result
        .is_empty());
    f.manager.checkpoint().unwrap();
    let raw: String = f
        .manager
        .db
        .0
        .lock()
        .query_row(
            "SELECT record_json FROM leader_branches WHERE id=?1",
            [&id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<LeaderBranch>(&raw).unwrap().result,
        "unsaved stream"
    );
    let mut unrelated = event("unrelated", Some("ordinary"), "delta", json!("content"), 1);
    let before = unrelated.clone();
    f.manager.observe(&mut unrelated);
    assert_eq!(unrelated, before);
}

#[tokio::test]
async fn reclaim_walks_descendants_postorder_and_keeps_other_roots() {
    let deletions = Arc::new(Mutex::new(Vec::new()));
    let collected = deletions.clone();
    let f = fixture(Arc::new(move |_, _, session| {
        collected.lock().push(session.to_string());
        Ok(())
    }));
    let (id, run) = spawn(&f, "one");
    observe(
        &f,
        &run,
        "child-session",
        "session",
        json!("child-session"),
        1,
    );
    f.manager.processes.insert(run.clone(), reservation(&run));
    let child_caller = Caller {
        run_id: run.clone(),
        engine: "codex".into(),
        session_id: "child-session".into(),
        workspace_path: f.parent.workspace_path.clone(),
    };
    let child_parent = identity("codex", "child-session", &f.parent.workspace_path);
    let nested = args("nested");
    let Reservation::Start((nested_id, nested_run)) = f
        .manager
        .reserve_spawn(
            &child_caller,
            &child_parent,
            "manual",
            &nested,
            encoded(&nested).unwrap(),
            None,
            None,
        )
        .unwrap()
    else {
        panic!("expected start");
    };
    settle(&f, &nested_id, &nested_run, "grandchild-session");
    f.manager.processes.remove_reservation(&run);
    settle(&f, &id, &run, "child-session");
    let (other_id, other_run) = spawn(&f, "other");
    settle(&f, &other_id, &other_run, "other-session");
    let result = f.manager.reclaim(&f.parent, &id).await.unwrap();
    assert_eq!(result.state, "reclaimed");
    assert_eq!(
        *deletions.lock(),
        vec!["grandchild-session", "child-session"]
    );
    assert_eq!(branch(&f, &nested_id).state, "reclaimed");
    assert_eq!(branch(&f, &other_id).state, "completed");
    assert!(f.manager.inner.lock().leaders.contains_key(&key(&f.parent)));
    assert_eq!(f.manager.snapshot().unwrap().branches.len(), 1);
}

#[tokio::test]
async fn reclaimed_and_retired_continuation_events_keep_envelope_without_revival() {
    let f = basic();
    let (id, run) = spawn(&f, "one");
    settle(&f, &id, &run, "child-session");
    f.manager.reclaim(&f.parent, &id).await.unwrap();
    let mut late = event(
        &format!("{run}-c1"),
        Some("child-session"),
        "delta",
        json!("late"),
        50,
    );
    f.manager.observe(&mut late);
    assert_eq!(late["leader"]["reclaimed"], true);
    assert_eq!(late["leader"]["branchId"], id);
    assert_eq!(branch(&f, &id).state, "reclaimed");
    assert_eq!(branch(&f, &id).result, "");
    assert!(f
        .manager
        .prepare(
            "new-run",
            "codex",
            Some("child-session"),
            &f.parent.workspace_path,
            Some("manual")
        )
        .is_err());
}

#[tokio::test]
async fn deletion_failure_preserves_identity_and_allows_explicit_reclaim_retry() {
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let switch = fail.clone();
    let f = fixture(Arc::new(move |_, _, _| {
        if switch.load(Ordering::SeqCst) {
            Err("disk is unavailable".into())
        } else {
            Ok(())
        }
    }));
    let (id, run) = spawn(&f, "one");
    settle(&f, &id, &run, "child-session");
    assert!(f.manager.reclaim(&f.parent, &id).await.is_err());
    let failed = branch(&f, &id);
    assert_eq!(failed.session_id.as_deref(), Some("child-session"));
    assert_eq!(failed.state, "unknown");
    assert!(!f.manager.inner.lock().branches.get(&id).unwrap().stopping);
    assert!(ensure_unmanaged(&f.manager.db, "codex", "child-session").is_err());
    fail.store(false, Ordering::SeqCst);
    assert_eq!(
        f.manager.reclaim(&f.parent, &id).await.unwrap().state,
        "reclaimed"
    );
}

#[tokio::test(start_paused = true)]
async fn pending_launch_stop_timeout_releases_latch_for_retirement_and_retry() {
    let f = basic();
    let (id, run) = spawn(&f, "one");
    let manager = f.manager.clone();
    let parent = f.parent.clone();
    let branch_id = id.clone();
    let stop = tokio::spawn(async move { manager.stop(&parent, &branch_id).await });
    tokio::task::yield_now().await;
    tokio::time::advance(RETIRE_TIMEOUT + Duration::from_secs(1)).await;
    assert!(stop.await.unwrap().is_err());
    assert_eq!(branch(&f, &id).state, "unknown");
    assert!(!f.manager.inner.lock().branches.get(&id).unwrap().stopping);
    f.manager.finish(&run);
    assert_eq!(
        f.manager.stop(&f.parent, &id).await.unwrap().state,
        "stopped"
    );
    assert_eq!(
        f.manager.reclaim(&f.parent, &id).await.unwrap().state,
        "reclaimed"
    );
}

#[test]
fn ordinary_retirement_atomically_fences_new_runs_and_clears_on_drop() {
    let f = basic();
    f.manager.finish(&f.caller.run_id);
    f.manager.processes.remove_reservation(&f.caller.run_id);
    let guard = f
        .manager
        .begin_retirement("claude", "parent-session")
        .unwrap();
    assert!(f
        .manager
        .prepare(
            "new-parent",
            "claude",
            Some("parent-session"),
            &f.parent.workspace_path,
            Some("manual")
        )
        .is_err());
    assert!(f
        .manager
        .begin_retirement("claude", "parent-session")
        .is_err());
    drop(guard);
    assert!(f
        .manager
        .prepare(
            "new-parent",
            "claude",
            Some("parent-session"),
            &f.parent.workspace_path,
            Some("manual")
        )
        .is_ok());
}

#[test]
fn disabled_role_returns_empty_guidance_and_survives_restart() {
    let f = basic();
    {
        let mut inner = f.manager.inner.lock();
        inner.leaders.remove(&key(&f.parent));
        inner.disabled.insert(key(&f.parent));
    }
    f.manager
        .db
        .0
        .lock()
        .execute("UPDATE leader_roles SET enabled=0", [])
        .unwrap();
    assert_eq!(
        f.manager
            .prepare(
                "disabled-root",
                "claude",
                Some("parent-session"),
                &f.parent.workspace_path,
                Some("manual")
            )
            .unwrap(),
        Some(String::new())
    );
    assert_eq!(
        f.manager
            .prepare(
                "ordinary-root",
                "claude",
                Some("never-managed"),
                &f.parent.workspace_path,
                Some("manual")
            )
            .unwrap(),
        None
    );
    let recovered = LeaderManager::with_services(
        f.manager.db.clone(),
        Arc::new(crate::engine::ProcessRegistry::default()),
        f.emitter.clone(),
        Arc::new(|| 2_000_000),
        Arc::new(|_, _, _| Ok(())),
    )
    .unwrap();
    assert!(recovered.snapshot().unwrap().leaders.is_empty());
    assert_eq!(
        recovered
            .prepare(
                "disabled-root-after-restart",
                "claude",
                Some("parent-session"),
                &f.parent.workspace_path,
                Some("manual")
            )
            .unwrap(),
        Some(String::new())
    );
}

#[test]
fn unmanaged_guard_rejects_parent_with_children_and_child_even_when_idle() {
    let f = basic();
    let (id, run) = spawn(&f, "one");
    settle(&f, &id, &run, "child-session");
    assert!(ensure_unmanaged(&f.manager.db, "claude", "parent-session").is_err());
    assert!(ensure_unmanaged(&f.manager.db, "codex", "child-session").is_err());
    assert!(ensure_unmanaged(&f.manager.db, "claude", "unrelated-session").is_ok());
    assert!(f
        .manager
        .begin_retirement("claude", "parent-session")
        .is_err());
}

#[test]
fn overlapping_managed_gui_send_is_fenced_until_real_retirement() {
    let f = basic();
    let (id, run) = spawn(&f, "one");
    observe(
        &f,
        &run,
        "child-session",
        "session",
        json!("child-session"),
        1,
    );
    f.manager.processes.insert(run.clone(), reservation(&run));
    observe(&f, &run, "child-session", "done", json!({}), 2);
    assert!(f
        .manager
        .prepare(
            "overlap",
            "codex",
            Some("child-session"),
            &f.parent.workspace_path,
            Some("manual")
        )
        .is_err());
    f.manager.finish(&run);
    f.manager.processes.remove_reservation(&run);
    assert!(f
        .manager
        .prepare(
            "next-run",
            "codex",
            Some("child-session"),
            &f.parent.workspace_path,
            Some("manual")
        )
        .unwrap()
        .is_some());
    assert_eq!(branch(&f, &id).run_id.as_deref(), Some("next-run"));
}

#[test]
fn distinct_identical_assistant_messages_are_preserved_but_event_replay_is_ignored() {
    let f = basic();
    let (id, run) = spawn(&f, "one");
    observe(
        &f,
        &run,
        "child-session",
        "message",
        json!({"role":"assistant","text":"OK🙂"}),
        1,
    );
    observe(
        &f,
        &run,
        "child-session",
        "message",
        json!({"role":"assistant","text":"OK🙂"}),
        2,
    );
    observe(
        &f,
        &run,
        "child-session",
        "message",
        json!({"role":"assistant","text":"OK🙂"}),
        2,
    );
    assert_eq!(branch(&f, &id).result, "OK🙂OK🙂");
}

#[test]
fn forged_parent_sibling_and_saved_chat_bindings_do_not_grant_child_authority() {
    let f = basic();
    let mut same_engine = args("parent-collision");
    same_engine.engine = "claude".into();
    let Reservation::Start((id, run)) = f
        .manager
        .reserve_spawn(
            &f.caller,
            &f.parent,
            "manual",
            &same_engine,
            encoded(&same_engine).unwrap(),
            None,
            None,
        )
        .unwrap()
    else {
        panic!("expected start");
    };
    assert!(f
        .manager
        .check_binding(&f.manager.inner.lock(), &run, "claude", "parent-session")
        .is_err());
    let mut malicious = json!({"runId":run,"engine":"claude","sessionId":"parent-session","kind":"session","data":"parent-session","seq":1});
    f.manager.observe(&mut malicious);
    assert_eq!(malicious["leader"]["identityRejected"], true);
    assert!(f
        .manager
        .inner
        .lock()
        .runs
        .get(&run)
        .unwrap()
        .session_id
        .is_none());
    assert!(branch(&f, &id).session_id.is_none());
    f.manager.processes.insert(run.clone(), reservation(&run));
    let impersonation = Caller {
        run_id: run,
        engine: "claude".into(),
        session_id: "parent-session".into(),
        workspace_path: f.parent.workspace_path.clone(),
    };
    assert!(f
        .manager
        .authorize(&f.manager.inner.lock(), &impersonation)
        .is_err());
    let (sibling, sibling_run) = spawn(&f, "sibling");
    observe(
        &f,
        &sibling_run,
        "sibling-session",
        "session",
        json!("sibling-session"),
        1,
    );
    let (_other, other_run) = spawn(&f, "other");
    assert!(f
        .manager
        .check_binding(
            &f.manager.inner.lock(),
            &other_run,
            "codex",
            "sibling-session"
        )
        .is_err());
    let rejected = observe(
        &f,
        &other_run,
        "sibling-session",
        "session",
        json!("sibling-session"),
        1,
    );
    assert_eq!(rejected["leader"]["identityRejected"], true);
    assert_eq!(
        branch(&f, &sibling).session_id.as_deref(),
        Some("sibling-session")
    );
    let (_cached, cached_run) = spawn(&f, "cached");
    f.manager
        .db
        .0
        .lock()
        .execute(
            "INSERT INTO sessions VALUES('codex','existing-session','known-local-workspace')",
            [],
        )
        .unwrap();
    assert!(f
        .manager
        .check_binding(
            &f.manager.inner.lock(),
            &cached_run,
            "codex",
            "existing-session"
        )
        .is_err());
}

#[test]
fn tool_views_and_acknowledgements_fit_relay_budget_without_mutating_records() {
    let f = basic();
    for index in 0..9 {
        let (id, _run) = spawn(&f, &format!("branch-{index}"));
        let mut inner = f.manager.inner.lock();
        let record = inner.branches.get_mut(&id).unwrap();
        record.branch.task = "界".repeat(MAX_INPUT_CHARS);
        record.branch.result = "🙂".repeat(MAX_RESULT_CHARS);
        record.branch.error = Some("native failure ".repeat(100_000));
    }
    let inner = f.manager.inner.lock();
    let views = f.manager.views(&inner, &f.parent, None).unwrap();
    let bytes = serde_json::to_vec(&json!({"branches":views})).unwrap();
    assert!(bytes.len() < MAX_TOOL_RESPONSE_BYTES);
    assert_eq!(
        inner
            .branches
            .values()
            .next()
            .unwrap()
            .branch
            .task
            .chars()
            .count(),
        MAX_INPUT_CHARS
    );
    assert_eq!(
        inner
            .branches
            .values()
            .next()
            .unwrap()
            .branch
            .result
            .chars()
            .count(),
        MAX_RESULT_CHARS
    );
    drop(inner);
    let (id, run) = spawn(&f, "large-ack");
    {
        let mut inner = f.manager.inner.lock();
        let record = inner.branches.get_mut(&id).unwrap();
        record.branch.task = "\u{1}".repeat(MAX_INPUT_CHARS);
        record.branch.error = Some("x".repeat(2 * 1024 * 1024));
    }
    let reply = f
        .manager
        .acknowledge(
            &f.parent,
            "large-ack",
            &run,
            Ok(crate::engine::SendResult {
                run_id: run.clone(),
                session_id: None,
            }),
        )
        .unwrap();
    assert!(serde_json::to_vec(&reply).unwrap().len() < MAX_TOOL_RESPONSE_BYTES);
    assert_eq!(reply["branch"]["taskTruncated"], true);
    assert_eq!(reply["branch"]["errorTruncated"], true);
}

#[tokio::test]
async fn tombstone_checkpoint_failure_clears_reclaim_fences_and_preserves_identity() {
    let f = basic();
    let (id, run) = spawn(&f, "one");
    settle(&f, &id, &run, "child-session");
    f.manager
        .db
        .0
        .lock()
        .execute_batch(
            "CREATE TRIGGER reject_tombstone BEFORE UPDATE ON leader_branches
        WHEN NEW.state='reclaimed' BEGIN SELECT RAISE(ABORT,'checkpoint unavailable'); END;",
        )
        .unwrap();
    assert!(f.manager.reclaim(&f.parent, &id).await.is_err());
    assert_eq!(branch(&f, &id).state, "unknown");
    assert_eq!(branch(&f, &id).session_id.as_deref(), Some("child-session"));
    assert!(!f.manager.inner.lock().branches.get(&id).unwrap().stopping);
    f.manager
        .db
        .0
        .lock()
        .execute_batch("DROP TRIGGER reject_tombstone;")
        .unwrap();
    assert_eq!(
        f.manager.reclaim(&f.parent, &id).await.unwrap().state,
        "reclaimed"
    );
}
