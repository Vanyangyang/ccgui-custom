use super::*;

#[tokio::test]
async fn task_list_and_wait_return_structured_receipts_and_preserve_raw_history() {
    let f = basic();
    let (id, run) = spawn(&f, "long-completion");
    let body = format!("{}{}", "开头证据🚀".repeat(400), "最终结论🎯".repeat(150));
    observe(&f, &run, "long-child", "session", json!("long-child"), 1);
    observe(&f, &run, "long-child", "delta", json!(&body), 2);
    observe(&f, &run, "long-child", "done", json!({}), 3);
    f.manager.finish(&run);
    assert_eq!(f.manager.parent_wakeups().unwrap().len(), 1);
    let short = f.manager.list_response(&f.manager.inner.lock(), &f.parent).unwrap();
    assert!(short["branches"][0].get("result").is_none());
    assert!(short["branches"][0]["delegation"].get("result").is_none());
    assert!(short["branches"][0]["receipt"]["summary"].as_str().unwrap().len() <= 1024);
    assert_eq!(short["branches"][0]["returnBudget"]["truncated"], true);
    f.manager.consume_parent_wakeups(&f.parent, short["branches"].as_array().unwrap()).unwrap();
    assert!(f.manager.parent_wakeups().unwrap().is_empty(), "a delivered receipt consumes the notice");
    assert_eq!(branch(&f, &id).delegation.unwrap().result, body, "stored result must remain exact");
    let full = f.manager.list_response_with_options(&f.manager.inner.lock(), &f.parent, false, true).unwrap();
    let result = &full["branches"][0];
    assert_eq!(result["receipt"], short["branches"][0]["receipt"]);
    assert!(result["returnBudget"]["textBytes"].as_u64().unwrap() > short["branches"][0]["returnBudget"]["textBytes"].as_u64().unwrap());
    let waited = f.manager.wait_for_children(&f.caller, &f.parent, &WaitArgs {
        branch_ids: Some(vec![id.clone()]), timeout_seconds: Some(0), include_task: None,
    }).await.unwrap();
    assert_eq!(waited["branches"][0]["receipt"], result["receipt"]);
    assert!(f.manager.parent_wakeups().unwrap().is_empty());
    // A later human result is independent of the sealed managed assignment.
    {
        let mut inner = f.manager.inner.lock();
        let record = inner.branches.get_mut(&id).unwrap();
        record.branch.run_id = Some("human-followup".into());
        record.branch.result = "不同的人工续聊结果".repeat(100);
        f.manager.save(record).unwrap();
    }
    let followup = f.manager.list_response_with_options(&f.manager.inner.lock(), &f.parent, false, true).unwrap();
    assert_eq!(followup["branches"][0]["receipt"], result["receipt"]);
    assert_eq!(branch(&f, &id).result, "不同的人工续聊结果".repeat(100));
    assert_eq!(branch(&f, &id).delegation.unwrap().result, body);
}

fn completed() -> (Fixture, String, String) {
    let f = basic();
    let (id, run) = spawn(&f, "completion-assignment");
    settle(&f, &id, &run, "completion-child");
    (f, id, run)
}

#[tokio::test]
async fn parent_wakeup_receipt_reports_storage_truncation_without_relaying_long_history() {
    let f = basic();
    let (id, run) = spawn(&f, "bounded-completion");
    observe(&f, &run, "bounded-child", "session", json!("bounded-child"), 1);
    observe(&f, &run, "bounded-child", "delta", json!("x".repeat(MAX_RESULT_CHARS + 100)), 2);
    observe(&f, &run, "bounded-child", "done", json!({}), 3);
    f.manager.finish(&run);
    assert_eq!(f.manager.parent_wakeups().unwrap().len(), 1);
    let response = f.manager.wait_for_children(&f.caller, &f.parent, &WaitArgs {
        branch_ids: Some(vec![id]), timeout_seconds: Some(0), include_task: None,
    }).await.unwrap();
    let result = &response["branches"][0]["delegation"];
    assert_eq!(result["resultTruncated"], true, "stored result honestly reports its own limit");
    assert!(result.get("result").is_none());
    assert_eq!(response["branches"][0]["receipt"]["sourceTruncated"], true);
    assert!(f.manager.parent_wakeups().unwrap().is_empty());
}

#[test]
fn parent_wakeup_completion_is_durable_and_duplicate_events_do_not_requeue() {
    let (f, id, run) = completed();
    let notices = f.manager.parent_wakeups().unwrap();
    assert_eq!(notices.len(), 1);
    let notice = &notices[0];
    assert_eq!(notice.branch_id, id);
    assert_eq!(notice.parent, f.parent);
    assert_eq!(notice.child_run_id, run);
    assert!(f
        .manager
        .claim_parent_wakeup(&notice.id, "parent-resume")
        .unwrap());
    assert!(f
        .manager
        .claim_parent_wakeup(&notice.id, "parent-resume")
        .unwrap());
    assert!(!f
        .manager
        .claim_parent_wakeup(&notice.id, "other-resume")
        .unwrap());
    assert!(!f
        .manager
        .resolve_parent_wakeup(&notice.id, "wrong-run", "delivered")
        .unwrap());
    assert!(f
        .manager
        .resolve_parent_wakeup(&notice.id, "parent-resume", "delivered")
        .unwrap());
    observe(&f, &run, "completion-child", "done", json!({}), 3);
    assert!(f.manager.parent_wakeups().unwrap().is_empty());
    assert!(!f
        .manager
        .claim_parent_wakeup(&notice.id, "another-resume")
        .unwrap());
}

#[test]
fn parent_wakeup_concurrent_claims_have_one_execution_owner() {
    let (f, _, _) = completed();
    let notice = f.manager.parent_wakeups().unwrap().remove(0);
    let a = f.manager.clone();
    let b = a.clone();
    let id = notice.id.clone();
    let first = std::thread::spawn(move || a.claim_parent_wakeup(&id, "resume-a").unwrap());
    let second = std::thread::spawn(move || b.claim_parent_wakeup(&notice.id, "resume-b").unwrap());
    assert_eq!(
        usize::from(first.join().unwrap()) + usize::from(second.join().unwrap()),
        1
    );
}

#[test]
fn parent_wakeup_no_historical_backfill_or_manual_continuation_replay() {
    let (f, id, _) = completed();
    f.manager
        .db
        .0
        .lock()
        .execute(
            "DELETE FROM plugin_kv WHERE plugin_id='$ccgui-task-parent-wakeup'",
            [],
        )
        .unwrap();
    let mut inner = f.manager.inner.lock();
    let record = inner.branches.get_mut(&id).unwrap();
    record.branch.result = "manual later result".into();
    f.manager.save(record).unwrap();
    drop(inner);
    assert!(f.manager.parent_wakeups().unwrap().is_empty());
}

#[tokio::test]
async fn parent_wakeup_original_handoff_selector_consumes_successor_completion() {
    let (f, original, _, held) = handoff_fixture();
    let (next, run, _, _) = handoff(&f, &original, &held.request_id, "wake-handoff", "summary")
        .unwrap()
        .unwrap();
    settle(&f, &next.id, &run, "wake-successor");
    let pending = f.manager.parent_wakeups().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].branch_id, next.id);
    assert_eq!(pending[0].parent, f.parent);
    // GUI snapshot/view construction does not claim that the parent read it.
    let _ = f
        .manager
        .views(&f.manager.inner.lock(), &f.parent, None)
        .unwrap();
    assert_eq!(f.manager.parent_wakeups().unwrap().len(), 1);
    let response = f
        .manager
        .wait_for_children(
            &f.caller,
            &f.parent,
            &WaitArgs {
                branch_ids: Some(vec![original]),
                timeout_seconds: Some(0),
                include_task: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(response["branches"][0]["actualBranchId"], next.id);
    assert!(f.manager.parent_wakeups().unwrap().is_empty());
}

#[test]
fn parent_wakeup_explicit_new_assignment_cancels_the_old_notice() {
    let (f, id, _) = completed();
    let old = f.manager.parent_wakeups().unwrap().remove(0);
    let _ = held_send(&f, &id, "new-assignment");
    assert!(f.manager.parent_wakeups().unwrap().is_empty());
    assert!(!f
        .manager
        .claim_parent_wakeup(&old.id, "stale-resume")
        .unwrap());
}

#[test]
fn parent_wakeup_retry_is_pre_spawn_only_and_unknown_is_not_replayable() {
    let (f, _, _) = completed();
    let notice = f.manager.parent_wakeups().unwrap().remove(0);
    assert!(f
        .manager
        .claim_parent_wakeup(&notice.id, "attempt-one")
        .unwrap());
    assert!(f
        .manager
        .resolve_parent_wakeup(&notice.id, "attempt-one", "retry")
        .unwrap());
    assert!(f
        .manager
        .claim_parent_wakeup(&notice.id, "attempt-two")
        .unwrap());
    assert!(f
        .manager
        .resolve_parent_wakeup(&notice.id, "attempt-two", "unknown")
        .unwrap());
    assert!(!f
        .manager
        .claim_parent_wakeup(&notice.id, "attempt-three")
        .unwrap());
    assert_eq!(f.manager.parent_wakeups().unwrap()[0].state, "unknown");
}

#[test]
fn parent_wakeup_stop_can_cancel_before_a_claim() {
    let (f, _, _) = completed();
    let notice = f.manager.parent_wakeups().unwrap().remove(0);
    assert!(f
        .manager
        .resolve_parent_wakeup(&notice.id, "stop-before-send", "cancelled")
        .unwrap());
    assert!(!f
        .manager
        .claim_parent_wakeup(&notice.id, "after-stop",)
        .unwrap());
}

#[test]
fn parent_wakeup_does_not_retain_slots_for_deleted_branches() {
    let (f, id, _) = completed();
    f.manager.inner.lock().branches.remove(&id);
    f.manager
        .db
        .0
        .lock()
        .execute("DELETE FROM leader_branches WHERE id=?1", [&id])
        .unwrap();
    assert!(f.manager.parent_wakeups().unwrap().is_empty());
    let count: u64 = f
        .manager
        .db
        .0
        .lock()
        .query_row(
            "SELECT count(*) FROM plugin_kv WHERE plugin_id='$ccgui-task-parent-wakeup'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
#[cfg(windows)]
fn parent_wakeup_task_send_preserves_windows_parent_path_aliases() {
    let mut f = fixture_with_workspace(Arc::new(|_, _, _| Ok(())), "claude", "G:\\repo");
    let (id, run) = spawn(&f, "first-path-assignment");
    settle(&f, &id, &run, "alias-child");
    f.parent.workspace_path = "g:/repo".into();
    f.caller.workspace_path = "g:/repo".into();
    hot_send_cache(&f, &id);
    let args = SendArgs {
        branch_id: id.clone(),
        request_id: "alias-followup".into(),
        message: "followup".into(),
        images: vec![],
        delivery_mode: None,
    };
    let Reservation::Start((_, next_run)) = f
        .manager
        .reserve_send(
            &f.caller,
            &f.parent,
            "manual",
            &args,
            encoded(&args).unwrap(),
        )
        .unwrap()
    else {
        panic!("expected followup start");
    };
    settle(&f, &id, &next_run, "alias-child");
    let notices = f.manager.parent_wakeups().unwrap();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].request_id, "alias-followup");
    assert!(same_workspace(&notices[0].parent.workspace_path, "G:/repo"));
}

#[test]
fn parent_wakeup_cold_restart_retains_pending_and_fences_uncertain_starts() {
    let (f, _, _) = completed();
    let notice = f.manager.parent_wakeups().unwrap().remove(0);
    let (second, run) = spawn(&f, "second-completion");
    settle(&f, &second, &run, "second-completed-child");
    assert!(f
        .manager
        .claim_parent_wakeup(&notice.id, "unconfirmed-start")
        .unwrap());
    let restarted = LeaderManager::with_services(
        f.manager.db.clone(),
        Arc::new(crate::engine::ProcessRegistry::default()),
        Arc::new(FakeEmitter::default()),
        Arc::new(|| 1_000_000),
        Arc::new(|_, _, _| Ok(())),
    )
    .unwrap();
    let notices = restarted.parent_wakeups().unwrap();
    assert_eq!(notices.iter().filter(|n| n.state == "pending").count(), 1);
    assert_eq!(notices.iter().filter(|n| n.state == "unknown").count(), 1);
    assert!(!restarted
        .claim_parent_wakeup(&notice.id, "replayed-start")
        .unwrap());
}

#[test]
fn parent_wakeup_result_and_outbox_commit_or_rollback_together() {
    let f = basic();
    let (id, run) = spawn(&f, "atomic-completion");
    observe(
        &f,
        &run,
        "atomic-child",
        "session",
        json!("atomic-child"),
        1,
    );
    f.manager.db.0.lock().execute_batch("CREATE TRIGGER reject_completion_outbox BEFORE INSERT ON plugin_kv
        WHEN NEW.plugin_id='$ccgui-task-parent-wakeup' BEGIN SELECT RAISE(ABORT,'outbox write failed'); END;").unwrap();
    observe(&f, &run, "atomic-child", "done", json!({}), 2);
    assert!(f.manager.parent_wakeups().is_err());
    let persisted: String = f
        .manager
        .db
        .0
        .lock()
        .query_row(
            "SELECT state FROM leader_branches WHERE id=?1",
            [&id],
            |r| r.get(0),
        )
        .unwrap();
    assert_ne!(persisted, "completed");
    f.manager
        .db
        .0
        .lock()
        .execute_batch("DROP TRIGGER reject_completion_outbox")
        .unwrap();
    assert_eq!(f.manager.parent_wakeups().unwrap().len(), 1);
}

#[test]
fn parent_wakeup_legacy_row_without_reason_deserializes_as_completed() {
    let (f, id, run) = completed();
    let existing_id = f.manager.parent_wakeups().unwrap()[0].id.clone();
    let legacy = json!({
        "id": existing_id,
        "branchId": id,
        "parent": {
            "engine": f.parent.engine,
            "sessionId": f.parent.session_id,
            "workspacePath": f.parent.workspace_path,
        },
        "requestId": "completion-assignment",
        "childRunId": run,
        "state": "pending",
    });
    f.manager
        .db
        .0
        .lock()
        .execute(
            "INSERT OR REPLACE INTO plugin_kv(plugin_id, key, value) VALUES('$ccgui-task-parent-wakeup', ?1, ?2)",
            params![&id, legacy.to_string()],
        )
        .unwrap();
    let notices = f.manager.parent_wakeups().unwrap();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].id, existing_id);
    assert_eq!(notices[0].reason, None);
    assert_eq!(notices[0].effective_reason(), "completed");
}

#[tokio::test]
async fn parent_wakeup_persists_failed_stopped_and_waiting_question_without_colliding() {
    let f = basic();
    // 1. Failed child emits failed wakeup.
    let (fail_id, fail_run) = spawn(&f, "req-fail-wake");
    observe(&f, &fail_run, "fail-child", "session", json!("fail-child"), 1);
    observe(&f, &fail_run, "fail-child", "error", json!("boom"), 2);
    f.manager.finish(&fail_run);

    // 2. Stopped child emits stopped wakeup.
    let (stop_id, stop_run) = spawn(&f, "req-stop-wake");
    observe(&f, &stop_run, "stop-child", "session", json!("stop-child"), 1);
    let _ = f.manager.stop(&f.parent, &stop_id).await.unwrap();

    // 3. Running child asks non-approval question -> waiting_question wakeup;
    //    approval prompt -> NO wakeup; question_settled cancels waiting_question;
    //    subsequent completion persists completed wakeup with distinct key/id.
    let (q_id, q_run) = spawn(&f, "req-question-wake");
    observe(&f, &q_run, "q-child", "session", json!("q-child"), 1);
    observe(
        &f,
        &q_run,
        "q-child",
        "question",
        json!({
            "requestId": "q-approval",
            "input": { "codexApproval": { "kind": "command" } }
        }),
        2,
    );
    assert!(
        !f.manager
            .parent_wakeups()
            .unwrap()
            .iter()
            .any(|n| n.branch_id == q_id),
        "approval prompts must stay human-only and never emit parent wakeups"
    );
    observe(
        &f,
        &q_run,
        "q-child",
        "question_settled",
        json!({ "requestId": "q-approval" }),
        3,
    );
    observe(
        &f,
        &q_run,
        "q-child",
        "question",
        json!({
            "requestId": "q-1",
            "input": { "questions": [{ "question": "Which port?" }] }
        }),
        4,
    );
    let notices = f.manager.parent_wakeups().unwrap();
    assert!(notices.iter().any(|n| n.branch_id == fail_id && n.effective_reason() == "failed"));
    assert!(notices.iter().any(|n| n.branch_id == stop_id && n.effective_reason() == "stopped"));
    let q_notice = notices
        .iter()
        .find(|n| n.branch_id == q_id && n.effective_reason() == "waiting_question")
        .expect("expected waiting_question notice");
    assert_eq!(q_notice.question_request_id.as_deref(), Some("q-1"));
    let q_notice_id = q_notice.id.clone();

    // Settling q-1 cancels its waiting_question notice.
    observe(
        &f,
        &q_run,
        "q-child",
        "question_settled",
        json!({ "requestId": "q-1" }),
        5,
    );
    assert!(
        !f.manager
            .parent_wakeups()
            .unwrap()
            .iter()
            .any(|n| n.id == q_notice_id),
        "settled question must cancel waiting_question wakeup"
    );

    // Asking q-2, settling q-2, then completing emits a distinct completed wakeup.
    observe(
        &f,
        &q_run,
        "q-child",
        "question",
        json!({
            "requestId": "q-2",
            "input": { "questions": [{ "question": "Confirm schema?" }] }
        }),
        6,
    );
    observe(
        &f,
        &q_run,
        "q-child",
        "question_settled",
        json!({ "requestId": "q-2" }),
        7,
    );
    observe(&f, &q_run, "q-child", "done", json!({}), 8);
    f.manager.finish(&q_run);

    // 4. Terminal error while a question is still open cancels the waiting_question notice and emits failed.
    let (err_q_id, err_q_run) = spawn(&f, "req-err-q-wake");
    observe(&f, &err_q_run, "err-q-child", "session", json!("err-q-child"), 1);
    observe(
        &f,
        &err_q_run,
        "err-q-child",
        "question",
        json!({
            "requestId": "q-3",
            "input": { "questions": [{ "question": "Unanswered before error?" }] }
        }),
        2,
    );
    observe(&f, &err_q_run, "err-q-child", "error", json!("fatal"), 3);
    f.manager.finish(&err_q_run);

    let final_notices = f.manager.parent_wakeups().unwrap();
    let q_final: Vec<_> = final_notices
        .iter()
        .filter(|n| n.branch_id == q_id)
        .collect();
    assert_eq!(q_final.len(), 1);
    assert_eq!(q_final[0].effective_reason(), "completed");
    assert_ne!(q_final[0].id, q_notice_id);

    let err_q_final: Vec<_> = final_notices
        .iter()
        .filter(|n| n.branch_id == err_q_id)
        .collect();
    assert_eq!(err_q_final.len(), 1);
    assert_eq!(err_q_final[0].effective_reason(), "failed");

    // Full read via wait_for_children consumes failed, stopped, and completed wakeups.
    let _ = f
        .manager
        .wait_for_children(
            &f.caller,
            &f.parent,
            &WaitArgs {
                branch_ids: Some(vec![fail_id, stop_id, q_id, err_q_id]),
                timeout_seconds: Some(0),
                include_task: None,
            },
        )
        .await
        .unwrap();
    assert!(f.manager.parent_wakeups().unwrap().is_empty());
}

#[test]
fn parent_wakeup_batch_claim_is_atomic_and_single_owner_under_contention() {
    let f = basic();
    let (id1, run1) = spawn(&f, "cohort-a");
    let (id2, run2) = spawn(&f, "cohort-b");
    settle(&f, &id1, &run1, "cohort-child-a");
    settle(&f, &id2, &run2, "cohort-child-b");
    let notices = f.manager.parent_wakeups().unwrap();
    assert_eq!(notices.len(), 2);
    let ids: Vec<String> = notices.iter().map(|n| n.id.clone()).collect();

    let a = f.manager.clone();
    let b = a.clone();
    let ids_a = ids.clone();
    let ids_b = ids.clone();
    let t1 = std::thread::spawn(move || a.claim_parent_wakeups_batch(&ids_a, "batch-a").unwrap());
    let t2 = std::thread::spawn(move || b.claim_parent_wakeups_batch(&ids_b, "batch-b").unwrap());
    let claimed_a = t1.join().unwrap();
    let claimed_b = t2.join().unwrap();
    assert_eq!(claimed_a.len() + claimed_b.len(), 2);
    assert!(
        claimed_a.is_empty() || claimed_b.is_empty(),
        "atomic batch claim must grant all notices in one transaction to a single winner"
    );
    let winner_run = if !claimed_a.is_empty() { "batch-a" } else { "batch-b" };
    let resolved = f
        .manager
        .resolve_parent_wakeups_batch(&ids, winner_run, "delivered")
        .unwrap();
    assert_eq!(resolved.len(), 2);
    assert!(f.manager.parent_wakeups().unwrap().is_empty());
}

#[test]
fn parent_wakeup_stopped_notice_is_held_not_cancelled_while_stop_is_in_flight() {
    let f = basic();
    let (id, run) = spawn(&f, "mid-stop-child");
    observe(&f, &run, "mid-stop-session", "session", json!("mid-stop-session"), 1);
    {
        let mut inner = f.manager.inner.lock();
        inner.branches.get_mut(&id).unwrap().stopping = true;
    }
    // Simulated finish() during stop() persists the stopped wakeup while stopping=true.
    f.manager.finish(&run);
    // Polling parent_wakeups while stopping=true must retain (hold, not cancel) the notice,
    // and disallow claiming until stopping clears.
    let held = f.manager.parent_wakeups().unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].effective_reason(), "stopped");
    assert!(!f.manager.claim_parent_wakeup(&held[0].id, "too-early").unwrap());
    {
        let mut inner = f.manager.inner.lock();
        inner.branches.get_mut(&id).unwrap().stopping = false;
    }
    let notices = f.manager.parent_wakeups().unwrap();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].branch_id, id);
    assert_eq!(notices[0].effective_reason(), "stopped");
    assert!(f.manager.claim_parent_wakeup(&notices[0].id, "now-ready").unwrap());
}

fn mk_spawn_args(request_id: &str, workspace_path: Option<String>) -> SpawnArgs {
    SpawnArgs {
        workspace_path,
        request_id: request_id.into(),
        engine: "claude".into(),
        title: format!("Task {request_id}"),
        task: format!("Work for {request_id}"),
        images: Vec::new(),
        model: None,
        effort: None,
        ttl_seconds: None,
        service_tier: None,
    }
}

fn observe_for(
    f: &Fixture,
    engine: &str,
    run: &str,
    session: &str,
    kind: &str,
    data: Value,
    seq: u64,
) {
    let mut e = event(run, Some(session), kind, data, seq);
    e["engine"] = json!(engine);
    f.manager.observe(&mut e);
}

#[test]
fn recursive_delegation_waits_for_children_and_delivers_final_result_to_root() {
    let root_ws = std::env::temp_dir().join(format!("ccgui-r1-root-{}", uuid::Uuid::new_v4()));
    let child_ws = std::env::temp_dir().join(format!("ccgui-r1-child-{}", uuid::Uuid::new_v4()));
    let grand_ws = std::env::temp_dir().join(format!("ccgui-r1-grand-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root_ws).unwrap();
    std::fs::create_dir_all(&child_ws).unwrap();
    std::fs::create_dir_all(&grand_ws).unwrap();
    let root_ws_str = root_ws.to_string_lossy().to_string();
    let child_ws_str = child_ws.to_string_lossy().to_string();
    let grand_ws_str = grand_ws.to_string_lossy().to_string();

    let f = fixture_with_workspace(Arc::new(|_, _, _| Ok(())), "claude", &root_ws_str);
    {
        let conn = f.manager.db.0.lock();
        conn.execute(
            "INSERT INTO workspaces(id,path,meta) VALUES('w-root',?1,NULL),('w-child',?2,NULL),('w-grand',?3,NULL)",
            params![&root_ws_str, &child_ws_str, &grand_ws_str],
        )
        .unwrap();
    }

    // 1. Main spawns 协1 in child_ws.
    let c1_args = mk_spawn_args("req-c1", Some(child_ws_str.clone()));
    let Reservation::Start((c1_id, c1_run1)) = f
        .manager
        .reserve_spawn(
            &f.caller,
            &f.parent,
            "auto",
            &c1_args,
            encoded(&c1_args).unwrap(),
            None,
            None,
        )
        .unwrap()
    else {
        panic!("expected start for c1");
    };
    f.manager
        .acknowledge(
            &f.parent,
            "req-c1",
            &c1_run1,
            Ok(crate::engine::SendResult {
                run_id: c1_run1.clone(),
                session_id: Some("c1-session".into()),
            }),
        )
        .unwrap();
    f.manager
        .processes
        .0
        .lock()
        .unwrap()
        .insert(c1_run1.clone(), reservation(&c1_run1));
    observe_for(&f, "claude", &c1_run1, "c1-session", "session", json!("c1-session"), 1);

    // 2. 协1 spawns 协2 in grand_ws.
    let c1_caller = Caller {
        run_id: c1_run1.clone(),
        engine: "claude".into(),
        session_id: "c1-session".into(),
        workspace_path: child_ws_str.clone(),
    };
    let c1_parent = identity("claude", "c1-session", &child_ws_str);
    let c2_args = mk_spawn_args("req-c2", Some(grand_ws_str.clone()));
    let Reservation::Start((c2_id, c2_run)) = f
        .manager
        .reserve_spawn(
            &c1_caller,
            &c1_parent,
            "auto",
            &c2_args,
            encoded(&c2_args).unwrap(),
            None,
            None,
        )
        .unwrap()
    else {
        panic!("expected start for c2");
    };
    f.manager
        .acknowledge(
            &c1_parent,
            "req-c2",
            &c2_run,
            Ok(crate::engine::SendResult {
                run_id: c2_run.clone(),
                session_id: Some("c2-session".into()),
            }),
        )
        .unwrap();
    observe_for(&f, "claude", &c2_run, "c2-session", "session", json!("c2-session"), 1);

    // 3. 协1 ends Turn 1 ("done") and exits process while 协2 is still running.
    observe_for(
        &f,
        "claude",
        &c1_run1,
        "c1-session",
        "message",
        json!({"role":"assistant","text":"Spawned c2, waiting for result"}),
        2,
    );
    observe_for(&f, "claude", &c1_run1, "c1-session", "done", json!({}), 3);
    f.manager.processes.0.lock().unwrap().remove(&c1_run1);
    f.manager.finish(&c1_run1);

    // Assert R1a: 协1 MUST remain running (awaiting_children=true), NOT completed/unknown,
    // and MUST NOT prematurely emit any completion wakeup to Main.
    let c1_after_turn1 = branch(&f, &c1_id);
    assert_eq!(c1_after_turn1.state, "running");
    assert_eq!(
        c1_after_turn1.delegation.as_ref().unwrap().state,
        "running"
    );
    assert!(f.manager.inner.lock().branches[&c1_id].awaiting_children);
    assert!(
        f.manager.parent_wakeups().unwrap().is_empty(),
        "Main must not receive a premature completion wakeup while 协2 is still running"
    );

    // 4. 协2 completes -> creates a ready ParentWakeup targeting 协1.
    observe_for(
        &f,
        "claude",
        &c2_run,
        "c2-session",
        "message",
        json!({"role":"assistant","text":"{\"summary\":\"grandchild done\",\"artifacts\":[],\"evidence\":[],\"acceptance\":\"ok\",\"unresolved\":\"\"}"}),
        2,
    );
    observe_for(&f, "claude", &c2_run, "c2-session", "done", json!({}), 3);
    f.manager.finish(&c2_run);

    let c2_notices = f.manager.parent_wakeups().unwrap();
    assert_eq!(c2_notices.len(), 1);
    assert_eq!(c2_notices[0].branch_id, c2_id);
    assert_eq!(c2_notices[0].parent, c1_parent);

    // 5. Assert R1b: backend prepare_managed_parent_wakeup claims 协2's notice for unopened 协1.
    let c1_run2 = "c1-wakeup-run-2".to_string();
    let plan = f
        .manager
        .prepare_managed_parent_wakeup(&[c2_notices[0].id.clone()], &c1_run2, "wake 协1")
        .unwrap();
    let parent_wakeup::ManagedWakeupPlan::Launch {
        claimed_ids,
        branch: launch_branch,
        ..
    } = plan
    else {
        panic!("expected ManagedWakeupPlan::Launch for idle awaiting_children branch");
    };
    assert_eq!(claimed_ids, vec![c2_notices[0].id.clone()]);
    assert_eq!(launch_branch.id, c1_id);

    // 6. Assert R1c: 协1 resumes on c1_run2 via prepare(), clears awaiting_children,
    // transfers delegation.run_id -> c1_run2, delivers final synthesis, and wakes Main!
    let _ = f
        .manager
        .prepare(
            &c1_run2,
            "claude",
            Some("c1-session"),
            &child_ws_str,
            Some("auto"),
        )
        .unwrap();
    f.manager
        .resolve_parent_wakeups_batch(&claimed_ids, &c1_run2, "delivered")
        .unwrap();
    assert!(!f.manager.inner.lock().branches[&c1_id].awaiting_children);
    assert_eq!(
        branch(&f, &c1_id)
            .delegation
            .as_ref()
            .unwrap()
            .run_id
            .as_deref(),
        Some(c1_run2.as_str())
    );
    observe_for(
        &f,
        "claude",
        &c1_run2,
        "c1-session",
        "message",
        json!({"role":"assistant","text":"FINAL SYNTHESIS FROM C1 + C2"}),
        1,
    );
    observe_for(&f, "claude", &c1_run2, "c1-session", "done", json!({}), 2);
    f.manager.finish(&c1_run2);

    let c1_final = branch(&f, &c1_id);
    assert_eq!(c1_final.state, "completed");
    assert_eq!(c1_final.delegation.as_ref().unwrap().state, "completed");
    assert_eq!(
        c1_final.delegation.as_ref().unwrap().result,
        "FINAL SYNTHESIS FROM C1 + C2"
    );

    let main_notices = f.manager.parent_wakeups().unwrap();
    assert_eq!(main_notices.len(), 1);
    assert_eq!(main_notices[0].branch_id, c1_id);
    assert_eq!(main_notices[0].parent, f.parent);
    assert_eq!(main_notices[0].child_run_id, c1_run2);

    let _ = std::fs::remove_dir_all(root_ws);
    let _ = std::fs::remove_dir_all(child_ws);
    let _ = std::fs::remove_dir_all(grand_ws);
}

#[test]
fn recursive_delegation_enforces_max_depth_and_blocks_cross_workspace_cycles() {
    let ws_a = std::env::temp_dir().join(format!("ccgui-cycle-a-{}", uuid::Uuid::new_v4()));
    let ws_b = std::env::temp_dir().join(format!("ccgui-cycle-b-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&ws_a).unwrap();
    std::fs::create_dir_all(&ws_b).unwrap();
    let ws_a_str = ws_a.to_string_lossy().to_string();
    let ws_b_str = ws_b.to_string_lossy().to_string();

    let f = fixture_with_workspace(Arc::new(|_, _, _| Ok(())), "claude", &ws_a_str);
    f.manager
        .db
        .0
        .lock()
        .execute(
            "INSERT INTO workspaces(id,path,meta) VALUES('w-cycle-a',?1,NULL),('w-cycle-b',?2,NULL)",
            params![&ws_a_str, &ws_b_str],
        )
        .unwrap();

    // Main(A) -> C1(B) succeeds.
    let b_args = mk_spawn_args("req-to-b", Some(ws_b_str.clone()));
    let Reservation::Start((_b_id, b_run)) = f
        .manager
        .reserve_spawn(
            &f.caller,
            &f.parent,
            "auto",
            &b_args,
            encoded(&b_args).unwrap(),
            None,
            None,
        )
        .unwrap()
    else {
        panic!("expected start");
    };
    f.manager
        .acknowledge(
            &f.parent,
            "req-to-b",
            &b_run,
            Ok(crate::engine::SendResult {
                run_id: b_run.clone(),
                session_id: Some("session-b".into()),
            }),
        )
        .unwrap();
    f.manager
        .processes
        .0
        .lock()
        .unwrap()
        .insert(b_run.clone(), reservation(&b_run));

    // C1(B) -> C2(A) is rejected as a cross-workspace cycle!
    let b_caller = Caller {
        run_id: b_run.clone(),
        engine: "claude".into(),
        session_id: "session-b".into(),
        workspace_path: ws_b_str.clone(),
    };
    let b_parent = identity("claude", "session-b", &ws_b_str);
    let back_to_a = mk_spawn_args("req-back-a", Some(ws_a_str.clone()));
    let cycle_err = match f.manager.reserve_spawn(
        &b_caller,
        &b_parent,
        "auto",
        &back_to_a,
        encoded(&back_to_a).unwrap(),
        None,
        None,
    ) {
        Err(err) => err,
        Ok(_) => panic!("expected cycle rejection"),
    };
    assert!(cycle_err.contains("Cross-workspace delegation cycle"));

    // Same-workspace parallel chain (B -> B -> ...) is allowed up to MAX_DELEGATION_DEPTH,
    // then rejected cleanly once depth reaches MAX_DELEGATION_DEPTH.
    let mut cur_caller = b_caller;
    let mut cur_parent = b_parent;
    for level in 2..=MAX_DELEGATION_DEPTH {
        let req_id = format!("req-depth-{level}");
        let args = mk_spawn_args(&req_id, None);
        let Reservation::Start((_, run)) = f
            .manager
            .reserve_spawn(
                &cur_caller,
                &cur_parent,
                "auto",
                &args,
                encoded(&args).unwrap(),
                None,
                None,
            )
            .unwrap()
        else {
            panic!("expected start at depth {level}");
        };
        let sid = format!("session-depth-{level}");
        f.manager
            .acknowledge(
                &cur_parent,
                &req_id,
                &run,
                Ok(crate::engine::SendResult {
                    run_id: run.clone(),
                    session_id: Some(sid.clone()),
                }),
            )
            .unwrap();
        f.manager
            .processes
            .0
            .lock()
            .unwrap()
            .insert(run.clone(), reservation(&run));
        cur_caller = Caller {
            run_id: run,
            engine: "claude".into(),
            session_id: sid.clone(),
            workspace_path: ws_b_str.clone(),
        };
        cur_parent = identity("claude", &sid, &ws_b_str);
    }
    let overflow_args = mk_spawn_args("req-depth-overflow", None);
    let depth_err = match f.manager.reserve_spawn(
        &cur_caller,
        &cur_parent,
        "auto",
        &overflow_args,
        encoded(&overflow_args).unwrap(),
        None,
        None,
    ) {
        Err(err) => err,
        Ok(_) => panic!("expected max depth rejection"),
    };
    assert!(depth_err.contains("Maximum collaboration delegation depth"));

    let _ = std::fs::remove_dir_all(ws_a);
    let _ = std::fs::remove_dir_all(ws_b);
}
