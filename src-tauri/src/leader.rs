//! Durable local chat delegation. Transcript cache rows are deliberately not
//! the ownership ledger: history scanning may replace or remove those rows.

use crate::db::Db;
use crate::event_sink::Emit;
use parking_lot::Mutex;
use rmcp::schemars;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tauri::Manager;
use tokio::sync::Notify;

const CHANGED: &str = "task://changed";
const MAX_DIRECT_BRANCHES: usize = 128;
const MAX_DELEGATION_DEPTH: usize = 6;
const MAX_QUEUED_SENDS: usize = 4;
const MAX_RESULT_CHARS: usize = 65_536;
const MAX_INPUT_CHARS: usize = 130_000;
const MAX_TOOL_RESPONSE_BYTES: usize = 768 * 1024;
const IDLE_ADVISORY_MS: i64 = 300_000;
const RETIRE_TIMEOUT: Duration = Duration::from_secs(20);
static MANAGER: OnceLock<Arc<LeaderManager>> = OnceLock::new();
static APP_HANDLE: OnceLock<tauri::AppHandle> = OnceLock::new();
mod archive;
pub(crate) mod task_lifecycle;
mod branch_delete;
mod collaboration_dispatch;
pub(crate) use collaboration_dispatch::launch_reviewed_dispatch;
mod cost_approval;
mod attachments;
mod delegation;
mod delegation_storage;
pub(crate) mod parent_wakeup;
pub(crate) mod model_policy;
mod worker_handoff;
pub(crate) mod return_budget;
pub(crate) use return_budget::{budget_chat_return, budget_managed_question, budget_managed_question_exact};
pub(crate) use return_budget::prepare_handoff_summary;
pub use cost_approval::TaskCostApproval;
pub use attachments::TaskImage;
pub use delegation::TaskDelegation;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LeaderIdentity {
    pub engine: String,
    pub session_id: String,
    pub workspace_path: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeaderBranch {
    pub id: String,
    pub parent_engine: String,
    pub parent_session_id: String,
    /// Exact native main session source. Legacy records used the collaboration session cwd for both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_workspace_path: Option<String>,
    /// Collaboration session execution cwd; never rewrite this when resuming an existing chat.
    pub workspace_path: String,
    pub engine: String,
    pub session_id: Option<String>,
    pub title: String,
    pub task: String,
    /// Immutable host-owned copies of the latest assignment's image files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<TaskImage>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Explicit handoff route; absent on legacy branches which use the current channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    pub run_id: Option<String>,
    pub state: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub last_activity_at: i64,
    pub deadline_at: i64,
    pub expired: bool,
    pub result: String,
    pub result_truncated: bool,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_approval: Option<TaskCostApproval>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegation: Option<TaskDelegation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_to: Option<TaskHandoffLink>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_from: Option<TaskHandoffLink>,
    /// Durable follow-up task_send queue awaiting the collaboration session's current turn to finish.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queued_sends: Vec<QueuedTaskSend>,
    /// Live snapshot projection of pending collaboration session questions/approvals.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_questions: Vec<PendingChildQuestion>,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SendDeliveryMode {
    RejectIfBusy,
    Queue,
    Steer,
    Auto,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct QueuedTaskSend {
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_branch_id: Option<String>,
    pub message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<TaskImage>,
    pub permission: String,
    pub arguments_fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_mode: Option<SendDeliveryMode>,
    pub enqueued_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PendingChildQuestion {
    pub request_id: String,
    pub questions: Value,
    pub asked_at: i64,
    pub is_approval: bool,
}

/// Host-authored durable relationship; never supplied by an agent or worker.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskHandoffLink {
    pub branch_id: String,
    pub request_id: String,
    pub operation_id: String,
    pub payload_fingerprint: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeaderSnapshot {
    pub leaders: Vec<LeaderIdentity>,
    pub branches: Vec<LeaderBranch>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub branch_permissions: HashMap<String, String>,
    pub archived_groups: Vec<LeaderArchivedGroup>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub return_budgets: HashMap<String, Value>,
}

/// The group the cleanup dialog displayed before requesting whole-group archive.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GroupCleanupExpectation {
    pub branch_ids: Vec<String>,
    pub members: Vec<LeaderIdentity>,
    pub last_activity_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LeaderArchivedGroup {
    pub root: LeaderIdentity,
    pub title: String,
    pub archived_at: i64,
    pub members: Vec<LeaderIdentity>,
    pub branch_ids: Vec<String>,
    #[serde(default)]
    pub deletion_started: bool,
}

/// This identity must come from host_chat's authenticated run, never tool input.
#[derive(Clone, Debug)]
pub struct Caller {
    pub run_id: String,
    pub engine: String,
    pub session_id: String,
    pub workspace_path: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpawnArgs {
    /// Optional registered local execution workspace that is available and unarchived.
    /// All supported engines may dispatch across projects and member roles without
    /// a separate workspace grant. Omit to inherit cwd.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_path: Option<String>,
    /// Idempotency key you choose (1-128 characters). Reuse it only to retry this exact call.
    pub request_id: String,
    /// "claude", "codex", "agy" or "cursor".
    pub engine: String,
    /// Short label for the collaboration session in the sidebar.
    pub title: String,
    /// Everything the collaboration session receives: it cannot see this conversation, so include the goal,
    /// relevant paths and facts, constraints, and what its final reply should report.
    pub task: String,
    /// Optional image file references, relative to the main session's workspace or
    /// inside the host's pasted-images sandbox. Up to eight; copied durably.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    /// Optional exact model ID. Omit to use the host's default for this engine.
    pub model: Option<String>,
    /// Reasoning effort such as low, medium, high, xhigh or max. Omit to use the user's default.
    pub effort: Option<String>,
    /// Seconds until the branch is flagged for inspection (60-86400).
    /// Default: Claude Code 3600 (60 minutes), Codex/AGY/Cursor 1800 (30 minutes), by collaboration session engine.
    /// Expiry only prompts inspection; it never stops, retries, deletes or compresses the collaboration session.
    pub ttl_seconds: Option<u64>,
    /// Optional Codex service tier ("default", "priority", or "ultrafast").
    /// Codex collaboration sessions default to "default" unless explicitly set;
    /// "ultrafast" requires the native Codex channel and a supporting model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SendArgs {
    pub branch_id: String,
    pub request_id: String,
    pub message: String,
    /// Optional image files; captured with this exact assignment and retained
    /// through human cost review, restart and Handoff. Omit for text only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    /// How to handle an active collaboration session: "queue" (default), "steer" (live codex/claude turn), "auto" (steer if live & supported else queue), or "reject_if_busy".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_mode: Option<SendDeliveryMode>,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnswerQuestionArgs {
    pub branch_id: String,
    pub question_request_id: String,
    /// Map of question text to chosen option label (or array of labels for multiSelect); omit/null to dismiss.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BranchArgs {
    pub branch_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenewArgs {
    pub branch_id: String,
    pub ttl_seconds: u64,
}

const TASK_PREVIEW_CHARS: usize = 160;
const RUNNING_RESULT_PREVIEW_CHARS: usize = 500;
const TASK_WAIT_MAX_TIMEOUT_SECS: u64 = 120;
const TASK_WAIT_DEFAULT_TIMEOUT_SECS: u64 = 20;
const TASK_WAIT_ACTIVE_HINT: &str = "Selected collaboration session is still running. If you have no other local parallel work, stop calling tools and end this turn now: CC GUI will automatically schedule a main-session continuation when the collaboration session completes, fails, or needs approval. Do not poll task_wait in a loop.";
const TASK_WAIT_ESCALATED_HINT: &str = "STOP POLLING task_wait. Collaboration sessions are still running; end your turn now with no further tool calls and the host will automatically wake you when they finish, fail, or need attention.";

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WaitArgs {
    /// assigned collaboration sessions to watch. Omit to watch all unreclaimed assigned collaboration sessions.
    pub branch_ids: Option<Vec<String>>,
    /// Seconds to wait (0-120, default 20; values >120 are clamped to 120). End the turn if still running so the host wakes the main session.
    #[schemars(range(min = 0, max = 120))]
    pub timeout_seconds: Option<u64>,
    /// Legacy compatibility flag. Model responses always use structured receipts under the cumulative task return budget; assignments remain in the human-viewable chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_task: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListArgs {
    /// Legacy compatibility flag; does not bypass the cumulative task return budget or relay the original assignment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_task: Option<bool>,
    /// Legacy compatibility flag; results are structured receipts. Full original output remains available to the human in the collaboration chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_result: Option<bool>,
}

pub fn is_method(method: &str) -> bool {
    matches!(
        method,
        "task_spawn"
            | "task_list"
            | "task_wait"
            | "task_send"
            | "task_renew"
            | "task_stop"
            | "task_answer_question"
    )
}

pub(crate) fn text_limit(value: &str, name: &str, max: usize) -> Result<(), String> {
    if value.trim().is_empty() || value.chars().count() > max || value.contains('\0') {
        return Err(format!(
            "{name} must contain 1..{max} characters and no NUL"
        ));
    }
    Ok(())
}

fn validate_image_arguments(images: &[String]) -> Result<(), String> {
    if images.len() > 8 {
        return Err("Task assignments support at most eight images".into());
    }
    for image in images { text_limit(image, "image path", 8192)?; }
    Ok(())
}

/// A stop or replacement during an unlocked read must invalidate that read,
/// including multiple state transitions in the same millisecond.
fn same_assignment_source(current: &LeaderBranch, sampled: &LeaderBranch) -> bool {
    current.engine == sampled.engine && current.session_id == sampled.session_id
        && current.workspace_path == sampled.workspace_path && current.model == sampled.model
        && current.run_id == sampled.run_id && current.updated_at == sampled.updated_at
        && current.state == sampled.state && current.task == sampled.task && current.images == sampled.images
}

fn ttl(value: u64) -> Result<u64, String> {
    if !(60..=86_400).contains(&value) {
        return Err("ttl_seconds must be between 60 and 86400".into());
    }
    Ok(value)
}

fn default_ttl(engine: &str) -> u64 {
    if engine == "claude" { 3600 } else { 1800 }
}

pub(crate) fn supported(engine: &str) -> Result<(), String> {
    if !matches!(engine, "claude" | "codex" | "agy" | "cursor") {
        return Err("Task coordination supports local Claude, Codex, AGY and Cursor chats only".into());
    }
    Ok(())
}

fn decode<T: serde::de::DeserializeOwned>(arguments: Value) -> Result<T, String> {
    serde_json::from_value(arguments).map_err(|e| format!("invalid task arguments: {e}"))
}

fn encoded<T: Serialize>(arguments: &T) -> Result<Value, String> {
    serde_json::to_value(arguments).map_err(|e| e.to_string())
}

fn trim_tool_field(value: &mut Value, field: &str, chars: usize) -> bool {
    let Some(text) = value.get(field).and_then(Value::as_str) else {
        return false;
    };
    if text.chars().count() <= chars {
        return false;
    }
    let preview: String = text.chars().take(chars).collect();
    value[field] = Value::String(preview);
    value[format!("{field}Truncated")] = Value::Bool(true);
    true
}

fn trim_tool_field_tail(value: &mut Value, field: &str, chars: usize) -> bool {
    let Some(text) = value.get(field).and_then(Value::as_str) else {
        return false;
    };
    let total = text.chars().count();
    if total <= chars {
        return false;
    }
    let tail: String = text.chars().skip(total - chars).collect();
    value[field] = Value::String(tail);
    value[format!("{field}Truncated")] = Value::Bool(true);
    true
}

fn compact_task_field(value: &mut Value, include_task: bool) {
    let Some(text) = value.get("task").and_then(Value::as_str).map(str::to_owned) else {
        return;
    };
    let total = text.chars().count();
    let preview: String = text.chars().take(TASK_PREVIEW_CHARS).collect();
    value["taskPreview"] = Value::String(preview);
    if total > TASK_PREVIEW_CHARS {
        value["taskTruncated"] = Value::Bool(true);
    }
    if include_task {
        trim_tool_field(value, "task", 512);
    } else if let Some(obj) = value.as_object_mut() {
        obj.shift_remove("task");
    }
}

fn compact_result_field(value: &mut Value, include_terminal_result: bool) {
    let nonterminal = value
        .get("state")
        .and_then(Value::as_str)
        .is_some_and(|state| matches!(state, "starting" | "queued" | "running"));
    if include_terminal_result && !nonterminal {
        return;
    }
    if trim_tool_field_tail(value, "result", RUNNING_RESULT_PREVIEW_CHARS) {
        value["resultPreview"] = Value::Bool(true);
    }
}

fn fit_tool_branch_budget(value: &mut Value, budget: usize) -> Result<(), String> {
    while serde_json::to_vec(value).map_err(|e| e.to_string())?.len() > budget {
        let largest = [
            "result",
            "task",
            "taskPreview",
            "error",
            "workspacePath",
            "title",
            "model",
            "effort",
        ]
        .into_iter()
        .filter_map(|field| {
            value
                .get(field)
                .and_then(Value::as_str)
                .map(|text| (field, text.len(), text.chars().count()))
        })
        .filter(|(_, _, chars)| *chars > 0)
        .map(|(field, bytes, chars)| (false, field, bytes, chars))
        .chain(["result", "task", "taskPreview", "error"].into_iter().filter_map(|field| {
            value.get("delegation")?.get(field)?.as_str()
                .filter(|text| !text.is_empty()).map(|text| (true, field, text.len(), text.chars().count()))
        }))
        .max_by_key(|(_, _, bytes, _)| *bytes);
        let Some((nested, field, _, chars)) = largest else {
            return Err("Leader identity metadata exceeds the tool response budget".into());
        };
        let target = if nested { &mut value["delegation"] } else { &mut *value };
        trim_tool_field(target, field, chars / 2);
        if field == "result" { target["resultPreview"] = Value::Bool(true); }
    }
    Ok(())
}

// Unreclaimed durable/UI records retain their content. These previews stay below the
// relay's 1 MiB envelope, even with 128 children or a large native error.
fn tool_branch(branch: &LeaderBranch, budget: usize) -> Result<Value, String> {
    let mut value = encoded(branch)?;
    if let Some(obj) = value.as_object_mut() {
        obj.remove("queuedSends");
    }
    if !branch.queued_sends.is_empty() {
        value["queuedSendCount"] = Value::from(branch.queued_sends.len());
    }
    trim_tool_field(&mut value, "task", 512);
    if let Some(delegation) = value.get_mut("delegation") {
        trim_tool_field(delegation, "task", 512);
    }
    fit_tool_branch_budget(&mut value, budget)?;
    Ok(value)
}

fn compact_tool_branch(branch: &LeaderBranch, budget: usize, include_task: bool, include_result: bool) -> Result<Value, String> {
    let mut value = encoded(branch)?;
    // Keep current activity visible without repeating the same long assignment
    // body. The durable branch and delegation records remain untouched.
    let shared_result = branch.delegation.as_ref().is_some_and(|delegation| {
        delegation.run_id == branch.run_id && delegation.result == branch.result
            && branch.result.chars().count() > RUNNING_RESULT_PREVIEW_CHARS
    });
    compact_task_field(&mut value, include_task);
    compact_result_field(&mut value, include_result && !shared_result);
    if shared_result { value["resultSource"] = json!("delegation.result"); }
    if let Some(delegation) = value.get_mut("delegation") {
        compact_task_field(delegation, include_task);
        compact_result_field(delegation, include_result);
    }
    fit_tool_branch_budget(&mut value, budget)?;
    Ok(value)
}

pub fn validate_arguments(method: &str, arguments: Value) -> Result<Value, String> {
    match method {
        "task_spawn" => {
            let a: SpawnArgs = decode(arguments)?;
            supported(&a.engine)?;
            text_limit(&a.request_id, "request_id", 128)?;
            text_limit(&a.title, "title", 256)?;
            text_limit(&a.task, "task", MAX_INPUT_CHARS)?;
            validate_image_arguments(&a.images)?;
            if let Some(path) = &a.workspace_path {
                text_limit(path, "workspace_path", 4096)?;
            }
            for (name, value) in [("model", &a.model), ("effort", &a.effort)] {
                if let Some(value) = value {
                    text_limit(value, name, 256)?;
                }
            }
            if let Some(tier) = &a.service_tier {
                if a.engine != "codex" {
                    return Err("service_tier is only supported for Codex collaboration sessions".into());
                }
                if !crate::engine::valid_codex_service_tier(tier) {
                    return Err("Codex service_tier must be default, priority, or ultrafast".into());
                }
            }
            ttl(a.ttl_seconds.unwrap_or_else(|| default_ttl(&a.engine)))?;
            encoded(&a)
        }
        "task_send" => {
            let a: SendArgs = decode(arguments)?;
            text_limit(&a.branch_id, "branch_id", 128)?;
            text_limit(&a.request_id, "request_id", 128)?;
            text_limit(&a.message, "message", MAX_INPUT_CHARS)?;
            validate_image_arguments(&a.images)?;
            encoded(&a)
        }
        "task_stop" => {
            let a: BranchArgs = decode(arguments)?;
            text_limit(&a.branch_id, "branch_id", 128)?;
            encoded(&a)
        }
        "task_renew" => {
            let a: RenewArgs = decode(arguments)?;
            text_limit(&a.branch_id, "branch_id", 128)?;
            ttl(a.ttl_seconds)?;
            encoded(&a)
        }
        "task_list" => encoded(&decode::<ListArgs>(arguments)?),
        "task_wait" => {
            let mut arguments = arguments;
            if let Some(obj) = arguments.as_object_mut() {
                if let Some(single) = obj.shift_remove("branch_id") {
                    if obj.contains_key("branch_ids") {
                        return Err("branch_id and branch_ids are mutually exclusive".into());
                    }
                    let id = single
                        .as_str()
                        .ok_or_else(|| "branch_id must be a string".to_string())?;
                    text_limit(id, "branch_id", 128)?;
                    obj.insert("branch_ids".into(), json!([id]));
                }
            }
            let mut a: WaitArgs = decode(arguments)?;
            if let Some(secs) = a.timeout_seconds {
                if secs > TASK_WAIT_MAX_TIMEOUT_SECS {
                    a.timeout_seconds = Some(TASK_WAIT_MAX_TIMEOUT_SECS);
                }
            }
            if let Some(ids) = &a.branch_ids {
                if ids.len() > MAX_DIRECT_BRANCHES {
                    return Err("too many branch_ids".into());
                }
                for id in ids {
                    text_limit(id, "branch_id", 128)?;
                }
            }
            encoded(&a)
        }
        "task_answer_question" => {
            let a: AnswerQuestionArgs = decode(arguments)?;
            text_limit(&a.branch_id, "branch_id", 128)?;
            text_limit(&a.question_request_id, "question_request_id", 128)?;
            if let Some(answers) = &a.answers {
                if !answers.is_object() {
                    return Err("answers must be a JSON object mapping question text to answer".into());
                }
                let size = serde_json::to_vec(answers).map(|v| v.len()).unwrap_or(usize::MAX);
                if size > 65_536 {
                    return Err("answers payload exceeds 65536 bytes".into());
                }
            }
            encoded(&a)
        }
        _ => Err("Unknown task method".into()),
    }
}

type IdentityKey = (String, String, String);
type RequestKey = (IdentityKey, String);
type Delete = dyn Fn(&Db, &str, &str) -> Result<(), String> + Send + Sync;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Request {
    parent: LeaderIdentity,
    request_id: String,
    method: String,
    arguments: Value,
    #[serde(default)]
    arguments_fingerprint: Option<String>,
    branch_id: String,
    /// Original public selector when a main session addressed a predecessor alias.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    requested_branch_id: Option<String>,
    state: String,
    response: Option<Value>,
    error: Option<String>,
    #[serde(skip)]
    projection: Option<delegation_storage::Projection>,
    #[serde(skip)]
    projection_invalid: bool,
}

// serde_json uses preserve_order in this crate. Object order must not change
// request identity; arrays retain their order and numeric types retain Value's
// equality semantics (including equal positive/negative floating-point zero).
fn arguments_fingerprint(arguments: &Value) -> Result<String, String> {
    fn canonical(value: &Value) -> Value {
        match value {
            Value::Object(fields) => {
                let mut keys: Vec<_> = fields.keys().collect();
                keys.sort();
                Value::Object(
                    keys.into_iter()
                        .map(|key| (key.clone(), canonical(&fields[key])))
                        .collect(),
                )
            }
            Value::Array(values) => Value::Array(values.iter().map(canonical).collect()),
            Value::Number(number) if number.is_f64() && number.as_f64() == Some(0.0) => {
                json!(0.0)
            }
            _ => value.clone(),
        }
    }
    let bytes = serde_json::to_vec(&canonical(arguments))
        .map_err(|_| "Unable to fingerprint Leader request arguments".to_string())?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

impl Request {
    fn erase_arguments(&mut self) -> Result<(), String> {
        if self.arguments_fingerprint.is_none() {
            self.arguments_fingerprint = Some(arguments_fingerprint(&self.arguments)?);
        }
        self.arguments = Value::Null;
        Ok(())
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Output {
    /// Uncommitted streamed assistant text; a following assistant snapshot
    /// replaces this segment instead of appending the same text twice.
    stream_start: Option<usize>,
    stream_prefix_truncated: bool,
    active_tool: Option<String>,
    tool_calls: u32,
}

enum Reservation<T> {
    Replay(Value),
    Start(T),
}

#[derive(Clone)]
struct BranchRecord {
    branch: LeaderBranch,
    permission: String,
    output: Output,
    questions: BTreeMap<String, PendingChildQuestion>,
    plans: HashSet<String>,
    stopping: bool,
    /// In-memory marker: this branch cleanly finished a turn with `"done"`
    /// while waiting for unfinished direct child branches or pending child
    /// wakeups. Keeps V4 persisted `branch.state` as `"running"` so delegation
    /// is not prematurely sealed and process exit does not mark `"unknown"`.
    awaiting_children: bool,
    dirty: bool,
}

fn erase_branch_content(record: &mut BranchRecord) {
    record.branch.title.clear();
    record.branch.task.clear();
    record.branch.images.clear();
    record.branch.model = None;
    record.branch.effort = None;
    record.branch.result.clear();
    record.branch.result_truncated = false;
    record.branch.error = None;
    record.branch.cost_approval = None;
    record.branch.delegation = None;
    record.branch.queued_sends.clear();
    record.branch.pending_questions.clear();
    record.output = Output::default();
    record.questions.clear();
    record.plans.clear();
    record.awaiting_children = false;
}

fn reclaimed_response(request_id: &str, branch: Option<&LeaderBranch>) -> Result<Value, String> {
    Ok(
        json!({"requestId":request_id,"requestState":"reclaimed","branch":branch
        .map(|branch| tool_branch(branch, MAX_TOOL_RESPONSE_BYTES - 8192)).transpose()?}),
    )
}

fn erase_reclaimed_request(
    request: &mut Request,
    branch: Option<&LeaderBranch>,
) -> Result<(), String> {
    request.erase_arguments()?;
    request.state = "reclaimed".into();
    request.error = None;
    request.projection = None;
    request.projection_invalid = false;
    request.response = Some(reclaimed_response(&request.request_id, branch)?);
    Ok(())
}

#[derive(Clone)]
struct Run {
    engine: String,
    session_id: Option<String>,
    workspace_path: String,
    permission: String,
    branch_id: Option<String>,
    // Launch bookkeeping never grants an isolated agent a task capability.
    leader_eligible: bool,
    // A fresh ordinary chat awaits its attested native identity. This flag is
    // transient launch provenance, never a user mode or persistent role.
    root_on_start: bool,
    // First-bound and resumed parent chats may never change native identity.
    root_identity_bound: bool,
    // Captured before this fresh process can write native history. Keep a
    // scanner's newly indexed own row distinct from already saved identities.
    root_saved_baseline: Option<Arc<HashSet<String>>>,
    // Other admitted/reserved native identities seen while this root awaits
    // its first id. Preserve them through ordinary retired-run pruning.
    root_foreign_claims: Option<HashSet<String>>,
    // Keep a resumed identity fenced even if the engine announces another id.
    isolated_resume_session: Option<String>,
    launch_pending: bool,
    retired: bool,
    last_seq: HashMap<String, u64>,
    // A live process can serve several turns. Terminal events settle only
    // their exact event run id, so late tails cannot mutate a later turn.
    settled_turns: HashSet<String>,
}

/// Native-only continuation of an already admitted worker. This is
/// carried by the existing authenticated host-chat checkpoint, never by tool
/// arguments or an independently discovered worker manifest.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WorkerTaskRegistration {
    pub(crate) run_id: String,
    pub(crate) engine: String,
    pub(crate) session_id: Option<String>,
    pub(crate) workspace_path: String,
    permission: String,
    root_on_start: bool,
    root_identity_bound: bool,
    root_saved_baseline: Option<HashSet<String>>,
    root_foreign_claims: Option<HashSet<String>>,
    verified_new_root: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    managed: Option<worker_handoff::ManagedWorkerRegistration>,
}

impl WorkerTaskRegistration {
    pub(crate) fn managed_branch_id(&self) -> Option<&str> {
        self.managed.as_ref().map(|managed| managed.branch_id())
    }

    pub(crate) fn matches_origin(&self, run_id: &str, engine: &str, workspace: &str, session: Option<&str>) -> bool {
        self.run_id == run_id && self.engine == engine
            && same_workspace(&self.workspace_path, workspace)
            && self.session_id.as_deref() == session
    }
}

#[derive(Default)]
struct Inner {
    leaders: HashMap<IdentityKey, LeaderIdentity>,
    disabled: HashSet<IdentityKey>,
    branches: HashMap<String, BranchRecord>,
    requests: HashMap<RequestKey, Request>,
    runs: HashMap<String, Run>,
    // Only startup tombstones may be revived by an authenticated worker
    // checkpoint. finish_run in this process never grants recovery authority.
    worker_recovery_runs: HashSet<String>,
    // Successful native first-root binding is exact-workspace provenance for
    // the history scan gap. It is bounded, memory-only, and never reconstructed
    // from durable role flags on restart; worker checkpoints carry their proof.
    verified_new_roots: HashMap<IdentityKey, i64>,
    // run id -> (engine, native session) validated but not yet committed:
    // the reader still has to claim the registry alias. Every fence sees it.
    pending_bindings: HashMap<String, (String, String)>,
    retiring: HashSet<(String, String)>,
    archived_groups: HashMap<IdentityKey, LeaderArchivedGroup>,
    deleting_groups: HashSet<IdentityKey>,
    /// Memory-only consecutive task_wait timeout counter per caller run_id.
    wait_timeout_streaks: HashMap<String, u32>,
    shutdown: bool,
}

fn shutdown_branch_pending(state: &str) -> bool {
    !terminal(state)
}

/// Observe admission reservations and held tasks without refreshing history or
/// checkpointing the coordinator. Historical outcomes do not prove activity;
/// native ownership and unresolved admissions are checked independently.
pub(crate) fn shutdown_activity() -> Result<Vec<String>, String> {
    let Some(manager) = MANAGER.get() else {
        return Ok(vec!["child-coordinator-unavailable".into()]);
    };
    let child_pending = manager.has_shutdown_activity()?;
    let mut reasons = Vec::new();
    if child_pending { reasons.push("child-tasks".into()); }
    if parent_wakeup::has_shutdown_activity(&manager.db.0.lock())? {
        reasons.push("parent-continuations".into());
    }
    Ok(reasons)
}

impl LeaderManager {
    fn has_shutdown_activity(&self) -> Result<bool, String> {
        let inner = self.inner.lock();
        // Match the registry's run identity, including session-only aliases and
        // pid-zero reservations. Failure to observe ownership is never idle.
        let registry = self.processes.0.lock()
            .map_err(|_| "Native activity registry unavailable".to_string())?;
        let native_runs: HashSet<_> = registry.values().map(|entry| entry.run_id.as_str()).collect();
        let owns_run = |run_id: &Option<String>| run_id.as_deref().is_some_and(|run_id| {
            native_runs.contains(run_id)
                || inner.runs.get(run_id).is_some_and(|run| !run.retired)
        });
        Ok(inner.shutdown || !inner.pending_bindings.is_empty() || !inner.retiring.is_empty()
            || inner.runs.values().any(|run| !run.retired
                && (run.launch_pending || run.branch_id.is_some()))
            || inner.branches.values().any(|record| record.stopping
                || shutdown_branch_pending(&record.branch.state)
                || record.branch.cost_approval.is_some()
                || owns_run(&record.branch.run_id)
                || record.branch.delegation.as_ref().is_some_and(|assignment|
                    shutdown_branch_pending(&assignment.state)
                        || assignment.cost_approval.is_some()
                        || owns_run(&assignment.run_id))))
    }
}

#[cfg(test)]
mod shutdown_activity_tests {
    use super::shutdown_branch_pending;
    #[test]
    fn unfinished_states_block_but_historical_outcomes_require_ownership_checks() {
        for state in ["starting", "queued", "running", "waiting", "awaiting_cost_approval", "reclaiming", "stopping", "future-state"] {
            assert!(shutdown_branch_pending(state), "{state}");
        }
        for state in ["completed", "failed", "stopped", "unknown", "handed_off", "reclaimed"] {
            assert!(!shutdown_branch_pending(state), "{state}");
        }
    }
}

pub struct LeaderManager {
    db: Arc<Db>,
    processes: Arc<crate::engine::ProcessRegistry>,
    emitter: Arc<dyn Emit>,
    inner: Mutex<Inner>,
    changed: Notify,
    stopped: Notify,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    launch_admission_paused: fn() -> bool,
    delete: Arc<Delete>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn identity(engine: &str, session: &str, workspace: &str) -> LeaderIdentity {
    LeaderIdentity {
        engine: engine.into(),
        session_id: session.into(),
        workspace_path: workspace.into(),
    }
}

/// The historical spelling is part of persisted receipt/handoff fingerprints.
/// Keep it stable even when comparison rules gain another equivalent spelling.
fn legacy_workspace_key(path: &str) -> String {
    let bytes = path.as_bytes();
    if cfg!(windows) && bytes.len() >= 3 && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':' && matches!(bytes[2], b'/' | b'\\')
    {
        let mut out = String::with_capacity(path.len());
        let mut prev_slash = false;
        for ch in path.chars() {
            if matches!(ch, '/' | '\\') {
                if !prev_slash {
                    out.push('/');
                    prev_slash = true;
                }
            } else {
                out.push(ch);
                prev_slash = false;
            }
        }
        out
    } else {
        path.to_owned()
    }
}

/// Normalize separators and the drive letter only. Directory casing, trailing
/// separators, dot segments and non-Windows paths retain their identity.
fn workspace_key(path: &str) -> String {
    let mut normalized = legacy_workspace_key(path);
    let bytes = path.as_bytes();
    if cfg!(windows) && bytes.len() >= 3 && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':' && matches!(bytes[2], b'/' | b'\\') {
        normalized.get_mut(..1).expect("ASCII drive letter").make_ascii_uppercase();
    }
    normalized
}

pub(crate) fn same_workspace(a: &str, b: &str) -> bool {
    workspace_key(a) == workspace_key(b)
}

fn key(parent: &LeaderIdentity) -> IdentityKey {
    (
        parent.engine.clone(),
        parent.session_id.clone(),
        workspace_key(&parent.workspace_path),
    )
}

fn legacy_key(parent: &LeaderIdentity) -> IdentityKey {
    (parent.engine.clone(), parent.session_id.clone(), legacy_workspace_key(&parent.workspace_path))
}

fn belongs(branch: &LeaderBranch, parent: &LeaderIdentity) -> bool {
    branch.parent_engine == parent.engine
        && branch.parent_session_id == parent.session_id
        && same_workspace(branch.parent_workspace(), &parent.workspace_path)
}

impl LeaderBranch {
    pub(crate) fn parent_workspace(&self) -> &str {
        self.parent_workspace_path.as_deref().unwrap_or(&self.workspace_path)
    }
}

fn refresh_parents(inner: &mut Inner) {
    inner.leaders = inner.branches.values()
        .filter(|record| record.branch.state != "reclaimed")
        .map(|record| {
            let b = &record.branch;
            let parent = identity(&b.parent_engine, &b.parent_session_id, b.parent_workspace());
            (key(&parent), parent)
        }).collect();
    inner.disabled.clear();
}

fn delete_role(conn: &rusqlite::Connection, parent: &LeaderIdentity) -> Result<(), String> {
    let mut stmt = conn.prepare("SELECT workspace_path FROM leader_roles WHERE engine=?1 AND session_id=?2")
        .map_err(|e| e.to_string())?;
    let paths = stmt.query_map(params![parent.engine, parent.session_id], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
    drop(stmt);
    for path in paths.into_iter().filter(|path| same_workspace(path, &parent.workspace_path)) {
        conn.execute("DELETE FROM leader_roles WHERE engine=?1 AND session_id=?2 AND workspace_path=?3",
            params![parent.engine, parent.session_id, path]).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
fn role_enabled(conn: &rusqlite::Connection, parent: &LeaderIdentity) -> Result<bool, String> {
    let mut stmt = conn.prepare("SELECT workspace_path,enabled FROM leader_roles WHERE engine=?1 AND session_id=?2")
        .map_err(|e| e.to_string())?;
    let rows = stmt.query_map(params![parent.engine, parent.session_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))
        .map_err(|e| e.to_string())?;
    let mut enabled = false;
    for row in rows {
        let (path, value) = row.map_err(|e| e.to_string())?;
        if same_workspace(&path, &parent.workspace_path) {
            if !value { return Ok(false); }
            enabled = true;
        }
    }
    Ok(enabled)
}

#[cfg(test)]
fn write_role(conn: &mut rusqlite::Connection, parent: &LeaderIdentity, enabled: bool) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    delete_role(&tx, parent)?;
    tx.execute("INSERT INTO leader_roles(engine,session_id,workspace_path,enabled) VALUES(?1,?2,?3,?4)",
        params![parent.engine, parent.session_id, parent.workspace_path, enabled]).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

/// A branch view's readiness for `task_wait`, and what has to change for it
/// to count as news: its run, state or attention flag.
fn wait_mark(view: &Value) -> (bool, Value) {
    let task = view.get("delegation").filter(|value| value.is_object()).unwrap_or(view);
    let ready = view.get("needsAttention") == Some(&Value::Bool(true))
        || task
            .get("state")
            .and_then(Value::as_str)
            .is_some_and(terminal);
    (
        ready,
        json!([
            task.get("requestId"),
            task.get("runId"),
            task.get("state"),
            view.get("needsAttention")
        ]),
    )
}

/// Branches that became ready since the wait began, and whether any selected
/// branch is still pending. A collaboration session already finished or flagged at the start
/// does not end the wait while a sibling runs, so a main session waiting on several
/// collaboration sessions does not spin on an old result.
fn wait_news(start: &HashMap<String, Value>, views: &[Value]) -> (Vec<String>, bool) {
    let mut news = Vec::new();
    let mut pending = false;
    for view in views {
        let (ready, mark) = wait_mark(view);
        let id = view.get("id").and_then(Value::as_str).unwrap_or_default();
        if !ready {
            pending = true;
        } else if start.get(id) != Some(&mark) {
            news.push(id.to_string());
        }
    }
    (news, pending)
}

fn fenced(state: &str) -> bool {
    matches!(state, "reclaiming" | "reclaimed")
}
fn terminal(state: &str) -> bool {
    matches!(
        state,
        "completed" | "failed" | "stopped" | "unknown" | "reclaimed" | "handed_off"
    )
}

fn is_branch_expired(branch: &LeaderBranch, now: i64) -> bool {
    !terminal(&branch.state) && now >= branch.deadline_at
}

pub(crate) fn ensure_schema(db: &Db) -> Result<(), String> {
    db.0.lock().execute_batch(
        "CREATE TABLE IF NOT EXISTS leader_roles (
            engine TEXT NOT NULL, session_id TEXT NOT NULL, workspace_path TEXT NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1,
            PRIMARY KEY(engine, session_id, workspace_path));
         CREATE TABLE IF NOT EXISTS leader_branches (
            id TEXT PRIMARY KEY, parent_engine TEXT NOT NULL, parent_session_id TEXT NOT NULL,
            workspace_path TEXT NOT NULL, engine TEXT NOT NULL, session_id TEXT,
            state TEXT NOT NULL, record_json TEXT NOT NULL, permission TEXT NOT NULL);
         CREATE INDEX IF NOT EXISTS leader_branches_parent
            ON leader_branches(parent_engine,parent_session_id,workspace_path);
         CREATE INDEX IF NOT EXISTS leader_branches_session ON leader_branches(engine,session_id);
         CREATE TABLE IF NOT EXISTS leader_requests (
            parent_engine TEXT NOT NULL, parent_session_id TEXT NOT NULL, workspace_path TEXT NOT NULL,
            request_id TEXT NOT NULL, record_json TEXT NOT NULL,
            PRIMARY KEY(parent_engine,parent_session_id,workspace_path,request_id));"
    ).map_err(|e| e.to_string())?;
    let conn = db.0.lock();
    archive::ensure_schema(&conn)?;
    let has_enabled = conn
        .prepare("PRAGMA table_info(leader_roles)")
        .map_err(|e| e.to_string())?
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?
        .iter()
        .any(|name| name == "enabled");
    if !has_enabled {
        conn.execute(
            "ALTER TABLE leader_roles ADD COLUMN enabled INTEGER NOT NULL DEFAULT 1",
            [],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub(crate) fn schema_contract_descriptor() -> Value {
    let identity = LeaderIdentity {
        engine: String::new(),
        session_id: String::new(),
        workspace_path: String::new(),
    };
    let mut branch = LeaderBranch {
        id: String::new(),
        parent_engine: String::new(),
        parent_session_id: String::new(),
        parent_workspace_path: Some(String::new()),
        workspace_path: String::new(),
        engine: String::new(),
        session_id: Some(String::new()),
        title: String::new(),
        task: String::new(),
        images: Vec::new(),
        model: Some(String::new()),
        effort: Some(String::new()),
        provider_id: None,
        run_id: Some(String::new()),
        state: String::new(),
        created_at: 0,
        updated_at: 0,
        last_activity_at: 0,
        deadline_at: 0,
        expired: false,
        result: String::new(),
        result_truncated: false,
        error: Some(String::new()),
        cost_approval: Some(TaskCostApproval {
            request_id: String::new(),
            captured_at: 0,
            cache: Some(crate::history::prompt_cache::CacheWindow {
                ttl_seconds: 0,
                started_at: 0,
                observed_at: 0,
                source: String::new(),
                reference: Some(crate::history::prompt_cache::CacheReference {
                    max_ttl_seconds: 0,
                    cache_read_tokens: 0,
                    prompt_tokens: 0,
                }),
            }),
            model: Some(String::new()),
            image_refs: Vec::new(),
            delivery_mode: None,
        }),
        delegation: None,
        handoff_to: Some(TaskHandoffLink {
            branch_id: String::new(),
            request_id: String::new(),
            operation_id: String::new(),
            payload_fingerprint: String::new(),
        }),
        handoff_from: Some(TaskHandoffLink {
            branch_id: String::new(),
            request_id: String::new(),
            operation_id: String::new(),
            payload_fingerprint: String::new(),
        }),
        queued_sends: Vec::new(),
        pending_questions: Vec::new(),
    };
    branch.delegation = Some(TaskDelegation::new("", &branch, 0));
    let request = Request {
        parent: identity.clone(),
        request_id: String::new(),
        method: String::new(),
        arguments: Value::Null,
        arguments_fingerprint: Some(String::new()),
        branch_id: String::new(),
        requested_branch_id: Some(String::new()),
        state: String::new(),
        response: Some(Value::Null),
        error: Some(String::new()),
        projection: None,
        projection_invalid: false,
    };
    let archived_group = LeaderArchivedGroup {
        root: identity.clone(),
        title: String::new(),
        archived_at: 0,
        members: vec![identity],
        branch_ids: vec![String::new()],
        deletion_started: false,
    };
    json!({
        "branchRecord": delegation_storage::branch_value(&branch).expect("schema branch encoding"),
        "requestRecord": request,
        "requestStates": [
            "starting",
            "awaiting_cost_approval",
            "acknowledged",
            "failed",
            "cancelled",
            "handed_off",
            "unknown",
            "reclaimed",
        ],
        "archivedGroupRecord": archived_group,
        "branchStates": [
            "starting",
            "running",
            "waiting",
            "awaiting_cost_approval",
            "completed",
            "handed_off",
            "failed",
            "stopped",
            "unknown",
            "reclaiming",
            "reclaimed",
        ],
    })
}

#[cfg(feature = "test-harness")]
pub fn initialize_worker_fixture_schema(db:&Db) -> Result<(),String> { ensure_schema(db) }

fn write_branch(conn: &rusqlite::Connection, record: &BranchRecord) -> Result<(), String> {
    if conn.is_autocommit() {
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        write_branch_in_transaction(&tx, record)?;
        return tx.commit().map_err(|e| e.to_string());
    }
    write_branch_in_transaction(conn, record)
}

fn write_branch_in_transaction(conn: &rusqlite::Connection, record: &BranchRecord) -> Result<(), String> {
    let b = &record.branch;
    let serialized = delegation_storage::branch_value(b)?.to_string();
    conn.execute(
        "INSERT INTO leader_branches(id,parent_engine,parent_session_id,workspace_path,engine,session_id,state,record_json,permission)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9) ON CONFLICT(id) DO UPDATE SET
         session_id=excluded.session_id,state=excluded.state,record_json=excluded.record_json,permission=excluded.permission",
        params![b.id,b.parent_engine,b.parent_session_id,b.workspace_path,b.engine,b.session_id,b.state,serialized,record.permission]
    ).map_err(|e| e.to_string())?;
    parent_wakeup::persist(conn, b)?;
    delegation_storage::persist(conn, b)
}

fn write_request(conn: &rusqlite::Connection, request: &Request) -> Result<(), String> {
    conn.execute(
        "INSERT INTO leader_requests(parent_engine,parent_session_id,workspace_path,request_id,record_json)
         VALUES(?1,?2,?3,?4,?5) ON CONFLICT(parent_engine,parent_session_id,workspace_path,request_id)
         DO UPDATE SET record_json=excluded.record_json",
        params![request.parent.engine,request.parent.session_id,request.parent.workspace_path,
            request.request_id,delegation_storage::encode_preserving(conn, request)?]
    ).map_err(|e| e.to_string())?;
    Ok(())
}

impl LeaderManager {
    #[cfg(test)]
    fn spawn_workspace(&self, parent: &LeaderIdentity, target: Option<&str>) -> Result<String, String> {
        self.spawn_workspace_for_engine(parent, target, "")
    }

    fn spawn_workspace_for_engine(
        &self,
        parent: &LeaderIdentity,
        target: Option<&str>,
        child_engine: &str,
    ) -> Result<String, String> {
        let effective = target
            .filter(|target| !same_workspace(target, &parent.workspace_path))
            .unwrap_or(&parent.workspace_path);
        let settings = crate::settings::read_settings()?;
        let conn = self.db.0.lock();
        let parent_denied = crate::workspace_engine_access::DeniedSet::from_map(
            &conn,
            &settings.workspace_denied_engines,
            &parent.engine,
        )?;
        if parent_denied.denies_path(effective) {
            return Err("Workspace is not a registered local workspace".into());
        }
        if !child_engine.trim().is_empty() {
            let child_denied = crate::workspace_engine_access::DeniedSet::from_map(
                &conn,
                &settings.workspace_denied_engines,
                child_engine,
            )?;
            if child_denied.denies_path(effective)
                || child_denied.denies_session_in_db(
                    &conn,
                    &parent.engine,
                    &parent.session_id,
                    &parent.workspace_path,
                )
            {
                return Err(format!(
                    "Engine '{child_engine}' is disabled for this workspace in workspace access settings"
                ));
            }
        }
        if same_workspace(effective, &parent.workspace_path) {
            // Preserve the original exact cwd and all legacy same-workspace behavior.
            return Ok(parent.workspace_path.clone());
        }
        authorize_task_workspace(&conn, &settings.archived_workspaces, &parent.workspace_path, effective)?;
        Ok(effective.to_owned())
    }

    fn new(
        db: Arc<Db>,
        processes: Arc<crate::engine::ProcessRegistry>,
        emitter: Arc<dyn Emit>,
    ) -> Result<Self, String> {
        Self::with_services(
            db,
            processes,
            emitter,
            Arc::new(now_ms),
            Arc::new(crate::history::reader::delete_leader_session_blocking),
        )
    }

    fn with_services(
        db: Arc<Db>,
        processes: Arc<crate::engine::ProcessRegistry>,
        emitter: Arc<dyn Emit>,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
        delete: Arc<Delete>,
    ) -> Result<Self, String> {
        ensure_schema(&db)?;
        let mut inner = Inner::default();
        {
            let mut conn = db.0.lock();
            // Old mode rows are deliberately not loaded. Actual branches and
            // archived membership are the only persistent ownership evidence.
            let mut stmt = conn
                .prepare("SELECT record_json,permission FROM leader_branches")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            drop(stmt);
            for (raw, permission) in rows {
                let mut b: LeaderBranch = serde_json::from_str(&raw)
                    .map_err(|e| format!("invalid Leader branch record: {e}"))?;
                let uncertain = matches!(
                    b.state.as_str(),
                    "starting" | "running" | "waiting" | "reclaiming"
                );
                b.expired = is_branch_expired(&b, clock());
                if let Some(run_id) = &b.run_id {
                    inner.worker_recovery_runs.insert(run_id.clone());
                    inner.runs.insert(
                        run_id.clone(),
                        Run {
                            engine: b.engine.clone(),
                            session_id: b.session_id.clone(),
                            workspace_path: b.workspace_path.clone(),
                            permission: permission.clone(),
                            branch_id: Some(b.id.clone()),
                            leader_eligible: true,
                            root_on_start: false,
                            root_identity_bound: false,
                            root_saved_baseline: None,
                            root_foreign_claims: None,
                            isolated_resume_session: None,
                            launch_pending: false,
                            retired: true,
                            last_seq: HashMap::new(), settled_turns: HashSet::new(),
                        },
                    );
                }
                let mut record = BranchRecord {
                    branch: b,
                    permission,
                    output: Output::default(),
                    questions: BTreeMap::new(),
                    plans: HashSet::new(),
                    stopping: false,
                    awaiting_children: false,
                    dirty: uncertain,
                };
                if !record.branch.pending_questions.is_empty() {
                    record.branch.pending_questions.clear();
                    record.dirty = true;
                }
                if record.branch.state == "reclaimed" {
                    record.dirty |= !record.branch.title.is_empty()
                        || !record.branch.task.is_empty()
                        || record.branch.model.is_some()
                        || record.branch.effort.is_some()
                        || !record.branch.result.is_empty()
                        || record.branch.result_truncated
                        || record.branch.error.is_some()
                        || record.branch.delegation.is_some();
                    erase_branch_content(&mut record);
                }
                inner.branches.insert(record.branch.id.clone(), record);
            }
            let mut stmt = conn
                .prepare("SELECT record_json FROM leader_requests")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            drop(stmt);
            let mut migrated_requests = Vec::new();
            for raw in rows {
                let mut request = delegation_storage::decode_request(&raw)?;
                let mut changed =
                    request.arguments_fingerprint.is_none() || !request.arguments.is_null();
                // Migrate only durable receipts. Old public method names are
                // rejected; keeping this key and fingerprint prevents replay.
                let method = match request.method.as_str() {
                    "leader_spawn" => Some("task_spawn"),
                    "leader_send" => Some("task_send"),
                    _ => None,
                };
                if let Some(method) = method {
                    request.method = method.into();
                    changed = true;
                }
                request.erase_arguments()?;
                if request.state == "starting" {
                    request.state = "unknown".into();
                    request.error = Some("Application restarted before launch acknowledgement; this request will never be replayed.".into());
                    changed = true;
                }
                let reclaimed_branch = inner
                    .branches
                    .get(&request.branch_id)
                    .filter(|record| record.branch.state == "reclaimed")
                    .map(|record| &record.branch);
                if reclaimed_branch.is_some() || request.state == "reclaimed" {
                    erase_reclaimed_request(&mut request, reclaimed_branch)?;
                    changed = true;
                }
                if changed {
                    migrated_requests.push(request.clone());
                }
                inner
                    .requests
                    .insert((key(&request.parent), request.request_id.clone()), request);
            }
            delegation_storage::hydrate(&mut inner, clock())?;
            delegation::migrate(&mut inner, clock());
            for record in inner.branches.values_mut() {
                if record.branch.delegation.as_ref().is_some_and(|d| matches!(d.state.as_str(), "starting" | "running" | "waiting" | "reclaiming")) {
                    delegation::cold_restart(&mut record.branch, clock());
                    record.dirty = true;
                }
                if matches!(record.branch.state.as_str(), "starting" | "running" | "waiting" | "reclaiming") {
                    record.branch.state = "unknown".into();
                    record.branch.error = Some("Application restarted; the previous run's outcome is unknown. Inspect before sending again.".into());
                    record.branch.updated_at = clock();
                    record.dirty = true;
                }
            }
            // Publish no manager until every legacy argument and reclaimed
            // record has been scrubbed durably. A storage failure rolls the
            // whole migration back and is returned to the caller.
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            archive::load_groups(&tx, &mut inner)?;
            parent_wakeup::recover(&tx)?;
            for request in &migrated_requests {
                write_request(&tx, request)?;
            }
            for record in inner.branches.values().filter(|r| r.dirty) {
                write_branch(&tx, record)?;
            }
            tx.commit().map_err(|e| e.to_string())?;
            for record in inner.branches.values_mut() {
                record.dirty = false;
            }
            refresh_parents(&mut inner);
        }
        Ok(Self {
            db,
            processes,
            emitter,
            inner: Mutex::new(inner),
            changed: Notify::new(),
            stopped: Notify::new(),
            clock,
            launch_admission_paused: || crate::host_chat::is_frozen() || crate::worker_host::paused(),
            delete,
        })
    }

    fn emit(&self) {
        self.changed.notify_waiters();
        self.emitter.emit_json(CHANGED, "null");
    }

    fn save(&self, record: &mut BranchRecord) -> Result<(), String> {
        delegation::sync(&mut record.branch);
        write_branch(&self.db.0.lock(), record)?;
        record.dirty = false;
        Ok(())
    }

    fn checkpoint(&self) -> Result<(), String> {
        let now = (self.clock)();
        let mut changed = false;
        {
            let mut inner = self.inner.lock();
            let conn = self.db.0.lock();
            prune_verified_roots(&mut inner, &conn)?;
            for record in inner.branches.values_mut() {
                let expired = is_branch_expired(&record.branch, now);
                if expired != record.branch.expired {
                    record.branch.expired = expired;
                    record.branch.updated_at = now;
                    record.dirty = true;
                    changed = true;
                }
                if record.dirty {
                    delegation::sync(&mut record.branch);
                    write_branch(&conn, record)?;
                    record.dirty = false;
                    changed = true;
                }
            }
        }
        if changed {
            self.emit();
        }
        Ok(())
    }

    fn snapshot(&self) -> Result<LeaderSnapshot, String> {
        self.checkpoint()?;
        Ok(self.snapshot_memory())
    }

    fn snapshot_memory(&self) -> LeaderSnapshot {
        let mut inner = self.inner.lock();
        refresh_parents(&mut inner);
        let mut leaders: Vec<_> = inner.leaders.values().cloned().collect();
        leaders.sort_by(|a, b| key(a).cmp(&key(b)));
        let mut branches: Vec<_> = inner
            .branches
            .values()
            .filter(|r| r.branch.state != "reclaimed")
            .map(|r| r.branch.clone())
            .collect();
        branches.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
        let mut archived_groups: Vec<_> = inner.archived_groups.values().cloned().collect();
        archived_groups.sort_by(|a, b| {
            b.archived_at
                .cmp(&a.archived_at)
                .then_with(|| key(&a.root).cmp(&key(&b.root)))
        });
        LeaderSnapshot {
            leaders,
            branch_permissions: branches.iter().filter_map(|branch| {
                let record = inner.branches.get(&branch.id)?;
                let engine = crate::engine::engine_by_id(&branch.engine)?;
                Some((branch.id.clone(), engine.resolve_permission(Some(&record.permission)).into()))
            }).collect(),
            return_budgets: return_budget::snapshot(&self.db.0.lock(), &inner, &branches),
            branches,
            archived_groups,
        }
    }

    fn active(&self, inner: &Inner, branch: &LeaderBranch) -> bool {
        branch
            .run_id
            .as_deref()
            .map(|run_id| {
                inner
                    .runs
                    .get(run_id)
                    .map(|r| r.launch_pending && !r.retired)
                    .unwrap_or(false)
                    || self.processes.get(run_id).is_some()
            })
            .unwrap_or(false)
    }

    fn authorize(
        &self,
        inner: &Inner,
        caller: &Caller,
    ) -> Result<(LeaderIdentity, String), String> {
        if inner.shutdown {
            return Err("Leader coordinator is shutting down".into());
        }
        archive::ensure_available(inner, &caller.engine, &caller.session_id, None)?;
        if inner
            .retiring
            .contains(&(caller.engine.clone(), caller.session_id.clone()))
        {
            return Err("Main session is being archived or deleted".into());
        }
        let run = inner
            .runs
            .get(&caller.run_id)
            .ok_or("Caller has no trusted local run")?;
        if run.retired
            || !run.leader_eligible
            || run.engine != caller.engine
            || run.session_id.as_deref() != Some(&caller.session_id)
            || !same_workspace(&run.workspace_path, &caller.workspace_path)
            || self.processes.get(&caller.run_id).is_none_or(|entry| {
                entry.killed.load(std::sync::atomic::Ordering::SeqCst)
            })
        {
            return Err("Caller does not match an active trusted local chat".into());
        }
        let parent = identity(&caller.engine, &caller.session_id, &caller.workspace_path);
        if let Some(id) = &run.branch_id {
            let record = inner.branches.get(id).ok_or("Caller branch is missing")?;
            if fenced(&record.branch.state)
                || matches!(
                    record.branch.state.as_str(),
                    "failed" | "unknown" | "stopped"
                )
                || record.stopping
                || record.branch.handoff_to.is_some()
                || record.branch.engine != caller.engine
                || record.branch.session_id.as_deref() != Some(&caller.session_id)
                || !same_workspace(&record.branch.workspace_path, &caller.workspace_path)
            {
                return Err("Caller does not match an available managed branch identity".into());
            }
        }
        Ok((parent, run.permission.clone()))
    }

    fn child<'a>(
        &self,
        inner: &'a Inner,
        parent: &LeaderIdentity,
        id: &str,
    ) -> Result<&'a BranchRecord, String> {
        archive::ensure_available(inner, &parent.engine, &parent.session_id, Some(id))?;
        let record = inner.branches.get(id).ok_or("Unknown collaboration session")?;
        if !belongs(&record.branch, parent) {
            return Err("Only the assigning main session may operate this branch".into());
        }
        if record.branch.state == "reclaimed" {
            return Err("This branch has already been reclaimed".into());
        }
        Ok(record)
    }

    fn replay(
        &self,
        inner: &Inner,
        parent: &LeaderIdentity,
        request_id: &str,
        method: &str,
        arguments: &Value,
    ) -> Result<Option<Value>, String> {
        let Some(request) = inner.requests.get(&(key(parent), request_id.into())) else {
            return Ok(None);
        };
        if request.method != method
            || request.arguments_fingerprint.as_deref()
                != Some(arguments_fingerprint(arguments)?.as_str())
        {
            return Err(
                "request_id was already used with different arguments or a different method".into(),
            );
        }
        if request.state == "reclaimed" {
            return reclaimed_response(
                request_id,
                inner
                    .branches
                    .get(&request.branch_id)
                    .filter(|record| record.branch.state == "reclaimed")
                    .map(|record| &record.branch),
            )
            .map(Some);
        }
        if request.state == "handed_off" {
            return self.handoff_response(inner, request).map(Some);
        }
        if let Some(response) = &request.response {
            let mut response = response.clone();
            if let Some(record) = inner.branches.get(&request.branch_id) {
                response["branch"] = delegation::response_branch(request, &record.branch)?;
            }
            return Ok(Some(response));
        }
        if request.state == "failed" {
            return Err(request
                .error
                .clone()
                .unwrap_or_else(|| "The recorded launch failed".into()));
        }
        let branch = inner
            .branches
            .get(&request.branch_id)
            .map(|r| delegation::response_branch(request, &r.branch))
            .transpose()?;
        Ok(Some(
            json!({"requestId":request_id,"requestState":request.state,"branch":branch,
            "error":request.error,"mayHaveStarted":true,"replayed":false}),
        ))
    }

    #[cfg(test)]
    fn reserve_spawn(
        &self,
        caller: &Caller,
        parent: &LeaderIdentity,
        permission: &str,
        args: &SpawnArgs,
        arguments: Value,
        model: Option<String>,
        effort: Option<String>,
    ) -> Result<Reservation<(String, String)>, String> {
        self.reserve_authorized_spawn_with_provider(
            Some(caller),
            parent,
            permission,
            args,
            arguments,
            model,
            effort,
            None,
        )
    }

    #[cfg(test)]
    fn reserve_authorized_spawn(
        &self, caller: Option<&Caller>, parent: &LeaderIdentity, permission: &str,
        args: &SpawnArgs, arguments: Value, model: Option<String>, effort: Option<String>,
    ) -> Result<Reservation<(String, String)>, String> {
        self.reserve_authorized_spawn_with_provider(
            caller, parent, permission, args, arguments, model, effort, None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn reserve_authorized_spawn_with_provider(
        &self, caller: Option<&Caller>, parent: &LeaderIdentity, permission: &str,
        args: &SpawnArgs, arguments: Value, model: Option<String>, effort: Option<String>,
        provider_id: Option<String>,
    ) -> Result<Reservation<(String, String)>, String> {
        let mut inner = self.inner.lock();
        if let Some(caller) = caller {
            self.authorize(&inner, caller)?;
        } else {
            // Only the native main-window dispatch-card resolver supplies this
            // identity. It remains usable after the proposing run finishes.
            if inner.shutdown || inner.retiring.contains(&(parent.engine.clone(), parent.session_id.clone())) {
                return Err("The main session is unavailable".into());
            }
            archive::ensure_available(&inner, &parent.engine, &parent.session_id, None)?;
            validate_parent(&self.db, parent, true)?;
        }
        if let Some(response) =
            self.replay(&inner, parent, &args.request_id, "task_spawn", &arguments)?
        {
            return Ok(Reservation::Replay(response));
        }
        if (self.launch_admission_paused)() {
            return Err("Host chat is frozen for update; no run was registered".into());
        }
        if inner
            .branches
            .values()
            .filter(|r| belongs(&r.branch, parent) && r.branch.state != "reclaimed")
            .count()
            >= MAX_DIRECT_BRANCHES
        {
            return Err(format!("This main session has {MAX_DIRECT_BRANCHES} retained branches; reuse existing assigned collaboration sessions or ask the user to start a new task group. Completed branches are retained"));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let run_id = uuid::Uuid::new_v4().to_string();
        let now = (self.clock)();
        let workspace = self.spawn_workspace_for_engine(parent, args.workspace_path.as_deref(), &args.engine)?;
        validate_delegation_lineage(&inner, parent, &workspace)?;
        let images = attachments::capture(&args.images, &parent.workspace_path)?;
        let mut branch = LeaderBranch {
            id: id.clone(),
            parent_engine: parent.engine.clone(),
            parent_session_id: parent.session_id.clone(),
            parent_workspace_path: (workspace != parent.workspace_path).then(|| parent.workspace_path.clone()),
            workspace_path: workspace.clone(),
            engine: args.engine.clone(),
            session_id: None,
            title: args.title.clone(),
            task: args.task.clone(),
            images,
            model,
            effort,
            provider_id,
            run_id: Some(run_id.clone()),
            state: "starting".into(),
            created_at: now,
            updated_at: now,
            last_activity_at: now,
            deadline_at: now + args.ttl_seconds.unwrap_or_else(|| default_ttl(&args.engine)) as i64 * 1000,
            expired: false,
            result: String::new(),
            result_truncated: false,
            error: None,
            cost_approval: None,
            delegation: None,
            handoff_to: None,
            handoff_from: None,
            queued_sends: Vec::new(),
            pending_questions: Vec::new(),
        };
        delegation::begin(&mut branch, &args.request_id);
        let record = BranchRecord {
            branch,
            permission: permission.into(),
            output: Output::default(),
            questions: BTreeMap::new(),
            plans: HashSet::new(),
            stopping: false,
            awaiting_children: false,
            dirty: false,
        };
        let request = Request {
            parent: parent.clone(),
            request_id: args.request_id.clone(),
            method: "task_spawn".into(),
            arguments_fingerprint: Some(arguments_fingerprint(&arguments)?),
            arguments: Value::Null,
            branch_id: id.clone(),
            requested_branch_id: None,
            state: "starting".into(),
            response: None,
            error: None,
            projection: None,
            projection_invalid: false,
        };
        let mut conn = self.db.0.lock();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        write_request(&tx, &request)?;
        write_branch(&tx, &record)?;
        if args.engine == "codex" {
            crate::db::codex_session_service_tier::set_branch(
                &tx,
                &id,
                args.service_tier.as_deref(),
            )?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        inner.runs.insert(
            run_id.clone(),
            Run {
                engine: args.engine.clone(),
                session_id: None,
                workspace_path: workspace,
                permission: permission.into(),
                branch_id: Some(id.clone()),
                leader_eligible: true,
                root_on_start: false,
                root_identity_bound: false,
                root_saved_baseline: None,
                root_foreign_claims: None,
                isolated_resume_session: None,
                launch_pending: true,
                retired: false,
                last_seq: HashMap::new(), settled_turns: HashSet::new(),
            },
        );
        inner.branches.insert(id.clone(), record);
        refresh_parents(&mut inner);
        inner
            .requests
            .insert((key(parent), args.request_id.clone()), request);
        Ok(Reservation::Start((id, run_id)))
    }

    fn sendable_child<'a>(
        &self,
        inner: &'a Inner,
        parent: &LeaderIdentity,
        branch_id: &str,
    ) -> Result<&'a BranchRecord, String> {
        let previous = self.child(inner, parent, branch_id)?;
        if fenced(&previous.branch.state)
            || previous.stopping
            || previous.branch.handoff_to.is_some()
            || self.active(inner, &previous.branch)
            || previous.branch.cost_approval.is_some()
            || previous.branch.state == "awaiting_cost_approval"
        {
            return Err(
                "Collaboration session is still running or being reclaimed; wait or stop it before sending".into(),
            );
        }
        if previous.branch.session_id.is_none() {
            return Err(
                "Collaboration session has no native session identity; inspect it in task management".into(),
            );
        }
        Ok(previous)
    }

    fn reserve_send(
        &self,
        caller: &Caller,
        parent: &LeaderIdentity,
        permission: &str,
        args: &SendArgs,
        arguments: Value,
    ) -> Result<Reservation<(LeaderBranch, String)>, String> {
        let mut inner = self.inner.lock();
        self.authorize(&inner, caller)?;
        if let Some(response) =
            self.replay(&inner, parent, &args.request_id, "task_send", &arguments)?
        {
            return Ok(Reservation::Replay(response));
        }
        let resolved_id = self.resolve_child_id(&inner, parent, &args.branch_id)?;
        let args = &SendArgs { branch_id: resolved_id, ..args.clone() };
        let sampled = self.sendable_child(&inner, parent, &args.branch_id)?.branch.clone();
        // File validation/copying can be slow; keep stop and unrelated task
        // actions responsive, then revalidate authority and physical identity.
        let images = if args.images.is_empty() { Vec::new() } else {
            drop(inner);
            let images = attachments::capture(&args.images, &parent.workspace_path)?;
            inner = self.inner.lock();
            self.authorize(&inner, caller)?;
            if let Some(response) = self.replay(&inner, parent, &args.request_id, "task_send", &arguments)? {
                return Ok(Reservation::Replay(response));
            }
            let current = &self.sendable_child(&inner, parent, &args.branch_id)?.branch;
            if !same_assignment_source(current, &sampled) {
                return Err("Collaboration session changed while its assignment images were being prepared; nothing was sent".into());
            }
            images
        };
        let previous = self.sendable_child(&inner, parent, &args.branch_id)?;
        let cache = self.send_cache(&previous.branch)?;
        if !crate::history::prompt_cache::cache_time_limit_disabled(
            &previous.branch.engine,
            previous.branch.model.as_deref(),
        ) && cost_approval::requires_approval(cache.as_ref(), (self.clock)())
        {
            // History can be large. Release the ledger lock while reading it,
            // then revalidate cancellation, competing sends and the identity.
            let sampled = previous.branch.clone();
            drop(inner);
            let small_context = self.read_small_context(&sampled)?;
            inner = self.inner.lock();
            self.authorize(&inner, caller)?;
            if let Some(response) =
                self.replay(&inner, parent, &args.request_id, "task_send", &arguments)?
            {
                return Ok(Reservation::Replay(response));
            }
            let current = &self.sendable_child(&inner, parent, &args.branch_id)?.branch;
            let unchanged = same_assignment_source(current, &sampled);
            if !unchanged {
                return Err("Collaboration session changed while its cost review was being prepared; nothing was sent".into());
            }
            let small = match small_context.as_ref().filter(|_| unchanged) {
                Some(evidence) => self.small_context_still_matches(current, evidence)?,
                None => false,
            };
            let cache = self.send_cache(current)?;
            if !small && !crate::history::prompt_cache::cache_time_limit_disabled(
                &current.engine, current.model.as_deref(),
            ) && cost_approval::requires_approval(cache.as_ref(), (self.clock)()) {
                let response =
                    self.hold_send(&mut inner, parent, permission, args, &arguments, images, cache)?;
                drop(inner);
                self.emit();
                return Ok(Reservation::Replay(response));
            }
        }
        self.start_send(&mut inner, parent, permission, args, arguments, images)
    }

    fn start_send(
        &self,
        inner: &mut Inner,
        parent: &LeaderIdentity,
        permission: &str,
        args: &SendArgs,
        arguments: Value,
        images: Vec<TaskImage>,
    ) -> Result<Reservation<(LeaderBranch, String)>, String> {
        if (self.launch_admission_paused)() {
            return Err("Host chat is frozen for update; no run was registered".into());
        }
        let previous = self.child(inner, parent, &args.branch_id)?;
        self.spawn_workspace_for_engine(parent, Some(&previous.branch.workspace_path), &previous.branch.engine)?;
        let frozen = delegation::freeze_request(inner, &previous.branch, &args.request_id)?;
        let run_id = uuid::Uuid::new_v4().to_string();
        let mut record = BranchRecord {
            branch: previous.branch.clone(),
            permission: permission.into(),
            output: Output::default(),
            questions: BTreeMap::new(),
            plans: HashSet::new(),
            stopping: false,
            awaiting_children: false,
            dirty: false,
        };
        record.branch.pending_questions.clear();
        record.branch.run_id = Some(run_id.clone());
        record.branch.cost_approval = None;
        record.branch.task = args.message.clone();
        record.branch.images = images;
        record.branch.state = "starting".into();
        record.branch.updated_at = (self.clock)();
        record.branch.last_activity_at = record.branch.updated_at;
        record.branch.result.clear();
        record.branch.result_truncated = false;
        record.branch.error = None;
        delegation::begin(&mut record.branch, &args.request_id);
        let request = Request {
            parent: parent.clone(),
            request_id: args.request_id.clone(),
            method: "task_send".into(),
            arguments_fingerprint: Some(arguments_fingerprint(&arguments)?),
            arguments: Value::Null,
            branch_id: args.branch_id.clone(),
            requested_branch_id: arguments.get("branch_id").and_then(Value::as_str)
                .filter(|id| *id != args.branch_id).map(str::to_owned),
            state: "starting".into(),
            response: None,
            error: None,
            projection: None,
            projection_invalid: false,
        };
        let mut conn = self.db.0.lock();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        if let Some(request) = &frozen { write_request(&tx, request)?; }
        write_request(&tx, &request)?;
        write_branch(&tx, &record)?;
        tx.commit().map_err(|e| e.to_string())?;
        let branch = record.branch.clone();
        inner.runs.insert(
            run_id.clone(),
            Run {
                engine: branch.engine.clone(),
                session_id: branch.session_id.clone(),
                workspace_path: branch.workspace_path.clone(),
                permission: permission.into(),
                branch_id: Some(branch.id.clone()),
                leader_eligible: true,
                root_on_start: false,
                root_identity_bound: false,
                root_saved_baseline: None,
                root_foreign_claims: None,
                isolated_resume_session: None,
                launch_pending: true,
                retired: false,
                last_seq: HashMap::new(), settled_turns: HashSet::new(),
            },
        );
        if let Some(session) = branch.session_id.as_deref() {
            record_pending_root_foreign_claim(inner, &run_id, &branch.engine, session);
        }
        inner.branches.insert(branch.id.clone(), record);
        if let Some(request) = frozen {
            inner.requests.insert((key(&request.parent), request.request_id.clone()), request);
        }
        inner
            .requests
            .insert((key(parent), args.request_id.clone()), request);
        Ok(Reservation::Start((branch, run_id)))
    }

    fn acknowledge(
        &self,
        parent: &LeaderIdentity,
        request_id: &str,
        run_id: &str,
        result: Result<crate::engine::SendResult, String>,
    ) -> Result<Value, String> {
        let mut inner = self.inner.lock();
        let request_key = (key(parent), request_id.into());
        let mut request = inner
            .requests
            .get(&request_key)
            .cloned()
            .ok_or("Launch request is missing")?;
        let branch = &inner
            .branches
            .get(&request.branch_id)
            .ok_or("Launch branch is missing")?
            .branch;
        // Reclamation is authoritative even if launch acknowledgement arrives
        // after process retirement/deletion. Never cache its result or error.
        if branch.state == "reclaimed" || request.state == "reclaimed" {
            let response =
                reclaimed_response(request_id, (branch.state == "reclaimed").then_some(branch))?;
            if let Some(run) = inner.runs.get_mut(run_id) {
                run.launch_pending = false;
            }
            return Ok(response);
        }
        let result = match result {
            Ok(sent) => {
                if let Some(session) = &sent.session_id {
                    let already_bound = inner
                        .runs
                        .get(run_id)
                        .and_then(|run| run.branch_id.as_ref())
                        .and_then(|id| inner.branches.get(id))
                        .is_some_and(|record| record.branch.session_id.as_deref() == Some(session));
                    if already_bound {
                        Ok(sent)
                    } else {
                        self.check_binding(
                            &inner,
                            run_id,
                            &inner
                                .runs
                                .get(run_id)
                                .map(|run| run.engine.clone())
                                .unwrap_or_default(),
                            session,
                        )
                        .map(|_| sent)
                    }
                } else {
                    Ok(sent)
                }
            }
            Err(error) => Err(error),
        };
        if let Some(run) = inner.runs.get_mut(run_id) {
            run.launch_pending = false;
        }
        let record = inner
            .branches
            .get_mut(&request.branch_id)
            .ok_or("Launch branch is missing")?;
        match result {
            Ok(sent) => {
                let sent_session = sent.session_id.clone();
                if record.branch.run_id.as_deref() == Some(run_id) && !fenced(&record.branch.state)
                {
                    if record.branch.session_id.is_none() {
                        record.branch.session_id = sent.session_id;
                    }
                    if record.branch.state == "starting" {
                        record.branch.state = "running".into();
                    }
                }
                request.state = "acknowledged".into();
                delegation::sync(&mut record.branch);
                let mut ack_body = json!({
                    "requestId": request_id,
                    "requestState": "acknowledged",
                    "branch": delegation::response_branch(&request, &record.branch)?,
                });
                if !terminal(&record.branch.state) {
                    ack_body["next"] = Value::String("end_turn_for_wakeup".into());
                }
                request.response = Some(ack_body);
                let response = request.response.clone().unwrap_or(Value::Null);
                let mut conn = self.db.0.lock();
                let tx = conn.transaction().map_err(|e| e.to_string())?;
                write_request(&tx, &request)?;
                write_branch(&tx, record)?;
                tx.commit().map_err(|e| e.to_string())?;
                record.dirty = false;
                inner.requests.insert(request_key, request);
                if let Some(run) = inner.runs.get_mut(run_id) {
                    if run.session_id.is_none() {
                        run.session_id = sent_session;
                    }
                }
                drop(inner);
                self.emit();
                Ok(response)
            }
            Err(error) => {
                if request.response.is_none()
                    && record.branch.run_id.as_deref() == Some(run_id)
                    && !record.stopping
                    && !fenced(&record.branch.state)
                    && !matches!(
                        record.branch.state.as_str(),
                        "completed" | "waiting" | "stopped"
                    )
                {
                    record.branch.state = "failed".into();
                    record.branch.error = Some(error.clone());
                    record.branch.updated_at = (self.clock)();
                    delegation::reconcile_launch_failure(&mut record.branch, request_id, run_id);
                }
                request.state = "failed".into();
                request.error = Some(error.clone());
                let mut conn = self.db.0.lock();
                let tx = conn.transaction().map_err(|e| e.to_string())?;
                write_request(&tx, &request)?;
                write_branch(&tx, record)?;
                tx.commit().map_err(|e| e.to_string())?;
                record.dirty = false;
                inner.requests.insert(request_key, request);
                if let Some(run) = inner.runs.get_mut(run_id) {
                    run.retired = self.processes.get(run_id).is_none();
                }
                drop(inner);
                self.emit();
                Err(error)
            }
        }
    }
}

pub fn init(app: &tauri::AppHandle) -> Result<(), String> {
    let _ = APP_HANDLE.set(app.clone());
    if MANAGER.get().is_some() {
        return Ok(());
    }
    let state = app.state::<crate::AppState>();
    let manager = Arc::new(LeaderManager::new(
        Arc::clone(&state.db),
        Arc::clone(&state.processes),
        state.emitters.clone(),
    )?);
    MANAGER
        .set(Arc::clone(&manager))
        .map_err(|_| "Leader coordinator already initialized".to_string())?;
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(30));
        loop {
            tokio::select! {
                _ = manager.stopped.notified() => break,
                _ = interval.tick() => {
                    if manager.inner.lock().shutdown { break; }
                    // A failed write leaves dirty memory for the next checkpoint;
                    // snapshot/mutations surface persistence errors to callers.
                    let _ = manager.checkpoint();
                }
            }
        }
    });
    Ok(())
}

/// Install a real coordinator over hermetic fixture state. Reclamation reports
/// transcript deletion to `delete` instead of touching history files. The
/// coordinator is process-global: run each caller in its own `--exact` child.
#[cfg(feature = "test-harness")]
#[doc(hidden)]
pub fn install_test_coordinator(
    state: &crate::AppState,
    delete: Arc<dyn Fn(&str, &str) -> Result<(), String> + Send + Sync>,
) -> Result<(), String> {
    let manager = LeaderManager::with_services(
        Arc::clone(&state.db),
        Arc::clone(&state.processes),
        state.emitters.clone(),
        Arc::new(now_ms),
        Arc::new(move |_: &Db, engine: &str, session: &str| delete(engine, session)),
    )?;
    MANAGER
        .set(Arc::new(manager))
        .map_err(|_| "Leader coordinator already initialized".to_string())
}

/// Ledger view for hermetic fixtures: whether the run id is retired.
#[cfg(feature = "test-harness")]
#[doc(hidden)]
pub fn test_run_retired(run_id: &str) -> Option<bool> {
    MANAGER
        .get()?
        .inner
        .lock()
        .runs
        .get(run_id)
        .map(|run| run.retired)
}

/// Exercise a user group action over hermetic coordinator state without a
/// native window. This entry is absent from production builds and MCP tools.
#[cfg(feature = "test-harness")]
#[doc(hidden)]
pub async fn test_group_action(
    state: &crate::AppState,
    root: LeaderIdentity,
    action: &str,
) -> Result<LeaderSnapshot, String> {
    archive::group_action(
        &state.db,
        root.engine,
        root.session_id,
        root.workspace_path,
        action.into(),
    )
    .await
}

fn manager() -> Result<&'static Arc<LeaderManager>, String> {
    MANAGER
        .get()
        .ok_or_else(|| "Leader coordinator is unavailable".into())
}

pub fn shutdown() {
    if let Some(manager) = MANAGER.get() {
        manager.inner.lock().shutdown = true;
        let _ = manager.checkpoint();
        manager.stopped.notify_waiters();
        manager.changed.notify_waiters();
    }
}

pub(crate) fn validate_workspace(db: &Db, workspace: &str) -> Result<(), String> {
    validate_workspace_registration(&db.0.lock(), workspace,
        &crate::settings::read_settings()?.archived_workspaces, false)
}

fn validate_workspace_registration(
    conn: &rusqlite::Connection, workspace: &str, archived: &[String], strict_local: bool,
) -> Result<(), String> {
    let mut stmt = conn.prepare("SELECT id,path,meta FROM workspaces").map_err(|e| e.to_string())?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)))
        .map_err(|e| e.to_string())?.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?;
    drop(stmt);
    let matches: Vec<_> = rows.into_iter().filter(|(_, path, _)| same_workspace(path, workspace)).collect();
    if matches.is_empty() { return Err("Workspace is not a registered local workspace".into()); }
    for (id, _, meta) in matches {
        if archived.contains(&id) { return Err("Workspace is archived".into()); }
        if let Some(raw) = meta {
            let meta: Value =
                serde_json::from_str(&raw).map_err(|_| "Workspace metadata is invalid")?;
            if strict_local && !meta.is_object() { return Err("Workspace metadata is invalid".into()); }
            if meta.get("wsl").is_some() || (strict_local && meta.get("remote").is_some()) {
                return Err("Collaboration sessions do not support WSL or remote workspaces".into());
            }
        }
    }
    if !std::path::Path::new(workspace).is_dir() {
        return Err("Local workspace directory is unavailable".into());
    }
    if strict_local {
        crate::workspace_projects::local_path(workspace)
            .and_then(crate::workspace_projects::identity)?;
    }
    Ok(())
}

pub(crate) fn authorize_task_workspace(
    conn: &rusqlite::Connection, archived: &[String], parent: &str, target: &str,
) -> Result<(), String> {
    validate_workspace_registration(conn, parent, archived, true)?;
    if same_workspace(parent, target) { return Ok(()); }
    validate_workspace_registration(conn, target, archived, true)?;
    Ok(())
}

pub(crate) fn validate_first_root_workspace(
    db: &Db, engine: &str, workspace: &str,
) -> Result<(), String> {
    supported(engine)?;
    validate_workspace(db, workspace)
}

fn validate_parent(db: &Db, parent: &LeaderIdentity, managed: bool) -> Result<(), String> {
    supported(&parent.engine)?;
    text_limit(&parent.session_id, "session_id", 256)?;
    validate_workspace(db, &parent.workspace_path)?;
    let conn = db.0.lock();
    let archived: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM session_archives WHERE engine=?1 AND session_id=?2)",
            params![parent.engine, parent.session_id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if archived {
        return Err("Main session is archived".into());
    }
    let workspace: Option<String> = conn
        .query_row(
            "SELECT workspace_path FROM sessions WHERE engine=?1 AND session_id=?2",
            params![parent.engine, parent.session_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    match workspace {
        Some(path) if same_workspace(&path, &parent.workspace_path) => Ok(()),
        None if managed => Ok(()), // Managed child or verified new root before history scan.
        _ => Err("Main session is not a saved chat in this exact workspace".into()),
    }
}

pub(crate) fn require_main(window: &tauri::WebviewWindow) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Task controls are available only in the main local window".into());
    }
    Ok(())
}

/// The relay supplies the active identity. Execution permission is private to
/// that run and is never used to determine the target's delegation authority.
pub(crate) fn authorize_workspace_tools(caller: &Caller) -> Result<bool, String> {
    let manager = manager()?;
    let inner = manager.inner.lock();
    let (_, permission) = manager.authorize(&inner, caller)?;
    Ok(matches!(permission.as_str(), "auto" | "bypass"))
}

pub(crate) fn notify_collaboration_dispatch() {
    if let Some(manager) = MANAGER.get() {
        manager.emitter.emit_json("collaboration://dispatch-changed", "null");
    }
}

mod parent_messages;
pub(crate) use parent_messages::{managed_parent_message, validate_parent_message, ManagedParent};

fn validate_delegation_lineage(
    inner: &Inner,
    parent: &LeaderIdentity,
    target_workspace: &str,
) -> Result<(), String> {
    let mut depth: usize = 0;
    let mut seen_branches = HashSet::new();
    let mut strict_ancestors: Vec<String> = Vec::new();
    let mut current = parent.clone();
    loop {
        let Some(branch) = inner.branches.values().find(|r| {
            r.branch.state != "reclaimed"
                && r.branch.engine == current.engine
                && r.branch.session_id.as_deref() == Some(current.session_id.as_str())
                && same_workspace(&r.branch.workspace_path, &current.workspace_path)
        }) else {
            break;
        };
        if !seen_branches.insert(branch.branch.id.clone()) {
            return Err("Delegation lineage cycle detected; task_spawn refused".into());
        }
        depth = depth.saturating_add(1);
        let ancestor = identity(
            &branch.branch.parent_engine,
            &branch.branch.parent_session_id,
            branch.branch.parent_workspace(),
        );
        strict_ancestors.push(ancestor.workspace_path.clone());
        current = ancestor;
    }
    if depth >= MAX_DELEGATION_DEPTH {
        return Err(format!(
            "Maximum collaboration delegation depth ({MAX_DELEGATION_DEPTH}) reached; solve this task in the current workspace or report back to the parent session."
        ));
    }
    if !same_workspace(target_workspace, &parent.workspace_path)
        && strict_ancestors
            .iter()
            .any(|ws| same_workspace(ws, target_workspace))
    {
        return Err(
            "Cross-workspace delegation cycle detected: target workspace is already an ancestor in this collaboration chain. Report back or use send_message(intent=\"question\") to ask the upstream session instead of spawning a cycle."
                .into(),
        );
    }
    Ok(())
}

fn branch_has_active_children(inner: &Inner, branch: &LeaderBranch) -> bool {
    let Some(session_id) = branch.session_id.as_deref() else {
        return false;
    };
    let me = identity(&branch.engine, session_id, &branch.workspace_path);
    inner.branches.values().any(|child| {
        child.branch.id != branch.id
            && belongs(&child.branch, &me)
            && !fenced(&child.branch.state)
            && !terminal(&child.branch.state)
            && !child.stopping
            && child.branch.handoff_to.is_none()
            && archive::ensure_available(
                inner,
                &child.branch.engine,
                child.branch.session_id.as_deref().unwrap_or_default(),
                Some(&child.branch.id),
            )
            .is_ok()
    })
}

fn branch_still_waiting_for_children(
    inner: &Inner,
    conn: &rusqlite::Connection,
    branch: &LeaderBranch,
) -> bool {
    if branch_has_active_children(inner, branch) {
        return true;
    }
    let Some(session_id) = branch.session_id.as_deref() else {
        return false;
    };
    let me = identity(&branch.engine, session_id, &branch.workspace_path);
    parent_wakeup::has_undelivered_for_parent(conn, inner, &me)
}

impl LeaderManager {
    pub(super) fn run_registered(&self, run_id: &str) -> bool {
        self.inner.lock().runs.contains_key(run_id)
    }

    pub(super) fn settle_orphaned_awaiting_children(&self) {
        let mut inner = self.inner.lock();
        let candidates: Vec<String> = {
            let conn = self.db.0.lock();
            inner
                .branches
                .values()
                .filter(|record| {
                    record.awaiting_children
                        && !record.stopping
                        && record.branch.state == "running"
                        && !self.active(&inner, &record.branch)
                        && !branch_still_waiting_for_children(&inner, &conn, &record.branch)
                })
                .map(|record| record.branch.id.clone())
                .collect()
        };
        if candidates.is_empty() {
            return;
        }
        let now = (self.clock)();
        let mut drain_ids = Vec::new();
        for id in candidates {
            if let Some(record) = inner.branches.get_mut(&id) {
                record.awaiting_children = false;
                record.branch.state = "completed".into();
                record.branch.updated_at = now;
                delegation::sync(&mut record.branch);
                record.dirty = true;
                let _ = self.save(record);
                if !record.branch.queued_sends.is_empty() {
                    drain_ids.push(id);
                }
            }
        }
        drop(inner);
        self.emit();
        for bid in drain_ids {
            self.maybe_schedule_queued_drain(bid);
        }
    }
}

fn role(child: bool) -> String {
    let isolated = crate::collaboration_policy::auto_native_role_isolation();
    let description = if child {
        if isolated {
            "You are the collaboration session for this assignment. Work in your assigned workspace. Write progress and your final report in normal assistant output. End with a JSON object in a ```json fenced block containing summary (string), artifacts and evidence (arrays of objects with path and optional version), acceptance (string) and unresolved (string). List every file you created or modified in artifacts, as a path relative to your assigned workspace or an absolute path. The host supplies the status and delivers a bounded receipt through task_list/task_wait. Keep raw logs and images in the workspace. Do not call send_message to report progress or completion. task_send goes from the main session to its assigned collaboration session. Use send_message with intent=\"question\" when an actual decision requires a reply from the main session, including when you find the assignment's premises wrong or in conflict with another workspace's deliverable; stop instead of working around it. Human approvals remain in this chat."
        } else {
            "You are the collaboration session for this assignment. Work directly in your assigned workspace. If a sub-problem belongs to another atomic workspace for its own skills, rules or files, you may dispatch a nested collaboration session with task_spawn(workspace_path=...) and end your turn to wait for its completion before delivering your final report. Write progress and your final report in normal assistant output. End with a JSON object in a ```json fenced block containing summary (string), artifacts and evidence (arrays of objects with path and optional version), acceptance (string) and unresolved (string). List every file you created or modified in artifacts, as a path relative to your assigned workspace or an absolute path. The host supplies the status and delivers a bounded receipt through task_list/task_wait. Keep raw logs and images in the workspace. Do not call send_message to report progress or completion. task_send goes from the main session to its assigned collaboration session. Use send_message with intent=\"question\" when an actual decision requires a reply from the main session, including when you find the assignment's premises wrong or in conflict with another workspace's deliverable; stop instead of working around it. Human approvals remain in this chat."
        }
    } else if isolated {
        "You are the main session. Coordinate decisions, integration and acceptance. Use workspace_read for bounded evidence and workspace_write for documents in your workspace. Use workspace_dispatch with the concrete target path, goal and acceptance for a production action or work in another workspace. A human can review the dispatch card. Check the delivered evidence."
    } else {
        "You are the main session. Solve tasks directly in your current workspace with native tools when they can be handled atomically here. Only when work belongs to another atomic workspace (for its own skills, prompts, rules or files) or benefits from parallel/context isolation, dispatch a collaboration session with task_spawn(workspace_path=...) and verify its delivered result."
    };
    format!("{description} Every collaboration session receives its assignment and shares workspace files in its assigned directory. Specify each assignment's write scope and keep one writer per file or deliverable. Manage only collaboration sessions assigned by this session. Existing chats remain independent. Use task_wait to collect results. TTL expiry prompts inspection. Completion preserves conversations.")
}

pub(crate) fn unscoped_task_instructions() -> String { role(false) }

pub(crate) fn owned_task_instructions() -> String {
    format!("This main session has active collaboration responsibilities and retains its CC GUI task controls.\n\n{}", role(false))
}

pub(crate) fn managed_child_instructions() -> String { role(true) }

/// Read-only snapshot of the Leader presentation properties a parent session
/// receives on an ordinary local GUI turn, used by forked `/btw` and
/// `/sidechat` runs to keep their prompt cache prefix identical to the parent
/// without registering as a Leader run or granting task authority.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ParentPresentationProfile {
    pub instructions: Option<String>,
    pub has_task_tools: bool,
    pub is_managed_child: bool,
}

pub(crate) fn parent_presentation_profile(
    engine: &str,
    parent_session_id: &str,
    workspace_path: &str,
) -> ParentPresentationProfile {
    if !matches!(engine, "claude" | "codex" | "agy" | "cursor") || parent_session_id.trim().is_empty() {
        return ParentPresentationProfile::default();
    }
    let Some(manager) = MANAGER.get() else {
        return ParentPresentationProfile::default();
    };
    let inner = manager.inner.lock();
    if let Some(record) = inner.branches.values().find(|record| {
        record.branch.engine == engine && record.branch.session_id.as_deref() == Some(parent_session_id)
    }) {
        let has_task_tools = !inner.shutdown && !fenced(&record.branch.state) && !record.stopping;
        return ParentPresentationProfile {
            instructions: Some(role(true)),
            has_task_tools,
            is_managed_child: true,
        };
    }
    let parent = identity(engine, parent_session_id, workspace_path);
    let owns_tasks = inner
        .branches
        .values()
        .any(|record| record.branch.state != "reclaimed" && belongs(&record.branch, &parent));
    ParentPresentationProfile {
        instructions: Some(if owns_tasks {
            owned_task_instructions()
        } else {
            role(false)
        }),
        has_task_tools: !inner.shutdown,
        is_managed_child: false,
    }
}

/// Read-only lookup of a managed collaboration branch ID for a saved session.
pub(crate) fn managed_branch_id_for_session(
    db: &Db,
    engine: &str,
    session_id: &str,
) -> Result<Option<String>, String> {
    let sid = session_id.trim();
    if sid.is_empty() || !matches!(engine, "claude" | "codex" | "agy" | "cursor") {
        return Ok(None);
    }
    let conn = db.0.lock();
    let has_table: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='leader_branches')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if !has_table {
        return Ok(None);
    }
    conn.query_row(
        "SELECT id FROM leader_branches WHERE engine=?1 AND session_id=?2 LIMIT 1",
        params![engine, sid],
        |row| row.get(0),
    )
    .optional()
    .map_err(|error| error.to_string())
}

pub(crate) fn run_owns_tasks(run_id: &str) -> bool {
    MANAGER.get().is_some_and(|manager| {
        let inner = manager.inner.lock();
        let Some(run) = inner.runs.get(run_id).filter(|run| !run.retired && run.leader_eligible) else { return false; };
        run.session_id.as_deref().is_some_and(|session| {
            let parent = identity(&run.engine, session, &run.workspace_path);
            inner.branches.values().any(|record| record.branch.state != "reclaimed" && belongs(&record.branch, &parent))
        })
    })
}

/// Detached workers cannot initialize/migrate the coordinator or quietly resume
/// a managed chat without its Leader integration. All checks here are read-only.
pub(crate) fn validate_worker_session(
    db: &Db,
    engine: &str,
    session_id: Option<&str>,
) -> Result<(), String> {
    if !matches!(engine, "claude" | "codex" | "agy" | "cursor") { return Ok(()); }
    validate_host_worker_session(db, engine, session_id)?;
    let conn = db.0.lock();
    if let Some(session) = session_id {
        let managed: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM leader_branches WHERE engine=?1 AND session_id=?2)",
            params![engine, session], |row| row.get(0),
        ).map_err(|error| error.to_string())?;
        if managed { return Err("Detached worker does not support managed Leader chats".into()); }
    }
    Ok(())
}

pub(crate) fn validate_host_worker_session(
    db: &Db, engine: &str, session_id: Option<&str>,
) -> Result<(), String> {
    worker_handoff::validate_host_worker_session(db, engine, session_id)
}

#[cfg(test)]
fn validate_detached_worker_session(
    db: &Db, run_id: &str, engine: &str, session_id: Option<&str>,
    workspace_path: &str, managed_branch_id: Option<&str>,
) -> Result<(), String> {
    detached_worker_presentation(
        db, run_id, engine, session_id, workspace_path, managed_branch_id,
    ).map(|_| ())
}

/// Validate the native launch reservation and freeze its presentation metadata
/// before the detached worker writes any immutable journal events.
pub(crate) fn detached_worker_presentation(
    db: &Db, run_id: &str, engine: &str, session_id: Option<&str>,
    workspace_path: &str, managed_branch_id: Option<&str>,
) -> Result<Option<Value>, String> {
    worker_handoff::detached_worker_presentation(
        db, run_id, engine, session_id, workspace_path, managed_branch_id,
    )
}

#[cfg(test)]
mod worker_schema_tests {
    use super::*;

    #[test]
    fn v4_reads_and_rewrites_v3_records_without_handoff_fields_or_data_loss() {
        let descriptor = schema_contract_descriptor();
        let mut old_branch = descriptor["branchRecord"].clone();
        old_branch.as_object_mut().unwrap().shift_remove("handoffTo");
        old_branch.as_object_mut().unwrap().shift_remove("handoffFrom");
        old_branch["id"] = json!("legacy-branch");
        old_branch["state"] = json!("completed");
        old_branch["task"] = json!("保留原任务 🧭\n```rust\nlet n = 1;\n```");
        old_branch["result"] = json!("旧结果及引用 [source](https://example.test/source)");
        let branch: LeaderBranch = serde_json::from_value(old_branch.clone()).unwrap();
        assert!(branch.handoff_to.is_none());
        assert!(branch.handoff_from.is_none());
        let mut old_request = descriptor["requestRecord"].clone();
        old_request.as_object_mut().unwrap().shift_remove("requested_branch_id");
        old_request["request_id"] = json!("legacy-request");
        old_request["branch_id"] = json!("legacy-branch");
        old_request["state"] = json!("acknowledged");
        old_request["arguments"] = json!({"branch_id":"legacy-branch", "message":"继续 🧭"});
        old_request["response"] = json!({"saved":"原始响应", "nested":[1,true,null]});
        let request: Request = serde_json::from_value(old_request.clone()).unwrap();
        assert!(request.requested_branch_id.is_none());

        let db = Db::open_in_memory().unwrap();
        ensure_schema(&db).unwrap();
        let conn = db.0.lock();
        write_branch(&conn, &BranchRecord {
            branch, permission: "manual".into(), output: Output::default(),
            questions: BTreeMap::new(), plans: HashSet::new(), stopping: false, awaiting_children: false, dirty: false,
        }).unwrap();
        write_request(&conn, &request).unwrap();
        let saved_branch: String = conn.query_row(
            "SELECT record_json FROM leader_branches WHERE id='legacy-branch'", [], |row| row.get(0),
        ).unwrap();
        let saved_request: String = conn.query_row(
            "SELECT record_json FROM leader_requests WHERE request_id='legacy-request'", [], |row| row.get(0),
        ).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&saved_branch).unwrap(), old_branch);
        assert_eq!(serde_json::from_str::<Value>(&saved_request).unwrap(), old_request);
    }

    #[test]
    fn worker_rejects_legacy_schema_without_migrating_it() {
        let db = Db(parking_lot::Mutex::new(rusqlite::Connection::open_in_memory().unwrap()));
        db.0.lock().execute_batch("CREATE TABLE leader_roles(engine TEXT, session_id TEXT, workspace_path TEXT);").unwrap();
        let schema = || db.0.lock().query_row(
            "SELECT group_concat(sql, ';') FROM sqlite_master WHERE sql IS NOT NULL", [],
            |row| row.get::<_, String>(0),
        ).unwrap();
        let before = schema();
        assert!(validate_worker_session(&db, "claude", Some("session-1")).is_err());
        assert_eq!(schema(), before);
    }

    #[test]
    fn worker_accepts_ordinary_parents_and_legacy_roles_but_not_managed_children() {
        let db = Db(parking_lot::Mutex::new(rusqlite::Connection::open_in_memory().unwrap()));
        ensure_schema(&db).unwrap();
        for engine in ["codex", "agy"] {
            assert!(validate_worker_session(&db, engine, None).is_ok());
            assert!(validate_worker_session(&db, engine, Some("ordinary")).is_ok());
            db.0.lock().execute(
                "INSERT INTO leader_roles(engine,session_id,workspace_path,enabled) VALUES(?1,'leader','fixture',1)", [engine],
            ).unwrap();
            assert!(validate_worker_session(&db, engine, Some("leader")).is_ok());
            db.0.lock().execute("INSERT INTO leader_branches(id,parent_engine,parent_session_id,workspace_path,engine,session_id,state,record_json,permission)
                VALUES(?1,?1,'leader','fixture',?1,'child','completed','{}','manual')", [engine]).unwrap();
            assert!(validate_worker_session(&db, engine, Some("leader")).is_ok());
            assert!(validate_worker_session(&db, engine, Some("child")).unwrap_err().contains("does not support"));
        }
    }
}

pub fn prepare_run(
    db: &Db,
    run_id: &str,
    engine: &str,
    session_id: Option<&str>,
    workspace_path: &str,
    permission: Option<&str>,
) -> Result<Option<String>, String> {
    let Some(manager) = MANAGER.get() else {
        ensure_schema(db)?;
        if let Some(session) = session_id {
            archive::ensure_not_archived(&db.0.lock(), engine, session)?;
        }
        return Ok(None);
    };
    manager.prepare(run_id, engine, session_id, workspace_path, permission)
}

pub(crate) fn prepare_worker_run(
    db: &Db, run_id: &str, engine: &str, session_id: Option<&str>,
    workspace_path: &str, permission: Option<&str>,
) -> Result<(), String> {
    validate_host_worker_session(db, engine, session_id)?;
    let Some(manager) = MANAGER.get() else {
        return validate_worker_session(db, engine, session_id);
    };
    let entry = manager.processes.get(run_id).ok_or("Worker has no trusted run reservation")?;
    if entry.pid != 0 || entry.child.is_some() || entry.killed.load(std::sync::atomic::Ordering::SeqCst) {
        return Err("Worker does not own an active new run reservation".into());
    }
    manager.prepare(run_id, engine, session_id, workspace_path,
        permission.filter(|value| !value.trim().is_empty()))?;
    Ok(())
}

pub(crate) fn capture_worker_registration(run_id: &str) -> Result<Option<WorkerTaskRegistration>, String> {
    match MANAGER.get() {
        Some(manager) => manager.try_capture_worker_registration(run_id),
        None => Ok(None),
    }
}

pub(crate) fn restore_worker_registration(registration: &WorkerTaskRegistration) -> Result<(), String> {
    manager()?.restore_worker_registration(registration)
}

/// Whether an admitted run belongs to a collaboration session, launched by its
/// main session or sent from the collaboration session's own tab. A run's branch never changes
/// after `prepare_run`.
pub fn is_managed_child(run_id: &str) -> bool {
    crate::host_chat::worker_is_managed_child(run_id) || MANAGER.get().is_some_and(|manager| {
        manager
            .inner
            .lock()
            .runs
            .get(run_id)
            .is_some_and(|run| run.branch_id.is_some())
    })
}

pub fn managed_child_branch_id(run_id: &str) -> Option<String> {
    if let Some(id) = crate::host_chat::worker_managed_branch_id(run_id) {
        return Some(id);
    }
    MANAGER
        .get()?
        .inner
        .lock()
        .runs
        .get(run_id)
        .and_then(|run| run.branch_id.clone())
}

/// Delivery may happen after the producing process or host has restarted.
/// Use the durable collaboration session identity, never titles or whether a chat owns tasks.
pub(crate) fn is_managed_child_session(
    db: &Db,
    engine: &str,
    session_id: &str,
    workspace_path: &str,
) -> Result<bool, String> {
    let conn = db.0.lock();
    let mut query = conn.prepare(
        "SELECT workspace_path FROM leader_branches WHERE engine=?1 AND session_id=?2",
    ).map_err(|error| error.to_string())?;
    let rows = query.query_map(params![engine, session_id], |row| row.get::<_, String>(0))
        .map_err(|error| error.to_string())?;
    for row in rows {
        if same_workspace(&row.map_err(|error| error.to_string())?, workspace_path) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A managed worker must finish its native identity handshake before a host
/// switch; otherwise history scanning can race the first ownership binding.
pub(crate) fn managed_worker_is_starting(run_id: &str) -> bool {
    MANAGER.get().is_some_and(|manager| manager.managed_worker_is_starting(run_id))
}

/// Presentation capability only. Tool dispatch still verifies the active caller.
/// Read after prepare_run so first-turn roots need no saved session identity.
pub(crate) fn run_has_task_capability(run_id: &str) -> bool {
    MANAGER.get().is_some_and(|manager| manager.run_has_task_capability(run_id))
}

impl LeaderManager {
    fn run_has_task_capability(&self, run_id: &str) -> bool {
        let inner = self.inner.lock();
        let Some(run) = inner.runs.get(run_id) else { return false; };
        if inner.shutdown || run.retired || !run.leader_eligible { return false; }
        if let Some(id) = &run.branch_id {
            return inner.branches.get(id).is_some_and(|record| !fenced(&record.branch.state) && !record.stopping);
        }
        self.processes.get(run_id).is_some_and(|entry| !entry.killed.load(std::sync::atomic::Ordering::SeqCst))
    }
}

/// Independent sinks and constrained/remote sends own no Leader capability,
/// but their launch must share the coordinator's retirement and identity fence.
pub fn prepare_isolated_run(
    db: &Db,
    run_id: &str,
    engine: &str,
    session_id: Option<&str>,
    workspace_path: &str,
    launch_marker: &Arc<std::sync::atomic::AtomicBool>,
) -> Result<(), String> {
    if !matches!(engine, "claude" | "codex" | "agy" | "cursor") {
        return Ok(());
    }
    if let Some(manager) = MANAGER.get() {
        return manager.prepare_isolated(run_id, engine, session_id, workspace_path, launch_marker);
    }
    // Fail closed against the durable ledger before the live coordinator is
    // installed (also used by hermetic send-path fixtures).
    ensure_schema(db)?;
    if let Some(session) = session_id {
        let conn = db.0.lock();
        archive::ensure_not_archived(&conn, engine, session)?;
        let managed: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM leader_branches WHERE engine=?1 AND session_id=?2)
             OR EXISTS(SELECT 1 FROM leader_branches WHERE parent_engine=?1 AND parent_session_id=?2 AND state!='reclaimed')",
            params![engine, session], |row| row.get(0),
        ).map_err(|error| error.to_string())?;
        if managed {
            return Err("An isolated agent cannot resume a managed Leader chat".into());
        }
    }
    Ok(())
}

/// A native identity another live run has validated but not yet claimed.
fn pending_claim(inner: &Inner, engine: &str, session: &str, except_run: &str) -> bool {
    inner
        .pending_bindings
        .iter()
        .any(|(run, (e, s))| run != except_run && e == engine && s == session)
}

fn record_pending_root_foreign_claim(inner: &mut Inner, owner: &str, engine: &str, session: &str) {
    for (run_id, run) in &mut inner.runs {
        if run_id != owner && run.root_on_start && !run.retired && run.engine == engine {
            if let Some(claims) = &mut run.root_foreign_claims {
                claims.insert(session.into());
            }
        }
    }
}

impl LeaderManager {
    fn isolated_identity_available(
        &self,
        inner: &Inner,
        run_id: &str,
        engine: &str,
        session: Option<&str>,
    ) -> Result<(), String> {
        if inner.shutdown {
            return Err("Leader coordinator is shutting down".into());
        }
        let Some(session) = session else {
            return Ok(());
        };
        archive::ensure_available(inner, engine, session, None)?;
        if inner.retiring.contains(&(engine.into(), session.into())) {
            return Err("This chat is being archived or deleted".into());
        }
        if pending_claim(inner, engine, session, run_id) {
            return Err("Another run is still binding this native session".into());
        }
        // Native session identity is global to an engine; a workspace alias
        // must not bypass ownership, including reclaimed child tombstones.
        let managed = inner
            .leaders
            .keys()
            .any(|(e, s, _)| e == engine && s == session)
            || inner.branches.values().any(|record| {
                let branch = &record.branch;
                (branch.engine == engine && branch.session_id.as_deref() == Some(session))
                    || (branch.parent_engine == engine
                        && branch.parent_session_id == session
                        && branch.state != "reclaimed")
            });
        if managed {
            return Err("An isolated agent cannot resume a managed Leader chat".into());
        }
        Ok(())
    }

    fn ensure_no_isolated_run(
        &self,
        inner: &Inner,
        engine: &str,
        session: &str,
    ) -> Result<(), String> {
        let pending = inner.pending_bindings.iter().any(|(id, (e, s))| {
            e == engine
                && s == session
                && inner.runs.get(id).is_some_and(|run| !run.leader_eligible)
        });
        if pending
            || inner.runs.iter().any(|(id, run)| {
                !run.leader_eligible
                    && run.engine == engine
                    && (run.session_id.as_deref() == Some(session)
                        || run.isolated_resume_session.as_deref() == Some(session))
                    && !run.retired
                    && (run.launch_pending || self.processes.get(id).is_some())
            })
        {
            return Err(
                "Stop isolated agent runs before enabling or binding a managed Leader chat".into(),
            );
        }
        Ok(())
    }

    fn prepare_isolated(
        &self,
        run_id: &str,
        engine: &str,
        session_id: Option<&str>,
        workspace_path: &str,
        launch_marker: &Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<(), String> {
        let mut inner = self.inner.lock();
        self.isolated_identity_available(&inner, run_id, engine, session_id)?;
        if let Some(entry) = self.processes.get(run_id) {
            if entry.pid != 0 || entry.child.is_some() || !Arc::ptr_eq(&entry.killed, launch_marker)
            {
                return Err("Isolated launch does not own its new run reservation".into());
            }
        }
        if let Some(run) = inner.runs.get(run_id) {
            // Independent clients may retry a completed request id. Preserve
            // that behavior without ever reusing a trusted/managed run id.
            // Registry removal precedes old finish(). Until the ledger says
            // retired, that old finish may still arrive and must not retire a retry.
            if run.leader_eligible || !run.retired {
                return Err(
                    "Run identity was already registered with different details or retired".into(),
                );
            }
        }
        inner.runs.insert(
            run_id.into(),
            Run {
                engine: engine.into(),
                session_id: session_id.map(str::to_string),
                workspace_path: workspace_path.into(),
                permission: "auto".into(),
                branch_id: None,
                leader_eligible: false,
                root_on_start: false,
                root_identity_bound: false,
                root_saved_baseline: None,
                root_foreign_claims: None,
                isolated_resume_session: session_id.map(str::to_string),
                launch_pending: true,
                retired: false,
                last_seq: HashMap::new(), settled_turns: HashSet::new(),
            },
        );
        if let Some(session) = session_id {
            record_pending_root_foreign_claim(&mut inner, run_id, engine, session);
        }
        if inner.runs.len() > 2048 {
            inner
                .runs
                .retain(|_, run| !run.retired || run.branch_id.is_some());
        }
        Ok(())
    }

    #[cfg(test)]
    fn prepare_first_root(
        &self,
        run_id: &str,
        engine: &str,
        workspace: &str,
        permission: Option<&str>,
        launch_marker: &Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<String, String> {
        supported(engine)?;
        let mut inner = self.inner.lock();
        if inner.shutdown {
            return Err("Leader coordinator is shutting down".into());
        }
        let entry = self.processes.get(run_id)
            .ok_or("First-turn Leader launch has no owned run reservation")?;
        if entry.pid != 0 || entry.child.is_some()
            || !Arc::ptr_eq(&entry.killed, launch_marker)
            || entry.killed.load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err("First-turn Leader launch does not own an active new run reservation".into());
        }
        if inner.runs.contains_key(run_id) {
            return Err("First-turn Leader run identity was already registered".into());
        }
        let permission = permission.unwrap_or("auto");
        if !matches!(permission, "auto" | "manual" | "plan" | "bypass") {
            return Err("Unknown trusted launch permission".into());
        }
        let baseline = {
            let conn = self.db.0.lock();
            let mut query = conn.prepare(
                "SELECT session_id FROM sessions WHERE engine=?1
                 UNION SELECT session_id FROM session_archives WHERE engine=?1",
            ).map_err(|e| e.to_string())?;
            let rows = query.query_map([engine], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<HashSet<_>, _>>().map_err(|e| e.to_string())?
        };
        let foreign_claims = inner.runs.values().filter(|run| run.engine == engine)
            .flat_map(|run| run.session_id.iter().chain(run.isolated_resume_session.iter()))
            .chain(inner.pending_bindings.values().filter(|(e, _)| e == engine).map(|(_, session)| session))
            .cloned().collect();
        inner.runs.insert(run_id.into(), Run {
            engine: engine.into(), session_id: None, workspace_path: workspace.into(),
            permission: permission.into(), branch_id: None, leader_eligible: true,
            root_on_start: true, root_identity_bound: false,
            root_saved_baseline: Some(Arc::new(baseline)),
            root_foreign_claims: Some(foreign_claims), isolated_resume_session: None,
            launch_pending: true, retired: false, last_seq: HashMap::new(), settled_turns: HashSet::new(),
        });
        if inner.runs.len() > 2048 {
            inner.runs.retain(|_, run| !run.retired || run.branch_id.is_some());
        }
        Ok(role(false))
    }

    fn prepare(
        &self,
        run_id: &str,
        engine: &str,
        session_id: Option<&str>,
        workspace_path: &str,
        permission: Option<&str>,
    ) -> Result<Option<String>, String> {
        if !matches!(engine, "claude" | "codex" | "agy" | "cursor") {
            return Ok(None);
        }
        let mut inner = self.inner.lock();
        if inner.shutdown {
            return Err("Leader coordinator is shutting down".into());
        }
        if let Some(session) = session_id {
            archive::ensure_available(&inner, engine, session, None)?;
        }
        if let Some(branch_id) = inner
            .runs
            .get(run_id)
            .and_then(|run| run.branch_id.as_deref())
        {
            archive::ensure_available(
                &inner,
                engine,
                session_id.unwrap_or_default(),
                Some(branch_id),
            )?;
        }
        if session_id
            .is_some_and(|session| inner.retiring.contains(&(engine.into(), session.into())))
        {
            return Err("This chat is being archived or deleted".into());
        }
        // Until commit, a child's first identity is not yet in its branch:
        // a GUI resume would otherwise slip past the managed-branch lookup.
        if session_id.is_some_and(|session| {
            inner.pending_bindings.iter().any(|(id, (e, s))| {
                id != run_id
                    && e == engine
                    && s == session
                    && inner
                        .runs
                        .get(id)
                        .is_some_and(|run| run.branch_id.is_some() || run.root_on_start)
            })
        }) {
            return Err("A managed chat is still binding this native session".into());
        }
        let registered = inner.runs.get(run_id).and_then(|r| r.branch_id.clone());
        let branch_id = registered.or_else(|| {
            session_id.and_then(|session| {
                inner
                    .branches
                    .values()
                    .find(|r| {
                        r.branch.engine == engine && r.branch.session_id.as_deref() == Some(session)
                    })
                    .map(|r| r.branch.id.clone())
            })
        });
        if let Some(id) = &branch_id {
            let record = inner.branches.get(id).ok_or("Managed branch is missing")?;
            if record.branch.engine != engine
                || !same_workspace(&record.branch.workspace_path, workspace_path)
                || (record.branch.session_id.is_some()
                    && record.branch.session_id.as_deref() != session_id)
            {
                return Err("Managed run identity does not match its branch".into());
            }
            self.spawn_workspace_for_engine(&identity(&record.branch.parent_engine,
                &record.branch.parent_session_id, record.branch.parent_workspace()),
                Some(&record.branch.workspace_path), &record.branch.engine)?;
            if fenced(&record.branch.state) || record.stopping {
                return Err("This branch is being retired or has been reclaimed".into());
            }
            if record.branch.cost_approval.is_some() || record.branch.state == "awaiting_cost_approval" {
                return Err("This branch is awaiting human cost approval; approve or cancel the pending request first".into());
            }
            if record.branch.handoff_to.is_some() {
                return Err("This collaboration session was handed off; continue its successor through the main session".into());
            }
            if record.branch.run_id.as_deref() != Some(run_id)
                && self.active(&inner, &record.branch)
            {
                return Err("This managed branch already has an active run".into());
            }
        }
        let permission = permission.unwrap_or("auto");
        if !matches!(permission, "auto" | "manual" | "plan" | "bypass") {
            return Err("Unknown trusted launch permission".into());
        }
        if let Some(existing) = inner.runs.get(run_id) {
            if existing.retired
                || !existing.leader_eligible
                || existing.engine != engine
                || !same_workspace(&existing.workspace_path, workspace_path)
                || existing.session_id.as_deref() != session_id
            {
                return Err(
                    "Run identity was already registered with different details or retired".into(),
                );
            }
        }
        let root_on_start = branch_id.is_none() && session_id.is_none();
        let root_identity_bound = inner.runs.get(run_id).is_some_and(|run| run.root_identity_bound)
            || (branch_id.is_none() && session_id.is_some());
        let root_saved_baseline = if root_on_start {
            if let Some(baseline) = inner.runs.get(run_id).and_then(|run| run.root_saved_baseline.clone()) {
                Some(baseline)
            } else {
                let conn = self.db.0.lock();
                let mut query = conn.prepare("SELECT session_id FROM sessions WHERE engine=?1 UNION SELECT session_id FROM session_archives WHERE engine=?1")
                    .map_err(|e| e.to_string())?;
                let ids = query.query_map([engine], |row| row.get::<_, String>(0)).map_err(|e| e.to_string())?
                    .collect::<Result<HashSet<_>, _>>().map_err(|e| e.to_string())?;
                Some(Arc::new(ids))
            }
        } else { None };
        let root_foreign_claims = if root_on_start {
            Some(inner.runs.get(run_id).and_then(|run| run.root_foreign_claims.clone()).unwrap_or_else(|| {
                inner.runs.iter().filter(|(id, run)| id.as_str() != run_id && run.engine == engine)
                    .flat_map(|(_, run)| run.session_id.iter().chain(run.isolated_resume_session.iter()))
                    .chain(inner.pending_bindings.iter().filter(|(id, (e, _))| id.as_str() != run_id && e == engine).map(|(_, (_, session))| session))
                    .cloned().collect()
            }))
        } else { None };
        inner.runs.insert(
            run_id.into(),
            Run {
                engine: engine.into(),
                session_id: session_id.map(str::to_string),
                workspace_path: workspace_path.into(),
                permission: permission.into(),
                branch_id: branch_id.clone(),
                leader_eligible: true,
                root_on_start,
                root_identity_bound,
                root_saved_baseline,
                root_foreign_claims,
                isolated_resume_session: None,
                launch_pending: true,
                retired: false,
                last_seq: HashMap::new(), settled_turns: HashSet::new(),
            },
        );
        if let Some(session) = session_id {
            record_pending_root_foreign_claim(&mut inner, run_id, engine, session);
        }
        if let Some(id) = branch_id {
            let record = inner
                .branches
                .get_mut(&id)
                .ok_or("Managed branch is missing")?;
            if record.branch.run_id.as_deref() != Some(run_id) {
                delegation::transfer_pending(&mut record.branch, run_id);
                record.branch.run_id = Some(run_id.into());
                record.branch.result.clear();
                record.branch.result_truncated = false;
                record.branch.error = None;
                record.output = Output::default();
                record.questions.clear();
                record.branch.pending_questions.clear();
                record.plans.clear();
            }
            record.awaiting_children = false;
            record.permission = permission.into();
            record.branch.state = "starting".into();
            record.branch.updated_at = (self.clock)();
            self.save(record)?;
        }
        // Bound unrelated finished-run identities, while keeping every managed
        // run tombstone to fence late output after reclamation.
        if inner.runs.len() > 2048 {
            inner
                .runs
                .retain(|_, r| !r.retired || r.branch_id.is_some());
        }
        let child = inner.runs.get(run_id).and_then(|r| r.branch_id.as_ref()).is_some();
        let owns_tasks = session_id.is_some_and(|session| {
            let parent = identity(engine, session, workspace_path);
            inner.branches.values().any(|record| record.branch.state != "reclaimed" && belongs(&record.branch, &parent))
        });
        Ok(Some(if child { role(true) } else if owns_tasks { owned_task_instructions() } else { role(false) }))
    }
}

pub fn observe_event(event: &mut Value) {
    if let Some(manager) = MANAGER.get() {
        manager.observe(event);
    }
}

/// How a reader may use a native identity that passed validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionBinding {
    /// Adopt and announce the identity.
    Adopt,
    /// A collaboration session's first identity arrived after its reclamation began. Record it
    /// so the reclaim deletes that transcript, but never adopt or announce it.
    CleanupOnly,
}

const INACTIVE_MANAGED_BINDING: &str =
    "Native session binding does not match an active managed run";

/// Validate and reserve a native identity before the reader claims its
/// registry alias. The reader must follow with commit_session_binding once it
/// owns the alias, or release_session_binding when that claim fails.
pub fn reserve_session_binding(
    run_id: &str,
    engine: &str,
    session_id: &str,
) -> Result<SessionBinding, String> {
    match MANAGER.get() {
        Some(manager) => manager.bind_session(run_id, engine, session_id),
        None => Ok(SessionBinding::Adopt),
    }
}

pub fn commit_session_binding(run_id: &str, engine: &str, session_id: &str) -> Result<(), String> {
    if let Some(manager) = MANAGER.get() {
        return manager.commit_binding(run_id, engine, session_id);
    }
    Ok(())
}

pub fn release_session_binding(run_id: &str, engine: &str, session_id: &str) {
    if let Some(manager) = MANAGER.get() {
        manager.release_binding(run_id, engine, session_id);
    }
}

/// A failed first identity must never be retried by a late engine frame under
/// the original intent. The user may launch a new fresh draft attempt instead.
pub fn reject_first_root_binding(run_id: &str) {
    if let Some(manager) = MANAGER.get() {
        let mut inner = manager.inner.lock();
        if inner.runs.get(run_id).is_some_and(|run| run.root_on_start) {
            inner.pending_bindings.remove(run_id);
            if let Some(run) = inner.runs.get_mut(run_id) {
                run.root_on_start = false;
                run.root_saved_baseline = None;
                run.root_foreign_claims = None;
                run.leader_eligible = false;
                run.retired = true;
                run.launch_pending = false;
            }
        }
    }
}

impl LeaderManager {
    fn bind_session(
        &self,
        run_id: &str,
        engine: &str,
        session: &str,
    ) -> Result<SessionBinding, String> {
        let mut inner = self.inner.lock();
        let binding = self.binding_decision(&inner, run_id, engine, session)?;
        record_pending_root_foreign_claim(&mut inner, run_id, engine, session);
        // Ordinary chats publish identity through observe(). A child's first
        // identity and every isolated identity stay reserved until the reader
        // owns the registry alias, so no fence sees a gap before the commit.
        let reserve = inner.runs.get(run_id).is_some_and(|run| {
            (run.branch_id.is_some() || !run.leader_eligible || run.root_on_start)
                && run.session_id.as_deref() != Some(session)
        });
        if reserve {
            inner
                .pending_bindings
                .insert(run_id.into(), (engine.into(), session.into()));
        }
        Ok(binding)
    }

    fn commit_binding(&self, run_id: &str, engine: &str, session: &str) -> Result<(), String> {
        let mut inner = self.inner.lock();
        let reserved = inner
            .pending_bindings
            .get(run_id)
            .is_some_and(|(e, s)| e == engine && s == session);
        if !reserved {
            if inner.runs.get(run_id).is_some_and(|run| run.root_on_start) {
                return Err("First-turn Leader native identity was not reserved".into());
            }
            return Ok(());
        }
        if inner.runs.get(run_id).is_some_and(|run| run.root_on_start) {
            self.binding_decision(&inner, run_id, engine, session)?;
            let run = inner.runs.get(run_id).ok_or("First-turn Leader run is missing")?;
            let alias = self.processes.get(session)
                .ok_or("First-turn Leader native identity has no owned registry alias")?;
            if alias.run_id != run_id || alias.killed.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("First-turn Leader native identity has no active owned registry alias".into());
            }
            validate_first_root_workspace(&self.db, engine, &run.workspace_path)?;
            let parent = identity(engine, session, &run.workspace_path);
            let conn = self.db.0.lock();
            ensure_first_root_identity(&conn, run, engine, session)?;
            drop(conn);
            inner.pending_bindings.remove(run_id);
            if inner.verified_new_roots.len() >= 2048 {
                if let Some(oldest) = inner.verified_new_roots.iter()
                    .min_by_key(|(_, stamp)| *stamp).map(|(id, _)| id.clone())
                {
                    inner.verified_new_roots.remove(&oldest);
                }
            }
            inner.verified_new_roots.insert(key(&parent), (self.clock)());
            let run = inner.runs.get_mut(run_id).ok_or("First-turn Leader run is missing")?;
            run.session_id = Some(session.into());
            run.root_on_start = false;
            run.root_identity_bound = true;
            run.root_saved_baseline = None;
            run.root_foreign_claims = None;
            drop(inner);
            self.emit();
            return Ok(());
        }
        inner.pending_bindings.remove(run_id);
        let Some(run) = inner.runs.get_mut(run_id) else {
            return Ok(());
        };
        // Isolated sinks never call observe(); this is their identity record.
        run.session_id = Some(session.into());
        let Some(id) = run.branch_id.clone() else {
            return Ok(());
        };
        let now = (self.clock)();
        let mut changed = false;
        let mut copied_tier: Option<(String, String)> = None;
        if let Some(record) = inner.branches.get_mut(&id) {
            // The run owns this alias now. A concurrent reclaim still records
            // it so cleanup removes the child's transcript; a failed claim never
            // reaches this point, so reclaim cannot delete another run's chat.
            if record.branch.run_id.as_deref() == Some(run_id)
                && record.branch.session_id.is_none()
                && record.branch.state != "reclaimed"
            {
                record.branch.session_id = Some(session.into());
                if record.branch.engine == "codex" {
                    copied_tier = Some((id.clone(), session.into()));
                }
                record.branch.updated_at = now;
                record.dirty = true;
                // A failed write stays dirty for the next checkpoint.
                let _ = self.save(record);
                changed = true;
            }
        }
        drop(inner);
        if let Some((branch_id, sid)) = copied_tier {
            let conn = self.db.0.lock();
            let _ = crate::db::codex_session_service_tier::copy_branch_to_session(&conn, &branch_id, &sid);
        }
        if changed {
            self.emit();
        }
        Ok(())
    }

    fn release_binding(&self, run_id: &str, engine: &str, session: &str) {
        let mut inner = self.inner.lock();
        if inner
            .pending_bindings
            .get(run_id)
            .is_some_and(|(e, s)| e == engine && s == session)
        {
            inner.pending_bindings.remove(run_id);
        }
    }

    fn check_binding(
        &self,
        inner: &Inner,
        run_id: &str,
        engine: &str,
        session: &str,
    ) -> Result<(), String> {
        match self.binding_decision(inner, run_id, engine, session)? {
            SessionBinding::Adopt => Ok(()),
            SessionBinding::CleanupOnly => Err(INACTIVE_MANAGED_BINDING.into()),
        }
    }

    fn binding_decision(
        &self,
        inner: &Inner,
        run_id: &str,
        engine: &str,
        session: &str,
    ) -> Result<SessionBinding, String> {
        archive::ensure_available(
            inner,
            engine,
            session,
            inner
                .runs
                .get(run_id)
                .and_then(|run| run.branch_id.as_deref()),
        )?;
        let Some(run) = inner.runs.get(run_id) else {
            return self
                .isolated_identity_available(inner, run_id, engine, Some(session))
                .map(|_| SessionBinding::Adopt);
        };
        if run.root_on_start || run.root_identity_bound {
            if inner.shutdown || run.retired || run.engine != engine
                || !run.leader_eligible || run.branch_id.is_some()
            {
                return Err("Native session binding does not match an active first-turn Leader run".into());
            }
            let entry = self.processes.get(run_id)
                .ok_or("First-turn Leader run is no longer active")?;
            if entry.killed.load(std::sync::atomic::Ordering::SeqCst) {
                return Err("First-turn Leader run was stopped before native identity binding".into());
            }
            text_limit(session, "native session_id", 256)?;
            if let Some(expected) = run.session_id.as_deref() {
                return if expected == session {
                    Ok(SessionBinding::Adopt)
                } else {
                    Err("Engine changed this Leader root's native session identity".into())
                };
            }
            if inner.retiring.contains(&(engine.into(), session.into()))
                || inner.verified_new_roots.keys().any(|(e, s, _)| e == engine && s == session)
                || inner.leaders.keys().chain(inner.disabled.iter())
                    .any(|(e, s, _)| e == engine && s == session)
                || inner.branches.values().any(|record| {
                    (record.branch.engine == engine && record.branch.session_id.as_deref() == Some(session))
                        || (record.branch.parent_engine == engine && record.branch.parent_session_id == session)
                })
                || pending_claim(inner, engine, session, run_id)
                || run.root_foreign_claims.as_ref().is_some_and(|claims| claims.contains(session))
                || inner.runs.iter().any(|(id, other)| {
                    id != run_id && other.engine == engine
                        && (other.session_id.as_deref() == Some(session)
                            || other.isolated_resume_session.as_deref() == Some(session))
                })
            {
                return Err("Engine announced a session owned by another chat; Leader root identity was not bound".into());
            }
            self.ensure_no_isolated_run(inner, engine, session)?;
            validate_first_root_workspace(&self.db, engine, &run.workspace_path)?;
            ensure_first_root_identity(&self.db.0.lock(), run, engine, session)?;
            return Ok(SessionBinding::Adopt);
        }
        if !run.leader_eligible {
            if run.retired || run.engine != engine {
                return Err("Native session binding does not match an active isolated run".into());
            }
            return self
                .isolated_identity_available(inner, run_id, engine, Some(session))
                .map(|_| SessionBinding::Adopt);
        }
        let Some(id) = &run.branch_id else {
            return Ok(SessionBinding::Adopt);
        };
        text_limit(session, "native session_id", 256)?;
        let record = inner.branches.get(id).ok_or("Managed branch is missing")?;
        let cleanup = record.branch.state == "reclaiming"
            && record.branch.session_id.is_none()
            && record.branch.run_id.as_deref() == Some(run_id);
        if run.engine != engine
            || record.branch.engine != engine
            || run.retired
            || record.branch.handoff_to.is_some()
            || (fenced(&record.branch.state) && !cleanup)
        {
            return Err(INACTIVE_MANAGED_BINDING.into());
        }
        if let Some(expected) = &record.branch.session_id {
            if expected != session {
                return Err("Engine changed this branch's native session identity".into());
            }
            return Ok(SessionBinding::Adopt);
        }
        let owned = inner
            .leaders
            .keys()
            .chain(inner.disabled.iter())
            .any(|(e, s, _)| e == engine && s == session)
            || inner.verified_new_roots.keys().any(|(e, s, _)| e == engine && s == session)
            || inner.runs.iter().any(|(other_id, other)| other_id != run_id && other.leader_eligible && other.engine == engine
                && (other.session_id.as_deref() == Some(session) || other.isolated_resume_session.as_deref() == Some(session)))
            || inner.branches.values().any(|other| {
                other.branch.id != *id
                    && other.branch.engine == engine
                    && other.branch.session_id.as_deref() == Some(session)
            })
            || inner.branches.values().any(|other| {
                other.branch.parent_engine == engine && other.branch.parent_session_id == session
            })
            || pending_claim(inner, engine, session, run_id);
        if owned {
            return Err(
                "Engine announced a session owned by another chat; collaboration session identity was not rebound"
                    .into(),
            );
        }
        self.ensure_no_isolated_run(inner, engine, session)?;
        let conn = self.db.0.lock();
        let known: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE engine=?1 AND session_id=?2)
            OR EXISTS(SELECT 1 FROM session_archives WHERE engine=?1 AND session_id=?2)",
                params![engine, session],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if known {
            return Err("Engine announced an existing saved or archived chat; collaboration session identity was not rebound".into());
        }
        Ok(if cleanup {
            SessionBinding::CleanupOnly
        } else {
            SessionBinding::Adopt
        })
    }
}

fn ensure_first_root_identity(conn: &rusqlite::Connection, run: &Run, engine: &str, session: &str) -> Result<(), String> {
    let baseline = run.root_saved_baseline.as_ref()
        .ok_or("First-turn Leader saved-identity baseline is unavailable")?;
    if baseline.contains(session) {
        return Err("Engine announced a chat saved or archived before this launch; Leader root identity was not bound".into());
    }
    let known: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM session_archives WHERE engine=?1 AND session_id=?2)
         OR EXISTS(SELECT 1 FROM leader_branches WHERE engine=?1 AND session_id=?2)
         OR EXISTS(SELECT 1 FROM leader_branches WHERE parent_engine=?1 AND parent_session_id=?2)",
        params![engine, session], |row| row.get(0),
    ).map_err(|e| e.to_string())?;
    if known {
        return Err("Engine announced an existing saved, archived, or owned chat; Leader root identity was not bound".into());
    }
    let indexed_workspace: Option<String> = conn.query_row(
        "SELECT workspace_path FROM sessions WHERE engine=?1 AND session_id=?2",
        params![engine, session], |row| row.get(0),
    ).optional().map_err(|e| e.to_string())?;
    if indexed_workspace.is_some_and(|workspace| !same_workspace(&workspace, &run.workspace_path)) {
        return Err("Engine announced a newly indexed chat in another workspace; Leader root identity was not bound".into());
    }
    Ok(())
}

fn prune_verified_roots(inner: &mut Inner, conn: &rusqlite::Connection) -> Result<(), String> {
    let mut remove = Vec::new();
    for (engine, session, workspace) in inner.verified_new_roots.keys() {
        let indexed_or_forgotten: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE engine=?1 AND session_id=?2)
             OR EXISTS(SELECT 1 FROM session_archives WHERE engine=?1 AND session_id=?2)",
            params![engine, session], |row| row.get(0),
        ).map_err(|e| e.to_string())?;
        if indexed_or_forgotten {
            remove.push((engine.clone(), session.clone(), workspace.clone()));
        }
    }
    for id in remove {
        inner.verified_new_roots.remove(&id);
    }
    Ok(())
}

fn append_bounded(target: &mut String, text: &str, truncated: &mut bool) {
    let remaining = MAX_RESULT_CHARS.saturating_sub(target.chars().count());
    let mut chars = text.chars();
    target.extend(chars.by_ref().take(remaining));
    if chars.next().is_some() {
        *truncated = true;
    }
}

fn annotate_assignment(metadata: &mut Value, branch: &LeaderBranch, run_id: &str) {
    let assigned = branch.delegation.as_ref().map_or(
        branch.run_id.as_deref() == Some(run_id),
        |delegation| delegation.run_id.as_deref() == Some(run_id) && !terminal(&delegation.state),
    );
    if assigned {
        metadata["assignment"] = Value::String(branch.task.clone());
        metadata["assignmentSource"] = json!({
            "engine": branch.parent_engine,
            "sessionId": branch.parent_session_id,
            "workspacePath": branch.parent_workspace(),
        });
    }
}

impl LeaderManager {
    fn observe(&self, event: &mut Value) {
        let Some(run_id) = event
            .get("runId")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            return;
        };
        let Some(engine) = event
            .get("engine")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            return;
        };
        let kind = event
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let session = event
            .get("sessionId")
            .and_then(Value::as_str)
            .or_else(|| {
                if kind == "session" {
                    event.get("data").and_then(Value::as_str)
                } else {
                    None
                }
            })
            .map(str::to_string);
        let data = event.get("data").cloned().unwrap_or(Value::Null);
        let seq = event.get("seq").and_then(Value::as_u64);
        let now = (self.clock)();
        let mut inner = self.inner.lock();
        let base = if inner.runs.contains_key(&run_id) {
            run_id.clone()
        } else if let Some((prefix, suffix)) =
            run_id.rsplit_once("-c").filter(|(prefix, suffix)| {
                !suffix.is_empty()
                    && suffix.bytes().all(|b| b.is_ascii_digit())
                    && inner.runs.contains_key(*prefix)
            })
        {
            let _ = suffix;
            prefix.to_string()
        } else {
            let Some(entry) = self.processes.get(&run_id) else {
                return;
            };
            if !inner.runs.contains_key(&entry.run_id) {
                return;
            }
            entry.run_id
        };
        let interrupted = data.get("interrupted").and_then(Value::as_bool) == Some(true)
            || self.processes.get(&base).is_some_and(|entry| entry.killed.load(std::sync::atomic::Ordering::SeqCst));
        let Some(run) = inner.runs.get(&base) else {
            return;
        };
        if run.engine != engine {
            return;
        }
        let branch_id = run.branch_id.clone();
        let retired = run.retired;
        let settled_turn = run.settled_turns.contains(&run_id);
        let first_session = kind == "session" && session.is_some()
            && (run.session_id.is_none() || branch_id.as_ref().is_some_and(|id| {
                inner.branches.get(id).is_some_and(|record| record.branch.session_id.is_none())
            }));
        if let Some(id) = &branch_id {
            let Some(record) = inner.branches.get(id) else {
                return;
            };
            event["leader"] = json!({"branchId":record.branch.id,"workspacePath":record.branch.workspace_path,"title":record.branch.title});
            if fenced(&record.branch.state) {
                event["leader"]["reclaimed"] = Value::Bool(true);
                return;
            }
            if record.branch.run_id.as_deref() != Some(base.as_str()) || retired {
                return;
            }
            if kind == "session" {
                annotate_assignment(&mut event["leader"], &record.branch, &base);
            }
        } else if retired {
            return;
        }
        if let Some(session) = &session {
            if let Err(error) = self.check_binding(&inner, &base, &engine, session) {
                if let Some(id) = &branch_id {
                    event["leader"]["identityRejected"] = Value::Bool(true);
                    if let Some(record) = inner.branches.get_mut(id).filter(|_| !settled_turn) {
                        record.branch.state = "failed".into();
                        record.branch.error = Some(error);
                        record.branch.updated_at = now;
                        record.dirty = true;
                        let _ = self.save(record);
                    }
                }
                drop(inner);
                self.emit();
                return;
            }
        }
        // Preserve envelope and identity checks above. A first session id may
        // still arrive after completion; it can bind identity, never reopen it.
        if settled_turn && !first_session {
            return;
        }
        let Some(run) = inner.runs.get_mut(&base) else {
            return;
        };
        if let Some(seq) = seq {
            if run.last_seq.get(&run_id).is_some_and(|last| seq <= *last) {
                return;
            }
            run.last_seq.insert(run_id.clone(), seq);
        }
        run.launch_pending = false;
        if let Some(session) = &session {
            run.session_id = Some(session.clone());
        }
        if branch_id.is_none() && matches!(kind.as_str(), "done" | "error") {
            run.settled_turns.insert(run_id.clone());
        }
        if let Some(session) = session.as_deref() {
            record_pending_root_foreign_claim(&mut inner, &base, &engine, session);
        }
        let Some(id) = branch_id else {
            if kind == "permission_denied" && !interrupted {
                if let Some(run) = inner.runs.get(&base) {
                    if let Some(session_id) = run.session_id.as_ref() {
                        let caller = Caller {run_id:base.clone(),engine:engine.clone(),session_id:session_id.clone(),
                            workspace_path:run.workspace_path.clone()};
                        if self.authorize(&inner,&caller).is_ok() {
                            match crate::collaboration_policy::native_denial(&self.db,&caller,&data) {
                                Ok(Some(result)) => {
                                    // A role denial must not offer a persistent global directory grant.
                                    event["data"]["path"] = Value::Null;
                                    event["data"]["collaboration"] = result.clone();
                                    if result["status"] == "dispatchRequired" {
                                        drop(inner);
                                        self.emitter.emit_json("collaboration://dispatch-changed","null");
                                    }
                                }
                                Err(error) => {
                                    event["data"]["path"] = Value::Null;
                                    event["data"]["collaboration"] = json!({"status":"unavailable","error":error});
                                }
                                Ok(None) => {}
                            }
                        }
                    }
                }
            }
            return;
        };
        let done_awaits_children = kind == "done"
            && inner
                .branches
                .get(&id)
                .is_some_and(|rec| branch_has_active_children(&inner, &rec.branch));
        let Some(record) = inner.branches.get_mut(&id) else {
            return;
        };
        let mut lifecycle = false;
        let mut copied_tier: Option<(String, String)> = None;
        if let Some(session) = session {
            if record.branch.session_id.as_ref() != Some(&session) {
                if record.branch.session_id.is_some() {
                    record.branch.state = "failed".into();
                    record.branch.error =
                        Some("Engine changed this branch's native session identity".into());
                } else {
                    if record.branch.engine == "codex" {
                        copied_tier = Some((id.clone(), session.clone()));
                    }
                    record.branch.session_id = Some(session);
                }
                lifecycle = true;
            }
        }
        if settled_turn {
            if lifecycle {
                record.branch.updated_at = now;
                record.dirty = true;
                let _ = self.save(record);
            }
            drop(inner);
            if let Some((branch_id, sid)) = copied_tier {
                let conn = self.db.0.lock();
                let _ = crate::db::codex_session_service_tier::copy_branch_to_session(&conn, &branch_id, &sid);
            }
            if lifecycle {
                self.emit();
            }
            return;
        }
        let previous = record.branch.state.clone();
        // Continuation ids identify genuinely new turns on a still-live Claude
        // process. A same-run late tail cannot revive terminal state.
        let continuation = run_id != base;
        if continuation
            && record.awaiting_children
            && matches!(kind.as_str(), "session" | "delta" | "thinking" | "message")
        {
            record.awaiting_children = false;
            record.branch.result.clear();
            record.branch.result_truncated = false;
            record.output = Output::default();
        }
        if record.branch.state == "starting"
            || (record.branch.state == "completed"
                && continuation
                && matches!(kind.as_str(), "session" | "delta" | "thinking" | "message"))
        {
            record.branch.state = "running".into();
        }
        let can_progress =
            !terminal(&record.branch.state) || continuation && record.branch.state == "running";
        match kind.as_str() {
            "delta" if can_progress => {
                if let Some(text) = data.as_str() {
                    if record.output.stream_start.is_none() {
                        record.output.stream_start = Some(record.branch.result.len());
                        record.output.stream_prefix_truncated = record.branch.result_truncated;
                    }
                    append_bounded(
                        &mut record.branch.result,
                        text,
                        &mut record.branch.result_truncated,
                    );
                }
            }
            "message" if can_progress => {
                if data.get("role").and_then(Value::as_str) == Some("assistant") {
                    record.output.active_tool = None;
                    if let Some(text) = data.get("text").and_then(Value::as_str) {
                        if let Some(start) = record.output.stream_start.take() {
                            // Replace just the stream's trailing suffix. Unicode
                            // byte boundaries come from String::len, never chars.
                            if record.branch.result.is_char_boundary(start) {
                                record.branch.result.truncate(start);
                            }
                            record.branch.result_truncated = record.output.stream_prefix_truncated;
                            append_bounded(
                                &mut record.branch.result,
                                text,
                                &mut record.branch.result_truncated,
                            );
                        } else {
                            append_bounded(
                                &mut record.branch.result,
                                text,
                                &mut record.branch.result_truncated,
                            );
                        }
                    }
                } else {
                    record.output.stream_start = None;
                    if data.get("role").and_then(Value::as_str) == Some("tool") {
                        if data.get("patch").and_then(Value::as_bool) == Some(true)
                            || data.get("result").is_some()
                        {
                            record.output.active_tool = None;
                        } else {
                            record.output.tool_calls = record.output.tool_calls.saturating_add(1);
                            record.output.active_tool = data
                                .get("text")
                                .and_then(Value::as_str)
                                .map(|s| s.chars().take(64).collect());
                        }
                    }
                }
            }
            "question" if can_progress => {
                let qid = data
                    .get("requestId")
                    .and_then(Value::as_str)
                    .unwrap_or("question")
                    .to_string();
                let is_approval = data.pointer("/input/codexApproval").is_some()
                    || data.get("codexApproval").is_some()
                    || data.pointer("/input/approval").is_some();
                let questions = data
                    .pointer("/input/questions")
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                record.questions.insert(
                    qid.clone(),
                    PendingChildQuestion {
                        request_id: qid.clone(),
                        questions,
                        asked_at: now,
                        is_approval,
                    },
                );
                record.branch.pending_questions = record.questions.values().cloned().collect();
                record.branch.state = "waiting".into();
                if !is_approval {
                    let _ = parent_wakeup::persist_waiting_question(
                        &self.db.0.lock(),
                        &record.branch,
                        &qid,
                        now,
                    );
                }
                lifecycle = true;
            }
            "question_settled" if can_progress => {
                let qid = data
                    .get("requestId")
                    .and_then(Value::as_str)
                    .unwrap_or("question")
                    .to_string();
                record.questions.remove(&qid);
                record.branch.pending_questions = record.questions.values().cloned().collect();
                let _ = parent_wakeup::cancel_waiting_question(
                    &self.db.0.lock(),
                    &record.branch.id,
                    &qid,
                );
                lifecycle = true;
            }
            "plan_review" if can_progress => {
                record.plans.insert(
                    data.get("planId")
                        .and_then(Value::as_str)
                        .unwrap_or("plan")
                        .into(),
                );
                record.branch.state = "waiting".into();
            }
            "plan_review_settled" if can_progress => {
                record
                    .plans
                    .remove(data.get("planId").and_then(Value::as_str).unwrap_or("plan"));
            }
            "permission_denied" if can_progress => {
                record.branch.error = data
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_string);
            }
            "turn_complete" if can_progress && interrupted => {
                // A reply-only interrupt need not retire Claude's live process
                // or its background tasks, but this delegated reply has ended.
                delegation::interrupted_turn(&mut record.branch, now);
                lifecycle = true;
            }
            "done" if can_progress => {
                record.output.stream_start = None;
                record.output.active_tool = None;
                if record.stopping || interrupted {
                    record.awaiting_children = false;
                    record.branch.state = "stopped".into();
                } else if !record.questions.is_empty() || !record.plans.is_empty() {
                    record.awaiting_children = false;
                    record.branch.state = "waiting".into();
                } else if done_awaits_children {
                    record.awaiting_children = true;
                    record.branch.state = "running".into();
                } else {
                    record.awaiting_children = false;
                    record.branch.state = "completed".into();
                }
                lifecycle = true;
            }
            "error" if can_progress => {
                record.output.stream_start = None;
                record.output.active_tool = None;
                record.awaiting_children = false;
                record.branch.state = if record.stopping || interrupted { "stopped" } else { "failed" }.into();
                record.branch.error = data.as_str().map(str::to_string).or_else(|| {
                    data.get("message")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                });
                lifecycle = true;
            }
            _ => {}
        }
        if matches!(kind.as_str(), "question_settled" | "plan_review_settled")
            && record.questions.is_empty()
            && record.plans.is_empty()
            && record.branch.state == "waiting"
        {
            record.branch.state = "running".into();
        }
        record.branch.last_activity_at = now;
        record.branch.updated_at = now;
        record.branch.expired = is_branch_expired(&record.branch, now);
        delegation::sync(&mut record.branch);
        record.dirty = true;
        lifecycle |= previous != record.branch.state || kind == "session";
        if lifecycle {
            let _ = self.save(record);
        }
        // A done emitted while approvals remain pending is still waiting, not
        // a terminal turn: same-turn approval settlement must keep working.
        let drain_branch_id = if matches!(kind.as_str(), "done" | "error") && terminal(&record.branch.state) {
            if !record.questions.is_empty() {
                record.questions.clear();
                record.branch.pending_questions.clear();
                let _ = self.save(record);
            }
            let should_drain = record.branch.state == "completed" && !record.branch.queued_sends.is_empty();
            let bid = record.branch.id.clone();
            if let Some(run) = inner.runs.get_mut(&base) {
                run.settled_turns.insert(run_id);
            }
            should_drain.then_some(bid)
        } else {
            None
        };
        drop(inner);
        if let Some((branch_id, sid)) = copied_tier {
            let conn = self.db.0.lock();
            let _ = crate::db::codex_session_service_tier::copy_branch_to_session(&conn, &branch_id, &sid);
        }
        if lifecycle {
            self.emit();
        }
        if let Some(bid) = drain_branch_id {
            self.maybe_schedule_queued_drain(bid);
        }
    }

    fn finish(&self, run_id: &str) {
        self.retire_run(run_id, None);
    }

    fn fail_launch(&self, run_id: &str, error: &str) {
        self.retire_run(run_id, Some(error));
    }

    fn retire_run(&self, run_id: &str, launch_failure: Option<&str>) {
        let mut inner = self.inner.lock();
        inner.worker_recovery_runs.remove(run_id);
        inner.pending_bindings.remove(run_id);
        inner.wait_timeout_streaks.remove(run_id);
        let Some(run) = inner.runs.get_mut(run_id) else {
            return;
        };
        run.retired = true;
        run.launch_pending = false;
        if run.root_on_start {
            run.leader_eligible = false;
        }
        run.root_on_start = false;
        run.root_saved_baseline = None;
        run.root_foreign_claims = None;
        let branch_id = run.branch_id.clone();
        let still_waiting_children = branch_id.as_deref().is_some_and(|id| {
            inner.branches.get(id).is_some_and(|rec| {
                rec.awaiting_children
                    && branch_still_waiting_for_children(&inner, &self.db.0.lock(), &rec.branch)
            })
        });
        let mut drain_branch_id: Option<String> = None;
        if let Some(id) = branch_id {
            if let Some(record) = inner.branches.get_mut(&id) {
                if record.branch.run_id.as_deref() == Some(run_id) && !fenced(&record.branch.state)
                {
                    let mut state_changed = false;
                    if record.stopping {
                        record.awaiting_children = false;
                        record.branch.state = "stopped".into();
                        state_changed = true;
                    } else if matches!(record.branch.state.as_str(), "starting" | "running") {
                        if record.awaiting_children {
                            if !still_waiting_children {
                                record.awaiting_children = false;
                                record.branch.state = "completed".into();
                                state_changed = true;
                            }
                        } else {
                            if let Some(error) = launch_failure.filter(|_| record.branch.state == "starting") {
                                record.branch.state = "failed".into();
                                record.branch.error = Some(error.into());
                            } else {
                                record.branch.state = "unknown".into();
                                record.branch.error = Some("Process retired without a terminal result; inspect the chat before continuing".into());
                            }
                            state_changed = true;
                        }
                    }
                    record.branch.updated_at = (self.clock)();
                    if state_changed {
                        delegation::sync(&mut record.branch);
                    }
                    record.dirty = true;
                    let _ = self.save(record);
                    if record.branch.state == "completed"
                        && !record.branch.queued_sends.is_empty()
                        && !record.stopping
                    {
                        drain_branch_id = Some(id.clone());
                    }
                }
            }
        }
        drop(inner);
        self.emit();
        if let Some(bid) = drain_branch_id {
            self.maybe_schedule_queued_drain(bid);
        }
    }

    pub(crate) fn question_event_target(
        &self,
        target_key: &str,
        request_id: &str,
    ) -> Option<(String, String, Option<String>, bool)> {
        let inner = self.inner.lock();
        let record = inner.branches.values().find(|rec| {
            !fenced(&rec.branch.state)
                && (rec.branch.run_id.as_deref() == Some(target_key)
                    || rec.branch.session_id.as_deref() == Some(target_key)
                    || rec.branch.id == target_key)
        })?;
        let run_id = record.branch.run_id.clone()?;
        let is_approval = record
            .questions
            .get(request_id)
            .is_some_and(|q| q.is_approval);
        Some((
            record.branch.engine.clone(),
            run_id,
            record.branch.session_id.clone(),
            is_approval,
        ))
    }
}

pub(crate) fn question_event_target(
    target_key: &str,
    request_id: &str,
) -> Option<(String, String, Option<String>, bool)> {
    MANAGER
        .get()
        .and_then(|manager| manager.question_event_target(target_key, request_id))
}

pub fn finish_run(run_id: &str) {
    if let Some(manager) = MANAGER.get() {
        manager.finish(run_id);
    }
}

pub(crate) fn fail_launch_run(run_id: &str, error: &str) {
    if let Some(manager) = MANAGER.get() {
        manager.fail_launch(run_id, error);
    }
}

#[tauri::command]
pub async fn task_group_action(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::AppState>,
    engine: String,
    session_id: String,
    workspace_path: String,
    action: String,
) -> Result<LeaderSnapshot, String> {
    require_main(&window)?;
    let _task_action = crate::worker_host::task_action_guard().await?;
    group_action(&state.db, engine, session_id, workspace_path, action).await
}

#[tauri::command]
pub async fn task_group_archive_checked(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::AppState>,
    engine: String,
    session_id: String,
    workspace_path: String,
    expected: GroupCleanupExpectation,
) -> Result<LeaderSnapshot, String> {
    require_main(&window)?;
    let _task_action = crate::worker_host::task_action_guard().await?;
    group_archive_checked(&state.db, engine, session_id, workspace_path, expected).await
}

pub(crate) async fn group_archive_checked(db: &Db, engine: String, session_id: String, workspace_path: String,
    expected: GroupCleanupExpectation) -> Result<LeaderSnapshot, String> {
    archive::group_archive_checked(db, engine, session_id, workspace_path, expected).await
}

/// Cleanup archive of one expired collaboration session subtree; the assigning main session stays live.
#[tauri::command]
pub async fn task_subtree_archive_checked(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::AppState>,
    parent_engine: String,
    parent_session_id: String,
    workspace_path: String,
    branch_id: String,
    expected: GroupCleanupExpectation,
) -> Result<LeaderSnapshot, String> {
    require_main(&window)?;
    let _task_action = crate::worker_host::task_action_guard().await?;
    subtree_archive_checked(&state.db, parent_engine, parent_session_id, workspace_path, branch_id, expected).await
}

pub(crate) async fn subtree_archive_checked(db: &Db, parent_engine: String, parent_session_id: String,
    workspace_path: String, branch_id: String, expected: GroupCleanupExpectation) -> Result<LeaderSnapshot, String> {
    archive::subtree_archive_checked(db, parent_engine, parent_session_id, workspace_path, branch_id, expected).await
}

/// Shared by the native window and the authenticated web dispatcher.
pub(crate) async fn group_action(db: &Db, engine: String, session_id: String, workspace_path: String, action: String) -> Result<LeaderSnapshot, String> {
    archive::group_action(db, engine, session_id, workspace_path, action).await
}

#[tauri::command]
pub fn task_snapshot(
    window: tauri::WebviewWindow,
    _state: tauri::State<'_, crate::AppState>,
) -> Result<LeaderSnapshot, String> {
    require_main(&window)?;
    snapshot()
}

#[tauri::command]
pub async fn task_resolve_cost_approval(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::AppState>,
    parent_engine: String,
    parent_session_id: String,
    workspace_path: String,
    branch_id: String,
    request_id: String,
    approve: bool,
    reviewed_model: Option<String>,
) -> Result<LeaderSnapshot, String> {
    require_main(&window)?;
    let _task_action = crate::worker_host::task_action_guard().await?;
    let manager = manager()?;
    let parent = identity(&parent_engine, &parent_session_id, &workspace_path);
    submit_cost_decision(&state, &manager, &parent, &branch_id, &request_id, approve, reviewed_model.as_deref()).await
}

fn assignment_prompt(branch: &LeaderBranch) -> String {
    // Reuse the host correspondence wrapper so native history retains the
    // parent identity without matching task text to an unrelated human input.
    format!("[Message from CC GUI {}]\n\n{}", json!({
        "engine": branch.parent_engine, "session_id": branch.parent_session_id,
    }), branch.task)
}

async fn launch_assignment(state: &crate::AppState, branch: LeaderBranch, permission: String, run_id: &str) -> Result<crate::engine::SendResult, String> {
    let images = attachments::paths(&branch.images)?;
    let prompt = assignment_prompt(&branch);
    launch_branch_turn(state, branch, permission, run_id, prompt, images).await
}

pub(super) async fn launch_managed_wakeup(
    state: &crate::AppState,
    branch: LeaderBranch,
    permission: String,
    run_id: &str,
    prompt: String,
) -> Result<crate::engine::SendResult, String> {
    launch_branch_turn(state, branch, permission, run_id, prompt, None).await
}

async fn launch_branch_turn(
    state: &crate::AppState,
    branch: LeaderBranch,
    permission: String,
    run_id: &str,
    prompt: String,
    images: Option<Vec<String>>,
) -> Result<crate::engine::SendResult, String> {
    let codex_service_tier_override = if branch.engine == "codex" {
        let stored = {
            let conn = state.db.0.lock();
            crate::db::codex_session_service_tier::resolve_child(
                &conn,
                Some(&branch.id),
                branch.session_id.as_deref(),
            )?
        };
        let custom_channel = crate::config::resolve_provider_read_only("codex", branch.provider_id.as_deref())
            .ok()
            .flatten()
            .is_some();
        Some(
            crate::engine::codex::configured_service_tier(stored.as_deref(), custom_channel)
                .unwrap_or_else(|| "default".into()),
        )
    } else {
        None
    };
    let claude_ultracode_override = if branch.engine == "claude" {
        let conn = state.db.0.lock();
        crate::db::resolve_branch_claude_ultracode(
            &conn,
            &branch.id,
            branch.session_id.as_deref(),
        )?
    } else {
        None
    };
    crate::engine::send_message_inner_with_tier(state, branch.engine, branch.workspace_path, branch.session_id,
        prompt, images, branch.model, branch.effort, Some(permission), branch.provider_id, Some(run_id.into()), None, claude_ultracode_override, codex_service_tier_override).await
}

async fn submit_cost_decision(state: &crate::AppState, manager: &LeaderManager, parent: &LeaderIdentity,
    branch_id: &str, request_id: &str, approve: bool, reviewed_model: Option<&str>) -> Result<LeaderSnapshot, String> {
    if let Some((branch, run_id, permission)) = manager.resolve_cost_approval(
        parent, branch_id, request_id, approve, reviewed_model,
    )? {
        let result = launch_assignment(state, branch, permission, &run_id).await;
        manager.acknowledge(parent, request_id, &run_id, result)?;
    }
    manager.snapshot()
}

#[tauri::command]
pub fn task_managed_child_handoff_supported(window: tauri::WebviewWindow) -> Result<bool, String> {
    require_main(&window)?;
    Ok(true)
}

#[tauri::command]
pub fn task_managed_child_handoff_selection_supported(window: tauri::WebviewWindow) -> Result<bool, String> {
    require_main(&window)?;
    Ok(true)
}

async fn resolve_handoff_selection(selection: crate::plugin_conversations::Selection) -> Result<crate::plugin_conversations::Selection, String> {
    crate::plugin_conversations::validate_selection(&selection).map_err(|_| "HANDOFF_TARGET_INVALID".to_owned())?;
    if !crate::engine::list_engines().await.map_err(|_| "HANDOFF_TARGET_UNAVAILABLE".to_owned())?.iter().any(|engine|
        engine.id == selection.engine && engine.available && engine.enabled) {
        return Err("HANDOFF_TARGET_UNAVAILABLE".into());
    }
    let resolved = crate::plugin_conversations::resolve_selection(selection)
        .map_err(|_| "HANDOFF_TARGET_RESOLUTION_FAILED".to_owned())?;
    let settings = crate::settings::read_settings().map_err(|_| "HANDOFF_TARGET_RESOLUTION_FAILED".to_owned())?;
    model_policy::validate_handoff(&settings, &resolved.engine, &resolved.model, &resolved.provider_id)?;
    Ok(resolved)
}

#[tauri::command]
pub(crate) async fn task_resolve_handoff_selection(window: tauri::WebviewWindow,
    selection: crate::plugin_conversations::Selection,
    claude_ultracode: Option<bool>) -> Result<crate::plugin_conversations::Selection, String> {
    require_main(&window)?;
    if claude_ultracode.is_some() && selection.engine != "claude" {
        return Err("HANDOFF_TARGET_INVALID".into());
    }
    resolve_handoff_selection(selection).await
}

async fn validate_codex_child_service_tier(
    engine: &str,
    model: Option<&str>,
    provider_id: Option<&str>,
    tier: Option<&str>,
) -> Result<Option<String>, String> {
    let Some(raw) = tier.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    if engine != "codex" {
        return Err("service_tier is only supported for Codex collaboration sessions".into());
    }
    if !crate::engine::valid_codex_service_tier(raw) {
        return Err("Codex service_tier must be default, priority, or ultrafast".into());
    }
    if raw == "ultrafast" {
        if crate::config::resolve_provider_read_only("codex", provider_id)?.is_some() {
            return Err("Codex ultrafast tier is only available on the native Codex channel".into());
        }
        let catalog = crate::engine::models::local_catalog("codex").await?;
        let target_model = model
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_owned)
            .or_else(|| catalog.models.first().map(|m| m.id.clone()));
        let supported = target_model
            .as_deref()
            .is_some_and(|m| catalog.supports_codex_service_tier(m, raw));
        if !supported {
            return Err(match target_model {
                Some(m) => format!("Codex model '{m}' does not support ultrafast"),
                None => "Cannot verify Codex model support for ultrafast".into(),
            });
        }
    }
    Ok(Some(raw.to_string()))
}

async fn resolve_spawn_service_tier(
    settings: &crate::settings::AppSettings,
    engine: &str,
    model: Option<&str>,
    requested: Option<&str>,
) -> Result<Option<String>, String> {
    if requested.is_some() {
        return validate_codex_child_service_tier(engine, model, None, requested).await;
    }
    if engine != "codex" {
        return Ok(None);
    }
    let Some(model) = model else { return Ok(None) };
    let Some(tier) = model_policy::configured_codex_spawn_tier(settings, model) else {
        return Ok(None);
    };
    // The catalog describes the native channel only. A stale preference or a
    // failed catalog verification falls back to the managed child's standard tier.
    if !matches!(crate::config::resolve_provider_read_only("codex", None), Ok(None)) {
        return Ok(None);
    }
    let catalog = crate::engine::models::local_catalog("codex").await.ok();
    Ok(catalog
        .filter(|catalog| catalog.supports_codex_service_tier(model, tier))
        .map(|_| tier.to_owned()))
}

#[tauri::command]
pub(crate) async fn task_handoff_child(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::AppState>,
    parent_engine: String,
    parent_session_id: String,
    workspace_path: String,
    branch_id: String,
    request_id: String,
    source_session_id: String,
    reviewed_model: Option<String>,
    operation_id: String,
    summary: String,
    target_selection: Option<crate::plugin_conversations::Selection>,
    codex_service_tier: Option<String>,
    claude_ultracode: Option<bool>,
) -> Result<LeaderSnapshot, String> {
    require_main(&window)?;
    let _task_action = crate::worker_host::task_action_guard().await?;
    let manager = manager()?;
    let parent = identity(&parent_engine, &parent_session_id, &workspace_path);
    submit_managed_handoff(&state, &manager, &parent, &branch_id, &request_id, &source_session_id,
        reviewed_model.as_deref(), &operation_id, &summary, target_selection, codex_service_tier, claude_ultracode).await
}

#[allow(clippy::too_many_arguments)]
async fn submit_managed_handoff(state: &crate::AppState, manager: &LeaderManager, parent: &LeaderIdentity,
    branch_id: &str, request_id: &str, source_session_id: &str, reviewed_model: Option<&str>,
    operation_id: &str, summary: &str, target_selection: Option<crate::plugin_conversations::Selection>,
    codex_service_tier: Option<String>, claude_ultracode: Option<bool>) -> Result<LeaderSnapshot, String> {
    if let Some(selection) = &target_selection {
        let resolved = resolve_handoff_selection(selection.clone()).await?;
        if resolved != *selection {
            return Err("HANDOFF_TARGET_CHANGED".into());
        }
    }
    if let Some(tier) = codex_service_tier.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        let (target_engine, target_model, target_provider) = if let Some(selection) = &target_selection {
            (selection.engine.clone(), Some(selection.model.clone()), Some(selection.provider_id.clone()))
        } else {
            let inner = manager.inner.lock();
            let branch = &manager.child(&inner, parent, branch_id)?.branch;
            (branch.engine.clone(), branch.model.clone().or_else(|| reviewed_model.map(str::to_owned)), branch.provider_id.clone())
        };
        validate_codex_child_service_tier(
            &target_engine,
            target_model.as_deref(),
            target_provider.as_deref(),
            Some(tier),
        ).await?;
    }
    if let Some((branch, run_id, spawn_request_id, permission)) = manager.reserve_handoff_with_options(
        parent, branch_id, request_id, source_session_id, reviewed_model, operation_id, summary, target_selection.as_ref(), codex_service_tier.as_deref(), claude_ultracode,
    )? {
        let result = launch_assignment(state, branch, permission, &run_id).await;
        manager.acknowledge(parent, &spawn_request_id, &run_id, result)?;
    }
    manager.snapshot()
}

/// Isolated send-path fixtures exercise the same post-confirmation code. The
/// feature cannot be enabled in release builds and grants no shipping IPC.
#[cfg(feature = "test-harness")]
pub async fn test_human_handoff(state: &crate::AppState, parent: &LeaderIdentity, branch_id: &str,
    request_id: &str, source_session_id: &str, model: Option<&str>, operation_id: &str, summary: &str) -> Result<LeaderSnapshot, String> {
    submit_managed_handoff(state, manager()?.as_ref(), parent, branch_id, request_id, source_session_id, model, operation_id, summary, None, None, None).await
}

#[cfg(feature = "test-harness")]
pub async fn test_resolve_handoff_selection(selection: Value) -> Result<Value, String> {
    let selection = serde_json::from_value(selection).map_err(|_| "HANDOFF_TARGET_INVALID".to_owned())?;
    serde_json::to_value(resolve_handoff_selection(selection).await?).map_err(|_| "HANDOFF_TARGET_RESOLUTION_FAILED".to_owned())
}

#[cfg(feature = "test-harness")]
pub async fn test_human_handoff_with_selection(state: &crate::AppState, parent: &LeaderIdentity, branch_id: &str,
    request_id: &str, source_session_id: &str, model: Option<&str>, operation_id: &str, summary: &str,
    selection: Value) -> Result<LeaderSnapshot, String> {
    let selection = serde_json::from_value(selection).map_err(|error| error.to_string())?;
    submit_managed_handoff(state, manager()?.as_ref(), parent, branch_id, request_id, source_session_id,
        model, operation_id, summary, Some(selection), None, None).await
}

#[cfg(feature = "test-harness")]
pub async fn test_human_cost_decision(state: &crate::AppState, parent: &LeaderIdentity, branch_id: &str,
    request_id: &str, approve: bool, model: Option<&str>) -> Result<LeaderSnapshot, String> {
    submit_cost_decision(state, manager()?.as_ref(), parent, branch_id, request_id, approve, model).await
}

pub(crate) fn snapshot() -> Result<LeaderSnapshot, String> {
    manager()?.snapshot()
}

/// History archive/delete must call this before touching files or cache rows.
pub fn ensure_unmanaged(db: &Db, engine: &str, session_id: &str) -> Result<(), String> {
    ensure_schema(db)?;
    let conn = db.0.lock();
    ensure_session_archive_delete_allowed(&conn, engine, session_id)?;
    let managed:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM leader_branches WHERE engine=?1 AND session_id=?2 AND state!='reclaimed')",
        params![engine,session_id],|r|r.get(0)).map_err(|e|e.to_string())?;
    if managed {
        return Err("This is a collaboration session; use whole-group archive or deletion in task management".into());
    }
    let children:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM leader_branches WHERE parent_engine=?1 AND parent_session_id=?2 AND state!='reclaimed')",
        params![engine,session_id],|r|r.get(0)).map_err(|e|e.to_string())?;
    if children {
        return Err("This chat owns collaboration sessions; use whole-group archive or deletion in task management".into());
    }
    Ok(())
}

pub(crate) fn ensure_identities_idle(
    identities: &[LeaderIdentity],
    processes: &crate::engine::ProcessRegistry,
) -> Result<(), String> {
    if let Some(manager) = MANAGER.get() {
        return manager.identities_idle(identities);
    }
    if identities.iter().any(|m| processes.get(&m.session_id).is_some()) {
        return Err("Collaboration group members must be idle before archiving".into());
    }
    Ok(())
}

/// Call while holding the connection used for the history mutation.
pub(crate) fn ensure_session_not_group_archived(
    conn: &rusqlite::Connection,
    engine: &str,
    session_id: &str,
) -> Result<(), String> {
    archive::ensure_not_archived(conn, engine, session_id)
}

/// Ordinary archive/delete protects actual task relationships, never an old
/// opt-in flag on a chat that has no collaboration sessions.
/// Keep this check on the same connection as the eventual history mutation.
pub(crate) fn ensure_session_archive_delete_allowed(
    conn: &rusqlite::Connection,
    engine: &str,
    session_id: &str,
) -> Result<(), String> {
    archive::ensure_not_archived(conn, engine, session_id)?;
    let has_branches: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='leader_branches')",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if has_branches && conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM leader_branches WHERE state!='reclaimed' AND
         ((engine=?1 AND session_id=?2) OR (parent_engine=?1 AND parent_session_id=?2)))",
        params![engine,session_id], |r|r.get::<_,bool>(0),
    ).map_err(|e|e.to_string())? {
        return Err("This chat belongs to a managed task group; use whole-group archive or deletion in task management".into());
    }
    Ok(())
}

/// Internal deletion is admitted only by durable reclamation or an explicitly
/// GUI-owned whole-group delete. This is never a model tool capability.
pub(crate) fn ensure_leader_delete_owned(
    conn: &rusqlite::Connection,
    engine: &str,
    session_id: &str,
) -> Result<(), String> {
    let owned: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM leader_branches WHERE engine=?1 AND session_id=?2 AND state='reclaiming')
          OR EXISTS(SELECT 1 FROM leader_archived_members m JOIN leader_archived_groups g
            ON g.root_engine=m.root_engine AND g.root_session_id=m.root_session_id AND g.workspace_path=m.root_workspace_path
            WHERE m.engine=?1 AND m.session_id=?2 AND g.deleting=1 AND m.engine=g.root_engine AND m.session_id=g.root_session_id)",
        params![engine,session_id], |r|r.get(0),
    ).map_err(|e|e.to_string())?;
    if !owned {
        return Err(
            "Native transcript deletion requires confirmed deletion in the main local window".into(),
        );
    }
    let ownership: Option<(String, String)> = conn.query_row(
        "SELECT s.workspace_path,m.workspace_path FROM sessions s JOIN leader_archived_members m ON m.engine=s.engine AND m.session_id=s.session_id WHERE s.engine=?1 AND s.session_id=?2",
        params![engine,session_id], |r| Ok((r.get(0)?,r.get(1)?)),
    ).optional().map_err(|e|e.to_string())?;
    let mismatch = ownership.is_some_and(|(saved, owned)| !same_workspace(&saved, &owned));
    let branch_ownership: Option<(String, String)> = conn.query_row(
        "SELECT s.workspace_path,b.workspace_path FROM sessions s JOIN leader_branches b ON b.engine=s.engine AND b.session_id=s.session_id WHERE s.engine=?1 AND s.session_id=?2 AND b.state='reclaiming'",
        params![engine,session_id], |r| Ok((r.get(0)?,r.get(1)?)),
    ).optional().map_err(|e|e.to_string())?;
    if mismatch || branch_ownership.is_some_and(|(saved, owned)| !same_workspace(&saved, &owned)) {
        return Err("Native chat deletion refused: saved workspace ownership changed".into());
    }
    Ok(())
}

/// A short memory fence around an ordinary archive/delete. It owns no lock,
/// is Send, and clears on error, cancellation, or success through RAII.
pub struct RetirementGuard {
    manager: Option<Arc<LeaderManager>>,
    identity: (String, String),
}

impl Drop for RetirementGuard {
    fn drop(&mut self) {
        if let Some(manager) = &self.manager {
            manager.inner.lock().retiring.remove(&self.identity);
            manager.changed.notify_waiters();
        }
    }
}

impl LeaderManager {
    fn begin_retirement(
        self: &Arc<Self>,
        engine: &str,
        session_id: &str,
    ) -> Result<RetirementGuard, String> {
        let mut inner = self.inner.lock();
        let identity = (engine.into(), session_id.into());
        if inner.retiring.contains(&identity) {
            return Err("This chat is already being archived or deleted".into());
        }
        ensure_unmanaged(&self.db, engine, session_id)?;
        let pending = inner
            .pending_bindings
            .values()
            .any(|(e, s)| e == engine && s == session_id);
        if pending
            || inner.runs.iter().any(|(id, run)| {
                run.engine == engine
                    && (run.session_id.as_deref() == Some(session_id)
                        || run.isolated_resume_session.as_deref() == Some(session_id))
                    && !run.retired
                    && (run.launch_pending || self.processes.get(id).is_some())
            })
        {
            return Err(
                "Stop this chat and wait for its process to retire before archiving or deleting it"
                    .into(),
            );
        }
        inner.retiring.insert(identity.clone());
        Ok(RetirementGuard {
            manager: Some(Arc::clone(self)),
            identity,
        })
    }
}

pub fn begin_retirement(
    db: &Db,
    engine: &str,
    session_id: &str,
) -> Result<RetirementGuard, String> {
    if let Some(manager) = MANAGER
        .get()
        .filter(|manager| std::ptr::eq(db, manager.db.as_ref()))
    {
        manager.begin_retirement(engine, session_id)
    } else {
        ensure_unmanaged(db, engine, session_id)?;
        Ok(RetirementGuard {
            manager: None,
            identity: (engine.into(), session_id.into()),
        })
    }
}

/// Call only after an ordinary session deletion has succeeded.
pub fn forget_session(db: &Db, engine: &str, session_id: &str) -> Result<(), String> {
    ensure_unmanaged(db, engine, session_id)?;
    db.0.lock()
        .execute(
            "DELETE FROM leader_roles WHERE engine=?1 AND session_id=?2",
            params![engine, session_id],
        )
        .map_err(|e| e.to_string())?;
    if let Some(manager) = MANAGER.get() {
        let mut inner = manager.inner.lock();
        inner
            .leaders
            .retain(|_, p| p.engine != engine || p.session_id != session_id);
        inner
            .disabled
            .retain(|(e, s, _)| e != engine || s != session_id);
        inner.verified_new_roots.retain(|(e, s, _), _| e != engine || s != session_id);
        drop(inner);
        manager.emit();
    }
    Ok(())
}

impl LeaderManager {
    #[cfg(test)]
    fn views(
        &self,
        inner: &Inner,
        parent: &LeaderIdentity,
        ids: Option<&[String]>,
    ) -> Result<Vec<Value>, String> {
        self.views_with_options(inner, parent, ids, MAX_TOOL_RESPONSE_BYTES - 8192, false, true)
    }

    #[cfg(test)]
    fn list_response(
        &self,
        inner: &Inner,
        parent: &LeaderIdentity,
    ) -> Result<Value, String> {
        self.list_response_with_options(inner, parent, false, false)
    }

    fn list_response_with_options(
        &self,
        inner: &Inner,
        parent: &LeaderIdentity,
        include_task: bool,
        include_result: bool,
    ) -> Result<Value, String> {
        self.budget_response_locked(inner, parent, json!({
            "branches": self.views_with_options(
                inner,
                parent,
                None,
                MAX_TOOL_RESPONSE_BYTES - 8192,
                include_task,
                include_result,
            )?
        }))
    }

    async fn wait_for_children(
        &self,
        caller: &Caller,
        parent: &LeaderIdentity,
        args: &WaitArgs,
    ) -> Result<Value, String> {
        let deadline = tokio::time::Instant::now()
            + Duration::from_secs(args.timeout_seconds.unwrap_or(TASK_WAIT_DEFAULT_TIMEOUT_SECS));
        let include_task = args.include_task.unwrap_or(false);
        let mut start: Option<HashMap<String, Value>> = None;
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            self.checkpoint()?;
            let (views, news, pending) = {
                let inner = self.inner.lock();
                self.authorize(&inner, caller)?;
                let views = self.views_with_options(
                    &inner,
                    parent,
                    args.branch_ids.as_deref(),
                    MAX_TOOL_RESPONSE_BYTES - 8192,
                    include_task,
                    true,
                )?;
                let start = start.get_or_insert_with(|| {
                    views
                        .iter()
                        .map(|v| {
                            let id = v.get("id").and_then(Value::as_str).unwrap_or_default();
                            (id.to_string(), wait_mark(v).1)
                        })
                        .collect()
                });
                let (news, pending) = wait_news(start, &views);
                (views, news, pending)
            };
            if !news.is_empty() || !pending || tokio::time::Instant::now() >= deadline {
                let timed_out = news.is_empty() && pending;
                let mut response = json!({
                    "branches": views,
                    "changedBranchIds": news,
                    "timedOut": timed_out,
                });
                let has_active_running = response["branches"].as_array().is_some_and(|branches| {
                    branches.iter().any(|view| {
                        let task = view
                            .get("delegation")
                            .filter(|value| value.is_object())
                            .unwrap_or(view);
                        task.get("state")
                            .and_then(Value::as_str)
                            .is_some_and(|state| matches!(state, "starting" | "queued" | "running"))
                    })
                });
                let has_waiting_input = response["branches"].as_array().is_some_and(|branches| {
                    branches.iter().any(|view| {
                        let task = view
                            .get("delegation")
                            .filter(|value| value.is_object())
                            .unwrap_or(view);
                        task.get("state")
                            .and_then(Value::as_str)
                            .is_some_and(|state| matches!(state, "waiting" | "awaiting_cost_approval"))
                    })
                });
                let next_action = if timed_out && has_active_running {
                    let streak = {
                        let mut inner = self.inner.lock();
                        let counter = inner
                            .wait_timeout_streaks
                            .entry(caller.run_id.clone())
                            .or_insert(0);
                        *counter = counter.saturating_add(1);
                        *counter
                    };
                    if streak >= 2 {
                        response["consecutiveTimeouts"] = Value::from(streak);
                        response["waitHint"] = Value::String(TASK_WAIT_ESCALATED_HINT.into());
                    } else {
                        response["waitHint"] = Value::String(TASK_WAIT_ACTIVE_HINT.into());
                    }
                    "end_turn_for_wakeup"
                } else {
                    self.inner.lock().wait_timeout_streaks.remove(&caller.run_id);
                    if has_waiting_input && !has_active_running && news.is_empty() {
                        "await_user_input"
                    } else if has_waiting_input && news.iter().any(|id| {
                        response["branches"].as_array().is_some_and(|bs| {
                            bs.iter().any(|v| {
                                v.get("id").and_then(Value::as_str) == Some(id.as_str())
                                    && v.get("delegation").unwrap_or(v).get("state").and_then(Value::as_str)
                                        .is_some_and(|s| matches!(s, "waiting" | "awaiting_cost_approval"))
                            })
                        })
                    }) {
                        "await_user_input"
                    } else {
                        "consume_results"
                    }
                };
                response["next"] = Value::String(next_action.into());
                let response = self.budget_response_locked(&self.inner.lock(), parent, response)?;
                if let Some(views) = response["branches"].as_array() {
                    self.consume_parent_wakeups(parent, views)?;
                }
                return Ok(response);
            }
            tokio::select! {_=notified=>{},_=tokio::time::sleep_until(deadline)=>{}}
        }
    }

    fn views_with_options(
        &self,
        inner: &Inner,
        parent: &LeaderIdentity,
        ids: Option<&[String]>,
        response_budget: usize,
        include_task: bool,
        include_result: bool,
    ) -> Result<Vec<Value>, String> {
        let mut records: Vec<(String, &BranchRecord)> = match ids {
            Some(ids) => ids
                .iter()
                .map(|id| {
                    let actual = self.resolve_child_id(inner, parent, id)?;
                    Ok::<_, String>((id.clone(), self.child(inner, parent, &actual)?))
                })
                .collect::<Result<_, _>>()?,
            // Children the user archived are retained history, not working state.
            None => inner
                .branches
                .values()
                .filter(|r| belongs(&r.branch, parent) && r.branch.state != "reclaimed"
                    && archive::ensure_available(inner, &r.branch.engine,
                        r.branch.session_id.as_deref().unwrap_or_default(), Some(&r.branch.id)).is_ok())
                .map(|r| (r.branch.id.clone(), r))
                .collect(),
        };
        records.sort_by(|a, b| {
            (a.1.branch.created_at, &a.0).cmp(&(b.1.branch.created_at, &b.0))
        });
        let budget = response_budget / records.len().max(1);
        let now = (self.clock)();
        let cache_windows = crate::history::prompt_cache::load_all(&self.db.0.lock()).map_err(|e| e.to_string())?;
        records
            .into_iter()
            .map(|(requested_id, r)| {
                let mut view = compact_tool_branch(&r.branch, budget.saturating_sub(256), include_task, include_result)?;
                view["receipt"] = return_budget::receipt(&encoded(&r.branch)?);
                if let Some(obj) = view.as_object_mut() {
                    obj.remove("queuedSends");
                }
                if !r.branch.queued_sends.is_empty() {
                    view["queuedSendCount"] = Value::from(r.branch.queued_sends.len());
                }
                if requested_id != r.branch.id {
                    view["id"] = Value::String(requested_id);
                    view["actualBranchId"] = Value::String(r.branch.id.clone());
                }
                let alive = self.active(inner, &r.branch);
                let idle_ms = (now - r.branch.last_activity_at).max(0);
                let idle_secs = (idle_ms / 1000) as u64;
                let ttl_remaining_secs = ((r.branch.deadline_at - now).max(0) / 1000) as u64;
                let cache_window = r.branch.session_id.as_ref().and_then(|id| cache_windows.get(&format!("{}:{id}", r.branch.engine)));
                let cache_warmth = cache_window.map_or("unknown", |w| w.heat(now));
                view["processAlive"] = Value::Bool(alive);
                view["awaitingChildren"] = Value::Bool(r.awaiting_children);
                let task_state = r.branch.delegation.as_ref().map_or(r.branch.state.as_str(), |d| d.state.as_str());
                view["needsAttention"] = Value::Bool(
                    (r.branch.expired && !terminal(task_state))
                        || matches!(task_state, "waiting" | "awaiting_cost_approval" | "unknown" | "failed"),
                );
                view["idleProgressAdvisory"] = Value::Bool(
                    alive
                        && !r.awaiting_children
                        && r.branch.state != "waiting"
                        && idle_ms >= IDLE_ADVISORY_MS,
                );
                view["idleSeconds"] = Value::from(idle_secs);
                view["ttlRemainingSeconds"] = Value::from(ttl_remaining_secs);
                view["cacheWarmth"] = Value::String(cache_warmth.into());
                if let Some(window) = cache_window {
                    view["cacheRetentionSeconds"] = Value::from(window.ttl_seconds);
                    view["cacheEvidence"] = Value::String(window.source.clone());
                    if let Some(reference) = &window.reference {
                        view["cacheReference"] = Value::Bool(true);
                        view["cacheRetentionMaxSeconds"] = Value::from(reference.max_ttl_seconds);
                        view["lastCacheReadTokens"] = Value::from(reference.cache_read_tokens);
                    }
                }
                view["activeTool"] = r
                    .output
                    .active_tool
                    .as_ref()
                    .map(|t| Value::String(t.clone()))
                    .unwrap_or(Value::Null);
                view["toolCalls"] = Value::from(r.output.tool_calls);
                Ok(view)
            })
            .collect()
    }

    fn renew(
        &self,
        parent: &LeaderIdentity,
        id: &str,
        seconds: Option<u64>,
    ) -> Result<LeaderBranch, String> {
        if let Some(seconds) = seconds {
            ttl(seconds)?;
        }
        let mut inner = self.inner.lock();
        let id = self.resolve_child_id(&inner, parent, id)?;
        let id = id.as_str();
        let record = self.child(&inner, parent, id)?;
        if fenced(&record.branch.state) || record.stopping {
            return Err("Collaboration session is being stopped or reclaimed".into());
        }
        let seconds = seconds.unwrap_or_else(|| default_ttl(&record.branch.engine));
        let record = inner.branches.get_mut(id).ok_or("Unknown branch")?;
        record.branch.deadline_at = (self.clock)() + seconds as i64 * 1000;
        record.branch.expired = false;
        record.branch.updated_at = (self.clock)();
        self.save(record)?;
        let result = record.branch.clone();
        drop(inner);
        self.emit();
        Ok(result)
    }

    async fn wait_retired(&self, ids: &[String]) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + RETIRE_TIMEOUT;
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let inner = self.inner.lock();
                if ids.iter().all(|id| {
                    inner
                        .branches
                        .get(id)
                        .map(|r| !self.active(&inner, &r.branch))
                        .unwrap_or(true)
                }) {
                    return Ok(());
                }
                if inner.shutdown {
                    return Err("Coordinator shut down before retirement could be verified".into());
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(
                    "Collaboration session process retirement could not be verified; no transcript was deleted"
                        .into(),
                );
            }
            // The registry's abort backstop may remove an entry without an
            // event. A coarse 250ms check supplements lifecycle notifications.
            tokio::select! {_=notified=>{},_=tokio::time::sleep_until(deadline)=>{},_=tokio::time::sleep(Duration::from_millis(250))=>{}}
        }
    }

    async fn stop_runs(&self, ids: &[String]) -> Result<(), String> {
        let runs: Vec<_> = {
            let inner = self.inner.lock();
            ids.iter()
                .filter_map(|id| inner.branches.get(id).and_then(|r| r.branch.run_id.clone()))
                .collect()
        };
        let mut failure = None;
        for run in runs {
            match crate::worker_host::control(
                &run, &format!("leader-stop-{run}"), crate::task_worker::Command::Interrupt,
            ).await {
                Some(Ok(_)) => {}
                Some(Err(error)) => { failure.get_or_insert(error); }
                None => { self.processes.kill(&run); }
            }
        }
        failure.map_or(Ok(()), Err)
    }

    async fn stop(&self, parent: &LeaderIdentity, id: &str) -> Result<LeaderBranch, String> {
        let resolved;
        {
            let mut inner = self.inner.lock();
            resolved = self.resolve_child_id(&inner, parent, id)?;
            let id = resolved.as_str();
            let record = self.child(&inner, parent, id)?;
            if fenced(&record.branch.state) || record.stopping {
                return Err("Collaboration session is already being stopped or reclaimed".into());
            }
            if record.branch.cost_approval.is_some() {
                let branch = self.cancel_held_send(&mut inner, parent, id)?;
                drop(inner);
                self.emit();
                return Ok(branch);
            }
            inner.branches.get_mut(id).ok_or("Unknown branch")?.stopping = true;
        }
        let id = resolved.as_str();
        let retirement = match self.stop_runs(&[id.into()]).await {
            Ok(()) => self.wait_retired(&[id.into()]).await,
            Err(error) => Err(error),
        };
        if let Err(error) = retirement {
            let mut inner = self.inner.lock();
            let record = inner.branches.get_mut(id).ok_or("Unknown branch")?;
            record.branch.state = "unknown".into();
            record.branch.error = Some(error.clone());
            record.stopping = false;
            record.dirty = true;
            self.save(record)?;
            drop(inner);
            self.emit();
            return Err(error);
        }
        let mut inner = self.inner.lock();
        let record = inner.branches.get_mut(id).ok_or("Unknown branch")?;
        record.branch.state = "stopped".into();
        record.branch.updated_at = (self.clock)().max(record.branch.updated_at.saturating_add(1));
        record.stopping = false;
        record.questions.clear();
        record.branch.pending_questions.clear();
        // Cancel any unstarted queued follow-ups so a stopped branch never auto-restarts.
        let cancelled_sends = std::mem::take(&mut record.branch.queued_sends);
        let mut cancelled_requests = Vec::new();
        for queued in cancelled_sends {
            let rkey = (key(parent), queued.request_id.clone());
            if let Some(mut req) = inner.requests.get(&rkey).cloned() {
                if req.state == "queued" {
                    req.state = "cancelled".into();
                    req.error = Some("Cancelled because the collaboration session was stopped before delivery".into());
                    req.response = Some(json!({
                        "requestId": req.request_id,
                        "requestState": "cancelled",
                        "status": "failed",
                        "submitted_to_model": false,
                        "mayHaveStarted": false,
                        "error": req.error,
                    }));
                    cancelled_requests.push(req);
                }
            }
        }
        {
            let record = inner.branches.get_mut(id).ok_or("Unknown branch")?;
            delegation::sync(&mut record.branch);
            let mut conn = self.db.0.lock();
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            for req in &cancelled_requests {
                write_request(&tx, req)?;
            }
            write_branch(&tx, record)?;
            tx.commit().map_err(|e| e.to_string())?;
            record.dirty = false;
        }
        for req in cancelled_requests {
            inner.requests.insert((key(parent), req.request_id.clone()), req);
        }
        let result = inner.branches.get(id).ok_or("Unknown branch")?.branch.clone();
        drop(inner);
        self.emit();
        Ok(result)
    }

    fn subtree(
        inner: &Inner,
        id: &str,
        visiting: &mut HashSet<String>,
        out: &mut Vec<String>,
    ) -> Result<(), String> {
        // An explicit stack supports deep valid delegation without imposing
        // an arbitrary product depth limit or risking Rust stack overflow.
        let mut stack = vec![(id.to_string(), false)];
        while let Some((id, exit)) = stack.pop() {
            if exit {
                out.push(id);
                continue;
            }
            if !visiting.insert(id.clone()) {
                return Err("Ownership ledger contains a cycle; reclamation refused".into());
            }
            let branch = &inner
                .branches
                .get(&id)
                .ok_or("Unknown subtree branch")?
                .branch;
            stack.push((id, true));
            if let Some(session) = &branch.session_id {
                let parent = identity(&branch.engine, session, &branch.workspace_path);
                let mut children: Vec<_> = inner
                    .branches
                    .values()
                    .filter(|r| belongs(&r.branch, &parent) && r.branch.state != "reclaimed")
                    .map(|r| r.branch.id.clone())
                    .collect();
                children.sort();
                for child in children.into_iter().rev() {
                    stack.push((child, false));
                }
            }
        }
        Ok(())
    }

    fn reclaim_failed(&self, ids: &[String], error: &str) -> Result<(), String> {
        let mut inner = self.inner.lock();
        for id in ids {
            if let Some(record) = inner.branches.get_mut(id) {
                if record.branch.state != "reclaimed" {
                    record.branch.state = "unknown".into();
                    record.branch.error = Some(error.into());
                    record.stopping = false;
                    record.branch.updated_at = (self.clock)();
                    record.dirty = true;
                }
            }
        }
        let mut persistence_error = None;
        for id in ids {
            if let Some(record) = inner.branches.get_mut(id) {
                if record.dirty {
                    if let Err(error) = self.save(record) {
                        persistence_error.get_or_insert(error);
                    }
                }
            }
        }
        drop(inner);
        self.emit();
        if let Some(error) = persistence_error {
            Err(format!("{error}; retirement fences were cleared in memory"))
        } else {
            Ok(())
        }
    }

    fn mark_reclaimed(&self, id: &str) -> Result<(), String> {
        let mut inner = self.inner.lock();
        let mut record = inner
            .branches
            .get(id)
            .ok_or("Subtree branch is missing")?
            .clone();
        record.branch.state = "reclaimed".into();
        record.branch.updated_at = (self.clock)();
        record.stopping = false;
        record.dirty = false;
        erase_branch_content(&mut record);
        let removed_identity = record.branch.session_id.as_ref().map(|session| {
            identity(
                &record.branch.engine,
                session,
                &record.branch.workspace_path,
            )
        });
        let mut conn = self.db.0.lock();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        write_branch(&tx, &record)?;
        let mut requests = Vec::new();
        for (request_key, request) in &inner.requests {
            if request.branch_id == id {
                let mut request = request.clone();
                erase_reclaimed_request(&mut request, Some(&record.branch))?;
                write_request(&tx, &request)?;
                requests.push((request_key.clone(), request));
            }
        }
        if let Some(parent) = &removed_identity {
            delete_role(&tx, parent)?;
        }
        if record.branch.engine == "codex" {
            crate::db::codex_session_service_tier::delete_branch(&tx, id)?;
            if let Some(session) = &record.branch.session_id {
                crate::db::codex_session_service_tier::delete_session(&tx, session)?;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        inner.branches.insert(id.into(), record);
        for (request_key, request) in requests {
            inner.requests.insert(request_key, request);
        }
        if let Some(parent) = removed_identity {
            inner.leaders.remove(&key(&parent));
            inner.disabled.remove(&key(&parent));
            inner.verified_new_roots.remove(&key(&parent));
        }
        refresh_parents(&mut inner);
        Ok(())
    }

    #[cfg(test)]
    async fn reclaim(
        self: &Arc<Self>,
        parent: &LeaderIdentity,
        id: &str,
    ) -> Result<LeaderBranch, String> {
        self.reclaim_owned(parent, id, None, None).await
    }

    async fn reclaim_owned(
        self: &Arc<Self>,
        parent: &LeaderIdentity,
        id: &str,
        group_root: Option<&LeaderIdentity>,
        expected_branch_ids: Option<&[String]>,
    ) -> Result<LeaderBranch, String> {
        let idle_only = expected_branch_ids.is_some();
        let (ids, _retirement_guards) = {
            let mut inner = self.inner.lock();
            let record = if let Some(root) = group_root {
                let group = inner
                    .archived_groups
                    .get(&key(root))
                    .ok_or("Archived Leader group is missing")?;
                if !inner.deleting_groups.contains(&key(root))
                    || !archive::owned_branch_ids(&inner, group).iter().any(|candidate| candidate == id)
                {
                    return Err("Branch deletion is not owned by this whole-group action".into());
                }
                let record = inner.branches.get(id).ok_or("Unknown group branch")?;
                if !belongs(&record.branch, parent) || record.branch.state == "reclaimed" {
                    return Err("Branch deletion does not match its assigning main session".into());
                }
                record
            } else {
                self.child(&inner, parent, id)?
            };
            if record.branch.state == "reclaiming" {
                return Err("Collaboration session reclamation is already in progress".into());
            }
            let mut ids = Vec::new();
            Self::subtree(&inner, id, &mut HashSet::new(), &mut ids)?;
            if let Some(root) = group_root {
                let group = inner
                    .archived_groups
                    .get(&key(root))
                    .ok_or("Archived Leader group is missing")?;
                if ids.iter().any(|id| !archive::owned_branch_ids(&inner, group).contains(id)) {
                    return Err("Descendant deletion escapes this archived Leader group".into());
                }
            } else {
                // A separately archived descendant is user-retained history;
                // only its own restore or deletion may change it.
                for id in &ids {
                    let branch = &inner.branches.get(id).ok_or("Subtree branch is missing")?.branch;
                    archive::ensure_available(&inner, &branch.engine, branch.session_id.as_deref().unwrap_or_default(), Some(id))?;
                }
            }
            if ids.iter().any(|id| {
                inner
                    .branches
                    .get(id)
                    .is_some_and(|r| r.branch.state == "reclaiming" || r.stopping)
            }) {
                return Err("A descendant is already being stopped or reclaimed".into());
            }
            // The human-only path admits and fences the entire affected subtree
            // under this same lock. It never stops an active run as a side effect.
            let members = if idle_only {
                let expected = expected_branch_ids.unwrap();
                let expected_set: HashSet<_> = expected.iter().collect();
                if expected.len() != expected_set.len()
                    || expected_set != ids.iter().collect::<HashSet<_>>()
                {
                    return Err("Task subtree changed after confirmation. Review and confirm deletion again".into());
                }
                self.validate_branch_deletion(&inner, parent, &ids)?
            } else {
                Vec::new()
            };
            let mut staged = Vec::new();
            for id in &ids {
                let mut record = inner
                    .branches
                    .get(id)
                    .ok_or("Subtree branch is missing")?
                    .clone();
                record.branch.state = "reclaiming".into();
                record.branch.updated_at = (self.clock)();
                record.stopping = true;
                record.dirty = false;
                staged.push(record);
            }
            let mut conn = self.db.0.lock();
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            for record in &staged {
                write_branch(&tx, record)?;
            }
            tx.commit().map_err(|e| e.to_string())?;
            for record in staged {
                inner.branches.insert(record.branch.id.clone(), record);
            }
            let guards = members.into_iter().map(|member| {
                let identity = (member.engine, member.session_id);
                inner.retiring.insert(identity.clone());
                RetirementGuard { manager: Some(self.clone()), identity }
            }).collect::<Vec<_>>();
            if idle_only {
                for run in inner.runs.values_mut() {
                    if run.branch_id.as_ref().is_some_and(|id| ids.contains(id)) {
                        run.retired = true;
                        run.launch_pending = false;
                    }
                }
            }
            (ids, guards)
        };
        self.emit();
        if !idle_only {
            let retirement = match self.stop_runs(&ids).await {
                Ok(()) => self.wait_retired(&ids).await,
                Err(error) => Err(error),
            };
            if let Err(error) = retirement {
                self.reclaim_failed(&ids, &error)?;
                return Err(error);
            }
        }
        for branch_id in &ids {
            let branch = {
                self.inner
                    .lock()
                    .branches
                    .get(branch_id)
                    .ok_or("Subtree branch is missing")?
                    .branch
                    .clone()
            };
            if let Some(session) = &branch.session_id {
                let db = Arc::clone(&self.db);
                let delete = Arc::clone(&self.delete);
                let engine = branch.engine.clone();
                let session = session.clone();
                let result =
                    tauri::async_runtime::spawn_blocking(move || delete(&db, &engine, &session))
                        .await
                        .map_err(|e| format!("Transcript deletion worker failed: {e}"));
                let outcome = result.and_then(|result| result);
                if let Err(error) = outcome {
                    self.reclaim_failed(&ids, &format!("Reclamation failed: {error}"))?;
                    return Err(error);
                }
            }
            if let Err(error) = self.mark_reclaimed(branch_id) {
                let message=format!("Reclamation checkpoint failed; the transcript may already have been removed: {error}");
                self.reclaim_failed(&ids, &message)?;
                return Err(message);
            }
        }
        self.emit();
        self.emitter
            .emit_json(crate::event_sink::SESSIONS_CHANGED_EVENT, "null");
        let result = self.inner
            .lock()
            .branches
            .get(id)
            .map(|r| r.branch.clone())
            .ok_or_else(|| "Reclaimed branch is missing".into());
        // Drop the lookup lock before retirement guards reacquire it on exit.
        result
    }
}

#[tauri::command]
pub async fn task_branch_action(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::AppState>,
    parent_engine: String,
    parent_session_id: String,
    workspace_path: String,
    branch_id: String,
    action: String,
    ttl_seconds: Option<u64>,
) -> Result<LeaderBranch, String> {
    require_main(&window)?;
    let _task_action = crate::worker_host::task_action_guard().await?;
    branch_action(&state.db, parent_engine, parent_session_id, workspace_path, branch_id, action, ttl_seconds).await
}

pub(crate) async fn branch_action(db: &Db, parent_engine: String, parent_session_id: String, workspace_path: String, branch_id: String, action: String, ttl_seconds: Option<u64>) -> Result<LeaderBranch, String> {
    if action == "reclaim" {
        return Err("Shared branch actions cannot delete conversations. Use the deletion confirmation controls in the main local window".into());
    }
    let manager = manager()?;
    let parent = identity(&parent_engine, &parent_session_id, &workspace_path);
    let managed = manager.inner.lock().branches.values().any(|r| {
        r.branch.engine == parent_engine
            && r.branch.session_id.as_deref() == Some(&parent_session_id)
            && same_workspace(&r.branch.workspace_path, &workspace_path)
            && !fenced(&r.branch.state)
    });
    validate_parent(db, &parent, managed)?;
    {
        let inner = manager.inner.lock();
        manager.child(&inner, &parent, &branch_id)?;
    }
    match action.as_str() {
        "renew" => manager.renew(&parent, &branch_id, ttl_seconds),
        "stop" => manager.stop(&parent, &branch_id).await,
        "reclaim" => Err("Shared branch actions cannot delete conversations. Use the deletion confirmation controls in the main local window".into()),
        _ => Err("Unknown task branch action".into()),
    }
}

enum SendAction {
    Replay(Value),
    Start((LeaderBranch, String)),
    Steer {
        branch_id: String,
        engine: String,
        run_id: String,
        workspace_path: String,
        prompt: String,
        images: Vec<TaskImage>,
        fallback_to_queue: bool,
    },
}

impl LeaderManager {
    fn enqueue_send(
        &self,
        caller: &Caller,
        parent: &LeaderIdentity,
        permission: &str,
        args: &SendArgs,
        arguments: Value,
    ) -> Result<Value, String> {
        let mut inner = self.inner.lock();
        self.authorize(&inner, caller)?;
        if let Some(response) =
            self.replay(&inner, parent, &args.request_id, "task_send", &arguments)?
        {
            return Ok(response);
        }
        let resolved_id = self.resolve_child_id(&inner, parent, &args.branch_id)?;
        let check = |inner: &Inner| -> Result<(), String> {
            let rec = self.child(inner, parent, &resolved_id)?;
            if fenced(&rec.branch.state) || rec.stopping || rec.branch.handoff_to.is_some() {
                return Err("Collaboration session is being stopped, handed off, or reclaimed".into());
            }
            if rec.branch.queued_sends.len() >= MAX_QUEUED_SENDS {
                return Err(format!(
                    "Collaboration session already has {MAX_QUEUED_SENDS} queued follow-up sends; wait for pending work first"
                ));
            }
            Ok(())
        };
        check(&inner)?;
        let images = if args.images.is_empty() {
            Vec::new()
        } else {
            drop(inner);
            let captured = attachments::capture(&args.images, &parent.workspace_path)?;
            inner = self.inner.lock();
            self.authorize(&inner, caller)?;
            if let Some(response) =
                self.replay(&inner, parent, &args.request_id, "task_send", &arguments)?
            {
                return Ok(response);
            }
            check(&inner)?;
            captured
        };
        let now = (self.clock)();
        let fp = arguments_fingerprint(&arguments)?;
        let requested_branch_id = arguments
            .get("branch_id")
            .and_then(Value::as_str)
            .filter(|id| *id != resolved_id)
            .map(str::to_owned);
        let queued = QueuedTaskSend {
            request_id: args.request_id.clone(),
            requested_branch_id: requested_branch_id.clone(),
            message: args.message.clone(),
            images,
            permission: permission.into(),
            arguments_fingerprint: fp.clone(),
            delivery_mode: args.delivery_mode.clone(),
            enqueued_at: now,
        };
        let mut record = inner
            .branches
            .get(&resolved_id)
            .ok_or("Unknown branch")?
            .clone();
        record.branch.queued_sends.push(queued);
        let queue_position = record.branch.queued_sends.len();
        record.branch.updated_at = now;
        let response = json!({
            "requestId": args.request_id,
            "requestState": "queued",
            "status": "queued",
            "deliveryApplied": "queued",
            "queuePosition": queue_position,
            "next": "end_turn_for_wakeup",
            "branch": tool_branch(&record.branch, MAX_TOOL_RESPONSE_BYTES - 8192)?,
        });
        let request = Request {
            parent: parent.clone(),
            request_id: args.request_id.clone(),
            method: "task_send".into(),
            arguments: Value::Null,
            arguments_fingerprint: Some(fp),
            branch_id: resolved_id.clone(),
            requested_branch_id,
            state: "queued".into(),
            response: Some(response.clone()),
            error: None,
            projection: None,
            projection_invalid: false,
        };
        let mut conn = self.db.0.lock();
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        write_request(&tx, &request)?;
        write_branch(&tx, &record)?;
        tx.commit().map_err(|e| e.to_string())?;
        record.dirty = false;
        inner.branches.insert(resolved_id, record);
        inner
            .requests
            .insert((key(parent), args.request_id.clone()), request);
        drop(conn);
        drop(inner);
        self.emit();
        Ok(response)
    }

    fn prepare_send_action(
        &self,
        caller: &Caller,
        parent: &LeaderIdentity,
        permission: &str,
        args: &SendArgs,
        arguments: Value,
    ) -> Result<SendAction, String> {
        let mode = args
            .delivery_mode
            .clone()
            .unwrap_or(SendDeliveryMode::Queue);
        {
            let inner = self.inner.lock();
            self.authorize(&inner, caller)?;
            if let Some(response) =
                self.replay(&inner, parent, &args.request_id, "task_send", &arguments)?
            {
                return Ok(SendAction::Replay(response));
            }
            let resolved_id = self.resolve_child_id(&inner, parent, &args.branch_id)?;
            let previous = self.child(&inner, parent, &resolved_id)?;
            if fenced(&previous.branch.state)
                || previous.stopping
                || previous.branch.handoff_to.is_some()
            {
                return Err(
                    "Collaboration session is still running or being reclaimed; wait or stop it before sending"
                        .into(),
                );
            }
            let busy_running = self.active(&inner, &previous.branch)
                && matches!(previous.branch.state.as_str(), "starting" | "running");
            let waiting_or_held = previous.branch.cost_approval.is_some()
                || matches!(
                    previous.branch.state.as_str(),
                    "awaiting_cost_approval" | "waiting"
                );
            let has_queued = !previous.branch.queued_sends.is_empty();
            if busy_running || waiting_or_held || has_queued {
                match mode {
                    SendDeliveryMode::RejectIfBusy => {
                        return Err(
                            "Collaboration session is still running or being reclaimed; wait or stop it before sending"
                                .into(),
                        );
                    }
                    SendDeliveryMode::Queue => {
                        drop(inner);
                        return self
                            .enqueue_send(caller, parent, permission, args, arguments)
                            .map(SendAction::Replay);
                    }
                    SendDeliveryMode::Steer | SendDeliveryMode::Auto => {
                        let fallback_to_queue = mode == SendDeliveryMode::Auto;
                        let supports_steer = matches!(previous.branch.engine.as_str(), "codex" | "claude");
                        let live_run = previous.branch.run_id.clone();
                        if !busy_running || waiting_or_held || has_queued || !supports_steer || live_run.is_none() {
                            if fallback_to_queue {
                                drop(inner);
                                return self
                                    .enqueue_send(caller, parent, permission, args, arguments)
                                    .map(SendAction::Replay);
                            }
                            return Err(
                                "STEER_UNSUPPORTED_OR_NOT_LIVE: target collaboration session cannot accept live steer right now; use delivery_mode=\"queue\" or \"auto\""
                                    .into(),
                            );
                        }
                        let engine = previous.branch.engine.clone();
                        let workspace_path = previous.branch.workspace_path.clone();
                        let prompt = format!(
                            "[Message from CC GUI {}]\n\n{}",
                            json!({
                                "engine": previous.branch.parent_engine,
                                "session_id": previous.branch.parent_session_id,
                            }),
                            args.message
                        );
                        drop(inner);
                        let images = if args.images.is_empty() {
                            Vec::new()
                        } else {
                            attachments::capture(&args.images, &parent.workspace_path)?
                        };
                        return Ok(SendAction::Steer {
                            branch_id: resolved_id,
                            engine,
                            run_id: live_run.expect("checked"),
                            workspace_path,
                            prompt,
                            images,
                            fallback_to_queue,
                        });
                    }
                }
            }
        }
        match self.reserve_send(caller, parent, permission, args, arguments)? {
            Reservation::Replay(response) => Ok(SendAction::Replay(response)),
            Reservation::Start(start) => Ok(SendAction::Start(start)),
        }
    }

    fn record_steered_send(
        &self,
        parent: &LeaderIdentity,
        branch_id: &str,
        args: &SendArgs,
        arguments: &Value,
    ) -> Result<Value, String> {
        let mut inner = self.inner.lock();
        let branch = self.child(&inner, parent, branch_id)?.branch.clone();
        let response = json!({
            "requestId": args.request_id,
            "requestState": "steered",
            "status": "steered",
            "deliveryApplied": "steer",
            "next": "end_turn_for_wakeup",
            "branch": tool_branch(&branch, MAX_TOOL_RESPONSE_BYTES - 8192)?,
        });
        let request = Request {
            parent: parent.clone(),
            request_id: args.request_id.clone(),
            method: "task_send".into(),
            arguments: Value::Null,
            arguments_fingerprint: Some(arguments_fingerprint(arguments)?),
            branch_id: branch_id.into(),
            requested_branch_id: arguments
                .get("branch_id")
                .and_then(Value::as_str)
                .filter(|id| *id != branch_id)
                .map(str::to_owned),
            state: "steered".into(),
            response: Some(response.clone()),
            error: None,
            projection: None,
            projection_invalid: false,
        };
        let conn = self.db.0.lock();
        write_request(&conn, &request)?;
        drop(conn);
        inner
            .requests
            .insert((key(parent), args.request_id.clone()), request);
        drop(inner);
        self.emit();
        Ok(response)
    }

    /// Pop the next queued send on `branch_id` and transition it through the
    /// normal cost-approval check (`hold_send` or `start_send`). Never bypasses
    /// cold-cache cost review.
    pub(super) fn dequeue_next_send(
        &self,
        branch_id: &str,
    ) -> Result<Option<(LeaderIdentity, String, LeaderBranch, String, String)>, String> {
        let (parent, queued, sampled_branch) = {
            let inner = self.inner.lock();
            if inner.shutdown {
                return Ok(None);
            }
            let Some(record) = inner.branches.get(branch_id) else {
                return Ok(None);
            };
            if fenced(&record.branch.state)
                || record.stopping
                || record.branch.handoff_to.is_some()
                || self.active(&inner, &record.branch)
                || record.branch.cost_approval.is_some()
                || record.branch.state == "awaiting_cost_approval"
                || record.branch.session_id.is_none()
            {
                return Ok(None);
            }
            let Some(head) = record.branch.queued_sends.first().cloned() else {
                return Ok(None);
            };
            let parent = identity(
                &record.branch.parent_engine,
                &record.branch.parent_session_id,
                record.branch.parent_workspace(),
            );
            (parent, head, record.branch.clone())
        };
        let args = SendArgs {
            branch_id: branch_id.to_string(),
            request_id: queued.request_id.clone(),
            message: queued.message.clone(),
            images: queued.images.iter().map(|i| i.source.clone()).collect(),
            delivery_mode: queued.delivery_mode.clone(),
        };
        let arguments = encoded(&SendArgs {
            branch_id: queued
                .requested_branch_id
                .clone()
                .unwrap_or_else(|| branch_id.to_string()),
            ..args.clone()
        })?;
        // Check small-context exemption off-lock when cache looks cold/unknown.
        let initial_cache = self.send_cache(&sampled_branch)?;
        let small_context = if !crate::history::prompt_cache::cache_time_limit_disabled(
            &sampled_branch.engine,
            sampled_branch.model.as_deref(),
        ) && cost_approval::requires_approval(initial_cache.as_ref(), (self.clock)())
        {
            self.read_small_context(&sampled_branch)?
        } else {
            None
        };
        let mut inner = self.inner.lock();
        if inner.shutdown {
            return Ok(None);
        }
        let Some(current) = inner.branches.get(branch_id) else {
            return Ok(None);
        };
        if fenced(&current.branch.state)
            || current.stopping
            || current.branch.handoff_to.is_some()
            || self.active(&inner, &current.branch)
            || current.branch.cost_approval.is_some()
            || current.branch.state == "awaiting_cost_approval"
            || current.branch.queued_sends.first().map(|q| q.request_id.as_str())
                != Some(queued.request_id.as_str())
        {
            return Ok(None);
        }
        let current_branch = current.branch.clone();
        let small = match small_context.as_ref() {
            Some(evidence) if same_assignment_source(&current_branch, &sampled_branch) => {
                self.small_context_still_matches(&current_branch, evidence)?
            }
            _ => false,
        };
        let cache = self.send_cache(&current_branch)?;
        let needs_cost_approval = !small
            && !crate::history::prompt_cache::cache_time_limit_disabled(
                &current_branch.engine,
                current_branch.model.as_deref(),
            )
            && cost_approval::requires_approval(cache.as_ref(), (self.clock)());
        // Pop the head item before hold_send / start_send commits, and restore on error.
        let popped = inner.branches.get_mut(branch_id).and_then(|rec| {
            if rec.branch.queued_sends.first().map(|q| q.request_id.as_str())
                == Some(queued.request_id.as_str())
            {
                Some(rec.branch.queued_sends.remove(0))
            } else {
                None
            }
        });
        let restore_on_err = |inner: &mut Inner, item: Option<QueuedTaskSend>| {
            if let Some(item) = item {
                if let Some(rec) = inner.branches.get_mut(branch_id) {
                    rec.branch.queued_sends.insert(0, item);
                }
            }
        };
        if needs_cost_approval {
            if let Err(err) = self.hold_send(
                &mut inner,
                &parent,
                &queued.permission,
                &args,
                &arguments,
                queued.images,
                cache,
            ) {
                restore_on_err(&mut inner, popped);
                return Err(err);
            }
            drop(inner);
            self.emit();
            return Ok(None);
        }
        match self.start_send(
            &mut inner,
            &parent,
            &queued.permission,
            &args,
            arguments,
            queued.images,
        ) {
            Ok(Reservation::Start((branch, run_id))) => {
                drop(inner);
                self.emit();
                Ok(Some((
                    parent,
                    queued.request_id,
                    branch,
                    run_id,
                    queued.permission,
                )))
            }
            Ok(Reservation::Replay(_)) => Ok(None),
            Err(err) => {
                restore_on_err(&mut inner, popped);
                Err(err)
            }
        }
    }

    fn maybe_schedule_queued_drain(&self, branch_id: String) {
        let Some(app) = APP_HANDLE.get().cloned() else {
            return;
        };
        let Some(manager) = MANAGER.get().cloned() else {
            return;
        };
        tauri::async_runtime::spawn(async move {
            let next = tauri::async_runtime::spawn_blocking({
                let manager = Arc::clone(&manager);
                let branch_id = branch_id.clone();
                move || manager.dequeue_next_send(&branch_id)
            })
            .await
            .ok()
            .and_then(Result::ok)
            .flatten();
            if let Some((parent, request_id, branch, run_id, permission)) = next {
                let state = app.state::<crate::AppState>();
                let result = launch_assignment(&state, branch, permission, &run_id).await;
                let _ = manager.acknowledge(&parent, &request_id, &run_id, result);
            }
        });
    }

    fn validate_answer_child_question(
        &self,
        caller: &Caller,
        parent: &LeaderIdentity,
        args: &AnswerQuestionArgs,
    ) -> Result<(String, String), String> {
        let inner = self.inner.lock();
        self.authorize(&inner, caller)?;
        let resolved_id = self.resolve_child_id(&inner, parent, &args.branch_id)?;
        let record = self.child(&inner, parent, &resolved_id)?;
        if fenced(&record.branch.state) || record.stopping || record.branch.handoff_to.is_some() {
            return Err("Collaboration session is stopped, handed off, or reclaimed".into());
        }
        let Some(question) = record.questions.get(&args.question_request_id) else {
            return Err("No matching pending question on this assigned collaboration session".into());
        };
        if question.is_approval {
            return Err(
                "QUESTION_IS_APPROVAL_REQUIRES_HUMAN: Permission and approval prompts must be confirmed by the human in the GUI."
                    .into(),
            );
        }
        let target_key = record
            .branch
            .run_id
            .clone()
            .or_else(|| record.branch.session_id.clone())
            .ok_or("Collaboration session has no active run or session to receive the answer")?;
        Ok((resolved_id, target_key))
    }
}

pub async fn dispatch(
    state: &crate::AppState,
    caller: Caller,
    method: &str,
    arguments: Value,
) -> Result<Value, String> {
    let parent = identity(&caller.engine, &caller.session_id, &caller.workspace_path);
    let response = match dispatch_unbudgeted(state, caller.clone(), method, arguments.clone()).await {
        Ok(response) => response,
        Err(error) => return Err(manager()?.budget_dispatch_error(&caller, &parent, &arguments, &error)?),
    };
    // Queries charge only when delivering, not on internal wait-loop snapshots.
    if matches!(method, "task_list" | "task_wait") { return Ok(response); }
    let manager = manager()?;
    let inner = manager.inner.lock();
    manager.budget_response_locked(&inner, &parent, response)
}

async fn dispatch_unbudgeted(
    state: &crate::AppState,
    caller: Caller,
    method: &str,
    arguments: Value,
) -> Result<Value, String> {
    let arguments = validate_arguments(method, arguments)?;
    let manager = manager()?;
    let (parent, _) = {
        let inner = manager.inner.lock();
        manager.authorize(&inner, &caller)?
    };
    let managed = {
        let mut inner = manager.inner.lock();
        prune_verified_roots(&mut inner, &state.db.0.lock())?;
        inner.runs.get(&caller.run_id).is_some_and(|run| {
            run.branch_id.is_some() || inner.verified_new_roots.contains_key(&key(&parent))
        })
    };
    validate_parent(&state.db, &parent, managed)?;
    match method {
        "task_spawn" => collaboration_dispatch::spawn_assignment(state, manager, Some(&caller), &parent, arguments).await,
        "task_send" => {
            let args: SendArgs = decode(arguments.clone())?;
            let permission = {
                let inner = manager.inner.lock();
                if let Some(response) = manager.replay(&inner, &parent, &args.request_id, method, &arguments)? {
                    return Ok(response);
                }
                let id = manager.resolve_child_id(&inner, &parent, &args.branch_id)?;
                manager.child(&inner, &parent, &id)?.permission.clone()
            };
            let action = tauri::async_runtime::spawn_blocking({
                let manager = Arc::clone(&manager);
                let caller = caller.clone();
                let parent = parent.clone();
                let permission = permission.clone();
                let args = args.clone();
                let arguments = arguments.clone();
                move || manager.prepare_send_action(&caller, &parent, &permission, &args, arguments)
            })
            .await
            .map_err(|error| format!("Task continuation review failed: {error}"))??;
            match action {
                SendAction::Replay(response) => Ok(response),
                SendAction::Start((branch, run_id)) => {
                    manager.emit();
                    let result = launch_assignment(state, branch, permission, &run_id).await;
                    manager.acknowledge(&parent, &args.request_id, &run_id, result)
                }
                SendAction::Steer {
                    branch_id,
                    engine,
                    run_id,
                    workspace_path,
                    prompt,
                    images,
                    fallback_to_queue,
                } => {
                    let image_paths = attachments::paths(&images)?.unwrap_or_default();
                    let steered = crate::engine::send_follow_up_inner(
                        &state.processes,
                        &run_id,
                        &engine,
                        std::path::Path::new(&workspace_path),
                        &prompt,
                        &image_paths,
                    )
                    .await?;
                    if steered {
                        return manager.record_steered_send(&parent, &branch_id, &args, &arguments);
                    }
                    if fallback_to_queue {
                        return tauri::async_runtime::spawn_blocking({
                            let manager = Arc::clone(&manager);
                            let caller = caller.clone();
                            let parent = parent.clone();
                            let permission = permission.clone();
                            let args = args.clone();
                            let arguments = arguments.clone();
                            move || manager.enqueue_send(&caller, &parent, &permission, &args, arguments)
                        })
                        .await
                        .map_err(|error| format!("Task queue fallback failed: {error}"))?;
                    }
                    Err(
                        "STEER_UNSUPPORTED_OR_NOT_LIVE: live turn could not accept steer; use delivery_mode=\"queue\" or \"auto\""
                            .into(),
                    )
                }
            }
        }
        "task_answer_question" => {
            let args: AnswerQuestionArgs = decode(arguments)?;
            let (resolved_id, target_key) =
                manager.validate_answer_child_question(&caller, &parent, &args)?;
            crate::engine::answer_non_approval_question_inner(
                state,
                target_key,
                args.question_request_id.clone(),
                args.answers,
            )
            .await?;
            Ok(json!({
                "answered": true,
                "branchId": resolved_id,
                "questionRequestId": args.question_request_id,
            }))
        }
        "task_list" => {
            let args: ListArgs = decode(arguments)?;
            manager.checkpoint()?;
            let inner = manager.inner.lock();
            manager.authorize(&inner, &caller)?;
            let result = manager.list_response_with_options(&inner, &parent, args.include_task.unwrap_or(false), args.include_result.unwrap_or(false))?;
            drop(inner);
            if let Some(views) = result["branches"].as_array() { manager.consume_parent_wakeups(&parent, views)?; }
            Ok(result)
        }
        "task_wait" => {
            let args: WaitArgs = decode(arguments)?;
            manager.wait_for_children(&caller, &parent, &args).await
        }
        "task_renew" => {
            let args: RenewArgs = decode(arguments)?;
            tool_branch(
                &manager.renew(&parent, &args.branch_id, Some(args.ttl_seconds))?,
                MAX_TOOL_RESPONSE_BYTES - 8192,
            )
        }
        "task_stop" => {
            let args: BranchArgs = decode(arguments)?;
            tool_branch(
                &manager.stop(&parent, &args.branch_id).await?,
                MAX_TOOL_RESPONSE_BYTES - 8192,
            )
        }
        _ => Err("Unknown task method".into()),
    }
}

#[cfg(test)]
mod tests;

#[tauri::command]
pub async fn task_delete_branch(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::AppState>,
    parent_engine: String,
    parent_session_id: String,
    workspace_path: String,
    branch_id: String,
    expected_branch_ids: Vec<String>,
) -> Result<LeaderSnapshot, String> {
    require_main(&window)?;
    let _task_action = crate::worker_host::task_action_guard().await?;
    supported(&parent_engine)?;
    text_limit(&parent_session_id, "parent_session_id", 256)?;
    text_limit(&branch_id, "branch_id", 256)?;
    validate_workspace(&state.db, &workspace_path)?;
    manager()?.delete_branch_for_user(
        &identity(&parent_engine, &parent_session_id, &workspace_path),
        &branch_id,
        &expected_branch_ids,
    ).await
}
