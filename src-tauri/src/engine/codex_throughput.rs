//! Independent, constant-space app-server telemetry. Never estimates tokens.
use serde_json::{json, Value};
use std::time::Instant;

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

#[derive(Default)]
pub(super) struct CodexThroughput {
    seed: Option<(String, u64)>,
    started: Option<Instant>,
    thread: Option<String>,
    turn: Option<String>,
    baseline: Option<u64>,
    total: Option<u64>,
    last_output: Option<u64>,
    reasoning: Option<u64>,
    reports: u32,
    last_emit_ms: Option<u64>,
    first_delta_ms: Option<u64>,
    last_delta_ms: Option<u64>,
    text_item: Option<String>,
    text_complete: bool,
    reason: Option<&'static str>,
    invalid: bool,
    finished: bool,
}

impl CodexThroughput {
    pub(super) fn begin(&mut self, thread: &str, fresh: bool) {
        let baseline = if fresh {
            Some(0)
        } else {
            self.seed
                .as_ref()
                .filter(|(id, _)| id == thread)
                .map(|(_, n)| *n)
        };
        *self = Self {
            started: Some(Instant::now()),
            thread: Some(thread.to_string()),
            baseline,
            ..Self::default()
        };
    }

    pub(super) fn acknowledge(&mut self, turn: Option<&str>) {
        if let Some(turn) = turn {
            if self.turn.as_deref().is_some_and(|id| id != turn) {
                self.invalid = true;
                self.reason = Some("ambiguous");
            } else {
                self.turn = Some(turn.to_string());
            }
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
                    self.seed = Some((thread.to_string(), total));
                }
            }
            return None;
        }
        if self.finished || thread != self.thread.as_deref() {
            return None;
        }
        let turn = params
            .get("turnId")
            .and_then(Value::as_str)
            .or_else(|| params.pointer("/turn/id").and_then(Value::as_str));
        if method == "turn/started" && self.turn.is_none() {
            self.acknowledge(turn);
        }
        // Usage cannot adopt an identity: resume may still deliver an old turn.
        if turn.is_none() || turn != self.turn.as_deref() {
            return None;
        }
        match method {
            "thread/tokenUsage/updated" => self.usage(params),
            "item/started" | "item/completed" => {
                self.item(
                    params.get("item").unwrap_or(&Value::Null),
                    method == "item/completed",
                );
            }
            "item/agentMessage/delta" => {
                if params
                    .get("delta")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
                {
                    self.text(params.get("itemId").and_then(Value::as_str));
                    self.first_delta_ms.get_or_insert(now_ms);
                    self.last_delta_ms = Some(now_ms);
                }
                return None; // Deltas never cause IPC telemetry.
            }
            "item/reasoning/textDelta" | "item/reasoning/summaryTextDelta" => {
                self.reason = Some("reasoning");
                return None;
            }
            "error" => {
                // A retry can join deltas from different model attempts under
                // one item. Keep turn throughput, but do not claim decode TPS.
                self.reason = Some("ambiguous");
                return None;
            }
            "turn/completed" | "turn/failed" => {
                let turn = params.get("turn").unwrap_or(&Value::Null);
                let partial = method == "turn/failed"
                    || turn.get("status").and_then(Value::as_str) != Some("completed")
                    || turn.get("error").is_some_and(|e| !e.is_null());
                let elapsed = count(turn.get("durationMs")).unwrap_or(now_ms);
                return self.finish_at(partial, elapsed);
            }
            _ => return None,
        }
        if self
            .last_emit_ms
            .is_none_or(|previous| now_ms.saturating_sub(previous) >= 1000)
        {
            self.last_emit_ms = Some(now_ms);
            Some(self.payload("running", now_ms, false))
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
            self.reason = Some("ambiguous");
            return;
        }
        if self
            .total
            .or(self.baseline)
            .is_some_and(|previous| total > previous)
        {
            self.reports = self.reports.saturating_add(1);
        }
        self.total = Some(total);
        self.last_output = count(params.pointer("/tokenUsage/last/outputTokens"));
        self.reasoning = count(params.pointer("/tokenUsage/last/reasoningOutputTokens"));
        if self.reasoning.is_some_and(|n| n > 0) {
            self.reason = Some("reasoning");
        }
    }

    fn text(&mut self, item: Option<&str>) {
        let Some(item) = item else {
            self.reason = Some("ambiguous");
            return;
        };
        if self.text_item.as_deref().is_some_and(|old| old != item) {
            self.reason = Some("ambiguous");
        } else if self.text_item.is_none() {
            self.text_item = Some(item.to_string());
        }
    }

    fn item(&mut self, item: &Value, completed: bool) {
        match item.get("type").and_then(Value::as_str) {
            Some("agentMessage") => {
                self.text(item.get("id").and_then(Value::as_str));
                if completed {
                    self.text_complete = true;
                    if self.first_delta_ms.is_none() {
                        self.reason = Some("non_streaming");
                    }
                }
            }
            Some("userMessage") => {}
            Some("reasoning") => self.reason = Some("reasoning"),
            Some("plan") => self.reason = Some("non_streaming"),
            Some(_) => self.reason = Some("tools"),
            None => self.reason = Some("ambiguous"),
        }
    }

    pub(super) fn finish(&mut self, partial: bool) -> Option<Value> {
        self.finish_at(partial, self.elapsed())
    }

    fn finish_at(&mut self, partial: bool, elapsed_ms: u64) -> Option<Value> {
        if self.finished {
            return None;
        }
        self.finished = true;
        if self.started.is_none() {
            self.reason = Some("unsupported");
            return Some(
                json!({"version":1,"source":"codex_app_server","status":"partial",
                "outputTokens":null,"elapsedMs":null,"generation":null,"generationReason":"unsupported"}),
            );
        }
        let status = if partial || self.output().is_none() {
            "partial"
        } else {
            "complete"
        };
        Some(self.payload(status, elapsed_ms, !partial))
    }

    fn output(&self) -> Option<u64> {
        if self.invalid {
            return None;
        }
        self.total?.checked_sub(self.baseline?)
    }

    fn payload(&self, status: &str, elapsed_ms: u64, complete: bool) -> Value {
        let output = self.output();
        let mut reason = self.reason;
        let generation = if complete && reason.is_none() {
            if output.is_none() || self.last_output.is_none() {
                reason = Some("missing_usage");
                None
            } else if self.reasoning.is_none() || self.reports != 1 || output != self.last_output {
                reason = Some("ambiguous");
                None
            } else if !self.text_complete || self.first_delta_ms.is_none() {
                reason = Some("non_streaming");
                None
            } else {
                let duration = self
                    .last_delta_ms
                    .unwrap_or(0)
                    .saturating_sub(self.first_delta_ms.unwrap_or(0));
                if duration == 0 || output.unwrap_or(0) <= 1 {
                    reason = Some("insufficient_timing");
                    None
                } else {
                    Some(json!({"outputTokens":output,"elapsedMs":duration}))
                }
            }
        } else {
            None
        };
        if generation.is_none() && reason.is_none() {
            reason = Some(if output.is_none() {
                "missing_usage"
            } else {
                "insufficient_timing"
            });
        }
        json!({"version":1,"source":"codex_app_server","status":status,
            "outputTokens":output,"elapsedMs":elapsed_ms,"generation":generation,"generationReason":reason})
    }
}

fn count(value: Option<&Value>) -> Option<u64> {
    value?.as_u64().filter(|n| *n <= MAX_SAFE_INTEGER)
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
        assert_eq!(sample["generationReason"], "ambiguous");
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
        assert_eq!(final_report["status"], "partial");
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
    fn pure_text_generation_uses_first_and_last_delta_and_native_duration() {
        let mut t = tracker(true);
        text("item/started", &mut t, 0);
        text("item/agentMessage/delta", &mut t, 100);
        text("item/agentMessage/delta", &mut t, 1100);
        text("item/completed", &mut t, 1200);
        t.observe_at("thread/tokenUsage/updated", &usage(10, 10), 1400);
        let terminal = json!({"threadId":"thread","turn":{"id":"turn","status":"completed","durationMs":1700}});
        let final_report = t.observe_at("turn/completed", &terminal, 9000).unwrap();
        assert_eq!(final_report["elapsedMs"], 1700);
        assert_eq!(
            final_report["generation"],
            json!({"outputTokens":10,"elapsedMs":1000})
        );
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
        assert_eq!(t.reports, 0);
        text("item/started", &mut t, 1100);
        text("item/agentMessage/delta", &mut t, 1200);
        text("item/agentMessage/delta", &mut t, 2200);
        text("item/completed", &mut t, 2300);
        t.observe_at("thread/tokenUsage/updated", &usage(10, 10), 2400);
        t.observe_at("thread/tokenUsage/updated", &usage(10, 10), 2500);
        assert_eq!(t.reports, 1);
        let final_report = t.finish_at(false, 3000).unwrap();
        assert_eq!(final_report["outputTokens"], 10);
        assert_eq!(
            final_report["generation"],
            json!({"outputTokens":10,"elapsedMs":1000})
        );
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
        assert_eq!(report["generationReason"], "tools");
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
            assert_eq!(final_report["generationReason"], reason);
        }
    }

    #[test]
    fn missing_final_usage_and_conflicting_ack_are_partial_and_handoff_is_unsupported() {
        let mut t = tracker(true);
        t.observe_at("thread/tokenUsage/updated", &usage(10, 10), 100);
        let mut missing = usage(20, 10);
        missing["tokenUsage"]["total"] = Value::Null;
        t.observe_at("thread/tokenUsage/updated", &missing, 1100);
        assert_eq!(t.finish_at(false, 2000).unwrap()["status"], "partial");
        let mut t = tracker(true);
        t.observe_at("thread/tokenUsage/updated", &usage(10, 10), 100);
        t.acknowledge(Some("different"));
        assert!(t.finish_at(false, 2000).unwrap()["outputTokens"].is_null());
        let report = CodexThroughput::default().finish_at(true, 0).unwrap();
        assert!(report["elapsedMs"].is_null());
        assert_eq!(report["generationReason"], "unsupported");
    }
}
