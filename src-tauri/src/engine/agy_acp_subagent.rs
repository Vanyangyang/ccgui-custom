//! Recursive AGY subagent / `/teamwork` transcript progress monitor.
//!
//! Tracks a root subagent (`invoke_subagent` / `send_message`) and any nested
//! child subagents, peer-messaged team agents, and background tasks under the
//! same AGY `brain/` directory so CCGUI keeps the ACP session alive while the
//! team is actively working and streams real-time progress to `RunStatusStrip`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::continuation::NATIVE_ERROR_QUIET_WINDOW;
use super::support::{
    arg_bool, arg_str, arg_str_vec, canonical_tool_key, extract_owned_bg_task_id,
    extract_quoted_after, extract_subagent_conversation_id, extract_token_after,
    has_subagent_creation_receipt, is_global_tasks_stopped_notice, is_safe_id_token,
    normalize_tool_args, read_new_jsonl_lines, summarize_bare_command, truncate_chars,
    truncate_one_line, MAX_PROGRESS_CHARS, MAX_PROGRESS_LINES,
};

const MAX_TREE_NODES: usize = 32;
const MAX_TREE_DEPTH: usize = 4;
const MAX_RECENT_EVENTS: usize = 6;
const MAX_SEEN_STEPS_PER_NODE: usize = 4096;
const PEER_RESUME_SCAN_BYTES: u64 = 256 * 1024;
const MAX_SWARM_PLAN_BYTES: u64 = 64 * 1024;

/// Grace window before settling a subagent tree that became completely idle
/// without sending a message to the parent (protects handoffs between
/// grandchildren and the root sentinel).
pub(super) const SUBAGENT_SILENT_IDLE_GRACE: Duration = Duration::from_secs(8);

/// Grace window for a peer/upstream agent adopted via `send_message` from a
/// descendant (e.g. Interviewer -> Project Sentinel) before its incoming
/// `SYSTEM_MESSAGE` lands on disk.
pub(super) const SUBAGENT_PEER_WAKE_GRACE: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq, Eq)]
enum NodeRunState {
    Starting { expires_at: Option<Instant> },
    Working,
    Idle { since: Instant },
    ErrorRetrying { message: String, since: Instant },
    Stopped,
}

#[derive(Clone, Debug)]
struct NodePendingSubagent {
    role: String,
}

#[derive(Clone, Debug)]
struct NodePendingMessage {
    recipient: String,
    created_at: Option<String>,
}

#[derive(Clone, Debug)]
struct NodePendingBgTask {
    label: String,
    ambient: bool,
}

#[derive(Clone, Debug)]
enum NodeKillTarget {
    TaskIds(Vec<String>),
    AllSubagents,
}

#[derive(Clone, Debug)]
struct NodeBgTask {
    id: String,
    raw_id: String,
    label: String,
    running: bool,
    ambient: bool,
}

impl NodeBgTask {
    fn matches_id(&self, candidate: &str) -> bool {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            return false;
        }
        let short = trimmed.rsplit('/').next().unwrap_or(trimmed);
        self.id == trimmed || self.raw_id == trimmed || self.id == short
    }
}

#[derive(Clone, Debug)]
struct SubagentNode {
    id: String,
    parent_id: String,
    depth: usize,
    label: String,
    transcript_path: PathBuf,
    transcript_offset: u64,
    swarm_plan_path: PathBuf,
    swarm_plan_len: Option<u64>,
    swarm_goal: Option<String>,
    seen_steps: HashSet<u64>,
    step_count: usize,
    has_seen_transcript: bool,
    state: NodeRunState,
    current_action: Option<String>,
    pending_subagents: Vec<NodePendingSubagent>,
    pending_messages: Vec<NodePendingMessage>,
    pending_bg_tasks: VecDeque<NodePendingBgTask>,
    pending_kills: Vec<NodeKillTarget>,
    bg_tasks: Vec<NodeBgTask>,
    /// Tracks the latest `created_at` of `SYSTEM_MESSAGE` received from each
    /// sender id so an out-of-order poll of a child's `send_message` never
    /// falsely revives a parent/peer that already consumed that message.
    last_sys_msg_from: HashMap<String, String>,
}

impl SubagentNode {
    fn new(
        brain_root: &Path,
        id: String,
        parent_id: String,
        depth: usize,
        label: String,
        initial_offset: u64,
        starting_expires_at: Option<Instant>,
    ) -> Self {
        let node_brain = brain_root.join(&id);
        let transcript_path = node_brain
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");
        let swarm_plan_path = node_brain
            .join(".system_generated")
            .join("swarm")
            .join("plan.json");
        Self {
            id,
            parent_id,
            depth,
            label,
            transcript_path,
            transcript_offset: initial_offset,
            swarm_plan_path,
            swarm_plan_len: None,
            swarm_goal: None,
            seen_steps: HashSet::new(),
            step_count: 0,
            has_seen_transcript: false,
            state: NodeRunState::Starting {
                expires_at: starting_expires_at,
            },
            current_action: None,
            pending_subagents: Vec::new(),
            pending_messages: Vec::new(),
            pending_bg_tasks: VecDeque::new(),
            pending_kills: Vec::new(),
            bg_tasks: Vec::new(),
            last_sys_msg_from: HashMap::new(),
        }
    }

    fn is_self_active(&self, now: Instant) -> bool {
        match &self.state {
            NodeRunState::Working => true,
            NodeRunState::Starting { expires_at } => {
                expires_at.is_none_or(|until| now < until)
            }
            NodeRunState::ErrorRetrying { since, .. } => {
                now.saturating_duration_since(*since) < NATIVE_ERROR_QUIET_WINDOW
            }
            NodeRunState::Idle { .. } | NodeRunState::Stopped => false,
        }
    }

    fn has_running_non_ambient_bg(&self) -> bool {
        self.bg_tasks.iter().any(|t| t.running && !t.ambient)
    }

    fn status_glyph(&self, now: Instant) -> &'static str {
        match &self.state {
            NodeRunState::Stopped => "■",
            NodeRunState::ErrorRetrying { .. } => "!",
            NodeRunState::Idle { .. } if !self.has_running_non_ambient_bg() => "✓",
            NodeRunState::Starting { expires_at }
                if expires_at.is_some_and(|until| now >= until)
                    && !self.has_running_non_ambient_bg() =>
            {
                "✓"
            }
            _ => "●",
        }
    }
}

pub(super) struct SubagentPollOutcome {
    pub progressed: bool,
    pub progress_text: Option<String>,
}

struct DiscoveredChild {
    id: String,
    parent_id: String,
    depth: usize,
    label: String,
    via_send_message: bool,
    send_created_at: Option<String>,
}

#[derive(Clone, Debug)]
pub(super) struct SubagentMonitor {
    brain_root: PathBuf,
    parent_session_id: String,
    nodes: Vec<SubagentNode>,
    recent_events: VecDeque<String>,
    awaiting_settle_after_parent_msg: bool,
    last_rendered_progress: Option<String>,
}

impl SubagentMonitor {
    pub(super) fn new(
        brain_root: PathBuf,
        parent_session_id: String,
        root_id: String,
        label: String,
        pre_send_offset: Option<u64>,
    ) -> Self {
        let initial_offset = pre_send_offset.unwrap_or(0);
        let root = SubagentNode::new(
            &brain_root,
            root_id,
            parent_session_id.clone(),
            0,
            label,
            initial_offset,
            None,
        );
        Self {
            brain_root,
            parent_session_id,
            nodes: vec![root],
            recent_events: VecDeque::new(),
            awaiting_settle_after_parent_msg: false,
            last_rendered_progress: None,
        }
    }

    pub(super) fn root_id(&self) -> &str {
        self.nodes
            .first()
            .map(|n| n.id.as_str())
            .unwrap_or("")
    }

    pub(super) fn contains_id(&self, candidate: &str) -> bool {
        let trimmed = candidate.trim();
        !trimmed.is_empty() && self.nodes.iter().any(|n| n.id == trimmed)
    }

    pub(super) fn is_root_id(&self, candidate: &str) -> bool {
        let trimmed = candidate.trim();
        !trimmed.is_empty() && self.root_id() == trimmed
    }

    pub(super) fn has_transcript_evidence(&self) -> bool {
        self.nodes.iter().any(|n| n.has_seen_transcript)
    }

    pub(super) fn mark_stopped(&mut self) {
        for node in &mut self.nodes {
            node.state = NodeRunState::Stopped;
            for bg in &mut node.bg_tasks {
                bg.running = false;
            }
        }
        self.awaiting_settle_after_parent_msg = false;
    }

    /// Parent sent a follow-up `send_message` to the root or a descendant node
    /// within the current run; reactivate it so the run stays alive.
    pub(super) fn reactivate_target(&mut self, target_id: &str) {
        self.awaiting_settle_after_parent_msg = false;
        let trimmed = target_id.trim();
        if let Some(node) = self.nodes.iter_mut().find(|n| n.id == trimmed) {
            node.state = NodeRunState::Starting { expires_at: None };
            node.current_action = Some("已唤醒，等待响应".to_string());
        } else if let Some(root) = self.nodes.first_mut() {
            root.state = NodeRunState::Starting { expires_at: None };
            root.current_action = Some("已唤醒，等待响应".to_string());
        }
    }

    /// Record that the parent's `transcript.jsonl` received a non-error
    /// `SYSTEM_MESSAGE` from either the root subagent or one of its descendants.
    pub(super) fn on_parent_received_message(&mut self, sender_id: &str, now: Instant) {
        let _ = self.poll(now);
        // Only treat this message as a potential turn-completion signal when no
        // descendant agent or non-ambient child background task is currently
        // running. Interim progress updates sent while workers are active must
        // keep the team running without latching completion.
        if !self.has_active_descendants_or_bg(now) {
            self.awaiting_settle_after_parent_msg = true;
        }
        if let Some(node) = self.nodes.iter_mut().find(|n| n.id == sender_id.trim()) {
            let note = format!("{}: 已向主会话回报", node.label);
            push_recent_event(&mut self.recent_events, note);
        }
    }

    pub(super) fn has_active_descendants_or_bg(&self, now: Instant) -> bool {
        if self
            .nodes
            .first()
            .is_some_and(|root| root.has_running_non_ambient_bg())
        {
            return true;
        }
        self.nodes
            .iter()
            .skip(1)
            .any(|node| node.is_self_active(now) || node.has_running_non_ambient_bg())
    }

    pub(super) fn is_tree_active(&self, now: Instant) -> bool {
        self.nodes
            .iter()
            .any(|node| node.is_self_active(now) || node.has_running_non_ambient_bg())
    }

    /// Decide whether the monitored subagent tree has conclusively settled.
    /// Returns `None` while the subagent (or any tracked team member) is still
    /// running or while the parent continuation is still reacting to its message.
    pub(super) fn reconcile_status(
        &self,
        now: Instant,
        parent_continuation_active: bool,
    ) -> Option<&'static str> {
        let root = self.nodes.first()?;
        if root.state == NodeRunState::Stopped {
            return Some("stopped");
        }
        if !self.has_transcript_evidence() {
            if self.awaiting_settle_after_parent_msg && !parent_continuation_active {
                return Some("completed");
            }
            return None;
        }
        if self.is_tree_active(now) {
            return None;
        }
        if let NodeRunState::ErrorRetrying { since, .. } = &root.state {
            if now.saturating_duration_since(*since) >= NATIVE_ERROR_QUIET_WINDOW {
                return Some("failed");
            }
            return None;
        }
        if parent_continuation_active {
            // Keep the task in `running` while the parent is still handling the
            // subagent's message (e.g. calling `ask_question` -> `send_message`),
            // because the frontend locks confirmed terminal statuses per run.
            return None;
        }
        if self.awaiting_settle_after_parent_msg {
            return Some("completed");
        }
        let all_idle_long_enough = self.nodes.iter().all(|node| match &node.state {
            NodeRunState::Idle { since } => {
                now.saturating_duration_since(*since) >= SUBAGENT_SILENT_IDLE_GRACE
            }
            NodeRunState::Stopped => true,
            NodeRunState::Starting { expires_at } => {
                expires_at.is_some_and(|until| now >= until)
            }
            NodeRunState::ErrorRetrying { since, .. } => {
                now.saturating_duration_since(*since) >= NATIVE_ERROR_QUIET_WINDOW
            }
            NodeRunState::Working => false,
        });
        if all_idle_long_enough {
            return Some("completed");
        }
        None
    }

    pub(super) fn poll(&mut self, now: Instant) -> SubagentPollOutcome {
        let mut progressed = false;
        let mut idx = 0;
        let mut guard = 0;
        while idx < self.nodes.len() && guard < MAX_TREE_NODES * 2 {
            guard += 1;
            let (node_progressed, discovered, new_root_work, stopped_targets) =
                self.poll_node(idx, now);
            if node_progressed {
                progressed = true;
            }
            if new_root_work {
                self.awaiting_settle_after_parent_msg = false;
            }
            for target in stopped_targets {
                self.apply_node_kill(idx, &target);
                progressed = true;
            }
            for child in discovered {
                if self.adopt_discovered_child(child, now) {
                    progressed = true;
                    self.awaiting_settle_after_parent_msg = false;
                }
            }
            idx += 1;
        }

        let rendered = self.render_progress(now);
        if rendered != self.last_rendered_progress {
            self.last_rendered_progress = rendered.clone();
        }
        SubagentPollOutcome {
            progressed,
            progress_text: rendered,
        }
    }

    fn poll_node(
        &mut self,
        idx: usize,
        now: Instant,
    ) -> (bool, Vec<DiscoveredChild>, bool, Vec<NodeKillTarget>) {
        let mut progressed = false;
        let mut discovered = Vec::new();
        let mut new_work_clears_settle = false;
        let mut stopped_targets = Vec::new();

        // Optional swarm overview goal (`plan.json`).
        if let Ok(meta) = std::fs::metadata(&self.nodes[idx].swarm_plan_path) {
            let len = meta.len();
            if self.nodes[idx].swarm_plan_len != Some(len) && len > 0 && len <= MAX_SWARM_PLAN_BYTES
            {
                self.nodes[idx].swarm_plan_len = Some(len);
                if let Ok(bytes) = std::fs::read(&self.nodes[idx].swarm_plan_path) {
                    if let Ok(val) = serde_json::from_slice::<Value>(&bytes) {
                        let title = val
                            .pointer("/goal/title")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty());
                        let line = val
                            .pointer("/goal/line")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty());
                        let combined = match (title, line) {
                            (Some(t), Some(l)) => Some(truncate_one_line(&format!("{t} — {l}"), 96)),
                            (Some(t), None) => Some(truncate_one_line(t, 96)),
                            (None, Some(l)) => Some(truncate_one_line(l, 96)),
                            (None, None) => None,
                        };
                        if combined != self.nodes[idx].swarm_goal {
                            self.nodes[idx].swarm_goal = combined;
                            progressed = true;
                        }
                    }
                }
            }
        }

        let transcript_path = self.nodes[idx].transcript_path.clone();
        let mut offset = self.nodes[idx].transcript_offset;
        let lines = read_new_jsonl_lines(&transcript_path, &mut offset);
        if offset != self.nodes[idx].transcript_offset {
            self.nodes[idx].transcript_offset = offset;
            self.nodes[idx].has_seen_transcript = true;
            progressed = true;
        } else if !self.nodes[idx].has_seen_transcript && transcript_path.is_file() {
            if std::fs::metadata(&transcript_path).is_ok_and(|m| m.len() > 0) {
                self.nodes[idx].has_seen_transcript = true;
            }
        }

        for line in lines {
            let Ok(step) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let step_index = step.get("step_index").and_then(Value::as_u64);
            if let Some(si) = step_index {
                let seen = &mut self.nodes[idx].seen_steps;
                if seen.contains(&si) {
                    continue;
                }
                if seen.len() < MAX_SEEN_STEPS_PER_NODE {
                    seen.insert(si);
                }
            }
            self.nodes[idx].step_count = self.nodes[idx].step_count.saturating_add(1);
            let step_type = step.get("type").and_then(Value::as_str).unwrap_or("");
            let source = step.get("source").and_then(Value::as_str).unwrap_or("");
            let status = step.get("status").and_then(Value::as_str).unwrap_or("");
            let content = step.get("content").and_then(Value::as_str).unwrap_or("");
            let created_at = step
                .get("created_at")
                .and_then(Value::as_str)
                .map(str::to_string);

            if step_type == "PLANNER_RESPONSE" {
                let tool_calls = step
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .filter(|calls| !calls.is_empty());

                if let Some(calls) = tool_calls {
                    self.nodes[idx].state = NodeRunState::Working;
                    let mut summaries = Vec::new();
                    let mut has_non_parent_message_work = false;
                    for call in calls {
                        let raw_name = call.get("name").and_then(Value::as_str).unwrap_or("");
                        let key = canonical_tool_key(raw_name);
                        let args = normalize_tool_args(
                            call.get("args")
                                .or_else(|| call.get("arguments"))
                                .or_else(|| call.get("input")),
                        );
                        match key.as_str() {
                            "invokesubagent" => {
                                has_non_parent_message_work = true;
                                let sub_type =
                                    arg_str(args.as_ref(), &["TypeName", "typeName"]);
                                let role = arg_str(
                                    args.as_ref(),
                                    &["Role", "role", "TypeName", "typeName"],
                                )
                                .unwrap_or_else(|| "Subagent".to_string());
                                let label = format_subagent_label(
                                    sub_type.as_deref(),
                                    Some(&role),
                                );
                                summaries.push(format!("启动 {label}"));
                                self.nodes[idx].pending_subagents.push(NodePendingSubagent {
                                    role: label,
                                });
                            }
                            "sendmessage" => {
                                let recipient =
                                    arg_str(args.as_ref(), &["Recipient", "recipient"]);
                                if let Some(ref target) = recipient {
                                    if target != &self.parent_session_id {
                                        has_non_parent_message_work = true;
                                        summaries.push("协同通知成员".to_string());
                                    } else {
                                        summaries.push("向主会话汇报".to_string());
                                    }
                                    self.nodes[idx].pending_messages.push(NodePendingMessage {
                                        recipient: target.clone(),
                                        created_at: created_at.clone(),
                                    });
                                } else {
                                    summaries.push("发送消息".to_string());
                                }
                            }
                            "runcommand" => {
                                has_non_parent_message_work = true;
                                let cmd =
                                    arg_str(args.as_ref(), &["CommandLine", "command", "cmd"]);
                                let label = arg_str(
                                    args.as_ref(),
                                    &["toolSummary", "description"],
                                )
                                .or_else(|| cmd.as_deref().map(summarize_bare_command))
                                .unwrap_or_else(|| "执行命令".to_string());
                                let ambient =
                                    arg_bool(args.as_ref(), &["IsDaemon"]).unwrap_or(false);
                                summaries.push(truncate_one_line(&label, 48));
                                self.nodes[idx]
                                    .pending_bg_tasks
                                    .push_back(NodePendingBgTask { label, ambient });
                            }
                            "schedule" => {
                                has_non_parent_message_work = true;
                                let has_cron = arg_str(
                                    args.as_ref(),
                                    &["CronExpression", "cron", "cronExpression"],
                                )
                                .is_some();
                                let has_dur = args
                                    .as_ref()
                                    .and_then(Value::as_object)
                                    .is_some_and(|o| {
                                        o.contains_key("DurationSeconds")
                                            || o.contains_key("durationSeconds")
                                            || o.contains_key("duration_seconds")
                                    });
                                let label = arg_str(args.as_ref(), &["Prompt", "prompt"])
                                    .map(|p| truncate_one_line(&p, 48))
                                    .unwrap_or_else(|| {
                                        if has_cron {
                                            "周期进度巡检".to_string()
                                        } else {
                                            "定时任务".to_string()
                                        }
                                    });
                                // Recurring cron monitors inside a subagent (e.g.
                                // teamwork sentinel progress heartbeat) must not
                                // pin the run open forever once all workers finish
                                // and the sentinel delivers its final report.
                                let ambient = arg_bool(
                                    args.as_ref(),
                                    &["IsDaemon", "isDaemon", "is_daemon"],
                                )
                                .unwrap_or(false)
                                    || (has_cron && !has_dur);
                                summaries.push(format!("定时: {label}"));
                                self.nodes[idx]
                                    .pending_bg_tasks
                                    .push_back(NodePendingBgTask { label, ambient });
                            }
                            "managesubagents" => {
                                let action = arg_str(args.as_ref(), &["Action", "action"])
                                    .unwrap_or_default();
                                if action.eq_ignore_ascii_case("kill_all") {
                                    self.nodes[idx]
                                        .pending_kills
                                        .push(NodeKillTarget::AllSubagents);
                                    summaries.push("停止子代理".to_string());
                                } else if action.eq_ignore_ascii_case("kill") {
                                    let ids = arg_str_vec(
                                        args.as_ref(),
                                        &["ConversationIds", "conversationIds"],
                                    );
                                    if !ids.is_empty() {
                                        self.nodes[idx]
                                            .pending_kills
                                            .push(NodeKillTarget::TaskIds(ids));
                                        summaries.push("停止子代理".to_string());
                                    }
                                }
                            }
                            "managetask" => {
                                let action = arg_str(args.as_ref(), &["Action", "action"])
                                    .unwrap_or_default();
                                if action.eq_ignore_ascii_case("kill") {
                                    if let Some(tid) =
                                        arg_str(args.as_ref(), &["TaskId", "taskId"])
                                    {
                                        self.nodes[idx]
                                            .pending_kills
                                            .push(NodeKillTarget::TaskIds(vec![tid]));
                                    }
                                }
                            }
                            "swarm" => {
                                has_non_parent_message_work = true;
                                let action = arg_str(args.as_ref(), &["action", "Action"])
                                    .unwrap_or_else(|| "update".to_string());
                                let worker = arg_str(args.as_ref(), &["name", "Name"]);
                                let desc = match worker {
                                    Some(w) => format!("swarm {action} ({w})"),
                                    None => format!("swarm {action}"),
                                };
                                summaries.push(desc);
                            }
                            _ => {
                                has_non_parent_message_work = true;
                                summaries.push(describe_generic_tool(raw_name, args.as_ref()));
                            }
                        }
                    }
                    if has_non_parent_message_work {
                        new_work_clears_settle = true;
                    }
                    if !summaries.is_empty() {
                        let joined = truncate_one_line(&summaries.join(" · "), 72);
                        let node_label = self.nodes[idx].label.clone();
                        self.nodes[idx].current_action = Some(joined.clone());
                        push_recent_event(
                            &mut self.recent_events,
                            format!("{node_label}: {joined}"),
                        );
                    }
                } else if status == "DONE" {
                    let snippet = first_meaningful_line(content, 72);
                    if let Some(ref s) = snippet {
                        self.nodes[idx].current_action = Some(s.clone());
                    } else if self.nodes[idx].current_action.is_none() {
                        self.nodes[idx].current_action = Some("等待协同或收尾".to_string());
                    }
                    self.nodes[idx].state = NodeRunState::Idle { since: now };
                } else {
                    self.nodes[idx].state = NodeRunState::Working;
                }
                continue;
            }

            if step_type == "ERROR_MESSAGE" && status == "DONE" {
                let raw_err = step
                    .get("error")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(content);
                let brief = truncate_one_line(raw_err, 64);
                let msg = if brief.is_empty() {
                    "上游错误".to_string()
                } else {
                    brief
                };
                self.nodes[idx].current_action = Some(format!("异常: {msg}"));
                self.nodes[idx].state = NodeRunState::ErrorRetrying {
                    message: msg.clone(),
                    since: now,
                };
                let node_label = self.nodes[idx].label.clone();
                push_recent_event(&mut self.recent_events, format!("{node_label}: 异常 ({msg})"));
                continue;
            }

            if step_type == "SYSTEM_MESSAGE" || source == "SYSTEM" {
                let sender = extract_token_after(content, "sender=");
                let quoted_task = extract_quoted_after(content, "Task id \"");
                if is_global_tasks_stopped_notice(content, sender.as_deref()) {
                    for bg in &mut self.nodes[idx].bg_tasks {
                        bg.running = false;
                    }
                    stopped_targets.push(NodeKillTarget::AllSubagents);
                    continue;
                }
                if let Some(bg) = self.nodes[idx].bg_tasks.iter_mut().find(|t| {
                    sender.as_deref().is_some_and(|s| t.matches_id(s))
                        || quoted_task.as_deref().is_some_and(|q| t.matches_id(q))
                }) {
                    if !bg.ambient {
                        bg.running = false;
                    }
                }
                if let Some(ref s) = sender {
                    let ts = created_at.clone().unwrap_or_default();
                    let entry = self.nodes[idx]
                        .last_sys_msg_from
                        .entry(s.clone())
                        .or_default();
                    if ts >= *entry {
                        *entry = ts;
                    }
                }
                // Receiving a message from parent/child/bg wakes this node up.
                if !matches!(self.nodes[idx].state, NodeRunState::Stopped) {
                    self.nodes[idx].state = NodeRunState::Working;
                    if idx == 0 && sender.as_deref() != Some(self.parent_session_id.as_str()) {
                        new_work_clears_settle = true;
                    }
                }
                continue;
            }

            if matches!(step_type, "CHECKPOINT" | "USER_INPUT") {
                continue;
            }

            // Tool response (`GENERIC` / `TOOL_RESPONSE`).
            let node_id = self.nodes[idx].id.clone();
            if (status == "RUNNING" || status.is_empty())
                && extract_owned_bg_task_id(content, &node_id).is_some()
            {
                if let Some((raw_id, short_id)) = extract_owned_bg_task_id(content, &node_id) {
                    let cand = self.nodes[idx].pending_bg_tasks.pop_front();
                    let (label, ambient) = cand
                        .map(|c| (c.label, c.ambient))
                        .unwrap_or_else(|| (short_id.clone(), false));
                    if !self.nodes[idx].bg_tasks.iter().any(|b| b.id == short_id) {
                        self.nodes[idx].bg_tasks.push(NodeBgTask {
                            id: short_id,
                            raw_id,
                            label,
                            running: true,
                            ambient,
                        });
                    }
                    if !ambient {
                        new_work_clears_settle = true;
                    }
                }
                self.nodes[idx].state = NodeRunState::Working;
                continue;
            }

            if status == "DONE" {
                if !self.nodes[idx].pending_subagents.is_empty()
                    && has_subagent_creation_receipt(content)
                {
                    if let Some(conv_id) = extract_subagent_conversation_id(None, content) {
                        let pending = self.nodes[idx].pending_subagents.remove(0);
                        discovered.push(DiscoveredChild {
                            id: conv_id,
                            parent_id: node_id.clone(),
                            depth: self.nodes[idx].depth + 1,
                            label: pending.role,
                            via_send_message: false,
                            send_created_at: created_at.clone(),
                        });
                        new_work_clears_settle = true;
                    }
                }
                if !self.nodes[idx].pending_messages.is_empty()
                    && content.contains("Message sent to")
                {
                    let msg_pos = self.nodes[idx]
                        .pending_messages
                        .iter()
                        .position(|m| content.contains(&m.recipient))
                        .unwrap_or(0);
                    let pending_msg = self.nodes[idx].pending_messages.remove(msg_pos);
                    if pending_msg.recipient != self.parent_session_id
                        && is_safe_id_token(&pending_msg.recipient)
                    {
                        discovered.push(DiscoveredChild {
                            id: pending_msg.recipient,
                            parent_id: node_id.clone(),
                            depth: self.nodes[idx].depth + 1,
                            label: "Team Agent".to_string(),
                            via_send_message: true,
                            send_created_at: pending_msg.created_at.or(created_at.clone()),
                        });
                        new_work_clears_settle = true;
                    }
                }
                if !self.nodes[idx].pending_kills.is_empty() {
                    let drained: Vec<_> = self.nodes[idx].pending_kills.drain(..).collect();
                    stopped_targets.extend(drained);
                }
                if !matches!(self.nodes[idx].state, NodeRunState::Stopped) {
                    self.nodes[idx].state = NodeRunState::Working;
                }
            }
        }

        (progressed, discovered, new_work_clears_settle, stopped_targets)
    }

    fn apply_node_kill(&mut self, owner_idx: usize, target: &NodeKillTarget) {
        let owner_id = self.nodes[owner_idx].id.clone();
        match target {
            NodeKillTarget::AllSubagents => {
                for (i, node) in self.nodes.iter_mut().enumerate() {
                    if i != owner_idx && node.parent_id == owner_id {
                        node.state = NodeRunState::Stopped;
                        for bg in &mut node.bg_tasks {
                            bg.running = false;
                        }
                    }
                }
            }
            NodeKillTarget::TaskIds(ids) => {
                for bg in &mut self.nodes[owner_idx].bg_tasks {
                    if ids.iter().any(|id| bg.matches_id(id)) {
                        bg.running = false;
                    }
                }
                for node in &mut self.nodes {
                    if ids.iter().any(|id| id.trim() == node.id) {
                        node.state = NodeRunState::Stopped;
                    }
                }
            }
        }
    }

    fn adopt_discovered_child(&mut self, child: DiscoveredChild, now: Instant) -> bool {
        if !is_safe_id_token(&child.id) || child.id == self.parent_session_id {
            return false;
        }
        if let Some(existing) = self.nodes.iter_mut().find(|n| n.id == child.id) {
            if child.via_send_message && matches!(existing.state, NodeRunState::Idle { .. }) {
                let already_consumed = existing
                    .last_sys_msg_from
                    .get(&child.parent_id)
                    .is_some_and(|seen_ts| {
                        child
                            .send_created_at
                            .as_deref()
                            .is_none_or(|send_ts| !seen_ts.is_empty() && seen_ts.as_str() >= send_ts)
                    });
                if !already_consumed {
                    existing.state = NodeRunState::Starting {
                        expires_at: Some(now + SUBAGENT_PEER_WAKE_GRACE),
                    };
                    return true;
                }
            }
            return false;
        }
        if self.nodes.len() >= MAX_TREE_NODES || child.depth > MAX_TREE_DEPTH {
            return false;
        }
        if child.via_send_message {
            let peer_dir = self.brain_root.join(&child.id);
            if !peer_dir.is_dir() {
                return false;
            }
            let transcript = peer_dir
                .join(".system_generated")
                .join("logs")
                .join("transcript.jsonl");
            let (resume_offset, found_wakeup) = find_peer_resume_offset(
                &transcript,
                &child.parent_id,
                child.send_created_at.as_deref(),
            );
            let expires_at = (!found_wakeup).then_some(now + SUBAGENT_PEER_WAKE_GRACE);
            self.nodes.push(SubagentNode::new(
                &self.brain_root,
                child.id,
                child.parent_id,
                child.depth,
                child.label,
                resume_offset,
                expires_at,
            ));
            return true;
        }

        self.nodes.push(SubagentNode::new(
            &self.brain_root,
            child.id,
            child.parent_id,
            child.depth,
            child.label,
            0,
            None,
        ));
        true
    }

    fn render_progress(&self, now: Instant) -> Option<String> {
        let root = self.nodes.first()?;
        if !self.has_transcript_evidence() && self.nodes.len() == 1 && root.current_action.is_none()
        {
            return None;
        }

        let mut lines: Vec<String> = Vec::new();
        if self.nodes.len() == 1 {
            let status_text = match &root.state {
                NodeRunState::Stopped => "已停止",
                NodeRunState::ErrorRetrying { .. } => "重试中",
                NodeRunState::Idle { .. } if !root.has_running_non_ambient_bg() => "待命/收尾",
                _ => "执行中",
            };
            let action = root.current_action.as_deref().unwrap_or("思考中");
            let mut headline = if root.step_count > 0 {
                format!("[{status_text}] {action} · 第 {} 步", root.step_count)
            } else {
                format!("[{status_text}] {action}")
            };
            let active_bg: Vec<&str> = root
                .bg_tasks
                .iter()
                .filter(|b| b.running)
                .map(|b| b.label.as_str())
                .collect();
            if !active_bg.is_empty() {
                headline.push_str(&format!(
                    " · 后台: {}",
                    truncate_one_line(&active_bg.join(", "), 40)
                ));
            }
            lines.push(headline);
            if let Some(ref goal) = root.swarm_goal {
                lines.push(format!("目标: {goal}"));
            }
        } else {
            let active_count = self
                .nodes
                .iter()
                .filter(|n| n.is_self_active(now) || n.has_running_non_ambient_bg())
                .count();
            let done_count = self.nodes.len().saturating_sub(active_count);
            let latest_hint = self
                .recent_events
                .back()
                .map(|e| format!(" · {}", truncate_one_line(e, 48)))
                .unwrap_or_default();
            lines.push(format!(
                "团队成员: {active_count} 运行中 / {done_count} 已完成{latest_hint}"
            ));
            if let Some(ref goal) = root.swarm_goal {
                lines.push(format!("目标: {goal}"));
            }
            for (idx, node) in self.nodes.iter().enumerate() {
                if lines.len() >= MAX_PROGRESS_LINES.saturating_sub(2) {
                    let remaining = self.nodes.len().saturating_sub(idx);
                    if remaining > 0 {
                        lines.push(format!("… 其余 {remaining} 个成员"));
                    }
                    break;
                }
                let indent = if node.depth == 0 {
                    String::new()
                } else {
                    format!("{}└ ", "  ".repeat(node.depth.saturating_sub(1)))
                };
                let glyph = node.status_glyph(now);
                let action = node.current_action.as_deref().unwrap_or("启动中");
                let steps = if node.step_count > 0 {
                    format!(" ({} 步)", node.step_count)
                } else {
                    String::new()
                };
                lines.push(format!(
                    "{indent}{glyph} {} — {}{steps}",
                    truncate_one_line(&node.label, 32),
                    truncate_one_line(action, 44),
                ));
            }
        }

        if !self.recent_events.is_empty() && lines.len() < MAX_PROGRESS_LINES {
            lines.push("最近动态:".to_string());
            for event in self.recent_events.iter().rev() {
                if lines.len() >= MAX_PROGRESS_LINES {
                    break;
                }
                lines.push(format!("· {}", truncate_one_line(event, 84)));
            }
        }

        let joined = lines.join("\n");
        let trimmed = joined.trim();
        (!trimmed.is_empty()).then(|| truncate_chars(trimmed, MAX_PROGRESS_CHARS))
    }
}

pub(super) fn format_subagent_label(subagent_type: Option<&str>, role: Option<&str>) -> String {
    let clean_role = role
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let clean_type = subagent_type
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if clean_type.is_some_and(|t| t.eq_ignore_ascii_case("teamwork")) {
        return match clean_role {
            Some(r)
                if r.to_ascii_lowercase().contains("teamwork") || r.contains("团队") =>
            {
                truncate_one_line(r, 96)
            }
            Some(r) => truncate_one_line(&format!("Teamwork · {r}"), 96),
            None => "Teamwork".to_string(),
        };
    }
    clean_role
        .or(clean_type)
        .map(|s| truncate_one_line(s, 96))
        .unwrap_or_else(|| "Subagent".to_string())
}

fn push_recent_event(events: &mut VecDeque<String>, entry: String) {
    let clean = truncate_one_line(&entry, 96);
    if clean.is_empty() {
        return;
    }
    if events.back().is_some_and(|last| last == &clean) {
        return;
    }
    if events.len() >= MAX_RECENT_EVENTS {
        events.pop_front();
    }
    events.push_back(clean);
}

fn first_meaningful_line(raw: &str, max_chars: usize) -> Option<String> {
    raw.lines()
        .map(str::trim)
        .map(|l| l.trim_start_matches(['#', '-', '*', '>', ' ']))
        .find(|l| !l.is_empty())
        .map(|l| truncate_one_line(l, max_chars))
        .filter(|s| !s.is_empty())
}

fn describe_generic_tool(raw_name: &str, args: Option<&Value>) -> String {
    let key = canonical_tool_key(raw_name);
    let path_base = arg_str(args, &["Path", "path", "file_path", "ScriptPath"])
        .and_then(|p| {
            p.trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
                .filter(|s| !s.is_empty())
                .map(|s| truncate_chars(s, 32))
        });
    match (key.as_str(), path_base) {
        ("readfile" | "viewfile", Some(base)) => format!("读取 {base}"),
        ("editfile" | "writefile" | "replace", Some(base)) => format!("编辑 {base}"),
        ("runworkflow", _) => arg_str(args, &["Description", "description"])
            .map(|d| format!("工作流: {}", truncate_one_line(&d, 40)))
            .unwrap_or_else(|| "运行工作流".to_string()),
        (_, Some(base)) => format!("{} ({base})", truncate_one_line(raw_name, 24)),
        _ => {
            if let Some(summary) = arg_str(args, &["toolSummary", "Description", "description"]) {
                format!(
                    "{}: {}",
                    truncate_one_line(raw_name, 24),
                    truncate_one_line(&summary, 36)
                )
            } else {
                truncate_one_line(raw_name, 40)
            }
        }
    }
}

/// Find the byte offset in a peer agent's existing `transcript.jsonl` where an
/// incoming `SYSTEM_MESSAGE` from `sender_id` arrived at or after `after_created_at`.
/// If not yet written, returns `(current_file_len, false)` so future appends are tailed.
fn find_peer_resume_offset(
    path: &Path,
    sender_id: &str,
    after_created_at: Option<&str>,
) -> (u64, bool) {
    let Ok(mut file) = File::open(path) else {
        return (0, false);
    };
    let Ok(meta) = file.metadata() else {
        return (0, false);
    };
    let file_len = meta.len();
    if file_len == 0 {
        return (0, false);
    }
    let start = file_len.saturating_sub(PEER_RESUME_SCAN_BYTES);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return (file_len, false);
    }
    let mut buf = Vec::with_capacity((file_len - start) as usize);
    if file.take(PEER_RESUME_SCAN_BYTES).read_to_end(&mut buf).is_err() {
        return (file_len, false);
    }

    let mut cursor: usize = 0;
    if start > 0 {
        // Skip partial leading line when seeking into the middle of the file.
        if let Some(nl) = buf.iter().position(|&b| b == b'\n') {
            cursor = nl + 1;
        } else {
            return (file_len, false);
        }
    }

    let mut matched_offset: Option<u64> = None;
    while cursor < buf.len() {
        let line_start = cursor;
        let line_end = buf[cursor..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|rel| cursor + rel)
            .unwrap_or(buf.len());
        let next_cursor = if line_end < buf.len() {
            line_end + 1
        } else {
            buf.len()
        };
        let slice = &buf[line_start..line_end];
        if let Ok(step) = serde_json::from_slice::<Value>(slice) {
            let is_sys = step.get("type").and_then(Value::as_str) == Some("SYSTEM_MESSAGE");
            let content = step.get("content").and_then(Value::as_str).unwrap_or("");
            let sender_matches =
                extract_token_after(content, "sender=").as_deref() == Some(sender_id);
            let time_ok = match (
                after_created_at,
                step.get("created_at").and_then(Value::as_str),
            ) {
                (Some(after), Some(actual)) => actual >= after,
                _ => true,
            };
            if is_sys && sender_matches && time_ok {
                matched_offset = Some(start + line_start as u64);
            }
        }
        cursor = next_cursor;
    }

    match matched_offset {
        Some(off) => (off, true),
        None => (file_len, false),
    }
}
