//! Evidence from indexed transcript steps, independent of CLI/broker versions.
use std::collections::HashSet;
use std::time::Duration;
use serde_json::{json, Value};
use super::outcome::NativePromptFailure;

// Longer than both the CLI's four-minute retry delay and ten-minute silent
// response limit. Silence alone is not failure: the latest anchored step must
// still be an ERROR_MESSAGE, with no newer session activity throughout this wait.
pub(super) const NATIVE_ERROR_QUIET_WINDOW: Duration = Duration::from_secs(11 * 60);

#[derive(Default)]
pub(super) struct NativeContinuation {
    armed: bool,
    last_index: Option<u64>,
    anchor: Option<u64>,
    pub active: bool,
    pub terminal: bool,
    pub revision: u64,
    latest_error: Option<NativePromptFailure>,
    seen_usage: HashSet<u64>,
    usage: [u64; 4],
    missing_cache_usage: bool,
}

impl NativeContinuation {
    pub fn available(&self) -> bool { self.last_index.is_some() }
    pub fn arm(&mut self) {
        self.armed = true;
        self.finish();
    }
    pub fn disarm(&mut self) { self.armed = false; self.finish(); }
    pub fn finish(&mut self) {
        self.active = false;
        self.terminal = false;
        self.latest_error = None;
        self.anchor = self.last_index;
        self.seen_usage.clear();
        self.usage = [0; 4];
        self.missing_cache_usage = false;
    }
    pub fn notice(&mut self, index: Option<u64>) {
        if self.armed && index.is_some_and(|index| self.last_index.is_none_or(|last| index >= last)) {
            if !self.active { self.anchor = index; }
            self.active = true;
            self.terminal = false;
            self.latest_error = None;
        }
    }
    pub fn frame(&mut self) {
        if self.armed && self.available() { self.active = true; }
    }
    pub fn observe(&mut self, step: &Value, pending_completion: bool) {
        let Some(index) = step["step_index"].as_u64() else { return; };
        if self.last_index.is_some_and(|last| index < last) { return; }
        let previous = self.last_index;
        self.last_index = Some(index);
        if !self.armed { return; }
        let model = step["type"] == "PLANNER_RESPONSE" && step["source"] == "MODEL";
        if model && pending_completion && !self.active {
            self.anchor = previous;
            self.active = true;
        }
        if !self.active || self.anchor.is_some_and(|anchor| index <= anchor) { return; }
        self.revision = self.revision.wrapping_add(1);
        self.latest_error = (step["type"] == "ERROR_MESSAGE" && step["source"] == "SYSTEM"
            && step["status"] == "DONE")
            .then(|| super::outcome::classify(step["error"].as_str().unwrap_or("").as_bytes()));
        self.terminal = model && step["status"] == "DONE"
            && step["content"].as_str().is_some_and(|text| !text.trim().is_empty())
            && step.get("tool_calls").is_none_or(|calls| calls.as_array().is_some_and(Vec::is_empty));
        if model && step["status"] == "DONE" && step["input_tokens"].as_u64().is_some()
            && step["output_tokens"].as_u64().is_some() && self.seen_usage.len() < 4096
            && self.seen_usage.insert(index) {
            self.missing_cache_usage |= step["cache_read_tokens"].as_u64().is_none();
            for (i, key) in ["input_tokens", "output_tokens", "cache_read_tokens", "thought_tokens"].iter().enumerate() {
                self.usage[i] = self.usage[i].saturating_add(step[*key].as_u64().unwrap_or(0))
                    .min(crate::engine::throughput_common::MAX_SAFE_INTEGER);
            }
        }
    }
    pub fn failure_after_quiet(&self, quiet: Duration) -> Option<NativePromptFailure> {
        if self.active && quiet >= NATIVE_ERROR_QUIET_WINDOW { self.latest_error } else { None }
    }
    pub fn usage(&self) -> Option<Value> {
        if self.seen_usage.is_empty() { return None; }
        let mut raw = json!({
            "inputTokens": self.usage[0], "outputTokens": self.usage[1],
            "thoughtTokens": self.usage[3],
        });
        if !self.missing_cache_usage || self.usage[2] > 0 {
            raw["cachedReadTokens"] = json!(self.usage[2]);
        }
        let mut usage = super::driver::normalize_acp_prompt_usage(&json!({"usage": raw}))?;
        if self.missing_cache_usage {
            usage["cache_counts_complete"] = json!(false);
        }
        Some(usage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_and_tool_steps_cannot_finish_native_continuation() {
        let mut watch = NativeContinuation::default();
        watch.observe(&json!({"step_index":3,"type":"PLANNER_RESPONSE","source":"MODEL","status":"DONE","content":"initial"}), false);
        watch.arm();
        watch.notice(Some(4));
        assert!(watch.active && !watch.terminal);
        // There is no clock-based transition: arbitrarily long silent thought
        // remains nonterminal until a new terminal model step is committed.
        watch.observe(&json!({"step_index":5,"type":"PLANNER_RESPONSE","source":"MODEL","status":"DONE","content":"working","tool_calls":[{"name":"run_command"}],"input_tokens":10,"output_tokens":3}), true);
        assert!(!watch.terminal);
        let final_step = json!({"step_index":7,"type":"PLANNER_RESPONSE","source":"MODEL","status":"DONE","content":"finished","input_tokens":20,"output_tokens":5,"cache_read_tokens":7});
        watch.observe(&final_step, false);
        watch.observe(&final_step, false);
        assert!(watch.terminal);
        assert_eq!(watch.usage().unwrap()["output_tokens"], 8);
        watch.observe(&json!({"step_index":8,"type":"SYSTEM_MESSAGE","source":"SYSTEM","status":"DONE","content":"new work"}), false);
        assert!(!watch.terminal);
        watch.finish();
        assert!(!watch.active);
        assert!(watch.usage().is_none());
    }

    #[test]
    fn no_indexed_transcript_retains_legacy_behavior() {
        let mut watch = NativeContinuation::default();
        watch.arm();
        watch.observe(&json!({"type":"SYSTEM_MESSAGE","source":"SYSTEM","status":"DONE"}), true);
        watch.notice(None);
        watch.frame();
        assert!(!watch.available() && !watch.active && !watch.terminal);
    }

    #[test]
    fn only_latest_anchored_error_can_fail_after_the_cli_wait_limits() {
        assert!(NATIVE_ERROR_QUIET_WINDOW > Duration::from_secs(10 * 60));
        let mut watch = NativeContinuation::default();
        let error = |index| json!({"step_index":index,"type":"ERROR_MESSAGE","source":"SYSTEM","status":"DONE","error":"Error 429 RESOURCE_EXHAUSTED secret-payload-must-not-escape"});
        watch.observe(&error(1), false);
        watch.arm();
        watch.notice(Some(2));
        assert!(watch.failure_after_quiet(NATIVE_ERROR_QUIET_WINDOW).is_none());
        watch.observe(&error(3), false);
        watch.notice(Some(2)); // A stale notification must not erase a newer error.
        assert!(watch.failure_after_quiet(NATIVE_ERROR_QUIET_WINDOW - Duration::from_millis(1)).is_none());
        let failure = watch.failure_after_quiet(NATIVE_ERROR_QUIET_WINDOW).unwrap();
        assert_eq!(failure, NativePromptFailure::UsageLimit);
        assert!(!failure.to_string().contains("secret"));
        watch.observe(&json!({"step_index":4,"type":"PLANNER_RESPONSE","source":"MODEL","status":"RUNNING"}), false);
        assert!(watch.failure_after_quiet(NATIVE_ERROR_QUIET_WINDOW * 2).is_none());
    }
}
