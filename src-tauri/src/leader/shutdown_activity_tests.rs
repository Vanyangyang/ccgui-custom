use super::*;

fn fixture_with_started_parent() -> Fixture {
    let f = basic();
    // The fixture's parent is already admitted; this suite isolates the child
    // barrier, while the top-level shutdown registry check covers the parent.
    f.manager.inner.lock().runs.get_mut(&f.caller.run_id).unwrap().launch_pending = false;
    f
}

#[tokio::test]
async fn successful_stop_releases_historical_unknown_without_rewriting_it() {
    let f = fixture_with_started_parent();
    let (id, run) = spawn(&f, "interrupted-child");
    observe(&f, &run, "child", "delta", json!("Partial result 中文"), 1);
    // The reader retired without a final result, as on lost terminal output.
    f.manager.finish(&run);
    let original = encoded(&branch(&f, &id)).unwrap()["delegation"].clone();
    assert_eq!(original["state"], "unknown");
    f.manager.stop(&f.parent, &id).await.unwrap();
    assert_eq!(branch(&f, &id).state, "stopped");
    assert_eq!(encoded(&branch(&f, &id)).unwrap()["delegation"], original);
    let before = content_rows(&f);
    assert!(!f.manager.has_shutdown_activity().unwrap());
    assert_eq!(content_rows(&f), before, "readiness must not mutate history");
}

#[test]
fn cold_legacy_terminal_branch_without_ack_is_idle_despite_unknown_projection() {
    let f = fixture_with_started_parent();
    let (id, run) = spawn(&f, "legacy-child");
    settle(&f, &id, &run, "legacy-session");
    f.manager.checkpoint().unwrap();
    {
        let conn = f.manager.db.0.lock();
        conn.execute("UPDATE leader_branches SET record_json=json_remove(record_json,'$.delegation')", []).unwrap();
        conn.execute("UPDATE leader_requests SET record_json=json_remove(record_json,'$.response')", []).unwrap();
    }
    let cold = reload(&f).unwrap();
    let original = encoded(&cold.inner.lock().branches[&id].branch).unwrap();
    assert_eq!(original["state"], "completed");
    assert_eq!(original["delegation"]["state"], "unknown");
    assert!(original["delegation"]["runId"].is_null());
    let before = content_rows(&f);
    assert!(!cold.has_shutdown_activity().unwrap());
    assert_eq!(encoded(&cold.inner.lock().branches[&id].branch).unwrap(), original);
    assert_eq!(content_rows(&f), before);
}

#[test]
fn terminal_result_still_blocks_until_its_native_owner_retires() {
    let f = fixture_with_started_parent();
    let (id, run) = spawn(&f, "terminal-but-owned");
    observe(&f, &run, "child", "done", json!({}), 1);
    assert_eq!(branch(&f, &id).state, "completed");
    assert!(!f.manager.inner.lock().runs[&run].launch_pending);
    assert!(f.manager.processes.get(&run).is_none());
    assert!(f.manager.has_shutdown_activity().unwrap());
    f.manager.finish(&run);
    assert!(!f.manager.has_shutdown_activity().unwrap());

    // Alias keys do not change the exact native run owned by the entry.
    f.manager.processes.0.lock().unwrap().insert("session-alias".into(), reservation(&run));
    assert!(f.manager.has_shutdown_activity().unwrap());
    f.manager.processes.0.lock().unwrap().remove("session-alias");
    assert!(!f.manager.has_shutdown_activity().unwrap());
}

#[test]
fn old_assignment_and_superseded_child_owners_remain_barriers() {
    let f = fixture_with_started_parent();
    let (id, run) = spawn(&f, "original");
    settle(&f, &id, &run, "child");
    f.manager.prepare("manual-run", "codex", Some("child"), &f.parent.workspace_path, None).unwrap();
    observe(&f, "manual-run", "child", "done", json!({}), 1);
    f.manager.finish("manual-run");
    assert_eq!(branch(&f, &id).run_id.as_deref(), Some("manual-run"));
    assert_eq!(branch(&f, &id).delegation.unwrap().run_id.as_deref(), Some(run.as_str()));
    assert!(!f.manager.has_shutdown_activity().unwrap());
    f.manager.processes.insert(run.clone(), reservation(&run));
    assert!(f.manager.has_shutdown_activity().unwrap(), "old assignment's pid-zero reservation");
    f.manager.processes.remove_reservation(&run);

    // A replaced projection must not hide an unretired child even if neither
    // current branch nor delegation points to that older native run anymore.
    {
        let mut inner = f.manager.inner.lock();
        inner.runs.get_mut("manual-run").unwrap().retired = false;
        inner.branches.get_mut(&id).unwrap().branch.run_id = Some(run.clone());
    }
    assert!(f.manager.has_shutdown_activity().unwrap(), "superseded child owner");
    f.manager.finish("manual-run");
    assert!(!f.manager.has_shutdown_activity().unwrap());
}

#[test]
fn admission_retirement_and_stop_reservations_are_not_terminal_outcomes() {
    let f = fixture_with_started_parent();
    let (id, run) = spawn(&f, "reservations");
    assert!(f.manager.has_shutdown_activity().unwrap(), "launch pending");
    settle(&f, &id, &run, "child");
    assert!(!f.manager.has_shutdown_activity().unwrap());
    f.manager.inner.lock().pending_bindings.insert(run.clone(), ("codex".into(), "child".into()));
    assert!(f.manager.has_shutdown_activity().unwrap());
    f.manager.release_binding(&run, "codex", "child");
    assert!(!f.manager.has_shutdown_activity().unwrap());
    let identity = ("codex".into(), "child".into());
    f.manager.inner.lock().retiring.insert(identity.clone());
    let guard = RetirementGuard { manager: Some(f.manager.clone()), identity };
    assert!(f.manager.has_shutdown_activity().unwrap());
    drop(guard);
    assert!(!f.manager.has_shutdown_activity().unwrap());
    f.manager.inner.lock().branches.get_mut(&id).unwrap().stopping = true;
    assert!(f.manager.has_shutdown_activity().unwrap());
    f.manager.inner.lock().branches.get_mut(&id).unwrap().stopping = false;
    f.manager.inner.lock().shutdown = true;
    assert!(f.manager.has_shutdown_activity().unwrap());
}

#[test]
fn actual_cost_approval_remains_blocking_even_with_a_terminal_projection() {
    let f = fixture_with_started_parent();
    let (id, run) = spawn(&f, "needs-approval");
    settle(&f, &id, &run, "child");
    held_send(&f, &id, "held");
    assert!(branch(&f, &id).cost_approval.is_some());
    assert!(f.manager.has_shutdown_activity().unwrap());
    {
        let mut inner = f.manager.inner.lock();
        let branch = &mut inner.branches.get_mut(&id).unwrap().branch;
        branch.state = "stopped".into();
        branch.delegation.as_mut().unwrap().state = "stopped".into();
    }
    assert!(f.manager.has_shutdown_activity().unwrap(), "approval is independently authoritative");
    let approval = f.manager.inner.lock().branches.get_mut(&id).unwrap().branch.cost_approval.take();
    assert!(f.manager.has_shutdown_activity().unwrap(), "assignment approval also remains authoritative");
    // Restore the real held-send state before exercising its cancel protocol.
    {
        let mut inner = f.manager.inner.lock();
        let branch = &mut inner.branches.get_mut(&id).unwrap().branch;
        branch.cost_approval = approval;
        branch.state = "awaiting_cost_approval".into();
        branch.delegation.as_mut().unwrap().state = "awaiting_cost_approval".into();
    }
    f.manager.resolve_cost_approval(&f.parent, &id, "held", false, None).unwrap();
    assert!(!f.manager.has_shutdown_activity().unwrap());
}

#[test]
fn current_waiting_and_unrecognized_work_cannot_be_treated_as_history() {
    let f = fixture_with_started_parent();
    let (id, run) = spawn(&f, "states");
    settle(&f, &id, &run, "child");
    for state in ["running", "waiting", "awaiting_cost_approval", "queued", "reclaiming", "future-state"] {
        f.manager.inner.lock().branches.get_mut(&id).unwrap().branch.state = state.into();
        assert!(f.manager.has_shutdown_activity().unwrap(), "branch {state}");
        {
            let mut inner = f.manager.inner.lock();
            let branch = &mut inner.branches.get_mut(&id).unwrap().branch;
            branch.state = "stopped".into();
            branch.delegation.as_mut().unwrap().state = state.into();
        }
        assert!(f.manager.has_shutdown_activity().unwrap(), "assignment {state}");
        f.manager.inner.lock().branches.get_mut(&id).unwrap().branch.delegation.as_mut().unwrap().state = "completed".into();
    }
}

#[test]
fn reply_interrupt_does_not_release_a_live_background_run() {
    let f = fixture_with_started_parent();
    let (id, run) = spawn(&f, "reply-only");
    f.manager.processes.insert(run.clone(), reservation(&run));
    observe(&f, &run, "child", "delta", json!("Partial result"), 1);
    observe(&f, &run, "child", "turn_complete", json!({"interrupted":true}), 2);
    assert_eq!(branch(&f, &id).delegation.unwrap().state, "stopped");
    assert!(f.manager.has_shutdown_activity().unwrap());
    observe(&f, &run, "child", "done", json!({}), 3);
    assert!(f.manager.has_shutdown_activity().unwrap());
    f.manager.processes.remove_reservation(&run);
    f.manager.finish(&run);
    assert!(!f.manager.has_shutdown_activity().unwrap());
}

#[tokio::test(start_paused = true)]
async fn failed_stop_keeps_the_owner_blocking_until_verified_retirement() {
    let f = fixture_with_started_parent();
    let (id, run) = spawn(&f, "stop-timeout");
    let manager = f.manager.clone();
    let parent = f.parent.clone();
    let branch_id = id.clone();
    let stopping = tokio::spawn(async move { manager.stop(&parent, &branch_id).await });
    tokio::task::yield_now().await;
    tokio::time::advance(RETIRE_TIMEOUT + Duration::from_secs(1)).await;
    assert!(stopping.await.unwrap().is_err());
    assert_eq!(branch(&f, &id).state, "unknown");
    assert!(f.manager.has_shutdown_activity().unwrap());
    f.manager.finish(&run);
    f.manager.stop(&f.parent, &id).await.unwrap();
    assert_eq!(branch(&f, &id).delegation.unwrap().state, "unknown");
    assert!(!f.manager.has_shutdown_activity().unwrap());
}

#[test]
fn fresh_delegation_after_completion_reinstates_the_barrier() {
    let f = fixture_with_started_parent();
    let (id, run) = spawn(&f, "first");
    settle(&f, &id, &run, "child");
    assert!(!f.manager.has_shutdown_activity().unwrap());
    hot_send_cache(&f, &id);
    let args = SendArgs { images: Vec::new(), branch_id: id, request_id: "next".into(), message: "Continue".into(), delivery_mode: None };
    assert!(matches!(f.manager.reserve_send(&f.caller, &f.parent, "manual", &args, encoded(&args).unwrap()).unwrap(), Reservation::Start(_)));
    assert!(f.manager.has_shutdown_activity().unwrap());
}

#[test]
fn poisoned_native_registry_is_an_error_not_an_idle_snapshot() {
    let f = fixture_with_started_parent();
    let processes = f.manager.processes.clone();
    assert!(std::thread::spawn(move || {
        let _guard = processes.0.lock().unwrap();
        panic!("inject registry lock failure");
    }).join().is_err());
    assert!(f.manager.has_shutdown_activity().is_err());
}
