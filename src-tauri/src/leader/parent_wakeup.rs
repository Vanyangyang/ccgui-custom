//! A completion notice is committed with the result, never inferred from GUI
//! snapshots. Claim-before-send makes a lost native ACK non-replayable.
use super::*;

const NAMESPACE: &str = "$ccgui-task-parent-wakeup";

/// Query only the outbox namespace; do not checkpoint, consume, or repair rows.
/// Malformed or future states conservatively retain the shutdown barrier.
pub(super) fn has_shutdown_activity(conn: &rusqlite::Connection) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM plugin_kv WHERE plugin_id=?1 AND
         CASE WHEN json_valid(value) THEN COALESCE(json_extract(value,'$.state'), '')
         NOT IN ('delivered','consumed','cancelled') ELSE 1 END)",
        [NAMESPACE], |row| row.get(0),
    ).map_err(|_| "Task continuation activity unavailable".to_string())
}

#[cfg(test)]
mod shutdown_activity_tests {
    use super::*;
    #[test]
    fn delayed_continuations_and_uncertainty_block_without_mutating_outbox() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE plugin_kv(plugin_id TEXT,key TEXT,value TEXT);").unwrap();
        assert!(!has_shutdown_activity(&conn).unwrap());
        for state in ["pending", "starting", "unknown", "future-state", "delivered", "consumed", "cancelled"] {
            conn.execute("DELETE FROM plugin_kv", []).unwrap();
            let raw = json!({"state":state}).to_string();
            conn.execute("INSERT INTO plugin_kv VALUES(?1,'branch',?2)", params![NAMESPACE, raw]).unwrap();
            assert_eq!(has_shutdown_activity(&conn).unwrap(), !matches!(state, "delivered" | "consumed" | "cancelled"));
            let stored: String = conn.query_row("SELECT value FROM plugin_kv", [], |row| row.get(0)).unwrap();
            assert_eq!(stored, raw);
        }
        conn.execute("UPDATE plugin_kv SET value='invalid'", []).unwrap();
        assert!(has_shutdown_activity(&conn).unwrap());
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParentWakeup {
    pub id: String,
    pub branch_id: String,
    pub parent: LeaderIdentity,
    pub request_id: String,
    pub child_run_id: String,
    pub state: String,
    /// Unique send-attempt reservation; a persistent CLI can use another native run id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// "completed" | "failed" | "stopped" | "waiting_question"; absent on legacy records (treated as "completed").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Present only when reason == "waiting_question" to keep its key/id distinct from terminal wakeups.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
}

impl ParentWakeup {
    pub(super) fn effective_reason(&self) -> &str {
        self.reason.as_deref().unwrap_or("completed")
    }
}

fn storage_key(notice: &ParentWakeup) -> String {
    match &notice.question_request_id {
        Some(qid) => format!("{}:q:{qid}", notice.branch_id),
        None => notice.branch_id.clone(),
    }
}

fn notice_id(
    branch: &str,
    parent: &LeaderIdentity,
    request: &str,
    run: &str,
) -> Result<String, String> {
    arguments_fingerprint(&json!([branch, legacy_key(parent), request, run]))
}

fn question_notice_id(
    branch: &str,
    parent: &LeaderIdentity,
    request: &str,
    run: &str,
    question_id: &str,
) -> Result<String, String> {
    arguments_fingerprint(&json!([branch, legacy_key(parent), request, run, "question", question_id]))
}

fn expected_notice_id(notice: &ParentWakeup) -> Result<String, String> {
    match &notice.question_request_id {
        Some(qid) => question_notice_id(
            &notice.branch_id,
            &notice.parent,
            &notice.request_id,
            &notice.child_run_id,
            qid,
        ),
        None => notice_id(
            &notice.branch_id,
            &notice.parent,
            &notice.request_id,
            &notice.child_run_id,
        ),
    }
}

fn save(conn: &rusqlite::Connection, notice: &ParentWakeup) -> Result<(), String> {
    conn.execute(
        "INSERT INTO plugin_kv(plugin_id,key,value) VALUES(?1,?2,?3)
        ON CONFLICT(plugin_id,key) DO UPDATE SET value=excluded.value",
        params![
            NAMESPACE,
            storage_key(notice),
            serde_json::to_string(notice).map_err(|e| e.to_string())?
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn load(conn: &rusqlite::Connection) -> Result<Vec<ParentWakeup>, String> {
    let mut statement = conn
        .prepare("SELECT key,value FROM plugin_kv WHERE plugin_id=?1")
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([NAMESPACE], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?;
    rows.map(|row| {
        let (key, raw) = row.map_err(|e| e.to_string())?;
        let notice: ParentWakeup =
            serde_json::from_str(&raw).map_err(|_| "Invalid task completion outbox".to_string())?;
        let valid_reason = matches!(
            notice.effective_reason(),
            "completed" | "failed" | "stopped" | "waiting_question"
        );
        let qid_consistent = if notice.effective_reason() == "waiting_question" {
            notice.question_request_id.as_deref().is_some_and(|s| !s.is_empty())
        } else {
            notice.question_request_id.is_none()
        };
        if key != storage_key(&notice)
            || !valid_reason
            || !qid_consistent
            || notice.id != expected_notice_id(&notice)?
            || !matches!(
                notice.state.as_str(),
                "pending" | "starting" | "delivered" | "consumed" | "unknown" | "cancelled"
            )
        {
            return Err("Task completion outbox identity is invalid".into());
        }
        Ok(notice)
    })
    .collect()
}

/// Before replacing the delegation projection, prove a genuine terminal
/// transition (`completed` | `failed` | `stopped`). Merely hydrating/saving an
/// old terminal task creates no notice.
pub(super) fn persist(conn: &rusqlite::Connection, branch: &LeaderBranch) -> Result<(), String> {
    let Some(delegation) = &branch.delegation else {
        return Ok(());
    };
    if terminal(&delegation.state) {
        // Cancel any lingering waiting_question notices once the branch settles.
        for mut notice in load(conn)? {
            if notice.branch_id == branch.id
                && notice.effective_reason() == "waiting_question"
                && notice.state == "pending"
            {
                notice.state = "cancelled".into();
                save(conn, &notice)?;
            }
        }
    }
    if !matches!(delegation.state.as_str(), "completed" | "failed" | "stopped") {
        return Ok(());
    }
    // If a queued follow-up task_send will immediately continue this branch after
    // a clean completion, suppress the intermediate wakeup until the queue drains.
    if delegation.state == "completed" && !branch.queued_sends.is_empty() {
        return Ok(());
    }
    let Some(run) = delegation.run_id.as_deref() else {
        return Ok(());
    };
    let mut requests = delegation_storage::branch_requests(conn, branch)?
        .into_iter()
        .filter(|request| request.request_id == delegation.request_id);
    let Some(request) = requests.next() else {
        return Ok(());
    };
    if requests.next().is_some() {
        return Err("Ambiguous task completion request identity".into());
    }
    let Some(previous) = request.projection.as_ref().map(|p| &p.delegation) else {
        return Ok(());
    };
    if request.branch_id != branch.id
        || previous.request_id != delegation.request_id
        || previous.run_id.as_deref() != Some(run)
        || terminal(&previous.state)
    {
        return Ok(());
    }
    let parent = identity(
        &branch.parent_engine,
        &branch.parent_session_id,
        branch.parent_workspace(),
    );
    let reason = if delegation.state == "completed" {
        None
    } else {
        Some(delegation.state.clone())
    };
    let notice = ParentWakeup {
        id: notice_id(&branch.id, &parent, &delegation.request_id, run)?,
        branch_id: branch.id.clone(),
        parent,
        request_id: delegation.request_id.clone(),
        child_run_id: run.into(),
        state: "pending".into(),
        run_id: None,
        reason,
        question_request_id: None,
        created_at: Some(branch.updated_at),
    };
    save(conn, &notice)
}

pub(super) fn persist_waiting_question(
    conn: &rusqlite::Connection,
    branch: &LeaderBranch,
    question_request_id: &str,
    now: i64,
) -> Result<(), String> {
    let Some(delegation) = &branch.delegation else {
        return Ok(());
    };
    if terminal(&delegation.state) {
        return Ok(());
    }
    let Some(run) = delegation.run_id.as_deref() else {
        return Ok(());
    };
    let parent = identity(
        &branch.parent_engine,
        &branch.parent_session_id,
        branch.parent_workspace(),
    );
    let id = question_notice_id(&branch.id, &parent, &delegation.request_id, run, question_request_id)?;
    if load(conn)?.iter().any(|n| n.id == id) {
        return Ok(());
    }
    let notice = ParentWakeup {
        id,
        branch_id: branch.id.clone(),
        parent,
        request_id: delegation.request_id.clone(),
        child_run_id: run.into(),
        state: "pending".into(),
        run_id: None,
        reason: Some("waiting_question".into()),
        question_request_id: Some(question_request_id.into()),
        created_at: Some(now),
    };
    save(conn, &notice)
}

pub(super) fn cancel_waiting_question(
    conn: &rusqlite::Connection,
    branch_id: &str,
    question_request_id: &str,
) -> Result<(), String> {
    for mut notice in load(conn)? {
        if notice.branch_id == branch_id
            && notice.question_request_id.as_deref() == Some(question_request_id)
            && notice.state == "pending"
        {
            notice.state = "cancelled".into();
            save(conn, &notice)?;
        }
    }
    Ok(())
}

pub(super) fn has_undelivered_for_parent(
    conn: &rusqlite::Connection,
    inner: &Inner,
    parent: &LeaderIdentity,
) -> bool {
    let target = key(parent);
    load(conn).is_ok_and(|notices| {
        notices.into_iter().any(|notice| {
            matches!(notice.state.as_str(), "pending" | "starting")
                && key(&notice.parent) == target
                && disposition(inner, &notice) != "cancelled"
        })
    })
}

pub(super) fn recover(conn: &rusqlite::Connection) -> Result<(), String> {
    for mut notice in load(conn)? {
        if notice.state == "starting" {
            notice.state = "unknown".into();
            save(conn, &notice)?;
        }
    }
    Ok(())
}

/// A held parent retains the notice; a replaced/retired identity cannot own it.
fn disposition(inner: &Inner, notice: &ParentWakeup) -> &'static str {
    let Some(record) = inner.branches.get(&notice.branch_id) else {
        return "cancelled";
    };
    let branch = &record.branch;
    let reason = notice.effective_reason();
    let same = belongs(branch, &notice.parent)
        && branch.delegation.as_ref().is_some_and(|d| {
            d.request_id == notice.request_id
                && d.run_id.as_deref() == Some(notice.child_run_id.as_str())
                && match reason {
                    "waiting_question" => {
                        !terminal(&d.state)
                            && notice.question_request_id.as_deref().is_some_and(|qid| {
                                record
                                    .questions
                                    .get(qid)
                                    .is_some_and(|q| !q.is_approval)
                            })
                    }
                    expected => d.state == expected,
                }
        });
    if !same
        || fenced(&branch.state)
        || (record.stopping && reason != "stopped")
        || branch.handoff_to.is_some()
        || archive::ensure_available(
            inner,
            &branch.engine,
            branch.session_id.as_deref().unwrap_or(""),
            Some(&branch.id),
        )
        .is_err()
        || archive::ensure_available(
            inner,
            &notice.parent.engine,
            &notice.parent.session_id,
            None,
        )
        .is_err()
        || inner.retiring.contains(&(
            notice.parent.engine.clone(),
            notice.parent.session_id.clone(),
        ))
    {
        return "cancelled";
    }
    if record.stopping && reason == "stopped" {
        return "held";
    }
    for parent in inner.branches.values().filter(|r| {
        r.branch.engine == notice.parent.engine
            && r.branch.session_id.as_deref() == Some(notice.parent.session_id.as_str())
            && same_workspace(&r.branch.workspace_path, &notice.parent.workspace_path)
    }) {
        if parent.stopping
            || parent.branch.handoff_to.is_some()
            || matches!(
                parent.branch.state.as_str(),
                "stopped" | "failed" | "unknown" | "reclaiming" | "reclaimed" | "handed_off"
            )
        {
            return "cancelled";
        }
        if matches!(
            parent.branch.state.as_str(),
            "waiting" | "awaiting_cost_approval"
        ) {
            return "held";
        }
    }
    if inner.shutdown {
        "held"
    } else {
        "ready"
    }
}

impl LeaderManager {
    pub(super) fn parent_wakeups(&self) -> Result<Vec<ParentWakeup>, String> {
        self.checkpoint()?;
        let inner = self.inner.lock();
        let mut conn = self.db.0.lock();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut result = Vec::new();
        for mut notice in load(&tx)? {
            // Keep at most one slot per retained branch, including after the
            // user permanently deletes a task group or an individual branch.
            if inner
                .branches
                .get(&notice.branch_id)
                .is_none_or(|record| record.branch.state == "reclaimed")
            {
                tx.execute(
                    "DELETE FROM plugin_kv WHERE plugin_id=?1 AND key=?2",
                    params![NAMESPACE, storage_key(&notice)],
                )
                .map_err(|e| e.to_string())?;
                continue;
            }
            if notice.state == "pending" && disposition(&inner, &notice) == "cancelled" {
                notice.state = "cancelled".into();
                save(&tx, &notice)?;
            }
            if matches!(notice.state.as_str(), "pending" | "starting" | "unknown") {
                result.push(notice);
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        drop(conn);
        drop(inner);
        self.settle_orphaned_awaiting_children();
        Ok(result)
    }

    #[cfg(test)]
    pub(super) fn claim_parent_wakeup(&self, id: &str, run_id: &str) -> Result<bool, String> {
        let claimed = self.claim_parent_wakeups_batch(&[id.to_string()], run_id)?;
        Ok(claimed.iter().any(|c| c == id))
    }

    #[cfg(test)]
    pub(super) fn claim_parent_wakeups_batch(
        &self,
        ids: &[String],
        run_id: &str,
    ) -> Result<Vec<String>, String> {
        self.claim_parent_wakeups_with_prompt(ids, run_id, None)
    }

    pub(super) fn claim_parent_wakeups_with_prompt(
        &self, ids: &[String], run_id: &str, prompt: Option<&str>,
    ) -> Result<Vec<String>, String> {
        if ids.is_empty() || ids.len() > MAX_DIRECT_BRANCHES {
            return Err("Invalid parent continuation batch size".into());
        }
        text_limit(run_id, "run_id", 128)?;
        for id in ids {
            text_limit(id, "id", 128)?;
        }
        let wanted: HashSet<&str> = ids.iter().map(String::as_str).collect();
        if wanted.len() != ids.len() { return Err("Duplicate parent continuation ids".into()); }
        let inner = self.inner.lock();
        let mut conn = self.db.0.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
        let mut claimed = Vec::new();
        let mut group_parent: Option<IdentityKey> = None;
        let mut allocations = 0;
        let total_bytes = prompt.map_or(0, str::len);
        for mut notice in load(&tx)? {
            if !wanted.contains(notice.id.as_str()) {
                continue;
            }
            if disposition(&inner, &notice) != "ready" {
                continue;
            }
            let pkey = key(&notice.parent);
            if let Some(expected) = &group_parent {
                if *expected != pkey {
                    return Err("Batch parent continuation cannot span multiple parents".into());
                }
            } else {
                group_parent = Some(pkey);
            }
            if notice.state == "starting" {
                if notice.run_id.as_deref() == Some(run_id) {
                    let bytes = total_bytes / ids.len() + usize::from(allocations < total_bytes % ids.len());
                    allocations += 1;
                    if prompt.is_some() && !return_budget::charge_wakeup(&tx, &inner, &notice.branch_id, bytes)? {
                        continue;
                    }
                    claimed.push(notice.id.clone());
                }
                continue;
            }
            if notice.state != "pending" {
                continue;
            }
            // The UI supplies the exact localized prompt it will send. Split
            // its UTF-8 bytes across notices, including the division remainder.
            let bytes = total_bytes / ids.len() + usize::from(allocations < total_bytes % ids.len());
            allocations += 1;
            if !return_budget::charge_wakeup(&tx, &inner, &notice.branch_id, bytes)? {
                notice.state = "cancelled".into();
                save(&tx, &notice)?;
                continue;
            }
            notice.state = "starting".into();
            notice.run_id = Some(run_id.into());
            save(&tx, &notice)?;
            claimed.push(notice.id.clone());
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(claimed)
    }

    pub(super) fn resolve_parent_wakeup(
        &self,
        id: &str,
        run_id: &str,
        outcome: &str,
    ) -> Result<bool, String> {
        let resolved = self.resolve_parent_wakeups_batch(&[id.to_string()], run_id, outcome)?;
        Ok(resolved.iter().any(|r| r == id))
    }

    pub(super) fn resolve_parent_wakeups_batch(
        &self,
        ids: &[String],
        run_id: &str,
        outcome: &str,
    ) -> Result<Vec<String>, String> {
        if ids.is_empty() || ids.len() > MAX_DIRECT_BRANCHES {
            return Err("Invalid parent continuation batch size".into());
        }
        text_limit(run_id, "run_id", 128)?;
        for id in ids {
            text_limit(id, "id", 128)?;
        }
        if !matches!(outcome, "delivered" | "retry" | "unknown" | "cancelled") {
            return Err("Invalid parent continuation outcome".into());
        }
        let wanted: HashSet<&str> = ids.iter().map(String::as_str).collect();
        let inner = self.inner.lock();
        let mut conn = self.db.0.lock();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut resolved = Vec::new();
        let mut mutated = false;
        for mut notice in load(&tx)? {
            if !wanted.contains(notice.id.as_str()) {
                continue;
            }
            if notice.state == "pending" && outcome == "cancelled" {
                notice.state = "cancelled".into();
                save(&tx, &notice)?;
                resolved.push(notice.id.clone());
                mutated = true;
                continue;
            }
            if notice.run_id.as_deref() != Some(run_id) {
                continue;
            }
            if notice.state == outcome {
                resolved.push(notice.id.clone());
                continue;
            }
            if notice.state != "starting" {
                continue;
            }
            notice.state = if outcome == "retry" {
                if disposition(&inner, &notice) == "cancelled" {
                    "cancelled"
                } else {
                    "pending"
                }
            } else {
                outcome
            }
            .into();
            if notice.state == "pending" {
                notice.run_id = None;
            }
            save(&tx, &notice)?;
            resolved.push(notice.id.clone());
            mutated = true;
        }
        tx.commit().map_err(|e| e.to_string())?;
        drop(conn);
        drop(inner);
        if mutated {
            self.emit();
        }
        if outcome == "cancelled" {
            self.settle_orphaned_awaiting_children();
        }
        Ok(resolved)
    }

    pub(super) fn consume_parent_wakeups(
        &self,
        parent: &LeaderIdentity,
        views: &[Value],
    ) -> Result<(), String> {
        let inner = self.inner.lock();
        let mut conn = self.db.0.lock();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        for mut notice in load(&tx)? {
            if notice.state != "pending"
                || key(&notice.parent) != key(parent)
                || disposition(&inner, &notice) != "ready"
            {
                continue;
            }
            let reason = notice.effective_reason();
            if views.iter().any(|view| {
                let id = view
                    .get("actualBranchId")
                    .or_else(|| view.get("id"))
                    .and_then(Value::as_str);
                if id != Some(notice.branch_id.as_str())
                    || view["delegation"]["requestId"] != notice.request_id
                    || view["delegation"]["runId"] != notice.child_run_id
                {
                    return false;
                }
                if reason == "waiting_question" {
                    notice.question_request_id.as_deref().is_some_and(|qid| {
                        view.get("pendingQuestions")
                            .and_then(Value::as_array)
                            .is_some_and(|qs| {
                                qs.iter().any(|q| q.get("requestId").and_then(Value::as_str) == Some(qid))
                            })
                    })
                } else {
                    view["delegation"]["state"] == reason
                        && view["returnBudgetExhausted"] != true
                        && (view.get("receipt").is_some() || view["delegation"]["resultPreview"] != true)
                }
            }) {
                notice.state = "consumed".into();
                save(&tx, &notice)?;
            }
        }
        tx.commit().map_err(|e| e.to_string())
    }
    pub(super) fn prepare_managed_parent_wakeup(
        &self,
        ids: &[String],
        run_id: &str,
        prompt: &str,
    ) -> Result<ManagedWakeupPlan, String> {
        if ids.is_empty() || ids.len() > MAX_DIRECT_BRANCHES {
            return Err("Invalid parent continuation batch size".into());
        }
        text_limit(run_id, "run_id", 128)?;
        for id in ids {
            text_limit(id, "id", 128)?;
        }
        let wanted: HashSet<&str> = ids.iter().map(String::as_str).collect();
        if wanted.len() != ids.len() {
            return Err("Duplicate parent continuation ids".into());
        }
        let inner = self.inner.lock();
        if inner.shutdown {
            return Ok(ManagedWakeupPlan::Busy);
        }
        if inner.runs.contains_key(run_id) {
            return Err("Parent continuation run id was already registered".into());
        }
        let mut conn = self.db.0.lock();
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let all_notices = load(&tx)?;
        let mut target_parent: Option<LeaderIdentity> = None;
        let mut eligible = Vec::new();
        for notice in &all_notices {
            if !wanted.contains(notice.id.as_str()) {
                continue;
            }
            if notice.state != "pending" || disposition(&inner, notice) != "ready" {
                continue;
            }
            if let Some(expected) = &target_parent {
                if key(expected) != key(&notice.parent) {
                    return Err("Batch parent continuation cannot span multiple parents".into());
                }
            } else {
                target_parent = Some(notice.parent.clone());
            }
            eligible.push(notice.id.clone());
        }
        let Some(parent) = target_parent else {
            tx.commit().map_err(|e| e.to_string())?;
            return Ok(ManagedWakeupPlan::Declined);
        };
        let Some(record) = inner.branches.values().find(|r| {
            r.branch.engine == parent.engine
                && r.branch.session_id.as_deref() == Some(parent.session_id.as_str())
                && same_workspace(&r.branch.workspace_path, &parent.workspace_path)
                && !fenced(&r.branch.state)
                && r.branch.handoff_to.is_none()
        }) else {
            tx.commit().map_err(|e| e.to_string())?;
            return Ok(ManagedWakeupPlan::NotManaged);
        };
        if record.stopping
            || record.branch.cost_approval.is_some()
            || matches!(
                record.branch.state.as_str(),
                "waiting" | "awaiting_cost_approval" | "stopped" | "failed" | "unknown" | "handed_off"
            )
            || self.active(&inner, &record.branch)
        {
            tx.commit().map_err(|e| e.to_string())?;
            return Ok(ManagedWakeupPlan::Busy);
        }
        if eligible.len() < ids.len() {
            let eligible_set: HashSet<&str> = eligible.iter().map(String::as_str).collect();
            let stale: Vec<String> = ids
                .iter()
                .filter(|id| !eligible_set.contains(id.as_str()))
                .cloned()
                .collect();
            tx.commit().map_err(|e| e.to_string())?;
            return Ok(ManagedWakeupPlan::Partial { stale_ids: stale });
        }
        let branch = record.branch.clone();
        let permission = record.permission.clone();
        let mut claimed = Vec::new();
        let mut allocations = 0usize;
        let total_bytes = prompt.len();
        for mut notice in all_notices {
            if !wanted.contains(notice.id.as_str()) || notice.state != "pending" {
                continue;
            }
            if disposition(&inner, &notice) != "ready" {
                continue;
            }
            let bytes = total_bytes / ids.len() + usize::from(allocations < total_bytes % ids.len());
            allocations += 1;
            if !return_budget::charge_wakeup(&tx, &inner, &notice.branch_id, bytes)? {
                notice.state = "cancelled".into();
                save(&tx, &notice)?;
                continue;
            }
            notice.state = "starting".into();
            notice.run_id = Some(run_id.into());
            save(&tx, &notice)?;
            claimed.push(notice.id.clone());
        }
        tx.commit().map_err(|e| e.to_string())?;
        if claimed.is_empty() {
            return Ok(ManagedWakeupPlan::Declined);
        }
        Ok(ManagedWakeupPlan::Launch {
            claimed_ids: claimed,
            branch,
            permission,
        })
    }
}

pub(super) enum ManagedWakeupPlan {
    Launch {
        claimed_ids: Vec<String>,
        branch: LeaderBranch,
        permission: String,
    },
    Busy,
    Declined,
    NotManaged,
    Partial {
        stale_ids: Vec<String>,
    },
}

#[tauri::command]
pub async fn task_deliver_managed_parent_wakeup(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::AppState>,
    ids: Vec<String>,
    run_id: String,
    prompt: String,
) -> Result<Value, String> {
    require_main(&window)?;
    let _action = crate::worker_host::task_action_guard().await?;
    let manager = manager()?;
    match manager.prepare_managed_parent_wakeup(&ids, &run_id, &prompt)? {
        ManagedWakeupPlan::Busy => Ok(json!({ "status": "busy", "claimedIds": [] })),
        ManagedWakeupPlan::Declined => Ok(json!({ "status": "declined", "claimedIds": [] })),
        ManagedWakeupPlan::NotManaged => Ok(json!({ "status": "not_managed", "claimedIds": [] })),
        ManagedWakeupPlan::Partial { stale_ids } => {
            Ok(json!({ "status": "partial", "staleIds": stale_ids }))
        }
        ManagedWakeupPlan::Launch {
            claimed_ids,
            branch,
            permission,
        } => {
            let launch = launch_managed_wakeup(&state, branch, permission, &run_id, prompt).await;
            match launch {
                Ok(_) => {
                    let _ = manager.resolve_parent_wakeups_batch(&claimed_ids, &run_id, "delivered");
                    Ok(json!({ "status": "delivered", "claimedIds": claimed_ids }))
                }
                Err(error) => {
                    let outcome = if state.processes.get(&run_id).is_none()
                        && !manager.run_registered(&run_id)
                    {
                        "retry"
                    } else {
                        "unknown"
                    };
                    let _ = manager.resolve_parent_wakeups_batch(&claimed_ids, &run_id, outcome);
                    Err(error)
                }
            }
        }
    }
}

#[tauri::command]
pub async fn task_parent_wakeups(
    window: tauri::WebviewWindow,
) -> Result<Vec<ParentWakeup>, String> {
    require_main(&window)?;
    let _action = crate::worker_host::task_action_guard().await?;
    manager()?.parent_wakeups()
}

#[tauri::command]
pub async fn task_claim_parent_wakeup(
    window: tauri::WebviewWindow,
    id: String,
    run_id: String,
    prompt: Option<String>,
) -> Result<bool, String> {
    require_main(&window)?;
    let _action = crate::worker_host::task_action_guard().await?;
    let prompt = prompt.ok_or("Parent continuation prompt is required for return accounting")?;
    Ok(manager()?.claim_parent_wakeups_with_prompt(&[id.clone()], &run_id, Some(&prompt))?.contains(&id))
}

#[tauri::command]
pub async fn task_claim_parent_wakeups_batch(
    window: tauri::WebviewWindow,
    ids: Vec<String>,
    run_id: String,
    prompt: Option<String>,
) -> Result<Vec<String>, String> {
    require_main(&window)?;
    let _action = crate::worker_host::task_action_guard().await?;
    let prompt = prompt.ok_or("Parent continuation prompt is required for return accounting")?;
    manager()?.claim_parent_wakeups_with_prompt(&ids, &run_id, Some(&prompt))
}

#[tauri::command]
pub async fn task_resolve_parent_wakeup(
    window: tauri::WebviewWindow,
    id: String,
    run_id: String,
    outcome: String,
) -> Result<bool, String> {
    require_main(&window)?;
    let _action = crate::worker_host::task_action_guard().await?;
    manager()?.resolve_parent_wakeup(&id, &run_id, &outcome)
}

#[tauri::command]
pub async fn task_resolve_parent_wakeups_batch(
    window: tauri::WebviewWindow,
    ids: Vec<String>,
    run_id: String,
    outcome: String,
) -> Result<Vec<String>, String> {
    require_main(&window)?;
    let _action = crate::worker_host::task_action_guard().await?;
    manager()?.resolve_parent_wakeups_batch(&ids, &run_id, &outcome)
}
