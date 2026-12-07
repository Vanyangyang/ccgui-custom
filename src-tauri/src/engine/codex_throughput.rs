//! Turn telemetry using native output counts, measured tool execution and
//! parked waits. Live text throughput uses its own observation window.
use super::throughput_common::{
    breakdown_json, compute_breakdown, validate_complete_gate, IntervalTracker,
    StreamTokenEstimator, MAX_SAFE_INTEGER,
};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Instant;

const MAX_SEEDS: usize = 64;
const MAX_ACTIVE_MODEL_ITEMS: usize = 256;
const LIVE_BUCKET_MS: u64 = 100;
const LIVE_MIN_SPAN_MS: u64 = 1000;
const LIVE_MAX_GAP_MS: u64 = 2000;

#[derive(Default)]
struct LiveTextWindow {
    first_ms: Option<u64>,
    last_ms: u64,
    buckets: u8,
    estimator: StreamTokenEstimator,
}

impl LiveTextWindow {
    fn push(&mut self, delta: &str, now_ms: u64) {
        let first_ms = *self.first_ms.get_or_insert(now_ms);
        let bucket = now_ms.saturating_sub(first_ms) / LIVE_BUCKET_MS;
        // A first burst can contain text buffered before its arrival time.
        if bucket > 0 {
            if bucket > self.last_ms.saturating_sub(first_ms) / LIVE_BUCKET_MS {
                self.buckets = self.buckets.saturating_add(1);
            }
            self.estimator.push_delta(delta);
        }
        self.last_ms = now_ms;
    }

    fn estimate(&self) -> Option<Value> {
        let span = self.last_ms.saturating_sub(self.first_ms?);
        (span >= LIVE_MIN_SPAN_MS && self.buckets >= 3)
            .then(|| self.estimator.live_estimate_json(span as f64))
            .flatten()
    }
}

#[derive(Default)]
pub(super) struct CodexThroughput {
    seeds: HashMap<String, u64>,
    started: Option<Instant>,
    thread: Option<String>,
    turn: Option<String>,
    baseline: Option<u64>,
    /// Resume/fork sends its restored usage after the RPC reply, before the next
    /// turn lifecycle. Accept that same-thread replay until start is observed.
    awaiting_resume_baseline: bool,
    total: Option<u64>,
    last_emit_ms: Option<u64>,
    reason: Option<&'static str>,
    invalid: bool,
    finished: bool,
    tools: IntervalTracker,
    waits: IntervalTracker,
    model_items: HashSet<String>,
    last_model_activity_ms: Option<u64>,
    live_text: LiveTextWindow,
    live_published: bool,
}

impl CodexThroughput {
    pub(super) fn seed_thread_total(&mut self, thread: &str, total: u64) {
        if thread.is_empty() || total > MAX_SAFE_INTEGER {
            return;
        }
        if self.seeds.len() >= MAX_SEEDS && !self.seeds.contains_key(thread) {
            self.seeds.clear();
        }
        self.seeds.insert(thread.to_string(), total);
        if self.awaiting_resume_baseline && self.thread.as_deref() == Some(thread) {
            self.baseline = Some(total);
        }
    }

    pub(super) fn seed_from_thread_reply(&mut self, thread: &str, reply: &Value) {
        for ptr in [
            "/thread/tokenUsage/total/outputTokens",
            "/tokenUsage/total/outputTokens",
            "/thread/usage/total/outputTokens",
        ] {
            if let Some(total) = count(reply.pointer(ptr)) {
                self.seed_thread_total(thread, total);
                return;
            }
        }
    }

    pub(super) fn begin(&mut self, thread: &str, fresh: bool) {
        let seeds = std::mem::take(&mut self.seeds);
        let baseline = if fresh {
            Some(0)
        } else {
            seeds.get(thread).copied()
        };
        *self = Self {
            seeds,
            started: Some(Instant::now()),
            thread: Some(thread.to_string()),
            baseline,
            awaiting_resume_baseline: !fresh,
            ..Self::default()
        };
    }

    pub(super) fn acknowledge(&mut self, turn: Option<&str>) {
        self.awaiting_resume_baseline = false;
        if let Some(turn) = turn {
            if self.turn.as_deref().is_some_and(|id| id != turn) {
                self.invalid = true;
                self.reason = Some("invalid_identity");
            } else {
                self.turn = Some(turn.to_string());
            }
        }
    }

    pub(super) fn park_wait(&mut self, id: &Value) -> Option<Value> {
        if let Some(key) = request_id_key(id) {
            let now_ms = self.elapsed();
            self.park_wait_at(&key, now_ms);
            return self.clear_live(now_ms);
        }
        None
    }

    fn park_wait_at(&mut self, request_id: &str, now_ms: u64) {
        if self.started.is_some() && !self.finished && !request_id.is_empty() {
            self.waits.open(request_id.to_string(), now_ms as f64);
        }
    }

    pub(super) fn observe(&mut self, method: &str, params: &Value) -> Option<Value> {
        self.observe_at(method, params, self.elapsed())
    }

    fn elapsed(&self) -> u64 {
        self.started.map_or(0, |at| {
            at.elapsed().as_millis().min(MAX_SAFE_INTEGER as u128) as u64
        })
    }

    fn observe_at(&mut self, method: &str, params: &Value, now_ms: u64) -> Option<Value> {
        let thread = params.get("threadId").and_then(Value::as_str);
        if self.started.is_none() {
            // Freeze only already received usage at the later turn/start boundary.
            if method == "thread/tokenUsage/updated" {
                if let (Some(thread), Some(total)) = (
                    thread,
                    count(params.pointer("/tokenUsage/total/outputTokens")),
                ) {
                    self.seed_thread_total(thread, total);
                }
            }
            return None;
        }
        if self.finished || thread != self.thread.as_deref() {
            return None;
        }
        if method == "serverRequest/resolved" {
            if let Some(key) = params.get("requestId").and_then(request_id_key) {
                self.waits.close(&key, now_ms as f64);
            }
            return None;
        }
        let turn = params
            .get("turnId")
            .and_then(Value::as_str)
            .or_else(|| params.pointer("/turn/id").and_then(Value::as_str));
        if self.awaiting_resume_baseline && method == "thread/tokenUsage/updated" {
            // The restored counter is not output produced by this turn. Once
            // turn/started or its RPC acknowledgement arrives, old-turn frames
            // remain rejected by the normal identity gate below.
            if let Some(total) = count(params.pointer("/tokenUsage/total/outputTokens")) {
                self.baseline = Some(total);
                if let Some(thread) = thread {
                    self.seeds.insert(thread.to_string(), total);
                }
            }
            return None;
        }
        if method == "turn/started" && self.turn.is_none() {
            self.awaiting_resume_baseline = false;
            self.acknowledge(turn);
        }
        // Usage cannot adopt an identity: resume may still deliver an old turn.
        if turn.is_none() || turn != self.turn.as_deref() {
            return None;
        }
        match method {
            "thread/tokenUsage/updated" => {
                self.waits.close_all(now_ms as f64);
                let prev_output = self.output();
                self.usage(params);
                let next_output = self.output();
                if next_output != prev_output || self.invalid {
                    if next_output.is_some_and(|tokens| tokens > prev_output.unwrap_or(0)) {
                        self.last_model_activity_ms = Some(now_ms);
                    }
                    if let Some(clear) = self.clear_live(now_ms) {
                        return Some(clear);
                    }
                }
                if next_output == prev_output && self.last_emit_ms.is_some() {
                    return None;
                }
            }
            "item/started" => {
                if let Some(item) = params.get("item") {
                    let id = item
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|id| !id.is_empty());
                    if is_model_output_item(item) {
                        self.last_model_activity_ms = Some(now_ms);
                        if let Some(id) =
                            id.filter(|_| self.model_items.len() < MAX_ACTIVE_MODEL_ITEMS)
                        {
                            self.model_items.insert(id.to_string());
                        }
                    }
                    if is_non_model_item(item) {
                        if let Some(id) = id {
                            self.tools.open(id.to_string(), now_ms as f64);
                        }
                        return self.clear_live(now_ms);
                    }
                }
                return None;
            }
            "item/completed" => {
                if let Some(item) = params.get("item") {
                    if let Some(id) = item
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        if is_model_output_item(item) {
                            self.last_model_activity_ms = Some(now_ms);
                            self.model_items.remove(id);
                        } else {
                            let overlapping_model_activity = if !self.model_items.is_empty() {
                                Some(now_ms)
                            } else {
                                self.last_model_activity_ms
                            };
                            self.tools.close_measured(
                                id,
                                now_ms,
                                count(item.get("durationMs")),
                                overlapping_model_activity,
                            );
                        }
                    }
                }
                return None;
            }
            "item/agentMessage/delta"
            | "item/reasoning/textDelta"
            | "item/reasoning/summaryTextDelta"
            | "item/plan/delta" => {
                if let Some(delta) = params
                    .get("delta")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    self.waits.close_all(now_ms as f64);
                    self.last_model_activity_ms = Some(now_ms);
                    if matches!(method, "item/agentMessage/delta" | "item/plan/delta") {
                        let stale = self.live_text.first_ms.is_some()
                            && now_ms.saturating_sub(self.live_text.last_ms) > LIVE_MAX_GAP_MS;
                        let clear = if stale { self.clear_live(now_ms) } else { None };
                        self.live_text.push(delta, now_ms);
                        if clear.is_some() {
                            return clear;
                        }
                        if self
                            .last_emit_ms
                            .is_none_or(|previous| now_ms.saturating_sub(previous) >= 1000)
                        {
                            if let Some(estimate) = self.live_text.estimate() {
                                self.last_emit_ms = Some(now_ms);
                                self.live_published = true;
                                let mut sample = self.running_payload(now_ms);
                                sample["liveEstimate"] = estimate;
                                return Some(sample);
                            }
                        }
                    }
                }
                return None;
            }
            "turn/completed" | "turn/failed" => {
                let turn = params.get("turn").unwrap_or(&Value::Null);
                let partial = method == "turn/failed"
                    || turn.get("status").and_then(Value::as_str) != Some("completed")
                    || turn.get("error").is_some_and(|e| !e.is_null());
                let elapsed = count(turn.get("durationMs"))
                    .filter(|ms| *ms > 0)
                    .unwrap_or(now_ms);
                return self.finish_with_wall_time(partial, now_ms, elapsed);
            }
            _ => return None,
        }
        if self
            .last_emit_ms
            .is_none_or(|previous| now_ms.saturating_sub(previous) >= 1000)
        {
            self.last_emit_ms = Some(now_ms);
            Some(self.running_payload(now_ms))
        } else {
            None
        }
    }

    fn clear_live(&mut self, now_ms: u64) -> Option<Value> {
        self.live_text = LiveTextWindow::default();
        if std::mem::take(&mut self.live_published) {
            self.last_emit_ms = Some(now_ms);
            Some(self.running_payload(now_ms))
        } else {
            None
        }
    }

    fn usage(&mut self, params: &Value) {
        let Some(total) = count(params.pointer("/tokenUsage/total/outputTokens")) else {
            self.invalid = true;
            self.reason = Some("missing_usage");
            return;
        };
        if self.total.is_some_and(|old| total < old)
            || self.baseline.is_some_and(|base| total < base)
        {
            self.invalid = true; // Reset/decreasing totals cannot be silently rebased.
            self.reason = Some("counter_reset");
            return;
        }
        self.total = Some(total);
        if let Some(thread) = self.thread.as_deref() {
            self.seeds.insert(thread.to_string(), total);
        }
    }

    pub(super) fn finish(&mut self, partial: bool) -> Option<Value> {
        self.finish_at(partial, self.elapsed())
    }

    fn finish_at(&mut self, partial: bool, wall_ms: u64) -> Option<Value> {
        self.finish_with_wall_time(partial, wall_ms, wall_ms)
    }

    fn finish_with_wall_time(
        &mut self,
        partial: bool,
        observed_ms: u64,
        wall_ms: u64,
    ) -> Option<Value> {
        if self.finished {
            return None;
        }
        self.finished = true;
        if self.started.is_none() {
            return Some(json!({"version":1,"source":"codex_app_server",
                "status":if partial { "partial" } else { "complete" },
                "outputTokens":null,"elapsedMs":null,"generation":null,
                "generationReason":"unavailable_timing","turnReason":"unsupported"}));
        }
        if partial {
            self.waits.close_all(observed_ms as f64);
        }
        Some(self.payload(
            if partial { "partial" } else { "complete" },
            wall_ms,
            self.terminal_breakdown(observed_ms, wall_ms),
            partial,
        ))
    }

    fn output(&self) -> Option<u64> {
        if self.invalid {
            return None;
        }
        self.total?.checked_sub(self.baseline?)
    }

    fn running_payload(&self, wall_ms: u64) -> Value {
        let wait_segs = self.waits.segments_at(wall_ms as f64);
        let breakdown = compute_breakdown(
            wall_ms as f64,
            0.0,
            self.tools.closed_segments(),
            &wait_segs,
        );
        self.payload("running", wall_ms, breakdown, false)
    }

    fn terminal_breakdown(
        &self,
        observed_ms: u64,
        wall_ms: u64,
    ) -> super::throughput_common::TimeBreakdown {
        // Native duration and local item receipts have different origins.
        // Align them at completion before clipping and subtracting intervals.
        let shift = wall_ms as f64 - observed_ms as f64;
        let aligned = |intervals: &[(f64, f64)]| -> Vec<_> {
            intervals
                .iter()
                .map(|&(start, end)| (start + shift, end + shift))
                .collect()
        };
        compute_breakdown(
            wall_ms as f64,
            0.0,
            &aligned(self.tools.closed_segments()),
            &aligned(self.waits.closed_segments()),
        )
    }

    fn payload(
        &self,
        status: &str,
        wall_ms: u64,
        breakdown: super::throughput_common::TimeBreakdown,
        partial: bool,
    ) -> Value {
        let output = self.output();
        let model_ms_u64 = breakdown.model_ms.round() as u64;
        let model_ms_opt = (model_ms_u64 > 0).then_some(breakdown.model_ms);
        let reason = if partial {
            Some("interrupted")
        } else if let Some(reason) = self.reason {
            Some(reason)
        } else if self.baseline.is_none() {
            Some("missing_baseline")
        } else if self.total.is_none() {
            Some("missing_usage")
        } else if wall_ms == 0 {
            Some("missing_timing")
        } else {
            validate_complete_gate(output, model_ms_opt)
        };
        let mut out = json!({
            "version": 1,
            "source": "codex_app_server",
            "status": status,
            "outputTokens": output,
            "elapsedMs": if model_ms_u64 > 0 { Some(model_ms_u64) } else { None },
            "verifiedToolTiming": true,
            "generation": null,
            "generationReason": "unavailable_timing",
            "turnReason": if status == "running" { None } else { reason },
        });
        if let Some(b) = breakdown_json(breakdown) {
            out["breakdown"] = b;
        }
        out
    }
}

fn is_non_model_item(item: &Value) -> bool {
    matches!(
        item.get("type").and_then(Value::as_str),
        Some(
            "commandExecution"
                | "mcpToolCall"
                | "dynamicToolCall"
                | "fileChange"
                | "webSearch"
                | "imageGeneration"
                | "collabAgentToolCall"
                | "contextCompaction"
        )
    )
}

fn is_model_output_item(item: &Value) -> bool {
    matches!(
        item.get("type").and_then(Value::as_str),
        Some("agentMessage" | "reasoning" | "plan")
    )
}

fn count(value: Option<&Value>) -> Option<u64> {
    value?.as_u64().filter(|n| *n <= MAX_SAFE_INTEGER)
}

fn request_id_key(id: &Value) -> Option<String> {
    if let Some(s) = id.as_str() {
        (!s.is_empty()).then(|| s.to_string())
    } else if id.is_number() {
        Some(id.to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracker(fresh: bool) -> CodexThroughput {
        let mut value = CodexThroughput::default();
        value.begin("thread", fresh);
        value.acknowledge(Some("turn"));
        value
    }
    fn usage(total: u64, last: u64) -> Value {
        json!({"threadId":"thread","turnId":"turn","tokenUsage":{
            "total":{"outputTokens":total},"last":{"outputTokens":last,"reasoningOutputTokens":0}}})
    }
    fn text(method: &str, tracker: &mut CodexThroughput, now: u64) {
        let params = if method.ends_with("delta") {
            json!({"threadId":"thread","turnId":"turn","itemId":"text","delta":"x"})
        } else {
            json!({"threadId":"thread","turnId":"turn","item":{"id":"text","type":"agentMessage"}})
        };
        assert!(tracker
            .observe_at(method, &params, now)
            .is_none_or(|v| v["status"] == "running"));
    }

    #[test]
    fn terminal_reasons_preserve_success_and_duration_fallback() {
        let mut missing = tracker(true);
        let report = missing.finish_at(false, 2000).unwrap();
        assert_eq!(report["status"], "complete");
        assert_eq!(report["turnReason"], "missing_usage");

        let mut reset = tracker(true);
        reset.observe_at("thread/tokenUsage/updated", &usage(10, 10), 1);
        reset.observe_at("thread/tokenUsage/updated", &usage(9, 9), 2);
        let report = reset.finish_at(false, 2000).unwrap();
        assert_eq!(report["turnReason"], "counter_reset");
        assert!(report["outputTokens"].is_null());

        let mut identity = tracker(true);
        identity.acknowledge(Some("different"));
        assert_eq!(
            identity.finish_at(false, 2000).unwrap()["turnReason"],
            "invalid_identity"
        );

        for native in [Value::Null, json!(0), json!(-1)] {
            let mut t = tracker(true);
            t.observe_at("thread/tokenUsage/updated", &usage(10, 10), 1);
            let terminal = json!({"threadId":"thread","turn":{
                "id":"turn","status":"completed","durationMs":native}});
            let report = t.observe_at("turn/completed", &terminal, 2000).unwrap();
            assert_eq!(report["elapsedMs"], 2000);
            assert!(report["turnReason"].is_null());
        }
        let mut short = tracker(true);
        short.observe_at("thread/tokenUsage/updated", &usage(10, 10), 1);
        let short_report = short.finish_at(false, 20).unwrap();
        assert_eq!(short_report["elapsedMs"], 20);
        assert_eq!(short_report["turnReason"], "insufficient_timing");

        let mut no_time = tracker(true);
        no_time.observe_at("thread/tokenUsage/updated", &usage(0, 0), 0);
        let report = no_time.finish_at(false, 0).unwrap();
        assert_eq!(report["status"], "complete");
        assert_eq!(report["turnReason"], "missing_timing");
        assert!(report["elapsedMs"].is_null());
        let mut interrupted = tracker(true);
        assert_eq!(
            interrupted.finish_at(true, 10).unwrap()["turnReason"],
            "interrupted"
        );
    }

    #[test]
    fn retry_between_deltas_invalidates_generation_without_losing_turn_totals() {
        let mut t = tracker(true);
        text("item/started", &mut t, 0);
        text("item/agentMessage/delta", &mut t, 100);
        assert!(t
            .observe_at(
                "error",
                &json!({
                    "threadId":"thread", "turnId":"turn", "willRetry":true,
                    "error":{"message":"retry fixture"}
                }),
                500
            )
            .is_none());
        text("item/agentMessage/delta", &mut t, 1100);
        text("item/completed", &mut t, 1200);
        t.observe_at("thread/tokenUsage/updated", &usage(10, 10), 1400);
        let sample = t.finish_at(false, 1500).unwrap();
        assert_eq!(sample["status"], "complete");
        assert_eq!(sample["outputTokens"], 10);
        assert!(sample["generation"].is_null());
        assert_eq!(sample["generationReason"], "unavailable_timing");
    }

    #[test]
    fn totals_dedupe_and_old_turns_cannot_enter_the_counter() {
        let mut t = tracker(true);
        let first = t
            .observe_at("thread/tokenUsage/updated", &usage(10, 10), 100)
            .unwrap();
        assert_eq!(first["outputTokens"], 10);
        assert!(t
            .observe_at("thread/tokenUsage/updated", &usage(10, 10), 500)
            .is_none());
        let mut old = usage(900, 900);
        old["turnId"] = json!("old");
        assert!(t
            .observe_at("thread/tokenUsage/updated", &old, 1500)
            .is_none());
        assert_eq!(t.finish_at(false, 2000).unwrap()["outputTokens"], 10);
    }

    #[test]
    fn resumed_turn_requires_a_matching_prestart_baseline() {
        let mut t = CodexThroughput::default();
        t.observe_at("thread/tokenUsage/updated", &usage(100, 40), 0);
        t.begin("thread", false);
        t.acknowledge(Some("turn"));
        t.observe_at("thread/tokenUsage/updated", &usage(130, 30), 100);
        assert_eq!(t.finish_at(false, 2000).unwrap()["outputTokens"], 30);
        let mut unknown = tracker(false);
        unknown.observe_at("thread/tokenUsage/updated", &usage(130, 30), 100);
        let final_report = unknown.finish_at(false, 2000).unwrap();
        assert!(final_report["outputTokens"].is_null());
        assert_eq!(final_report["status"], "complete");
        assert_eq!(final_report["turnReason"], "missing_baseline");
    }

    #[test]
    fn forked_thread_preserves_multi_thread_seed_and_rejects_implausible_parent_spike() {
        let mut t = CodexThroughput::default();
        // Pre-turn notification for forked thread arrives alongside another thread's event.
        t.observe_at(
            "thread/tokenUsage/updated",
            &json!({"threadId":"fork-thread","turnId":"parent-turn","tokenUsage":{"total":{"outputTokens":109_000}}}),
            0,
        );
        t.observe_at(
            "thread/tokenUsage/updated",
            &json!({"threadId":"other-thread","turnId":"other-turn","tokenUsage":{"total":{"outputTokens":50}}}),
            0,
        );
        t.begin("fork-thread", false);
        t.acknowledge(Some("fork-turn-1"));
        t.observe_at(
            "thread/tokenUsage/updated",
            &json!({"threadId":"fork-thread","turnId":"fork-turn-1","tokenUsage":{"total":{"outputTokens":109_240}}}),
            2000,
        );
        let sample = t.finish_at(false, 4400).unwrap();
        assert_eq!(sample["outputTokens"], 240);
        assert_eq!(sample["elapsedMs"], 4400);
        assert!(sample["turnReason"].is_null());

        // Even if fresh=true were erroneously used with 109k tokens in 4.4s, implausible gate blocks it.
        let mut spiked = tracker(true);
        spiked.observe_at("thread/tokenUsage/updated", &usage(109_240, 240), 1000);
        let rejected = spiked.finish_at(false, 4400).unwrap();
        assert_eq!(rejected["turnReason"], "implausible");
    }

    #[test]
    fn tool_execution_and_parked_user_waits_are_subtracted_from_model_ms() {
        let mut t = tracker(true);
        t.observe_at("thread/tokenUsage/updated", &usage(40, 40), 1000);
        // Parallel tool calls [1100, 4000] and [2000, 6000] => union 4900ms.
        t.observe_at(
            "item/started",
            &json!({"threadId":"thread","turnId":"turn","item":{"id":"cmd_1","type":"commandExecution"}}),
            1100,
        );
        t.observe_at(
            "item/started",
            &json!({"threadId":"thread","turnId":"turn","item":{"id":"mcp_1","type":"mcpToolCall"}}),
            2000,
        );
        t.observe_at(
            "item/completed",
            &json!({"threadId":"thread","turnId":"turn","item":{"id":"cmd_1","type":"commandExecution","durationMs":2900}}),
            4000,
        );
        t.observe_at(
            "item/completed",
            &json!({"threadId":"thread","turnId":"turn","item":{"id":"mcp_1","type":"mcpToolCall","durationMs":4000}}),
            6000,
        );
        // Parked requestUserInput wait [7000, 17000] => 10000ms.
        t.park_wait_at("req_42", 7000);
        t.observe_at(
            "serverRequest/resolved",
            &json!({"threadId":"thread","requestId":"req_42"}),
            17000,
        );
        t.observe_at("thread/tokenUsage/updated", &usage(120, 80), 19000);
        let report = t.finish_at(false, 20000).unwrap();
        // wall=20000, tool=4900, wait=10000 => model=5100ms.
        assert_eq!(report["outputTokens"], 120);
        assert_eq!(report["elapsedMs"], 5100);
        assert_eq!(report["breakdown"]["wallMs"], 20000.0);
        assert_eq!(report["breakdown"]["toolMs"], 4900.0);
        assert_eq!(report["breakdown"]["waitMs"], 10000.0);
        assert_eq!(report["breakdown"]["modelMs"], 5100.0);
        assert!(report["turnReason"].is_null());
    }

    #[test]
    fn deducts_native_tool_duration_without_lifecycle_or_overlapping_model_time() {
        let mut t = tracker(true);
        let item = |id: &str, duration: Option<u64>| {
            json!({
                "threadId":"thread","turnId":"turn","item":{"id":id,"type":"mcpToolCall","durationMs":duration}
            })
        };
        t.observe_at("item/started", &item("measured", None), 50);
        t.observe_at("item/completed", &item("measured", Some(100)), 1800);
        t.observe_at("item/started", &item("missing", None), 1850);
        t.observe_at("item/completed", &item("missing", None), 2700);
        t.observe_at("item/started", &item("overlap", None), 2800);
        t.observe_at(
            "item/reasoning/textDelta",
            &json!({"threadId":"thread","turnId":"turn","delta":"thinking"}),
            3400,
        );
        t.observe_at("item/completed", &item("overlap", Some(600)), 3500);
        t.observe_at("thread/tokenUsage/updated", &usage(770, 770), 3900);

        let report = t
            .observe_at(
                "turn/completed",
                &json!({
                    "threadId":"thread","turn":{"id":"turn","status":"completed","durationMs":3000}
                }),
                4000,
            )
            .unwrap();
        assert_eq!(report["verifiedToolTiming"], true);
        assert_eq!(report["outputTokens"], 770);
        assert_eq!(report["elapsedMs"], 2900);
        assert_eq!(report["breakdown"]["toolMs"], 100.0);
        assert_eq!(report["breakdown"]["wallMs"], 3000.0);
    }

    #[test]
    fn native_duration_is_aligned_at_completion_before_clipping_local_intervals() {
        let mut t = tracker(true);
        t.observe_at(
            "item/started",
            &json!({"threadId":"thread","turnId":"turn",
            "item":{"id":"cmd","type":"commandExecution"}}),
            3500,
        );
        t.observe_at(
            "item/completed",
            &json!({"threadId":"thread","turnId":"turn",
            "item":{"id":"cmd","type":"commandExecution","durationMs":350}}),
            3900,
        );
        t.observe_at("thread/tokenUsage/updated", &usage(60, 60), 3950);
        let report = t
            .observe_at(
                "turn/completed",
                &json!({"threadId":"thread",
            "turn":{"id":"turn","status":"completed","durationMs":2000}}),
                4000,
            )
            .unwrap();
        assert_eq!(report["breakdown"]["toolMs"], 350.0);
        assert_eq!(report["elapsedMs"], 1650);
    }

    #[test]
    fn preserves_time_spent_generating_during_two_background_tool_calls() {
        let mut t = tracker(true);
        let item = |id, kind, duration| {
            json!({
                "threadId":"thread","turnId":"turn","item":{"id":id,"type":kind,"durationMs":duration}
            })
        };
        // A native usage boundary proves one overlap, even with hidden reasoning.
        t.observe_at("item/started", &item("mcp", "mcpToolCall", None), 1000);
        t.observe_at("thread/tokenUsage/updated", &usage(500, 500), 4000);
        t.observe_at(
            "item/completed",
            &item("mcp", "mcpToolCall", Some(5000)),
            6000,
        );

        // A reasoning item spans the entire second tool interval.
        t.observe_at("item/started", &item("thinking", "reasoning", None), 6100);
        t.observe_at(
            "item/started",
            &item("exec", "commandExecution", None),
            6600,
        );
        t.observe_at(
            "item/completed",
            &item("exec", "commandExecution", Some(1500)),
            8100,
        );
        t.observe_at("item/completed", &item("thinking", "reasoning", None), 9000);
        t.observe_at("thread/tokenUsage/updated", &usage(1200, 700), 9200);
        let report = t.finish_at(false, 10_000).unwrap();
        assert_eq!(report["elapsedMs"], 10_000);
        assert_eq!(report["breakdown"]["toolMs"], 0.0);
    }

    #[test]
    fn live_text_uses_spread_out_visible_deltas_and_clears_at_request_boundaries() {
        let mut t = tracker(true);
        t.observe_at("thread/tokenUsage/updated", &usage(9000, 9000), 1200);
        let text_at = |t: &mut CodexThroughput, delta: &str, at| {
            t.observe_at(
                "item/agentMessage/delta",
                &json!({"threadId":"thread","turnId":"turn","delta":delta}),
                at,
            )
        };
        assert!(text_at(&mut t, &"中".repeat(1000), 3000).is_none());
        assert!(text_at(&mut t, "中文", 3001).is_none());
        let reasoning = json!({"threadId":"thread","turnId":"turn","delta":"推理摘要"});
        assert!(t
            .observe_at("item/reasoning/summaryTextDelta", &reasoning, 3500)
            .is_none());
        assert!(text_at(&mut t, "中文", 4000).is_none()); // only two arrival buckets
        assert!(text_at(&mut t, "中文", 4120).is_none());
        let sample = text_at(&mut t, "中文", 4250).unwrap();
        assert_eq!(
            sample["liveEstimate"],
            json!({"outputTokens":6,"elapsedMs":1250.0,"estimated":true})
        );
        assert_eq!(sample["outputTokens"], 9000);
        let clear = t
            .observe_at("thread/tokenUsage/updated", &usage(9010, 10), 4300)
            .unwrap();
        assert!(clear.get("liveEstimate").is_none());
        assert!(text_at(&mut t, "下一次", 4400).is_none());
    }

    #[test]
    fn resumed_usage_replay_after_reply_precedes_new_turn_and_counts_only_new_requests() {
        let mut t = CodexThroughput::default();
        t.begin("thread", false);
        let mut replay = usage(100, 40);
        replay["turnId"] = json!("previous-turn");
        assert!(t
            .observe_at("thread/tokenUsage/updated", &replay, 1)
            .is_none());
        let mut foreign = replay.clone();
        foreign["threadId"] = json!("another-thread");
        foreign["tokenUsage"]["total"]["outputTokens"] = json!(900);
        assert!(t
            .observe_at("thread/tokenUsage/updated", &foreign, 2)
            .is_none());
        t.observe_at(
            "turn/started",
            &json!({"threadId":"thread","turn":{"id":"turn"}}),
            3,
        );
        t.observe_at("thread/tokenUsage/updated", &usage(130, 30), 100);
        // A replay trailing the new lifecycle cannot replace its frozen baseline.
        assert!(t
            .observe_at("thread/tokenUsage/updated", &replay, 1100)
            .is_none());
        t.observe_at("thread/tokenUsage/updated", &usage(150, 20), 1200);
        let final_report = t.finish_at(false, 2000).unwrap();
        assert_eq!(final_report["status"], "complete");
        assert_eq!(final_report["outputTokens"], 50);
        assert_eq!(final_report["elapsedMs"], 2000);

        let mut unknown = CodexThroughput::default();
        unknown.begin("thread", false);
        unknown.acknowledge(Some("turn"));
        assert!(unknown
            .observe_at("thread/tokenUsage/updated", &replay, 1)
            .is_none());
        unknown.observe_at("thread/tokenUsage/updated", &usage(130, 30), 100);
        assert_eq!(
            unknown.finish_at(false, 2000).unwrap()["turnReason"],
            "missing_baseline"
        );
    }

    #[test]
    fn reset_and_missing_fields_never_create_zero_or_negative_counts() {
        let mut t = tracker(true);
        t.observe_at("thread/tokenUsage/updated", &usage(10, 10), 100);
        t.observe_at("thread/tokenUsage/updated", &usage(2, 2), 1100);
        assert!(t.finish_at(false, 2000).unwrap()["outputTokens"].is_null());
        let mut t = tracker(true);
        let mut missing = usage(10, 10);
        missing["tokenUsage"]["total"] = Value::Null;
        t.observe_at("thread/tokenUsage/updated", &missing, 100);
        assert!(t.finish_at(false, 2000).unwrap()["outputTokens"].is_null());
    }

    #[test]
    fn pure_text_has_no_generation_metric_and_uses_native_turn_duration() {
        let mut t = tracker(true);
        text("item/started", &mut t, 0);
        text("item/agentMessage/delta", &mut t, 100);
        text("item/agentMessage/delta", &mut t, 1100);
        text("item/completed", &mut t, 1200);
        t.observe_at("thread/tokenUsage/updated", &usage(10, 10), 1400);
        let terminal = json!({"threadId":"thread","turn":{"id":"turn","status":"completed","durationMs":1700}});
        let final_report = t.observe_at("turn/completed", &terminal, 9000).unwrap();
        assert_eq!(final_report["elapsedMs"], 1700);
        assert!(final_report["generation"].is_null());
        assert_eq!(final_report["generationReason"], "unavailable_timing");
        assert!(t.finish_at(false, 10000).is_none());
    }

    #[test]
    fn initial_zero_and_input_only_updates_do_not_count_as_output_responses() {
        let mut t = tracker(true);
        let mut initial = usage(0, 0);
        initial["tokenUsage"]["total"]["inputTokens"] = json!(100);
        t.observe_at("thread/tokenUsage/updated", &initial, 0);
        initial["tokenUsage"]["total"]["inputTokens"] = json!(200);
        t.observe_at("thread/tokenUsage/updated", &initial, 1000);
        text("item/started", &mut t, 1100);
        text("item/agentMessage/delta", &mut t, 1200);
        text("item/agentMessage/delta", &mut t, 2200);
        text("item/completed", &mut t, 2300);
        t.observe_at("thread/tokenUsage/updated", &usage(10, 10), 2400);
        t.observe_at("thread/tokenUsage/updated", &usage(10, 10), 2500);
        let final_report = t.finish_at(false, 3000).unwrap();
        assert_eq!(final_report["outputTokens"], 10);
        assert!(final_report["generation"].is_null());
        assert_eq!(final_report["generationReason"], "unavailable_timing");
    }

    #[test]
    fn tool_rounds_keep_turn_totals_but_have_no_decode_metric() {
        let mut t = tracker(true);
        t.observe_at("thread/tokenUsage/updated", &usage(10, 10), 100);
        t.observe_at(
            "item/started",
            &json!({"threadId":"thread","turnId":"turn","item":{"type":"commandExecution"}}),
            200,
        );
        t.observe_at("thread/tokenUsage/updated", &usage(30, 20), 1200);
        let report = t.finish_at(false, 2000).unwrap();
        assert_eq!(report["outputTokens"], 30);
        assert!(report["generation"].is_null());
        assert_eq!(report["generationReason"], "unavailable_timing");
    }

    #[test]
    fn cancel_and_failure_flush_partial_and_bad_duration_falls_back() {
        for status in ["failed", "interrupted"] {
            let mut t = tracker(true);
            t.observe_at("thread/tokenUsage/updated", &usage(10, 10), 100);
            let terminal =
                json!({"threadId":"thread","turn":{"id":"turn","status":status,"durationMs":-1}});
            let report = t.observe_at("turn/completed", &terminal, 500).unwrap();
            assert_eq!(report["status"], "partial");
            assert_eq!(report["elapsedMs"], 500);
            assert!(report["generation"].is_null());
        }
        let mut t = tracker(true);
        t.observe_at("thread/tokenUsage/updated", &usage(4, 4), 100);
        assert_eq!(t.finish_at(true, 200).unwrap()["status"], "partial");
    }

    #[test]
    fn fast_notifications_bind_only_on_turn_started_before_ack() {
        let mut t = CodexThroughput::default();
        t.begin("thread", true);
        assert!(t
            .observe_at("thread/tokenUsage/updated", &usage(999, 999), 0)
            .is_none());
        t.observe_at(
            "turn/started",
            &json!({"threadId":"thread","turn":{"id":"turn"}}),
            1,
        );
        t.observe_at("thread/tokenUsage/updated", &usage(5, 5), 2);
        let final_report = t
            .observe_at(
                "turn/completed",
                &json!({"threadId":"thread","turn":{"id":"turn","status":"completed"}}),
                3,
            )
            .unwrap();
        assert_eq!(final_report["outputTokens"], 5);
        assert_eq!(final_report["turnReason"], "insufficient_timing");
    }

    #[test]
    fn reasoning_missing_breakdown_and_non_streaming_do_not_claim_decode_speed() {
        for reason in ["reasoning", "ambiguous", "non_streaming"] {
            let mut t = tracker(true);
            if reason != "non_streaming" {
                text("item/agentMessage/delta", &mut t, 100);
                text("item/agentMessage/delta", &mut t, 1100);
            }
            text("item/completed", &mut t, 1200);
            let mut report = usage(10, 10);
            if reason == "reasoning" {
                report["tokenUsage"]["last"]["reasoningOutputTokens"] = json!(5);
            } else if reason == "ambiguous" {
                report["tokenUsage"]["last"]["reasoningOutputTokens"] = Value::Null;
            }
            t.observe_at("thread/tokenUsage/updated", &report, 1400);
            let final_report = t.finish_at(false, 2000).unwrap();
            assert_eq!(final_report["outputTokens"], 10);
            assert!(final_report["generation"].is_null());
            assert_eq!(final_report["generationReason"], "unavailable_timing");
        }
    }

    #[test]
    fn missing_usage_and_conflicting_identity_do_not_change_successful_lifecycle() {
        let mut t = tracker(true);
        t.observe_at("thread/tokenUsage/updated", &usage(10, 10), 100);
        let mut missing = usage(20, 10);
        missing["tokenUsage"]["total"] = Value::Null;
        t.observe_at("thread/tokenUsage/updated", &missing, 1100);
        let report = t.finish_at(false, 2000).unwrap();
        assert_eq!(report["status"], "complete");
        assert_eq!(report["turnReason"], "missing_usage");
        let mut t = tracker(true);
        t.observe_at("thread/tokenUsage/updated", &usage(10, 10), 100);
        t.acknowledge(Some("different"));
        assert!(t.finish_at(false, 2000).unwrap()["outputTokens"].is_null());
        let report = CodexThroughput::default().finish_at(true, 0).unwrap();
        assert!(report["elapsedMs"].is_null());
        assert_eq!(report["generationReason"], "unavailable_timing");
        assert_eq!(report["turnReason"], "unsupported");
    }
}
