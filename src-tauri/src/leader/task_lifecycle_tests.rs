use super::*;

fn local(f: &Fixture) {
    f.manager
        .db
        .0
        .lock()
        .execute(
            "INSERT INTO workspaces(id,path) VALUES('lifecycle',?1)",
            [&f.parent.workspace_path],
        )
        .unwrap();
    save_group_session(f, &f.parent, "fixture", "");
}

#[test]
fn task_lifecycle_requires_saved_directory_spelling_not_a_lowercase_comparison_key() {
    let f = basic();
    let source = identity("codex", "case-native-source", "C:/Projects/ExampleProject");
    f.manager.db.0.lock().execute("INSERT INTO workspaces(id,path) VALUES('mixed-case',?1)", [&source.workspace_path]).unwrap();
    save_group_session(&f, &source, "case fixture", "");
    let lowered = identity(&source.engine, &source.session_id, &source.workspace_path.to_lowercase());
    let error = f.manager.session_lifecycle(&lowered).err().expect("comparison key must not replace native path");
    assert_eq!(error, "Task lifecycle workspace is missing or ambiguous");
    let observed = f.manager.session_lifecycle(&source).unwrap();
    assert!(!observed.archived && observed.idle);
}

#[test]
fn task_lifecycle_archive_is_readonly_and_survives_cold_manager() {
    let f = basic();
    local(&f);
    let (child, run) = spawn(&f, "archived-child");
    settle(&f, &child, &run, "archived-native-child");
    save_group_session(
        &f,
        &identity("codex", "archived-native-child", &f.parent.workspace_path),
        "child",
        "",
    );
    idle_group_root(&f);
    assert!(f.manager.session_lifecycle(&f.parent).unwrap().idle);
    let group = f.manager.archive_group(&f.parent).unwrap();
    let result = f.manager.session_lifecycle(&f.parent).unwrap();
    assert!(result.archived && result.idle);
    assert_eq!(
        f.manager.inner.lock().archived_groups.get(&key(&f.parent)),
        Some(&group)
    );
    let cold = LeaderManager::new(
        f.manager.db.clone(),
        Arc::new(crate::engine::ProcessRegistry::default()),
        f.emitter.clone(),
    )
    .unwrap();
    let result = cold.session_lifecycle(&f.parent).unwrap();
    assert!(result.archived && result.idle);
    assert_eq!(
        f.manager
            .db
            .0
            .lock()
            .query_row("SELECT COUNT(*) FROM session_archives", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        2
    );
}

#[test]
fn task_lifecycle_checks_reservations_pending_bindings_isolated_launch_and_retirement() {
    let f = basic();
    local(&f);
    assert!(!f.manager.session_lifecycle(&f.parent).unwrap().idle); // pid 0 still owns a launch
    idle_group_root(&f);
    f.manager.inner.lock().pending_bindings.insert(
        "binding".into(),
        (f.parent.engine.clone(), f.parent.session_id.clone()),
    );
    assert!(!f.manager.session_lifecycle(&f.parent).unwrap().idle);
    f.manager.inner.lock().pending_bindings.clear();
    {
        let mut inner = f.manager.inner.lock();
        let run = inner.runs.get_mut(&f.caller.run_id).unwrap();
        run.session_id = None;
        run.isolated_resume_session = Some(f.parent.session_id.clone());
        run.retired = false;
        run.launch_pending = true;
    }
    assert!(!f.manager.session_lifecycle(&f.parent).unwrap().idle);
    f.manager.finish(&f.caller.run_id);
    f.manager
        .inner
        .lock()
        .retiring
        .insert((f.parent.engine.clone(), f.parent.session_id.clone()));
    assert!(!f.manager.session_lifecycle(&f.parent).unwrap().idle);
    f.manager.inner.lock().retiring.clear();
    f.manager
        .processes
        .insert(f.parent.session_id.clone(), reservation("virtual-run"));
    assert!(!f.manager.session_lifecycle(&f.parent).unwrap().idle);
}

#[test]
fn task_lifecycle_rechecks_late_children_and_refuses_unknown_children() {
    let f = basic();
    local(&f);
    let (id, run) = spawn(&f, "lifecycle-child");
    idle_group_root(&f);
    assert!(!f.manager.session_lifecycle(&f.parent).unwrap().idle);
    settle(&f, &id, &run, "lifecycle-native-child");
    f.manager.processes.remove_run_if_pid(&run, 0);
    assert!(f.manager.session_lifecycle(&f.parent).unwrap().idle);
    f.manager
        .inner
        .lock()
        .branches
        .get_mut(&id)
        .unwrap()
        .branch
        .state = "unknown".into();
    assert!(!f.manager.session_lifecycle(&f.parent).unwrap().idle);
}

#[test]
fn task_lifecycle_rejects_missing_remote_and_conflicting_source_identity() {
    for case in [
        "missing",
        "saved-workspace",
        "archive-workspace",
        "archive-engine",
        "remote",
        "remote-workspace",
        "duplicate-workspace",
    ] {
        let f = basic();
        local(&f);
        idle_group_root(&f);
        let conn = f.manager.db.0.lock();
        match case {
            "missing" => {
                conn.execute("DELETE FROM sessions", []).unwrap();
            }
            "saved-workspace" => {
                conn.execute("UPDATE sessions SET workspace_path='elsewhere'", [])
                    .unwrap();
            }
            "remote-workspace" => {
                conn.execute("UPDATE workspaces SET meta='{\"wsl\":{}}'", [])
                    .unwrap();
            }
            "duplicate-workspace" => {
                conn.execute(
                    "INSERT INTO workspaces(id,path) VALUES('duplicate',?1)",
                    [&f.parent.workspace_path],
                )
                .unwrap();
            }
            _ => {
                let snapshot = json!({"engine":if case == "archive-engine" {"agy"} else {"claude"}, "sessionId":f.parent.session_id,
                    "workspacePath":f.parent.workspace_path, "remote":case == "remote"});
                conn.execute("INSERT INTO session_archives(engine,session_id,workspace_path,snapshot_json) VALUES(?1,?2,?3,?4)",
                    params![f.parent.engine, f.parent.session_id, if case == "archive-workspace" {"elsewhere"} else {&f.parent.workspace_path}, snapshot.to_string()]).unwrap();
            }
        }
        drop(conn);
        assert!(f.manager.session_lifecycle(&f.parent).is_err(), "{case}");
    }
}

#[test]
fn task_lifecycle_registry_failure_is_not_idle_evidence() {
    let f = basic();
    local(&f);
    idle_group_root(&f);
    let processes = f.manager.processes.clone();
    let _ = std::thread::spawn(move || {
        let _guard = processes.0.lock().unwrap();
        panic!("fixture poisoned registry");
    })
    .join();
    assert!(f.manager.session_lifecycle(&f.parent).is_err());
}

#[test]
fn terminal_branches_never_report_expired_after_deadline() {
    let f = basic();
    let (done_id, done_run) = spawn(&f, "req-done");
    let (fail_id, fail_run) = spawn(&f, "req-fail");
    let (live_id, _live_run) = spawn(&f, "req-live");

    observe(&f, &done_run, "sess-done", "session", json!("sess-done"), 1);
    observe(&f, &done_run, "sess-done", "done", json!({}), 2);
    observe(&f, &fail_run, "sess-fail", "session", json!("sess-fail"), 1);
    observe(&f, &fail_run, "sess-fail", "error", json!("boom"), 2);

    // Advance well past default TTL (1800s/3600s) and run checkpoint + reload.
    f.clock.store(10_000_000, Ordering::SeqCst);
    f.manager.checkpoint().unwrap();

    let snap = f.manager.snapshot().unwrap();
    let by_id = |id: &str| snap.branches.iter().find(|b| b.id == id).unwrap();
    assert!(!by_id(&done_id).expired, "completed branch must not be expired");
    assert!(!by_id(&fail_id).expired, "failed branch must not be expired");
    assert!(by_id(&live_id).expired, "active branch past deadline must be expired");
}

#[tokio::test]
async fn task_wait_reports_structured_next_and_escalates_consecutive_timeouts() {
    let f = basic();
    let (id, run) = spawn(&f, "wait-streak-child");
    observe(&f, &run, "streak-session", "session", json!("streak-session"), 1);

    let first = f
        .manager
        .wait_for_children(
            &f.caller,
            &f.parent,
            &WaitArgs {
                branch_ids: Some(vec![id.clone()]),
                timeout_seconds: Some(0),
                include_task: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(first["timedOut"], true);
    assert_eq!(first["next"], "end_turn_for_wakeup");
    assert_eq!(first["waitHint"], TASK_WAIT_ACTIVE_HINT);
    assert!(first.get("consecutiveTimeouts").is_none());

    let second = f
        .manager
        .wait_for_children(
            &f.caller,
            &f.parent,
            &WaitArgs {
                branch_ids: Some(vec![id.clone()]),
                timeout_seconds: Some(0),
                include_task: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(second["timedOut"], true);
    assert_eq!(second["next"], "end_turn_for_wakeup");
    assert_eq!(second["consecutiveTimeouts"], 2);
    assert_eq!(second["waitHint"], TASK_WAIT_ESCALATED_HINT);

    // Waiting on user input returns await_user_input and resets timeout streak.
    observe(
        &f,
        &run,
        "streak-session",
        "question",
        json!({ "requestId": "q-wait", "input": { "questions": [{ "question": "Pick A or B" }] } }),
        2,
    );
    let waiting = f
        .manager
        .wait_for_children(
            &f.caller,
            &f.parent,
            &WaitArgs {
                branch_ids: Some(vec![id.clone()]),
                timeout_seconds: Some(0),
                include_task: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(waiting["timedOut"], false);
    assert_eq!(waiting["next"], "await_user_input");
    assert!(
        !f.manager
            .inner
            .lock()
            .wait_timeout_streaks
            .contains_key(&f.caller.run_id)
    );

    // Settling the question and completing returns consume_results.
    observe(
        &f,
        &run,
        "streak-session",
        "question_settled",
        json!({ "requestId": "q-wait" }),
        3,
    );
    observe(&f, &run, "streak-session", "done", json!({}), 4);
    f.manager.finish(&run);
    let done = f
        .manager
        .wait_for_children(
            &f.caller,
            &f.parent,
            &WaitArgs {
                branch_ids: Some(vec![id]),
                timeout_seconds: Some(0),
                include_task: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(done["next"], "consume_results");
}

#[tokio::test]
async fn task_send_delivery_modes_queue_handoff_stop_and_cold_cache_gate() {
    let f = basic();
    let (id, run) = spawn(&f, "busy-queue-child");
    f.manager.processes.insert(run.clone(), reservation(&run));
    observe(&f, &run, "queue-session", "session", json!("queue-session"), 1);

    // reject_if_busy fails on running child.
    let reject_args = SendArgs {
        branch_id: id.clone(),
        request_id: "req-reject".into(),
        message: "Must reject".into(),
        images: Vec::new(),
        delivery_mode: Some(SendDeliveryMode::RejectIfBusy),
    };
    assert!(f
        .manager
        .prepare_send_action(
            &f.caller,
            &f.parent,
            "manual",
            &reject_args,
            encoded(&reject_args).unwrap(),
        )
        .is_err());

    // Default delivery_mode (None -> Queue) durably enqueues up to MAX_QUEUED_SENDS and is idempotent.
    let q1 = SendArgs {
        branch_id: id.clone(),
        request_id: "req-q1".into(),
        message: "Follow-up 1".into(),
        images: Vec::new(),
        delivery_mode: None,
    };
    let SendAction::Replay(res1) = f
        .manager
        .prepare_send_action(&f.caller, &f.parent, "manual", &q1, encoded(&q1).unwrap())
        .unwrap()
    else {
        panic!("expected queued replay response");
    };
    assert_eq!(res1["status"], "queued");
    assert_eq!(res1["deliveryApplied"], "queued");
    assert_eq!(res1["queuePosition"], 1);
    assert_eq!(res1["next"], "end_turn_for_wakeup");

    // Replay with identical request_id does not duplicate queue entry.
    let SendAction::Replay(res1_dup) = f
        .manager
        .prepare_send_action(&f.caller, &f.parent, "manual", &q1, encoded(&q1).unwrap())
        .unwrap()
    else {
        panic!("expected idempotent queued replay");
    };
    assert_eq!(res1_dup["queuePosition"], 1);
    assert_eq!(branch(&f, &id).queued_sends.len(), 1);

    // Views strip raw queuedSends and expose queuedSendCount.
    let list = f
        .manager
        .list_response(&f.manager.inner.lock(), &f.parent)
        .unwrap();
    let view = &list["branches"][0];
    assert!(view.get("queuedSends").is_none());
    assert_eq!(view["queuedSendCount"], 1);

    // Fill remaining 3 slots (total MAX_QUEUED_SENDS = 4), 5th fails.
    for i in 2..=MAX_QUEUED_SENDS {
        let q = SendArgs {
            branch_id: id.clone(),
            request_id: format!("req-q{i}"),
            message: format!("Follow-up {i}"),
            images: Vec::new(),
            delivery_mode: Some(SendDeliveryMode::Queue),
        };
        assert!(matches!(
            f.manager
                .prepare_send_action(&f.caller, &f.parent, "manual", &q, encoded(&q).unwrap())
                .unwrap(),
            SendAction::Replay(_)
        ));
    }
    let overflow = SendArgs {
        branch_id: id.clone(),
        request_id: "req-overflow".into(),
        message: "Overflow".into(),
        images: Vec::new(),
        delivery_mode: Some(SendDeliveryMode::Queue),
    };
    assert!(f
        .manager
        .prepare_send_action(
            &f.caller,
            &f.parent,
            "manual",
            &overflow,
            encoded(&overflow).unwrap(),
        )
        .is_err());

    // Completing the active turn with queued sends suppresses intermediate completed wakeup.
    observe(&f, &run, "queue-session", "done", json!({}), 2);
    f.manager.finish(&run);
    f.manager.processes.remove_run_if_pid(&run, 0);
    assert!(
        f.manager.parent_wakeups().unwrap().is_empty(),
        "intermediate completion must not wake parent while queued_sends remain"
    );

    // Dequeueing req-q1 on a cold cache MUST hold in awaiting_cost_approval (never bypass cost gate).
    assert!(f.manager.dequeue_next_send(&id).unwrap().is_none());
    let held_branch = branch(&f, &id);
    assert_eq!(held_branch.state, "awaiting_cost_approval");
    assert_eq!(held_branch.queued_sends.len(), MAX_QUEUED_SENDS - 1);
    assert_eq!(
        held_branch.cost_approval.as_ref().unwrap().request_id,
        "req-q1"
    );

    // Handoff migrates remaining queued_sends and queued Requests atomically to successor.
    let (successor, succ_run, _, _) =
        handoff(&f, &id, "req-q1", "handoff-queue", "summary")
            .unwrap()
            .unwrap();
    assert!(branch(&f, &id).queued_sends.is_empty());
    assert_eq!(branch(&f, &successor.id).queued_sends.len(), MAX_QUEUED_SENDS - 1);
    assert_eq!(
        f.manager.inner.lock().requests[&(key(&f.parent), "req-q2".into())].branch_id,
        successor.id
    );

    // task_stop cancels remaining unstarted queued_sends so the child never auto-restarts.
    observe(&f, &succ_run, "succ-session", "session", json!("succ-session"), 1);
    let stopped = f.manager.stop(&f.parent, &successor.id).await.unwrap();
    assert_eq!(stopped.state, "stopped");
    assert!(stopped.queued_sends.is_empty());
    assert_eq!(
        f.manager.inner.lock().requests[&(key(&f.parent), "req-q2".into())].state,
        "cancelled"
    );
    assert!(f.manager.dequeue_next_send(&successor.id).unwrap().is_none());
}

#[test]
fn task_send_steer_on_unsupported_engine_fails_while_auto_queues() {
    let f = basic();
    let mut spawn_args = args("agy-busy");
    spawn_args.engine = "agy".into();
    let Reservation::Start((agy_branch_id, run)) = f
        .manager
        .reserve_spawn(
            &f.caller,
            &f.parent,
            "manual",
            &spawn_args,
            encoded(&spawn_args).unwrap(),
            None,
            None,
        )
        .unwrap()
    else {
        panic!("expected agy spawn start");
    };
    observe(&f, &run, "agy-session", "session", json!("agy-session"), 1);

    let steer_args = SendArgs {
        branch_id: agy_branch_id.clone(),
        request_id: "req-agy-steer".into(),
        message: "Try live steer".into(),
        images: Vec::new(),
        delivery_mode: Some(SendDeliveryMode::Steer),
    };
    let err = f
        .manager
        .prepare_send_action(
            &f.caller,
            &f.parent,
            "manual",
            &steer_args,
            encoded(&steer_args).unwrap(),
        )
        .err()
        .expect("agy steer must fail");
    assert!(err.contains("STEER_UNSUPPORTED_OR_NOT_LIVE"), "got {err}");

    let auto_args = SendArgs {
        branch_id: agy_branch_id.clone(),
        request_id: "req-agy-auto".into(),
        message: "Auto falls back to queue".into(),
        images: Vec::new(),
        delivery_mode: Some(SendDeliveryMode::Auto),
    };
    let SendAction::Replay(queued) = f
        .manager
        .prepare_send_action(
            &f.caller,
            &f.parent,
            "manual",
            &auto_args,
            encoded(&auto_args).unwrap(),
        )
        .unwrap()
    else {
        panic!("auto on agy must fall back to queue");
    };
    assert_eq!(queued["status"], "queued");
}

#[test]
fn task_answer_question_rejects_approvals_and_accepts_non_approval_questions() {
    let f = basic();
    let (id, run) = spawn(&f, "question-fence-child");
    observe(&f, &run, "qf-session", "session", json!("qf-session"), 1);

    // Non-approval question passes both leader and engine fences.
    let normal_input = json!({ "questions": [{ "question": "Target port?" }] });
    assert!(crate::engine::is_non_approval_question(&normal_input));
    observe(
        &f,
        &run,
        "qf-session",
        "question",
        json!({ "requestId": "q-normal", "input": normal_input }),
        2,
    );

    // Approval prompt (codexApproval / approval / permission) is double-fenced.
    let approval_input = json!({ "codexApproval": { "kind": "command", "command": "rm -rf /tmp/x" } });
    assert!(!crate::engine::is_non_approval_question(&approval_input));
    assert!(!crate::engine::is_non_approval_question(&json!({ "permission": "write" })));
    observe(
        &f,
        &run,
        "qf-session",
        "question",
        json!({ "requestId": "q-approval", "input": approval_input }),
        3,
    );

    let b = branch(&f, &id);
    assert_eq!(b.pending_questions.len(), 2);
    assert!(
        b.pending_questions
            .iter()
            .find(|q| q.request_id == "q-approval")
            .unwrap()
            .is_approval
    );
    assert!(
        !b.pending_questions
            .iter()
            .find(|q| q.request_id == "q-normal")
            .unwrap()
            .is_approval
    );

    let err = f
        .manager
        .validate_answer_child_question(
            &f.caller,
            &f.parent,
            &AnswerQuestionArgs {
                branch_id: id.clone(),
                question_request_id: "q-approval".into(),
                answers: Some(json!({ "allow": "yes" })),
            },
        )
        .unwrap_err();
    assert!(err.contains("QUESTION_IS_APPROVAL_REQUIRES_HUMAN"), "got {err}");

    let (resolved, target_key) = f
        .manager
        .validate_answer_child_question(
            &f.caller,
            &f.parent,
            &AnswerQuestionArgs {
                branch_id: id.clone(),
                question_request_id: "q-normal".into(),
                answers: Some(json!({ "Target port?": "8080" })),
            },
        )
        .unwrap();
    assert_eq!(resolved, id);
    assert_eq!(target_key, run);

    // question_event_target distinguishes normal vs approval prompts so only non-approvals emit synthetic question_settled.
    let (eng, target_run, target_sid, is_apr) = f
        .manager
        .question_event_target(&run, "q-normal")
        .expect("normal question target");
    assert_eq!(eng, "codex");
    assert_eq!(target_run, run);
    assert_eq!(target_sid.as_deref(), Some("qf-session"));
    assert!(!is_apr);
    assert!(f.manager.question_event_target(&run, "q-approval").unwrap().3);
}

#[test]
fn synthetic_question_settled_without_seq_completes_branch_and_queue_preserves_fifo() {
    let f = basic();
    let (id, run) = spawn(&f, "claude-answer-child");
    f.manager.processes.insert(run.clone(), reservation(&run));
    observe(&f, &run, "cl-session", "session", json!("cl-session"), 1);
    observe(
        &f,
        &run,
        "cl-session",
        "question",
        json!({ "requestId": "q-claude", "input": { "questions": [{ "question": "Pick?" }] } }),
        2,
    );
    assert_eq!(branch(&f, &id).state, "waiting");
    assert_eq!(branch(&f, &id).pending_questions.len(), 1);

    // Simulate host-emitted question_settled without seq (as emitted by emit_managed_question_settled).
    let mut settled_ev = json!({
        "runId": run,
        "sessionId": "cl-session",
        "engine": "codex",
        "kind": "question_settled",
        "data": { "requestId": "q-claude", "answers": { "Pick?": "ALPHA" } },
    });
    f.manager.observe(&mut settled_ev);
    assert_eq!(branch(&f, &id).state, "running");
    assert!(branch(&f, &id).pending_questions.is_empty());
    assert!(f.manager.inner.lock().branches[&id].questions.is_empty());

    // Subsequent delta + done with seq > 2 cleanly transitions to completed (not trapped in waiting).
    observe(&f, &run, "cl-session", "delta", json!("CLAUDE-E2E-ACK:ALPHA"), 3);
    observe(&f, &run, "cl-session", "done", json!({}), 4);
    f.manager.processes.remove_run_if_pid(&run, 0);
    f.manager.finish(&run);
    let settled = branch(&f, &id);
    assert_eq!(settled.state, "completed");
    assert_eq!(settled.delegation.as_ref().unwrap().state, "completed");
    assert!(settled.pending_questions.is_empty());

    // Queue FIFO: when queued_sends is non-empty, prepare_send_action must NOT jump ahead,
    // and tool_branch must strip raw queuedSends while exposing queuedSendCount.
    let (q_id, q_run) = spawn(&f, "fifo-child");
    f.manager.processes.insert(q_run.clone(), reservation(&q_run));
    observe(&f, &q_run, "fifo-session", "session", json!("fifo-session"), 1);
    let q1 = SendArgs {
        branch_id: q_id.clone(),
        request_id: "fifo-q1".into(),
        message: "First queued".into(),
        images: Vec::new(),
        delivery_mode: Some(SendDeliveryMode::Queue),
    };
    let SendAction::Replay(res1) = f
        .manager
        .prepare_send_action(&f.caller, &f.parent, "manual", &q1, encoded(&q1).unwrap())
        .unwrap()
    else {
        panic!("expected queued replay");
    };
    assert!(res1["branch"].get("queuedSends").is_none());
    assert_eq!(res1["branch"]["queuedSendCount"], 1);

    // Even if active process finishes before drain fires, reject_if_busy must reject while queue is non-empty,
    // and auto/queue must append at position 2 instead of jumping ahead of q1.
    observe(&f, &q_run, "fifo-session", "done", json!({}), 2);
    f.manager.processes.remove_run_if_pid(&q_run, 0);
    f.manager.finish(&q_run);
    let reject = SendArgs {
        branch_id: q_id.clone(),
        request_id: "fifo-reject".into(),
        message: "Must not jump ahead".into(),
        images: Vec::new(),
        delivery_mode: Some(SendDeliveryMode::RejectIfBusy),
    };
    assert!(f
        .manager
        .prepare_send_action(&f.caller, &f.parent, "manual", &reject, encoded(&reject).unwrap())
        .is_err());
    let q2 = SendArgs {
        branch_id: q_id.clone(),
        request_id: "fifo-q2".into(),
        message: "Second queued".into(),
        images: Vec::new(),
        delivery_mode: Some(SendDeliveryMode::Auto),
    };
    let SendAction::Replay(res2) = f
        .manager
        .prepare_send_action(&f.caller, &f.parent, "manual", &q2, encoded(&q2).unwrap())
        .unwrap()
    else {
        panic!("expected auto to append behind existing queue");
    };
    assert_eq!(res2["queuePosition"], 2);
    assert_eq!(res2["branch"]["queuedSendCount"], 2);
}
