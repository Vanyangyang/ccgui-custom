use super::discovery::{
    codex_candidates, discover_agy_workspaces, discover_claude, discover_cursor, discover_grok,
    discover_kimi, discover_opencode, discover_qoder, dsh_candidates, identify_head,
    is_codex_subagent_file, is_cursor_bugbot_file, is_dsh_subagent_file, path_is_under,
    pi_family_candidates,
};
use super::{same_or_child, scan_summary_file, stat_signature, ScanSummary};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;

// Scanning and deletion must agree on disk + index state. In particular, a
// scan that parsed a file before deletion must not upsert it afterwards.
pub(super) static SCAN_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Bump when title derivation changes so unchanged files still re-title.
const TITLE_VERSION: &str = "17";
const AGY_SUBAGENT_KIND: &str = "agy_subagent";

/// Titles matching these prefixes were derived before envelope stripping
/// existed; one migration pass re-derives them even when files are unchanged.
const NOISE_TITLE_WHERE: &str = "title LIKE '<file %' ESCAPE '\\'
     OR title LIKE '[Image #%' ESCAPE '\\'
     OR title LIKE '<user\\_info%' ESCAPE '\\'
     OR title LIKE '<user\\_query%' ESCAPE '\\'
     OR title LIKE '# AGENTS.md instructions%'
     OR title LIKE '<environment\\_context%' ESCAPE '\\'
     OR title LIKE '<agents-instructions%'
     OR title LIKE '<skill>%'
     OR title LIKE '<recommended\\_plugins%' ESCAPE '\\'
     OR title LIKE '<command-message%'
     OR title LIKE '<command-name%'
     OR title LIKE '<INSTRUCTIONS>%'
     OR title LIKE '[Message from CC GUI %'";

// ==================== Scan ====================

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanReport {
    pub scanned: usize,
    pub reparsed: usize,
    pub reused: usize,
}

/// One candidate session file on disk, identified lazily.
struct Candidate {
    engine: &'static str,
    path: PathBuf,
    /// Session id known from the filename/index without reading the file.
    known_id: Option<String>,
    /// Workspace attribution without reading the file (filename-keyed engines).
    known_workspace: Option<String>,
    agy_subagent: Option<bool>,
}

struct IndexedFile {
    signature: (i64, i64),
    workspace_path: String,
    agy_subagent: bool,
}

impl Candidate {
    fn matches_index(&self, sig: (i64, i64), indexed: &IndexedFile) -> bool {
        sig == indexed.signature
            && self.known_workspace.as_ref().is_none_or(|ws| ws == &indexed.workspace_path)
            && self.agy_subagent.is_none_or(|subagent| subagent == indexed.agy_subagent)
    }
}

/// The scan only ever needs the
/// db and the event sink, so callers pass those two directly.
fn scan_with_sink(
    db: &crate::db::Db,
    sink: &Arc<crate::event_sink::EventSink>,
) -> Result<ScanReport, String> {
    let guard = SCAN_LOCK.lock();
    let changed_sink = Arc::clone(sink);
    let progress_sink = Arc::clone(sink);
    scan_inner(
        db,
        move || changed_sink.emit_sessions_changed(),
        move |p| progress_sink.emit_scan_progress(p),
        &guard,
    )
}

/// The scan itself, decoupled from the event sink for testing.
pub fn scan_with(db: &crate::db::Db, on_changed: impl Fn()) -> Result<ScanReport, String> {
    let guard = SCAN_LOCK.lock();
    scan_with_guard(db, on_changed, &guard)
}

/// Deletion keeps this guard until both the file and database rows are gone.
pub(super) fn scan_with_guard(
    db: &crate::db::Db,
    on_changed: impl Fn(),
    guard: &parking_lot::MutexGuard<'_, ()>,
) -> Result<ScanReport, String> {
    scan_inner(db, on_changed, |_| {}, guard)
}

// ---------- phase helpers (each stage is lock-free except where noted) ----------

/// Enumerate every candidate session file (readdir/index only, no content).
fn gather_candidates(
    workspaces: &[String],
    agy_pinned: &std::collections::HashMap<String, String>,
) -> Vec<Candidate> {
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut seen_paths: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    for workspace_path in workspaces {
        let workspace = PathBuf::from(workspace_path);
        // Filename/index-keyed engines identify cheaply per workspace.
        for file in discover_claude(&workspace)
            .into_iter()
            .chain(discover_kimi(&workspace))
            .chain(discover_grok(&workspace))
            .chain(discover_cursor(&workspace))
            .chain(discover_qoder(
                &workspace,
                crate::engine::qoder::QoderDistribution::Global,
            ))
            .chain(discover_qoder(
                &workspace,
                crate::engine::qoder::QoderDistribution::Cn,
            ))
            .chain(discover_opencode(&workspace))
        {
            if seen_paths.insert(file.file_path.clone()) {
                candidates.push(Candidate {
                    engine: file.engine,
                    path: file.file_path,
                    known_id: Some(file.session_id),
                    known_workspace: Some(file.workspace_path),
                    agy_subagent: None,
                });
            }
        }
    }
    // AGY resolves across all registered workspaces at once so `--add-dir`
    // (`granted_roots`) entries in `conversation_summaries.workspace_uris`
    // cannot let an unrelated workspace steal a session.
    for file in discover_agy_workspaces(workspaces, agy_pinned) {
        if seen_paths.insert(file.file_path.clone()) {
            candidates.push(Candidate {
                engine: file.engine,
                path: file.file_path,
                known_id: Some(file.session_id),
                known_workspace: Some(file.workspace_path),
                agy_subagent: file.agy_subagent,
            });
        }
    }
    // Head-keyed engines: enumerate once, attribute by content on change.
    for (engine, paths) in [
        ("codex", codex_candidates()),
        ("pi", pi_family_candidates(".pi")),
        ("omp", pi_family_candidates(".omp")),
        ("dsh", dsh_candidates()),
    ] {
        for path in paths {
            if seen_paths.insert(path.clone()) {
                candidates.push(Candidate {
                    engine,
                    path,
                    known_id: None,
                    known_workspace: None,
                    agy_subagent: None,
                });
            }
        }
    }
    candidates
}

/// Promotion needs an immediately readable index row, even while its history
/// is hidden and the ordinary scan's file-stat signature has not changed.
/// Never advance the global scan signature for this single-session operation.
pub(crate) fn index_side_session(
    db: &crate::db::Db,
    engine: &str,
    session_id: &str,
    workspace_path: &str,
) -> Result<(), String> {
    let _guard = SCAN_LOCK.lock();
    let workspace = Path::new(workspace_path);
    let file = if engine == "codex" {
        let suffix = format!("{session_id}.jsonl");
        codex_candidates().into_iter().find_map(|path| {
            let plain = super::codex_rollout::plain_path(&path);
            let name = plain.file_name()?.to_str()?;
            if name != suffix && !name.ends_with(&format!("-{suffix}")) {
                return None;
            }
            let (id, cwd) = identify_head("codex", &path)?;
            (id == session_id && Path::new(&cwd) == workspace).then_some(super::SessionFile {
                engine: "codex", session_id: id, workspace_path: cwd, file_path: path,
                agy_subagent: None,
            })
        })
    } else {
        let files = match engine {
            "claude" => discover_claude(workspace),
            "agy" => {
                let pinned = std::collections::HashMap::from([(
                    session_id.to_string(),
                    workspace_path.to_string(),
                )]);
                discover_agy_workspaces(&[workspace_path.to_string()], &pinned)
            }
            "cursor" => discover_cursor(workspace),
            _ => return Err("Unsupported Sidechat engine".into()),
        };
        files.into_iter().find(|file| file.session_id == session_id
            && Path::new(&file.workspace_path) == workspace)
    }.ok_or_else(|| format!("Sidechat history not found: {engine}/{session_id}"))?;
    let (size, mtime_ms) = stat_signature(&file.file_path)
        .ok_or_else(|| format!("Cannot read Sidechat history: {engine}/{session_id}"))?;
    let mut summary = scan_summary_file(engine, &file.file_path)?;
    if file.agy_subagent == Some(true) {
        summary.auxiliary_kind = Some(AGY_SUBAGENT_KIND.into());
    }
    // Summary readers intentionally tolerate malformed native records. An
    // empty/invalid transcript must not become a successful but blank tab.
    if summary.message_count == 0 {
        return Err(format!("Sidechat history has no readable messages: {engine}/{session_id}"));
    }
    if engine == "agy" {
        let _ = db.remember_agy_session_workspace(session_id, workspace_path);
    }
    let row = PreparedUpsert {
        engine: file.engine,
        session_id: file.session_id,
        workspace_path: file.workspace_path,
        path_str: file.file_path.to_string_lossy().to_string(),
        size,
        mtime_ms,
        summary,
    };
    upsert_rows(db, &[row], None)
}

/// Fold file stats and discovery metadata into one signature.
fn stat_all(workspaces: &[String], candidates: &[Candidate]) -> (Vec<Option<(i64, i64)>>, String) {
    let mut signature_hasher = Sha256::new();
    signature_hasher.update(format!("v{}|", crate::db::CACHE_VERSION).as_bytes());
    signature_hasher.update(b"codex_home=");
    signature_hasher.update(crate::engine::codex_home().to_string_lossy().as_bytes());
    signature_hasher.update(b"|");
    signature_hasher.update(b"sidechat_visibility_v1=");
    for (engine, session_id) in crate::engine::sidechat::hidden_session_snapshot() {
        signature_hasher.update(engine.as_bytes());
        signature_hasher.update(b":");
        signature_hasher.update(session_id.as_bytes());
        signature_hasher.update(b"|");
    }
    for w in workspaces {
        signature_hasher.update(w.as_bytes());
        signature_hasher.update(b"|");
    }
    let mut stats: Vec<Option<(i64, i64)>> = Vec::with_capacity(candidates.len());
    for cand in candidates {
        let sig = stat_signature(&cand.path);
        if let Some((size, mtime_ms)) = sig {
            signature_hasher.update(cand.path.to_string_lossy().as_bytes());
            if let Some(ws) = &cand.known_workspace {
                signature_hasher.update(b"@");
                signature_hasher.update(ws.as_bytes());
            }
            signature_hasher.update(size.to_le_bytes());
            signature_hasher.update(mtime_ms.to_le_bytes());
            // AGY can publish the parent relation after writing the conversation file.
            if let Some(subagent) = cand.agy_subagent {
                signature_hasher.update([u8::from(subagent)]);
            }
        }
        stats.push(sig);
    }
    (stats, format!("{:x}", signature_hasher.finalize()))
}

/// Tier-1 gate (brief lock): a matching global signature means nothing
/// changed and the scan short-circuits. Also decides whether the one-time
/// title re-derivation migration is still pending.
struct Tier1 {
    signature: String,
    retitle_pending: bool,
}

fn tier1_gate(db: &crate::db::Db, signature: String) -> Result<Option<Tier1>, String> {
    let conn = db.0.lock();
    let previous: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key='stat_signature'",
            [],
            |r| r.get(0),
        )
        .ok();
    let row_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
        .unwrap_or(0);
    let title_version: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key='title_version'",
            [],
            |r| r.get(0),
        )
        .ok();
    // One-time migration: titles derived before envelope stripping
    // (`<file …` / `[Image #…` / `<user_info>`) or rows with no timestamps
    // force a single re-derivation even when files are unchanged. Version 10
    // also rebuilds Cursor classification in KV, including version 9 caches.
    // Version 11 derives provider cache evidence from Claude/Codex transcripts.
    // Version 12 adds AGY request-based advisory windows and observed hits.
    // Version 17 re-derives AGY message_count/preview after fixing >100 protobuf field truncation.
    let retitle_pending = title_version.as_deref() != Some(TITLE_VERSION)
        && conn
            .query_row(
                &format!(
                    "SELECT COUNT(*) FROM sessions WHERE {NOISE_TITLE_WHERE} OR updated_at IS NULL OR engine IN ('cursor','claude','codex','agy')"
                ),
                [],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| e.to_string())?
            > 0;
    if previous.as_deref() == Some(signature.as_str()) && row_count > 0 && !retitle_pending {
        return Ok(None);
    }
    Ok(Some(Tier1 {
        signature,
        retitle_pending,
    }))
}

/// Prefetch (brief lock) the stored per-file stat keys and, while the
/// re-title migration runs, the paths whose titles are still noise. Lets the
/// parse phase decide "unchanged" without holding the db lock.
fn prefetch_stat_keys(
    db: &crate::db::Db,
    retitle_pending: bool,
) -> Result<
    (
        std::collections::HashMap<String, IndexedFile>,
        std::collections::HashSet<String>,
    ),
    String,
> {
    let conn = db.0.lock();
    let mut stmt = conn
        .prepare(
            "SELECT s.file_path, s.file_size, s.file_mtime_ms, s.workspace_path,
                    COALESCE(a.value = ?2, 0)
             FROM sessions s
             LEFT JOIN plugin_kv a ON s.engine='agy' AND a.plugin_id=?1
                                  AND a.key='agy:' || s.session_id",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(
            rusqlite::params![
                crate::db::session_auxiliary::NAMESPACE,
                serde_json::json!(AGY_SUBAGENT_KIND).to_string(),
            ],
            |r| {
                Ok((
                    r.get(0)?,
                    IndexedFile {
                        signature: (r.get(1)?, r.get(2)?),
                        workspace_path: r.get(3)?,
                        agy_subagent: r.get(4)?,
                    },
                ))
            },
        )
        .map_err(|e| e.to_string())?;
    let mut stats = std::collections::HashMap::new();
    for row in rows {
        match row {
            Ok((path, indexed)) => {
                stats.insert(path, indexed);
            }
            Err(e) => eprintln!("[scanner] skipping undecodable session stat row: {e}"),
        }
    }
    let mut stale = std::collections::HashSet::new();
    if retitle_pending {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT file_path FROM sessions WHERE {NOISE_TITLE_WHERE} OR updated_at IS NULL OR engine IN ('cursor','claude','codex','agy')"
            ))
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        for row in rows {
            match row {
                Ok(path) => {
                    stale.insert(path);
                }
                Err(e) => eprintln!("[scanner] skipping undecodable stale-title row: {e}"),
            }
        }
    }
    Ok((stats, stale))
}

/// One changed file fully processed outside the db lock: identity peek (for
/// head-keyed engines) + the lightweight summary parse.
struct PreparedUpsert {
    engine: &'static str,
    session_id: String,
    workspace_path: String,
    path_str: String,
    size: i64,
    mtime_ms: i64,
    summary: ScanSummary,
}

fn prepare_candidate(
    cand: &Candidate,
    sig: (i64, i64),
    stat_keys: &std::collections::HashMap<String, IndexedFile>,
    stale_paths: &std::collections::HashSet<String>,
    workspaces: &[String],
) -> Option<PreparedUpsert> {
    let (size, mtime_ms) = sig;
    let path_str = cand.path.to_string_lossy().to_string();
    let indexed = stat_keys.get(&path_str);
    if indexed.is_some_and(|file| cand.matches_index(sig, file)) && !stale_paths.contains(&path_str) {
        return None;
    }
    // Identify the session (peek only for head-keyed engines).
    let (session_id, workspace_path) = match (&cand.known_id, &cand.known_workspace) {
        (Some(id), Some(ws)) => (id.clone(), ws.clone()),
        _ => {
            let Some((id, cwd)) = identify_head(cand.engine, &cand.path) else {
                return None;
            };
            // Attribute only files belonging to a registered workspace.
            if !workspaces
                .iter()
                .any(|w| same_or_child(Path::new(&cwd), Path::new(w)))
            {
                return None;
            }
            (id, cwd)
        }
    };
    if crate::engine::sidechat::is_hidden_session(cand.engine, &session_id) {
        return None;
    }
    let mut summary = scan_summary_file(cand.engine, &cand.path).ok()?;
    // A missing or temporarily unavailable AGY index cannot disprove a known relation.
    let agy_subagent = cand.agy_subagent
        .unwrap_or_else(|| indexed.is_some_and(|file| file.agy_subagent));
    if agy_subagent {
        summary.auxiliary_kind = Some(AGY_SUBAGENT_KIND.into());
    }
    Some(PreparedUpsert {
        engine: cand.engine,
        session_id,
        workspace_path,
        path_str,
        size,
        mtime_ms,
        summary,
    })
}

/// Drop Codex / DSH / Cursor Bugbot sessions that were indexed as top-level chats.
/// Returns true when any row was removed.
fn prune_hidden_subagent_sessions(db: &crate::db::Db) -> Result<bool, String> {
    let a = prune_engine_subagent_sessions(db, "codex", is_codex_subagent_file)?;
    let b = prune_engine_subagent_sessions(db, "dsh", is_dsh_subagent_file)?;
    // 【会话列表】已经进库的 Bugbot 顶层转录在下次扫描时删掉。
    let c = prune_engine_subagent_sessions(db, "cursor", is_cursor_bugbot_file)?;
    Ok(a || b || c)
}

fn prune_engine_subagent_sessions(
    db: &crate::db::Db,
    engine: &str,
    is_subagent: fn(&Path) -> bool,
) -> Result<bool, String> {
    let paths: Vec<(String, String)> = {
        let conn = db.0.lock();
        let mut stmt = conn
            .prepare("SELECT session_id, file_path FROM sessions WHERE engine=?1")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([engine], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            match row {
                Ok(pair) => out.push(pair),
                Err(e) => eprintln!("[scanner] skipping undecodable {engine} session row: {e}"),
            }
        }
        out
    };
    let dead: Vec<String> = paths
        .into_iter()
        .filter(|(_, path)| is_subagent(Path::new(path)))
        .map(|(id, _)| id)
        .collect();
    if dead.is_empty() {
        return Ok(false);
    }
    let mut conn = db.0.lock();
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for id in &dead {
        tx.execute(
            "DELETE FROM sessions WHERE engine=?1 AND session_id=?2",
            rusqlite::params![engine, id],
        )
        .map_err(|e| e.to_string())?;
        crate::db::session_auxiliary::set(&tx, engine, id, None).map_err(|e| e.to_string())?;
        crate::session_sidebar::storage::delete_session(&tx, engine, id)?;
        super::prompt_cache::set(&tx, engine, id, None).map_err(|e| e.to_string())?;
        crate::engine::plan_review::delete_reviews_for_session(&tx, engine, id)?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(true)
}

/// Drop Codex rows indexed from a previous CODEX_HOME after the user points
/// CLI 管理 at another directory. Returns true when any row was removed.
///
/// No custom home → no-op. Default `~/.codex` users must not lose history
/// because of a path-prefix mismatch (symlink, case, missing file).
fn prune_codex_sessions_outside_home(db: &crate::db::Db) -> Result<bool, String> {
    #[cfg(not(test))]
    {
        let custom = crate::settings::read_settings()
            .ok()
            .and_then(|s| s.codex_home)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if custom.is_none() {
            return Ok(false);
        }
    }
    let home = crate::engine::codex_home();
    // v0.9 provider-home sessions live outside any codex home but stay
    // valid history; pruning them would re-hide upgraded users' sessions.
    let legacy_root = crate::paths::legacy_home().join("codex-provider-homes");
    let paths: Vec<(String, String)> = {
        let conn = db.0.lock();
        let mut stmt = conn
            .prepare("SELECT session_id, file_path FROM sessions WHERE engine='codex'")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            match row {
                Ok(pair) => out.push(pair),
                Err(e) => eprintln!("[scanner] skipping undecodable codex session row: {e}"),
            }
        }
        out
    };
    let dead: Vec<String> = paths
        .into_iter()
        .filter(|(_, path)| !path_is_under(path, &home) && !path_is_under(path, &legacy_root))
        .map(|(id, _)| id)
        .collect();
    if dead.is_empty() {
        return Ok(false);
    }
    let mut conn = db.0.lock();
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for id in &dead {
        tx.execute(
            "DELETE FROM sessions WHERE engine='codex' AND session_id=?1",
            rusqlite::params![id],
        )
        .map_err(|e| e.to_string())?;
        crate::db::session_auxiliary::set(&tx, "codex", id, None).map_err(|e| e.to_string())?;
        crate::session_sidebar::storage::delete_session(&tx, "codex", id)?;
        super::prompt_cache::set(&tx, "codex", id, None).map_err(|e| e.to_string())?;
        crate::engine::plan_review::delete_reviews_for_session(&tx, "codex", id)?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(true)
}

fn prune_stale_sessions(db: &crate::db::Db) -> Result<bool, String> {
    let outside = prune_codex_sessions_outside_home(db)?;
    let subagent = prune_hidden_subagent_sessions(db)?;
    Ok(outside || subagent)
}

/// Phase B (one lock, one transaction): upsert every prepared row, then
/// record the signature that makes the next scan a short-circuit.
fn upsert_rows(db: &crate::db::Db, rows: &[PreparedUpsert], tier1: Option<&Tier1>) -> Result<(), String> {
    let profiles = if rows.iter().any(|row| row.engine == "claude") {
        crate::claude_profiles::directories()
    } else {
        Vec::new()
    };
    let mut conn = db.0.lock();
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for row in rows {
        if row.engine == "claude" && !profiles.is_empty() {
            let candidate = Path::new(&row.path_str);
            let owner = profiles.iter().find(|profile| {
                let projects = profile.directory.join("projects");
                candidate.starts_with(&projects)
                    && dunce::canonicalize(candidate).is_ok_and(|path| path.starts_with(projects))
            });
            if let Some(owner) = owner {
                let inserted = tx.execute(
                    "INSERT INTO session_providers(engine, session_id, provider_id, updated_at)
                     VALUES('claude', ?1, ?2, ?3) ON CONFLICT(engine, session_id) DO NOTHING",
                    rusqlite::params![row.session_id, owner.id, row.mtime_ms],
                ).map_err(|e| e.to_string())?;
                if inserted == 0 {
                    let provider: String = tx.query_row(
                        "SELECT provider_id FROM session_providers WHERE engine='claude' AND session_id=?1",
                        [&row.session_id], |row| row.get(0),
                    ).map_err(|e| e.to_string())?;
                    if provider != owner.id {
                        continue;
                    }
                }
            }
        }
        if row.summary.auxiliary_kind.is_some() {
            tx.execute(
                "UPDATE session_auto_titles SET title=NULL WHERE engine=?1 AND session_id=?2 AND title=?3",
                rusqlite::params![row.engine, row.session_id,
                    super::truncate_chars("Request provenance (declared by the upstream caller, not independently authenticated):", 80)],
            ).map_err(|e| e.to_string())?;
        }
        // Engines whose jsonl has no per-line timestamps would otherwise land
        // at updated_at=0 and fall off the sidebar's recent list. File mtime
        // is the fallback for every engine, not a grok-only special case.
        let created_at = row.summary.first_ts.or(Some(row.mtime_ms));
        let updated_at = row.summary.last_ts.or(Some(row.mtime_ms));
        tx.execute(
            "INSERT INTO sessions(engine, session_id, workspace_path, file_path, file_size, file_mtime_ms, title, preview, created_at, updated_at, message_count)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
             ON CONFLICT(engine, session_id) DO UPDATE SET
                workspace_path=excluded.workspace_path,
                file_path=excluded.file_path,
                file_size=excluded.file_size,
                file_mtime_ms=excluded.file_mtime_ms,
                title=excluded.title,
                preview=excluded.preview,
                created_at=COALESCE(sessions.created_at, excluded.created_at),
                updated_at=excluded.updated_at,
                message_count=excluded.message_count",
            rusqlite::params![
                row.engine,
                row.session_id,
                row.workspace_path,
                row.path_str,
                row.size,
                row.mtime_ms,
                row.summary.title,
                row.summary.preview,
                created_at,
                updated_at,
                row.summary.message_count,
            ],
        )
        .map_err(|e| e.to_string())?;
        crate::db::session_auxiliary::set(
            &tx,
            row.engine,
            &row.session_id,
            row.summary.auxiliary_kind.as_deref(),
        ).map_err(|e| e.to_string())?;
        // Cursor transcripts have no reliable request timestamps. Preserve the
        // policy window recorded by a successful live run; file mtime must not
        // renew it or an evidence-free scan erase it.
        if row.engine != "cursor" || row.summary.prompt_cache.is_some() {
            super::prompt_cache::set(&tx, row.engine, &row.session_id, row.summary.prompt_cache.as_ref()).map_err(|e| e.to_string())?;
        }
    }
    if let Some(tier1) = tier1 {
        tx.execute(
            "INSERT INTO meta(key, value) VALUES('stat_signature', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            rusqlite::params![tier1.signature],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO meta(key, value) VALUES('title_version', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [TITLE_VERSION],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

/// `on_progress` fires throttled during the parse loop and once with
/// `finished: true` when a scan that emitted any progress completes.
fn scan_inner(
    db: &crate::db::Db,
    on_changed: impl Fn(),
    on_progress: impl Fn(crate::event_sink::ScanProgress),
    _guard: &parking_lot::MutexGuard<'_, ()>,
) -> Result<ScanReport, String> {
    crate::engine::sidechat::ensure_hidden_loaded(db);
    let workspaces = db.workspace_paths()?;
    let agy_pinned = db.agy_session_workspaces().unwrap_or_default();
    let candidates = gather_candidates(&workspaces, &agy_pinned);
    let (stats, signature) = stat_all(&workspaces, &candidates);
    let Some(tier1) = tier1_gate(db, signature)? else {
        let pruned = prune_stale_sessions(db)?;
        if super::codex_titles::sync(db)? || pruned {
            on_changed();
        }
        return Ok(ScanReport {
            scanned: candidates.len(),
            reparsed: 0,
            reused: candidates.len(),
        });
    };
    let (stat_keys, stale_paths) = prefetch_stat_keys(db, tier1.retitle_pending)?;

    // Phase A (lock-free): parse changed files, collect rows to upsert.
    let total = candidates.len();
    let step = (total / 50).max(1);
    if total > 0 {
        on_progress(crate::event_sink::ScanProgress {
            done: 0,
            total,
            finished: false,
        });
    }
    let mut rows = Vec::new();
    let mut reused = 0usize;
    for (index, (cand, sig)) in candidates.iter().zip(stats.iter()).enumerate() {
        let processed = index + 1;
        if processed % step == 0 {
            on_progress(crate::event_sink::ScanProgress {
                done: processed,
                total,
                finished: false,
            });
        }
        let Some(sig) = sig else {
            continue;
        };
        match prepare_candidate(cand, *sig, &stat_keys, &stale_paths, &workspaces) {
            Some(row) => rows.push(row),
            None => {
                if stat_keys.get(cand.path.to_string_lossy().as_ref())
                    .is_some_and(|file| cand.matches_index(*sig, file))
                {
                    reused += 1;
                }
            }
        }
    }

    // Phase B: the db lock is held only for the upsert transaction.
    let reparsed = rows.len();
    upsert_rows(db, &rows, Some(&tier1))?;
    prune_stale_sessions(db)?;
    super::codex_titles::sync(db)?;
    on_changed();
    if total > 0 {
        on_progress(crate::event_sink::ScanProgress {
            done: total,
            total,
            finished: true,
        });
    }
    Ok(ScanReport {
        scanned: total,
        reparsed,
        reused,
    })
}

/// Spawn a background scan off the Tauri runtime. Concurrent invocations
/// collapse: a scan already in flight makes the new call a no-op.
pub fn spawn_scan(db: Arc<crate::db::Db>, sink: Arc<crate::event_sink::EventSink>) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static SCAN_RUNNING: AtomicBool = AtomicBool::new(false);
    static SCAN_PENDING: AtomicBool = AtomicBool::new(false);
    if SCAN_RUNNING
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        SCAN_PENDING.store(true, Ordering::SeqCst);
        return;
    }
    tauri::async_runtime::spawn_blocking(move || {
        // RAII so a panicking scan still frees the slot for the next one.
        struct ResetOnDrop;
        impl Drop for ResetOnDrop {
            fn drop(&mut self) {
                SCAN_RUNNING.store(false, Ordering::SeqCst);
            }
        }
        let _guard = ResetOnDrop;
        loop {
            SCAN_PENDING.store(false, Ordering::SeqCst);
            if let Err(error) = scan_with_sink(&db, &sink) {
                eprintln!("[scanner] scan failed: {error}");
            }
            if !SCAN_PENDING.swap(false, Ordering::SeqCst) {
                break;
            }
        }
        // Full-text index follows every scan — including tier-1
        // short-circuits: right after an upgrade the scan may see no file
        // change while the (empty) index still has every session pending.
        // The pass re-parses only sessions whose stat moved, so on a steady
        // machine this is one cheap COUNT query.
        super::search::spawn_index(db);
    });
}

#[cfg(test)]
pub(crate) mod tests {

    #[test]
    fn cursor_prompt_cache_scan_preserves_live_evidence_without_mtime_renewal() -> Result<(), String> {
        let home = scratch_dir("cursor-prompt-cache");
        std::fs::create_dir_all(&home).unwrap();
        let path = home.join("session.jsonl");
        std::fs::write(&path, "{\"role\":\"user\",\"message\":{\"content\":\"hello\"}}\n{\"role\":\"assistant\",\"message\":{\"content\":\"response\"}}").unwrap();
        let db = crate::db::Db::open_in_memory().unwrap();
        let candidate = Candidate { engine: "cursor", path: path.clone(), known_id: Some("cache".into()), known_workspace: Some("/ws".into()), agy_subagent: None };
        let (stats, stale) = prefetch_stat_keys(&db, true)?;
        let row = prepare_candidate(&candidate, stat_signature(&path).unwrap(), &stats, &stale, &["/ws".into()]).unwrap();
        assert!(row.summary.prompt_cache.is_none());
        upsert_rows(&db, &[row], None)?;
        assert!(super::super::prompt_cache::load_all(&db.0.lock()).unwrap().is_empty());
        let window = super::super::prompt_cache::CacheWindow {
            ttl_seconds: 300, started_at: 1000, observed_at: 2000,
            source: "cursor-policy".into(), reference: None,
        };
        super::super::prompt_cache::set(&db.0.lock(), "cursor", "cache", Some(&window)).unwrap();
        let row = prepare_candidate(&candidate, stat_signature(&path).unwrap(), &stats, &stale, &["/ws".into()]).unwrap();
        upsert_rows(&db, &[row], None)?;
        assert_eq!(super::super::reader::list_sessions_from(&db)?[0].prompt_cache.as_ref(), Some(&window));
        std::fs::remove_dir_all(home).unwrap();
        Ok(())
    }

    #[test]
    fn prompt_cache_backfills_unchanged_history_and_ignores_late_activity() -> Result<(), String> {
        let home = scratch_dir("prompt-cache-migration");
        std::fs::create_dir_all(&home).unwrap();
        let path = home.join("session.jsonl");
        let lines = [
            serde_json::json!({"type":"user","timestamp":"2026-10-17T10:00:00Z","message":{"role":"user","content":"hello"}}),
            serde_json::json!({"type":"assistant","timestamp":"2026-10-17T10:01:00Z","message":{"role":"assistant","model":"claude-sonnet-4-6","content":[{"type":"text","text":"response"}],"usage":{"cache_creation":{"ephemeral_1h_input_tokens":2048}}}}),
            serde_json::json!({"type":"user","timestamp":"2026-10-17T11:00:00Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"long-tool","content":"done"}]}}),
        ];
        std::fs::write(&path, lines.iter().map(serde_json::Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
        let db = crate::db::Db::open_in_memory().unwrap();
        let sig = stat_signature(&path).unwrap();
        let path_str = path.to_string_lossy().to_string();
        {
            let conn = db.0.lock();
            conn.execute("INSERT INTO sessions(engine,session_id,workspace_path,file_path,file_size,file_mtime_ms,title,updated_at,pinned,custom_title) VALUES('claude','cache','/ws',?1,?2,?3,'existing',1,1,'用户标题')", rusqlite::params![path_str,sig.0,sig.1]).unwrap();
            conn.execute("INSERT INTO meta(key,value) VALUES('title_version','10'),('stat_signature','same')", []).unwrap();
        }
        let tier = tier1_gate(&db, "same".into())?.expect("unchanged Claude file needs cache backfill");
        let (stats, stale) = prefetch_stat_keys(&db, tier.retitle_pending)?;
        let candidate = Candidate { engine: "claude", path: path.clone(), known_id: Some("cache".into()), known_workspace: Some("/ws".into()), agy_subagent: None };
        let row = prepare_candidate(&candidate, sig, &stats, &stale, &["/ws".into()]).unwrap();
        upsert_rows(&db, &[row], Some(&tier))?;
        let rows = super::super::reader::list_sessions_from(&db)?;
        let w = rows[0].prompt_cache.as_ref().unwrap();
        assert_eq!(w.ttl_seconds, 3600);
        assert_eq!(w.started_at, super::super::parse_ts_ms_str("2026-10-17T10:00:00Z").unwrap());
        assert_eq!(w.observed_at, super::super::parse_ts_ms_str("2026-10-17T10:01:00Z").unwrap());
        assert!(rows[0].pinned);
        assert_eq!(rows[0].custom_title.as_deref(), Some("用户标题"));
        assert!(tier1_gate(&db, "same".into())?.is_none());
        std::fs::remove_dir_all(home).unwrap();
        Ok(())
    }

    #[test]
    fn cursor_auxiliary_migration_reparses_unchanged_files_and_preserves_user_state() -> Result<(), String> {
        for (old_version, kind) in [("8", "cursor_do"), ("9", "cursor_do"), ("14", "cursor_cce"), ("15", "cursor_cce")] {
        let home = scratch_dir("cursor-auxiliary-migration");
        std::fs::create_dir_all(&home).unwrap();
        let path = home.join("session.jsonl");
        let prompt = super::super::cursor_auxiliary::fixture(kind, "修复标题 🚀");
        std::fs::write(&path, serde_json::json!({"role":"user","message":{"content":prompt}}).to_string()).unwrap();
        let db = crate::db::Db::open_in_memory().unwrap();
        let sig = stat_signature(&path).unwrap();
        let path_str = path.to_string_lossy().to_string();
        {
            let conn = db.0.lock();
            conn.execute("INSERT INTO sessions(engine,session_id,workspace_path,file_path,file_size,file_mtime_ms,title,updated_at,pinned,custom_title) VALUES('cursor','aux','/ws',?1,?2,?3,'manual cached scanner title',1,1,'用户标题')", rusqlite::params![path_str,sig.0,sig.1]).unwrap();
            conn.execute("INSERT INTO meta(key,value) VALUES('title_version',?1),('stat_signature','same')", [old_version]).unwrap();
            conn.execute("INSERT INTO session_auto_titles(engine,session_id,title,fingerprint,user_turns,policy_version,updated_at) VALUES('cursor','aux',?1,'keep-fingerprint',1,1,1)", [super::super::truncate_chars("Request provenance (declared by the upstream caller, not independently authenticated):",80)]).unwrap();
            conn.execute("INSERT INTO session_archives(engine,session_id,workspace_path,snapshot_json,archived_at) VALUES('cursor','aux','/ws','original snapshot',1)", []).unwrap();
        }
        let tier = tier1_gate(&db, "same".into())?.expect("old Cursor cache must migrate despite unchanged stats");
        let (stats, stale) = prefetch_stat_keys(&db, tier.retitle_pending)?;
        assert!(stale.contains(&path_str));
        let candidate = Candidate { engine: "cursor", path: path.clone(), known_id: Some("aux".into()), known_workspace: Some("/ws".into()), agy_subagent: None };
        let row = prepare_candidate(&candidate, sig, &stats, &stale, &["/ws".into()]).unwrap();
        upsert_rows(&db, &[row], Some(&tier))?;
        {
            let conn = db.0.lock();
            let saved: (String, i64, String) = conn.query_row("SELECT title,pinned,custom_title FROM sessions", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
            assert_eq!(saved, ("修复标题 🚀".into(), 1, "用户标题".into()));
            let auto: (Option<String>, String) = conn.query_row("SELECT title,fingerprint FROM session_auto_titles", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
            assert_eq!(auto, (None,"keep-fingerprint".into()));
            assert_eq!(conn.query_row("SELECT snapshot_json FROM session_archives", [], |r| r.get::<_,String>(0)).unwrap(), "original snapshot");
        }
        assert!(tier1_gate(&db, "same".into())?.is_none());
        let (stats, stale) = prefetch_stat_keys(&db, false)?;
        assert!(prepare_candidate(&candidate, sig, &stats, &stale, &["/ws".into()]).is_none());
        // A meaningful automatic title is also user-visible state: keep it.
        db.0.lock().execute("UPDATE session_auto_titles SET title='合理自动标题'", []).unwrap();
        let row = prepare_candidate(&candidate, sig, &stats, &std::collections::HashSet::from([path_str]), &["/ws".into()]).unwrap();
        upsert_rows(&db, &[row], Some(&tier))?;
        assert_eq!(db.0.lock().query_row("SELECT title FROM session_auto_titles", [], |r| r.get::<_,String>(0)).unwrap(), "合理自动标题");
        db.0.lock().execute("DELETE FROM session_archives", []).unwrap();
        let sessions = super::super::reader::list_sessions_from(&db)?;
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].auxiliary_kind.as_deref(), Some(kind));
        assert_eq!(sessions[0].custom_title.as_deref(), Some("用户标题"));
        assert_eq!(sessions[0].title, "合理自动标题");
        assert!(sessions[0].pinned);
        assert_eq!(db.plugin_kv_get(crate::db::session_auxiliary::NAMESPACE, "cursor:aux")?, Some(serde_json::json!(kind)));
        // Reclassification must clear persisted metadata, not retain the old mark.
        let mut ordinary = prepare_candidate(&candidate, sig, &stats, &std::collections::HashSet::from([path.to_string_lossy().to_string()]), &["/ws".into()]).unwrap();
        ordinary.summary.auxiliary_kind = None;
        upsert_rows(&db, &[ordinary], Some(&tier))?;
        assert_eq!(super::super::reader::list_sessions_from(&db)?[0].auxiliary_kind, None);
        assert_eq!(db.plugin_kv_get(crate::db::session_auxiliary::NAMESPACE, "cursor:aux")?, None);
        std::fs::remove_dir_all(home).unwrap();
        }
        Ok(())
    }
    use super::*;

    /// Point HOME at a scratch dir for the duration of a test.
    /// Serialized: two tests mutating HOME in parallel would clobber each other.
    pub(crate) use crate::paths::HOME_ENV_LOCK as HOME_LOCK;
    pub struct HomeGuard {
        _lock: parking_lot::MutexGuard<'static, ()>,
        prev: HomeEnvPair,
    }
    impl HomeGuard {
        pub fn set(home: &Path) -> Self {
            let lock = HOME_LOCK.lock();
            let prev = std::env::var_os("HOME");
            std::env::set_var("HOME", home);
            // engine_home's test fallback reads HOME, then USERPROFILE on
            // Windows — both must point at the scratch home, and BOTH must
            // be restored on drop even when HOME was unset before (the
            // typical Windows case).
            let prev_profile = std::env::var_os("USERPROFILE");
            std::env::set_var("USERPROFILE", home);
            Self {
                _lock: lock,
                prev: HomeEnvPair(prev, prev_profile),
            }
        }
    }

    struct HomeEnvPair(Option<std::ffi::OsString>, Option<std::ffi::OsString>);

    impl Drop for HomeGuard {
        fn drop(&mut self) {
            let HomeEnvPair(home, profile) = &self.prev;
            match home {
                Some(value) => std::env::set_var("HOME", value),
                None => std::env::remove_var("HOME"),
            }
            match profile {
                Some(value) => std::env::set_var("USERPROFILE", value),
                None => std::env::remove_var("USERPROFILE"),
            }
        }
    }

    pub fn scratch_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ccgui-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Isolated real SQLite ACP history, registered and pinned but not yet indexed.
    pub(crate) fn with_unindexed_agy(test: impl FnOnce(&crate::db::Db, &Path, &Path, &str)) {
        let root = scratch_dir(&format!("native-acp-history-{}", uuid::Uuid::new_v4()));
        let _home = HomeGuard::set(&root);
        struct AgyHomeEnv(Option<std::ffi::OsString>);
        impl Drop for AgyHomeEnv {
            fn drop(&mut self) {
                match &self.0 {
                    Some(value) => std::env::set_var("ANTIGRAVITY_HOME", value),
                    None => std::env::remove_var("ANTIGRAVITY_HOME"),
                }
            }
        }
        let _agy_env = AgyHomeEnv(std::env::var_os("ANTIGRAVITY_HOME"));
        let agy_home = root.join(".gemini/antigravity-cli");
        std::env::set_var("ANTIGRAVITY_HOME", &agy_home);
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(agy_home.join("conversations")).unwrap();
        let sid = uuid::Uuid::new_v4().to_string();
        let session = agy_home.join(format!("conversations/{sid}.db"));
        let conn = rusqlite::Connection::open(&session).unwrap();
        conn.execute_batch("CREATE TABLE steps(idx INTEGER, step_type INTEGER, step_payload BLOB)").unwrap();
        conn.execute("INSERT INTO steps VALUES(0, 14, ?1)", [b"\x9a\x01\x07\x12\x05hello".as_slice()]).unwrap();
        drop(conn);
        let db = crate::db::Db::open_at(&root.join("app.db")).unwrap();
        db.0.lock().execute("INSERT INTO workspaces(id,path,name) VALUES('native-acp-ws',?1,'workspace')", [workspace.to_string_lossy().as_ref()]).unwrap();
        db.remember_agy_session_workspace(&sid, workspace.to_string_lossy().as_ref()).unwrap();
        test(&db, &workspace, &session, &sid);
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn agy_subagent_summary_changes_reclassify_unchanged_history() {
        with_unindexed_agy(|db, _, session, sid| {
            let summary_path = session.parent().unwrap().parent().unwrap().join("conversation_summaries.db");
            let summaries = rusqlite::Connection::open(summary_path).unwrap();
            summaries.execute_batch(
                "CREATE TABLE conversation_summaries (
                    conversation_id TEXT PRIMARY KEY, workspace_uris TEXT,
                    title TEXT, preview TEXT, step_count INTEGER
                )",
            ).unwrap();
            summaries.execute(
                "INSERT INTO conversation_summaries VALUES (?1, '[]', '', '', 1)", [sid],
            ).unwrap();
            let classification = || {
                super::super::reader::list_sessions_from(db).unwrap().into_iter()
                    .find(|row| row.session_id == sid).unwrap().auxiliary_kind
            };
            let before = stat_signature(session);
            assert_eq!(scan_with(db, || {}).unwrap().reparsed, 1);
            assert_eq!(classification(), None);
            db.0.lock().execute(
                "UPDATE sessions SET pinned=1, custom_title='Saved title' WHERE session_id=?1", [sid],
            ).unwrap();

            summaries.execute_batch(
                "ALTER TABLE conversation_summaries ADD COLUMN parent_conversation_id TEXT;
                 ALTER TABLE conversation_summaries ADD COLUMN nesting_depth INTEGER;
                 ALTER TABLE conversation_summaries ADD COLUMN agent_name TEXT;",
            ).unwrap();
            let set_parent = |parent: &str, depth, agent: &str| {
                summaries.execute(
                    "UPDATE conversation_summaries SET parent_conversation_id=?1,nesting_depth=?2,agent_name=?3 WHERE conversation_id=?4",
                    rusqlite::params![parent, depth, agent, sid],
                ).unwrap();
                assert_eq!(stat_signature(session), before);
                scan_with(db, || {}).unwrap();
            };
            let parent = uuid::Uuid::new_v4().to_string();
            for (parent, depth, agent) in [
                (sid, 1, "image-generator"), ("invalid", 1, "image-generator"),
                (parent.as_str(), 0, "image-generator"), (parent.as_str(), 1, ""),
            ] {
                set_parent(parent, depth, agent);
                assert_eq!(classification(), None);
            }
            set_parent(&parent, 1, "image-generator");
            assert_eq!(classification().as_deref(), Some("agy_subagent"));
            assert_eq!(scan_with(db, || {}).unwrap().reparsed, 0);
            let row = super::super::reader::list_sessions_from(db).unwrap().into_iter()
                .find(|row| row.session_id == sid).unwrap();
            assert!(row.pinned);
            assert_eq!(row.custom_title.as_deref(), Some("Saved title"));

            summaries.execute("UPDATE conversation_summaries SET nesting_depth=NULL", []).unwrap();
            db.0.lock().execute(
                "UPDATE sessions SET file_mtime_ms=0 WHERE session_id=?1", [sid],
            ).unwrap();
            assert_eq!(scan_with(db, || {}).unwrap().reparsed, 1);
            assert_eq!(classification().as_deref(), Some("agy_subagent"));

            set_parent("", 0, "");
            assert_eq!(classification(), None);
        });
    }

    #[test]
    fn agy_workspace_correction_reindexes_without_size_or_mtime_changes() {
        with_unindexed_agy(|db, workspace, session, sid| {
            let wrong = workspace.parent().unwrap().join("wrong/deeper/granted");
            std::fs::create_dir_all(&wrong).unwrap();
            db.0.lock().execute("INSERT INTO workspaces(id,path,name) VALUES('wrong',?1,'granted')", [wrong.to_string_lossy().as_ref()]).unwrap();
            db.remember_agy_session_workspace(sid, wrong.to_string_lossy().as_ref()).unwrap();
            let before = stat_signature(session).unwrap();
            assert_eq!(scan_with(db, || {}).unwrap().reparsed, 1);
            assert_eq!(scan_with(db, || {}).unwrap().reparsed, 0);
            let stored = || db.0.lock().query_row("SELECT workspace_path FROM sessions WHERE engine='agy' AND session_id=?1", [sid], |r| r.get::<_, String>(0)).unwrap();
            assert_eq!(stored(), wrong.to_string_lossy());
            db.remember_agy_session_workspace(sid, workspace.to_string_lossy().as_ref()).unwrap();
            assert_eq!(stat_signature(session), Some(before));
            let report = scan_with(db, || {}).unwrap();
            assert_eq!(report.reparsed, 1, "both global and per-file stat gates must notice workspace changes");
            assert_eq!(stored(), workspace.to_string_lossy());
            assert_eq!(stat_signature(session), Some(before));
            assert_eq!(scan_with(db, || {}).unwrap().reparsed, 0);
        });
    }

    #[test]
    fn agy_leader_branch_reindexes_stale_parent_workspace_without_mtime_changes() {
        with_unindexed_agy(|db, parent, session, sid| {
            let game = parent.join("game");
            std::fs::create_dir_all(&game).unwrap();
            crate::leader::ensure_schema(db).unwrap();
            let before = stat_signature(session).unwrap();
            {
                let mut conn = db.0.lock();
                let tx = conn.transaction().unwrap();
                tx.execute(
                    "INSERT INTO workspaces(id,path,name) VALUES('child-game',?1,'game')",
                    [game.to_string_lossy().as_ref()],
                )
                .unwrap();
                // Simulate a pre-pin cross-workspace AGY collaboration branch whose
                // native chat was misattributed to the parent workspace by an older scan.
                crate::db::Db::forget_agy_session_workspace_tx(&tx, sid).unwrap();
                tx.execute(
                    "INSERT INTO sessions(engine,session_id,workspace_path,file_path,file_size,file_mtime_ms)
                     VALUES('agy',?1,?2,?3,?4,?5)",
                    rusqlite::params![
                        sid,
                        parent.to_string_lossy().as_ref(),
                        session.to_string_lossy().as_ref(),
                        before.0,
                        before.1
                    ],
                )
                .unwrap();
                tx.execute(
                    "INSERT INTO leader_branches(id,parent_engine,parent_session_id,workspace_path,engine,session_id,state,record_json,permission)
                     VALUES('branch-1','agy','parent-sid',?1,'agy',?2,'failed','{}','auto')",
                    rusqlite::params![game.to_string_lossy().as_ref(), sid],
                )
                .unwrap();
                tx.commit().unwrap();
            }
            let stored = || {
                db.0.lock()
                    .query_row(
                        "SELECT workspace_path FROM sessions WHERE engine='agy' AND session_id=?1",
                        [sid],
                        |r| r.get::<_, String>(0),
                    )
                    .unwrap()
            };
            assert!(!crate::leader::same_workspace(&stored(), game.to_string_lossy().as_ref()));

            let report = scan_with(db, || {}).unwrap();
            assert_eq!(report.reparsed, 1, "active leader branch workspace must heal stale parent attribution");
            assert_eq!(stat_signature(session), Some(before));
            assert!(crate::leader::same_workspace(&stored(), game.to_string_lossy().as_ref()));
            assert_eq!(scan_with(db, || {}).unwrap().reparsed, 0);
        });
    }

    pub fn write_zstd_jsonl(path: &Path, lines: &[&str]) {
        use std::io::Write;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let file = std::fs::File::create(path).unwrap();
        let mut encoder = zstd::stream::write::Encoder::new(file, 0).unwrap();
        for line in lines {
            encoder.write_all(line.as_bytes()).unwrap();
            encoder.write_all(b"\n").unwrap();
        }
        encoder.finish().unwrap();
    }

    /// A custom codex home must not prune sessions indexed from a v0.9
    /// managed provider home — they live outside every codex home by design.
    #[test]
    fn prune_codex_outside_home_keeps_provider_home_sessions() -> Result<(), String> {
        let home = scratch_dir("prune-codex-legacy");
        let _guard = HomeGuard::set(&home);
        let legacy_dir = home
            .join(".ccgui")
            .join("codex-provider-homes")
            .join("p1")
            .join("sessions");
        let other_dir = home.join("elsewhere");
        std::fs::create_dir_all(&legacy_dir).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&other_dir).map_err(|e| e.to_string())?;
        let legacy_file = legacy_dir.join("rollout-old.jsonl");
        let other_file = other_dir.join("rollout-stray.jsonl");
        std::fs::write(&legacy_file, "").map_err(|e| e.to_string())?;
        std::fs::write(&other_file, "").map_err(|e| e.to_string())?;

        let db = crate::db::Db::open_at(&home.join("app.db")).map_err(|e| e.to_string())?;
        {
            let conn = db.0.lock();
            for (id, path) in [("keep", &legacy_file), ("drop", &other_file)] {
                conn.execute(
                    "INSERT INTO sessions(engine, session_id, workspace_path, file_path, file_size, file_mtime_ms, title) VALUES('codex', ?1, '/ws', ?2, 0, 0, 't')",
                    rusqlite::params![id, path.to_string_lossy().to_string()],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        let removed = prune_codex_sessions_outside_home(&db)?;
        assert!(removed);
        let remaining: Vec<String> = {
            let conn = db.0.lock();
            let mut stmt = conn
                .prepare("SELECT session_id FROM sessions ORDER BY session_id")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| r.get(0))
                .map_err(|e| e.to_string())?
                .collect::<rusqlite::Result<Vec<String>>>()
                .map_err(|e| e.to_string())?;
            rows
        };
        assert_eq!(remaining, ["keep"]);

        drop(db);
        std::fs::remove_dir_all(&home).ok();
        Ok(())
    }

    /// End-to-end: an omp file with a prepended title line is attributed to
    /// a registered workspace and parsed into the sessions table.
    #[test]
    fn scan_attributes_omp_session_with_title_head() -> Result<(), String> {
        let home = scratch_dir("scan-home");
        let workspace = home.join("ws");
        let sessions_dir = home.join(".omp").join("agent").join("sessions").join("-ws");
        std::fs::create_dir_all(&sessions_dir).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&workspace).map_err(|e| e.to_string())?;
        std::fs::write(
            sessions_dir.join("s.jsonl"),
            format!(
                "{}\n{}\n{}\n",
                "{\"type\":\"title\",\"v\":1,\"title\":\"t\"}",
                format!(
                    "{{\"type\":\"session\",\"version\":3,\"id\":\"sid-1\",\"timestamp\":\"2026-09-05T07:13:57.946Z\",\"cwd\":\"{}\"}}",
                    workspace.display().to_string().replace('\\', "\\\\")
                ),
                "{\"type\":\"message\",\"timestamp\":\"2026-09-05T07:14:06.682Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"hello\"}]}}",
            ),
        )
        .map_err(|e| e.to_string())?;

        let _guard = HomeGuard::set(&home);
        let db = crate::db::Db::open_at(&home.join("app.db")).map_err(|e| e.to_string())?;
        {
            let conn = db.0.lock();
            conn.execute(
                "INSERT INTO workspaces(id, path, name) VALUES('w1', ?1, 'ws')",
                [workspace.to_string_lossy().to_string()],
            )
            .map_err(|e| e.to_string())?;
        }
        let report = scan_with(&db, || {})?;
        assert_eq!(report.reparsed, 1);
        let title: String = {
            let conn = db.0.lock();
            conn.query_row(
                "SELECT title FROM sessions WHERE engine='omp' AND session_id='sid-1'",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?
        };
        assert_eq!(title, "hello");

        // Simulate a v6 cache with an unchanged rollout and an injected title.
        // The migration must bypass both stat caches and preserve custom titles.
        {
            let conn = db.0.lock();
            conn.execute(
                "UPDATE sessions SET title='<recommended_plugins>plugins', custom_title='My title'",
                [],
            )
            .map_err(|e| e.to_string())?;
            conn.execute("UPDATE meta SET value='6' WHERE key='title_version'", [])
                .map_err(|e| e.to_string())?;
        }
        let report = scan_with(&db, || {})?;
        assert_eq!(report.reparsed, 1);
        {
            let conn = db.0.lock();
            let (title, custom): (String, String) = conn
                .query_row(
                    "SELECT title, custom_title FROM sessions WHERE session_id='sid-1'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(|e| e.to_string())?;
            assert_eq!(title, "hello");
            assert_eq!(custom, "My title");
            let version: String = conn
                .query_row(
                    "SELECT value FROM meta WHERE key='title_version'",
                    [],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            assert_eq!(version, TITLE_VERSION);
        }
        assert_eq!(scan_with(&db, || {})?.reparsed, 0);
        drop(db);
        std::fs::remove_dir_all(&home).ok();
        Ok(())
    }

    /// Grok injects `<user_info>` as the first user turn and omits per-line
    /// timestamps. Scan must still title from `<user_query>` and sort by mtime.
    #[test]
    fn scan_grok_titles_from_user_query_and_uses_mtime() -> Result<(), String> {
        let home = scratch_dir("scan-grok-home");
        let workspace = home.join("ws");
        std::fs::create_dir_all(&workspace).map_err(|e| e.to_string())?;
        let encoded: String = workspace
            .to_string_lossy()
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect();
        let session_dir = home
            .join(".grok")
            .join("sessions")
            .join(&encoded)
            .join("sid-grok");
        std::fs::create_dir_all(&session_dir).map_err(|e| e.to_string())?;
        std::fs::write(
            session_dir.join("chat_history.jsonl"),
            concat!(
                "{\"type\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"<user_info>\\nOS Version: macos\\n</user_info>\"}]}\n",
                "{\"type\":\"user\",\"synthetic_reason\":\"system_reminder\",\"content\":[{\"type\":\"text\",\"text\":\"<system-reminder>x</system-reminder>\"}]}\n",
                "{\"type\":\"user\",\"prompt_index\":0,\"content\":[{\"type\":\"text\",\"text\":\"<user_query>这个鼠标移动上去</user_query>\"}]}\n",
                "{\"type\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"ok\"}]}\n",
            ),
        )
        .map_err(|e| e.to_string())?;

        let _guard = HomeGuard::set(&home);
        let db = crate::db::Db::open_at(&home.join("app.db")).map_err(|e| e.to_string())?;
        {
            let conn = db.0.lock();
            conn.execute(
                "INSERT INTO workspaces(id, path, name) VALUES('w1', ?1, 'ws')",
                [workspace.to_string_lossy().to_string()],
            )
            .map_err(|e| e.to_string())?;
        }
        let report = scan_with(&db, || {})?;
        assert_eq!(report.reparsed, 1);
        let (title, updated_at): (String, Option<i64>) = {
            let conn = db.0.lock();
            conn.query_row(
                "SELECT title, updated_at FROM sessions WHERE engine='grok' AND session_id='sid-grok'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| e.to_string())?
        };
        assert_eq!(title, "这个鼠标移动上去");
        assert!(
            updated_at.is_some() && updated_at.unwrap() > 0,
            "expected mtime fallback, got {updated_at:?}"
        );
        drop(db);
        std::fs::remove_dir_all(&home).ok();
        Ok(())
    }

    #[test]
    fn delete_unscanned_failed_sessions_on_first_attempt() -> Result<(), String> {
        let home = scratch_dir(&format!("delete-unscanned-{}", uuid::Uuid::new_v4()));
        let _home_guard = HomeGuard::set(&home);
        // HomeGuard owns HOME_LOCK; restore engine overrides even on a panic.
        struct EngineHomes(Vec<(&'static str, Option<std::ffi::OsString>)>);
        impl Drop for EngineHomes {
            fn drop(&mut self) {
                for (key, value) in &self.0 {
                    match value {
                        Some(value) => std::env::set_var(key, value),
                        None => std::env::remove_var(key),
                    }
                }
            }
        }
        let _engine_homes = EngineHomes(
            ["CODEX_HOME", "CLAUDE_CONFIG_DIR"]
                .into_iter()
                .map(|key| (key, std::env::var_os(key)))
                .collect(),
        );
        std::env::set_var("CODEX_HOME", home.join(".codex"));
        std::env::set_var("CLAUDE_CONFIG_DIR", home.join(".claude"));
        let workspace = home.join("ws");
        std::fs::create_dir_all(&workspace).map_err(|e| e.to_string())?;
        let db = crate::db::Db::open_at(&home.join("app.db")).map_err(|e| e.to_string())?;
        db.0.lock()
            .execute(
                "INSERT INTO workspaces(id,path,name) VALUES('w1',?1,'ws')",
                [workspace.to_string_lossy().as_ref()],
            )
            .map_err(|e| e.to_string())?;
        let session_id = "failed-first-turn";
        let claude_path = home
            .join(".claude")
            .join("projects")
            .join(super::super::claude_encode_project_path(
                &workspace.to_string_lossy(),
            ))
            .join(format!("{session_id}.jsonl"));
        let codex_path = home
            .join(".codex")
            .join("sessions")
            .join("2026")
            .join("09")
            .join("18")
            .join(format!("rollout-2026-09-18T00-00-00-{session_id}.jsonl"));
        let fixtures = [
            (
                "claude",
                claude_path,
                vec![serde_json::json!({
                    "type": "user", "sessionId": session_id,
                    "message": {"role": "user", "content": "hello"}
                })],
            ),
            (
                "codex",
                codex_path,
                vec![
                    serde_json::json!({"type": "session_meta", "payload": {
                        "id": session_id, "cwd": workspace.to_string_lossy()
                    }}),
                    serde_json::json!({"type": "response_item", "payload": {
                        "type": "message", "role": "user",
                        "content": [{"type": "input_text", "text": "hello"}]
                    }}),
                ],
            ),
        ];
        for (engine, path, lines) in &fixtures {
            // Each engine starts with a real file and no sessions-table row.
            std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
            let text = lines
                .iter()
                .map(serde_json::Value::to_string)
                .collect::<Vec<_>>()
                .join("\n")
                + "\n";
            std::fs::write(path, text).map_err(|e| e.to_string())?;
            db.remember_session_model(engine, session_id, "model", 1)?;
            db.remember_session_effort(engine, session_id, "high", 1)?;
            if *engine == "claude" {
                db.remember_claude_ultracode(session_id, false, 1)?;
            }
            let count: i64 =
                db.0.lock()
                    .query_row(
                        "SELECT COUNT(*) FROM sessions WHERE engine=?1 AND session_id=?2",
                        rusqlite::params![engine, session_id],
                        |r| r.get(0),
                    )
                    .map_err(|e| e.to_string())?;
            assert_eq!(count, 0);

            super::super::reader::delete_session_blocking(&db, engine, session_id)?;
            assert!(
                !path.exists(),
                "{engine}: first delete must remove the transcript"
            );
            scan_with(&db, || {})?;
            for table in ["sessions", "session_models", "session_efforts"] {
                let count: i64 = db
                    .0
                    .lock()
                    .query_row(
                        &format!("SELECT COUNT(*) FROM {table} WHERE engine=?1 AND session_id=?2"),
                        rusqlite::params![engine, session_id],
                        |r| r.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                assert_eq!(
                    count, 0,
                    "{engine}: {table} must stay deleted after scanning"
                );
            }
            if *engine == "claude" {
                let count: i64 = db.0.lock().query_row(
                    "SELECT COUNT(*) FROM session_claude_options WHERE session_id=?1",
                    [session_id], |r| r.get(0),
                ).map_err(|e| e.to_string())?;
                assert_eq!(count, 0, "Claude option must stay deleted after scanning");
            }
            // An already deleted session and one that never wrote a transcript
            // both complete without asking the user to delete a second time.
            super::super::reader::delete_session_blocking(&db, engine, session_id)?;
            db.remember_session_model(engine, "never-persisted", "model", 1)?;
            super::super::reader::delete_session_blocking(&db, engine, "never-persisted")?;
            let count: i64 = db.0.lock().query_row(
                "SELECT COUNT(*) FROM session_models WHERE engine=?1 AND session_id='never-persisted'",
                [engine], |r| r.get(0),
            ).map_err(|e| e.to_string())?;
            assert_eq!(count, 0);
        }
        db.0.lock()
            .execute("DROP TABLE meta", [])
            .map_err(|e| e.to_string())?;
        let error =
            super::super::reader::delete_session_blocking(&db, "codex", "scan-failed").unwrap_err();
        assert!(
            error.contains("scan before deleting codex/scan-failed"),
            "{error}"
        );
        assert!(error.contains("no such table"), "{error}");
        drop(db);
        std::fs::remove_dir_all(&home).map_err(|e| e.to_string())?;
        Ok(())
    }

    #[test]
    fn session_sidebar_assignment_survives_real_scan_and_database_reopen() -> Result<(), String> {
        let home = scratch_dir("scan-sidebar-placement");
        let workspace = home.join("source");
        let target = home.join("target");
        let sessions = home.join(".codex/sessions/2026/10/24");
        for directory in [&workspace, &target, &sessions] {
            std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
        }
        let transcript = sessions.join("rollout-2026-10-24T10-00-00-sidebar-scan.jsonl");
        let original = format!("{}\n{}\n",
            serde_json::json!({"type":"session_meta","payload":{"id":"sidebar-scan","cwd":workspace}}),
            serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Keep original history"}]}}));
        std::fs::write(&transcript, &original).map_err(|e| e.to_string())?;
        let _guard = HomeGuard::set(&home);
        let database = home.join("app.db");
        let db = crate::db::Db::open_at(&database).map_err(|e| e.to_string())?;
        for (id, directory) in [("source", &workspace), ("target", &target)] {
            db.0.lock().execute("INSERT INTO workspaces(id,path,name) VALUES(?1,?2,?1)",
                rusqlite::params![id, directory.to_string_lossy()]).map_err(|e| e.to_string())?;
        }
        assert_eq!(scan_with(&db, || {})?.reparsed, 1);
        crate::session_sidebar::assign(&db, "scan-placement".into(), vec![crate::session_sidebar::Assignment {
            engine: "codex".into(), session_id: "sidebar-scan".into(),
            expected_workspace_path: workspace.to_string_lossy().into_owned(),
            expected_sidebar_workspace_path: None,
            sidebar_workspace_path: Some(target.to_string_lossy().into_owned()),
        }])?;
        assert_eq!(std::fs::read_to_string(&transcript).map_err(|e| e.to_string())?, original);
        // A real history change forces scanner upsert instead of the signature fast path.
        std::fs::write(&transcript, format!("{original}\n")).map_err(|e| e.to_string())?;
        assert_eq!(scan_with(&db, || {})?.reparsed, 1);
        drop(db);
        let db = crate::db::Db::open_at(&database).map_err(|e| e.to_string())?;
        let listed = crate::history::reader::list_sessions_from(&db)?;
        let row = listed.iter().find(|s| s.session_id == "sidebar-scan").ok_or("scanned session missing")?;
        assert_eq!(row.sidebar_workspace_path.as_deref(), Some(target.to_string_lossy().as_ref()));
        assert_eq!(crate::session_sidebar::path_key(&row.workspace_path), crate::session_sidebar::path_key(&workspace.to_string_lossy()));
        drop(db);
        std::fs::remove_dir_all(&home).ok();
        Ok(())
    }

    /// Codex embeds its full base_instructions system prompt in the
    /// session_meta line, pushing line 1 past the old 16 KiB head-peek cap;
    /// the truncated line failed to parse and the rollout was never
    /// attributed. A >16 KiB session_meta must still scan.
    #[test]
    fn scan_identifies_codex_rollout_with_huge_session_meta() -> Result<(), String> {
        let home = scratch_dir("scan-codex-home");
        let workspace = home.join("ws");
        std::fs::create_dir_all(&workspace).map_err(|e| e.to_string())?;
        let rollout_dir = home
            .join(".codex")
            .join("sessions")
            .join("2026")
            .join("09")
            .join("06");
        std::fs::create_dir_all(&rollout_dir).map_err(|e| e.to_string())?;
        let big_instructions = "x".repeat(40 * 1024);
        let cwd_json = workspace.display().to_string().replace('\\', "\\\\");
        std::fs::write(
            rollout_dir.join("rollout-2026-09-06T21-52-11-sid-codex.jsonl"),
            format!(
                "{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"sid-codex\",\"cwd\":\"{cwd_json}\",\"base_instructions\":{{\"text\":\"{big_instructions}\"}}}}}}\n{{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\",\"role\":\"user\",\"content\":[{{\"type\":\"input_text\",\"text\":\"你好啊\"}}]}}}}\n",
            ),
        )
        .map_err(|e| e.to_string())?;

        let _guard = HomeGuard::set(&home);
        let db = crate::db::Db::open_at(&home.join("app.db")).map_err(|e| e.to_string())?;
        {
            let conn = db.0.lock();
            conn.execute(
                "INSERT INTO workspaces(id, path, name) VALUES('w1', ?1, 'ws')",
                [workspace.to_string_lossy().to_string()],
            )
            .map_err(|e| e.to_string())?;
        }
        let report = scan_with(&db, || {})?;
        assert_eq!(report.reparsed, 1);
        let title: String = {
            let conn = db.0.lock();
            conn.query_row(
                "SELECT title FROM sessions WHERE engine='codex' AND session_id='sid-codex'",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?
        };
        assert_eq!(title, "你好啊");
        drop(db);
        std::fs::remove_dir_all(&home).ok();
        Ok(())
    }

    /// Cursor CLI writes a Bugbot review as its own top-level transcript.
    /// The sidebar must keep the parent chat and drop the reviewer prompt.
    #[test]
    fn scan_skips_and_prunes_cursor_bugbot_sessions() -> Result<(), String> {
        struct CursorHomeGuard {
            prev: Option<std::ffi::OsString>,
        }
        impl Drop for CursorHomeGuard {
            fn drop(&mut self) {
                match &self.prev {
                    Some(value) => std::env::set_var("CURSOR_CONFIG_DIR", value),
                    None => std::env::remove_var("CURSOR_CONFIG_DIR"),
                }
            }
        }

        let home = scratch_dir("scan-cursor-bugbot");
        let workspace = home.join("ws");
        std::fs::create_dir_all(&workspace).map_err(|e| e.to_string())?;
        let _home_guard = HomeGuard::set(&home);
        let _cursor_guard = CursorHomeGuard {
            prev: std::env::var_os("CURSOR_CONFIG_DIR"),
        };
        // 【会话列表】测试必须读临时目录，不能落到本机真实的 Cursor 配置。
        std::env::set_var("CURSOR_CONFIG_DIR", home.join(".cursor"));
        let slug = super::super::discovery::cursor_encode_project_slug(
            &workspace.to_string_lossy(),
            true,
        );
        let transcripts = home
            .join(".cursor")
            .join("projects")
            .join(slug)
            .join("agent-transcripts");
        let parent_id = "parent";
        let child_id = "bugbot-child";
        let parent_path = transcripts.join(parent_id).join(format!("{parent_id}.jsonl"));
        let child_path = transcripts.join(child_id).join(format!("{child_id}.jsonl"));
        std::fs::create_dir_all(parent_path.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(child_path.parent().unwrap()).map_err(|e| e.to_string())?;
        let parent = serde_json::json!({
            "role": "user",
            "message": {"content": [{"type": "text", "text": "<timestamp>t</timestamp>\n<user_query>\n改一下模型列表\n</user_query>"}]}
        });
        let child = serde_json::json!({
            "role": "user",
            "message": {"content": [{"type": "text", "text": "<timestamp>t</timestamp>\n<user_query>\nYou are reviewing local code changes for bugs.\n\nA missed bug is far more costly than a false positive.\n</user_query>"}]}
        });
        std::fs::write(&parent_path, format!("{parent}\n")).map_err(|e| e.to_string())?;
        std::fs::write(&child_path, format!("{child}\n")).map_err(|e| e.to_string())?;

        let db = crate::db::Db::open_at(&home.join("app.db")).map_err(|e| e.to_string())?;
        {
            let conn = db.0.lock();
            conn.execute(
                "INSERT INTO workspaces(id, path, name) VALUES('w1', ?1, 'ws')",
                [workspace.to_string_lossy().to_string()],
            )
            .map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO sessions(engine, session_id, workspace_path, file_path, file_size, file_mtime_ms, title) VALUES('cursor', ?1, ?2, ?3, 1, 1, 'You are reviewing local code changes for bugs.')",
                rusqlite::params![
                    child_id,
                    workspace.to_string_lossy().to_string(),
                    child_path.to_string_lossy().to_string()
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        let report = scan_with(&db, || {})?;
        assert!(report.reparsed >= 1, "parent transcript was not indexed");
        let ids: Vec<String> = {
            let conn = db.0.lock();
            let mut stmt = conn
                .prepare("SELECT session_id FROM sessions WHERE engine='cursor' ORDER BY session_id")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?
        };
        assert_eq!(ids, vec![parent_id.to_string()]);
        drop(db);
        std::fs::remove_dir_all(&home).ok();
        Ok(())
    }

    /// Spawned Codex subagent rollouts share the parent's first user line.
    /// They must not become extra sidebar rows, and a previously indexed
    /// child must be pruned on the next scan.
    #[test]
    fn scan_skips_and_prunes_codex_subagent_rollouts() -> Result<(), String> {
        let home = scratch_dir("scan-codex-subagent");
        let workspace = home.join("ws");
        std::fs::create_dir_all(&workspace).map_err(|e| e.to_string())?;
        let rollout_dir = home
            .join(".codex")
            .join("sessions")
            .join("2026")
            .join("09")
            .join("10");
        std::fs::create_dir_all(&rollout_dir).map_err(|e| e.to_string())?;
        let cwd = workspace.display().to_string();
        let user = serde_json::json!({
            "type": "response_item",
            "payload": {
                "type": "message",
                "role": "user",
                "content": [{"type": "input_text", "text": "改一下"}]
            }
        });
        std::fs::write(
            rollout_dir.join("rollout-2026-09-10T00-00-00-parent.jsonl"),
            format!(
                "{}\n{}\n",
                serde_json::json!({"type":"session_meta","payload":{"id":"parent","cwd":cwd,"source":"vscode"}}),
                user
            ),
        )
        .map_err(|e| e.to_string())?;
        let child_path = rollout_dir.join("rollout-2026-09-10T00-00-01-child.jsonl");
        std::fs::write(
            &child_path,
            format!(
                "{}\n{}\n",
                serde_json::json!({
                    "type": "session_meta",
                    "payload": {
                        "id": "child",
                        "cwd": cwd,
                        "source": {"subagent": {"thread_spawn": {"parent_thread_id": "parent", "depth": 1}}}
                    }
                }),
                user
            ),
        )
        .map_err(|e| e.to_string())?;

        let _guard = HomeGuard::set(&home);
        let db = crate::db::Db::open_at(&home.join("app.db")).map_err(|e| e.to_string())?;
        {
            let conn = db.0.lock();
            conn.execute(
                "INSERT INTO workspaces(id, path, name) VALUES('w1', ?1, 'ws')",
                [workspace.to_string_lossy().to_string()],
            )
            .map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO sessions(engine, session_id, workspace_path, file_path, file_size, file_mtime_ms, title) VALUES('codex', 'child', ?1, ?2, 1, 1, '改一下')",
                rusqlite::params![workspace.to_string_lossy().to_string(), child_path.to_string_lossy().to_string()],
            )
            .map_err(|e| e.to_string())?;
        }
        let report = scan_with(&db, || {})?;
        assert_eq!(report.reparsed, 1);
        let ids: Vec<String> = {
            let conn = db.0.lock();
            let mut stmt = conn
                .prepare("SELECT session_id FROM sessions WHERE engine='codex' ORDER BY session_id")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        };
        assert_eq!(ids, vec!["parent".to_string()]);
        drop(db);
        std::fs::remove_dir_all(&home).ok();
        Ok(())
    }

    /// DSH writes one compressed log per spawned child. Those files must not
    /// become extra sidebar rows, and a previously indexed child must be
    /// pruned on the next scan.
    #[test]
    fn scan_skips_and_prunes_dsh_subagent_sessions() -> Result<(), String> {
        let home = scratch_dir("scan-dsh-subagent");
        let workspace = home.join("ws");
        std::fs::create_dir_all(&workspace).map_err(|e| e.to_string())?;
        let cwd = workspace.display().to_string();
        let escaped = cwd.replace('\\', "\\\\");
        let project = home.join(".dsh").join("sessions").join("--ws--");
        let parent_dir = project.join("parent");
        let child_dir = project.join("child");
        write_zstd_jsonl(
            &parent_dir.join("session.v3.jsonl.zstd"),
            &[
                &format!(
                    r#"{{"type":"session","version":3,"id":"parent","cwd":"{escaped}","createdAt":1,"isSeeded":false,"delegationDepth":0}}"#
                ),
                r#"{"type":"user/message","time":1,"data":{"content":[{"type":"text","text":"review"}]}}"#,
            ],
        );
        let child_path = child_dir.join("session.v3.jsonl.zstd");
        write_zstd_jsonl(
            &child_path,
            &[
                &format!(
                    r#"{{"type":"session","version":3,"id":"child","cwd":"{escaped}","createdAt":1,"isSeeded":false,"origin":"subagent","parentSession":"parent","delegationDepth":1}}"#
                ),
                r#"{"type":"user/message","time":1,"data":{"content":[{"type":"text","text":"你是一名只读代码评审员"}]}}"#,
            ],
        );
        let _guard = HomeGuard::set(&home);
        let db = crate::db::Db::open_at(&home.join("app.db")).map_err(|e| e.to_string())?;
        {
            let conn = db.0.lock();
            conn.execute(
                "INSERT INTO workspaces(id, path, name) VALUES('w1', ?1, 'ws')",
                [workspace.to_string_lossy().to_string()],
            )
            .map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO sessions(engine, session_id, workspace_path, file_path, file_size, file_mtime_ms, title) VALUES('dsh', 'child', ?1, ?2, 1, 1, '你是一名只读代码评审员')",
                rusqlite::params![workspace.to_string_lossy().to_string(), child_path.to_string_lossy().to_string()],
            )
            .map_err(|e| e.to_string())?;
        }
        let report = scan_with(&db, || {})?;
        assert_eq!(report.reparsed, 1);
        let ids: Vec<String> = {
            let conn = db.0.lock();
            let mut stmt = conn
                .prepare("SELECT session_id FROM sessions WHERE engine='dsh' ORDER BY session_id")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        };
        assert_eq!(ids, vec!["parent".to_string()]);
        drop(db);
        std::fs::remove_dir_all(&home).ok();
        Ok(())
    }

    #[test]
    fn default_codex_home_keeps_indexed_sessions() -> Result<(), String> {
        let home = scratch_dir("scan-codex-default-keep");
        let workspace = home.join("ws");
        std::fs::create_dir_all(&workspace).map_err(|e| e.to_string())?;
        let rollout = home
            .join(".codex")
            .join("sessions")
            .join("rollout-keep.jsonl");
        std::fs::create_dir_all(rollout.parent().unwrap()).map_err(|e| e.to_string())?;
        let _guard = HomeGuard::set(&home);
        let db = crate::db::Db::open_at(&home.join("app.db")).map_err(|e| e.to_string())?;
        {
            let conn = db.0.lock();
            conn.execute(
                "INSERT INTO workspaces(id, path, name) VALUES('w1', ?1, 'ws')",
                [workspace.to_string_lossy().to_string()],
            )
            .map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO sessions(engine, session_id, workspace_path, file_path, file_size, file_mtime_ms, title) VALUES('codex', 'keep', ?1, ?2, 1, 1, '默认目录')",
                rusqlite::params![
                    workspace.to_string_lossy().to_string(),
                    rollout.to_string_lossy().to_string()
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        scan_with(&db, || {})?;
        let count: i64 = {
            let conn = db.0.lock();
            conn.query_row(
                "SELECT COUNT(*) FROM sessions WHERE engine='codex' AND session_id='keep'",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?
        };
        assert_eq!(count, 1);
        drop(db);
        std::fs::remove_dir_all(&home).ok();
        Ok(())
    }

    #[test]
    fn scan_prunes_codex_rows_from_another_home() -> Result<(), String> {
        let home = scratch_dir("scan-codex-wrong-home");
        let workspace = home.join("ws");
        std::fs::create_dir_all(&workspace).map_err(|e| e.to_string())?;
        let _guard = HomeGuard::set(&home);
        let db = crate::db::Db::open_at(&home.join("app.db")).map_err(|e| e.to_string())?;
        {
            let conn = db.0.lock();
            conn.execute(
                "INSERT INTO workspaces(id, path, name) VALUES('w1', ?1, 'ws')",
                [workspace.to_string_lossy().to_string()],
            )
            .map_err(|e| e.to_string())?;
            conn.execute(
                "INSERT INTO sessions(engine, session_id, workspace_path, file_path, file_size, file_mtime_ms, title) VALUES('codex', 'old', ?1, '/Users/demo/.codex/sessions/old.jsonl', 1, 1, '旧目录')",
                [workspace.to_string_lossy().to_string()],
            )
            .map_err(|e| e.to_string())?;
        }
        scan_with(&db, || {})?;
        let count: i64 = {
            let conn = db.0.lock();
            conn.query_row(
                "SELECT COUNT(*) FROM sessions WHERE engine='codex'",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?
        };
        assert_eq!(count, 0);
        drop(db);
        std::fs::remove_dir_all(&home).ok();
        Ok(())
    }
}
