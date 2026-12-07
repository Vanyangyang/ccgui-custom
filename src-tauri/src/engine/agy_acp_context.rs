//! ACP context occupancy is a session snapshot, separate from turn billing.
//!
//! Antigravity's own context panel reads `ContextWindowMetadata` (working
//! window such as 512K, estimate, per-category breakdown), which AGY persists
//! in the session's `gen_metadata`. ACP `usage_update` reports a different
//! basis: `used` is the latest model request and `size` the model capacity
//! (1,048,576 on agy 1.5.25). Each `usage_update` therefore re-reads the native
//! snapshot; the ACP numbers only stand in until AGY has written one, and their
//! capacity is never presented as the window.

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::engine::agy::{attach_context_window, attach_native_context, read_native_context_usage};
use crate::engine::qoder_session::AcpLine;
use crate::engine::throughput_common::MAX_SAFE_INTEGER;
use crate::engine::{EngineEvent, TurnCore, TurnState};

/// Live snapshots read from AGY's native `ContextWindowMetadata`.
const NATIVE_SOURCE: &str = "agy_native_context";
const ACP_SOURCE: &str = "acp_usage_update";

type NativeReader = fn(&str) -> Option<Value>;

pub(super) struct AgyAcpContext {
    session_id: Option<String>,
    current: Option<Value>,
    // session/new may notify before returning the new session ID. Bind only
    // after its reply; never attribute another pooled session's update to it.
    pending: HashMap<String, Value>,
    native: NativeReader,
}

impl Default for AgyAcpContext {
    fn default() -> Self {
        Self::with_native_reader(native_snapshot)
    }
}

/// The official occupancy needs both AGY's estimate and its working window.
fn native_snapshot(session_id: &str) -> Option<Value> {
    let mut usage = read_native_context_usage(Some(session_id))?;
    let window = usage.get("model_context_window").and_then(Value::as_u64);
    if usage.get("context_usage_kind").and_then(Value::as_str) != Some("current_context")
        || !window.is_some_and(|n| n > 0 && n <= MAX_SAFE_INTEGER)
    {
        return None;
    }
    usage.as_object_mut()?.insert("context_usage_source".into(), json!(NATIVE_SOURCE));
    Some(usage)
}

fn is_native(usage: &Value) -> bool {
    usage.get("context_usage_source").and_then(Value::as_str) == Some(NATIVE_SOURCE)
}

impl AgyAcpContext {
    fn with_native_reader(native: NativeReader) -> Self {
        Self { session_id: None, current: None, pending: HashMap::new(), native }
    }

    pub(super) fn observe(&mut self, line: &AcpLine) -> Option<Value> {
        let AcpLine::Notification { method, params } = line else {
            return None;
        };
        if method != "session/update" {
            return None;
        }
        let sid = params
            .get("sessionId")?
            .as_str()
            .filter(|id| !id.is_empty())?;
        if self
            .session_id
            .as_deref()
            .is_some_and(|expected| expected != sid)
        {
            return None;
        }
        let update = params.get("update")?;
        if update.get("sessionUpdate")?.as_str()? != "usage_update" {
            return None;
        }
        let used = update
            .get("used")?
            .as_u64()
            .filter(|&n| n <= MAX_SAFE_INTEGER)?;
        // Validated as part of a well-formed update, but it is model capacity,
        // not the working window, so it is not carried into the snapshot.
        update
            .get("size")?
            .as_u64()
            .filter(|&n| n > 0 && n <= MAX_SAFE_INTEGER)?;
        let acp = json!({
            "context_usage_kind": "current_context",
            "context_usage_source": ACP_SOURCE,
            "context_usage": {"input_tokens": used, "output_tokens": 0},
        });
        if self.session_id.is_none() {
            if self.pending.len() < 16 || self.pending.contains_key(sid) {
                self.pending.insert(sid.to_owned(), acp);
            }
            return None;
        }
        // AGY writes gen_metadata one model call behind usage_update; the
        // update is the signal to re-read, and the turn end reads it complete.
        if let Some(native) = (self.native)(sid) {
            self.current = Some(native.clone());
            return Some(native);
        }
        // Once the session has an official reading, a transient read failure
        // must not swap in numbers measured on a different basis.
        if self.current.as_ref().is_some_and(is_native) {
            return None;
        }
        self.current = Some(acp.clone());
        Some(acp)
    }

    pub(super) fn bind(&mut self, session_id: &str) -> Option<Value> {
        self.session_id = Some(session_id.to_owned());
        let pending = self.pending.remove(session_id);
        self.pending.clear();
        self.current = (self.native)(session_id).or(pending);
        self.current.clone()
    }

    pub(super) fn dispatch(&mut self, line: &AcpLine, core: &TurnCore, state: &mut TurnState) {
        if let Some(usage) = self.observe(line) {
            core.dispatch_event(state, EngineEvent::Usage(usage));
        }
    }

    #[cfg(test)]
    pub(super) fn current(&self) -> Option<Value> {
        self.current.clone()
    }

    /// Re-read the bound session's native snapshot, keeping the last one when
    /// AGY has nothing newer or the database is momentarily unreadable.
    pub(super) fn refresh(&mut self) -> Option<Value> {
        if let Some(native) = self.session_id.as_deref().and_then(self.native) {
            self.current = Some(native);
        }
        self.current.clone()
    }

    /// The latest session snapshot wins over per-prompt counters, including a
    /// valid zero after reset/compaction. Legacy agents keep the
    /// native-metadata fallback. No billing fields are synthesized.
    pub(super) fn enrich(&mut self, usage: Option<Value>, session_id: &str) -> Option<Value> {
        if self.session_id.as_deref() == Some(session_id) {
            self.refresh();
        }
        if let Some(context) = self
            .current
            .as_ref()
            .filter(|_| self.session_id.as_deref() == Some(session_id))
        {
            let mut merged = usage.filter(Value::is_object).unwrap_or_else(|| json!({}));
            merged.as_object_mut()?.extend(context.as_object()?.clone());
            Some(merged)
        } else {
            usage.map(|usage| attach_native_context(attach_context_window(usage), Some(session_id)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(sid: &str, used: Value, size: Value) -> AcpLine {
        AcpLine::Notification {
            method: "session/update".into(),
            params: json!({"sessionId":sid,"update":{"sessionUpdate":"usage_update","used":used,"size":size}}),
        }
    }

    fn no_native(_: &str) -> Option<Value> {
        None
    }

    fn native_for_s(sid: &str) -> Option<Value> {
        (sid == "s").then(|| json!({
            "context_usage_kind": "current_context",
            "context_usage_source": NATIVE_SOURCE,
            "context_usage": {"input_tokens": 17_632, "output_tokens": 0,
                "categories": [{"id":"tools","tokens":17_480},{"id":"conversation","tokens":152}]},
            "model_context_window": 512_000,
        }))
    }

    #[test]
    fn binds_early_updates_to_the_confirmed_session_and_accepts_zero() {
        let mut context = AgyAcpContext::with_native_reader(no_native);
        assert!(context
            .observe(&update("wanted", json!(0), json!(1048576)))
            .is_none());
        context.observe(&update("other", json!(700), json!(1000)));
        let usage = context.bind("wanted").unwrap();
        assert_eq!(usage["context_usage"]["input_tokens"], 0);
        assert_eq!(usage["context_usage_source"], ACP_SOURCE);
        // Model capacity is not the working window.
        assert!(usage.get("model_context_window").is_none());
        assert!(context
            .observe(&update("other", json!(999), json!(1000)))
            .is_none());
        assert_eq!(context.current().unwrap(), usage);
    }

    #[test]
    fn invalid_updates_preserve_the_last_snapshot_and_decreases_are_valid() {
        let mut context = AgyAcpContext::with_native_reader(no_native);
        context.bind("s");
        context
            .observe(&update("s", json!(900), json!(1000)))
            .unwrap();
        for (used, size) in [
            (Value::Null, json!(1000)),
            (json!(-1), json!(1000)),
            (json!(1.5), json!(1000)),
            (json!(1), json!(0)),
            (json!(1), json!(MAX_SAFE_INTEGER + 1)),
        ] {
            assert!(context.observe(&update("s", used, size)).is_none());
        }
        assert_eq!(
            context.current().unwrap()["context_usage"]["input_tokens"],
            900
        );
        assert_eq!(
            context
                .observe(&update("s", json!(50), json!(2000)))
                .unwrap()["context_usage"]["input_tokens"],
            50
        );
    }

    #[test]
    fn native_window_and_breakdown_win_over_acp_capacity() {
        let mut context = AgyAcpContext::with_native_reader(native_for_s);
        let bound = context.bind("s").unwrap();
        assert_eq!(bound["model_context_window"], 512_000);
        let live = context
            .observe(&update("s", json!(12_841), json!(1_048_576)))
            .unwrap();
        assert_eq!(live["context_usage_source"], NATIVE_SOURCE);
        assert_eq!(live["context_usage"]["input_tokens"], 17_632);
        assert_eq!(live["context_usage"]["categories"][1]["id"], "conversation");
        assert_eq!(live["model_context_window"], 512_000);
    }

    #[test]
    fn a_failed_native_read_keeps_the_official_snapshot() {
        let mut context = AgyAcpContext::with_native_reader(native_for_s);
        context.bind("s");
        context.native = no_native;
        assert!(context
            .observe(&update("s", json!(12_841), json!(1_048_576)))
            .is_none());
        assert_eq!(context.current().unwrap()["model_context_window"], 512_000);
        assert_eq!(context.refresh().unwrap()["context_usage_source"], NATIVE_SOURCE);
    }

    #[test]
    fn acp_fallback_gives_way_once_agy_writes_native_metadata() {
        let mut context = AgyAcpContext::with_native_reader(no_native);
        context.bind("s");
        let first = context
            .observe(&update("s", json!(13_407), json!(1_048_576)))
            .unwrap();
        assert_eq!(first["context_usage_source"], ACP_SOURCE);
        context.native = native_for_s;
        let usage = context
            .enrich(Some(json!({"input_tokens":10,"output_tokens":5})), "s")
            .unwrap();
        assert_eq!(usage["context_usage_source"], NATIVE_SOURCE);
        assert_eq!(usage["model_context_window"], 512_000);
    }

    #[test]
    fn official_context_enriches_turn_usage_without_fabricating_billing() {
        let mut context = AgyAcpContext::with_native_reader(native_for_s);
        context.bind("s");
        let usage = context.enrich(Some(json!({"input_tokens":10,"output_tokens":5,"context_usage_kind":"last_prompt","model_context_window":9999})), "s").unwrap();
        assert_eq!(usage["input_tokens"], 10);
        assert_eq!(usage["output_tokens"], 5);
        assert_eq!(usage["context_usage"]["input_tokens"], 17_632);
        assert_eq!(usage["model_context_window"], 512_000);
        assert_eq!(usage["context_usage_kind"], "current_context");
        assert_eq!(usage["context_usage_source"], NATIVE_SOURCE);
        let context_only = context.enrich(None, "s").unwrap();
        assert!(context_only.get("input_tokens").is_none());
        assert!(context_only.get("output_tokens").is_none());
    }
}
