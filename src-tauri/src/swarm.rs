//! Read-only reader for Antigravity CLI (`agy`) native `/swarm` state on disk.
//!
//! Each AGY coordinator session running `/swarm` writes its live state under:
//! `<agy_home>/brain/<conversation_id>/.system_generated/swarm/`:
//! - `swarm.json`   — swarm metadata (`swarm_id`, `backend`, `created_at`)
//! - `members.json` — title, optional channels map, and member roster/state
//! - `board.jsonl`  — append-only shared message board
//! - `plan.json`    — optional coordinator overview (`goal`, `tasks`, `threads`)
//!
//! All reads are strictly bounded and validated against safe ID tokens so no
//! path outside `<agy_home>/brain/<known_conversation_id>` can ever be accessed.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_META_FILE_BYTES: u64 = 512 * 1024;
const MAX_BOARD_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_BOARD_POSTS: usize = 500;
const MEMBER_TRANSCRIPT_TAIL_BYTES: u64 = 64 * 1024;
const MEMBER_DETAIL_TAIL_BYTES: u64 = 512 * 1024;
const MAX_MEMBER_DETAIL_STEPS: usize = 120;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SwarmGoal {
    pub title: String,
    pub line: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SwarmThread {
    pub id: String,
    pub title: String,
    pub goal: String,
    pub tasks: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SwarmPlan {
    pub goal: Option<SwarmGoal>,
    pub tasks: BTreeMap<String, String>,
    pub threads: Vec<SwarmThread>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SwarmChannel {
    pub name: String,
    pub topic: Option<String>,
    pub archived: bool,
    pub post_count: usize,
    pub subscriber_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SwarmScreenshot {
    pub path: String,
    pub caption: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SwarmPost {
    pub seq: u64,
    pub agent: String,
    pub text: String,
    pub time: String,
    pub kind: Option<String>,
    pub channel: String,
    pub mentions: Vec<String>,
    pub is_done: bool,
    pub is_stall: bool,
    pub screenshots: Vec<SwarmScreenshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SwarmMemberSnapshot {
    pub name: String,
    pub conversation_id: String,
    pub role: String,
    pub state: String,
    pub wake_mode: String,
    pub phase: String,
    pub killed: bool,
    pub model: Option<String>,
    pub model_display_name: Option<String>,
    pub workspace_mode: Option<String>,
    pub workspace_path: Option<String>,
    pub channels: Vec<String>,
    pub last_read_seq: u64,
    pub wait_since: u64,
    pub post_count: usize,
    pub last_post_seq: Option<u64>,
    pub last_post_time: Option<String>,
    pub is_done: bool,
    pub is_auxiliary_role: bool,
    pub task_summary: Option<String>,
    pub current_action: Option<String>,
    pub step_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SwarmSummary {
    pub active_workers: usize,
    pub waiting_workers: usize,
    pub stopped_workers: usize,
    pub killed_workers: usize,
    pub total_workers: usize,
    pub post_count: usize,
    pub latest_seq: u64,
    pub latest_agent: Option<String>,
    pub latest_time: Option<String>,
    pub latest_preview: Option<String>,
    pub completed_tasks: usize,
    pub total_tasks: usize,
    pub stalled: bool,
    pub is_active: bool,
    pub is_done: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SwarmSnapshot {
    pub swarm_id: String,
    pub coordinator_session_id: String,
    pub title: String,
    pub backend: String,
    pub created_at: Option<String>,
    pub updated_at_ms: u64,
    pub plan: Option<SwarmPlan>,
    pub channels: Vec<SwarmChannel>,
    pub members: Vec<SwarmMemberSnapshot>,
    pub posts: Vec<SwarmPost>,
    pub posts_truncated: bool,
    pub summary: SwarmSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SwarmMemberTranscriptStep {
    pub step_index: Option<u64>,
    pub kind: String,
    pub status: String,
    pub created_at: Option<String>,
    pub summary: String,
    pub tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SwarmMemberDetail {
    pub swarm_id: String,
    pub name: String,
    pub conversation_id: String,
    pub role: String,
    pub state: String,
    pub model: Option<String>,
    pub workspace_mode: Option<String>,
    pub workspace_path: Option<String>,
    pub task_summary: Option<String>,
    pub steps: Vec<SwarmMemberTranscriptStep>,
    pub total_steps_seen: usize,
}

fn is_safe_id(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 128
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn candidate_agy_homes() -> Vec<PathBuf> {
    let mut homes = Vec::new();
    let primary = crate::engine::agy::agy_home();
    if primary.is_dir() {
        homes.push(primary.clone());
    }
    if let Some(parent) = primary.parent() {
        let vertex = parent.join("antigravity-cli-vertex");
        if vertex.is_dir() && !homes.iter().any(|h| h == &vertex) {
            homes.push(vertex);
        }
    }
    homes
}

fn resolve_parent_conversation_id(home: &Path, session_id: &str) -> Option<String> {
    let db_path = home.join("conversation_summaries.db");
    if !db_path.is_file() {
        return None;
    }
    let conn = rusqlite::Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_millis(25));
    let parent: String = conn
        .query_row(
            "SELECT parent_conversation_id FROM conversation_summaries WHERE conversation_id = ?1",
            [session_id],
            |row| row.get(0),
        )
        .ok()?;
    let trimmed = parent.trim();
    if is_safe_id(trimmed) && trimmed != session_id {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn resolve_swarm_root_in_homes(homes: &[PathBuf], session_id: &str) -> Option<(PathBuf, String)> {
    let sid = session_id.trim();
    if !is_safe_id(sid) {
        return None;
    }
    for home in homes {
        let brain_root = home.join("brain");
        let direct = brain_root.join(sid).join(".system_generated").join("swarm");
        if has_swarm_marker(&direct) {
            return Some((brain_root, sid.to_string()));
        }
    }
    // If the user opened a swarm worker's conversation directly, resolve its
    // parent coordinator's swarm directory via `conversation_summaries.db`.
    for home in homes {
        if let Some(parent_id) = resolve_parent_conversation_id(home, sid) {
            let brain_root = home.join("brain");
            let parent_swarm = brain_root
                .join(&parent_id)
                .join(".system_generated")
                .join("swarm");
            if has_swarm_marker(&parent_swarm) {
                return Some((brain_root, parent_id));
            }
        }
    }
    None
}

fn has_swarm_marker(swarm_dir: &Path) -> bool {
    swarm_dir.is_dir()
        && (swarm_dir.join("members.json").is_file()
            || swarm_dir.join("swarm.json").is_file()
            || swarm_dir.join("board.jsonl").is_file())
}

fn read_bounded_bytes(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() == 0 || meta.len() > max_bytes {
        return None;
    }
    std::fs::read(path).ok()
}

fn read_tail_lines(path: &Path, max_tail_bytes: u64) -> Vec<String> {
    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    let Ok(meta) = file.metadata() else {
        return Vec::new();
    };
    let len = meta.len();
    if len == 0 {
        return Vec::new();
    }
    let start = len.saturating_sub(max_tail_bytes);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut buf = Vec::with_capacity((len - start) as usize);
    if file.take(max_tail_bytes).read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.lines().collect();
    if start > 0 && !lines.is_empty() {
        // Drop partial leading line when seeking into the middle of the file.
        lines.remove(0);
    }
    lines
        .into_iter()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

fn file_mtime_ms(path: &Path) -> u64 {
    std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn is_auxiliary_swarm_member(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower == "monitor"
        || lower == "narrator"
        || lower
            .strip_prefix("monitor-")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        || lower
            .strip_prefix("narrator-")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

pub(crate) fn classify_member_state(killed: bool, phase: &str, wake_mode: &str) -> &'static str {
    if killed {
        return "killed";
    }
    let phase_upper = phase.trim().to_ascii_uppercase();
    let wake_lower = wake_mode.trim().to_ascii_lowercase();
    if matches!(phase_upper.as_str(), "STOPPED" | "EXITED" | "FAILED" | "DEAD") {
        return "stopped";
    }
    if wake_lower == "working" || phase_upper == "STARTING" {
        return "working";
    }
    if phase_upper == "RUNNING" || matches!(wake_lower.as_str(), "mentions" | "all" | "waiting" | "idle") {
        return "waiting";
    }
    "stopped"
}

fn truncate_one_line(raw: &str, max_chars: usize) -> String {
    let line = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if line.chars().count() <= max_chars {
        return line.to_string();
    }
    let mut out: String = line.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn strip_fenced_code_blocks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_fence: Option<(u8, usize)> = None;

    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let bytes = line.as_bytes();
        let mut lead_spaces = 0usize;
        while lead_spaces < bytes.len() && lead_spaces < 3 && bytes[lead_spaces] == b' ' {
            lead_spaces += 1;
        }
        let rest = &bytes[lead_spaces..];

        if let Some((fence_ch, fence_len)) = in_fence {
            let mut count = 0usize;
            while count < rest.len() && rest[count] == fence_ch {
                count += 1;
            }
            let only_trailing_ws = rest[count..]
                .iter()
                .all(|b| matches!(b, b' ' | b'\t'));
            if count >= fence_len && only_trailing_ws {
                in_fence = None;
            }
            out.push('\n');
            continue;
        }

        if let Some(&first) = rest.first() {
            if matches!(first, b'`' | b'~') {
                let mut count = 0usize;
                while count < rest.len() && rest[count] == first {
                    count += 1;
                }
                let info_has_backtick = first == b'`' && rest[count..].contains(&b'`');
                if count >= 3 && !info_has_backtick {
                    in_fence = Some((first, count));
                    out.push('\n');
                    continue;
                }
            }
        }

        out.push_str(line);
        out.push('\n');
    }

    out
}

fn find_matching_backticks(bytes: &[u8], start: usize, ticks: usize) -> Option<usize> {
    let mut j = start;
    while j < bytes.len() {
        if bytes[j] == b'`' {
            let mut run = 0usize;
            while j + run < bytes.len() && bytes[j + run] == b'`' {
                run += 1;
            }
            if run == ticks {
                return Some(j + run);
            }
            j += run;
        } else {
            j += 1;
        }
    }
    None
}

fn parse_mentions(text: &str) -> Vec<String> {
    let plain = strip_fenced_code_blocks(text);
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let bytes = plain.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let mut ticks = 0usize;
            while i + ticks < bytes.len() && bytes[i + ticks] == b'`' {
                ticks += 1;
            }
            if let Some(close_end) = find_matching_backticks(bytes, i + ticks, ticks) {
                i = close_end;
            } else {
                // Unclosed lone backtick(s): do not swallow subsequent mentions.
                i += ticks;
            }
            continue;
        }
        if bytes[i] == b'@' {
            let prev_ok = i == 0 || {
                let prev = bytes[i - 1];
                !prev.is_ascii_alphanumeric() && !matches!(prev, b'_' | b'-' | b'.' | b'/')
            };
            if prev_ok && i + 1 < bytes.len() {
                let start = i + 1;
                let mut end = start;
                if bytes[end] == b'#' {
                    end += 1;
                }
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'-' | b'_'))
                {
                    end += 1;
                }
                let token = &plain[start..end];
                let valid = if let Some(ch) = token.strip_prefix('#') {
                    !ch.is_empty()
                } else {
                    !token.is_empty()
                };
                if valid && token.len() <= 32 && seen.insert(token.to_ascii_lowercase()) {
                    out.push(token.to_string());
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn parse_leading_mentions(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text.trim_start();
    loop {
        if let Some(after_at) = rest.strip_prefix('@') {
            let mut idx = 0;
            let bytes = after_at.as_bytes();
            if bytes.first() == Some(&b'#') {
                idx = 1;
            }
            while idx < bytes.len()
                && (bytes[idx].is_ascii_alphanumeric() || matches!(bytes[idx], b'-' | b'_'))
            {
                idx += 1;
            }
            let valid = if bytes.first() == Some(&b'#') {
                idx > 1
            } else {
                idx > 0
            };
            if valid {
                out.push(after_at[..idx].to_string());
                rest = after_at[idx..].trim_start();
                continue;
            }
        }
        break;
    }
    out
}

fn extract_post_mentions(text: &str, agent: &str, kind: Option<&str>) -> Vec<String> {
    let mut mentions = parse_mentions(text);
    if kind == Some("brief") {
        let leading_lower: HashSet<String> = parse_leading_mentions(text)
            .into_iter()
            .map(|m| m.to_ascii_lowercase())
            .collect();
        let author_lower = agent.trim().to_ascii_lowercase();
        if !author_lower.is_empty() && !leading_lower.contains(&author_lower) {
            mentions.retain(|m| m.to_ascii_lowercase() != author_lower);
        }
    }
    mentions
}

/// Strip leading `@mentions` (e.g. `@coordinator`, `@verifier`, `@#parser`) to
/// inspect leading status tags like `[done]` or `[stall]`.
fn strip_leading_mentions(text: &str) -> &str {
    let mut rest = text.trim_start();
    loop {
        if let Some(after_at) = rest.strip_prefix('@') {
            let mut idx = 0;
            let bytes = after_at.as_bytes();
            if bytes.first() == Some(&b'#') {
                idx = 1;
            }
            while idx < bytes.len()
                && (bytes[idx].is_ascii_alphanumeric() || matches!(bytes[idx], b'-' | b'_'))
            {
                idx += 1;
            }
            if idx > 0 {
                rest = after_at[idx..].trim_start();
                continue;
            }
        }
        break;
    }
    rest
}

fn post_has_tag(text: &str, tag: &str) -> bool {
    strip_leading_mentions(text)
        .get(..tag.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(tag))
}

fn parse_screenshots(
    text: &str,
    brain_root: &Path,
    member_conv_id: Option<&str>,
) -> Vec<SwarmScreenshot> {
    let Some(conv_id) = member_conv_id.filter(|id| is_safe_id(id)) else {
        return Vec::new();
    };
    let member_brain = dunce::canonicalize(brain_root.join(conv_id))
        .unwrap_or_else(|_| brain_root.join(conv_id));
    let mut shots = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed
            .strip_prefix("Screenshot:")
            .or_else(|| trimmed.strip_prefix("screenshot:"))
        else {
            continue;
        };
        let (raw_path, caption) = match rest.split_once('|') {
            Some((p, c)) => (p.trim(), c.trim()),
            None => (rest.trim(), ""),
        };
        if raw_path.is_empty() {
            continue;
        }
        let candidate = PathBuf::from(raw_path);
        let Ok(canon) = dunce::canonicalize(&candidate) else {
            continue;
        };
        if canon.starts_with(&member_brain) && canon.is_file() {
            shots.push(SwarmScreenshot {
                path: canon.to_string_lossy().into_owned(),
                caption: truncate_one_line(caption, 120),
            });
        }
    }
    shots
}

fn parse_plan(swarm_dir: &Path) -> Option<SwarmPlan> {
    let bytes = read_bounded_bytes(&swarm_dir.join("plan.json"), MAX_META_FILE_BYTES)?;
    let val: Value = serde_json::from_slice(&bytes).ok()?;
    let goal = val.get("goal").and_then(Value::as_object).and_then(|g| {
        let title = g.get("title").and_then(Value::as_str).unwrap_or("").trim();
        let line = g.get("line").and_then(Value::as_str).unwrap_or("").trim();
        if title.is_empty() && line.is_empty() {
            None
        } else {
            Some(SwarmGoal {
                title: title.to_string(),
                line: line.to_string(),
            })
        }
    });
    let mut tasks = BTreeMap::new();
    if let Some(map) = val.get("tasks").and_then(Value::as_object) {
        for (k, v) in map {
            if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                tasks.insert(k.clone(), s.to_string());
            }
        }
    }
    let mut threads = Vec::new();
    if let Some(arr) = val.get("threads").and_then(Value::as_array) {
        for (i, item) in arr.iter().take(12).enumerate() {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let id = obj
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("thread-{}", i + 1));
            let title = obj
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let goal_line = obj
                .get("goal")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let member_names: Vec<String> = obj
                .get("tasks")
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            if !title.is_empty() || !member_names.is_empty() {
                threads.push(SwarmThread {
                    id,
                    title,
                    goal: goal_line,
                    tasks: member_names,
                });
            }
        }
    }
    if goal.is_none() && tasks.is_empty() && threads.is_empty() {
        return None;
    }
    Some(SwarmPlan {
        goal,
        tasks,
        threads,
    })
}

fn summarize_member_tool(call: &Value) -> String {
    let raw_name = call.get("name").and_then(Value::as_str).unwrap_or("tool");
    let args = call
        .get("args")
        .or_else(|| call.get("arguments"))
        .or_else(|| call.get("input"));
    let mut detail: Option<String> = None;
    if let Some(obj) = args.and_then(Value::as_object) {
        for key in ["Path", "path", "file_path", "toolSummary", "action", "CommandLine"] {
            if let Some(raw) = obj.get(key).and_then(Value::as_str) {
                let unquoted = raw.trim().trim_matches('"').trim();
                if !unquoted.is_empty() {
                    if matches!(key, "Path" | "path" | "file_path") {
                        let base = unquoted
                            .trim_end_matches(['/', '\\'])
                            .rsplit(['/', '\\'])
                            .next()
                            .unwrap_or(unquoted);
                        detail = Some(truncate_one_line(base, 32));
                    } else {
                        detail = Some(truncate_one_line(unquoted, 36));
                    }
                    break;
                }
            }
        }
    }
    match detail {
        Some(d) => format!("{raw_name} ({d})"),
        None => raw_name.to_string(),
    }
}

fn read_member_live_activity(brain_root: &Path, conv_id: &str) -> (Option<String>, usize) {
    if !is_safe_id(conv_id) {
        return (None, 0);
    }
    let transcript = brain_root
        .join(conv_id)
        .join(".system_generated")
        .join("logs")
        .join("transcript.jsonl");
    let lines = read_tail_lines(&transcript, MEMBER_TRANSCRIPT_TAIL_BYTES);
    if lines.is_empty() {
        return (None, 0);
    }
    let mut max_step: usize = lines.len();
    let mut action: Option<String> = None;
    for line in lines.iter().rev() {
        let Ok(step) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(si) = step.get("step_index").and_then(Value::as_u64) {
            max_step = max_step.max(si as usize + 1);
        }
        if action.is_some() {
            continue;
        }
        let step_type = step.get("type").and_then(Value::as_str).unwrap_or("");
        if step_type == "PLANNER_RESPONSE" {
            if let Some(calls) = step
                .get("tool_calls")
                .and_then(Value::as_array)
                .filter(|c| !c.is_empty())
            {
                let joined: Vec<String> = calls.iter().take(2).map(summarize_member_tool).collect();
                action = Some(truncate_one_line(&joined.join(" · "), 72));
            } else if let Some(content) = step.get("content").and_then(Value::as_str) {
                let first = truncate_one_line(content, 72);
                if !first.is_empty() {
                    action = Some(first);
                }
            }
        } else if step_type == "ERROR_MESSAGE" {
            let err = step
                .get("error")
                .and_then(Value::as_str)
                .or_else(|| step.get("content").and_then(Value::as_str))
                .unwrap_or("Error");
            action = Some(truncate_one_line(err, 72));
        }
    }
    (action, max_step)
}

pub(crate) fn read_swarm_snapshot_from_brain_root(
    brain_root: &Path,
    coordinator_session_id: &str,
) -> Option<SwarmSnapshot> {
    let swarm_dir = brain_root
        .join(coordinator_session_id)
        .join(".system_generated")
        .join("swarm");
    if !has_swarm_marker(&swarm_dir) {
        return None;
    }

    let swarm_json_path = swarm_dir.join("swarm.json");
    let members_json_path = swarm_dir.join("members.json");
    let board_path = swarm_dir.join("board.jsonl");
    let plan_path = swarm_dir.join("plan.json");

    let swarm_meta = read_bounded_bytes(&swarm_json_path, MAX_META_FILE_BYTES)
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    let members_meta = read_bounded_bytes(&members_json_path, MAX_META_FILE_BYTES)
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    let plan = parse_plan(&swarm_dir);

    let swarm_id = swarm_meta
        .as_ref()
        .and_then(|v| v.get("swarm_id").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(coordinator_session_id)
        .to_string();
    let backend = swarm_meta
        .as_ref()
        .and_then(|v| v.get("backend").and_then(Value::as_str))
        .unwrap_or("local")
        .to_string();
    let created_at = swarm_meta
        .as_ref()
        .and_then(|v| v.get("created_at").and_then(Value::as_str))
        .map(str::to_string);

    let title = members_meta
        .as_ref()
        .and_then(|v| v.get("title").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            plan.as_ref()
                .and_then(|p| p.goal.as_ref())
                .map(|g| g.title.clone())
                .filter(|t| !t.is_empty())
        })
        .unwrap_or_else(|| "Swarm".to_string());

    // Collect member conversation IDs first so screenshot validation works.
    let mut member_conv_ids: HashMap<String, String> = HashMap::new();
    if let Some(members_obj) = members_meta
        .as_ref()
        .and_then(|v| v.get("members").and_then(Value::as_object))
    {
        for (name, info) in members_obj {
            if let Some(cid) = info
                .get("conversation_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| is_safe_id(s))
            {
                member_conv_ids.insert(name.clone(), cid.to_string());
            }
        }
    }

    // Parse board.jsonl (keep up to MAX_BOARD_POSTS latest posts if huge).
    let mut all_posts: Vec<SwarmPost> = Vec::new();
    let mut posts_truncated = false;
    if let Ok(meta) = std::fs::metadata(&board_path) {
        let lines = if meta.len() <= MAX_BOARD_FILE_BYTES {
            std::fs::read_to_string(&board_path)
                .ok()
                .map(|s| {
                    s.lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        } else {
            posts_truncated = true;
            read_tail_lines(&board_path, MAX_BOARD_FILE_BYTES)
        };
        for line in lines {
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let seq = v.get("seq").and_then(Value::as_u64).unwrap_or(0);
            let agent = v
                .get("agent")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string();
            let text = v
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let time = v
                .get("time")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let kind = v
                .get("kind")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let channel = v
                .get("channel")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("main")
                .to_string();
            let mentions = extract_post_mentions(&text, &agent, kind.as_deref());
            let is_done = kind.as_deref() != Some("brief") && post_has_tag(&text, "[done]");
            let is_stall = kind.as_deref() != Some("brief") && post_has_tag(&text, "[stall]");
            let screenshots = parse_screenshots(
                &text,
                brain_root,
                member_conv_ids.get(&agent).map(String::as_str),
            );
            all_posts.push(SwarmPost {
                seq,
                agent,
                text,
                time,
                kind,
                channel,
                mentions,
                is_done,
                is_stall,
                screenshots,
            });
        }
    }

    let total_post_count = all_posts.len();
    if all_posts.len() > MAX_BOARD_POSTS {
        let drop_n = all_posts.len() - MAX_BOARD_POSTS;
        all_posts.drain(..drop_n);
        posts_truncated = true;
    }

    // Aggregate per-member & per-channel stats from posts.
    let mut member_post_count: HashMap<String, usize> = HashMap::new();
    let mut member_last_post: HashMap<String, (u64, String, bool)> = HashMap::new();
    let mut channel_post_count: BTreeMap<String, usize> = BTreeMap::new();
    let mut coordinator_posted_done = false;
    let mut latest_stall = false;
    for post in &all_posts {
        *member_post_count.entry(post.agent.clone()).or_insert(0) += 1;
        *channel_post_count.entry(post.channel.clone()).or_insert(0) += 1;
        let done_flag = member_last_post
            .get(&post.agent)
            .map(|(_, _, prev_done)| *prev_done)
            .unwrap_or(false)
            || post.is_done;
        member_last_post.insert(
            post.agent.clone(),
            (post.seq, post.time.clone(), done_flag),
        );
        if post.agent == "coordinator" {
            if post.is_done {
                coordinator_posted_done = true;
            } else {
                // A newer non-done post or brief from the coordinator re-opens the swarm round.
                coordinator_posted_done = false;
            }
        } else if !is_auxiliary_swarm_member(&post.agent) && !post.is_done {
            coordinator_posted_done = false;
        }
        if post.is_stall {
            latest_stall = true;
        } else if post.agent == "coordinator" && post.kind.as_deref() != Some("brief") {
            latest_stall = false;
        }
    }

    // Build member list.
    let mut members: Vec<SwarmMemberSnapshot> = Vec::new();
    let mut channel_subscribers: BTreeMap<String, usize> = BTreeMap::new();
    if let Some(members_obj) = members_meta
        .as_ref()
        .and_then(|v| v.get("members").and_then(Value::as_object))
    {
        for (name, info) in members_obj {
            let conv_id = info
                .get("conversation_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let role = info
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or(if name == "coordinator" {
                    "coordinator"
                } else {
                    "worker"
                })
                .to_string();
            let killed = info.get("killed").and_then(Value::as_bool).unwrap_or(false);
            let phase = info
                .get("phase")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let wake_mode = info
                .get("wake_mode")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let state = classify_member_state(killed, &phase, &wake_mode).to_string();
            let model = info
                .get("applied_model")
                .or_else(|| info.get("model"))
                .or_else(|| info.get("desired_model"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let model_display_name = info
                .get("model_display_name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let workspace_mode = info
                .get("workspace_mode")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let workspace_path = info
                .get("workspace_path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let mut member_channels: Vec<String> = info
                .get("channels")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            if !member_channels.iter().any(|c| c == "main") {
                member_channels.insert(0, "main".to_string());
            }
            for ch in &member_channels {
                *channel_subscribers.entry(ch.clone()).or_insert(0) += 1;
            }
            let last_read_seq = info
                .get("last_read_seq")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let wait_since = info.get("wait_since").and_then(Value::as_u64).unwrap_or(0);
            let post_count = member_post_count.get(name).copied().unwrap_or(0);
            let (last_post_seq, last_post_time, mut is_done) = match member_last_post.get(name) {
                Some((seq, time, done)) => (Some(*seq), Some(time.clone()), *done),
                None => (None, None, false),
            };
            if role == "coordinator" {
                is_done = coordinator_posted_done;
            }
            let task_summary = plan
                .as_ref()
                .and_then(|p| p.tasks.get(name))
                .cloned();
            let (current_action, step_count) = if role != "coordinator" {
                read_member_live_activity(brain_root, &conv_id)
            } else {
                (None, 0)
            };
            members.push(SwarmMemberSnapshot {
                name: name.clone(),
                conversation_id: conv_id,
                role,
                state,
                wake_mode,
                phase,
                killed,
                model,
                model_display_name,
                workspace_mode,
                workspace_path,
                channels: member_channels,
                last_read_seq,
                wait_since,
                post_count,
                last_post_seq,
                last_post_time,
                is_done,
                is_auxiliary_role: is_auxiliary_swarm_member(name),
                task_summary,
                current_action,
                step_count,
            });
        }
    }

    // Stable display ordering: coordinator first, main workers alphabetically,
    // auxiliary roles (monitor/narrator) last.
    members.sort_by(|a, b| {
        let rank = |m: &SwarmMemberSnapshot| -> u8 {
            if m.role == "coordinator" {
                0
            } else if !m.is_auxiliary_role {
                1
            } else {
                2
            }
        };
        rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name))
    });

    // Build channels metadata.
    let mut channels_map: BTreeMap<String, SwarmChannel> = BTreeMap::new();
    if let Some(ch_obj) = members_meta
        .as_ref()
        .and_then(|v| v.get("channels").and_then(Value::as_object))
    {
        for (ch_name, ch_val) in ch_obj {
            let topic = ch_val
                .get("topic")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let archived = ch_val
                .get("archived")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            channels_map.insert(
                ch_name.clone(),
                SwarmChannel {
                    name: ch_name.clone(),
                    topic,
                    archived,
                    post_count: channel_post_count.get(ch_name).copied().unwrap_or(0),
                    subscriber_count: channel_subscribers.get(ch_name).copied().unwrap_or(0),
                },
            );
        }
    }
    for (ch_name, count) in &channel_post_count {
        channels_map
            .entry(ch_name.clone())
            .and_modify(|c| c.post_count = *count)
            .or_insert_with(|| SwarmChannel {
                name: ch_name.clone(),
                topic: None,
                archived: false,
                post_count: *count,
                subscriber_count: channel_subscribers.get(ch_name).copied().unwrap_or(0),
            });
    }
    if !channels_map.contains_key("main") && (!all_posts.is_empty() || !members.is_empty()) {
        channels_map.insert(
            "main".to_string(),
            SwarmChannel {
                name: "main".to_string(),
                topic: None,
                archived: false,
                post_count: channel_post_count.get("main").copied().unwrap_or(0),
                subscriber_count: channel_subscribers
                    .get("main")
                    .copied()
                    .unwrap_or(members.len()),
            },
        );
    }
    let mut channels: Vec<SwarmChannel> = channels_map.into_values().collect();
    channels.sort_by(|a, b| {
        let rank = |name: &str| if name == "main" { 0u8 } else { 1u8 };
        rank(&a.name)
            .cmp(&rank(&b.name))
            .then_with(|| a.name.cmp(&b.name))
    });

    // Compute summary metrics (excluding coordinator and auxiliary monitor/narrator from task counts),
    // and keep individual member completion & settled coordinator state consistent with the summary.
    let any_member_working = members
        .iter()
        .any(|m| m.role != "coordinator" && !m.is_auxiliary_role && m.state == "working");
    let round_settled_by_coordinator = coordinator_posted_done && !any_member_working;

    let mut active_workers = 0usize;
    let mut waiting_workers = 0usize;
    let mut stopped_workers = 0usize;
    let mut killed_workers = 0usize;
    let mut total_workers = 0usize;
    let mut completed_tasks = 0usize;
    let mut total_tasks = 0usize;

    for m in &mut members {
        if m.role == "coordinator" {
            // Once the coordinator has explicitly closed the swarm round with `[done]` and no
            // worker is active, an unrelated follow-up chat turn in the same session still flips
            // `members.json` wake_mode to "working". Keep the closed swarm settled instead of
            // pulsing the coordinator as actively running the swarm.
            if round_settled_by_coordinator {
                m.is_done = true;
                if m.state == "working" {
                    m.state = "waiting".to_string();
                }
            }
            continue;
        }
        if !m.is_auxiliary_role {
            total_workers += 1;
            match m.state.as_str() {
                "working" => active_workers += 1,
                "waiting" => waiting_workers += 1,
                "killed" => killed_workers += 1,
                _ => stopped_workers += 1,
            }
            total_tasks += 1;
            if round_settled_by_coordinator && !m.killed && m.state != "working" {
                m.is_done = true;
            }
            if m.is_done {
                completed_tasks += 1;
            }
        }
    }

    let latest_post = all_posts.last();
    let latest_seq = latest_post.map(|p| p.seq).unwrap_or(0);
    let latest_agent = latest_post.map(|p| p.agent.clone());
    let latest_time = latest_post.map(|p| p.time.clone());
    let latest_preview = latest_post.map(|p| truncate_one_line(&p.text, 120));
    let is_active = any_member_working;
    let is_done = !is_active
        && (coordinator_posted_done || (total_tasks > 0 && completed_tasks >= total_tasks));

    let updated_at_ms = [
        file_mtime_ms(&board_path),
        file_mtime_ms(&members_json_path),
        file_mtime_ms(&plan_path),
        file_mtime_ms(&swarm_json_path),
    ]
    .into_iter()
    .max()
    .unwrap_or(0);

    Some(SwarmSnapshot {
        swarm_id,
        coordinator_session_id: coordinator_session_id.to_string(),
        title,
        backend,
        created_at,
        updated_at_ms,
        plan,
        channels,
        members,
        posts: all_posts,
        posts_truncated,
        summary: SwarmSummary {
            active_workers,
            waiting_workers,
            stopped_workers,
            killed_workers,
            total_workers,
            post_count: total_post_count,
            latest_seq,
            latest_agent,
            latest_time,
            latest_preview,
            completed_tasks,
            total_tasks,
            stalled: latest_stall && !is_done,
            is_active,
            is_done,
        },
    })
}

fn read_member_detail_from_brain_root(
    brain_root: &Path,
    coordinator_session_id: &str,
    member_conversation_id: &str,
    limit: usize,
) -> Result<SwarmMemberDetail, String> {
    let snapshot = read_swarm_snapshot_from_brain_root(brain_root, coordinator_session_id)
        .ok_or_else(|| "Swarm data not found for this session".to_string())?;
    let member = snapshot
        .members
        .iter()
        .find(|m| m.conversation_id == member_conversation_id)
        .ok_or_else(|| "Requested conversation is not a member of this swarm".to_string())?;
    if !is_safe_id(&member.conversation_id) {
        return Err("Invalid member conversation id".to_string());
    }
    let transcript = brain_root
        .join(&member.conversation_id)
        .join(".system_generated")
        .join("logs")
        .join("transcript.jsonl");
    let lines = read_tail_lines(&transcript, MEMBER_DETAIL_TAIL_BYTES);
    let capped_limit = limit.clamp(1, MAX_MEMBER_DETAIL_STEPS);
    let mut parsed_steps: Vec<SwarmMemberTranscriptStep> = Vec::new();
    let mut max_step_seen = lines.len();

    for line in &lines {
        let Ok(step) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let step_index = step.get("step_index").and_then(Value::as_u64);
        if let Some(si) = step_index {
            max_step_seen = max_step_seen.max(si as usize + 1);
        }
        let step_type = step.get("type").and_then(Value::as_str).unwrap_or("");
        if step_type == "CHECKPOINT" {
            continue;
        }
        let status = step
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let created_at = step
            .get("created_at")
            .and_then(Value::as_str)
            .map(str::to_string);
        let content = step.get("content").and_then(Value::as_str).unwrap_or("");

        match step_type {
            "PLANNER_RESPONSE" => {
                let tools: Vec<String> = step
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .map(|calls| calls.iter().map(summarize_member_tool).collect())
                    .unwrap_or_default();
                let summary = if !content.trim().is_empty() {
                    truncate_one_line(content, 240)
                } else if !tools.is_empty() {
                    truncate_one_line(&tools.join(" · "), 240)
                } else if let Some(thinking) = step.get("thinking").and_then(Value::as_str) {
                    truncate_one_line(thinking, 180)
                } else {
                    continue;
                };
                parsed_steps.push(SwarmMemberTranscriptStep {
                    step_index,
                    kind: if tools.is_empty() {
                        "message".to_string()
                    } else {
                        "tool".to_string()
                    },
                    status,
                    created_at,
                    summary,
                    tools,
                });
            }
            "ERROR_MESSAGE" => {
                let err = step
                    .get("error")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(content);
                parsed_steps.push(SwarmMemberTranscriptStep {
                    step_index,
                    kind: "error".to_string(),
                    status,
                    created_at,
                    summary: truncate_one_line(err, 240),
                    tools: Vec::new(),
                });
            }
            "SYSTEM_MESSAGE" => {
                let summary = truncate_one_line(content, 200);
                if summary.contains("[board]") || summary.contains("[swarm]") {
                    parsed_steps.push(SwarmMemberTranscriptStep {
                        step_index,
                        kind: "system".to_string(),
                        status,
                        created_at,
                        summary,
                        tools: Vec::new(),
                    });
                }
            }
            _ => {}
        }
    }

    if parsed_steps.len() > capped_limit {
        let drop_n = parsed_steps.len() - capped_limit;
        parsed_steps.drain(..drop_n);
    }

    Ok(SwarmMemberDetail {
        swarm_id: snapshot.swarm_id,
        name: member.name.clone(),
        conversation_id: member.conversation_id.clone(),
        role: member.role.clone(),
        state: member.state.clone(),
        model: member.model.clone(),
        workspace_mode: member.workspace_mode.clone(),
        workspace_path: member.workspace_path.clone(),
        task_summary: member.task_summary.clone(),
        steps: parsed_steps,
        total_steps_seen: max_step_seen,
    })
}

#[tauri::command]
pub async fn agy_swarm_snapshot(session_id: String) -> Result<Option<SwarmSnapshot>, String> {
    let sid = session_id.trim().to_string();
    if sid.is_empty() {
        return Ok(None);
    }
    if !is_safe_id(&sid) {
        return Err("Invalid session ID".to_string());
    }
    tokio::task::spawn_blocking(move || {
        let homes = candidate_agy_homes();
        let Some((brain_root, coordinator_id)) = resolve_swarm_root_in_homes(&homes, &sid) else {
            return Ok(None);
        };
        Ok(read_swarm_snapshot_from_brain_root(
            &brain_root,
            &coordinator_id,
        ))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn agy_swarm_member_transcript(
    session_id: String,
    member_conversation_id: String,
    limit: Option<usize>,
) -> Result<SwarmMemberDetail, String> {
    let sid = session_id.trim().to_string();
    let member_cid = member_conversation_id.trim().to_string();
    if !is_safe_id(&sid) || !is_safe_id(&member_cid) {
        return Err("Invalid conversation ID".to_string());
    }
    let lim = limit.unwrap_or(40);
    tokio::task::spawn_blocking(move || {
        let homes = candidate_agy_homes();
        let Some((brain_root, coordinator_id)) = resolve_swarm_root_in_homes(&homes, &sid) else {
            return Err("Swarm data not found for this session".to_string());
        };
        read_member_detail_from_brain_root(&brain_root, &coordinator_id, &member_cid, lim)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn swarm_status_tags_accept_unicode_posts_and_ascii_labels() {
        assert!(!post_has_tag("@coordinator 中文状态继续", "[stall]"));
        assert!(!post_has_tag("🦀中文留言", "[done]"));
        assert!(post_has_tag("@coordinator [StAlL]等待回覆", "[stall]"));
        assert!(post_has_tag("@#parser [DONE]已完成", "[done]"));
    }

    fn temp_brain(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ccgui-swarm-test-{tag}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_swarm_snapshot_plan_channels_mentions_done_and_screenshots() {
        let brain = temp_brain("snapshot");
        let coord_id = "11111111-1111-1111-1111-111111111111";
        let worker_id = "22222222-2222-2222-2222-222222222222";
        let monitor_id = "33333333-3333-3333-3333-333333333333";

        let swarm_dir = brain.join(coord_id).join(".system_generated").join("swarm");
        fs::create_dir_all(&swarm_dir).unwrap();
        let worker_dir = brain.join(worker_id);
        let worker_logs = worker_dir.join(".system_generated").join("logs");
        fs::create_dir_all(&worker_logs).unwrap();

        let valid_shot = worker_dir.join("step1.png");
        fs::write(&valid_shot, b"fake-png").unwrap();
        let outside_shot = brain.join("escape.png");
        fs::write(&outside_shot, b"nope").unwrap();

        fs::write(
            swarm_dir.join("swarm.json"),
            r#"{"version":1,"backend":"local","swarm_id":"11111111-1111-1111-1111-111111111111","created_at":"2026-11-24T23:15:32Z"}"#,
        )
        .unwrap();
        fs::write(
            swarm_dir.join("members.json"),
            format!(
                r#"{{
                  "title": "Parser Rewrite",
                  "channels": {{
                    "parser": {{ "topic": "Lexer & AST", "archived": false }}
                  }},
                  "members": {{
                    "coordinator": {{
                      "conversation_id": "{coord_id}",
                      "role": "coordinator",
                      "phase": "RUNNING",
                      "wake_mode": "mentions",
                      "last_read_seq": 2,
                      "wait_since": 2,
                      "killed": false,
                      "model": "gemini-4-neon-xhigh"
                    }},
                    "parser": {{
                      "conversation_id": "{worker_id}",
                      "role": "worker",
                      "phase": "RUNNING",
                      "wake_mode": "working",
                      "channels": ["parser"],
                      "last_read_seq": 2,
                      "wait_since": 1,
                      "killed": false,
                      "model": "gemini-4-neon-xhigh",
                      "workspace_mode": "share"
                    }},
                    "monitor": {{
                      "conversation_id": "{monitor_id}",
                      "role": "worker",
                      "phase": "RUNNING",
                      "wake_mode": "mentions",
                      "last_read_seq": 2,
                      "wait_since": 2,
                      "killed": false,
                      "model": "gemini-4-neon-xhigh"
                    }}
                  }}
                }}"#
            ),
        )
        .unwrap();
        fs::write(
            swarm_dir.join("plan.json"),
            r#"{
              "goal": { "title": "Fix parser", "line": "Audit and verify edge cases." },
              "tasks": { "parser": "Rewrite lexer tokens" },
              "threads": [
                { "id": "t-1", "title": "Core parser", "goal": "Clean AST", "tasks": ["parser"] }
              ]
            }"#,
        )
        .unwrap();
        let shot_str = valid_shot.to_string_lossy().replace('\\', "\\\\");
        let outside_str = outside_shot.to_string_lossy().replace('\\', "\\\\");
        fs::write(
            swarm_dir.join("board.jsonl"),
            format!(
                "{{\"seq\":1,\"agent\":\"coordinator\",\"text\":\"@parser Own src/parser.rs\",\"time\":\"2026-11-25 07:15:34\",\"kind\":\"brief\",\"channel\":\"parser\"}}\n\
                 {{\"seq\":2,\"agent\":\"parser\",\"text\":\"@coordinator [done] Finished lexer\\nScreenshot: {shot_str} | Updated layout\\nScreenshot: {outside_str} | Should be blocked\",\"time\":\"2026-11-25 07:18:00\",\"channel\":\"parser\"}}\n"
            ),
        )
        .unwrap();
        fs::write(
            worker_logs.join("transcript.jsonl"),
            "{\"step_index\":0,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"tool_calls\":[{\"name\":\"read_file\",\"args\":{\"Path\":\"\\\"src/parser.rs\\\"\"}}]}\n",
        )
        .unwrap();

        let snap = read_swarm_snapshot_from_brain_root(&brain, coord_id).expect("snapshot");
        assert_eq!(snap.title, "Parser Rewrite");
        assert_eq!(snap.members.len(), 3);
        assert_eq!(snap.members[0].name, "coordinator");
        assert_eq!(snap.members[1].name, "parser");
        assert_eq!(snap.members[2].name, "monitor");
        assert!(snap.members[2].is_auxiliary_role);

        let parser = &snap.members[1];
        assert_eq!(parser.state, "working");
        assert!(parser.is_done);
        assert_eq!(parser.task_summary.as_deref(), Some("Rewrite lexer tokens"));
        assert_eq!(
            parser.current_action.as_deref(),
            Some("read_file (parser.rs)")
        );
        assert_eq!(parser.step_count, 1);

        assert_eq!(snap.posts.len(), 2);
        assert_eq!(snap.posts[0].kind.as_deref(), Some("brief"));
        assert_eq!(snap.posts[0].mentions, vec!["parser".to_string()]);
        assert!(snap.posts[1].is_done);
        assert_eq!(snap.posts[1].screenshots.len(), 1);
        assert_eq!(snap.posts[1].screenshots[0].caption, "Updated layout");

        assert_eq!(snap.channels.len(), 2);
        assert_eq!(snap.channels[0].name, "main");
        assert_eq!(snap.channels[1].name, "parser");
        assert_eq!(snap.channels[1].post_count, 2);

        assert_eq!(snap.summary.active_workers, 1);
        assert_eq!(snap.summary.total_workers, 1);
        assert!(snap.summary.is_active);
        assert!(!snap.summary.is_done);

        // Member detail strictly checks membership.
        let detail = read_member_detail_from_brain_root(&brain, coord_id, worker_id, 20).unwrap();
        assert_eq!(detail.name, "parser");
        assert_eq!(detail.steps.len(), 1);
        assert_eq!(detail.steps[0].kind, "tool");

        let denied = read_member_detail_from_brain_root(&brain, coord_id, "99999999-9999-9999-9999-999999999999", 20);
        assert!(denied.is_err());

        let _ = fs::remove_dir_all(&brain);
    }

    #[test]
    fn classifies_all_member_states_and_auxiliary_names() {
        assert_eq!(classify_member_state(true, "RUNNING", "working"), "killed");
        assert_eq!(classify_member_state(false, "RUNNING", "working"), "working");
        assert_eq!(classify_member_state(false, "RUNNING", "mentions"), "waiting");
        assert_eq!(classify_member_state(false, "STOPPED", "mentions"), "stopped");
        assert!(is_auxiliary_swarm_member("monitor"));
        assert!(is_auxiliary_swarm_member("monitor-2"));
        assert!(is_auxiliary_swarm_member("narrator"));
        assert!(is_auxiliary_swarm_member("narrator-3"));
        assert!(!is_auxiliary_swarm_member("monitoring-lab"));
    }

    #[test]
    fn parse_mentions_ignores_code_spans_fences_and_brief_self_templates() {
        // Inline backtick template inside a coordinator brief should not register @coordinator.
        let brief_backtick =
            "@probe 检查分支后回复 `@coordinator [done] 分支: <branch>` 即可";
        assert_eq!(
            extract_post_mentions(brief_backtick, "coordinator", Some("brief")),
            vec!["probe".to_string()]
        );

        // Quoted self-mention template inside a brief (without backticks) is also excluded.
        let brief_quoted =
            "@probe Run check, then post '@coordinator [done] ok' and coordinate with @verifier.";
        assert_eq!(
            extract_post_mentions(brief_quoted, "coordinator", Some("brief")),
            vec!["probe".to_string(), "verifier".to_string()]
        );

        // Fenced code blocks and double-backtick spans do not leak fake mentions,
        // while unclosed backticks do not swallow real mentions after them.
        let fenced = "```rust\n// @ghost in code fence\n```\n``@ghost2``\ndon`t forget @verifier and @#parser";
        assert_eq!(
            parse_mentions(fenced),
            vec!["verifier".to_string(), "#parser".to_string()]
        );

        // Normal post mentioning coordinator still keeps @coordinator.
        assert_eq!(
            extract_post_mentions("@coordinator [done] ok", "probe", None),
            vec!["coordinator".to_string()]
        );
    }

    #[test]
    fn settled_coordinator_done_unifies_worker_completion_and_suppresses_stale_coordinator_working() {
        let brain = temp_brain("settled-done");
        let coord_id = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
        let worker_a = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
        let worker_b = "cccccccc-cccc-cccc-cccc-cccccccccccc";
        let monitor_id = "dddddddd-dddd-dddd-dddd-dddddddddddd";

        let swarm_dir = brain.join(coord_id).join(".system_generated").join("swarm");
        fs::create_dir_all(&swarm_dir).unwrap();
        fs::write(
            swarm_dir.join("members.json"),
            format!(
                r#"{{
                  "title": "Memory Deep Dive",
                  "members": {{
                    "coordinator": {{
                      "conversation_id": "{coord_id}",
                      "role": "coordinator",
                      "phase": "RUNNING",
                      "wake_mode": "working",
                      "last_read_seq": 3,
                      "killed": false
                    }},
                    "retrieval-lab": {{
                      "conversation_id": "{worker_a}",
                      "role": "worker",
                      "phase": "RUNNING",
                      "wake_mode": "mentions",
                      "last_read_seq": 2,
                      "killed": false
                    }},
                    "verifier": {{
                      "conversation_id": "{worker_b}",
                      "role": "worker",
                      "phase": "RUNNING",
                      "wake_mode": "mentions",
                      "last_read_seq": 2,
                      "killed": false
                    }},
                    "monitor": {{
                      "conversation_id": "{monitor_id}",
                      "role": "worker",
                      "phase": "RUNNING",
                      "wake_mode": "mentions",
                      "last_read_seq": 3,
                      "killed": false
                    }}
                  }}
                }}"#
            ),
        )
        .unwrap();
        // retrieval-lab replied without `[done]`, verifier replied with `[done]`,
        // then coordinator closed the round with `[done]`. Meanwhile an unrelated follow-up chat
        // flipped coordinator's wake_mode back to "working".
        fs::write(
            swarm_dir.join("board.jsonl"),
            "{\"seq\":1,\"agent\":\"retrieval-lab\",\"text\":\"@verifier 收敛方案如下\",\"time\":\"2026-11-25 07:26:21\"}\n\
             {\"seq\":2,\"agent\":\"verifier\",\"text\":\"@coordinator [done] 全部核对完成\",\"time\":\"2026-11-25 07:28:06\"}\n\
             {\"seq\":3,\"agent\":\"coordinator\",\"text\":\"[done] 演进路线已收敛完成\",\"time\":\"2026-11-25 07:28:42\"}\n",
        )
        .unwrap();

        let snap = read_swarm_snapshot_from_brain_root(&brain, coord_id).expect("snapshot");
        assert!(snap.summary.is_done);
        assert!(!snap.summary.is_active);
        assert_eq!(snap.summary.completed_tasks, 2);
        assert_eq!(snap.summary.total_tasks, 2);

        let coord = snap.members.iter().find(|m| m.name == "coordinator").unwrap();
        assert_eq!(coord.state, "waiting");
        assert!(coord.is_done);

        let retrieval = snap.members.iter().find(|m| m.name == "retrieval-lab").unwrap();
        assert!(retrieval.is_done);

        let monitor = snap.members.iter().find(|m| m.name == "monitor").unwrap();
        assert!(!monitor.is_done);

        // If coordinator later posts a new follow-up dispatch on the board, the round re-opens
        // so coordinator's live working state is preserved and workers are no longer force-marked done.
        fs::write(
            swarm_dir.join("board.jsonl"),
            "{\"seq\":1,\"agent\":\"retrieval-lab\",\"text\":\"@verifier 收敛方案如下\",\"time\":\"2026-11-25 07:26:21\"}\n\
             {\"seq\":2,\"agent\":\"verifier\",\"text\":\"@coordinator [done] 全部核对完成\",\"time\":\"2026-11-25 07:28:06\"}\n\
             {\"seq\":3,\"agent\":\"coordinator\",\"text\":\"[done] 演进路线已收敛完成\",\"time\":\"2026-11-25 07:28:42\"}\n\
             {\"seq\":4,\"agent\":\"coordinator\",\"text\":\"@retrieval-lab 再补充查一下缓存命中率\",\"time\":\"2026-11-25 08:00:00\"}\n",
        )
        .unwrap();

        let reopened = read_swarm_snapshot_from_brain_root(&brain, coord_id).expect("reopened");
        assert!(!reopened.summary.is_done);
        let coord2 = reopened.members.iter().find(|m| m.name == "coordinator").unwrap();
        assert_eq!(coord2.state, "working");
        assert!(!coord2.is_done);
        let retrieval2 = reopened.members.iter().find(|m| m.name == "retrieval-lab").unwrap();
        assert!(!retrieval2.is_done);

        let _ = fs::remove_dir_all(&brain);
    }
}
