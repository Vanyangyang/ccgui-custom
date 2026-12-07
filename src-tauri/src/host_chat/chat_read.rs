//! Native read-only chat transcript reading and full-text search for host_chat MCP.
//! Runs directly against SQLite + local transcript files without requiring an open
//! desktop tab or spending target-model tokens.
use crate::db::Db;
use rmcp::schemars;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const READ_CHAT_DEFAULT_LIMIT: u32 = 20;
const READ_CHAT_MAX_LIMIT: u32 = 50;
const READ_CHAT_DEFAULT_MAX_CHARS: u32 = 16_000;
const READ_CHAT_MIN_MAX_CHARS: u32 = 1_000;
const READ_CHAT_MAX_MAX_CHARS: u32 = 32_000;
const SEARCH_CHATS_DEFAULT_LIMIT: u32 = 10;
const SEARCH_CHATS_MAX_LIMIT: u32 = 30;
const SEARCH_CHATS_MAX_OFFSET: u32 = 200;

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ReadChatArgs {
    /// Full saved session id or unique prefix (>=8 chars), from list_chats or search_chats.
    #[schemars(length(min = 8, max = 256))]
    pub session_id: String,
    /// Optional target engine selector ("claude" | "codex" | "agy" | "cursor" | ...).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 64))]
    pub engine: Option<String>,
    /// Optional target workspace path to disambiguate a prefix.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 4096))]
    pub workspace_path: Option<String>,
    /// Max messages to return (default 20, clamped to 1..=50).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 50))]
    pub limit: Option<u32>,
    /// Cursor for older messages (exclusive seq upper bound), matching `nextBeforeSeq`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before_seq: Option<i64>,
    /// Include compact tool-call rows (default false: only user & assistant text).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_tool_calls: Option<bool>,
    /// Max total characters across returned messages (default 16000, clamped 1000..=32000).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1000, max = 32000))]
    pub max_chars: Option<u32>,
}

#[derive(Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SearchChatsArgs {
    /// Full-text search query (trigram FTS5 for 3+ char tokens, LIKE fallback for shorter tokens).
    #[schemars(length(min = 1, max = 512))]
    pub query: String,
    /// Optional engine filter.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 64))]
    pub engine: Option<String>,
    /// Optional exact registered workspace path filter.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 4096))]
    pub workspace_path: Option<String>,
    /// Max hits to return (default 10, clamped to 1..=30).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 30))]
    pub limit: Option<u32>,
    /// Pagination offset (default 0, clamped 0..=200).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 200))]
    pub offset: Option<u32>,
}

pub(super) fn validate_read_chat(arguments: Value) -> Result<Value, String> {
    let mut args: ReadChatArgs =
        serde_json::from_value(arguments).map_err(|_| "Invalid read_chat arguments".to_string())?;
    super::bounded_origin(&args.session_id, 256, "target session id")?;
    if args.session_id.chars().count() < 8 {
        return Err("Target session id prefix must contain at least 8 characters".into());
    }
    if let Some(engine) = &args.engine {
        super::bounded_origin(engine, 64, "target engine")?;
    }
    if let Some(workspace) = &args.workspace_path {
        super::bounded_origin(workspace, 4096, "target workspace path")?;
    }
    let limit = args.limit.unwrap_or(READ_CHAT_DEFAULT_LIMIT);
    if limit == 0 {
        return Err("read_chat limit must be at least 1".into());
    }
    args.limit = Some(limit.min(READ_CHAT_MAX_LIMIT));
    if let Some(max_chars) = args.max_chars {
        args.max_chars = Some(max_chars.clamp(READ_CHAT_MIN_MAX_CHARS, READ_CHAT_MAX_MAX_CHARS));
    }
    serde_json::to_value(args).map_err(|_| "Encode read_chat arguments failed".into())
}

pub(super) fn validate_search_chats(arguments: Value) -> Result<Value, String> {
    let mut args: SearchChatsArgs = serde_json::from_value(arguments)
        .map_err(|_| "Invalid search_chats arguments".to_string())?;
    if args.query.trim().is_empty()
        || args.query.chars().count() > 512
        || args.query.chars().any(char::is_control)
    {
        return Err("search_chats query must be nonblank and at most 512 characters".into());
    }
    if let Some(engine) = &args.engine {
        super::bounded_origin(engine, 64, "target engine")?;
    }
    if let Some(workspace) = &args.workspace_path {
        super::bounded_origin(workspace, 4096, "target workspace path")?;
    }
    let limit = args.limit.unwrap_or(SEARCH_CHATS_DEFAULT_LIMIT);
    if limit == 0 {
        return Err("search_chats limit must be at least 1".into());
    }
    args.limit = Some(limit.min(SEARCH_CHATS_MAX_LIMIT));
    if let Some(offset) = args.offset {
        args.offset = Some(offset.min(SEARCH_CHATS_MAX_OFFSET));
    }
    serde_json::to_value(args).map_err(|_| "Encode search_chats arguments failed".into())
}

#[derive(Clone, Debug)]
struct ResolvedSession {
    engine: String,
    session_id: String,
    workspace_path: String,
    title: String,
    updated_at: Option<i64>,
}

fn norm_workspace(path: &str) -> String {
    let s = path.trim().replace('\\', "/");
    let stripped = s.trim_end_matches('/');
    if cfg!(windows) {
        stripped.to_ascii_lowercase()
    } else {
        stripped.to_string()
    }
}

fn is_local_unarchived_workspace(
    conn: &rusqlite::Connection,
    workspace_path: &str,
    archived_workspaces: &[String],
) -> Result<bool, String> {
    let target = norm_workspace(workspace_path);
    if archived_workspaces
        .iter()
        .any(|w| norm_workspace(w) == target)
    {
        return Ok(false);
    }
    let mut stmt = conn
        .prepare("SELECT path, meta FROM workspaces")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    for (path, meta) in rows {
        if norm_workspace(&path) == target {
            let is_remote = meta
                .as_deref()
                .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                .is_some_and(|v| v.get("wsl").is_some() || v.get("remote").is_some());
            return Ok(!is_remote);
        }
    }
    Ok(false)
}

fn resolve_local_session(
    db: &Db,
    session_id: &str,
    engine: Option<&str>,
    workspace_path: Option<&str>,
    archived_workspaces: &[String],
    denied: &crate::workspace_engine_access::DeniedSet,
) -> Result<ResolvedSession, String> {
    if workspace_path.is_some_and(|w| denied.denies_path(w)) {
        return Err("Unknown or unavailable local session_id".into());
    }
    let conn = db.0.lock();
    let mut stmt = conn
        .prepare(
            "SELECT s.engine, s.session_id, s.workspace_path,
                    COALESCE(NULLIF(s.custom_title, ''), NULLIF(at.title, ''), s.title),
                    s.updated_at
             FROM sessions s
             LEFT JOIN session_auto_titles at
               ON at.engine = s.engine AND at.session_id = s.session_id
             WHERE (s.session_id = ?1 OR s.session_id LIKE ?2 ESCAPE '\\')",
        )
        .map_err(|e| e.to_string())?;
    let mut prefix = String::with_capacity(session_id.len() + 1);
    for ch in session_id.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            prefix.push('\\');
        }
        prefix.push(ch);
    }
    prefix.push('%');
    let raw_rows = stmt
        .query_map(params![session_id, prefix], |r| {
            Ok(ResolvedSession {
                engine: r.get(0)?,
                session_id: r.get(1)?,
                workspace_path: r.get(2)?,
                title: r.get(3)?,
                updated_at: r.get(4)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    drop(stmt);

    let has_archives: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='session_archives')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(false);
    let mut candidates = Vec::new();
    for row in raw_rows {
        if engine.is_some_and(|e| row.engine != e) {
            continue;
        }
        if workspace_path.is_some_and(|w| norm_workspace(&row.workspace_path) != norm_workspace(w))
        {
            continue;
        }
        if denied.denies_session_in_db(&conn, &row.engine, &row.session_id, &row.workspace_path) {
            continue;
        }
        if has_archives {
            let archived: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM session_archives WHERE engine=?1 AND session_id=?2)",
                    params![row.engine, row.session_id],
                    |r| r.get(0),
                )
                .unwrap_or(false);
            if archived {
                continue;
            }
        }
        if !is_local_unarchived_workspace(&conn, &row.workspace_path, archived_workspaces)? {
            continue;
        }
        candidates.push(row);
    }
    let exact: Vec<_> = candidates
        .iter()
        .filter(|c| c.session_id == session_id)
        .cloned()
        .collect();
    let matched = if !exact.is_empty() { exact } else { candidates };
    match matched.len() {
        0 => Err("Unknown or unavailable local session_id".into()),
        1 => Ok(matched.into_iter().next().expect("single match")),
        _ => {
            let preview: Vec<_> = matched
                .iter()
                .take(5)
                .map(|c| format!("{}/{} ({})", c.engine, c.session_id, c.workspace_path))
                .collect();
            Err(format!(
                "Ambiguous session_id; specify exact engine and workspace_path. Matches: {}",
                preview.join(", ")
            ))
        }
    }
}

fn clip_chars(text: &str, max_chars: usize) -> (String, bool) {
    let count = text.chars().count();
    if count <= max_chars {
        return (text.to_string(), false);
    }
    let clipped: String = text.chars().take(max_chars).collect();
    (clipped, true)
}

fn encode_link_segment(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(*byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{:02X}", byte);
        }
    }
    out
}

pub(super) fn format_chat_link(engine: &str, session_id: &str) -> String {
    format!(
        "ccgui://chat/{}/{}",
        encode_link_segment(&engine.trim().to_ascii_lowercase()),
        encode_link_segment(session_id.trim()),
    )
}

pub(super) fn execute_read_chat(
    db: &Db,
    caller_engine: &str,
    arguments: Value,
) -> Result<Value, String> {
    let args: ReadChatArgs =
        serde_json::from_value(arguments).map_err(|_| "Invalid read_chat arguments".to_string())?;
    let settings = crate::settings::read_settings().unwrap_or_default();
    let denied = {
        let conn = db.0.lock();
        crate::workspace_engine_access::DeniedSet::from_map(
            &conn,
            &settings.workspace_denied_engines,
            caller_engine,
        )?
    };
    execute_read_chat_with_denied(db, args, &settings.archived_workspaces, &denied)
}

#[cfg(test)]
fn execute_read_chat_with_archived(
    db: &Db,
    args: ReadChatArgs,
    archived_workspaces: &[String],
) -> Result<Value, String> {
    execute_read_chat_with_denied(
        db,
        args,
        archived_workspaces,
        &crate::workspace_engine_access::DeniedSet::default(),
    )
}

fn execute_read_chat_with_denied(
    db: &Db,
    args: ReadChatArgs,
    archived_workspaces: &[String],
    denied: &crate::workspace_engine_access::DeniedSet,
) -> Result<Value, String> {
    let target = resolve_local_session(
        db,
        &args.session_id,
        args.engine.as_deref(),
        args.workspace_path.as_deref(),
        archived_workspaces,
        denied,
    )?;
    let limit = args.limit.unwrap_or(READ_CHAT_DEFAULT_LIMIT).clamp(1, READ_CHAT_MAX_LIMIT) as usize;
    let include_tools = args.include_tool_calls.unwrap_or(false);
    let max_chars = args
        .max_chars
        .unwrap_or(READ_CHAT_DEFAULT_MAX_CHARS)
        .clamp(READ_CHAT_MIN_MAX_CHARS, READ_CHAT_MAX_MAX_CHARS) as usize;
    // Over-fetch slightly when filtering out thinking/tool rows so `limit` visible turns can fill.
    let fetch_limit = if include_tools {
        limit.saturating_mul(2).min(120)
    } else {
        limit.saturating_mul(4).min(200)
    };
    let page = crate::history::reader::load_session_page_blocking(
        db,
        &target.engine,
        &target.session_id,
        Some(fetch_limit),
        args.before_seq,
    )?;

    let mut filtered = Vec::new();
    for msg in page.messages {
        let keep = match msg.role.as_str() {
            "user" | "assistant" => !msg.text.trim().is_empty(),
            "tool" if include_tools => !msg.text.trim().is_empty(),
            _ => false,
        };
        if keep {
            filtered.push(msg);
        }
    }
    let dropped_by_limit = filtered.len() > limit;
    if dropped_by_limit {
        let start = filtered.len() - limit;
        filtered = filtered.split_off(start);
    }

    // Keep newest messages first within `max_chars` budget, then restore chronological order.
    let mut kept_rev: Vec<Value> = Vec::with_capacity(filtered.len());
    let mut used_chars = 0usize;
    let mut truncated = false;
    for msg in filtered.into_iter().rev() {
        let remaining = max_chars.saturating_sub(used_chars);
        if remaining == 0 {
            truncated = true;
            break;
        }
        let per_msg_cap = remaining.min(if msg.role == "tool" { 600 } else { remaining });
        let (text, msg_truncated) = clip_chars(&msg.text, per_msg_cap);
        used_chars += text.chars().count();
        if msg_truncated {
            truncated = true;
        }
        kept_rev.push(json!({
            "seq": msg.seq,
            "role": msg.role,
            "text": text,
            "ts": msg.ts,
            "truncated": msg_truncated,
        }));
    }
    kept_rev.reverse();
    let has_more = page.next_before.is_some() || dropped_by_limit || truncated;
    let next_before_seq = if dropped_by_limit || truncated {
        kept_rev
            .first()
            .and_then(|m| m.get("seq"))
            .and_then(Value::as_i64)
            .or(page.next_before)
    } else {
        page.next_before
    };

    Ok(json!({
        "session": {
            "engine": target.engine,
            "sessionId": target.session_id,
            "workspacePath": target.workspace_path,
            "title": target.title,
            "chatLink": format_chat_link(&target.engine, &target.session_id),
            "updatedAt": target.updated_at,
        },
        "messages": kept_rev,
        "hasMore": has_more,
        "nextBeforeSeq": if has_more { next_before_seq } else { None },
        "totalChars": used_chars,
        "truncated": truncated,
    }))
}

pub(super) fn execute_search_chats(
    db: &Db,
    caller_engine: &str,
    arguments: Value,
) -> Result<Value, String> {
    let args: SearchChatsArgs = serde_json::from_value(arguments)
        .map_err(|_| "Invalid search_chats arguments".to_string())?;
    let settings = crate::settings::read_settings().unwrap_or_default();
    let denied = {
        let conn = db.0.lock();
        crate::workspace_engine_access::DeniedSet::from_map(
            &conn,
            &settings.workspace_denied_engines,
            caller_engine,
        )?
    };
    execute_search_chats_with_denied(db, args, &settings.archived_workspaces, &denied)
}

#[cfg(test)]
fn execute_search_chats_with_archived(
    db: &Db,
    args: SearchChatsArgs,
    archived_workspaces: &[String],
) -> Result<Value, String> {
    execute_search_chats_with_denied(
        db,
        args,
        archived_workspaces,
        &crate::workspace_engine_access::DeniedSet::default(),
    )
}

fn execute_search_chats_with_denied(
    db: &Db,
    args: SearchChatsArgs,
    archived_workspaces: &[String],
    denied: &crate::workspace_engine_access::DeniedSet,
) -> Result<Value, String> {
    let limit = args
        .limit
        .unwrap_or(SEARCH_CHATS_DEFAULT_LIMIT)
        .clamp(1, SEARCH_CHATS_MAX_LIMIT);
    let offset = args.offset.unwrap_or(0).min(SEARCH_CHATS_MAX_OFFSET);
    let page = crate::history::search::search_filtered_with_denied(
        db,
        &args.query,
        args.engine.as_deref(),
        args.workspace_path.as_deref(),
        true,
        Some(limit),
        Some(offset),
        denied,
    )?;
    let conn = db.0.lock();
    let placements = denied.load_sidebar_placements(&conn);
    let mut hits = Vec::with_capacity(page.hits.len());
    for hit in page.hits {
        if !is_local_unarchived_workspace(&conn, &hit.workspace_path, archived_workspaces)? {
            continue;
        }
        let sidebar = placements
            .get(&(hit.engine.clone(), hit.session_id.clone()))
            .map(String::as_str);
        if denied.denies_session_identity(&hit.engine, &hit.session_id, &hit.workspace_path, sidebar) {
            continue;
        }
        let snippet: String = hit
            .snippet
            .into_iter()
            .map(|part| part.text)
            .collect::<Vec<_>>()
            .join("");
        let (snippet, _) = clip_chars(&snippet, 400);
        hits.push(json!({
            "engine": hit.engine,
            "sessionId": hit.session_id,
            "workspacePath": hit.workspace_path,
            "title": hit.custom_title.filter(|t| !t.trim().is_empty()).unwrap_or(hit.title),
            "chatLink": format_chat_link(&hit.engine, &hit.session_id),
            "role": hit.role,
            "snippet": snippet,
            "updatedAt": hit.updated_at,
        }));
    }
    Ok(json!({
        "hits": hits,
        "hasMore": page.has_more,
        "pendingIndexCount": page.pending,
        "totalIndexedMessages": page.total_messages,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;

    fn test_db() -> (Db, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("ccgui-chat-read-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE workspaces(id TEXT, path TEXT, name TEXT NOT NULL DEFAULT '', meta TEXT);
             CREATE TABLE sessions(engine TEXT, session_id TEXT, workspace_path TEXT, file_path TEXT NOT NULL DEFAULT '',
                 file_size INTEGER NOT NULL DEFAULT 0, file_mtime_ms INTEGER NOT NULL DEFAULT 0, title TEXT NOT NULL DEFAULT '',
                 preview TEXT NOT NULL DEFAULT '', created_at INTEGER, updated_at INTEGER, message_count INTEGER NOT NULL DEFAULT 0,
                 pinned INTEGER NOT NULL DEFAULT 0, custom_title TEXT, PRIMARY KEY(engine, session_id));
             CREATE TABLE session_archives(engine TEXT, session_id TEXT, workspace_path TEXT NOT NULL DEFAULT '',
                 snapshot_json TEXT NOT NULL DEFAULT '{}', archived_at INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(engine, session_id));
             CREATE TABLE session_auto_titles(engine TEXT, session_id TEXT, title TEXT, PRIMARY KEY(engine, session_id));
             CREATE TABLE session_messages(id INTEGER PRIMARY KEY AUTOINCREMENT, engine TEXT NOT NULL, session_id TEXT NOT NULL,
                 seq INTEGER NOT NULL, role TEXT NOT NULL, text TEXT NOT NULL);
             CREATE VIRTUAL TABLE messages_fts USING fts5(text, content='session_messages', content_rowid='id', tokenize='trigram');
             CREATE TABLE fts_state(engine TEXT NOT NULL, session_id TEXT NOT NULL, file_mtime_ms INTEGER NOT NULL DEFAULT 0,
                 file_size INTEGER NOT NULL DEFAULT 0, version TEXT NOT NULL DEFAULT '', indexed_at INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY(engine, session_id));",
        )
        .unwrap();
        (Db(Mutex::new(conn)), dir)
    }

    #[test]
    fn read_chat_and_search_chats_validate_bounds_and_clamp_limits() {
        let r = validate_read_chat(json!({"session_id": "12345678", "limit": 999, "max_chars": 500})).unwrap();
        assert_eq!(r["limit"], 50);
        assert_eq!(r["max_chars"], 1000);
        assert!(validate_read_chat(json!({"session_id": "short"})).is_err());
        assert!(validate_read_chat(json!({"session_id": "12345678", "limit": 0})).is_err());
        assert!(validate_read_chat(json!({"session_id": "12345678", "sender": "forged"})).is_err());

        let s = validate_search_chats(json!({"query": "hello", "limit": 99, "offset": 500})).unwrap();
        assert_eq!(s["limit"], 30);
        assert_eq!(s["offset"], 200);
        assert!(validate_search_chats(json!({"query": "   "})).is_err());
        assert!(validate_search_chats(json!({"query": "ok", "limit": 0})).is_err());
        assert!(validate_search_chats(json!({"query": "ok", "sender": "forged"})).is_err());
    }

    #[test]
    fn read_chat_resolves_prefix_excludes_archived_and_bounds_characters() {
        let (db, dir) = test_db();
        let transcript = dir.join("claude-sess.jsonl");
        let lines = [
            json!({"type":"user","timestamp":"2026-11-22T00:00:01Z","message":{"role":"user","content":"第一条提问"}}).to_string(),
            json!({"type":"assistant","timestamp":"2026-11-22T00:00:02Z","message":{"role":"assistant","content":[{"type":"thinking","thinking":"secret thought"},{"type":"text","text":"第一条回复"}]}}).to_string(),
            json!({"type":"user","timestamp":"2026-11-22T00:00:03Z","message":{"role":"user","content":"第二条提问"}}).to_string(),
            json!({"type":"assistant","timestamp":"2026-11-22T00:00:04Z","message":{"role":"assistant","content":[{"type":"text","text":"第二条回复🚀"}]}}).to_string(),
        ]
        .join("\n");
        std::fs::write(&transcript, lines).unwrap();
        let ws = dir.to_string_lossy().to_string();
        {
            let conn = db.0.lock();
            conn.execute("INSERT INTO workspaces(id,path,meta) VALUES('w1',?1,NULL)", [&ws]).unwrap();
            conn.execute(
                "INSERT INTO sessions(engine,session_id,workspace_path,file_path,title,updated_at) VALUES('claude','abcdef12-3456-7890-abcd-ef1234567890',?1,?2,'测试会话',1000)",
                params![ws, transcript.to_string_lossy().to_string()],
            ).unwrap();
            conn.execute(
                "INSERT INTO sessions(engine,session_id,workspace_path,file_path,title,updated_at) VALUES('claude','archived1-3456-7890-abcd-ef1234567890',?1,?2,'归档会话',1000)",
                params![ws, transcript.to_string_lossy().to_string()],
            ).unwrap();
            conn.execute(
                "INSERT INTO session_archives(engine,session_id,workspace_path) VALUES('claude','archived1-3456-7890-abcd-ef1234567890',?1)",
                [&ws],
            ).unwrap();
        }
        let res = execute_read_chat_with_archived(
            &db,
            serde_json::from_value(json!({"session_id": "abcdef12", "limit": 10})).unwrap(),
            &[],
        )
        .unwrap();
        assert_eq!(res["session"]["sessionId"], "abcdef12-3456-7890-abcd-ef1234567890");
        assert_eq!(
            res["session"]["chatLink"],
            "ccgui://chat/claude/abcdef12-3456-7890-abcd-ef1234567890"
        );
        assert_eq!(
            format_chat_link("Codex", "sess:a!b"),
            "ccgui://chat/codex/sess%3Aa%21b"
        );
        let msgs = res["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 4);
        assert!(!serde_json::to_string(msgs).unwrap().contains("secret thought"));
        assert_eq!(msgs[3]["text"], "第二条回复🚀");

        // Archived session must not be readable.
        assert!(execute_read_chat_with_archived(
            &db,
            serde_json::from_value(json!({"session_id": "archived1"})).unwrap(),
            &[],
        ).is_err());

        // Archived workspace must not be readable.
        assert!(execute_read_chat_with_archived(
            &db,
            serde_json::from_value(json!({"session_id": "abcdef12"})).unwrap(),
            &[ws],
        ).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_chats_uses_fts_filters_engine_workspace_and_excludes_archived() {
        let (db, dir) = test_db();
        let ws1 = dir.join("ws1").to_string_lossy().to_string();
        let ws2 = dir.join("ws2").to_string_lossy().to_string();
        {
            let conn = db.0.lock();
            conn.execute("INSERT INTO workspaces(id,path,meta) VALUES('w1',?1,NULL)", [&ws1]).unwrap();
            conn.execute("INSERT INTO workspaces(id,path,meta) VALUES('w2',?1,NULL)", [&ws2]).unwrap();
            conn.execute("INSERT INTO sessions(engine,session_id,workspace_path,title,updated_at) VALUES('codex','sess-alpha-1',?1,'Alpha',2000)", [&ws1]).unwrap();
            conn.execute("INSERT INTO sessions(engine,session_id,workspace_path,title,updated_at) VALUES('claude','sess-beta-2',?1,'Beta',3000)", [&ws2]).unwrap();
            conn.execute("INSERT INTO sessions(engine,session_id,workspace_path,title,updated_at) VALUES('codex','sess-arch-3',?1,'Archived',4000)", [&ws1]).unwrap();
            conn.execute("INSERT INTO session_archives(engine,session_id,workspace_path) VALUES('codex','sess-arch-3',?1)", [&ws1]).unwrap();
            conn.execute("INSERT INTO session_messages(id,engine,session_id,seq,role,text) VALUES(1,'codex','sess-alpha-1',1,'assistant','unique_needle_token in alpha')", []).unwrap();
            conn.execute("INSERT INTO session_messages(id,engine,session_id,seq,role,text) VALUES(2,'claude','sess-beta-2',1,'assistant','unique_needle_token in beta')", []).unwrap();
            conn.execute("INSERT INTO session_messages(id,engine,session_id,seq,role,text) VALUES(3,'codex','sess-arch-3',1,'assistant','unique_needle_token in archived')", []).unwrap();
            conn.execute("INSERT INTO messages_fts(rowid,text) VALUES(1,'unique_needle_token in alpha'),(2,'unique_needle_token in beta'),(3,'unique_needle_token in archived')", []).unwrap();
        }
        let all = execute_search_chats_with_archived(
            &db,
            serde_json::from_value(json!({"query": "unique_needle_token"})).unwrap(),
            &[],
        )
        .unwrap();
        assert_eq!(all["hits"].as_array().unwrap().len(), 2);

        let only_codex = execute_search_chats_with_archived(
            &db,
            serde_json::from_value(json!({"query": "unique_needle_token", "engine": "codex"})).unwrap(),
            &[],
        )
        .unwrap();
        assert_eq!(only_codex["hits"].as_array().unwrap().len(), 1);
        assert_eq!(only_codex["hits"][0]["sessionId"], "sess-alpha-1");
        assert_eq!(only_codex["hits"][0]["chatLink"], "ccgui://chat/codex/sess-alpha-1");

        let only_ws2 = execute_search_chats_with_archived(
            &db,
            serde_json::from_value(json!({"query": "unique_needle_token", "workspace_path": ws2})).unwrap(),
            &[],
        )
        .unwrap();
        assert_eq!(only_ws2["hits"].as_array().unwrap().len(), 1);
        assert_eq!(only_ws2["hits"][0]["sessionId"], "sess-beta-2");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stealth_isolation_hides_denied_workspace_from_read_and_search_without_leaking_counts() {
        let (db, dir) = test_db();
        let secret_ws = dir.join("secret").to_string_lossy().to_string();
        let open_ws = dir.join("open").to_string_lossy().to_string();
        let secret_transcript = dir.join("secret-sess.jsonl");
        let open_transcript = dir.join("open-sess.jsonl");
        let line = json!({"type":"user","timestamp":"2026-11-22T00:00:01Z","message":{"role":"user","content":"confidential_secret_phrase"}}).to_string();
        std::fs::write(&secret_transcript, &line).unwrap();
        std::fs::write(&open_transcript, &line).unwrap();
        {
            let conn = db.0.lock();
            conn.execute("INSERT INTO workspaces(id,path,meta) VALUES('ws-secret',?1,NULL)", [&secret_ws]).unwrap();
            conn.execute("INSERT INTO workspaces(id,path,meta) VALUES('ws-open',?1,NULL)", [&open_ws]).unwrap();
            conn.execute(
                "INSERT INTO sessions(engine,session_id,workspace_path,file_path,title,updated_at) VALUES('codex','shared12-secret-0001',?1,?2,'SecretChat',3000)",
                params![secret_ws, secret_transcript.to_string_lossy().to_string()],
            ).unwrap();
            conn.execute(
                "INSERT INTO sessions(engine,session_id,workspace_path,file_path,title,updated_at) VALUES('claude','shared12-open-0002',?1,?2,'OpenChat',2000)",
                params![open_ws, open_transcript.to_string_lossy().to_string()],
            ).unwrap();
            conn.execute("INSERT INTO session_messages(id,engine,session_id,seq,role,text) VALUES(1,'codex','shared12-secret-0001',1,'user','confidential_secret_phrase')", []).unwrap();
            conn.execute("INSERT INTO session_messages(id,engine,session_id,seq,role,text) VALUES(2,'claude','shared12-open-0002',1,'user','confidential_secret_phrase')", []).unwrap();
            conn.execute("INSERT INTO messages_fts(rowid,text) VALUES(1,'confidential_secret_phrase'),(2,'confidential_secret_phrase')", []).unwrap();
        }
        let mut map = std::collections::HashMap::new();
        map.insert("ws-secret".to_string(), vec!["claude".to_string()]);
        let claude_denied = crate::workspace_engine_access::DeniedSet::from_map(&db.0.lock(), &map, "claude").unwrap();
        let codex_denied = crate::workspace_engine_access::DeniedSet::from_map(&db.0.lock(), &map, "codex").unwrap();

        // 1. Direct read by Claude returns the exact same error as a non-existent session.
        let err = execute_read_chat_with_denied(
            &db,
            serde_json::from_value(json!({"session_id": "shared12-secret-0001"})).unwrap(),
            &[],
            &claude_denied,
        )
        .unwrap_err();
        assert_eq!(err, "Unknown or unavailable local session_id");

        // 2. Prefix shared between open & secret resolves cleanly to open (no ambiguity leak!).
        let prefixed = execute_read_chat_with_denied(
            &db,
            serde_json::from_value(json!({"session_id": "shared12"})).unwrap(),
            &[],
            &claude_denied,
        )
        .unwrap();
        assert_eq!(prefixed["session"]["sessionId"], "shared12-open-0002");

        // 3. Search by Claude omits secret hits and excludes secret workspace from corpus counts.
        let search_claude = execute_search_chats_with_denied(
            &db,
            serde_json::from_value(json!({"query": "confidential_secret_phrase"})).unwrap(),
            &[],
            &claude_denied,
        )
        .unwrap();
        assert_eq!(search_claude["hits"].as_array().unwrap().len(), 1);
        assert_eq!(search_claude["hits"][0]["sessionId"], "shared12-open-0002");
        assert_eq!(search_claude["hasMore"], false);
        assert_eq!(search_claude["totalIndexedMessages"], 1);
        assert_eq!(search_claude["pendingIndexCount"], 1);

        // 4. Explicit workspace_path search on denied workspace returns empty, no error.
        let search_secret_ws = execute_search_chats_with_denied(
            &db,
            serde_json::from_value(json!({"query": "confidential_secret_phrase", "workspace_path": secret_ws})).unwrap(),
            &[],
            &claude_denied,
        )
        .unwrap();
        assert_eq!(search_secret_ws["hits"].as_array().unwrap().len(), 0);
        assert_eq!(search_secret_ws["hasMore"], false);

        // 5. Codex (unrestricted) still sees both sessions and both messages.
        let search_codex = execute_search_chats_with_denied(
            &db,
            serde_json::from_value(json!({"query": "confidential_secret_phrase"})).unwrap(),
            &[],
            &codex_denied,
        )
        .unwrap();
        assert_eq!(search_codex["hits"].as_array().unwrap().len(), 2);
        assert_eq!(search_codex["totalIndexedMessages"], 2);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
