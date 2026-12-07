//! Durable accounting at model delivery boundaries. GUI snapshots and native
//! transcripts never pass through this projection. Counts survive task_send,
//! handoff, repeated reads, retries, and process recovery.
use super::*;

const NAMESPACE: &str = "$ccgui-task-return-budget-v1";
const HANDOFF_NAMESPACE: &str = "$ccgui-task-handoff-return-v1";
pub(super) const TEXT_LIMIT: usize = 32 * 1024;
const DELIVERY_LIMIT: usize = 4096;
/// Handoff summaries carry the primary session (up to 8,000 UTF-16 CJK units ≈
/// 24 KiB UTF-8 plus anchors) alongside selected child summaries.
const HANDOFF_PRIMARY_ALLOWANCE: usize = 24 * 1024;
const HANDOFF_PER_ROOT_ALLOWANCE: usize = 3072;
const HANDOFF_MAX_RETAINED_KEYS: usize = 256;
const IMAGE_LIMIT: usize = 8;
const EVIDENCE_LIMIT: usize = 32;

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Usage {
    text_bytes: usize,
    image_references: usize,
    evidence_references: usize,
    deliveries: u64,
    truncated_deliveries: u64,
    #[serde(default)]
    exhausted: bool,
}

fn telemetry(root: &str, usage: &Usage, truncated: bool) -> Value {
    json!({"taskId":root, "textBytes":usage.text_bytes,
        "textLimitBytes":TEXT_LIMIT, "imageReferences":usage.image_references,
        "imageReferenceLimit":IMAGE_LIMIT, "evidenceReferences":usage.evidence_references,
        "evidenceReferenceLimit":EVIDENCE_LIMIT, "deliveries":usage.deliveries,
        "truncatedDeliveries":usage.truncated_deliveries, "truncated":truncated,
        "exhausted":usage.exhausted || usage.text_bytes == TEXT_LIMIT,
        "accounting":"UTF-8 JSON task payload; budget telemetry and exhausted control records excluded"})
}

pub(super) fn snapshot(conn: &rusqlite::Connection, inner: &Inner, branches: &[LeaderBranch]) -> HashMap<String, Value> {
    branches.iter().map(|branch| {
        let stats = root_id(inner, branch).and_then(|root| load(conn, &root).map(|usage| telemetry(&root, &usage, false)));
        (branch.id.clone(), stats.unwrap_or_else(|_| json!({"unavailable":true})))
    }).collect()
}

fn root_id(inner: &Inner, branch: &LeaderBranch) -> Result<String, String> {
    let mut id = branch.id.clone();
    let mut seen = HashSet::new();
    loop {
        if !seen.insert(id.clone()) { return Err("Task return lineage is cyclic".into()); }
        let record = inner.branches.get(&id).ok_or("Task return lineage is missing")?;
        match &record.branch.handoff_from {
            Some(link) => id = link.branch_id.clone(),
            None => return Ok(id),
        }
    }
}

fn group_root(inner: &Inner, identity: &LeaderIdentity) -> Result<IdentityKey, String> {
    let mut current = identity.clone();
    let mut seen = HashSet::new();
    loop {
        if !seen.insert(key(&current)) { return Err("Task ownership ancestry is cyclic".into()); }
        let mut matches = inner.branches.values().filter(|r| r.branch.engine == current.engine
            && r.branch.session_id.as_deref() == Some(&current.session_id)
            && same_workspace(&r.branch.workspace_path, &current.workspace_path));
        let Some(record) = matches.next() else { return Ok(key(&current)); };
        if matches.next().is_some() { return Err("Task ownership ancestry is ambiguous".into()); }
        current = LeaderIdentity { engine: record.branch.parent_engine.clone(),
            session_id: record.branch.parent_session_id.clone(), workspace_path: record.branch.parent_workspace().into() };
    }
}

fn reject_indirect_return(inner: &Inner, source: &LeaderIdentity, target: &LeaderIdentity) -> Result<(), String> {
    if key(source) != key(target) && group_root(inner, source)? == group_root(inner, target)? {
        return Err("TASK_RETURN_REQUIRES_DIRECT_OWNER: route collaboration results through each task's direct owner and task_list/task_wait; cross-level and sibling transcript relay is not available".into());
    }
    Ok(())
}

fn load(conn: &rusqlite::Connection, root: &str) -> Result<Usage, String> {
    let raw: Option<String> = conn.query_row(
        "SELECT value FROM plugin_kv WHERE plugin_id=?1 AND key=?2",
        params![NAMESPACE, root], |r| r.get(0),
    ).optional().map_err(|e| e.to_string())?;
    let usage: Usage = raw.map(|raw| serde_json::from_str(&raw)
        .map_err(|_| "Invalid task return budget record".to_string())).transpose()?.unwrap_or_default();
    if usage.text_bytes > TEXT_LIMIT || usage.image_references > IMAGE_LIMIT
        || usage.evidence_references > EVIDENCE_LIMIT {
        return Err("Invalid task return budget counters".into());
    }
    Ok(usage)
}

fn save(conn: &rusqlite::Connection, root: &str, usage: &Usage) -> Result<(), String> {
    conn.execute("INSERT INTO plugin_kv(plugin_id,key,value) VALUES(?1,?2,?3)
        ON CONFLICT(plugin_id,key) DO UPDATE SET value=excluded.value",
        params![NAMESPACE, root, serde_json::to_string(usage).map_err(|e| e.to_string())?])
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn prefix(text: &str, bytes: usize) -> String {
    let mut end = bytes.min(text.len());
    while !text.is_char_boundary(end) { end -= 1; }
    text[..end].to_string()
}

fn safe_text(text: &str, limit: usize) -> String {
    // Never relay embedded raster data or arbitrarily large unbroken tokens.
    let text = text.split_whitespace().filter(|word| text_token_allowed(word)).collect::<Vec<_>>().join(" ");
    prefix(&text, limit)
}

fn text_token_allowed(word: &str) -> bool {
    (word.len() <= 512 || !word.is_ascii()) && !word.to_ascii_lowercase().contains("data:")
        && !word.contains("](") && !word.contains("![") && !word.contains('<')
        && !word.contains('>') && !image_path(word)
}

fn image_path(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".webp", ".gif", ".avif", ".bmp", ".svg"]
        .iter().any(|ext| path.split(['?', '#']).next().unwrap_or("").ends_with(ext))
}

fn strip_markdown_images(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'!' && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            let mut j = i + 2;
            while j < bytes.len() && bytes[j] != b']' && bytes[j] != b'\n' {
                j += 1;
            }
            if j + 1 < bytes.len() && bytes[j] == b']' && bytes[j + 1] == b'(' {
                let mut k = j + 2;
                let mut depth = 1usize;
                while k < bytes.len() && bytes[k] != b'\n' && depth > 0 {
                    match bytes[k] {
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    k += 1;
                }
                if depth == 0 {
                    out.push_str("[omitted media]");
                    i = k;
                    continue;
                }
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_embedded_media_token(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    if lower.contains("data:image/")
        || lower.contains("data:audio/")
        || lower.contains("data:video/")
        || lower.contains("data:font/")
        || lower.contains("data:application/octet-stream")
        || (lower.contains("data:") && lower.contains(";base64,"))
    {
        return true;
    }
    if word.is_ascii() && word.len() > 512 {
        let is_base64_blob = word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'_' | b'-'));
        if is_base64_blob || word.len() > 2048 {
            return true;
        }
    }
    false
}

/// Strip only genuine inline images / data-URLs / huge base64 blobs so handoff
/// summaries preserve code generics (`Result<T, E>`), arrows (`->`), Markdown
/// links (`[doc](path)`), and plain asset filenames (`logo.svg`).
fn sanitize_handoff_media(text: &str) -> String {
    let without_images = strip_markdown_images(text);
    without_images
        .split_inclusive(char::is_whitespace)
        .map(|token| {
            let word = token.trim_end_matches(char::is_whitespace);
            if !is_embedded_media_token(word) {
                token.to_owned()
            } else {
                format!("[omitted media]{}", &token[word.len()..])
            }
        })
        .collect()
}

fn quoted_payload_bytes(payload: &str) -> usize {
    let normalized = payload.replace("\r\n", "\n");
    let quoted: Vec<&str> = normalized
        .lines()
        .filter(|line| line.starts_with('>'))
        .collect();
    if quoted.is_empty() {
        payload.len()
    } else {
        quoted.join("\n").len()
    }
}

fn prune_handoff_kv(conn: &rusqlite::Connection, key_prefix: &str) {
    let _ = conn.execute(
        "DELETE FROM plugin_kv WHERE plugin_id=?1 AND key LIKE ?2 AND rowid NOT IN (
            SELECT rowid FROM plugin_kv WHERE plugin_id=?1 AND key LIKE ?2 ORDER BY rowid DESC LIMIT ?3
        )",
        params![HANDOFF_NAMESPACE, format!("{key_prefix}%"), HANDOFF_MAX_RETAINED_KEYS as i64],
    );
}

fn reference(value: &Value) -> Option<Value> {
    let path = value.as_str().or_else(|| value.get("path")?.as_str())?;
    if path.is_empty() || path.len() > 512 || path.to_ascii_lowercase().contains("data:") || path.contains('\n')
        || path.contains('<') || path.contains('>') { return None; }
    let mut result = json!({"path":path});
    if let Some(version) = value.get("version").and_then(Value::as_str) {
        result["version"] = json!(safe_text(version, 128));
    }
    Some(result)
}

const REPORT_ROOT_DEPTH: usize = 16;

/// Directories a declared relative path may be based on: the assigned
/// workspace and, when it sits inside a git repository, every ancestor up to
/// that repository root, because sessions often report repository-relative
/// paths. Without a repository only the workspace itself counts.
fn report_roots(workspace: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut roots = vec![workspace.to_path_buf()];
    let mut current = workspace;
    for _ in 0..REPORT_ROOT_DEPTH {
        if current.join(".git").exists() {
            return roots;
        }
        let Some(parent) = current.parent() else { break };
        roots.push(parent.to_path_buf());
        current = parent;
    }
    vec![workspace.to_path_buf()]
}

enum ArtifactCheck {
    /// URLs, `memory://`, `..` or paths outside the repository: not judged.
    Unverifiable,
    /// Found where the dispatch contract says: workspace-relative or absolute.
    Present,
    /// Found only from a parent directory (typically a repository-relative
    /// report). The receipt names the file actually matched so a same-named
    /// parent file never passes silently for a workspace file.
    PresentAt(std::path::PathBuf),
    Missing,
}

/// Collaboration sessions declare artifacts relative to their assigned
/// workspace or as absolute paths. The nearest parent hit up to the repository
/// root is tolerated but always reported with its resolved path.
fn check_artifact(workspace: &str, path: &str) -> ArtifactCheck {
    use std::path::{Component, Path, PathBuf};
    let workspace = Path::new(workspace);
    if path.contains("://") || !workspace.is_dir() {
        return ArtifactCheck::Unverifiable;
    }
    let roots = report_roots(workspace);
    let plain = |relative: &Path| relative.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    let declared = Path::new(path);
    if declared.is_absolute() {
        let Some(relative) = roots.iter().find_map(|root| declared.strip_prefix(root).ok()) else {
            return ArtifactCheck::Unverifiable;
        };
        if !plain(relative) { return ArtifactCheck::Unverifiable; }
        return if declared.exists() { ArtifactCheck::Present } else { ArtifactCheck::Missing };
    }
    if !plain(declared) { return ArtifactCheck::Unverifiable; }
    let under = |root: &Path| -> PathBuf {
        let mut joined = root.to_path_buf();
        joined.extend(declared.components().filter(|c| matches!(c, Component::Normal(_))));
        joined
    };
    if under(workspace).exists() { return ArtifactCheck::Present; }
    roots.iter().skip(1).map(|root| under(root)).find(|candidate| candidate.exists())
        .map_or(ArtifactCheck::Missing, ArtifactCheck::PresentAt)
}

const REPORT_KEYS: [&str; 5] = ["summary", "artifacts", "evidence", "acceptance", "unresolved"];
const TRAILING_OBJECT_ATTEMPTS: usize = 256;

/// The collaboration session's closing JSON report. The report sits at the
/// end of the reply, so a fence or object that closes the reply wins over an
/// earlier ```json example in the prose; an unfenced trailing object counts
/// only when it carries report keys. The original last-```json rule remains
/// the fallback for replies with trailing prose.
fn final_report(raw: &str) -> Option<Value> {
    let tail = raw.trim_end();
    let is_report = |value: &Value| value.as_object()
        .is_some_and(|object| REPORT_KEYS.iter().any(|key| object.contains_key(*key)));
    if let Some(body) = tail.strip_suffix("```").and_then(|inner| inner.rsplit_once("```")).map(|(_, body)| body) {
        let content = match body.split_once('\n') {
            Some((tag, rest)) if tag.trim().chars().all(|c| c.is_ascii_alphanumeric()) => rest,
            _ => body,
        };
        if let Some(value) = serde_json::from_str::<Value>(content.trim()).ok().filter(is_report) {
            return Some(value);
        }
    }
    if tail.ends_with('}') {
        let candidates = tail.match_indices('{').map(|(index, _)| index).rev().take(TRAILING_OBJECT_ATTEMPTS);
        for start in candidates {
            if let Some(value) = serde_json::from_str::<Value>(&tail[start..]).ok().filter(is_report) {
                return Some(value);
            }
        }
    }
    let legacy = raw.rsplit_once("```json").map(|(_, tail)| tail.split("```").next().unwrap_or(tail))
        .unwrap_or(raw).trim();
    serde_json::from_str(legacy).ok()
}

pub(super) fn receipt(view: &Value) -> Value {
    let source = view.get("delegation").filter(|v| v.is_object()).unwrap_or(view);
    let raw = source.get("result").and_then(Value::as_str).unwrap_or("");
    let parsed = final_report(raw);
    let structured = parsed.as_ref().filter(|v| v.is_object());
    let mut start = raw.len().saturating_sub(1024);
    while !raw.is_char_boundary(start) { start += 1; }
    let excerpt = &raw[start..];
    let field = |name: &str, fallback: &str, max: usize| -> String {
        safe_text(structured.and_then(|v| v.get(name)).and_then(Value::as_str).unwrap_or(fallback), max)
    };
    let refs = |name: &str| -> Vec<Value> {
        structured.and_then(|v| v.get(name)).and_then(Value::as_array)
            .into_iter().flatten().filter_map(reference).take(EVIDENCE_LIMIT).collect()
    };
    let mut artifacts = refs("artifacts");
    let settled = matches!(source.get("state").and_then(Value::as_str),
        Some("completed" | "failed" | "stopped" | "unknown"));
    if let Some(workspace) = view.get("workspacePath").and_then(Value::as_str).filter(|_| settled) {
        for artifact in &mut artifacts {
            let Some(path) = artifact["path"].as_str() else { continue };
            match check_artifact(workspace, path) {
                ArtifactCheck::Missing => artifact["missing"] = json!(true),
                ArtifactCheck::PresentAt(resolved) => artifact["resolvedPath"] = json!(resolved.to_string_lossy()),
                ArtifactCheck::Present | ArtifactCheck::Unverifiable => {}
            }
        }
    }
    let evidence = refs("evidence");
    let references_filtered = [("artifacts", artifacts.len()), ("evidence", evidence.len())]
        .into_iter().any(|(name, kept)| structured.and_then(|v| v.get(name))
            .and_then(Value::as_array).is_some_and(|refs| refs.len() != kept));
    let fields_filtered = [("summary", 1024), ("acceptance", 512), ("unresolved", 512)]
        .into_iter().any(|(name, limit)| structured.and_then(|v| v.get(name)).and_then(Value::as_str)
            .is_some_and(|text| safe_text(text, limit) != text));
    json!({
        "status": source.get("state").cloned().unwrap_or(json!("unknown")),
        "summary": field("summary", excerpt, 1024),
        "artifacts": artifacts,
        "evidence": evidence,
        "acceptance": field("acceptance", "Not independently verified by the host", 512),
        "hostVerified": false,
        "unresolved": field("unresolved", source.get("error").and_then(Value::as_str).unwrap_or(""), 512),
        "sourceFormat": if structured.is_some() { "structured" } else { "bounded_excerpt" },
        "sourceTruncated": source.get("resultTruncated").and_then(Value::as_bool).unwrap_or(false)
            || references_filtered || fields_filtered || structured.is_none() && safe_text(excerpt, 1024) != raw,
    })
}

fn project(mut view: Value) -> Value {
    let summary = view.get("receipt").cloned().unwrap_or_else(|| receipt(&view));
    // Retain host control fields needed for wait marks, questions and ownership.
    // Never return assignments, raw logs, input images or queued message text.
    for target in [&mut view] {
        if let Some(obj) = target.as_object_mut() {
            for key in ["result", "task", "taskPreview", "images", "queuedSends", "error", "title"] { obj.remove(key); }
        }
    }
    if let Some(obj) = view.get_mut("delegation").and_then(Value::as_object_mut) {
        for key in ["result", "task", "taskPreview", "images", "error", "costApproval"] { obj.remove(key); }
    }
    // Preserve ordinary option labels exactly so the main session can answer.
    // Approvals stay with the human; large/media-bearing question bodies remain
    // in the unchanged GUI record instead of becoming an unmetered bypass.
    if let Some(questions) = view.get_mut("pendingQuestions").and_then(Value::as_array_mut) {
        for question in questions { if let Some(obj) = question.as_object_mut() {
            let body = obj.get("questions").and_then(|value| serde_json::to_string(value).ok());
            let readable = obj.get("isApproval") != Some(&Value::Bool(true)) && body.as_ref().is_some_and(|body| {
                body.len() <= 2048 && !body.to_ascii_lowercase().contains("data:")
                    && !body.contains("![") && !body.to_ascii_lowercase().contains("<img")
            });
            obj.retain(|key, _| matches!(key.as_str(), "requestId" | "isApproval" | "askedAt") || readable && key == "questions");
            if !readable { obj.insert("questionsOmitted".into(), json!(true)); }
        } }
    }
    if let Some(obj) = view.get_mut("costApproval").and_then(Value::as_object_mut) {
        obj.retain(|key, _| matches!(key.as_str(), "id" | "state" | "reason"));
    }
    view["receipt"] = summary;
    view
}

fn encoded_len(value: &Value) -> Result<usize, String> {
    serde_json::to_vec(value).map(|v| v.len()).map_err(|e| e.to_string())
}

fn deliver(conn: &rusqlite::Connection, root: &str, view: Value) -> Result<Value, String> {
    let mut usage = load(conn, root)?;
    let mut output = project(view);
    let mut truncated = output["receipt"]["sourceTruncated"] == true
        || output.get("pendingQuestions").and_then(Value::as_array).is_some_and(|questions|
            questions.iter().any(|question| question["questionsOmitted"] == true));
    let mut images = 0;
    let mut evidence = 0;
    for field in ["artifacts", "evidence"] {
        if let Some(refs) = output["receipt"][field].as_array_mut() {
            refs.retain(|r| {
                let image = image_path(r["path"].as_str().unwrap_or(""));
                let allowed = evidence < EVIDENCE_LIMIT.saturating_sub(usage.evidence_references)
                    && (!image || images < IMAGE_LIMIT.saturating_sub(usage.image_references));
                if allowed { evidence += 1; images += usize::from(image); } else { truncated = true; }
                allowed
            });
        }
    }
    let available = if usage.exhausted { 0 } else { TEXT_LIMIT.saturating_sub(usage.text_bytes).min(DELIVERY_LIMIT) };
    while encoded_len(&output)? > available {
        let removed = output["receipt"]["evidence"].as_array_mut().and_then(Vec::pop)
            .or_else(|| output["receipt"]["artifacts"].as_array_mut().and_then(Vec::pop));
        let Some(removed) = removed else { break; };
        evidence -= 1;
        images -= usize::from(image_path(removed["path"].as_str().unwrap_or("")));
        truncated = true;
    }
    for key in ["summary", "unresolved", "acceptance"] {
        if encoded_len(&output)? <= available { break; }
        output["receipt"][key] = json!("");
        truncated = true;
    }
    if encoded_len(&output)? > available {
        output["receipt"]["artifacts"] = json!([]);
        output["receipt"]["evidence"] = json!([]);
        images = 0;
        evidence = 0;
        truncated = true;
    }
    let bytes = encoded_len(&output)?;
    if bytes > available {
        if let Some(questions) = output.get_mut("pendingQuestions").and_then(Value::as_array_mut) {
            for question in questions {
                if let Some(obj) = question.as_object_mut() {
                    if obj.remove("questions").is_some() {
                        obj.insert("questionsOmitted".into(), json!(true));
                        truncated = true;
                    }
                }
            }
        }
    }
    let bytes = encoded_len(&output)?;
    usage.deliveries = usage.deliveries.saturating_add(1);
    if bytes > available {
        // Exhaustion is an out-of-band control record, never a raw-content
        // fallback. No task text, paths, errors or images survive this branch.
        output = json!({"id":output["id"], "state":output["state"],
            "delegation": {"requestId": output["delegation"]["requestId"],
                "runId":output["delegation"]["runId"], "state":output["delegation"]["state"]},
            "returnBudgetExhausted": true});
        truncated = true;
        usage.exhausted = true;
    } else {
        usage.text_bytes += bytes;
        usage.image_references += images;
        usage.evidence_references += evidence;
    }
    if truncated { usage.truncated_deliveries = usage.truncated_deliveries.saturating_add(1); }
    save(conn, root, &usage)?;
    output["returnBudget"] = telemetry(root, &usage, truncated);
    Ok(output)
}

impl LeaderManager {
    /// A mixed handoff summary cannot reliably attribute individual sentences
    /// to source chats. Charge every byte, evenly across its verified logical
    /// task roots, and use the smallest remaining share for admission.
    pub(super) fn prepare_handoff_summary(&self, branch_ids: &[String], text: &str) -> Result<String, String> {
        if branch_ids.is_empty() { return Ok(text.into()); }
        let inner = self.inner.lock();
        let mut roots = std::collections::BTreeSet::new();
        for id in branch_ids {
            let branch = &inner.branches.get(id).ok_or("Handoff return task is missing")?.branch;
            roots.insert(root_id(&inner, branch)?);
        }
        const MARKER: &str = "\n[Collaboration return truncated; inspect original chats for full evidence.]";
        // Preserve full primary session handoff summary (up to 8,000 UTF-16 CJK
        // units + anchors) while still bounding runaway mixed handoff payloads.
        let available = HANDOFF_PRIMARY_ALLOWANCE + HANDOFF_PER_ROOT_ALLOWANCE * roots.len();
        // Preserve Markdown/code/links/filenames while excluding inline media
        // and base64/binary blobs.
        let sanitized = sanitize_handoff_media(text);
        let truncated = sanitized.len() > available;
        let mut bounded = if truncated { prefix(&sanitized, available.saturating_sub(MARKER.len())) } else { sanitized };
        if truncated { bounded.push_str(MARKER); }
        let bounded = bounded.trim().replace("\r\n", "\n");
        let mut ids = branch_ids.to_vec();
        ids.sort(); ids.dedup();
        let fingerprint = arguments_fingerprint(&json!([ids, bounded]))?;
        let conn = self.db.0.lock();
        conn.execute("INSERT INTO plugin_kv(plugin_id,key,value) VALUES(?1,?2,?3)
            ON CONFLICT(plugin_id,key) DO UPDATE SET value=excluded.value", params![HANDOFF_NAMESPACE,
                format!("source:{fingerprint}"), json!({"branchIds":ids,"truncated":truncated}).to_string()])
            .map_err(|e| e.to_string())?;
        prune_handoff_kv(&conn, "source:");
        Ok(bounded)
    }

    pub(super) fn admit_handoff_return(&self, run_id: &str, request_id: &str,
        branch_ids: &[String], summary: &str, payload: &str) -> Result<(), String> {
        text_limit(run_id, "run_id", 128)?;
        text_limit(request_id, "request_id", 128)?;
        if branch_ids.is_empty() || branch_ids.len() > 64 { return Err("Invalid handoff return sources".into()); }
        let mut ids = branch_ids.to_vec(); ids.sort(); ids.dedup();
        let normalized_summary = summary.trim().replace("\r\n", "\n");
        let source_fingerprint = arguments_fingerprint(&json!([ids, normalized_summary]))?;
        let fingerprint = arguments_fingerprint(&json!([request_id, source_fingerprint, payload]))?;
        let expected_quote = normalized_summary.split('\n').map(|line| format!("> {line}"))
            .collect::<Vec<_>>().join("\n");
        let canonical = |text: &str| text.replace("\r\n", "\n").split('\n')
            .map(|line| if line == "> " { ">" } else { line }).collect::<Vec<_>>().join("\n");
        let canonical_payload = canonical(payload);
        let canonical_expected = canonical(&expected_quote);
        let contains_exact_quote = canonical_payload.contains(&canonical_expected);
        if payload.trim().is_empty() {
            return Err("Handoff return payload is empty".into());
        }
        if !contains_exact_quote && sanitize_handoff_media(payload) != payload {
            return Err("Handoff return cannot embed inline media or binary blobs".into());
        }
        let inner = self.inner.lock();
        let mut conn = self.db.0.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
        let source: String = tx.query_row("SELECT value FROM plugin_kv WHERE plugin_id=?1 AND key=?2",
            params![HANDOFF_NAMESPACE, format!("source:{source_fingerprint}")], |r| r.get(0))
            .map_err(|_| "Handoff generated-source provenance is unavailable; regenerate the summary".to_string())?;
        let source: Value = serde_json::from_str(&source).map_err(|_| "Invalid handoff return provenance".to_string())?;
        if source["branchIds"] != json!(ids) || !source["truncated"].is_boolean() {
            return Err("Invalid handoff return provenance".into());
        }
        let previous: Option<String> = tx.query_row("SELECT value FROM plugin_kv WHERE plugin_id=?1 AND key=?2",
            params![HANDOFF_NAMESPACE, format!("run:{run_id}")], |r| r.get(0)).optional().map_err(|e| e.to_string())?;
        if let Some(previous) = previous {
            return if previous == fingerprint { Ok(()) } else { Err("Handoff run is already bound to another request or payload".into()) };
        }
        let mut roots = std::collections::BTreeSet::new();
        for id in &ids {
            roots.insert(root_id(&inner, &inner.branches.get(id).ok_or("Handoff return source is missing")?.branch)?);
        }
        let count = roots.len();
        let max_payload = HANDOFF_PRIMARY_ALLOWANCE + HANDOFF_PER_ROOT_ALLOWANCE * count + 8192;
        if payload.len() > max_payload {
            return Err("HANDOFF_RETURN_BUDGET_EXHAUSTED: generated collaboration summary exceeds its remaining return budget; inspect original chats manually".into());
        }
        // Only charge the quoted collaboration summary portion (excluding
        // unquoted continuation instructions) and bound each child root's
        // attributable share to DELIVERY_LIMIT so full primary-session
        // summaries + anchors are never rejected when combined with a child.
        let chargeable_bytes = quoted_payload_bytes(payload);
        for (index, root) in roots.into_iter().enumerate() {
            let mut usage = load(&tx, &root)?;
            let share = chargeable_bytes / count + usize::from(index < chargeable_bytes % count);
            let bytes = share.min(DELIVERY_LIMIT);
            if usage.exhausted || bytes > TEXT_LIMIT.saturating_sub(usage.text_bytes) {
                return Err("HANDOFF_RETURN_BUDGET_EXHAUSTED: generated collaboration summary exceeds its remaining return budget; inspect original chats manually".into());
            }
            usage.text_bytes += bytes;
            usage.deliveries = usage.deliveries.saturating_add(1);
            if source["truncated"] == true { usage.truncated_deliveries = usage.truncated_deliveries.saturating_add(1); }
            save(&tx, &root, &usage)?;
        }
        tx.execute("INSERT INTO plugin_kv(plugin_id,key,value) VALUES(?1,?2,?3)",
            params![HANDOFF_NAMESPACE, format!("run:{run_id}"), fingerprint]).map_err(|e| e.to_string())?;
        prune_handoff_kv(&tx, "run:");
        tx.commit().map_err(|e| e.to_string())?;
        self.emitter.emit_json(CHANGED, "null");
        Ok(())
    }

    pub(super) fn budget_dispatch_error(&self, caller: &Caller, parent: &LeaderIdentity, arguments: &Value, error: &str) -> Result<String, String> {
        let inner = self.inner.lock();
        // An authorization failure must never become an alternate way to read
        // a branch through the failure receipt projection.
        self.authorize(&inner, caller)?;
        let branch_id = arguments.get("branch_id").and_then(Value::as_str)
            .and_then(|id| self.resolve_child_id(&inner, parent, id).ok())
            .or_else(|| arguments.get("request_id").and_then(Value::as_str)
                .and_then(|id| inner.requests.get(&(key(parent), id.into())))
                .map(|request| request.branch_id.clone()));
        let Some(record) = branch_id.and_then(|id| inner.branches.get(&id)) else {
            return Ok(safe_text(error, 512));
        };
        let mut view = encoded(&record.branch)?;
        // Deliver the failure through the same projection, never the raw native
        // launch error (which can contain arbitrarily long tool output).
        let source = if view.get("delegation").is_some_and(Value::is_object) { &mut view["delegation"] } else { &mut view };
        source["result"] = json!("");
        source["error"] = json!(error);
        let bounded = self.budget_response_locked(&inner, parent, json!({"branch":view}))?;
        serde_json::to_string(&bounded).map_err(|e| e.to_string())
    }

    pub(super) fn budget_response_locked(&self, inner: &Inner, parent: &LeaderIdentity, mut response: Value) -> Result<Value, String> {
        let mut conn = self.db.0.lock();
        // IMMEDIATE also serializes independently opened connections/processes.
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
        let apply = |view: &mut Value| -> Result<(), String> {
            let id = view.get("actualBranchId").or_else(|| view.get("id")).and_then(Value::as_str)
                .ok_or("Task return branch identity missing")?;
            let branch = &inner.branches.get(id).ok_or("Task return branch missing")?.branch;
            if !belongs(branch, parent) { return Err("Task return ownership mismatch".into()); }
            *view = deliver(&tx, &root_id(inner, branch)?, view.clone())?;
            Ok(())
        };
        if let Some(views) = response.get_mut("branches").and_then(Value::as_array_mut) {
            for view in views { apply(view)?; }
        } else if let Some(view) = response.get_mut("branch").filter(|v| v.is_object()) {
            apply(view)?;
        } else if response.get("id").is_some() { apply(&mut response)?; }
        tx.commit().map_err(|e| e.to_string())?;
        self.emitter.emit_json(CHANGED, "null");
        Ok(response)
    }

    pub(super) fn budget_chat_return(&self, parent: &LeaderIdentity, target: &LeaderIdentity, response: Value) -> Result<Value, String> {
        let inner = self.inner.lock();
        let mut matches = inner.branches.values().filter(|r| belongs(&r.branch, parent)
            && r.branch.engine == target.engine && r.branch.session_id.as_deref() == Some(&target.session_id)
            && same_workspace(&r.branch.workspace_path, &target.workspace_path));
        let Some(record) = matches.next() else {
            reject_indirect_return(&inner, parent, target)?;
            return Ok(response);
        };
        if matches.next().is_some() { return Err("Ambiguous task return relationship".into()); }
        let view = encoded(&record.branch)?;
        self.budget_response_locked(&inner, parent, json!({"branch":view,"managedTaskReturn":true}))
    }

    pub(super) fn budget_managed_question(&self, sender: &LeaderIdentity, target: &LeaderIdentity, text: &str) -> Result<String, String> {
        self.budget_question(sender, target, text, false)
    }

    pub(super) fn budget_managed_question_exact(&self, sender: &LeaderIdentity, target: &LeaderIdentity, text: &str) -> Result<(), String> {
        self.budget_question(sender, target, text, true).map(|_| ())
    }

    fn budget_question(&self, sender: &LeaderIdentity, target: &LeaderIdentity, text: &str, exact: bool) -> Result<String, String> {
        let inner = self.inner.lock();
        let mut matches = inner.branches.values().filter(|r| belongs(&r.branch, target)
            && r.branch.engine == sender.engine && r.branch.session_id.as_deref() == Some(&sender.session_id)
            && same_workspace(&r.branch.workspace_path, &sender.workspace_path));
        let Some(record) = matches.next() else {
            reject_indirect_return(&inner, sender, target)?;
            return Ok(text.into());
        };
        if matches.next().is_some() { return Err("Ambiguous task return relationship".into()); }
        let root = root_id(&inner, &record.branch)?;
        let mut conn = self.db.0.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
        let mut usage = load(&tx, &root)?;
        let remaining = if usage.exhausted { 0 } else { TEXT_LIMIT.saturating_sub(usage.text_bytes).min(DELIVERY_LIMIT) };
        if exact && (text.len() > remaining || !text.split_whitespace().all(text_token_allowed)) {
            return Err("TASK_RETURN_BUDGET_EXCEEDED: shorten the question or remove embedded media; no message was queued and no budget was charged".into());
        }
        if remaining == 0 {
            usage.exhausted = true;
            usage.truncated_deliveries = usage.truncated_deliveries.saturating_add(1);
            save(&tx, &root, &usage)?;
            tx.commit().map_err(|e| e.to_string())?;
            self.emitter.emit_json(CHANGED, "null");
            return Err("TASK_RETURN_BUDGET_EXHAUSTED: inspect the collaboration chat manually".into());
        }
        let mut bounded = if exact { text.to_owned() } else { safe_text(text, remaining) };
        if bounded != text {
            const MARKER: &str = " [TASK_RETURN_TRUNCATED; inspect collaboration chat]";
            if remaining >= MARKER.len() {
                bounded = prefix(&bounded, remaining - MARKER.len());
                bounded.push_str(MARKER);
            }
        }
        usage.text_bytes += bounded.len();
        usage.deliveries = usage.deliveries.saturating_add(1);
        if bounded != text { usage.truncated_deliveries = usage.truncated_deliveries.saturating_add(1); }
        save(&tx, &root, &usage)?;
        tx.commit().map_err(|e| e.to_string())?;
        self.emitter.emit_json(CHANGED, "null");
        Ok(bounded)
    }
}

pub(crate) fn budget_chat_return(parent: &LeaderIdentity, target: &LeaderIdentity, response: Value) -> Result<Value, String> {
    manager()?.budget_chat_return(parent, target, response)
}

pub(crate) fn budget_managed_question(sender: &LeaderIdentity, target: &LeaderIdentity, text: &str) -> Result<String, String> {
    manager()?.budget_managed_question(sender, target, text)
}

pub(crate) fn budget_managed_question_exact(sender: &LeaderIdentity, target: &LeaderIdentity, text: &str) -> Result<(), String> {
    manager()?.budget_managed_question_exact(sender, target, text)
}

pub(crate) fn prepare_handoff_summary(branch_ids: &[String], text: &str) -> Result<String, String> {
    if branch_ids.is_empty() { return Ok(text.into()); }
    manager()?.prepare_handoff_summary(branch_ids, text)
}

#[tauri::command]
pub async fn task_admit_handoff_return(window: tauri::WebviewWindow, run_id: String, request_id: String,
    branch_ids: Vec<String>, summary: String, payload: String) -> Result<(), String> {
    require_main(&window)?;
    manager()?.admit_handoff_return(&run_id, &request_id, &branch_ids, &summary, &payload)
}

/// Called in the wakeup claim transaction. Reserving before send is conservative
/// on transport failure: a retry cannot reset a task's accumulated usage.
pub(super) fn charge_wakeup(conn: &rusqlite::Connection, inner: &Inner, branch_id: &str, bytes: usize) -> Result<bool, String> {
    let branch = &inner.branches.get(branch_id).ok_or("Wakeup branch missing")?.branch;
    let root = root_id(inner, branch)?;
    let mut usage = load(conn, &root)?;
    if usage.exhausted || bytes > TEXT_LIMIT.saturating_sub(usage.text_bytes) {
        usage.truncated_deliveries = usage.truncated_deliveries.saturating_add(1);
        usage.exhausted = true;
        save(conn, &root, &usage)?;
        return Ok(false);
    }
    usage.text_bytes += bytes;
    usage.deliveries = usage.deliveries.saturating_add(1);
    save(conn, &root, &usage)?;
    Ok(true)
}

#[cfg(test)]
mod storage_tests {
    use super::*;

    #[test]
    fn return_budget_separate_sqlite_connections_serialize_debits() {
        let path = std::env::temp_dir().join(format!("ccgui-return-budget-{}.sqlite", uuid::Uuid::new_v4()));
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE plugin_kv(plugin_id TEXT,key TEXT,value TEXT,PRIMARY KEY(plugin_id,key));").unwrap();
        drop(conn);
        let handles: Vec<_> = (0..12).map(|_| {
            let path = path.clone();
            std::thread::spawn(move || {
                let mut conn = rusqlite::Connection::open(path).unwrap();
                conn.busy_timeout(Duration::from_secs(10)).unwrap();
                let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
                let result = deliver(&tx, "root", json!({"id":"root","state":"running","result":"中文 🚀"})).unwrap();
                tx.commit().unwrap();
                result["returnBudget"]["deliveries"].as_u64().unwrap()
            })
        }).collect();
        let mut counts: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        counts.sort();
        assert_eq!(counts, (1..=12).collect::<Vec<_>>());
        let reopened = rusqlite::Connection::open(&path).unwrap();
        let usage = load(&reopened, "root").unwrap();
        assert_eq!(usage.deliveries, 12);
        assert!(usage.text_bytes > 0 && usage.text_bytes <= TEXT_LIMIT);
        drop(reopened);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn return_budget_corrupt_storage_fails_closed_and_transaction_rolls_back() {
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE plugin_kv(plugin_id TEXT,key TEXT,value TEXT,PRIMARY KEY(plugin_id,key));").unwrap();
        conn.execute("INSERT INTO plugin_kv VALUES(?1,'broken','invalid')", [NAMESPACE]).unwrap();
        {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
            deliver(&tx, "root", json!({"id":"root","state":"running","result":"progress"})).unwrap();
            assert!(deliver(&tx, "broken", json!({"id":"broken","state":"running"})).is_err());
        }
        assert_eq!(load(&conn, "root").unwrap().deliveries, 0);
    }
}
