//! Native AGY ACP (`agy acp --stdio`) support for:
//! 1. Mid-turn `elicitation/create` (`ask_question` form mode) question cards,
//!    outbound JSON-RPC response delivery, and skip/write-in mapping.
//! 2. Background task tracking (`run_command`, `schedule`, `invoke_subagent`,
//!    `manage_task`), live `.system_generated/tasks/*.log` tailing, and
//!    trajectory `<SYSTEM_MESSAGE>` wakeup detection.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use tokio::sync::{mpsc, oneshot};

use super::subagent::{format_subagent_label, SubagentMonitor};
use super::WorkerProfileKey;
use crate::engine::events::NativeTask;
use crate::engine::qoder_session::{jsonrpc_id_key, jsonrpc_result_response};
use crate::engine::{parse_tool_args_value, tool_result_patch, EngineEvent, TurnCore, TurnState};

/// Legacy fallback when no native continuation evidence is available. Indexed
/// transcript notifications/model steps suppress this prompt even through an
/// older broker that does not advertise its worker's version.
/// Filtered out when reading saved AGY SQLite/JSONL history so reopened chats
/// never display an artificial user bubble.
pub(crate) const AGY_BG_TASK_WAKEUP_PROMPT: &str = "[ccgui:agy-background-task-wakeup]";

pub(super) const BG_TASK_POLL_INTERVAL: Duration = Duration::from_millis(200);
pub(super) const BG_WAKEUP_COALESCE: Duration = Duration::from_millis(250);
const SWARM_LIVE_REFRESH_INTERVAL: Duration = Duration::from_millis(1500);
const SWARM_SPAWN_GRACE: Duration = Duration::from_secs(6);
const SWARM_HANDOFF_GRACE: Duration = Duration::from_secs(8);
const MAX_TASK_LOG_TAIL_BYTES: u64 = 8 * 1024;
pub(super) const MAX_PROGRESS_LINES: usize = 12;
pub(super) const MAX_PROGRESS_CHARS: usize = 1200;

pub(super) type OutboundFrame = (Value, oneshot::Sender<Result<(), String>>);

static OUTBOUND_RUNS: OnceLock<Mutex<HashMap<String, mpsc::UnboundedSender<OutboundFrame>>>> =
    OnceLock::new();

fn outbound_map() -> &'static Mutex<HashMap<String, mpsc::UnboundedSender<OutboundFrame>>> {
    OUTBOUND_RUNS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) struct OutboundRunGuard {
    run_id: String,
}

impl OutboundRunGuard {
    pub(super) fn register(run_id: String) -> (Self, mpsc::UnboundedReceiver<OutboundFrame>) {
        let (tx, rx) = mpsc::unbounded_channel();
        if let Ok(mut guard) = outbound_map().lock() {
            guard.insert(run_id.clone(), tx);
        }
        (Self { run_id }, rx)
    }
}

impl Drop for OutboundRunGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = outbound_map().lock() {
            guard.remove(&self.run_id);
        }
    }
}

pub(crate) async fn send_run_frame(run_id: &str, frame: Value) -> Result<(), String> {
    let tx = {
        let guard = outbound_map()
            .lock()
            .map_err(|_| "AGY ACP outbound channel state is poisoned".to_string())?;
        guard
            .get(run_id)
            .cloned()
            .ok_or_else(|| "the session is no longer accepting input".to_string())?
    };
    let (ack_tx, ack_rx) = oneshot::channel();
    tx.send((frame, ack_tx))
        .map_err(|_| "the session is no longer accepting input".to_string())?;
    ack_rx
        .await
        .map_err(|_| "the session ended before the answer could be written".to_string())?
}

pub(crate) fn is_internal_wakeup_prompt(text: &str) -> bool {
    text.trim() == AGY_BG_TASK_WAKEUP_PROMPT
}

pub(super) fn client_capabilities() -> Value {
    json!({
        "elicitation": {
            "form": {}
        }
    })
}

pub(super) fn has_parked_questions(core: &TurnCore, state: &TurnState) -> bool {
    for key in [state.native_session_id.as_deref(), Some(core.run_id.as_str())]
        .into_iter()
        .flatten()
    {
        if let Some(entry) = core.registry.get(key) {
            if entry
                .questions
                .lock()
                .ok()
                .is_some_and(|q| !q.is_empty())
            {
                return true;
            }
        }
    }
    false
}

// ==================== Question Elicitation (`elicitation/create`) ====================

fn numeric_q_index(key: &str) -> (u8, usize) {
    if let Some(rest) = key.strip_prefix('q') {
        if let Ok(idx) = rest.parse::<usize>() {
            return (0, idx);
        }
    }
    (1, usize::MAX)
}

fn is_write_in_partner(key: &str, properties: &Map<String, Value>) -> bool {
    key.strip_suffix("_other")
        .is_some_and(|base| !base.is_empty() && properties.contains_key(base))
}

fn extract_raw_choices(field: &Value, multi: bool) -> Option<Vec<(String, String, Option<String>)>> {
    let container = if multi { field.get("items")? } else { field };
    if let Some(items) = container
        .get("oneOf")
        .or_else(|| container.get("anyOf"))
        .and_then(Value::as_array)
        .filter(|arr| !arr.is_empty())
    {
        let mut out = Vec::with_capacity(items.len());
        for choice in items {
            let val = choice
                .get("const")
                .or_else(|| choice.get("value"))
                .and_then(Value::as_str)?
                .to_string();
            let title = choice
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&val)
                .to_string();
            let desc = choice
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            out.push((val, title, desc));
        }
        return Some(out);
    }
    if let Some(enums) = container
        .get("enum")
        .and_then(Value::as_array)
        .filter(|arr| !arr.is_empty())
    {
        let mut out = Vec::with_capacity(enums.len());
        for item in enums {
            let val = item.as_str()?.to_string();
            out.push((val.clone(), val, None));
        }
        return Some(out);
    }
    None
}

fn is_other_sentinel(raw_const: &str, raw_title: &str, total_choices: usize) -> bool {
    if raw_const == "__other__" {
        return true;
    }
    total_choices > 1
        && raw_const.eq_ignore_ascii_case("other")
        && raw_title.trim().to_ascii_lowercase().starts_with("other")
}

fn derive_header_and_question(
    index: usize,
    key: &str,
    field: &Value,
    prompt_lines: &[&str],
    total_questions: usize,
    raw_message: &str,
) -> (String, String) {
    let title = field
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != key);
    let desc = field
        .get("description")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let default_header = format!("Q{}", index + 1);

    let (header, question) = match (title, desc) {
        (Some(t), Some(d)) if t.chars().count() <= 20 && d != t => {
            (t.to_string(), d.to_string())
        }
        (Some(t), Some(d)) if d.chars().count() > t.chars().count() => {
            (default_header, d.to_string())
        }
        (Some(t), _) => (default_header, t.to_string()),
        (None, Some(d)) => (default_header, d.to_string()),
        (None, None) => {
            if prompt_lines.len() == total_questions {
                (default_header, prompt_lines[index].to_string())
            } else if total_questions == 1 && !raw_message.trim().is_empty() {
                (default_header, raw_message.trim().to_string())
            } else {
                (default_header.clone(), format!("Question {}", index + 1))
            }
        }
    };
    (header, question)
}

fn parse_elicitation_form(params: &Value) -> Result<(Vec<Value>, Vec<Value>), String> {
    if params.get("mode").and_then(Value::as_str) != Some("form") {
        return Err("Unsupported AGY elicitation mode".into());
    }
    let schema = params
        .get("requestedSchema")
        .ok_or("AGY elicitation missing requestedSchema")?;
    let properties = schema
        .get("properties")
        .and_then(Value::as_object)
        .ok_or("AGY elicitation form has no properties")?;

    let mut ordered_keys: Vec<String> = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for req_key in required.iter().filter_map(Value::as_str) {
            if properties.contains_key(req_key)
                && !is_write_in_partner(req_key, properties)
                && seen_keys.insert(req_key.to_string())
            {
                ordered_keys.push(req_key.to_string());
            }
        }
    }
    let mut extra_keys: Vec<&String> = properties
        .keys()
        .filter(|k| !is_write_in_partner(k, properties) && !seen_keys.contains(*k))
        .collect();
    extra_keys.sort_by(|a, b| numeric_q_index(a).cmp(&numeric_q_index(b)).then_with(|| a.cmp(b)));
    for k in extra_keys {
        ordered_keys.push(k.clone());
    }
    if ordered_keys.is_empty() {
        return Err("AGY elicitation form has no question fields".into());
    }

    let raw_message = params
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let prompt_lines: Vec<&str> = raw_message
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();

    let mut ui_questions = Vec::with_capacity(ordered_keys.len());
    let mut field_specs = Vec::with_capacity(ordered_keys.len());
    let mut seen_questions: HashSet<String> = HashSet::new();

    for (index, key) in ordered_keys.iter().enumerate() {
        let field = properties.get(key).ok_or("Missing AGY elicitation field")?;
        let write_in_key = format!("{key}_other");
        let has_write_in = properties.get(&write_in_key).is_some_and(|w| {
            w.get("type").and_then(Value::as_str) == Some("string")
        });
        let multi = field.get("type").and_then(Value::as_str) == Some("array");
        let raw_choices = extract_raw_choices(field, multi)
            .ok_or("Unsupported AGY elicitation field choices")?;

        let total_choices = raw_choices.len();
        let mut other_sentinel: Option<String> = None;
        let mut ui_options = Vec::with_capacity(total_choices);
        let mut spec_options = Vec::with_capacity(total_choices);
        let mut seen_labels: HashSet<String> = HashSet::new();

        for (raw_const, raw_title, raw_desc) in raw_choices {
            if has_write_in
                && other_sentinel.is_none()
                && is_other_sentinel(&raw_const, &raw_title, total_choices)
            {
                other_sentinel = Some(raw_const);
                continue;
            }
            let (mut label, desc) = if let Some(rest) = raw_title
                .strip_prefix("(Recommended)")
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let merged_desc = match raw_desc.as_deref() {
                    Some(d) if !d.is_empty() => format!("Recommended · {d}"),
                    _ => "Recommended".to_string(),
                };
                (rest.to_string(), Some(merged_desc))
            } else {
                (raw_title, raw_desc)
            };
            if !seen_labels.insert(label.clone()) {
                label = raw_const.clone();
                seen_labels.insert(label.clone());
            }
            let mut ui_opt = Map::new();
            ui_opt.insert("label".into(), Value::String(label.clone()));
            if let Some(d) = desc {
                ui_opt.insert("description".into(), Value::String(d));
            }
            ui_options.push(Value::Object(ui_opt));
            spec_options.push(json!({
                "label": label,
                "value": raw_const,
            }));
        }
        if ui_options.is_empty() {
            return Err("AGY elicitation question has no selectable options".into());
        }

        let (header, mut question) = derive_header_and_question(
            index,
            key,
            field,
            &prompt_lines,
            ordered_keys.len(),
            raw_message,
        );
        if !seen_questions.insert(question.clone()) {
            question = format!("Q{} · {question}", index + 1);
            seen_questions.insert(question.clone());
        }
        let allow_other = !multi && has_write_in;
        ui_questions.push(json!({
            "question": question,
            "header": header,
            "multiSelect": multi,
            "allowOther": allow_other,
            "options": ui_options,
        }));
        field_specs.push(json!({
            "key": key,
            "question": question,
            "multiSelect": multi,
            "writeInKey": has_write_in.then_some(write_in_key),
            "otherSentinel": other_sentinel,
            "options": spec_options,
        }));
    }

    Ok((ui_questions, field_specs))
}

pub(super) fn park_elicitation_question(
    core: &TurnCore,
    state: &mut TurnState,
    id: &Value,
    params: &Value,
) -> Option<Value> {
    let (ui_questions, field_specs) = match parse_elicitation_form(params) {
        Ok(parsed) => parsed,
        Err(_) => return Some(jsonrpc_result_response(id, json!({ "action": "cancel" }))),
    };
    let request_id = jsonrpc_id_key(id).unwrap_or_else(|| id.to_string());
    let tool_use_id = params
        .get("toolCallId")
        .or_else(|| params.get("tool_call_id"))
        .and_then(Value::as_str)
        .map(str::to_string);
    core.dispatch_event(state, EngineEvent::Activity("requires_action"));
    core.dispatch_event(
        state,
        EngineEvent::ApprovalQuestion {
            request_id,
            tool_use_id,
            input: json!({ "questions": ui_questions }),
            context: json!({
                "agyAcp": {
                    "rpcId": id,
                    "fields": field_specs,
                }
            }),
        },
    );
    None
}

pub(crate) fn answer_frame(context: &Value, answers: Option<&Value>) -> Result<Value, String> {
    let id = context
        .get("rpcId")
        .filter(|id| id.is_string() || id.is_number())
        .ok_or("Missing AGY ACP question request id")?;
    let Some(answers) = answers else {
        return Ok(jsonrpc_result_response(id, json!({ "action": "cancel" })));
    };
    let answers = answers
        .as_object()
        .ok_or("AGY question answers must be an object")?;
    let fields = context
        .get("fields")
        .and_then(Value::as_array)
        .ok_or("Missing AGY question field metadata")?;

    let mut content = Map::new();
    for field in fields {
        let key = field
            .get("key")
            .and_then(Value::as_str)
            .ok_or("Missing AGY field key")?;
        let question = field
            .get("question")
            .and_then(Value::as_str)
            .ok_or("Missing AGY question prompt")?;
        let answer = answers
            .get(question)
            .ok_or("Answer every question before submitting")?;
        let options = field
            .get("options")
            .and_then(Value::as_array)
            .ok_or("Missing AGY question choices")?;
        let multi = field.get("multiSelect").and_then(Value::as_bool) == Some(true);

        if multi {
            let picked = answer
                .as_array()
                .filter(|arr| !arr.is_empty())
                .ok_or("Select at least one option")?;
            let mut mapped = Vec::with_capacity(picked.len());
            for item in picked {
                let label = item.as_str().ok_or("Invalid multi-select option")?;
                let raw_val = options
                    .iter()
                    .find(|opt| opt.get("label").and_then(Value::as_str) == Some(label))
                    .and_then(|opt| opt.get("value").and_then(Value::as_str))
                    .ok_or("AGY multi-select only accepts declared choices")?;
                mapped.push(Value::String(raw_val.to_string()));
            }
            content.insert(key.to_string(), Value::Array(mapped));
        } else {
            let text = answer
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("Answer cannot be empty")?;
            if let Some(raw_val) = options
                .iter()
                .find(|opt| opt.get("label").and_then(Value::as_str) == Some(text))
                .and_then(|opt| opt.get("value").and_then(Value::as_str))
            {
                content.insert(key.to_string(), Value::String(raw_val.to_string()));
            } else if let Some(write_in_key) = field.get("writeInKey").and_then(Value::as_str) {
                content.insert(write_in_key.to_string(), Value::String(text.to_string()));
                if let Some(sentinel) = field.get("otherSentinel").and_then(Value::as_str) {
                    content.insert(key.to_string(), Value::String(sentinel.to_string()));
                }
            } else {
                return Err("This question only accepts one of the declared choices".into());
            }
        }
    }

    Ok(jsonrpc_result_response(
        id,
        json!({
            "action": "accept",
            "content": content,
        }),
    ))
}

// ==================== Background Task Tracking & Wakeup ====================

pub(super) fn is_safe_id_token(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 128
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn lookup_profile_env<'a>(profile: &'a WorkerProfileKey, name: &str) -> Option<&'a str> {
    profile
        .env_pairs
        .iter()
        .rev()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
}

pub(super) fn resolve_session_brain_dir(
    profile: &WorkerProfileKey,
    session_id: &str,
) -> Option<PathBuf> {
    let sid = session_id.trim();
    if !is_safe_id_token(sid) {
        return None;
    }
    let app_home = if let Some(dir) = lookup_profile_env(profile, "ANTIGRAVITY_APP_DATA_DIR")
        .or_else(|| lookup_profile_env(profile, "ANTIGRAVITY_HOME"))
    {
        PathBuf::from(dir)
    } else if let Some(user_home) = lookup_profile_env(profile, "USERPROFILE")
        .or_else(|| lookup_profile_env(profile, "HOME"))
    {
        PathBuf::from(user_home).join(".gemini/antigravity-cli")
    } else {
        crate::engine::agy::agy_home()
    };
    Some(app_home.join("brain").join(sid))
}

pub(super) fn pre_existing_transcript_len(
    profile: &WorkerProfileKey,
    session_id: Option<&str>,
) -> Option<u64> {
    let sid = session_id?;
    let brain = resolve_session_brain_dir(profile, sid)?;
    let transcript = brain
        .join(".system_generated")
        .join("logs")
        .join("transcript.jsonl");
    std::fs::metadata(transcript).ok().map(|m| m.len())
}

pub(super) fn resolve_session_db_path(profile: &WorkerProfileKey, session_id: &str) -> Option<PathBuf> {
    let brain = resolve_session_brain_dir(profile, session_id)?;
    let app_home = brain.parent()?.parent()?;
    Some(app_home.join("conversations").join(format!("{}.db", session_id.trim())))
}

#[derive(Clone, Debug)]
struct PendingBgCandidate {
    tool_id: String,
    tool_name: String,
    kind: String,
    description: String,
    has_explicit_label: bool,
    summary: Option<String>,
    ambient: bool,
    patched_timeline: bool,
}

#[derive(Clone, Debug)]
struct PendingSubagent {
    tool_id: String,
    description: String,
    summary: Option<String>,
}

#[derive(Clone, Debug)]
struct PendingSubagentMessage {
    tool_id: String,
    recipient: String,
    summary: Option<String>,
    pre_send_offset: Option<u64>,
}

#[derive(Clone, Debug)]
enum KillTarget {
    TaskIds(Vec<String>),
    AllSubagents,
}

#[derive(Clone, Debug)]
struct PendingKill {
    tool_id: String,
    target: KillTarget,
}

#[derive(Clone, Debug)]
struct TrackedTask {
    id: String,
    raw_id: String,
    kind: String,
    description: String,
    has_explicit_label: bool,
    status: String,
    tool_use_id: Option<String>,
    summary: Option<String>,
    progress: Option<String>,
    ambient: bool,
    log_path: Option<PathBuf>,
    last_log_len: Option<u64>,
    subagent: Option<SubagentMonitor>,
    started_at: u64,
    last_progress_at: u64,
}

impl TrackedTask {
    fn matches_id(&self, candidate: &str) -> bool {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            return false;
        }
        let short = short_task_id(trimmed);
        self.id == trimmed || self.raw_id == trimmed || self.id == short
    }

    fn matches_descendant_id(&self, candidate: &str) -> bool {
        self.subagent
            .as_ref()
            .is_some_and(|mon| mon.contains_id(candidate) && !mon.is_root_id(candidate))
    }

    fn to_native_task(&self) -> NativeTask {
        NativeTask {
            id: self.id.clone(),
            kind: self.kind.clone(),
            description: self.description.clone(),
            status: self.status.clone(),
            tool_use_id: self.tool_use_id.clone(),
            summary: self.summary.clone(),
            progress: self.progress.clone(),
            background: Some(true),
            ambient: self.ambient.then_some(true),
            started_at: (self.started_at > 0).then_some(self.started_at),
            last_progress_at: (self.last_progress_at > 0).then_some(self.last_progress_at),
            workflow_stats: None,
        }
    }
}

pub(super) struct AgyAcpTaskTracker {
    session_id: String,
    brain_dir: Option<PathBuf>,
    transcript_offset: u64,
    pending_candidates: VecDeque<PendingBgCandidate>,
    pending_subagents: Vec<PendingSubagent>,
    pending_subagent_messages: Vec<PendingSubagentMessage>,
    pending_kills: Vec<PendingKill>,
    tasks: Vec<TrackedTask>,
    last_emitted: Vec<NativeTask>,
    pending_wakeup: bool,
    wakeup_since: Option<Instant>,
    seen_planner_steps: HashSet<u64>,
    seen_planner_tool_steps: HashSet<u64>,
    last_poll_at: Option<Instant>,
    swarm_last_signature: Option<(u64, u64, u64, u64)>,
    swarm_last_poll_at: Option<Instant>,
    swarm_last_active_at: Option<Instant>,
    swarm_tool_invoked_at: Option<Instant>,
    pub(super) native: super::continuation::NativeContinuation,
}

impl AgyAcpTaskTracker {
    pub(super) fn new(
        profile: &WorkerProfileKey,
        session_id: &str,
        initial_offset: Option<u64>,
    ) -> Self {
        let trimmed_sid = session_id.trim().to_string();
        Self {
            brain_dir: resolve_session_brain_dir(profile, &trimmed_sid),
            session_id: trimmed_sid,
            transcript_offset: initial_offset.unwrap_or(0),
            pending_candidates: VecDeque::new(),
            pending_subagents: Vec::new(),
            pending_subagent_messages: Vec::new(),
            pending_kills: Vec::new(),
            tasks: Vec::new(),
            last_emitted: Vec::new(),
            pending_wakeup: false,
            wakeup_since: None,
            seen_planner_steps: HashSet::new(),
            seen_planner_tool_steps: HashSet::new(),
            last_poll_at: None,
            swarm_last_signature: None,
            swarm_last_poll_at: None,
            swarm_last_active_at: None,
            swarm_tool_invoked_at: None,
            native: Default::default(),
        }
    }

    fn brain_root(&self) -> Option<PathBuf> {
        self.brain_dir.as_ref()?.parent().map(Path::to_path_buf)
    }

    fn subagent_transcript_len(&self, conv_id: &str) -> Option<u64> {
        if !is_safe_id_token(conv_id) {
            return None;
        }
        let transcript = self
            .brain_root()?
            .join(conv_id)
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        std::fs::metadata(transcript).ok().map(|m| m.len())
    }

    pub(super) fn has_running_non_ambient(&self) -> bool {
        self.tasks
            .iter()
            .any(|t| matches!(t.status.as_str(), "running" | "paused") && !t.ambient)
    }

    pub(super) fn last_task_progress(&self) -> u64 {
        self.tasks
            .iter()
            .filter(|task| !task.ambient)
            .map(|task| task.last_progress_at)
            .max()
            .unwrap_or(0)
    }

    pub(super) fn has_pending_wakeup(&self) -> bool {
        self.pending_wakeup
    }

    pub(super) fn wakeup_elapsed(&self, now: Instant) -> Option<Duration> {
        self.wakeup_since.map(|since| now.saturating_duration_since(since))
    }

    pub(super) fn ready_to_wake(&self, now: Instant) -> bool {
        if !self.pending_wakeup {
            return false;
        }
        if !self.has_running_non_ambient() {
            return true;
        }
        self.wakeup_since
            .is_some_and(|since| now.saturating_duration_since(since) >= BG_WAKEUP_COALESCE)
    }

    pub(super) fn consume_wakeup(&mut self) {
        self.pending_wakeup = false;
        self.wakeup_since = None;
    }

    /// Inspect raw ACP `session/update` notifications so late `rawInput` on
    /// `tool_call_update` (`in_progress`) or display titles (`"RunCommand"` /
    /// `"Terminal"` with `kind: "execute"`) still capture `toolSummary` and
    /// `IsDaemon` metadata.
    pub(super) fn observe_session_update(&mut self, update: &Value) {
        let kind = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !matches!(kind, "tool_call" | "tool_call_update") {
            return;
        }
        let tool_id = update
            .get("toolCallId")
            .or_else(|| update.get("id"))
            .or_else(|| update.get("tool_call_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if tool_id.is_empty() {
            return;
        }
        let names: Vec<&str> = ["name", "toolName", "title", "kind"]
            .into_iter()
            .filter_map(|k| update.get(k).and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let raw_input = update
            .get("rawInput")
            .or_else(|| update.get("input"))
            .or_else(|| update.get("arguments"))
            .filter(|v| !v.as_object().is_some_and(Map::is_empty));
        self.record_tool_invocation(tool_id, &names, raw_input);
    }

    pub(super) fn on_tool_started(&mut self, tool_id: &str, tool_name: &str, input: Option<&Value>) {
        self.record_tool_invocation(tool_id, &[tool_name], input);
    }

    fn record_tool_invocation(&mut self, tool_id: &str, names: &[&str], input: Option<&Value>) {
        let parsed = normalize_tool_args(input);
        let Some(classified) = classify_tracked_tool(names, parsed.as_ref()) else {
            return;
        };
        let display_tool_name = names
            .iter()
            .copied()
            .map(str::trim)
            .find(|s| !s.is_empty())
            .unwrap_or(classified);
        match classified {
            "run_command" => {
                let cmd = arg_str(parsed.as_ref(), &["CommandLine", "command", "cmd"]);
                let summary_label = arg_str(parsed.as_ref(), &["toolSummary", "description"]);
                let has_explicit_label = summary_label.is_some();
                let description = summary_label
                    .or_else(|| cmd.as_deref().map(summarize_bare_command))
                    .unwrap_or_else(|| "Background command".to_string());
                let summary = cmd.map(|c| truncate_chars(&c, 500));
                let ambient = arg_bool(parsed.as_ref(), &["IsDaemon"]).unwrap_or(false);
                self.upsert_bg_candidate(PendingBgCandidate {
                    tool_id: tool_id.to_string(),
                    tool_name: display_tool_name.to_string(),
                    kind: "command".to_string(),
                    description,
                    has_explicit_label,
                    summary,
                    ambient,
                    patched_timeline: false,
                });
            }
            "schedule" => {
                let prompt = arg_str(parsed.as_ref(), &["Prompt", "prompt"]);
                let cron = arg_str(
                    parsed.as_ref(),
                    &["CronExpression", "cron", "cronExpression"],
                );
                let dur = arg_u64(
                    parsed.as_ref(),
                    &["DurationSeconds", "durationSeconds", "duration_seconds"],
                );
                let has_explicit_label = prompt.is_some();
                let description = prompt
                    .as_deref()
                    .map(|p| truncate_one_line(p, 96))
                    .or_else(|| cron.as_deref().map(|c| format!("Cron: {c}")))
                    .or_else(|| dur.map(|s| format!("Timer: {}", format_agy_duration(s))))
                    .unwrap_or_else(|| "Scheduled task".to_string());
                let summary = match (cron, dur, prompt) {
                    (Some(c), _, Some(p)) => {
                        Some(truncate_chars(&format!("Cron: {c} · {p}"), 500))
                    }
                    (_, Some(s), Some(p)) => Some(truncate_chars(
                        &format!("Timer: {} · {p}", format_agy_duration(s)),
                        500,
                    )),
                    (_, _, Some(p)) => Some(truncate_chars(&p, 500)),
                    (Some(c), _, None) => Some(format!("Cron: {c}")),
                    (_, Some(s), None) => Some(format!("Timer: {}", format_agy_duration(s))),
                    (None, None, None) => None,
                };
                let ambient = arg_bool(parsed.as_ref(), &["IsDaemon", "isDaemon", "is_daemon"])
                    .unwrap_or(false);
                self.upsert_bg_candidate(PendingBgCandidate {
                    tool_id: tool_id.to_string(),
                    tool_name: display_tool_name.to_string(),
                    kind: "monitor".to_string(),
                    description,
                    has_explicit_label,
                    summary,
                    ambient,
                    patched_timeline: false,
                });
            }
            "invoke_subagent" => {
                let subagent_type = arg_str(parsed.as_ref(), &["TypeName", "typeName"]);
                let role = arg_str(parsed.as_ref(), &["Role", "role"]);
                let description = format_subagent_label(subagent_type.as_deref(), role.as_deref());
                let summary = arg_str(parsed.as_ref(), &["Prompt", "prompt"])
                    .map(|p| truncate_chars(&p, 500));
                self.upsert_subagent_candidate(PendingSubagent {
                    tool_id: tool_id.to_string(),
                    description,
                    summary,
                });
            }
            "send_message" => {
                if let Some(recipient) = arg_str(parsed.as_ref(), &["Recipient", "recipient"]) {
                    if is_safe_id_token(&recipient) && recipient != self.session_id {
                        let summary = arg_str(parsed.as_ref(), &["Message", "message"])
                            .map(|m| truncate_chars(&m, 500));
                        let pre_send_offset = self.subagent_transcript_len(&recipient);
                        self.upsert_subagent_message_candidate(PendingSubagentMessage {
                            tool_id: tool_id.to_string(),
                            recipient,
                            summary,
                            pre_send_offset,
                        });
                    }
                }
            }
            "manage_task" => {
                let action = arg_str(parsed.as_ref(), &["Action", "action"]).unwrap_or_default();
                if action.eq_ignore_ascii_case("kill") {
                    if let Some(target) = arg_str(parsed.as_ref(), &["TaskId", "taskId"]) {
                        self.upsert_kill_candidate(PendingKill {
                            tool_id: tool_id.to_string(),
                            target: KillTarget::TaskIds(vec![target]),
                        });
                    }
                }
            }
            "manage_subagents" => {
                let action = arg_str(parsed.as_ref(), &["Action", "action"]).unwrap_or_default();
                if action.eq_ignore_ascii_case("kill_all") {
                    self.upsert_kill_candidate(PendingKill {
                        tool_id: tool_id.to_string(),
                        target: KillTarget::AllSubagents,
                    });
                } else if action.eq_ignore_ascii_case("kill") {
                    let ids =
                        arg_str_vec(parsed.as_ref(), &["ConversationIds", "conversationIds"]);
                    if !ids.is_empty() {
                        self.upsert_kill_candidate(PendingKill {
                            tool_id: tool_id.to_string(),
                            target: KillTarget::TaskIds(ids),
                        });
                    }
                }
            }
            "swarm" => {
                let action = arg_str(parsed.as_ref(), &["action", "Action"]).unwrap_or_default();
                if action.eq_ignore_ascii_case("add") {
                    self.swarm_tool_invoked_at = Some(Instant::now());
                    self.swarm_last_signature = None;
                } else if matches!(
                    action.to_ascii_lowercase().as_str(),
                    "title" | "kill" | "model" | "channel" | "status"
                ) {
                    self.swarm_last_signature = None;
                }
            }
            "post_message" | "swarm_wait" => {
                self.swarm_tool_invoked_at = Some(Instant::now());
                self.swarm_last_signature = None;
            }
            _ => {}
        }
    }

    fn upsert_bg_candidate(&mut self, incoming: PendingBgCandidate) {
        if let Some(existing_task) = self.tasks.iter_mut().find(|task| {
            (!incoming.tool_id.is_empty() && task.tool_use_id.as_deref() == Some(&incoming.tool_id))
                || (task.kind == incoming.kind
                    && !task.has_explicit_label
                    && candidate_matches_task_desc(
                        incoming.summary.as_deref(),
                        task.summary.as_deref(),
                    ))
        }) {
            if !matches!(
                existing_task.status.as_str(),
                "completed" | "failed" | "stopped"
            ) {
                if incoming.has_explicit_label || !existing_task.has_explicit_label {
                    existing_task.description = incoming.description;
                    existing_task.has_explicit_label |= incoming.has_explicit_label;
                }
                if existing_task.summary.is_none() {
                    existing_task.summary = incoming.summary;
                }
                if existing_task.tool_use_id.is_none() && !incoming.tool_id.is_empty() {
                    existing_task.tool_use_id = Some(incoming.tool_id);
                }
                existing_task.ambient |= incoming.ambient;
            }
            return;
        }

        let match_idx = if !incoming.tool_id.is_empty() {
            self.pending_candidates
                .iter()
                .position(|c| c.tool_id == incoming.tool_id)
                .or_else(|| {
                    self.pending_candidates.iter().position(|c| {
                        c.tool_id.is_empty()
                            && c.kind == incoming.kind
                            && (candidate_matches_task_desc(
                                c.summary.as_deref(),
                                incoming.summary.as_deref(),
                            ) || incoming.summary.is_none())
                    })
                })
        } else {
            self.pending_candidates.iter().position(|c| {
                if c.kind != incoming.kind {
                    return false;
                }
                if c.tool_id.is_empty() {
                    return c.description == incoming.description && c.summary == incoming.summary;
                }
                candidate_matches_task_desc(c.summary.as_deref(), incoming.summary.as_deref())
                    || (!c.has_explicit_label && c.summary.is_none() && incoming.summary.is_some())
            })
        };

        if let Some(idx) = match_idx {
            let existing = &mut self.pending_candidates[idx];
            if existing.tool_id.is_empty() && !incoming.tool_id.is_empty() {
                existing.tool_id = incoming.tool_id;
            }
            if incoming.has_explicit_label || !existing.has_explicit_label {
                existing.description = incoming.description;
                existing.has_explicit_label |= incoming.has_explicit_label;
            }
            if incoming.summary.is_some() {
                existing.summary = incoming.summary;
            }
            existing.ambient |= incoming.ambient;
            return;
        }

        self.pending_candidates.push_back(incoming);
    }

    fn upsert_subagent_candidate(&mut self, incoming: PendingSubagent) {
        if !incoming.tool_id.is_empty() {
            if let Some(existing) = self
                .pending_subagents
                .iter_mut()
                .find(|s| s.tool_id == incoming.tool_id || s.tool_id.is_empty())
            {
                if existing.tool_id.is_empty() {
                    existing.tool_id = incoming.tool_id;
                }
                existing.description = incoming.description;
                if incoming.summary.is_some() {
                    existing.summary = incoming.summary;
                }
                return;
            }
        } else if self.pending_subagents.iter().any(|s| {
            s.description == incoming.description && s.summary == incoming.summary
        }) {
            return;
        }
        self.pending_subagents.push(incoming);
    }

    fn upsert_subagent_message_candidate(&mut self, incoming: PendingSubagentMessage) {
        if !incoming.tool_id.is_empty() {
            if let Some(existing) = self
                .pending_subagent_messages
                .iter_mut()
                .find(|m| m.tool_id == incoming.tool_id || (m.tool_id.is_empty() && m.recipient == incoming.recipient))
            {
                if existing.tool_id.is_empty() {
                    existing.tool_id = incoming.tool_id;
                }
                existing.recipient = incoming.recipient;
                if incoming.summary.is_some() {
                    existing.summary = incoming.summary;
                }
                if existing.pre_send_offset.is_none() {
                    existing.pre_send_offset = incoming.pre_send_offset;
                }
                return;
            }
        } else if self
            .pending_subagent_messages
            .iter()
            .any(|m| m.recipient == incoming.recipient && m.summary == incoming.summary)
        {
            return;
        }
        self.pending_subagent_messages.push(incoming);
    }

    fn adopt_subagent(
        &mut self,
        conv_id: String,
        description: String,
        tool_use_id: Option<String>,
        summary: Option<String>,
        pre_send_offset: Option<u64>,
    ) {
        let now_ms = crate::engine::events::now_epoch_ms();
        let monitor = self.brain_root().map(|brain_root| {
            SubagentMonitor::new(
                brain_root,
                self.session_id.clone(),
                conv_id.clone(),
                description.clone(),
                pre_send_offset,
            )
        });
        self.upsert_task(TrackedTask {
            id: conv_id.clone(),
            raw_id: conv_id,
            kind: "subagent".to_string(),
            description,
            has_explicit_label: true,
            status: "running".to_string(),
            tool_use_id,
            summary,
            progress: None,
            ambient: false,
            log_path: None,
            last_log_len: None,
            subagent: monitor,
            started_at: now_ms,
            last_progress_at: now_ms,
        });
    }

    fn reactivate_or_adopt_messaged_subagent(&mut self, msg: PendingSubagentMessage) -> bool {
        let now_ms = crate::engine::events::now_epoch_ms();
        if let Some(existing) = self.tasks.iter_mut().find(|t| {
            t.kind == "subagent"
                && (t.matches_id(&msg.recipient) || t.matches_descendant_id(&msg.recipient))
        }) {
            if matches!(existing.status.as_str(), "running" | "paused") {
                if let Some(ref mut mon) = existing.subagent {
                    mon.reactivate_target(&msg.recipient);
                }
                existing.last_progress_at = now_ms.max(existing.started_at);
                return true;
            }
            return false;
        }
        let Some(brain_root) = self.brain_root() else {
            return false;
        };
        if !brain_root.join(&msg.recipient).is_dir() {
            return false;
        }
        let tool_use_id = (!msg.tool_id.is_empty()).then_some(msg.tool_id);
        self.adopt_subagent(
            msg.recipient,
            "Subagent".to_string(),
            tool_use_id,
            msg.summary,
            msg.pre_send_offset,
        );
        true
    }

    fn upsert_kill_candidate(&mut self, incoming: PendingKill) {
        if !incoming.tool_id.is_empty() {
            if let Some(existing) = self
                .pending_kills
                .iter_mut()
                .find(|k| k.tool_id == incoming.tool_id)
            {
                existing.target = incoming.target;
                return;
            }
        }
        self.pending_kills.push(incoming);
    }

    fn apply_kill_target(&mut self, target: &KillTarget) {
        let now_ms = crate::engine::events::now_epoch_ms();
        for task in &mut self.tasks {
            if !matches!(task.status.as_str(), "running" | "paused") {
                continue;
            }
            let matched = match target {
                KillTarget::AllSubagents => task.kind == "subagent",
                KillTarget::TaskIds(ids) => ids.iter().any(|id| task.matches_id(id)),
            };
            if matched {
                task.status = "stopped".to_string();
                task.last_log_len = None;
                if let Some(ref mut mon) = task.subagent {
                    mon.mark_stopped();
                }
                task.last_progress_at = now_ms.max(task.last_progress_at);
            }
        }
    }

    pub(super) fn on_tool_completed(
        &mut self,
        core: &TurnCore,
        state: &mut TurnState,
        tool_id: &str,
        output: Option<&Value>,
        is_error: bool,
    ) {
        let out_text = output.map(extract_value_text).unwrap_or_default();

        if let Some(pos) = self
            .pending_candidates
            .iter()
            .position(|c| c.tool_id == tool_id)
        {
            let mut candidate = self.pending_candidates.remove(pos).unwrap();
            candidate.patched_timeline = true;
            if !is_error && extract_owned_bg_task_id(&out_text, &self.session_id).is_some() {
                self.adopt_running_task_from_text(core, state, &out_text, Some(candidate));
                self.emit_if_changed(core, state);
                return;
            }
            // Completed synchronously within `WaitMsBeforeAsync`; not a background task.
        } else if !is_error && extract_owned_bg_task_id(&out_text, &self.session_id).is_some() {
            self.adopt_running_task_from_text(core, state, &out_text, None);
            self.emit_if_changed(core, state);
            return;
        }

        // 1.5.10 sends real completion frames even after the prompt response.
        // They can precede the transcript notification; wait for native evidence
        // before choosing a fallback, rather than dropping an untracked tail.
        if let Some(task) = self.tasks.iter_mut().find(|task| {
            !is_error && task.tool_use_id.as_deref() == Some(tool_id)
                && matches!(task.status.as_str(), "running" | "paused")
        }) {
            // Native cancel also emits failed tool frames. Failure/stopped task
            // status still comes from its system notice or confirmed retirement.
            task.status = "completed".into();
            task.last_log_len = None;
            if !task.ambient {
                self.pending_wakeup = true;
                self.wakeup_since.get_or_insert_with(Instant::now);
            }
        }

        if let Some(pos) = self
            .pending_subagents
            .iter()
            .position(|s| s.tool_id == tool_id)
        {
            let sub = self.pending_subagents.remove(pos);
            if !is_error {
                if let Some(conv_id) = extract_subagent_conversation_id(output, &out_text) {
                    self.adopt_subagent(
                        conv_id,
                        sub.description,
                        Some(sub.tool_id),
                        sub.summary,
                        None,
                    );
                    self.emit_if_changed(core, state);
                }
            }
        }

        if let Some(pos) = self
            .pending_subagent_messages
            .iter()
            .position(|m| m.tool_id == tool_id)
        {
            let msg = self.pending_subagent_messages.remove(pos);
            if !is_error && self.reactivate_or_adopt_messaged_subagent(msg) {
                self.emit_if_changed(core, state);
            }
        }

        if let Some(pos) = self.pending_kills.iter().position(|k| k.tool_id == tool_id) {
            let kill = self.pending_kills.remove(pos);
            if !is_error {
                self.apply_kill_target(&kill.target);
                self.emit_if_changed(core, state);
            }
        }
    }

    pub(super) fn poll(&mut self, core: &TurnCore, state: &mut TurnState) -> Vec<u64> {
        self.last_poll_at = Some(Instant::now());
        let Some(brain_dir) = self.brain_dir.clone() else {
            return Vec::new();
        };
        let transcript_path = brain_dir
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        let lines = read_new_jsonl_lines(&transcript_path, &mut self.transcript_offset);
        let mut committed_output_tokens = Vec::new();
        for line in lines {
            let Ok(step) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            self.process_transcript_step(core, state, &step, &mut committed_output_tokens);
        }
        self.refresh_task_logs();
        self.emit_if_changed(core, state);
        committed_output_tokens
    }

    pub(super) fn poll_throttled(
        &mut self,
        core: &TurnCore,
        state: &mut TurnState,
        now: Instant,
        min_interval: Duration,
    ) -> Vec<u64> {
        if self
            .last_poll_at
            .is_some_and(|prev| now.saturating_duration_since(prev) < min_interval)
        {
            return Vec::new();
        }
        self.poll(core, state)
    }

    pub(super) fn mark_running_stopped(&mut self, core: &TurnCore, state: &mut TurnState) {
        let now_ms = crate::engine::events::now_epoch_ms();
        for task in &mut self.tasks {
            if matches!(task.status.as_str(), "running" | "paused") {
                task.status = "stopped".to_string();
                if let Some(ref mut mon) = task.subagent {
                    mon.mark_stopped();
                }
                task.last_progress_at = now_ms.max(task.last_progress_at);
            }
        }
        self.pending_wakeup = false;
        self.wakeup_since = None;
        self.emit_if_changed(core, state);
    }

    /// Re-evaluate running subagents right after a parent native continuation
    /// turn finishes (when `self.native.active` is now `false`), settling any
    /// subagent tree whose work is complete before checking `has_running_non_ambient`.
    pub(super) fn settle_after_parent_turn(&mut self, core: &TurnCore, state: &mut TurnState) {
        self.refresh_subagent_monitors(false);
        self.refresh_swarm_state(true);
        self.emit_if_changed(core, state);
    }

    fn process_transcript_step(
        &mut self,
        core: &TurnCore,
        state: &mut TurnState,
        step: &Value,
        committed_output_tokens: &mut Vec<u64>,
    ) {
        self.native.observe(step, self.pending_wakeup);
        let step_type = step.get("type").and_then(Value::as_str).unwrap_or("");
        let source = step.get("source").and_then(Value::as_str).unwrap_or("");
        let status = step.get("status").and_then(Value::as_str).unwrap_or("");
        let content = step.get("content").and_then(Value::as_str).unwrap_or("");

        if step_type == "PLANNER_RESPONSE" {
            // The planner step has consumed all preceding `<SYSTEM_MESSAGE>` entries
            // in the trajectory; clear any earlier wakeup latch.
            self.pending_wakeup = false;
            self.wakeup_since = None;

            let should_ingest_tools = match step.get("step_index").and_then(Value::as_u64) {
                Some(idx) => {
                    !self.seen_planner_tool_steps.contains(&idx)
                        && self.seen_planner_tool_steps.len() < 4096
                        && self.seen_planner_tool_steps.insert(idx)
                }
                None => true,
            };
            if should_ingest_tools {
                if let Some(tool_calls) = step
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .filter(|calls| !calls.is_empty())
                {
                    self.pending_candidates.retain(|c| !c.tool_id.is_empty());
                    self.pending_subagents.retain(|s| !s.tool_id.is_empty());
                    self.pending_subagent_messages
                        .retain(|m| !m.tool_id.is_empty());
                    self.pending_kills.retain(|k| !k.tool_id.is_empty());
                    for call in tool_calls {
                        let call_id = call
                            .get("id")
                            .or_else(|| call.get("toolCallId"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let name = call.get("name").and_then(Value::as_str).unwrap_or("");
                        let args = call
                            .get("args")
                            .or_else(|| call.get("arguments"))
                            .or_else(|| call.get("input"));
                        self.record_tool_invocation(call_id, &[name], args);
                    }
                }
            }

            if status == "DONE" && (source.is_empty() || source == "MODEL") {
                if let Some(tokens) = step
                    .get("output_tokens")
                    .and_then(Value::as_u64)
                    .filter(|&n| n <= crate::engine::throughput_common::MAX_SAFE_INTEGER)
                {
                    let should_record = match step.get("step_index").and_then(Value::as_u64) {
                        Some(idx) => {
                            !self.seen_planner_steps.contains(&idx)
                                && self.seen_planner_steps.len() < 4096
                                && self.seen_planner_steps.insert(idx)
                        }
                        None => true,
                    };
                    if should_record {
                        committed_output_tokens.push(tokens);
                    }
                }
            }
            return;
        }

        if matches!(step_type, "CHECKPOINT" | "USER_INPUT") {
            return;
        }

        if step_type != "SYSTEM_MESSAGE"
            && (status == "RUNNING" || status.is_empty())
            && extract_owned_bg_task_id(content, &self.session_id).is_some()
        {
            self.adopt_running_task_from_text(core, state, content, None);
            return;
        }

        if step_type != "SYSTEM_MESSAGE" && status == "DONE" {
            if self.pending_subagents.iter().any(|s| s.tool_id.is_empty())
                && has_subagent_creation_receipt(content)
            {
                if let Some(conv_id) = extract_subagent_conversation_id(None, content) {
                    if !self.tasks.iter().any(|t| t.id == conv_id) {
                        if let Some(pos) =
                            self.pending_subagents.iter().position(|s| s.tool_id.is_empty())
                        {
                            let sub = self.pending_subagents.remove(pos);
                            self.adopt_subagent(
                                conv_id,
                                sub.description,
                                None,
                                sub.summary,
                                None,
                            );
                        }
                    }
                }
            }
            if content.contains("Message sent to")
                && self
                    .pending_subagent_messages
                    .iter()
                    .any(|m| m.tool_id.is_empty())
            {
                if let Some(pos) = self
                    .pending_subagent_messages
                    .iter()
                    .position(|m| m.tool_id.is_empty() && content.contains(&m.recipient))
                    .or_else(|| {
                        self.pending_subagent_messages
                            .iter()
                            .position(|m| m.tool_id.is_empty())
                    })
                {
                    let msg = self.pending_subagent_messages.remove(pos);
                    let _ = self.reactivate_or_adopt_messaged_subagent(msg);
                }
            }
            let matched_kill_positions: Vec<usize> = self
                .pending_kills
                .iter()
                .enumerate()
                .filter(|(_, k)| k.tool_id.is_empty() && kill_output_matches(&k.target, content))
                .map(|(idx, _)| idx)
                .collect();
            for pos in matched_kill_positions.into_iter().rev() {
                let kill = self.pending_kills.remove(pos);
                self.apply_kill_target(&kill.target);
            }
        }

        if step_type == "SYSTEM_MESSAGE" || source == "SYSTEM" {
            self.process_system_message(content);
            if self.pending_wakeup && step_type == "SYSTEM_MESSAGE" {
                self.native.notice(step.get("step_index").and_then(Value::as_u64));
            }
        }
    }

    fn adopt_running_task_from_text(
        &mut self,
        core: &TurnCore,
        state: &mut TurnState,
        content: &str,
        explicit_candidate: Option<PendingBgCandidate>,
    ) {
        let Some((raw_id, short_id)) = extract_owned_bg_task_id(content, &self.session_id) else {
            return;
        };

        let task_desc_in_log = extract_task_description_block(content);
        let parsed_schedule = task_desc_in_log
            .as_deref()
            .and_then(parse_schedule_task_description);
        let expected_kind = parsed_schedule.as_ref().map(|_| "monitor");

        // ACP results and the transcript describe the same task. A replay must
        // not consume another tool's candidate or overwrite an explicit label,
        // while a late transcript-derived explicit label may upgrade an unnamed row.
        if explicit_candidate.is_none() {
            if let Some(existing) = self.tasks.iter().find(|t| t.id == short_id) {
                if existing.has_explicit_label {
                    return;
                }
                let upgrade_idx = self.pending_candidates.iter().position(|c| {
                    c.has_explicit_label
                        && c.kind == existing.kind
                        && candidate_matches_task_desc(
                            c.summary.as_deref(),
                            task_desc_in_log.as_deref().or(existing.summary.as_deref()),
                        )
                });
                let Some(idx) = upgrade_idx else {
                    return;
                };
                let cand = self.pending_candidates.remove(idx).unwrap();
                self.adopt_with_candidate(core, state, raw_id, short_id, Some(cand), task_desc_in_log);
                return;
            }
        }

        let candidate = explicit_candidate.or_else(|| {
            if let Some(ref desc) = task_desc_in_log {
                let trimmed_desc = desc.trim();
                let first_line = trimmed_desc.lines().next().unwrap_or("").trim();
                if let Some(pos) = self.pending_candidates.iter().position(|c| {
                    expected_kind.map_or(c.kind != "monitor", |k| c.kind == k)
                        && (candidate_matches_task_desc(c.summary.as_deref(), Some(trimmed_desc))
                            || (!first_line.is_empty()
                                && candidate_matches_task_desc(
                                    c.summary.as_deref(),
                                    Some(first_line),
                                )))
                }) {
                    return self.pending_candidates.remove(pos);
                }
                if let Some(pos) = self.pending_candidates.iter().position(|c| {
                    candidate_matches_task_desc(c.summary.as_deref(), Some(trimmed_desc))
                        || (!first_line.is_empty()
                            && candidate_matches_task_desc(
                                c.summary.as_deref(),
                                Some(first_line),
                            ))
                }) {
                    return self.pending_candidates.remove(pos);
                }
                if let Some(pos) = self.pending_candidates.iter().position(|c| {
                    expected_kind.map_or(c.kind != "monitor", |k| c.kind == k)
                        && c.summary.is_none()
                }) {
                    return self.pending_candidates.remove(pos);
                }
                return None;
            }
            self.pending_candidates.pop_front()
        });

        self.adopt_with_candidate(core, state, raw_id, short_id, candidate, task_desc_in_log);
    }

    fn adopt_with_candidate(
        &mut self,
        core: &TurnCore,
        state: &mut TurnState,
        raw_id: String,
        short_id: String,
        candidate: Option<PendingBgCandidate>,
        task_desc_in_log: Option<String>,
    ) {
        let (kind, description, has_explicit_label, summary, ambient, tool_use_id) = match candidate
        {
            Some(mut cand) => {
                if !cand.patched_timeline && !cand.tool_name.is_empty() {
                    cand.patched_timeline = true;
                    let patch = json!({
                        "status": "running_in_background",
                        "taskId": short_id,
                    });
                    core.dispatch_event(state, tool_result_patch(cand.tool_name, Some(&patch)));
                }
                if !cand.has_explicit_label && cand.kind == "monitor" {
                    if let Some((sched_desc, sched_has_label)) = task_desc_in_log
                        .as_deref()
                        .and_then(parse_schedule_task_description)
                    {
                        if sched_has_label {
                            cand.description = sched_desc;
                            cand.has_explicit_label = true;
                        }
                    }
                }
                (
                    cand.kind,
                    cand.description,
                    cand.has_explicit_label,
                    cand.summary,
                    cand.ambient,
                    (!cand.tool_id.is_empty()).then_some(cand.tool_id),
                )
            }
            None => {
                if let Some((sched_desc, sched_has_label)) = task_desc_in_log
                    .as_deref()
                    .and_then(parse_schedule_task_description)
                {
                    let fallback_sum = task_desc_in_log.map(|d| truncate_chars(&d, 500));
                    (
                        "monitor".to_string(),
                        sched_desc,
                        sched_has_label,
                        fallback_sum,
                        false,
                        None,
                    )
                } else {
                    let fallback_desc = task_desc_in_log
                        .as_deref()
                        .map(summarize_bare_command)
                        .filter(|d| !d.is_empty())
                        .unwrap_or_else(|| short_id.clone());
                    let fallback_sum = task_desc_in_log.map(|d| truncate_chars(&d, 500));
                    (
                        "command".to_string(),
                        fallback_desc,
                        false,
                        fallback_sum,
                        false,
                        None,
                    )
                }
            }
        };

        let log_path = self
            .brain_dir
            .as_ref()
            .map(|brain| resolve_confined_task_log(brain, &short_id));

        let now_ms = crate::engine::events::now_epoch_ms();
        self.upsert_task(TrackedTask {
            id: short_id,
            raw_id,
            kind,
            description,
            has_explicit_label,
            status: "running".to_string(),
            tool_use_id,
            summary,
            progress: None,
            ambient,
            log_path,
            last_log_len: None,
            subagent: None,
            started_at: now_ms,
            last_progress_at: now_ms,
        });
    }

    fn process_system_message(&mut self, content: &str) {
        let sender = extract_token_after(content, "sender=");
        let quoted_task = extract_quoted_after(content, "Task id \"");
        let matched_idx = self.tasks.iter().position(|t| {
            sender
                .as_deref()
                .is_some_and(|s| t.matches_id(s) || t.matches_descendant_id(s))
                || quoted_task.as_deref().is_some_and(|q| t.matches_id(q))
        });

        let now_ms = crate::engine::events::now_epoch_ms();
        let Some(idx) = matched_idx else {
            if is_swarm_board_wakeup_notice(content) {
                self.swarm_last_signature = None;
                self.refresh_swarm_state(false);
                if let Some(swarm_task) = self.tasks.iter_mut().find(|t| t.kind == "swarm") {
                    swarm_task.last_progress_at = now_ms.max(swarm_task.started_at);
                }
                self.pending_wakeup = true;
                if self.wakeup_since.is_none() {
                    self.wakeup_since = Some(Instant::now());
                }
                return;
            }
            if is_global_tasks_stopped_notice(content, sender.as_deref()) {
                for task in &mut self.tasks {
                    if matches!(task.status.as_str(), "running" | "paused" | "unknown") {
                        task.status = "stopped".to_string();
                        task.last_log_len = None;
                        if let Some(ref mut mon) = task.subagent {
                            mon.mark_stopped();
                        }
                        task.last_progress_at = now_ms.max(task.last_progress_at);
                    }
                }
                self.pending_wakeup = false;
                self.wakeup_since = None;
            }
            return;
        };

        if self.tasks[idx].kind == "subagent" {
            let is_descendant = sender
                .as_deref()
                .is_some_and(|s| self.tasks[idx].matches_descendant_id(s));
            let explicit_status = if !is_descendant {
                classify_system_message_status(content, &self.tasks[idx])
            } else {
                None
            };
            let ambient = self.tasks[idx].ambient;
            if matches!(explicit_status, Some("failed" | "stopped")) {
                if matches!(
                    self.tasks[idx].status.as_str(),
                    "running" | "paused" | "unknown"
                ) {
                    self.tasks[idx].status = explicit_status.unwrap().to_string();
                }
                if let Some(ref mut mon) = self.tasks[idx].subagent {
                    mon.mark_stopped();
                }
            } else {
                let now = Instant::now();
                let task = &mut self.tasks[idx];
                let sender_id = sender.as_deref().unwrap_or(task.id.as_str()).to_string();
                if let Some(ref mut mon) = task.subagent {
                    mon.on_parent_received_message(&sender_id, now);
                    let outcome = mon.poll(now);
                    if outcome.progress_text.is_some() {
                        task.progress = outcome.progress_text;
                    }
                    // Defer terminal settlement to `refresh_subagent_monitors`
                    // at the end of `poll()` (after `self.native.notice` has
                    // activated for this SYSTEM_MESSAGE) or `settle_after_parent_turn`.
                } else if !is_descendant {
                    if let Some(status) = explicit_status {
                        if matches!(task.status.as_str(), "running" | "paused" | "unknown") {
                            task.status = status.to_string();
                        }
                    }
                }
            }
            self.tasks[idx].last_log_len = None;
            self.tasks[idx].last_progress_at = now_ms.max(self.tasks[idx].last_progress_at);

            if !ambient {
                self.pending_wakeup = true;
                if self.wakeup_since.is_none() {
                    self.wakeup_since = Some(Instant::now());
                }
            }
            return;
        }

        let new_status = classify_system_message_status(content, &self.tasks[idx]);
        let ambient = self.tasks[idx].ambient;
        if let Some(status) = new_status {
            if matches!(self.tasks[idx].status.as_str(), "running" | "paused" | "unknown") {
                self.tasks[idx].status = status.to_string();
            }
        }
        // Force a final log read on completion even if metadata cached the old length.
        self.tasks[idx].last_log_len = None;
        self.tasks[idx].last_progress_at = now_ms.max(self.tasks[idx].last_progress_at);

        if !ambient {
            self.pending_wakeup = true;
            if self.wakeup_since.is_none() {
                self.wakeup_since = Some(Instant::now());
            }
        }
    }

    fn refresh_task_logs(&mut self) {
        let now_ms = crate::engine::events::now_epoch_ms();
        for task in &mut self.tasks {
            let Some(ref path) = task.log_path else {
                continue;
            };
            let Ok(meta) = std::fs::metadata(path) else {
                continue;
            };
            let len = meta.len();
            if task.last_log_len == Some(len) {
                continue;
            }
            let prev_len = task.last_log_len;
            task.last_log_len = Some(len);
            if prev_len.is_some() || len > 0 {
                task.last_progress_at = now_ms.max(task.started_at);
            }
            if let Some(tail) = read_clean_log_tail(path, len) {
                task.progress = Some(tail);
            }
        }
        let parent_active = self.native.active;
        self.refresh_subagent_monitors(parent_active);
        self.refresh_swarm_state(false);
    }

    fn refresh_swarm_state(&mut self, parent_just_settled: bool) {
        let Some(brain_dir) = self.brain_dir.clone() else {
            return;
        };
        let Some(brain_root) = brain_dir.parent() else {
            return;
        };
        let swarm_dir = brain_dir.join(".system_generated").join("swarm");
        let members_path = swarm_dir.join("members.json");
        let board_path = swarm_dir.join("board.jsonl");
        let plan_path = swarm_dir.join("plan.json");

        let meta_sig = |p: &Path| -> (u64, u64) {
            std::fs::metadata(p)
                .ok()
                .map(|m| {
                    let mtime = m
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    (m.len(), mtime)
                })
                .unwrap_or((0, 0))
        };

        let (m_len, m_mtime) = meta_sig(&members_path);
        let (b_len, _) = meta_sig(&board_path);
        if m_len == 0 && b_len == 0 {
            return;
        }
        let (p_len, _) = meta_sig(&plan_path);
        let sig = (m_len, m_mtime, b_len, p_len);
        let now = Instant::now();
        let swarm_task_id = format!("swarm:{}", self.session_id);
        let currently_running = self
            .tasks
            .iter()
            .any(|t| t.id == swarm_task_id && matches!(t.status.as_str(), "running" | "paused"));
        let sig_changed = self.swarm_last_signature != Some(sig);
        let live_tick_due = currently_running
            && self
                .swarm_last_poll_at
                .is_none_or(|prev| now.saturating_duration_since(prev) >= SWARM_LIVE_REFRESH_INTERVAL);
        if !sig_changed && !live_tick_due && !parent_just_settled {
            return;
        }
        self.swarm_last_signature = Some(sig);
        self.swarm_last_poll_at = Some(now);

        let Some(snap) =
            crate::swarm::read_swarm_snapshot_from_brain_root(brain_root, &self.session_id)
        else {
            return;
        };

        let workers_working = snap.summary.active_workers > 0;
        if workers_working {
            self.swarm_last_active_at = Some(now);
        }
        let recently_spawned = !parent_just_settled
            && self
                .swarm_tool_invoked_at
                .is_some_and(|t| now.saturating_duration_since(t) < SWARM_SPAWN_GRACE);
        let in_handoff_grace = !parent_just_settled
            && self
                .swarm_last_active_at
                .is_some_and(|t| now.saturating_duration_since(t) < SWARM_HANDOFF_GRACE);

        let next_status = if workers_working {
            "running"
        } else if snap.summary.is_done {
            "completed"
        } else if recently_spawned || in_handoff_grace {
            "running"
        } else {
            "completed"
        };

        let summary = snap
            .plan
            .as_ref()
            .and_then(|p| p.goal.as_ref())
            .map(|g| {
                if g.line.is_empty() {
                    g.title.clone()
                } else {
                    truncate_one_line(&format!("{} — {}", g.title, g.line), 160)
                }
            })
            .unwrap_or_else(|| {
                format!(
                    "{} 个成员 · {} 条留言",
                    snap.summary.total_workers, snap.summary.post_count
                )
            });
        let progress = format_swarm_progress(&snap);
        let now_ms = crate::engine::events::now_epoch_ms();

        if let Some(existing) = self.tasks.iter_mut().find(|t| t.id == swarm_task_id) {
            if existing.status == "stopped" && !workers_working {
                return;
            }
            let content_changed = existing.description != snap.title
                || existing.summary.as_deref() != Some(summary.as_str())
                || existing.progress.as_deref() != Some(progress.as_str())
                || existing.status != next_status;
            existing.description = snap.title;
            existing.summary = Some(summary);
            existing.progress = Some(progress);
            existing.status = next_status.to_string();
            if sig_changed || content_changed {
                existing.last_progress_at = now_ms.max(existing.started_at);
            }
            return;
        }

        // Only adopt a historical completed swarm if the current turn actually
        // touched swarm tools or has active workers — avoids surfacing an old
        // finished swarm during an unrelated follow-up turn.
        if next_status != "running" && self.swarm_tool_invoked_at.is_none() {
            return;
        }
        self.tasks.push(TrackedTask {
            id: swarm_task_id.clone(),
            raw_id: swarm_task_id,
            kind: "swarm".to_string(),
            description: snap.title,
            has_explicit_label: true,
            status: next_status.to_string(),
            tool_use_id: None,
            summary: Some(summary),
            progress: Some(progress),
            ambient: false,
            log_path: None,
            last_log_len: None,
            subagent: None,
            started_at: now_ms,
            last_progress_at: now_ms,
        });
    }

    fn refresh_subagent_monitors(&mut self, parent_continuation_active: bool) {
        let now = Instant::now();
        let now_ms = crate::engine::events::now_epoch_ms();
        for task in &mut self.tasks {
            if task.kind != "subagent" || !matches!(task.status.as_str(), "running" | "paused") {
                continue;
            }
            let Some(ref mut mon) = task.subagent else {
                continue;
            };
            let outcome = mon.poll(now);
            if outcome.progressed {
                task.last_progress_at = now_ms.max(task.started_at);
            }
            if outcome.progress_text.is_some() {
                task.progress = outcome.progress_text;
            }
            if let Some(settled) = mon.reconcile_status(now, parent_continuation_active) {
                task.status = settled.to_string();
                task.last_progress_at = now_ms.max(task.last_progress_at);
            }
        }
    }

    fn upsert_task(&mut self, incoming: TrackedTask) {
        if let Some(existing) = self.tasks.iter_mut().find(|t| t.id == incoming.id) {
            if matches!(existing.status.as_str(), "completed" | "failed" | "stopped") {
                return;
            }
            existing.raw_id = incoming.raw_id;
            existing.kind = incoming.kind;
            if incoming.has_explicit_label || !existing.has_explicit_label {
                existing.description = incoming.description;
                existing.has_explicit_label |= incoming.has_explicit_label;
            }
            existing.summary = incoming.summary.or_else(|| existing.summary.take());
            existing.tool_use_id = incoming.tool_use_id.or_else(|| existing.tool_use_id.take());
            existing.ambient |= incoming.ambient;
            if existing.log_path.is_none() {
                existing.log_path = incoming.log_path;
            }
            if existing.subagent.is_none() {
                existing.subagent = incoming.subagent;
            }
            if existing.started_at == 0 && incoming.started_at > 0 {
                existing.started_at = incoming.started_at;
            }
            if existing.last_progress_at == 0 && incoming.last_progress_at > 0 {
                existing.last_progress_at = incoming.last_progress_at;
            }
            return;
        }
        self.tasks.push(incoming);
    }

    fn emit_if_changed(&mut self, core: &TurnCore, state: &mut TurnState) {
        if self.tasks.is_empty() {
            return;
        }
        let snapshot: Vec<NativeTask> = self.tasks.iter().map(TrackedTask::to_native_task).collect();
        if snapshot != self.last_emitted {
            self.last_emitted = snapshot.clone();
            core.dispatch_event(state, EngineEvent::Tasks(snapshot));
        }
    }
}

pub(super) fn settle_running_tasks_stopped(core: &TurnCore, state: &mut TurnState) {
    let mut updated = state.tasks.clone();
    let mut changed = false;
    for task in &mut updated {
        if matches!(task.status.as_str(), "running" | "paused") {
            task.status = "stopped".to_string();
            changed = true;
        }
    }
    if changed {
        core.dispatch_event(state, EngineEvent::Tasks(updated));
    }
}

// ==================== Parsing Helpers ====================

pub(super) fn canonical_tool_key(raw: &str) -> String {
    let trimmed = raw.trim();
    // Strip ACP display prefixes such as `"Run invoke_subagent"` or
    // `"Running send_message"` while preserving `"run_command"` / `"run_workflow"`.
    let stripped = trimmed
        .split_once(char::is_whitespace)
        .and_then(|(head, rest)| {
            (head.eq_ignore_ascii_case("run") || head.eq_ignore_ascii_case("running"))
                .then(|| rest.trim_start())
                .filter(|r| !r.is_empty())
        })
        .unwrap_or(trimmed);
    let tail = stripped
        .rsplit_once("__")
        .map(|(_, name)| name)
        .or_else(|| stripped.rsplit_once('.').map(|(_, name)| name))
        .unwrap_or(stripped);
    tail.chars()
        .filter(|c| !matches!(c, '_' | '-') && !c.is_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

pub(super) fn normalize_tool_args(raw: Option<&Value>) -> Option<Value> {
    let mut val = raw.and_then(parse_tool_args_value)?;
    if let Value::Object(ref mut map) = val {
        for value in map.values_mut() {
            if let Value::String(s) = value {
                let trimmed = s.trim();
                if (trimmed.starts_with('"') && trimmed.ends_with('"'))
                    || (trimmed.starts_with('[') && trimmed.ends_with(']'))
                    || (trimmed.starts_with('{') && trimmed.ends_with('}'))
                {
                    if let Ok(decoded) = serde_json::from_str::<Value>(trimmed) {
                        *value = decoded;
                    }
                }
            }
        }
    }
    Some(val)
}

fn classify_tracked_tool(names: &[&str], parsed_args: Option<&Value>) -> Option<&'static str> {
    for raw_name in names {
        match canonical_tool_key(raw_name).as_str() {
            "runcommand" => return Some("run_command"),
            "schedule" => return Some("schedule"),
            "invokesubagent" => return Some("invoke_subagent"),
            "sendmessage" => return Some("send_message"),
            "managetask" => return Some("manage_task"),
            "managesubagents" => return Some("manage_subagents"),
            "swarm" => return Some("swarm"),
            "postmessage" => return Some("post_message"),
            "swarmwait" => return Some("swarm_wait"),
            _ => {}
        }
    }
    let obj = parsed_args.and_then(Value::as_object)?;
    let has_key = |needle: &str| obj.keys().any(|k| k.eq_ignore_ascii_case(needle));
    if has_key("CommandLine")
        || ((has_key("command") || has_key("cmd"))
            && (has_key("WaitMsBeforeAsync")
                || has_key("IsDaemon")
                || names.iter().any(|n| n.trim().eq_ignore_ascii_case("execute"))))
    {
        return Some("run_command");
    }
    if (has_key("CronExpression") || has_key("DurationSeconds") || has_key("duration_seconds"))
        && has_key("Prompt")
    {
        return Some("schedule");
    }
    if has_key("TypeName") && (has_key("Role") || has_key("Prompt")) {
        return Some("invoke_subagent");
    }
    if has_key("Recipient") && has_key("Message") {
        return Some("send_message");
    }
    if has_key("Action") && has_key("TaskId") {
        return Some("manage_task");
    }
    if has_key("Action")
        && (has_key("ConversationIds")
            || arg_str(parsed_args, &["Action", "action"])
                .is_some_and(|a| a.eq_ignore_ascii_case("kill_all")))
    {
        return Some("manage_subagents");
    }
    None
}

fn summaries_compatible(a: Option<&str>, b: Option<&str>) -> bool {
    let (Some(sa), Some(sb)) = (a.map(str::trim).filter(|s| !s.is_empty()), b.map(str::trim).filter(|s| !s.is_empty())) else {
        return false;
    };
    if sa == sb {
        return true;
    }
    let prefix_a = sa.trim_end_matches('…');
    let prefix_b = sb.trim_end_matches('…');
    if (sa.ends_with('…') && sb.starts_with(prefix_a))
        || (sb.ends_with('…') && sa.starts_with(prefix_b))
    {
        return true;
    }
    let line_a = sa.lines().next().unwrap_or("").trim();
    let line_b = sb.lines().next().unwrap_or("").trim();
    !line_a.is_empty() && !line_b.is_empty() && (sa.contains(line_b) || sb.contains(line_a))
}

fn format_agy_duration(secs: u64) -> String {
    if secs < 60 {
        return format!("{secs}s");
    }
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    let rem = secs % 60;
    let mut parts = Vec::with_capacity(3);
    if hours > 0 {
        parts.push(format!("{hours}h"));
    }
    if mins > 0 {
        parts.push(format!("{mins}m"));
    }
    if rem > 0 {
        parts.push(format!("{rem}s"));
    }
    parts.join(" ")
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedScheduleFields {
    header: String,
    prompt: Option<String>,
}

fn strip_schedule_metadata_suffix(line: &str) -> &str {
    for (idx, _) in line.match_indices(", ") {
        let after = line[idx + 2..].trim_start();
        let key_len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        if key_len > 0 && after.as_bytes().get(key_len) == Some(&b':') {
            return line[..idx].trim_end();
        }
    }
    line.trim_end_matches(',').trim_end()
}

fn parse_schedule_fields(raw: &str) -> Option<ParsedScheduleFields> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut lines = trimmed.lines();
    let first_line = lines.next()?.trim();
    let lower = first_line.to_ascii_lowercase();
    let prefix_kind = if lower.starts_with("timer:") {
        "Timer"
    } else if lower.starts_with("cron:") {
        "Cron"
    } else {
        return None;
    };

    if let Some((head_part, prompt_part)) = first_line.split_once(" · ") {
        let rest_of_head = head_part.split_once(':').map(|x| x.1.trim()).unwrap_or("");
        let clean_head = strip_schedule_metadata_suffix(rest_of_head);
        let header = format!("{prefix_kind}: {clean_head}").trim_end().to_string();
        let prompt_rest = prompt_part.trim();
        let prompt = (!prompt_rest.is_empty()).then(|| prompt_rest.to_string());
        return Some(ParsedScheduleFields { header, prompt });
    }

    let rest_of_head = first_line.split_once(':').map(|x| x.1.trim()).unwrap_or("");
    let clean_head = strip_schedule_metadata_suffix(rest_of_head);
    let header = if clean_head.is_empty() {
        format!("{prefix_kind}:")
    } else {
        format!("{prefix_kind}: {clean_head}")
    };

    let mut prompt_lines: Vec<String> = Vec::new();
    let mut in_prompt = false;
    for line in lines {
        let t = line.trim();
        if !in_prompt {
            let t_lower = t.to_ascii_lowercase();
            if t_lower.starts_with("prompt:") {
                in_prompt = true;
                let after = t.split_once(':').map(|x| x.1.trim()).unwrap_or("");
                if !after.is_empty() {
                    prompt_lines.push(after.to_string());
                }
            }
        } else if !t.is_empty() {
            prompt_lines.push(t.to_string());
        }
    }
    let prompt_joined = prompt_lines.join(" ");
    let prompt = (!prompt_joined.is_empty()).then(|| prompt_joined);
    Some(ParsedScheduleFields { header, prompt })
}

fn parse_schedule_task_description(raw: &str) -> Option<(String, bool)> {
    let fields = parse_schedule_fields(raw)?;
    if let Some(ref prompt) = fields.prompt {
        let desc = truncate_one_line(prompt, 96);
        if !desc.is_empty() {
            return Some((desc, true));
        }
    }
    let fallback = fields.header.trim_end_matches(',').trim();
    if fallback.is_empty() || fallback == "Timer:" || fallback == "Cron:" {
        return Some(("Scheduled task".to_string(), false));
    }
    Some((fallback.to_string(), false))
}

fn candidate_matches_task_desc(a: Option<&str>, b: Option<&str>) -> bool {
    if summaries_compatible(a, b) {
        return true;
    }
    let (Some(sa), Some(sb)) = (
        a.map(str::trim).filter(|s| !s.is_empty()),
        b.map(str::trim).filter(|s| !s.is_empty()),
    ) else {
        return false;
    };
    if let (Some(fa), Some(fb)) = (parse_schedule_fields(sa), parse_schedule_fields(sb)) {
        if fa.header.eq_ignore_ascii_case(&fb.header) {
            return match (&fa.prompt, &fb.prompt) {
                (Some(pa), Some(pb)) => summaries_compatible(Some(pa), Some(pb)),
                _ => true,
            };
        }
    }
    if let Some(fb) = parse_schedule_fields(sb) {
        if let Some(ref pb) = fb.prompt {
            if summaries_compatible(Some(sa), Some(pb)) {
                return true;
            }
        }
    }
    if let Some(fa) = parse_schedule_fields(sa) {
        if let Some(ref pa) = fa.prompt {
            if summaries_compatible(Some(pa), Some(sb)) {
                return true;
            }
        }
    }
    false
}

fn unescape_outer_command(raw: &str) -> std::borrow::Cow<'_, str> {
    let trimmed = raw.trim();
    if !trimmed.starts_with("\\\"") {
        return std::borrow::Cow::Borrowed(trimmed);
    }
    let mut out = String::with_capacity(trimmed.len());
    let mut chars = trimmed.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.peek().copied() {
                Some('"') => {
                    chars.next();
                    out.push('"');
                    continue;
                }
                Some('\\') => {
                    chars.next();
                    out.push('\\');
                    continue;
                }
                _ => {}
            }
        }
        out.push(c);
    }
    std::borrow::Cow::Owned(out)
}

fn split_next_command_token(input: &str) -> Option<(String, &str, bool)> {
    let s = input.trim_start();
    if s.is_empty() {
        return None;
    }
    let first = s.chars().next()?;
    if matches!(first, '"' | '\'') {
        let mut buf = String::new();
        let mut iter = s[first.len_utf8()..].char_indices().peekable();
        let mut end_byte = None;
        while let Some((idx, ch)) = iter.next() {
            if first == '"' && ch == '\\' {
                if let Some(&(_, next_ch)) = iter.peek() {
                    if matches!(next_ch, '"' | '\\') {
                        iter.next();
                        buf.push(next_ch);
                        continue;
                    }
                }
            } else if first == '\'' && ch == '\'' {
                if let Some(&(_, '\'')) = iter.peek() {
                    iter.next();
                    buf.push('\'');
                    continue;
                }
            }
            if ch == first {
                end_byte = Some(first.len_utf8() + idx + ch.len_utf8());
                break;
            }
            buf.push(ch);
        }
        let close = end_byte?;
        let rest = s[close..].trim_start();
        return Some((buf, rest, true));
    }
    let end = s.find(char::is_whitespace).unwrap_or(s.len());
    Some((s[..end].to_string(), s[end..].trim_start(), false))
}

fn normalized_exe_stem(raw_exe: &str) -> String {
    let base = raw_exe.rsplit(['/', '\\']).next().unwrap_or(raw_exe);
    let mut exe = base.to_string();
    for ext in [".exe", ".cmd", ".bat", ".ps1"] {
        if exe.len() > ext.len() && exe[exe.len() - ext.len()..].eq_ignore_ascii_case(ext) {
            exe.truncate(exe.len() - ext.len());
            break;
        }
    }
    exe
}

fn extract_shell_payload(rest: &str) -> Option<String> {
    let r = rest.trim_start();
    if r.is_empty() {
        return None;
    }
    let mut payload = if r.starts_with(['"', '\'']) {
        let (inner, trailing, was_quoted) = split_next_command_token(r)?;
        if !was_quoted {
            return None;
        }
        if trailing.starts_with("&&")
            || trailing.starts_with("||")
            || trailing.starts_with(';')
            || trailing.starts_with('|')
        {
            return None;
        }
        inner
    } else {
        if r.starts_with('-') {
            return None;
        }
        r.to_string()
    };
    let t = payload.trim_start();
    if let Some(after_amp) = t.strip_prefix('&') {
        if after_amp.starts_with(char::is_whitespace) || after_amp.starts_with(['"', '\'']) {
            payload = after_amp.trim_start().to_string();
        }
    }
    let final_trimmed = payload.trim();
    (!final_trimmed.is_empty()).then(|| final_trimmed.to_string())
}

fn unwrap_shell_wrapper(cmd: &str) -> String {
    let mut current = cmd.trim().to_string();
    for _ in 0..3 {
        let Some((raw_exe, mut rest, _)) = split_next_command_token(&current) else {
            break;
        };
        let shell = normalized_exe_stem(&raw_exe).to_ascii_lowercase();
        let mut unwrapped: Option<String> = None;
        match shell.as_str() {
            "pwsh" | "powershell" => {
                while let Some((tok, next_rest, was_quoted)) = split_next_command_token(rest) {
                    if was_quoted {
                        break;
                    }
                    let lower = tok.to_ascii_lowercase();
                    if matches!(lower.as_str(), "-command" | "-c") {
                        unwrapped = extract_shell_payload(next_rest);
                        break;
                    }
                    if matches!(
                        lower.as_str(),
                        "-windowstyle"
                            | "-w"
                            | "-executionpolicy"
                            | "-ep"
                            | "-workingdirectory"
                            | "-wd"
                            | "-settingsfile"
                            | "-configurationname"
                            | "-config"
                            | "-inputformat"
                            | "-if"
                            | "-outputformat"
                            | "-of"
                    ) {
                        if let Some((_, after_val, _)) = split_next_command_token(next_rest) {
                            rest = after_val;
                            continue;
                        }
                        break;
                    }
                    if lower.starts_with('-')
                        && !matches!(
                            lower.as_str(),
                            "-file" | "-f" | "-encodedcommand" | "-e" | "-ec" | "-enc"
                        )
                    {
                        rest = next_rest;
                        continue;
                    }
                    break;
                }
            }
            "cmd" => {
                while let Some((tok, next_rest, was_quoted)) = split_next_command_token(rest) {
                    if was_quoted {
                        break;
                    }
                    let lower = tok.to_ascii_lowercase();
                    if matches!(lower.as_str(), "/c" | "/k") {
                        unwrapped = extract_shell_payload(next_rest);
                        break;
                    }
                    if lower.starts_with('/') {
                        rest = next_rest;
                        continue;
                    }
                    break;
                }
            }
            "bash" | "sh" | "zsh" => {
                while let Some((tok, next_rest, was_quoted)) = split_next_command_token(rest) {
                    if was_quoted {
                        break;
                    }
                    if tok == "-o" {
                        if let Some((_, after_val, _)) = split_next_command_token(next_rest) {
                            rest = after_val;
                            continue;
                        }
                        break;
                    }
                    if tok.starts_with('-')
                        && tok.len() >= 2
                        && tok[1..]
                            .bytes()
                            .all(|b| matches!(b, b'c' | b'e' | b'i' | b'l' | b'u' | b'x'))
                        && tok.ends_with('c')
                    {
                        unwrapped = extract_shell_payload(next_rest);
                        break;
                    }
                    if tok.starts_with('-') && !tok.starts_with("--") {
                        rest = next_rest;
                        continue;
                    }
                    break;
                }
            }
            _ => break,
        }
        let Some(next) = unwrapped else {
            break;
        };
        current = next;
    }
    current
}

pub(super) fn summarize_bare_command(raw: &str) -> String {
    let unescaped = unescape_outer_command(raw);
    let working = if unescaped.starts_with("@'") || unescaped.starts_with("@\"") {
        unescaped.into_owned()
    } else {
        unwrap_shell_wrapper(&unescaped)
    };
    let non_empty: Vec<&str> = working
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if non_empty.is_empty() {
        return String::new();
    }
    if non_empty.len() == 1 && non_empty[0].chars().count() <= 48 {
        return non_empty[0].to_string();
    }

    let mut target_line = non_empty[0];
    if target_line.starts_with("@'") || target_line.starts_with("@\"") {
        if let Some(piped) = non_empty
            .iter()
            .find_map(|line| {
                let rest = line
                    .strip_prefix("'@")
                    .or_else(|| line.strip_prefix("\"@"))?
                    .trim_start();
                rest.strip_prefix('|').map(str::trim).filter(|s| !s.is_empty())
            })
        {
            target_line = piped;
        } else if let Some(next_line) = non_empty
            .iter()
            .copied()
            .find(|l| !l.starts_with("@'") && !l.starts_with("@\"") && *l != "'@" && *l != "\"@")
        {
            target_line = next_line;
        }
    }

    if let Some(short) = compact_command_head(target_line) {
        return short;
    }
    truncate_chars(target_line, 48)
}

fn compact_command_head(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let (raw_exe, mut rest, _) = split_next_command_token(trimmed)?;
    let exe = normalized_exe_stem(&raw_exe);
    if exe.is_empty() || exe.chars().count() > 32 {
        return None;
    }

    let mut parts = vec![exe];
    let mut skip_next = false;
    while !rest.is_empty() && parts.len() < 3 {
        if rest.starts_with([';', '|', '&', '>', '<', '$', '(']) {
            break;
        }
        if rest.starts_with(['"', '\'']) {
            let Some((quoted, next_rest, true)) = split_next_command_token(rest) else {
                break;
            };
            rest = next_rest;
            if skip_next {
                skip_next = false;
                continue;
            }
            let q_trimmed = quoted.trim();
            if q_trimmed.is_empty() || q_trimmed.contains('\n') {
                break;
            }
            if q_trimmed.contains('/') || q_trimmed.contains('\\') {
                let base = q_trimmed
                    .trim_end_matches(['/', '\\'])
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(q_trimmed);
                if !base.is_empty() {
                    parts.push(truncate_chars(base, 24));
                }
            } else {
                parts.push(truncate_chars(q_trimmed, 24));
            }
            continue;
        }
        let mut split = rest.splitn(2, char::is_whitespace);
        let tok = split.next().unwrap_or("");
        rest = split.next().unwrap_or("").trim_start();
        if tok.is_empty() {
            break;
        }
        if skip_next {
            skip_next = false;
            continue;
        }
        if tok.contains(';') || tok.contains('|') || tok.contains('&') {
            let head = tok.split([';', '|', '&']).next().unwrap_or("");
            if !head.is_empty() {
                parts.push(truncate_chars(head, 24));
            }
            break;
        }
        if matches!(tok, "--prefix" | "-C" | "--cwd" | "--manifest-path" | "--dir") {
            skip_next = true;
            continue;
        }
        if matches!(tok, "-c" | "-e")
            || tok.eq_ignore_ascii_case("-Command")
            || tok.eq_ignore_ascii_case("-EncodedCommand")
            || tok.eq_ignore_ascii_case("-File")
        {
            parts.push(tok.to_string());
            break;
        }
        if tok.starts_with('-') && tok.contains('=') {
            continue;
        }
        parts.push(truncate_chars(tok, 24));
    }
    Some(parts.join(" "))
}

pub(super) fn extract_owned_bg_task_id(content: &str, session_id: &str) -> Option<(String, String)> {
    const MARKER: &str = "Tool is running as a background task with task id:";
    let expected_sid = session_id.trim();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("Created At: ") {
            continue;
        }
        if trimmed.starts_with("Completed At: ") {
            return None;
        }
        let rest = trimmed.strip_prefix(MARKER)?;
        let raw_id = rest.trim();
        if raw_id.is_empty()
            || raw_id.chars().any(|c| {
                c.is_whitespace()
                    || matches!(c, '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '`')
            })
        {
            return None;
        }
        if let Some((owner_sid, short_id)) = raw_id.split_once('/') {
            if !expected_sid.is_empty() && owner_sid != expected_sid {
                return None;
            }
            if !is_safe_id_token(owner_sid) || !is_safe_id_token(short_id) {
                return None;
            }
            return Some((raw_id.to_string(), short_id.to_string()));
        }
        if !is_safe_id_token(raw_id) {
            return None;
        }
        return Some((raw_id.to_string(), raw_id.to_string()));
    }
    None
}

pub(super) fn is_global_tasks_stopped_notice(content: &str, sender: Option<&str>) -> bool {
    if sender.is_some_and(|s| !s.eq_ignore_ascii_case("system")) {
        return false;
    }
    let lower = content.to_ascii_lowercase();
    lower.contains("all your subagents and background tasks have been stopped")
        || (lower.contains("background tasks")
            && lower.contains("have been stopped")
            && (lower.contains("server restart") || lower.contains("all your")))
}

fn kill_output_matches(target: &KillTarget, content: &str) -> bool {
    let lower = content.to_ascii_lowercase();
    match target {
        KillTarget::AllSubagents => {
            lower.contains("subagent")
                || lower.contains("killed")
                || lower.contains("stopped")
                || lower.contains("terminated")
        }
        KillTarget::TaskIds(ids) => {
            lower.contains("cancelled")
                || lower.contains("canceled")
                || lower.contains("killed")
                || ids
                    .iter()
                    .any(|id| content.contains(id.trim()) || content.contains(&short_task_id(id)))
        }
    }
}

pub(super) fn arg_str(args: Option<&Value>, keys: &[&str]) -> Option<String> {
    let obj = args?.as_object()?;
    for key in keys {
        if let Some(val) = obj.get(*key).and_then(Value::as_str) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

pub(super) fn arg_str_vec(args: Option<&Value>, keys: &[&str]) -> Vec<String> {
    let Some(obj) = args.and_then(Value::as_object) else {
        return Vec::new();
    };
    for key in keys {
        let Some(val) = obj.get(*key) else {
            continue;
        };
        let items: Option<Vec<Value>> = if let Some(arr) = val.as_array() {
            Some(arr.clone())
        } else if let Some(s) = val.as_str() {
            serde_json::from_str::<Value>(s.trim())
                .ok()
                .and_then(|v| v.as_array().cloned())
        } else {
            None
        };
        if let Some(arr) = items {
            let out: Vec<String> = arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            if !out.is_empty() {
                return out;
            }
        }
    }
    Vec::new()
}

pub(super) fn arg_bool(args: Option<&Value>, keys: &[&str]) -> Option<bool> {
    let obj = args?.as_object()?;
    for key in keys {
        if let Some(val) = obj.get(*key) {
            if let Some(b) = val.as_bool() {
                return Some(b);
            }
            if let Some(s) = val.as_str() {
                if s.eq_ignore_ascii_case("true") {
                    return Some(true);
                }
                if s.eq_ignore_ascii_case("false") {
                    return Some(false);
                }
            }
        }
    }
    None
}

fn arg_u64(args: Option<&Value>, keys: &[&str]) -> Option<u64> {
    let obj = args?.as_object()?;
    for key in keys {
        if let Some(val) = obj.get(*key) {
            if let Some(n) = val.as_u64() {
                return Some(n);
            }
            if let Some(s) = val.as_str().and_then(|s| s.trim().parse::<u64>().ok()) {
                return Some(s);
            }
        }
    }
    None
}

pub(super) fn truncate_one_line(raw: &str, max_chars: usize) -> String {
    let first = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    truncate_chars(first, max_chars)
}

pub(super) fn truncate_chars(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn short_task_id(raw_id: &str) -> String {
    raw_id
        .trim()
        .rsplit('/')
        .next()
        .unwrap_or(raw_id.trim())
        .to_string()
}

fn resolve_confined_task_log(brain_dir: &Path, short_id: &str) -> PathBuf {
    brain_dir
        .join(".system_generated")
        .join("tasks")
        .join(format!("{short_id}.log"))
}

fn extract_value_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(extract_value_text)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(map) => {
            if let Some(text) = map.get("text").and_then(Value::as_str) {
                return text.to_string();
            }
            for key in ["output", "rawOutput", "content"] {
                if let Some(field) = map.get(key) {
                    let inner = extract_value_text(field);
                    if !inner.is_empty() {
                        return inner;
                    }
                }
            }
            serde_json::to_string(value).unwrap_or_default()
        }
        other => other.to_string(),
    }
}

pub(super) fn has_subagent_creation_receipt(content: &str) -> bool {
    let trimmed = content.trim();
    if trimmed.starts_with('{')
        && (trimmed.contains("\"conversationId\"") || trimmed.contains("\"conversation_id\""))
    {
        return true;
    }
    trimmed.lines().any(|line| {
        let l = line.trim();
        l.eq_ignore_ascii_case("Created the following subagent:")
            || l.starts_with("Created the following subagent:")
    })
}

fn conversation_id_from_value(val: &Value) -> Option<String> {
    val.get("conversationId")
        .or_else(|| val.get("conversation_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| is_safe_id_token(s))
        .map(str::to_string)
}

pub(super) fn extract_subagent_conversation_id(
    output: Option<&Value>,
    out_text: &str,
) -> Option<String> {
    if let Some(val) = output {
        if let Some(id) = conversation_id_from_value(val) {
            return Some(id);
        }
    }
    if let Ok(parsed) = serde_json::from_str::<Value>(out_text.trim()) {
        if let Some(id) = conversation_id_from_value(&parsed) {
            return Some(id);
        }
    }
    // AGY CLI wraps the JSON block with header/footer prose, e.g.:
    // `Created the following subagent:\n{\n  "conversationId":  "50c3a3ef-..."\n}`
    let mut search_from = 0;
    while let Some(rel) = out_text[search_from..].find('{') {
        let start = search_from + rel;
        let mut de = serde_json::Deserializer::from_str(&out_text[start..]).into_iter::<Value>();
        if let Some(Ok(val)) = de.next() {
            if let Some(id) = conversation_id_from_value(&val) {
                return Some(id);
            }
        }
        search_from = start + 1;
    }
    for prefix in [
        "\"conversationId\":",
        "\"conversation_id\":",
        "conversationId:",
        "conversationId=",
        "conversation_id:",
        "conversation_id=",
    ] {
        if let Some(tok) = extract_after_prefix(out_text, prefix) {
            let clean = tok.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | '.' | '}'));
            if is_safe_id_token(clean) {
                return Some(clean.to_string());
            }
        }
    }
    None
}

fn extract_after_prefix(text: &str, prefix: &str) -> Option<String> {
    let (_, rest) = text.split_once(prefix)?;
    let token = rest
        .trim_start()
        .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\''))
        .find(|s| !s.is_empty())?;
    Some(token.to_string())
}

pub(super) fn extract_token_after(text: &str, key: &str) -> Option<String> {
    let (_, rest) = text.split_once(key)?;
    let token = rest
        .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '>' | ']'))
        .next()?
        .trim();
    (!token.is_empty()).then(|| token.to_string())
}

pub(super) fn extract_quoted_after(text: &str, prefix: &str) -> Option<String> {
    let (_, rest) = text.split_once(prefix)?;
    let (inside, _) = rest.split_once('"')?;
    let trimmed = inside.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn extract_task_description_block(content: &str) -> Option<String> {
    let (_, rest) = content.split_once("Task Description:")?;
    let mut kept = Vec::new();
    for (idx, line) in rest.lines().enumerate() {
        let trimmed_start = line.trim_start();
        if idx > 0
            && (trimmed_start.starts_with("Task logs are available at:")
                || trimmed_start.starts_with("YOU MUST TAKE ONE OF")
                || trimmed_start.starts_with("Completed At:")
                || trimmed_start.starts_with("</SYSTEM_MESSAGE>")
                || trimmed_start.starts_with("<SYSTEM_MESSAGE>"))
        {
            break;
        }
        kept.push(line.trim_end_matches('\r'));
    }
    let body = kept.join("\n");
    let trimmed = body.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn classify_system_message_status(content: &str, task: &TrackedTask) -> Option<&'static str> {
    let mut notice = content.trim();
    const SYSTEM_PREAMBLE: &str = "The following is a <SYSTEM_MESSAGE> not actually sent by the user. It is provided by the system as important information to pay attention to.";
    notice = notice.strip_prefix(SYSTEM_PREAMBLE).unwrap_or(notice).trim_start();
    let matches_notice_id = |id: &str| {
        task.matches_id(id)
            && (!id.contains('/') || !task.raw_id.contains('/') || id == task.raw_id)
    };
    if notice.starts_with("<SYSTEM_MESSAGE") {
        let (header, body) = notice.split_once('>')?;
        if let Some(sender) = extract_token_after(header, "sender=") {
            if !matches_notice_id(&sender) {
                return None;
            }
        }
        notice = body.trim();
    }
    notice = notice.strip_suffix("</SYSTEM_MESSAGE>").unwrap_or(notice).trim();
    if notice.starts_with("[Message] ") {
        let (metadata, body) = notice.split_once(" content=")?;
        let sender = extract_token_after(metadata, "sender=")?;
        if !matches_notice_id(&sender) {
            return None;
        }
        notice = body.trim_start();
    }
    let (status_line, result_line) = if let Some(rest) = notice.strip_prefix("Task id \"") {
        let (id, rest) = rest.split_once('"')?;
        if !matches_notice_id(id) {
            return None;
        }
        let mut lines = rest.trim().lines();
        (lines.next().unwrap_or(""), lines.next().unwrap_or("").trim())
    } else {
        // Older command/agent notices have no task header; retain their
        // existing free-form status handling.
        (notice, "")
    };
    // For structured task notices, only the header and immediate result prefix
    // carry status. Later output can quote failures from other tasks.
    let lower = status_line.to_ascii_lowercase();
    if lower.starts_with("failed with result:")
        || lower.starts_with("failed with error")
        || (lower.starts_with("finished with result:")
            && result_line.starts_with("Encountered error in tool execution:"))
    {
        return Some("failed");
    }
    let exit_status = if lower.starts_with("finished with result:") {
        result_line
    } else {
        status_line
    };
    if let Some(code) = extract_exit_code(exit_status) {
        return Some(if code == 0 { "completed" } else { "failed" });
    }
    if lower.contains("was killed")
        || lower.contains("task killed")
        || lower.contains("cancelled")
        || lower.contains("canceled")
        || lower.contains("terminated by user")
    {
        return Some("stopped");
    }
    if lower.contains("failed with error") || lower.contains("timed out") {
        return Some("failed");
    }
    if task.ambient && task.kind == "monitor" {
        // Standing daemon cron jobs stay running across individual trigger ticks.
        return None;
    }
    Some("completed")
}

fn extract_exit_code(content: &str) -> Option<i32> {
    for marker in [
        "Command exited with code ",
        "exited with code ",
        "exited with status ",
        "Exit code: ",
    ] {
        if let Some((_, rest)) = content.split_once(marker) {
            let digits: String = rest
                .trim_start()
                .chars()
                .take_while(|c| *c == '-' || c.is_ascii_digit())
                .collect();
            if let Ok(code) = digits.parse::<i32>() {
                return Some(code);
            }
        }
    }
    None
}

pub(super) fn read_new_jsonl_lines(path: &Path, offset: &mut u64) -> Vec<String> {
    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    let Ok(meta) = file.metadata() else {
        return Vec::new();
    };
    let len = meta.len();
    if len < *offset {
        *offset = 0;
    }
    if len == *offset {
        return Vec::new();
    }
    if file.seek(SeekFrom::Start(*offset)).is_err() {
        return Vec::new();
    }
    let to_read = (len - *offset).min(2 * 1024 * 1024) as usize;
    let mut buf = vec![0u8; to_read];
    let Ok(n) = file.read(&mut buf) else {
        return Vec::new();
    };
    buf.truncate(n);
    let Some(last_nl) = buf.iter().rposition(|&b| b == b'\n') else {
        // Wait until the writer finishes the line.
        return Vec::new();
    };
    *offset += (last_nl + 1) as u64;
    let slice = &buf[..=last_nl];
    String::from_utf8_lossy(slice)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

fn strip_ansi_codes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
                continue;
            }
        }
        if ch != '\r' {
            out.push(ch);
        }
    }
    out
}

fn read_clean_log_tail(path: &Path, file_len: u64) -> Option<String> {
    if file_len == 0 {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let start = file_len.saturating_sub(MAX_TASK_LOG_TAIL_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::with_capacity((file_len - start) as usize);
    file.take(MAX_TASK_LOG_TAIL_BYTES).read_to_end(&mut buf).ok()?;
    let decoded = String::from_utf8_lossy(&buf);
    let clean = strip_ansi_codes(&decoded);
    let mut lines: Vec<&str> = clean.lines().collect();
    if start > 0 && !lines.is_empty() {
        // Drop partial leading line when seeking into the middle of the file.
        lines.remove(0);
    }
    let filtered: Vec<&str> = lines
        .into_iter()
        .map(str::trim_end)
        .filter(|l| {
            let t = l.trim();
            !t.is_empty()
                && !t.starts_with("Created At: ")
                && !t.starts_with("Completed At: ")
                && !t.starts_with("Showing lines ")
        })
        .collect();
    if filtered.is_empty() {
        return None;
    }
    let tail_start = filtered.len().saturating_sub(MAX_PROGRESS_LINES);
    let joined = filtered[tail_start..].join("\n");
    Some(truncate_chars(&joined, MAX_PROGRESS_CHARS))
}

fn is_swarm_board_wakeup_notice(content: &str) -> bool {
    content.contains("[swarm] new board message #")
        || content.contains("[board] the latest message is #")
}

fn format_swarm_progress(snap: &crate::swarm::SwarmSnapshot) -> String {
    let mut lines: Vec<String> = Vec::new();
    let header = if snap.summary.active_workers > 0 {
        format!(
            "Swarm · {} 运行中 / {} 待命 · {} 条留言",
            snap.summary.active_workers, snap.summary.waiting_workers, snap.summary.post_count
        )
    } else if snap.summary.is_done {
        format!(
            "Swarm · 已完成 ({}/{}) · {} 条留言",
            snap.summary.completed_tasks, snap.summary.total_tasks, snap.summary.post_count
        )
    } else {
        format!(
            "Swarm · {} 待命 · {} 条留言",
            snap.summary.waiting_workers, snap.summary.post_count
        )
    };
    lines.push(header);

    for member in snap.members.iter().filter(|m| m.role != "coordinator") {
        if lines.len() >= MAX_PROGRESS_LINES.saturating_sub(2) {
            break;
        }
        let glyph = match member.state.as_str() {
            "working" => "●",
            "killed" | "stopped" => "■",
            _ if member.is_done => "✓",
            _ => "·",
        };
        let detail = if member.state == "working" {
            member
                .current_action
                .as_deref()
                .or(member.task_summary.as_deref())
                .unwrap_or("执行中")
        } else if member.is_done {
            "已完成"
        } else if member.state == "killed" {
            "已结束"
        } else if member.state == "stopped" {
            "已停止"
        } else {
            "待命"
        };
        let steps = if member.step_count > 0 {
            format!(" ({} 步)", member.step_count)
        } else {
            String::new()
        };
        lines.push(format!(
            "{glyph} {} — {}{steps}",
            truncate_one_line(&member.name, 24),
            truncate_one_line(detail, 44),
        ));
    }

    if let (Some(agent), Some(preview)) = (&snap.summary.latest_agent, &snap.summary.latest_preview)
    {
        if snap.summary.latest_seq > 0 && lines.len() < MAX_PROGRESS_LINES {
            lines.push(format!(
                "最新 #{} ({}): {}",
                snap.summary.latest_seq,
                truncate_one_line(agent, 20),
                truncate_one_line(preview, 64)
            ));
        }
    }

    truncate_chars(&lines.join("\n"), MAX_PROGRESS_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workflow_system_message_status_uses_own_terminal_notice() {
        let task = TrackedTask {
            id: "task-2".to_string(), raw_id: "session/task-2".to_string(),
            kind: "workflow".to_string(), description: String::new(),
            has_explicit_label: false, status: "running".to_string(),
            tool_use_id: None, summary: None, progress: None, ambient: false,
            log_path: None, last_log_len: None, subagent: None, started_at: 0, last_progress_at: 0,
        };
        for (body, expected) in [
            ("failed with result:\nEncountered error in tool execution: workflow execution failed (line 13): RuntimeError: boom", "failed"),
            ("failed with result:\n", "failed"),
            ("failed with error: boom", "failed"),
            ("timed out", "failed"),
            ("was cancelled", "stopped"),
            ("was killed", "stopped"),
            ("finished with result:\nnull", "completed"),
            ("finished with result:\nCommand exited with code 0.", "completed"),
            ("finished with result:\nCommand exited with code 1.", "failed"),
            ("finished with result:\nEncountered error in tool execution: boom", "failed"),
            ("finished with result:\nExample: failed with error; timed out; cancelled", "completed"),
            ("finished with result:\nTask id \"other/task-9\" failed with result:\nEncountered error in tool execution: boom", "completed"),
            ("finished with result:\nOutput:\nEncountered error in tool execution: quoted example\nCommand exited with code 1.", "completed"),
        ] {
            let notice = format!("<SYSTEM_MESSAGE sender=session/task-2>\nTask id \"session/task-2\" {body}\n</SYSTEM_MESSAGE>");
            assert_eq!(classify_system_message_status(&notice, &task), Some(expected), "{body}");
        }
        assert_eq!(classify_system_message_status("Task id \"other/task-9\" failed with result:\nboom", &task), None);
        assert_eq!(classify_system_message_status("<SYSTEM_MESSAGE sender=session/task-2>failed with error</SYSTEM_MESSAGE>", &task), Some("failed"));
        let full_notice = |sender: &str, task_id: &str, result: &str| format!(
            "The following is a <SYSTEM_MESSAGE> not actually sent by the user. It is provided by the system as important information to pay attention to.\n\n<SYSTEM_MESSAGE>\n[Message] timestamp=2026-11-14T12:58:46Z sender={sender} priority=MESSAGE_PRIORITY_HIGH content=Task id \"{task_id}\" {result}\n</SYSTEM_MESSAGE>"
        );
        let failure = "failed with result:\nEncountered error in tool execution: workflow execution failed (line 13): RuntimeError: WF_EXPECTED_BRANCH_FAILURE_159\nTraceback...";
        let replay_id = "15f141cd-2a1f-46a1-bda8-2b851393be37/task-2";
        let replay_task = TrackedTask { raw_id: replay_id.to_string(), ..task.clone() };
        assert_eq!(classify_system_message_status(&full_notice(replay_id, replay_id, failure), &replay_task), Some("failed"));
        assert_eq!(classify_system_message_status(&full_notice("session/task-2", "session/task-2", failure), &task), Some("failed"));
        assert_eq!(classify_system_message_status(&full_notice("other/task-2", "session/task-2", failure), &task), None);
        assert_eq!(classify_system_message_status(&full_notice("session/task-2", "other/task-2", failure), &task), None);
        assert_eq!(classify_system_message_status(&full_notice("session/task-2", "session/task-2", "was cancelled"), &task), Some("stopped"));
        let quoted_failure = format!("finished with result:\nExample notification:\n{}", full_notice("other/task-9", "other/task-9", failure));
        assert_eq!(classify_system_message_status(&full_notice("session/task-2", "session/task-2", &quoted_failure), &task), Some("completed"));
        let monitor = TrackedTask { ambient: true, kind: "monitor".to_string(), ..task };
        assert_eq!(classify_system_message_status("Task id \"session/task-2\" finished with result:\nnull", &monitor), None);
    }

    #[test]
    fn elicitation_maps_declared_choices_write_ins_and_cancel() {
        let (questions, fields) = parse_elicitation_form(&json!({
            "mode":"form", "requestedSchema": {"properties": {
                "q0": {"type":"string", "title":"Strategy", "oneOf":[
                    {"const":"unified", "title":"(Recommended) Unified"},
                    {"const":"__other__", "title":"Other"}
                ]},
                "q0_other":{"type":"string"},
                "q1":{"type":"array", "title":"Targets", "items":{"enum":["rust","ts"]}}
            }}
        })).unwrap();
        assert_eq!(questions[0]["allowOther"], true);
        assert_eq!(questions[0]["options"].as_array().unwrap().len(), 1);
        let context = json!({"rpcId":27,"fields":fields});
        let selected = answer_frame(&context, Some(&json!({"Strategy":"Unified","Targets":["rust"]}))).unwrap();
        assert_eq!(selected["result"]["content"], json!({"q0":"unified","q1":["rust"]}));
        let custom = answer_frame(&context, Some(&json!({"Strategy":"My plan","Targets":["rust","ts"]}))).unwrap();
        assert_eq!(custom["result"]["content"], json!({"q0":"__other__","q0_other":"My plan","q1":["rust","ts"]}));
        assert_eq!(answer_frame(&context, None).unwrap()["result"], json!({"action":"cancel"}));
        assert!(answer_frame(&context, Some(&json!({"Strategy":"Unified","Targets":["unknown"]}))).is_err());
    }

    #[test]
    fn transcript_tail_keeps_incomplete_utf8_json_until_newline() {
        let root = std::env::temp_dir().join(format!("agy-transcript-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("transcript.jsonl");
        let row = format!("{}\n", json!({"content":"完成🙂"}));
        let split = row.find('🙂').unwrap() + 2;
        std::fs::write(&path, &row.as_bytes()[..split]).unwrap();
        let mut offset = 0;
        assert!(read_new_jsonl_lines(&path, &mut offset).is_empty());
        assert_eq!(offset, 0);
        std::fs::write(&path, &row).unwrap();
        assert_eq!(read_new_jsonl_lines(&path, &mut offset), vec![row.trim()]);
        assert!(read_new_jsonl_lines(&path, &mut offset).is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn tracks_live_swarm_board_wakeup_and_settles_on_done() {
        let app_home = std::env::temp_dir().join(format!(
            "agy-swarm-tracker-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let sid = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
        let worker_id = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
        let swarm_dir = app_home
            .join("brain")
            .join(sid)
            .join(".system_generated")
            .join("swarm");
        std::fs::create_dir_all(&swarm_dir).unwrap();
        std::fs::write(
            swarm_dir.join("members.json"),
            format!(
                r#"{{
                  "title": "Audit Memory",
                  "members": {{
                    "coordinator": {{"conversation_id":"{sid}","role":"coordinator","phase":"RUNNING","wake_mode":"mentions","killed":false}},
                    "auditor": {{"conversation_id":"{worker_id}","role":"worker","phase":"RUNNING","wake_mode":"working","killed":false}}
                  }}
                }}"#
            ),
        )
        .unwrap();
        std::fs::write(
            swarm_dir.join("board.jsonl"),
            r#"{"seq":1,"agent":"coordinator","text":"@auditor audit store","time":"2026-11-25 07:15:34","kind":"brief"}"#,
        )
        .unwrap();

        let profile = WorkerProfileKey {
            bin: "agy".to_string(),
            workspace: String::new(),
            workspace_mcp_fingerprint: None,
            has_host_chat: false,
            self_update_only: false,
            allows_self_update: false,
            leader_child: false,
            completion_owner: false,
            env_pairs: vec![(
                "ANTIGRAVITY_APP_DATA_DIR".to_string(),
                app_home.to_string_lossy().into_owned(),
            )],
        };
        let mut tracker = AgyAcpTaskTracker::new(&profile, sid, Some(0));
        tracker.refresh_swarm_state(false);
        assert!(tracker.has_running_non_ambient());
        assert_eq!(tracker.tasks.len(), 1);
        assert_eq!(tracker.tasks[0].kind, "swarm");
        assert_eq!(tracker.tasks[0].description, "Audit Memory");
        assert_eq!(tracker.tasks[0].status, "running");
        let progress = tracker.last_task_progress();
        assert_ne!(progress, 0);
        tracker.swarm_last_poll_at = Some(Instant::now() - SWARM_LIVE_REFRESH_INTERVAL);
        tracker.refresh_swarm_state(false);
        assert_eq!(tracker.last_task_progress(), progress);

        // Board wakeup notice sets pending_wakeup so wait loop arms native continuation.
        tracker.process_system_message(
            "<SYSTEM_MESSAGE>\n[Message] timestamp=2026-11-24T23:28:06Z sender=system priority=MESSAGE_PRIORITY_HIGH content=[swarm] new board message #2\n</SYSTEM_MESSAGE>",
        );
        assert!(tracker.has_pending_wakeup());

        // Worker parks and coordinator posts [done] -> settles cleanly to completed.
        std::fs::write(
            swarm_dir.join("members.json"),
            format!(
                r#"{{
                  "title": "Audit Memory",
                  "members": {{
                    "coordinator": {{"conversation_id":"{sid}","role":"coordinator","phase":"RUNNING","wake_mode":"mentions","killed":false}},
                    "auditor": {{"conversation_id":"{worker_id}","role":"worker","phase":"RUNNING","wake_mode":"mentions","killed":false}}
                  }}
                }}"#
            ),
        )
        .unwrap();
        std::fs::write(
            swarm_dir.join("board.jsonl"),
            "{\"seq\":1,\"agent\":\"coordinator\",\"text\":\"@auditor audit store\",\"time\":\"2026-11-25 07:15:34\",\"kind\":\"brief\"}\n\
             {\"seq\":2,\"agent\":\"auditor\",\"text\":\"@coordinator [done] All audited\",\"time\":\"2026-11-25 07:20:00\"}\n\
             {\"seq\":3,\"agent\":\"coordinator\",\"text\":\"[done] Audit complete\",\"time\":\"2026-11-25 07:20:10\"}\n",
        )
        .unwrap();
        tracker.swarm_last_signature = None;
        tracker.refresh_swarm_state(true);
        assert!(!tracker.has_running_non_ambient());
        assert_eq!(tracker.tasks[0].status, "completed");

        let _ = std::fs::remove_dir_all(&app_home);
    }
}
