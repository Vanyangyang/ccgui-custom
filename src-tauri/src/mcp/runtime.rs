//! MCP 运行时清单：来自实际会话的观测，而不是猜测。
//!
//! 数据源：
//! - Claude CLI 的 `system/init` 事件（`mcp_servers` + `tools`）；
//! - Codex app-server 的 `mcpServer/startupStatus/updated` 通知。
//!
//! 引擎层把事件转成 `EngineEvent::McpServers`，这里按 `(engine, workspace)` 的快照
//! 保存，并记录采集时间、所属 run_id 与会话；当运行在独立 `--task-worker` 子进程时，
//! 通过 [`RUNTIME_OBSERVATION_EVENT`] 随事件日志回传到主 GUI 进程，确保所有通过 worker
//! 执行的引擎都能在主界面 MCP 面板看到实时状态。会话结束时仅当快照仍属于该 `run_id`
//! 才标为“会话已结束”，避免旧 run 晚到结束误覆盖新 run 的实时快照。

use super::{now_ms, McpRuntimeEntry, McpRuntimeSection};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::OnceLock;

pub(crate) const RUNTIME_OBSERVATION_EVENT: &str = "mcp-runtime://observation";

#[derive(Clone)]
struct Snapshot {
    run_id: String,
    session_id: Option<String>,
    collected_at: i64,
    ended: bool,
    entries: Vec<McpRuntimeEntry>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum RuntimeObservation {
    Snapshot {
        engine: String,
        workspace: String,
        run_id: String,
        session_id: Option<String>,
        collected_at: i64,
        entries: Vec<McpRuntimeEntry>,
    },
    Ended {
        engine: String,
        workspace: String,
        run_id: String,
    },
}

fn run_context() -> &'static parking_lot::Mutex<HashMap<String, (String, String)>> {
    static CELL: OnceLock<parking_lot::Mutex<HashMap<String, (String, String)>>> = OnceLock::new();
    CELL.get_or_init(|| parking_lot::Mutex::new(HashMap::new()))
}

fn snapshots() -> &'static parking_lot::Mutex<HashMap<(String, String), Snapshot>> {
    static CELL: OnceLock<parking_lot::Mutex<HashMap<(String, String), Snapshot>>> = OnceLock::new();
    CELL.get_or_init(|| parking_lot::Mutex::new(HashMap::new()))
}

/// 记录 run → (engine, workspace)：`dispatch_event` 只有 run_id，工作区与引擎在 spawn 时已知。
pub(crate) fn register_run_for_engine(run_id: &str, engine: &str, workspace: &str) {
    if run_id.is_empty() || engine.is_empty() || workspace.is_empty() {
        return;
    }
    run_context()
        .lock()
        .insert(run_id.to_string(), (engine.to_string(), workspace.to_string()));
}

/// 兼容既有调用：默认按 `claude` 引擎注册 run → workspace。
pub(crate) fn register_run(run_id: &str, workspace: &str) {
    register_run_for_engine(run_id, "claude", workspace);
}

/// 查询已注册 run 对应的执行工作区（仅在引擎匹配且路径非空时返回）。
pub(crate) fn run_workspace(run_id: &str, engine: &str) -> Option<String> {
    if run_id.is_empty() || engine.is_empty() {
        return None;
    }
    run_context()
        .lock()
        .get(run_id)
        .filter(|(registered_engine, workspace)| {
            registered_engine == engine && !workspace.trim().is_empty()
        })
        .map(|(_, workspace)| workspace.clone())
}

fn build_entries(servers: Vec<(String, Option<String>)>, tools: Vec<String>) -> Vec<McpRuntimeEntry> {
    servers
        .into_iter()
        .map(|(name, status)| {
            let prefix = format!("mcp__{name}__");
            let lowered = prefix.to_lowercase();
            let mut tool_names: Vec<String> = tools
                .iter()
                .filter_map(|tool| {
                    if tool.to_lowercase().starts_with(&lowered) {
                        Some(tool[prefix.len()..].to_string())
                    } else {
                        None
                    }
                })
                .collect();
            tool_names.sort();
            tool_names.dedup();
            McpRuntimeEntry {
                builtin: name == crate::computer_use::MCP_SERVER_NAME
                    || name == crate::host_chat::MCP_SERVER_NAME,
                name,
                status,
                tool_names,
                resources_count: 0,
                templates_count: 0,
            }
        })
        .collect()
}

fn apply_snapshot(
    engine: String,
    workspace: String,
    run_id: String,
    session_id: Option<String>,
    collected_at: i64,
    entries: Vec<McpRuntimeEntry>,
) {
    let key = (engine, workspace);
    let mut map = snapshots().lock();
    let replace = map
        .get(&key)
        .map(|existing| collected_at >= existing.collected_at)
        .unwrap_or(true);
    if replace {
        map.insert(
            key,
            Snapshot {
                run_id,
                session_id,
                collected_at,
                ended: false,
                entries,
            },
        );
    }
}

fn apply_ended(engine: &str, workspace: &str, run_id: &str) {
    let key = (engine.to_string(), workspace.to_string());
    if let Some(snapshot) = snapshots().lock().get_mut(&key) {
        if snapshot.run_id == run_id && !snapshot.ended {
            snapshot.ended = true;
        }
    }
}

/// 记录一次会话的 MCP 快照，并在提供 `sink` 时通过 worker 事件通道同步到主 GUI。
pub(crate) fn record_from_run_with_sink(
    run_id: &str,
    session_id: Option<&str>,
    servers: Vec<(String, Option<String>)>,
    tools: Vec<String>,
    sink: Option<&crate::event_sink::EventSink>,
) {
    let Some((engine, workspace)) = run_context().lock().get(run_id).cloned() else {
        // 未注册的 run（如任务工作台的临时 run）：不猜测工作区，宁可不展示。
        return;
    };
    let entries = build_entries(servers, tools);
    let collected_at = now_ms();
    let session_owned = session_id.map(str::to_string);
    apply_snapshot(
        engine.clone(),
        workspace.clone(),
        run_id.to_string(),
        session_owned.clone(),
        collected_at,
        entries.clone(),
    );
    if let Some(sink) = sink {
        let observation = RuntimeObservation::Snapshot {
            engine,
            workspace,
            run_id: run_id.to_string(),
            session_id: session_owned,
            collected_at,
            entries,
        };
        if let Ok(payload) = serde_json::to_string(&observation) {
            sink.emit_mcp_runtime_observation(&payload);
        }
    }
}

/// 进程内直接记录 MCP 快照（兼容现有单元测试及无 sink 调用）。
#[allow(dead_code)]
pub(crate) fn record_from_run(
    run_id: &str,
    session_id: Option<&str>,
    servers: Vec<(String, Option<String>)>,
    tools: Vec<String>,
) {
    record_from_run_with_sink(run_id, session_id, servers, tools, None);
}

/// 会话落定（done/error）：仅当当前快照仍属于该 run_id 时才标记为已结束；清理 run 映射。
pub(crate) fn mark_run_ended_with_sink(
    run_id: &str,
    sink: Option<&crate::event_sink::EventSink>,
) {
    let ctx = run_context().lock().remove(run_id);
    let Some((engine, workspace)) = ctx else {
        return;
    };
    apply_ended(&engine, &workspace, run_id);
    if let Some(sink) = sink {
        let observation = RuntimeObservation::Ended {
            engine,
            workspace,
            run_id: run_id.to_string(),
        };
        if let Ok(payload) = serde_json::to_string(&observation) {
            sink.emit_mcp_runtime_observation(&payload);
        }
    }
}

pub(crate) fn mark_run_ended(run_id: &str) {
    mark_run_ended_with_sink(run_id, None);
}

/// 主 GUI 的 authenticated worker poll 每次消费一条 journal 观测事件时调用。
pub(crate) fn ingest_worker_observation(payload: &Value) {
    let Ok(observation) = serde_json::from_value::<RuntimeObservation>(payload.clone()) else {
        return;
    };
    match observation {
        RuntimeObservation::Snapshot {
            engine,
            workspace,
            run_id,
            session_id,
            collected_at,
            entries,
        } => {
            if engine.is_empty() || workspace.is_empty() || run_id.is_empty() {
                return;
            }
            // Also remember run -> (engine, workspace) in the host so abnormal worker
            // teardown in `worker_host::finish_native` can mark the snapshot ended.
            register_run_for_engine(&run_id, &engine, &workspace);
            apply_snapshot(engine, workspace, run_id, session_id, collected_at, entries);
        }
        RuntimeObservation::Ended {
            engine,
            workspace,
            run_id,
        } => {
            if engine.is_empty() || workspace.is_empty() || run_id.is_empty() {
                return;
            }
            run_context().lock().remove(&run_id);
            apply_ended(&engine, &workspace, &run_id);
        }
    }
}

/// 按引擎与工作区查询运行时分区。没有工作区 / 没有会话 / 没有快照都给出具体原因。
pub(crate) fn engine_section(engine: &str, workspace: Option<&str>) -> McpRuntimeSection {
    let Some(workspace) = workspace else {
        return McpRuntimeSection {
            status: "no_session".to_string(),
            reason: None,
            workspace: None,
            session_id: None,
            collected_at: None,
            entries: Vec::new(),
        };
    };
    let key = (engine.to_string(), workspace.to_string());
    match snapshots().lock().get(&key).cloned() {
        Some(snapshot) => McpRuntimeSection {
            // Statuses are enumerable; the UI localizes them. `reason` stays
            // for genuinely unexpected diagnostics only.
            status: if snapshot.ended {
                "session_ended"
            } else {
                "ready"
            }
            .to_string(),
            reason: None,
            workspace: Some(workspace.to_string()),
            session_id: snapshot.session_id,
            collected_at: Some(snapshot.collected_at),
            entries: snapshot.entries,
        },
        None => McpRuntimeSection {
            // The status key carries the explanation; the UI localizes it.
            status: "no_session".to_string(),
            reason: None,
            workspace: Some(workspace.to_string()),
            session_id: None,
            collected_at: None,
            entries: Vec::new(),
        },
    }
}

/// Claude 的运行时分区（兼容既有调用）。
#[allow(dead_code)]
pub(crate) fn claude_section(workspace: Option<&str>) -> McpRuntimeSection {
    engine_section("claude", workspace)
}
