//! Durable outbox for peer `send_message` replies and bounded peer discussion threads.
//!
//! Stores immutable terminal results, sender wakeup notifications, bounded
//! question-budget threads, and per-peer mute preferences inside single SQLite
//! transactions under `plugin_kv` (`$ccgui-peer-reply-outbox`, `$ccgui-peer-threads`,
//! `$ccgui-peer-muted`), keeping the database schema contract unchanged while
//! surviving cold restarts. Never borrows managed-task `branch_id` authority and
//! never replays uncertain (`starting`) native deliveries on startup.

use std::sync::Arc;
use rusqlite::params;
use serde::{Deserialize, Serialize};

const NAMESPACE: &str = "$ccgui-peer-reply-outbox";
const THREAD_NAMESPACE: &str = "$ccgui-peer-threads";
const MUTE_NAMESPACE: &str = "$ccgui-peer-muted";

const MAX_SETTLED_RETAINED: usize = 128;
const MAX_CLOSED_THREADS_RETAINED: usize = 128;
const MAX_REPLY_CHARS: usize = 65_536;
const MAX_ERROR_CHARS: usize = 1024;
const MAX_FIELD_CHARS: usize = 4096;

pub const DEFAULT_RPC_ROUNDS: u32 = 16;
pub const MAX_INITIAL_ROUNDS: u32 = 24;
pub const MAX_HUMAN_EXTENDED_ROUNDS: u32 = 24;
const AUTO_EXTEND_STEP: u32 = 8;
pub const MAX_THREAD_INFO_MESSAGES: u32 = 32;
pub const MAX_THREAD_AUTO_WAKEUPS: u32 = 32;
pub const MAX_THREAD_TOTAL_BYTES: u64 = 4 * 1024 * 1024; // 4 MiB
pub const THREAD_TTL_MS: i64 = 2 * 60 * 60 * 1000; // 2 hours

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeerParticipant {
    pub engine: String,
    pub session_id: String,
    pub workspace_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeerReplyNotice {
    pub id: String,
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    pub sender: PeerParticipant,
    pub target: PeerParticipant,
    /// `"waiting" | "pending" | "starting" | "delivered" | "consumed" | "attached" | "dismissed" | "cancelled" | "unknown"`
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_run_id: Option<String>,
    /// `"completed" | "failed" | "unknown"` once the target reply has settled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_text: Option<String>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeerThread {
    pub thread_id: String,
    pub root_request_id: String,
    pub initiator: PeerParticipant,
    pub peer: PeerParticipant,
    /// `"open" | "closed_budget" | "closed_user" | "closed_expired"`
    pub state: String,
    pub questions_used: u32,
    pub max_questions: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_answer_for: Option<String>,
    pub info_messages_used: u32,
    pub total_bytes_used: u64,
    pub auto_wakeups_used: u32,
    pub expires_at: i64,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub admitted_requests: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PeerThreadAdmitResult {
    pub thread: PeerThread,
    pub question_consumed: bool,
    pub remaining_questions: u32,
    pub is_final_round: bool,
    pub peer_originated_turn: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PeerMuteEntry {
    pub key: String,
    pub peer: PeerParticipant,
    pub muted_at: i64,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn normalize_workspace_key(path: &str) -> String {
    let trimmed = path.trim();
    if cfg!(windows) || (trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':') {
        let mut s = trimmed.replace('/', "\\");
        while s.len() > 3 && s.ends_with('\\') {
            s.pop();
        }
        s.to_ascii_lowercase()
    } else {
        let mut s = trimmed.to_string();
        while s.len() > 1 && s.ends_with('/') {
            s.pop();
        }
        s
    }
}

fn same_participant(a: &PeerParticipant, b: &PeerParticipant) -> bool {
    a.engine == b.engine
        && a.session_id == b.session_id
        && normalize_workspace_key(&a.workspace_path) == normalize_workspace_key(&b.workspace_path)
}

fn participant_key(p: &PeerParticipant) -> String {
    format!(
        "{}\u{1f}{}\u{1f}{}",
        p.engine,
        p.session_id,
        normalize_workspace_key(&p.workspace_path)
    )
}

fn valid_scoped_id(id: &str) -> Result<(), String> {
    let hex = id
        .strip_prefix("cross:")
        .ok_or_else(|| "Invalid peer reply id".to_string())?;
    if hex.len() != 64 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err("Invalid peer reply id".into());
    }
    Ok(())
}

fn valid_token(value: &str, max_len: usize, field: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > max_len
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
    {
        return Err(format!("Invalid peer reply {field}"));
    }
    Ok(())
}

fn validate_participant(participant: &PeerParticipant, role: &str) -> Result<PeerParticipant, String> {
    for (name, val) in [
        ("engine", participant.engine.as_str()),
        ("sessionId", participant.session_id.as_str()),
        ("workspacePath", participant.workspace_path.as_str()),
    ] {
        if val.trim().is_empty()
            || val.chars().count() > MAX_FIELD_CHARS
            || val.chars().any(char::is_control)
        {
            return Err(format!("Invalid peer reply {role}.{name}"));
        }
    }
    let title = participant
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(512).collect::<String>());
    Ok(PeerParticipant {
        engine: participant.engine.clone(),
        session_id: participant.session_id.clone(),
        workspace_path: participant.workspace_path.clone(),
        title,
    })
}

fn clip_chars(text: &str, limit: usize) -> (String, bool) {
    let mut out = String::new();
    let mut count = 0usize;
    for ch in text.chars() {
        if count >= limit {
            return (out, true);
        }
        out.push(ch);
        count += 1;
    }
    (out, false)
}

fn is_settled_state(state: &str) -> bool {
    matches!(state, "delivered" | "consumed" | "dismissed" | "cancelled")
}

fn is_active_surface_state(state: &str) -> bool {
    matches!(state, "pending" | "starting" | "attached" | "unknown")
}

fn load_one(conn: &rusqlite::Connection, id: &str) -> Result<Option<PeerReplyNotice>, String> {
    let raw: Option<String> = match conn.query_row(
        "SELECT value FROM plugin_kv WHERE plugin_id=?1 AND key=?2",
        params![NAMESPACE, id],
        |r| r.get(0),
    ) {
        Ok(v) => Some(v),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(e) => return Err(e.to_string()),
    };
    match raw {
        Some(text) => serde_json::from_str::<PeerReplyNotice>(&text)
            .map(Some)
            .map_err(|_| "Corrupted peer reply outbox entry".to_string()),
        None => Ok(None),
    }
}

fn load_all(conn: &rusqlite::Connection) -> Result<Vec<PeerReplyNotice>, String> {
    let mut stmt = conn
        .prepare("SELECT value FROM plugin_kv WHERE plugin_id=?1")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([NAMESPACE], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        let raw = row.map_err(|e| e.to_string())?;
        if let Ok(notice) = serde_json::from_str::<PeerReplyNotice>(&raw) {
            out.push(notice);
        }
    }
    Ok(out)
}

fn save_one(conn: &rusqlite::Connection, notice: &PeerReplyNotice) -> Result<(), String> {
    let raw = serde_json::to_string(notice).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO plugin_kv(plugin_id,key,value) VALUES(?1,?2,?3)
         ON CONFLICT(plugin_id,key) DO UPDATE SET value=excluded.value",
        params![NAMESPACE, notice.id, raw],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn prune_settled(conn: &rusqlite::Connection) -> Result<(), String> {
    let mut settled: Vec<(String, i64)> = load_all(conn)?
        .into_iter()
        .filter(|n| is_settled_state(&n.state))
        .map(|n| (n.id, n.updated_at))
        .collect();
    if settled.len() <= MAX_SETTLED_RETAINED {
        return Ok(());
    }
    settled.sort_by(|a, b| b.1.cmp(&a.1));
    for (id, _) in settled.into_iter().skip(MAX_SETTLED_RETAINED) {
        conn.execute(
            "DELETE FROM plugin_kv WHERE plugin_id=?1 AND key=?2",
            params![NAMESPACE, id],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn load_thread(conn: &rusqlite::Connection, thread_id: &str) -> Result<Option<PeerThread>, String> {
    let raw: Option<String> = match conn.query_row(
        "SELECT value FROM plugin_kv WHERE plugin_id=?1 AND key=?2",
        params![THREAD_NAMESPACE, thread_id],
        |r| r.get(0),
    ) {
        Ok(v) => Some(v),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(e) => return Err(e.to_string()),
    };
    match raw {
        Some(text) => serde_json::from_str::<PeerThread>(&text)
            .map(Some)
            .map_err(|_| "Corrupted peer thread entry".to_string()),
        None => Ok(None),
    }
}

fn load_all_threads(conn: &rusqlite::Connection) -> Result<Vec<PeerThread>, String> {
    let mut stmt = conn
        .prepare("SELECT value FROM plugin_kv WHERE plugin_id=?1")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([THREAD_NAMESPACE], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        let raw = row.map_err(|e| e.to_string())?;
        if let Ok(thread) = serde_json::from_str::<PeerThread>(&raw) {
            out.push(thread);
        }
    }
    Ok(out)
}

fn save_thread(conn: &rusqlite::Connection, thread: &PeerThread) -> Result<(), String> {
    let raw = serde_json::to_string(thread).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO plugin_kv(plugin_id,key,value) VALUES(?1,?2,?3)
         ON CONFLICT(plugin_id,key) DO UPDATE SET value=excluded.value",
        params![THREAD_NAMESPACE, thread.thread_id, raw],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn prune_closed_threads(conn: &rusqlite::Connection) -> Result<(), String> {
    let mut closed: Vec<(String, i64)> = load_all_threads(conn)?
        .into_iter()
        .filter(|t| t.state != "open")
        .map(|t| (t.thread_id, t.updated_at))
        .collect();
    if closed.len() <= MAX_CLOSED_THREADS_RETAINED {
        return Ok(());
    }
    closed.sort_by(|a, b| b.1.cmp(&a.1));
    for (tid, _) in closed.into_iter().skip(MAX_CLOSED_THREADS_RETAINED) {
        conn.execute(
            "DELETE FROM plugin_kv WHERE plugin_id=?1 AND key=?2",
            params![THREAD_NAMESPACE, tid],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn load_all_mutes(conn: &rusqlite::Connection) -> Result<Vec<PeerMuteEntry>, String> {
    let mut stmt = conn
        .prepare("SELECT value FROM plugin_kv WHERE plugin_id=?1")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([MUTE_NAMESPACE], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        let raw = row.map_err(|e| e.to_string())?;
        if let Ok(entry) = serde_json::from_str::<PeerMuteEntry>(&raw) {
            out.push(entry);
        }
    }
    Ok(out)
}

fn is_peer_muted_in_tx(conn: &rusqlite::Connection, peer: &PeerParticipant) -> Result<bool, String> {
    let key = participant_key(peer);
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM plugin_kv WHERE plugin_id=?1 AND key=?2)",
            params![MUTE_NAMESPACE, key],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    Ok(exists)
}

/// Find the originating thread if `sender_run_id` belongs to a delivered peer-reply wakeup turn.
fn find_peer_wakeup_thread_in_tx(
    conn: &rusqlite::Connection,
    sender_run_id: &str,
    sender: &PeerParticipant,
) -> Result<Option<String>, String> {
    if sender_run_id.is_empty() {
        return Ok(None);
    }
    for notice in load_all(conn)? {
        if notice.delivery_run_id.as_deref() == Some(sender_run_id)
            && same_participant(&notice.sender, sender)
        {
            return Ok(Some(notice.thread_id.unwrap_or(notice.id)));
        }
    }
    Ok(None)
}

/// Cold-startup recovery: an in-flight `starting` native wakeup whose ACK was
/// lost across crash becomes `unknown` and is never auto-replayed.
pub(crate) fn recover(db: &crate::db::Db) -> Result<(), String> {
    let conn = db.0.lock();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let now = now_ms();
    for mut notice in load_all(&tx)? {
        if notice.state == "starting" {
            notice.state = "unknown".into();
            notice.updated_at = now;
            save_one(&tx, &notice)?;
        }
    }
    tx.commit().map_err(|e| e.to_string())
}

/// Only an active in-flight native wakeup send (`starting`) blocks shutdown.
/// Durable `pending` / `attached` / `unknown` items survive restart safely.
pub(crate) fn has_shutdown_activity(db: &crate::db::Db) -> Result<bool, String> {
    let conn = db.0.lock();
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM plugin_kv WHERE plugin_id=?1 AND
         CASE WHEN json_valid(value) THEN COALESCE(json_extract(value,'$.state'), '') = 'starting'
         ELSE 0 END)",
        [NAMESPACE],
        |row| row.get(0),
    )
    .map_err(|_| "Peer reply outbox activity unavailable".to_string())
}

pub(crate) fn register_waiting_db(
    db: &crate::db::Db,
    id: &str,
    request_id: &str,
    thread_id: Option<&str>,
    sender: &PeerParticipant,
    target: &PeerParticipant,
    now: i64,
) -> Result<PeerReplyNotice, String> {
    valid_scoped_id(id)?;
    valid_token(request_id, 64, "request_id")?;
    if let Some(tid) = thread_id {
        valid_token(tid, 128, "thread_id")?;
    }
    let sender = validate_participant(sender, "sender")?;
    let target = validate_participant(target, "target")?;

    let conn = db.0.lock();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    if let Some(existing) = load_one(&tx, id)? {
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(existing);
    }
    let notice = PeerReplyNotice {
        id: id.into(),
        request_id: request_id.into(),
        thread_id: thread_id.map(str::to_string),
        sender,
        target,
        state: "waiting".into(),
        delivery_run_id: None,
        outcome: None,
        reply_text: None,
        truncated: false,
        error: None,
        created_at: now,
        updated_at: now,
    };
    save_one(&tx, &notice)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(notice)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn commit_result_db(
    db: &crate::db::Db,
    id: &str,
    request_id: &str,
    thread_id: Option<&str>,
    sender: &PeerParticipant,
    target: &PeerParticipant,
    outcome: &str,
    reply_text: Option<&str>,
    truncated: bool,
    error: Option<&str>,
    now: i64,
) -> Result<PeerReplyNotice, String> {
    valid_scoped_id(id)?;
    valid_token(request_id, 64, "request_id")?;
    if let Some(tid) = thread_id {
        valid_token(tid, 128, "thread_id")?;
    }
    if !matches!(outcome, "completed" | "failed" | "unknown") {
        return Err("Invalid peer reply outcome".into());
    }
    let sender = validate_participant(sender, "sender")?;
    let target = validate_participant(target, "target")?;

    let (clipped_reply, reply_clipped) = match reply_text {
        Some(text) => {
            let (c, t) = clip_chars(text, MAX_REPLY_CHARS);
            (Some(c), t)
        }
        None => (None, false),
    };
    let clipped_error = error.map(|e| clip_chars(e, MAX_ERROR_CHARS).0);

    let conn = db.0.lock();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;

    // Settle pending_answer_for on the owning thread in the same transaction.
    let settle_thread_answer = |tx: &rusqlite::Transaction<'_>, tid: Option<&str>| -> Result<(), String> {
        let Some(tid) = tid else { return Ok(()); };
        if let Some(mut thread) = load_thread(tx, tid)? {
            if thread.pending_answer_for.as_deref() == Some(id) {
                thread.pending_answer_for = None;
                if thread.state == "open" && thread.questions_used >= MAX_HUMAN_EXTENDED_ROUNDS {
                    thread.state = "closed_budget".into();
                }
                thread.updated_at = now;
                save_thread(tx, &thread)?;
                prune_closed_threads(tx)?;
            }
        }
        Ok(())
    };

    if let Some(mut existing) = load_one(&tx, id)? {
        if is_settled_state(&existing.state)
            || existing.state == "attached"
            || existing.outcome.is_some()
        {
            tx.commit().map_err(|e| e.to_string())?;
            return Ok(existing);
        }
        let resolved_tid = existing
            .thread_id
            .clone()
            .or_else(|| thread_id.map(str::to_string));
        existing.thread_id = resolved_tid.clone();
        existing.outcome = Some(outcome.into());
        existing.reply_text = clipped_reply;
        existing.truncated = truncated || reply_clipped;
        existing.error = clipped_error;
        existing.state = "pending".into();
        existing.updated_at = now;
        if existing.sender.title.is_none() {
            existing.sender.title = sender.title;
        }
        if existing.target.title.is_none() {
            existing.target.title = target.title;
        }
        save_one(&tx, &existing)?;
        settle_thread_answer(&tx, resolved_tid.as_deref())?;
        prune_settled(&tx)?;
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(existing);
    }

    let notice = PeerReplyNotice {
        id: id.into(),
        request_id: request_id.into(),
        thread_id: thread_id.map(str::to_string),
        sender,
        target,
        state: "pending".into(),
        delivery_run_id: None,
        outcome: Some(outcome.into()),
        reply_text: clipped_reply,
        truncated: truncated || reply_clipped,
        error: clipped_error,
        created_at: now,
        updated_at: now,
    };
    save_one(&tx, &notice)?;
    settle_thread_answer(&tx, thread_id)?;
    prune_settled(&tx)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(notice)
}

pub(crate) fn list_active_db(db: &crate::db::Db) -> Result<Vec<PeerReplyNotice>, String> {
    let conn = db.0.lock();
    let mut items: Vec<PeerReplyNotice> = load_all(&conn)?
        .into_iter()
        .filter(|n| is_active_surface_state(&n.state))
        .collect();
    items.sort_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)));
    Ok(items)
}

pub(crate) fn consume_sync_db(db: &crate::db::Db, id: &str, now: i64) -> Result<bool, String> {
    valid_scoped_id(id)?;
    let conn = db.0.lock();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let Some(mut notice) = load_one(&tx, id)? else {
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(false);
    };
    if !matches!(
        notice.state.as_str(),
        "waiting" | "pending" | "attached" | "unknown"
    ) {
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(false);
    }
    notice.state = "consumed".into();
    notice.delivery_run_id = None;
    notice.updated_at = now;
    save_one(&tx, &notice)?;
    prune_settled(&tx)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(true)
}

pub(crate) fn claim_db(
    db: &crate::db::Db,
    id: &str,
    delivery_run_id: &str,
    now: i64,
) -> Result<bool, String> {
    valid_scoped_id(id)?;
    valid_token(delivery_run_id, 128, "delivery_run_id")?;
    let conn = db.0.lock();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let Some(mut notice) = load_one(&tx, id)? else {
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(false);
    };
    if notice.state != "pending" {
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(false);
    }
    // Enforce mute and per-thread auto-wakeup fuse inside the same transaction.
    if is_peer_muted_in_tx(&tx, &notice.target)? {
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(false);
    }
    if let Some(tid) = notice.thread_id.as_deref() {
        if let Some(mut thread) = load_thread(&tx, tid)? {
            if thread.state == "closed_user" || thread.auto_wakeups_used >= MAX_THREAD_AUTO_WAKEUPS {
                tx.commit().map_err(|e| e.to_string())?;
                return Ok(false);
            }
            thread.auto_wakeups_used += 1;
            thread.updated_at = now;
            save_thread(&tx, &thread)?;
        }
    }
    notice.state = "starting".into();
    notice.delivery_run_id = Some(delivery_run_id.into());
    notice.updated_at = now;
    save_one(&tx, &notice)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(true)
}

pub(crate) fn resolve_db(
    db: &crate::db::Db,
    id: &str,
    delivery_run_id: &str,
    outcome: &str,
    now: i64,
) -> Result<bool, String> {
    valid_scoped_id(id)?;
    valid_token(delivery_run_id, 128, "delivery_run_id")?;
    if !matches!(outcome, "delivered" | "retry" | "unknown" | "cancelled") {
        return Err("Invalid peer reply resolve outcome".into());
    }
    let conn = db.0.lock();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let Some(mut notice) = load_one(&tx, id)? else {
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(false);
    };
    if outcome == "cancelled" && notice.state == "pending" {
        notice.state = "cancelled".into();
        notice.delivery_run_id = None;
        notice.updated_at = now;
        save_one(&tx, &notice)?;
        prune_settled(&tx)?;
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(true);
    }
    if notice.state != "starting" || notice.delivery_run_id.as_deref() != Some(delivery_run_id) {
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(false);
    }
    match outcome {
        "retry" => {
            notice.state = "pending".into();
            notice.delivery_run_id = None;
        }
        "delivered" => {
            notice.state = "delivered".into();
        }
        "unknown" => {
            notice.state = "unknown".into();
        }
        "cancelled" => {
            notice.state = "cancelled".into();
            notice.delivery_run_id = None;
        }
        _ => unreachable!(),
    }
    notice.updated_at = now;
    save_one(&tx, &notice)?;
    prune_settled(&tx)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(true)
}

pub(crate) fn user_action_db(
    db: &crate::db::Db,
    id: &str,
    action: &str,
    now: i64,
) -> Result<Option<PeerReplyNotice>, String> {
    valid_scoped_id(id)?;
    if !matches!(action, "attach_next" | "detach_next" | "dismiss") {
        return Err("Invalid peer reply user action".into());
    }
    let conn = db.0.lock();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let Some(mut notice) = load_one(&tx, id)? else {
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(None);
    };
    let next_state = match action {
        "attach_next" => match notice.state.as_str() {
            "pending" | "unknown" => Some("attached"),
            "attached" => None,
            _ => return Err("Peer reply cannot be attached in its current state".into()),
        },
        "detach_next" => match notice.state.as_str() {
            "attached" => Some("pending"),
            "pending" => None,
            _ => return Err("Peer reply is not attached".into()),
        },
        "dismiss" => match notice.state.as_str() {
            "pending" | "attached" | "unknown" => Some("dismissed"),
            "dismissed" => None,
            _ => return Err("Peer reply cannot be dismissed in its current state".into()),
        },
        _ => unreachable!(),
    };
    if let Some(state) = next_state {
        notice.state = state.into();
        notice.delivery_run_id = None;
        notice.updated_at = now;
        save_one(&tx, &notice)?;
        prune_settled(&tx)?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(Some(notice))
}

/// Atomically admit a peer message under the two-layer bounded thread budget.
///
/// - Layer 1 (Question budget): each new question expecting a reply consumes 1
///   round and carries a guaranteed non-billed right to receive a final answer.
/// - Layer 2 (Anti-amplification fuses): zero-cost information message cap,
///   total byte cap, wall-clock TTL, and peer-wakeup turn confinement (cannot
///   escape thread or contact a third party).
#[allow(clippy::too_many_arguments)]
pub(crate) fn admit_thread_message_db(
    db: &crate::db::Db,
    scoped_id: &str,
    request_id: &str,
    sender: &PeerParticipant,
    target: &PeerParticipant,
    sender_run_id: &str,
    requested_thread_id: Option<&str>,
    intent: &str,
    expects_reply: bool,
    is_final_answer_for: Option<&str>,
    requested_max_rounds: Option<u32>,
    payload_bytes: u64,
    now: i64,
) -> Result<PeerThreadAdmitResult, String> {
    valid_scoped_id(scoped_id)?;
    valid_token(request_id, 64, "request_id")?;
    if let Some(tid) = requested_thread_id {
        valid_token(tid, 128, "thread_id")?;
    }
    if let Some(ans) = is_final_answer_for {
        valid_scoped_id(ans)?;
    }
    if !matches!(intent, "question" | "request" | "handoff" | "information") {
        return Err("Invalid peer thread intent".into());
    }
    if let Some(rounds) = requested_max_rounds {
        if rounds == 0 || rounds > MAX_INITIAL_ROUNDS {
            return Err(format!(
                "max_rounds must be between 1 and {MAX_INITIAL_ROUNDS}"
            ));
        }
    }
    let sender = validate_participant(sender, "sender")?;
    let target = validate_participant(target, "target")?;

    let conn = db.0.lock();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;

    // Detect whether the caller is currently inside a peer-reply wakeup turn.
    let enforced_thread_id = find_peer_wakeup_thread_in_tx(&tx, sender_run_id, &sender)?;
    let peer_originated_turn = enforced_thread_id.is_some();

    let resolved_thread_id = if let Some(enforced) = enforced_thread_id {
        if let Some(req_tid) = requested_thread_id {
            if req_tid != enforced {
                return Err(format!(
                    "PEER_TURN_THREAD_MISMATCH: A peer-awakened turn must remain within thread {enforced}"
                ));
            }
        }
        enforced
    } else {
        requested_thread_id
            .map(str::to_string)
            .unwrap_or_else(|| scoped_id.to_string())
    };

    let existing = load_thread(&tx, &resolved_thread_id)?;

    if let Some(mut thread) = existing {
        // Verify participants match the fixed pair (never expand to a third party).
        let matches_pair = (same_participant(&sender, &thread.initiator)
            && same_participant(&target, &thread.peer))
            || (same_participant(&sender, &thread.peer)
                && same_participant(&target, &thread.initiator));
        if !matches_pair {
            return Err(if peer_originated_turn {
                "PEER_TURN_THIRD_PARTY_FORBIDDEN: Peer-awakened turns cannot contact a third chat; report back to the user instead".into()
            } else {
                "THREAD_PARTICIPANT_MISMATCH: Thread belongs to a different pair of chats".into()
            });
        }

        // Strict idempotency: retrying the same scoped_id never re-bills budget.
        if thread.admitted_requests.iter().any(|id| id == scoped_id) {
            let remaining = thread.max_questions.saturating_sub(thread.questions_used);
            tx.commit().map_err(|e| e.to_string())?;
            return Ok(PeerThreadAdmitResult {
                is_final_round: thread.questions_used >= MAX_HUMAN_EXTENDED_ROUNDS,
                remaining_questions: remaining,
                question_consumed: false,
                peer_originated_turn,
                thread,
            });
        }

        // Wall-clock TTL check.
        if thread.state == "open" && now > thread.expires_at {
            thread.state = "closed_expired".into();
            thread.updated_at = now;
            save_thread(&tx, &thread)?;
        }

        // Check whether this message is a guaranteed final answer to the currently pending question.
        let fulfills_pending = is_final_answer_for.is_some()
            && thread.pending_answer_for.as_deref() == is_final_answer_for;

        if thread.state == "closed_user" {
            tx.commit().map_err(|e| e.to_string())?;
            return Err("THREAD_CLOSED_BY_USER: This discussion thread was stopped by the human".into());
        }
        if thread.state == "closed_expired" && !fulfills_pending {
            tx.commit().map_err(|e| e.to_string())?;
            return Err("THREAD_EXPIRED: This discussion thread exceeded its wall-clock TTL".into());
        }
        if thread.total_bytes_used.saturating_add(payload_bytes) > MAX_THREAD_TOTAL_BYTES {
            tx.commit().map_err(|e| e.to_string())?;
            return Err("THREAD_BYTE_LIMIT: Thread payload budget reached; summarize and report to the human".into());
        }

        let mut question_consumed = false;
        if fulfills_pending {
            thread.pending_answer_for = None;
            if thread.state == "open" && thread.questions_used >= MAX_HUMAN_EXTENDED_ROUNDS {
                thread.state = "closed_budget".into();
            }
        } else if intent == "information" || !expects_reply {
            if thread.state == "closed_budget" && thread.max_questions < MAX_HUMAN_EXTENDED_ROUNDS {
                thread.max_questions = thread
                    .max_questions
                    .saturating_add(AUTO_EXTEND_STEP)
                    .min(MAX_HUMAN_EXTENDED_ROUNDS);
                thread.state = "open".into();
                thread.expires_at = now.saturating_add(THREAD_TTL_MS);
            }
            if thread.state != "open" {
                tx.commit().map_err(|e| e.to_string())?;
                return Err(format!(
                    "THREAD_BUDGET_EXHAUSTED: Thread {resolved_thread_id} is closed ({}) — summarize conclusions and continue locally",
                    thread.state
                ));
            }
            if thread.info_messages_used >= MAX_THREAD_INFO_MESSAGES {
                tx.commit().map_err(|e| e.to_string())?;
                return Err("THREAD_INFO_LIMIT: Too many zero-cost updates in this thread; summarize and continue locally".into());
            }
            thread.info_messages_used += 1;
        } else {
            // New question expecting a reply: automatically expand budget within the hard anti-loop ceiling.
            if matches!(thread.state.as_str(), "open" | "closed_budget")
                && thread.questions_used >= thread.max_questions
                && thread.max_questions < MAX_HUMAN_EXTENDED_ROUNDS
            {
                thread.max_questions = thread
                    .max_questions
                    .max(thread.questions_used)
                    .saturating_add(AUTO_EXTEND_STEP)
                    .min(MAX_HUMAN_EXTENDED_ROUNDS);
                thread.state = "open".into();
                thread.expires_at = now.saturating_add(THREAD_TTL_MS);
            }
            if thread.state != "open" || thread.questions_used >= thread.max_questions {
                if thread.state == "open" && thread.pending_answer_for.is_none() {
                    thread.state = "closed_budget".into();
                    thread.updated_at = now;
                    save_thread(&tx, &thread)?;
                }
                tx.commit().map_err(|e| e.to_string())?;
                return Err(format!(
                    "THREAD_BUDGET_EXHAUSTED: Safety round limit reached ({}/{}) for thread {}; summarize current conclusions and report directly to the user",
                    thread.questions_used, thread.max_questions, resolved_thread_id
                ));
            }
            thread.questions_used += 1;
            thread.pending_answer_for = Some(scoped_id.into());
            question_consumed = true;
        }

        thread.total_bytes_used = thread.total_bytes_used.saturating_add(payload_bytes);
        thread.admitted_requests.push(scoped_id.into());
        thread.updated_at = now;
        save_thread(&tx, &thread)?;
        prune_closed_threads(&tx)?;
        let remaining = thread.max_questions.saturating_sub(thread.questions_used);
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(PeerThreadAdmitResult {
            is_final_round: thread.questions_used >= MAX_HUMAN_EXTENDED_ROUNDS,
            remaining_questions: remaining,
            question_consumed,
            peer_originated_turn,
            thread,
        });
    }

    // Creating a new thread. A peer-originated turn cannot create an unrelated new thread.
    if peer_originated_turn {
        return Err("PEER_TURN_THIRD_PARTY_FORBIDDEN: Peer-awakened turns cannot open a new thread; report back to the user instead".into());
    }
    if payload_bytes > MAX_THREAD_TOTAL_BYTES {
        return Err("THREAD_BYTE_LIMIT: Message exceeds thread byte budget".into());
    }

    let max_questions = requested_max_rounds.unwrap_or(DEFAULT_RPC_ROUNDS);
    let is_info = intent == "information" || !expects_reply;
    let thread = PeerThread {
        thread_id: resolved_thread_id,
        root_request_id: request_id.into(),
        initiator: sender,
        peer: target,
        state: "open".into(),
        questions_used: if is_info { 0 } else { 1 },
        max_questions,
        pending_answer_for: if is_info { None } else { Some(scoped_id.into()) },
        info_messages_used: if is_info { 1 } else { 0 },
        total_bytes_used: payload_bytes,
        auto_wakeups_used: 0,
        expires_at: now.saturating_add(THREAD_TTL_MS),
        created_at: now,
        updated_at: now,
        admitted_requests: vec![scoped_id.into()],
    };
    save_thread(&tx, &thread)?;
    prune_closed_threads(&tx)?;
    let remaining = thread.max_questions.saturating_sub(thread.questions_used);
    tx.commit().map_err(|e| e.to_string())?;
    Ok(PeerThreadAdmitResult {
        is_final_round: thread.questions_used >= MAX_HUMAN_EXTENDED_ROUNDS,
        remaining_questions: remaining,
        question_consumed: !is_info,
        peer_originated_turn: false,
        thread,
    })
}

pub(crate) fn list_threads_db(db: &crate::db::Db) -> Result<Vec<PeerThread>, String> {
    let conn = db.0.lock();
    let mut items = load_all_threads(&conn)?;
    items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(items)
}

/// Host-only human control: add +1/+3 rounds to a thread or terminate it cleanly.
pub(crate) fn adjust_thread_budget_db(
    db: &crate::db::Db,
    thread_id: &str,
    action: &str,
    add_rounds: Option<u32>,
    now: i64,
) -> Result<Option<PeerThread>, String> {
    valid_token(thread_id, 128, "thread_id")?;
    if !matches!(action, "add_rounds" | "close") {
        return Err("Invalid thread budget action".into());
    }
    let conn = db.0.lock();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    let Some(mut thread) = load_thread(&tx, thread_id)? else {
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(None);
    };
    match action {
        "close" => {
            thread.state = "closed_user".into();
            thread.updated_at = now;
        }
        "add_rounds" => {
            let delta = add_rounds.unwrap_or(1);
            if delta == 0 || delta > MAX_INITIAL_ROUNDS {
                return Err(format!("add_rounds must be between 1 and {MAX_INITIAL_ROUNDS}"));
            }
            if thread.state == "closed_user" {
                return Err("Cannot extend a thread that was terminated by the user".into());
            }
            let next_max = thread.max_questions.saturating_add(delta).min(MAX_HUMAN_EXTENDED_ROUNDS);
            if next_max == thread.max_questions {
                return Err(format!("Thread already reached hard ceiling ({MAX_HUMAN_EXTENDED_ROUNDS} rounds)"));
            }
            thread.max_questions = next_max;
            thread.state = "open".into();
            thread.expires_at = now.saturating_add(THREAD_TTL_MS);
            thread.updated_at = now;
        }
        _ => unreachable!(),
    }
    save_thread(&tx, &thread)?;
    prune_closed_threads(&tx)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(Some(thread))
}

pub(crate) fn list_mutes_db(db: &crate::db::Db) -> Result<Vec<PeerMuteEntry>, String> {
    let conn = db.0.lock();
    let mut items = load_all_mutes(&conn)?;
    items.sort_by(|a, b| b.muted_at.cmp(&a.muted_at));
    Ok(items)
}

pub(crate) fn set_mute_db(
    db: &crate::db::Db,
    peer: &PeerParticipant,
    muted: bool,
    now: i64,
) -> Result<Vec<PeerMuteEntry>, String> {
    let peer = validate_participant(peer, "peer")?;
    let key = participant_key(&peer);
    let conn = db.0.lock();
    let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    if muted {
        let entry = PeerMuteEntry {
            key: key.clone(),
            peer,
            muted_at: now,
        };
        let raw = serde_json::to_string(&entry).map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO plugin_kv(plugin_id,key,value) VALUES(?1,?2,?3)
             ON CONFLICT(plugin_id,key) DO UPDATE SET value=excluded.value",
            params![MUTE_NAMESPACE, key, raw],
        )
        .map_err(|e| e.to_string())?;
    } else {
        tx.execute(
            "DELETE FROM plugin_kv WHERE plugin_id=?1 AND key=?2",
            params![MUTE_NAMESPACE, key],
        )
        .map_err(|e| e.to_string())?;
    }
    let items = load_all_mutes(&tx)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(items)
}

#[tauri::command]
pub fn peer_reply_register(
    window: tauri::WebviewWindow,
    db: tauri::State<'_, Arc<crate::db::Db>>,
    id: String,
    request_id: String,
    thread_id: Option<String>,
    sender: PeerParticipant,
    target: PeerParticipant,
) -> Result<PeerReplyNotice, String> {
    crate::host_chat::main_only(window.label())?;
    register_waiting_db(&db, &id, &request_id, thread_id.as_deref(), &sender, &target, now_ms())
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn peer_reply_commit(
    window: tauri::WebviewWindow,
    db: tauri::State<'_, Arc<crate::db::Db>>,
    id: String,
    request_id: String,
    thread_id: Option<String>,
    sender: PeerParticipant,
    target: PeerParticipant,
    outcome: String,
    reply_text: Option<String>,
    truncated: Option<bool>,
    error: Option<String>,
) -> Result<PeerReplyNotice, String> {
    crate::host_chat::main_only(window.label())?;
    commit_result_db(
        &db,
        &id,
        &request_id,
        thread_id.as_deref(),
        &sender,
        &target,
        &outcome,
        reply_text.as_deref(),
        truncated.unwrap_or(false),
        error.as_deref(),
        now_ms(),
    )
}

#[tauri::command]
pub fn peer_reply_list(
    window: tauri::WebviewWindow,
    db: tauri::State<'_, Arc<crate::db::Db>>,
) -> Result<Vec<PeerReplyNotice>, String> {
    crate::host_chat::main_only(window.label())?;
    list_active_db(&db)
}

#[tauri::command]
pub fn peer_reply_consume_sync(
    window: tauri::WebviewWindow,
    db: tauri::State<'_, Arc<crate::db::Db>>,
    id: String,
) -> Result<bool, String> {
    crate::host_chat::main_only(window.label())?;
    consume_sync_db(&db, &id, now_ms())
}

#[tauri::command]
pub fn peer_reply_claim(
    window: tauri::WebviewWindow,
    db: tauri::State<'_, Arc<crate::db::Db>>,
    id: String,
    delivery_run_id: String,
) -> Result<bool, String> {
    crate::host_chat::main_only(window.label())?;
    claim_db(&db, &id, &delivery_run_id, now_ms())
}

#[tauri::command]
pub fn peer_reply_resolve(
    window: tauri::WebviewWindow,
    db: tauri::State<'_, Arc<crate::db::Db>>,
    id: String,
    delivery_run_id: String,
    outcome: String,
) -> Result<bool, String> {
    crate::host_chat::main_only(window.label())?;
    resolve_db(&db, &id, &delivery_run_id, &outcome, now_ms())
}

#[tauri::command]
pub fn peer_reply_user_action(
    window: tauri::WebviewWindow,
    db: tauri::State<'_, Arc<crate::db::Db>>,
    id: String,
    action: String,
) -> Result<Option<PeerReplyNotice>, String> {
    crate::host_chat::main_only(window.label())?;
    user_action_db(&db, &id, &action, now_ms())
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn peer_thread_admit(
    window: tauri::WebviewWindow,
    db: tauri::State<'_, Arc<crate::db::Db>>,
    scoped_id: String,
    request_id: String,
    sender: PeerParticipant,
    target: PeerParticipant,
    sender_run_id: String,
    requested_thread_id: Option<String>,
    intent: String,
    expects_reply: bool,
    is_final_answer_for: Option<String>,
    requested_max_rounds: Option<u32>,
    payload_bytes: u64,
) -> Result<PeerThreadAdmitResult, String> {
    crate::host_chat::main_only(window.label())?;
    admit_thread_message_db(
        &db,
        &scoped_id,
        &request_id,
        &sender,
        &target,
        &sender_run_id,
        requested_thread_id.as_deref(),
        &intent,
        expects_reply,
        is_final_answer_for.as_deref(),
        requested_max_rounds,
        payload_bytes,
        now_ms(),
    )
}

#[tauri::command]
pub fn peer_thread_list(
    window: tauri::WebviewWindow,
    db: tauri::State<'_, Arc<crate::db::Db>>,
) -> Result<Vec<PeerThread>, String> {
    crate::host_chat::main_only(window.label())?;
    list_threads_db(&db)
}

#[tauri::command]
pub fn peer_thread_adjust_budget(
    window: tauri::WebviewWindow,
    db: tauri::State<'_, Arc<crate::db::Db>>,
    thread_id: String,
    action: String,
    add_rounds: Option<u32>,
) -> Result<Option<PeerThread>, String> {
    crate::host_chat::main_only(window.label())?;
    adjust_thread_budget_db(&db, &thread_id, &action, add_rounds, now_ms())
}

#[tauri::command]
pub fn peer_mute_list(
    window: tauri::WebviewWindow,
    db: tauri::State<'_, Arc<crate::db::Db>>,
) -> Result<Vec<PeerMuteEntry>, String> {
    crate::host_chat::main_only(window.label())?;
    list_mutes_db(&db)
}

#[tauri::command]
pub fn peer_mute_set(
    window: tauri::WebviewWindow,
    db: tauri::State<'_, Arc<crate::db::Db>>,
    peer: PeerParticipant,
    muted: bool,
) -> Result<Vec<PeerMuteEntry>, String> {
    crate::host_chat::main_only(window.label())?;
    set_mute_db(&db, &peer, muted, now_ms())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(ch: char) -> String {
        format!("cross:{}", ch.to_string().repeat(64))
    }

    fn participant(engine: &str, sid: &str) -> PeerParticipant {
        PeerParticipant {
            engine: engine.into(),
            session_id: sid.into(),
            workspace_path: "G:/workspace".into(),
            title: Some(format!("Chat {sid}")),
        }
    }

    #[test]
    fn commit_seals_immutable_result_and_survives_idempotent_retries() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let a = participant("codex", "a");
        let b = participant("agy", "b");
        let key = id('1');

        let w = register_waiting_db(&db, &key, "req-1", Some(&key), &a, &b, 100).unwrap();
        assert_eq!(w.state, "waiting");
        assert!(list_active_db(&db).unwrap().is_empty());

        let committed = commit_result_db(
            &db,
            &key,
            "req-1",
            Some(&key),
            &a,
            &b,
            "completed",
            Some("交接已完成"),
            false,
            None,
            200,
        )
        .unwrap();
        assert_eq!(committed.state, "pending");
        assert_eq!(committed.reply_text.as_deref(), Some("交接已完成"));
        assert_eq!(list_active_db(&db).unwrap().len(), 1);

        let again = commit_result_db(
            &db,
            &key,
            "req-1",
            Some(&key),
            &a,
            &b,
            "failed",
            Some("overwrite"),
            false,
            Some("err"),
            300,
        )
        .unwrap();
        assert_eq!(again.outcome.as_deref(), Some("completed"));
        assert_eq!(again.reply_text.as_deref(), Some("交接已完成"));
    }

    #[test]
    fn sync_consume_and_async_claim_are_mutually_exclusive() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let a = participant("codex", "a");
        let b = participant("agy", "b");

        let k1 = id('a');
        commit_result_db(&db, &k1, "r1", None, &a, &b, "completed", Some("ok"), false, None, 10)
            .unwrap();
        assert!(consume_sync_db(&db, &k1, 20).unwrap());
        assert!(!claim_db(&db, &k1, "run-1", 30).unwrap());
        assert!(list_active_db(&db).unwrap().is_empty());

        let k2 = id('b');
        commit_result_db(&db, &k2, "r2", None, &a, &b, "completed", Some("ok2"), false, None, 10)
            .unwrap();
        assert!(claim_db(&db, &k2, "run-2", 20).unwrap());
        assert!(has_shutdown_activity(&db).unwrap());
        assert!(!consume_sync_db(&db, &k2, 30).unwrap());
        assert!(!claim_db(&db, &k2, "run-3", 40).unwrap());
        assert!(resolve_db(&db, &k2, "run-2", "delivered", 50).unwrap());
        assert!(!has_shutdown_activity(&db).unwrap());
        assert!(list_active_db(&db).unwrap().is_empty());
    }

    #[test]
    fn recovery_marks_in_flight_starting_unknown_without_replaying() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let a = participant("codex", "a");
        let b = participant("agy", "b");

        let k_start = id('c');
        let k_pend = id('d');
        commit_result_db(&db, &k_start, "rs", None, &a, &b, "completed", Some("res1"), false, None, 10)
            .unwrap();
        commit_result_db(&db, &k_pend, "rp", None, &a, &b, "completed", Some("res2"), false, None, 11)
            .unwrap();
        assert!(claim_db(&db, &k_start, "run-lost", 20).unwrap());

        recover(&db).unwrap();
        assert!(!has_shutdown_activity(&db).unwrap());
        let items = list_active_db(&db).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items.iter().find(|n| n.id == k_start).unwrap().state, "unknown");
        assert_eq!(items.iter().find(|n| n.id == k_pend).unwrap().state, "pending");
        assert!(!claim_db(&db, &k_start, "run-replay", 30).unwrap());
    }

    #[test]
    fn user_attach_detach_and_dismiss_transitions() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let a = participant("codex", "a");
        let b = participant("agy", "b");
        let key = id('e');
        commit_result_db(&db, &key, "re", None, &a, &b, "completed", Some("答案"), false, None, 10)
            .unwrap();

        let attached = user_action_db(&db, &key, "attach_next", 20).unwrap().unwrap();
        assert_eq!(attached.state, "attached");
        assert!(!claim_db(&db, &key, "run-bg", 25).unwrap());

        let detached = user_action_db(&db, &key, "detach_next", 30).unwrap().unwrap();
        assert_eq!(detached.state, "pending");

        let attached2 = user_action_db(&db, &key, "attach_next", 35).unwrap().unwrap();
        assert_eq!(attached2.state, "attached");
        assert!(consume_sync_db(&db, &key, 40).unwrap());
        assert!(list_active_db(&db).unwrap().is_empty());

        let k2 = id('f');
        commit_result_db(&db, &k2, "rf", None, &a, &b, "completed", Some("done"), false, None, 50)
            .unwrap();
        let dismissed = user_action_db(&db, &k2, "dismiss", 60).unwrap().unwrap();
        assert_eq!(dismissed.state, "dismissed");
        assert!(list_active_db(&db).unwrap().is_empty());
    }

    #[test]
    fn thread_question_budget_auto_extends_and_enforces_hard_ceiling_with_final_answer() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let a = participant("codex", "a");
        let b = participant("agy", "b");
        let q1 = id('1');
        let q2 = id('2');
        let ans2 = id('3');
        let q3 = id('4');

        // Default thread starts with 16 rounds without triggering early budget exhaustion.
        let q_def = id('9');
        let r_def = admit_thread_message_db(
            &db, &q_def, "req-def", &a, &b, "run-def", None, "question", true, None, None, 100, 900,
        )
        .unwrap();
        assert_eq!(r_def.thread.max_questions, DEFAULT_RPC_ROUNDS);
        assert_eq!(r_def.remaining_questions, DEFAULT_RPC_ROUNDS - 1);
        assert!(!r_def.is_final_round);

        // Thread started with small max_rounds=2 does not close after round 2 and auto-extends on round 3.
        let r1 = admit_thread_message_db(
            &db, &q1, "req-1", &a, &b, "run-a1", None, "question", true, None, Some(2), 120, 1000,
        )
        .unwrap();
        assert_eq!(r1.thread.questions_used, 1);
        assert_eq!(r1.remaining_questions, 1);
        assert!(!r1.is_final_round);
        assert!(r1.question_consumed);

        // Idempotent retry does not double-bill.
        let r1_dup = admit_thread_message_db(
            &db, &q1, "req-1", &a, &b, "run-a1", Some(&q1), "question", true, None, None, 120, 1005,
        )
        .unwrap();
        assert_eq!(r1_dup.thread.questions_used, 1);
        assert!(!r1_dup.question_consumed);

        // Round 2 of 2: stays open without falsely flagging final round.
        let r2 = admit_thread_message_db(
            &db, &q2, "req-2", &b, &a, "run-b1", Some(&q1), "question", true, None, None, 120, 1010,
        )
        .unwrap();
        assert_eq!(r2.thread.questions_used, 2);
        assert_eq!(r2.remaining_questions, 0);
        assert!(!r2.is_final_round);

        // Final answer for q2 clears pending_answer_for while keeping thread open below the 24-round hard ceiling.
        let a2 = admit_thread_message_db(
            &db, &ans2, "ans-2", &a, &b, "run-a2", Some(&q1), "information", false, Some(&q2), None, 100, 1020,
        )
        .unwrap();
        assert!(!a2.question_consumed);
        assert_eq!(a2.thread.state, "open");

        // Follow-up q3 automatically extends max_questions from 2 to 10 (+8) without manual user clicks.
        let r3 = admit_thread_message_db(
            &db, &q3, "req-3", &a, &b, "run-a3", Some(&q1), "question", true, None, None, 100, 1030,
        )
        .unwrap();
        assert_eq!(r3.thread.state, "open");
        assert_eq!(r3.thread.questions_used, 3);
        assert_eq!(r3.thread.max_questions, 10);

        // Continue automatically extending up to MAX_HUMAN_EXTENDED_ROUNDS (24); 25th question is blocked.
        for round in 4..=MAX_HUMAN_EXTENDED_ROUNDS {
            let qi = format!("cross:{:064x}", round + 100);
            let req = format!("req-{round}");
            let res = admit_thread_message_db(
                &db, &qi, &req, &a, &b, "run-loop", Some(&q1), "question", true, None, None, 64, 1030 + round as i64,
            )
            .unwrap();
            assert_eq!(res.is_final_round, round == MAX_HUMAN_EXTENDED_ROUNDS);
        }
        let ans_last = format!("cross:{:064x}", 200);
        let q_last = format!("cross:{:064x}", MAX_HUMAN_EXTENDED_ROUNDS + 100);
        let fin = admit_thread_message_db(
            &db, &ans_last, "ans-last", &b, &a, "run-fin", Some(&q1), "information", false, Some(&q_last), None, 64, 1200,
        )
        .unwrap();
        assert_eq!(fin.thread.state, "closed_budget");

        let err = admit_thread_message_db(
            &db, &id('5'), "req-25", &a, &b, "run-over", Some(&q1), "question", true, None, None, 64, 1210,
        )
        .unwrap_err();
        assert!(err.contains("THREAD_BUDGET_EXHAUSTED"));
    }

    #[test]
    fn peer_wakeup_turn_cannot_bypass_budget_or_contact_third_party() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let a = participant("codex", "a");
        let b = participant("agy", "b");
        let c = participant("claude", "c");
        let q1 = id('1');
        let q_third = id('2');
        let q_sneaky_new = id('3');

        // A opens 2-round thread with B, B replies, A is woken under run-wake-a.
        admit_thread_message_db(
            &db, &q1, "req-1", &a, &b, "run-human", None, "question", true, None, Some(2), 100, 1000,
        )
        .unwrap();
        commit_result_db(&db, &q1, "req-1", Some(&q1), &a, &b, "completed", Some("reply"), false, None, 1010)
            .unwrap();
        assert!(claim_db(&db, &q1, "run-wake-a", 1020).unwrap());
        assert!(resolve_db(&db, &q1, "run-wake-a", "delivered", 1025).unwrap());

        // Inside run-wake-a, trying to contact third party C is rejected.
        let third_err = admit_thread_message_db(
            &db, &q_third, "req-third", &a, &c, "run-wake-a", None, "question", true, None, Some(3), 100, 1030,
        )
        .unwrap_err();
        assert!(third_err.contains("PEER_TURN_THIRD_PARTY_FORBIDDEN"));

        // Inside run-wake-a, omitting thread_id still forces billing onto original thread q1!
        let bound = admit_thread_message_db(
            &db, &q_sneaky_new, "req-follow", &a, &b, "run-wake-a", None, "question", true, None, Some(8), 100, 1040,
        )
        .unwrap();
        assert!(bound.peer_originated_turn);
        assert_eq!(bound.thread.thread_id, q1);
        assert_eq!(bound.thread.questions_used, 2);
        assert_eq!(bound.thread.max_questions, 2);
    }

    #[test]
    fn muted_peer_blocks_auto_wakeup_claim_and_user_close_stops_thread() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let a = participant("codex", "a");
        let b = participant("agy", "b");
        let q1 = id('7');

        admit_thread_message_db(
            &db, &q1, "req-7", &a, &b, "run-h", None, "question", true, None, Some(3), 50, 1000,
        )
        .unwrap();
        commit_result_db(&db, &q1, "req-7", Some(&q1), &a, &b, "completed", Some("ok"), false, None, 1010)
            .unwrap();

        set_mute_db(&db, &b, true, 1020).unwrap();
        assert!(!claim_db(&db, &q1, "run-muted", 1030).unwrap());

        set_mute_db(&db, &b, false, 1040).unwrap();
        adjust_thread_budget_db(&db, &q1, "close", None, 1050).unwrap();
        assert!(!claim_db(&db, &q1, "run-closed", 1060).unwrap());
        let err = admit_thread_message_db(
            &db, &id('8'), "req-8", &a, &b, "run-h2", Some(&q1), "question", true, None, None, 50, 1070,
        )
        .unwrap_err();
        assert!(err.contains("THREAD_CLOSED_BY_USER"));
    }
}
