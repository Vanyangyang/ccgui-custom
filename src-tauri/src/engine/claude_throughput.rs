//! Bounded metadata only: no text retention, token estimation, IO or timers.
//! CLI result accounting describes the whole reply; SSE accounting describes
//! one model request. They deliberately never share a numerator or clock.
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct ClaudeThroughput {
    active: bool,
    ended: bool,
    last_emitted: Option<Instant>,
    message: Option<Message>,
    reason: Option<&'static str>,
    interrupted: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(event: Value) -> Value {
        json!({"type":"stream_event", "parent_tool_use_id":null, "event":event})
    }

    fn start(tracker: &mut ClaudeThroughput, now: Instant, id: &str) {
        tracker.observe(
            &frame(json!({"type":"message_start", "message":{"id":id,
            "usage":{"output_tokens":1}}})),
            now,
        );
        tracker.observe(
            &frame(json!({"type":"content_block_start", "index":0,
            "content_block":{"type":"text","text":""}})),
            now,
        );
    }

    fn text(tracker: &mut ClaudeThroughput, now: Instant, content: &str) {
        tracker.observe(
            &frame(json!({"type":"content_block_delta", "index":0,
            "delta":{"type":"text_delta","text":content}})),
            now,
        );
    }

    fn stop(tracker: &mut ClaudeThroughput, now: Instant, usage: Value) {
        tracker.observe(&frame(json!({"type":"content_block_stop", "index":0})), now);
        tracker.observe(
            &frame(json!({"type":"message_delta",
            "delta":{"stop_reason":"end_turn"},"usage":usage})),
            now,
        );
        tracker.observe(&frame(json!({"type":"message_stop"})), now);
    }

    fn result(tracker: &mut ClaudeThroughput, now: Instant) -> Value {
        tracker
            .observe(
                &json!({"type":"result","subtype":"success","is_error":false,
            "duration_ms":4000,"duration_api_ms":500,"usage":{"output_tokens":120}}),
                now,
            )
            .unwrap()
    }

    #[test]
    fn result_pairs_cli_turn_tokens_with_turn_duration_only() {
        let mut tracker = ClaudeThroughput::default();
        let now = Instant::now();
        start(&mut tracker, now, "msg_1");
        text(&mut tracker, now + Duration::from_millis(100), "你");
        text(&mut tracker, now + Duration::from_millis(600), "好🙂");
        stop(
            &mut tracker,
            now + Duration::from_millis(700),
            json!({"output_tokens":6,"thinking_tokens":0}),
        );
        let snapshot = result(&mut tracker, now + Duration::from_secs(4));
        assert_eq!(snapshot["outputTokens"], 120);
        assert_eq!(snapshot["elapsedMs"], 4000);
        assert_eq!(
            snapshot["generation"],
            json!({"outputTokens":6,"elapsedMs":500})
        );
        assert!(snapshot["generationReason"].is_null());
        assert_eq!(snapshot["status"], "complete");
    }

    #[test]
    fn repeated_cumulative_usage_overwrites_and_assistant_is_not_added() {
        let mut tracker = ClaudeThroughput::default();
        let now = Instant::now();
        start(&mut tracker, now, "msg_1");
        text(&mut tracker, now, "a");
        text(&mut tracker, now + Duration::from_millis(100), "b");
        for tokens in [2, 8, 8] {
            tracker.observe(
                &frame(json!({"type":"message_delta","usage":{
                "output_tokens":tokens,"thinking_tokens":0}})),
                now,
            );
        }
        stop(
            &mut tracker,
            now,
            json!({"output_tokens":8,"thinking_tokens":0}),
        );
        tracker.observe(
            &json!({"type":"assistant","message":{"id":"msg_1",
            "stop_reason":"end_turn","content":[{"type":"text","text":"ab"}],
            "usage":{"output_tokens":8,"thinking_tokens":0}}}),
            now,
        );
        assert_eq!(result(&mut tracker, now)["generation"]["outputTokens"], 8);
    }

    #[test]
    fn assistant_placeholders_never_supply_or_overwrite_final_stream_usage() {
        let now = Instant::now();
        for has_final_usage in [false, true] {
            let mut tracker = ClaudeThroughput::default();
            start(&mut tracker, now, "msg");
            text(&mut tracker, now, "a");
            text(&mut tracker, now + Duration::from_millis(100), "b");
            stop(
                &mut tracker,
                now,
                if has_final_usage {
                    json!({"output_tokens":8,"thinking_tokens":0})
                } else {
                    json!({"thinking_tokens":0})
                },
            );
            tracker.observe(
                &json!({"type":"assistant","message":{
                    "id":"msg", "stop_reason":"end_turn", "content":[{"type":"text","text":"ab"}],
                    "usage":{"output_tokens":2,"thinking_tokens":0}
                }}),
                now,
            );
            let sample = result(&mut tracker, now);
            assert_eq!(sample["outputTokens"], 120);
            if has_final_usage {
                assert_eq!(sample["generation"]["outputTokens"], 8);
            } else {
                assert!(sample["generation"].is_null());
                assert_eq!(sample["generationReason"], "missing_usage");
            }
        }
    }

    #[test]
    fn child_stream_and_result_cannot_contaminate_main_request() {
        let mut tracker = ClaudeThroughput::default();
        let now = Instant::now();
        start(&mut tracker, now, "main");
        text(&mut tracker, now, "a");
        let mut child = frame(json!({"type":"content_block_start","index":0,
            "content_block":{"type":"thinking"}}));
        child["parent_tool_use_id"] = json!("tool_child");
        assert!(tracker.observe(&child, now).is_none());
        assert!(tracker
            .observe(
                &json!({"type":"result","parent_tool_use_id":"tool_child",
            "duration_ms":999,"usage":{"output_tokens":999}}),
                now
            )
            .is_none());
        text(&mut tracker, now + Duration::from_millis(100), "b");
        stop(
            &mut tracker,
            now,
            json!({"output_tokens":8,"thinking_tokens":0}),
        );
        assert_eq!(result(&mut tracker, now)["generation"]["outputTokens"], 8);
    }

    #[test]
    fn thinking_tools_unknown_blocks_and_missing_hidden_usage_are_unmeasurable() {
        let now = Instant::now();
        for (kind, reason) in [
            ("thinking", "reasoning"),
            ("redacted_thinking", "reasoning"),
            ("tool_use", "tools"),
            ("future_block", "ambiguous"),
        ] {
            let mut tracker = ClaudeThroughput::default();
            start(&mut tracker, now, "msg");
            tracker.observe(
                &frame(json!({"type":"content_block_start","index":1,
                "content_block":{"type":kind}})),
                now,
            );
            let snapshot = result(&mut tracker, now);
            assert!(snapshot["generation"].is_null());
            assert_eq!(snapshot["generationReason"], reason);
            assert_eq!(snapshot["outputTokens"], 120);
        }
        let mut tracker = ClaudeThroughput::default();
        start(&mut tracker, now, "msg");
        text(&mut tracker, now, "a");
        text(&mut tracker, now + Duration::from_millis(100), "b");
        stop(&mut tracker, now, json!({"output_tokens":8}));
        assert_eq!(result(&mut tracker, now)["generationReason"], "reasoning");
    }

    #[test]
    fn error_and_acknowledged_interrupt_force_partial() {
        let now = Instant::now();
        let mut tracker = ClaudeThroughput::default();
        let snapshot = tracker
            .observe(
                &json!({"type":"result","subtype":"error_during_execution",
            "is_error":true,"duration_ms":10,"usage":{"output_tokens":3}}),
                now,
            )
            .unwrap();
        assert_eq!(snapshot["status"], "partial");
        assert_eq!(snapshot["outputTokens"], 3);
        start(&mut tracker, now, "next");
        tracker.observe(
            &json!({"type":"control_response","response":{"subtype":"success",
            "request_id":format!("{}1", super::super::INTERRUPT_REQUEST_ID_PREFIX)}}),
            now,
        );
        assert_eq!(result(&mut tracker, now)["status"], "partial");
    }

    #[test]
    fn same_process_next_reply_resets_samples_and_invalidations() {
        let now = Instant::now();
        let mut tracker = ClaudeThroughput::default();
        start(&mut tracker, now, "old");
        tracker.observe(&json!({"type":"system","subtype":"api_retry"}), now);
        assert_eq!(result(&mut tracker, now)["generationReason"], "ambiguous");
        start(&mut tracker, now, "new");
        text(&mut tracker, now, "a");
        text(&mut tracker, now + Duration::from_millis(100), "b");
        stop(
            &mut tracker,
            now,
            json!({"output_tokens":5,"thinking_tokens":0}),
        );
        assert_eq!(result(&mut tracker, now)["generation"]["outputTokens"], 5);
    }

    #[test]
    fn missing_native_turn_fields_remain_null_and_timing_never_guesses() {
        let now = Instant::now();
        let mut tracker = ClaudeThroughput::default();
        let snapshot = tracker
            .observe(
                &json!({"type":"result","duration_api_ms":50,
            "modelUsage":{"model":{"outputTokens":12}}}),
                now,
            )
            .unwrap();
        assert!(snapshot["outputTokens"].is_null());
        assert!(snapshot["elapsedMs"].is_null());
        start(&mut tracker, now, "msg");
        text(&mut tracker, now, "a");
        text(&mut tracker, now, "b");
        stop(
            &mut tracker,
            now,
            json!({"output_tokens":8,"thinking_tokens":0}),
        );
        assert_eq!(
            result(&mut tracker, now)["generationReason"],
            "insufficient_timing"
        );
    }

    #[test]
    fn final_usage_and_complete_stop_are_required() {
        let now = Instant::now();
        for (usage, reason) in [
            (json!({"thinking_tokens":0}), "missing_usage"),
            (
                json!({"output_tokens":1,"thinking_tokens":0}),
                "insufficient_timing",
            ),
            (
                json!({"output_tokens":8,"thinking_tokens":0,
                "output_tokens_details":{"reasoning_tokens":2}}),
                "reasoning",
            ),
        ] {
            let mut tracker = ClaudeThroughput::default();
            start(&mut tracker, now, "msg");
            text(&mut tracker, now, "a");
            text(&mut tracker, now + Duration::from_millis(100), "b");
            stop(&mut tracker, now, usage);
            assert_eq!(result(&mut tracker, now)["generationReason"], reason);
        }
        let mut tracker = ClaudeThroughput::default();
        start(&mut tracker, now, "msg");
        text(&mut tracker, now, "a");
        text(&mut tracker, now + Duration::from_millis(100), "b");
        stop(
            &mut tracker,
            now,
            json!({"output_tokens":8,"thinking_tokens":0}),
        );
        tracker.observe(
            &json!({"type":"assistant","message":{"id":"msg",
            "stop_reason":"max_tokens","content":[{"type":"text","text":"ab"}],
            "usage":{"output_tokens":8,"thinking_tokens":0}}}),
            now,
        );
        assert_eq!(result(&mut tracker, now)["generationReason"], "ambiguous");
    }

    #[test]
    fn separate_request_uses_only_its_own_tokens_and_text_window() {
        let now = Instant::now();
        let mut tracker = ClaudeThroughput::default();
        start(&mut tracker, now, "first");
        text(&mut tracker, now, "a");
        text(&mut tracker, now + Duration::from_millis(100), "b");
        stop(
            &mut tracker,
            now,
            json!({"output_tokens":40,"thinking_tokens":0}),
        );
        start(&mut tracker, now + Duration::from_secs(2), "second");
        text(&mut tracker, now + Duration::from_secs(2), "c");
        text(&mut tracker, now + Duration::from_millis(2250), "d");
        stop(
            &mut tracker,
            now + Duration::from_secs(3),
            json!({"output_tokens":5,"thinking_tokens":0}),
        );
        let snapshot = result(&mut tracker, now + Duration::from_secs(4));
        assert_eq!(
            snapshot["generation"],
            json!({"outputTokens":5,"elapsedMs":250})
        );
        assert_eq!(snapshot["outputTokens"], 120);
    }

    #[test]
    fn no_stop_non_streaming_and_retry_cannot_report_generation() {
        let now = Instant::now();
        let mut tracker = ClaudeThroughput::default();
        start(&mut tracker, now, "msg");
        text(&mut tracker, now, "a");
        text(&mut tracker, now + Duration::from_millis(100), "b");
        assert_eq!(
            result(&mut tracker, now)["generationReason"],
            "insufficient_timing"
        );
        tracker.observe(&json!({"type":"assistant","message":{"id":"non_streaming",
            "content":[{"type":"text","text":"ab"}],"usage":{"output_tokens":8,"thinking_tokens":0}}}), now);
        assert_eq!(
            result(&mut tracker, now)["generationReason"],
            "non_streaming"
        );
    }

    #[test]
    fn live_emissions_are_rate_limited_but_result_always_flushes() {
        let now = Instant::now();
        let mut tracker = ClaudeThroughput::default();
        start(&mut tracker, now, "msg");
        for millis in 1..1000 {
            assert!(tracker
                .observe(
                    &frame(json!({"type":"ping"})),
                    now + Duration::from_millis(millis)
                )
                .is_none());
        }
        let snapshot = tracker
            .observe(&frame(json!({"type":"ping"})), now + Duration::from_secs(1))
            .unwrap();
        assert_eq!(snapshot["status"], "running");
        assert!(snapshot["outputTokens"].is_null());
        assert!(snapshot["elapsedMs"].is_null());
        assert!(tracker
            .observe(
                &frame(json!({"type":"ping"})),
                now + Duration::from_millis(1001)
            )
            .is_none());
        assert_eq!(
            result(&mut tracker, now + Duration::from_millis(1002))["status"],
            "complete"
        );
    }
}

struct Message {
    id: String,
    stopped: bool,
    output_tokens: Option<u64>,
    final_usage: bool,
    complete: bool,
    no_hidden_thinking: bool,
    first_text: Option<Instant>,
    last_text: Option<Instant>,
    chunks: u64,
    block: Option<(u64, bool)>,
}

impl Message {
    fn new(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            stopped: false,
            output_tokens: None,
            final_usage: false,
            complete: false,
            no_hidden_thinking: false,
            first_text: None,
            last_text: None,
            chunks: 0,
            block: None,
        }
    }

    fn usage(&mut self, usage: &Value, final_usage: bool) -> bool {
        // message_delta reports cumulative output, including repeated frames.
        // Do not add message_start, message_delta or assistant snapshots.
        if let Some(tokens) = usage.get("output_tokens").and_then(Value::as_u64) {
            self.output_tokens = Some(tokens);
            self.final_usage |= final_usage;
        }
        let details = usage.get("output_tokens_details");
        let thinking_fields = [
            usage.get("thinking_tokens"),
            details.and_then(|details| details.get("thinking_tokens")),
            details.and_then(|details| details.get("reasoning_tokens")),
        ];
        let mut thinking = None;
        let mut malformed = false;
        for field in thinking_fields.into_iter().flatten() {
            if let Some(tokens) = field.as_u64() {
                thinking = Some(thinking.unwrap_or(0_u64).max(tokens));
            } else {
                malformed = true;
            }
        }
        if final_usage {
            // A start-frame zero cannot certify a later request's final usage.
            self.no_hidden_thinking = !malformed && thinking == Some(0);
        } else if let Some(tokens) = thinking {
            self.no_hidden_thinking = !malformed && tokens == 0;
        }
        thinking.is_some_and(|tokens| tokens > 0)
    }
}

impl ClaudeThroughput {
    fn begin(&mut self, now: Instant) {
        if !self.active || self.ended {
            *self = Self {
                active: true,
                last_emitted: Some(now),
                ..Self::default()
            };
        }
    }

    fn invalidate(&mut self, reason: &'static str) {
        // Preserve the most informative cause when later malformed frames arrive.
        if self.reason.is_none()
            || reason == "reasoning"
            || (reason == "tools" && self.reason != Some("reasoning"))
        {
            self.reason = Some(reason);
        }
    }

    pub(super) fn observe(&mut self, value: &Value, now: Instant) -> Option<Value> {
        if value
            .get("parent_tool_use_id")
            .is_some_and(|parent| !parent.is_null())
        {
            return None;
        }
        match value.get("type").and_then(Value::as_str) {
            Some("result") => {
                self.begin(now);
                let partial = self.interrupted
                    || value.get("is_error").and_then(Value::as_bool) == Some(true)
                    || value
                        .get("subtype")
                        .and_then(Value::as_str)
                        .is_some_and(|subtype| subtype.starts_with("error"));
                if partial {
                    self.invalidate("ambiguous");
                }
                let output = value
                    .get("usage")
                    .and_then(|usage| usage.get("output_tokens"))
                    .and_then(Value::as_u64);
                let elapsed = value.get("duration_ms").and_then(Value::as_u64);
                self.ended = true;
                self.last_emitted = Some(now);
                return Some(self.snapshot(
                    if partial { "partial" } else { "complete" },
                    output,
                    elapsed,
                ));
            }
            Some("stream_event") => {
                self.begin(now);
                if let Some(event) = value.get("event") {
                    self.stream(event, now);
                }
            }
            Some("assistant") => {
                self.begin(now);
                if let Some(message) = value.get("message") {
                    self.assistant(message);
                }
            }
            Some("system") if self.active && !self.ended => {
                if value.get("subtype").and_then(Value::as_str) == Some("api_retry") {
                    self.invalidate("ambiguous");
                }
            }
            Some("user") if self.active && !self.ended => {
                if value
                    .get("message")
                    .and_then(|message| message.get("content"))
                    .and_then(Value::as_array)
                    .is_some_and(|blocks| {
                        blocks.iter().any(|block| {
                            block.get("type").and_then(Value::as_str) == Some("tool_result")
                        })
                    })
                {
                    self.invalidate("tools");
                }
            }
            Some("control_response") if self.active && !self.ended => {
                let response = value.get("response");
                if response
                    .and_then(|r| r.get("subtype"))
                    .and_then(Value::as_str)
                    == Some("success")
                    && response
                        .and_then(|r| r.get("request_id"))
                        .and_then(Value::as_str)
                        .is_some_and(|id| id.starts_with(super::INTERRUPT_REQUEST_ID_PREFIX))
                {
                    self.interrupted = true;
                    self.invalidate("ambiguous");
                }
            }
            _ => return None,
        }
        if self.active
            && !self.ended
            && self.last_emitted.is_some_and(|previous| {
                now.saturating_duration_since(previous) >= Duration::from_secs(1)
            })
        {
            self.last_emitted = Some(now);
            Some(self.snapshot("running", None, None))
        } else {
            None
        }
    }

    fn stream(&mut self, event: &Value, now: Instant) {
        match event.get("type").and_then(Value::as_str) {
            Some("message_start") => {
                let Some(id) = event
                    .get("message")
                    .and_then(|message| message.get("id"))
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty() && id.len() <= 4096)
                else {
                    self.invalidate("ambiguous");
                    return;
                };
                if self
                    .message
                    .as_ref()
                    .is_some_and(|message| !message.stopped || message.id == id)
                {
                    self.invalidate("ambiguous");
                }
                let mut message = Message::new(id);
                if event
                    .get("message")
                    .and_then(|m| m.get("usage"))
                    .is_some_and(|usage| message.usage(usage, false))
                {
                    self.invalidate("reasoning");
                }
                self.message = Some(message);
            }
            Some("content_block_start") => {
                let kind = event
                    .get("content_block")
                    .and_then(|block| block.get("type"))
                    .and_then(Value::as_str);
                match kind {
                    Some("text") => {}
                    Some("thinking" | "redacted_thinking") => self.invalidate("reasoning"),
                    Some("tool_use" | "server_tool_use") => self.invalidate("tools"),
                    _ => self.invalidate("ambiguous"),
                }
                if let Some(message) = self.message.as_mut().filter(|m| !m.stopped) {
                    if message.block.is_some() {
                        self.invalidate("ambiguous");
                        return;
                    }
                    message.block = event
                        .get("index")
                        .and_then(Value::as_u64)
                        .map(|index| (index, kind == Some("text")));
                    if message.block.is_none()
                        || event
                            .get("content_block")
                            .and_then(|block| block.get("text"))
                            .and_then(Value::as_str)
                            .is_some_and(|text| !text.is_empty())
                    {
                        self.invalidate("ambiguous");
                    }
                } else {
                    self.invalidate("ambiguous");
                }
            }
            Some("content_block_delta") => {
                let delta = event.get("delta");
                match delta.and_then(|d| d.get("type")).and_then(Value::as_str) {
                    Some("thinking_delta" | "signature_delta") => self.invalidate("reasoning"),
                    Some("input_json_delta") => self.invalidate("tools"),
                    Some("text_delta") => {
                        if !delta
                            .and_then(|d| d.get("text"))
                            .and_then(Value::as_str)
                            .is_some_and(|text| !text.is_empty())
                        {
                            return;
                        }
                        let index = event.get("index").and_then(Value::as_u64);
                        if let Some(message) = self.message.as_mut().filter(|message| {
                            !message.stopped
                                && index.is_some_and(|index| message.block == Some((index, true)))
                        }) {
                            message.first_text.get_or_insert(now);
                            message.last_text = Some(now);
                            message.chunks = message.chunks.saturating_add(1);
                        } else {
                            self.invalidate("ambiguous");
                        }
                    }
                    _ => self.invalidate("ambiguous"),
                }
            }
            Some("content_block_stop") => {
                let index = event.get("index").and_then(Value::as_u64);
                if let Some(message) = self.message.as_mut().filter(|m| !m.stopped) {
                    if message.block.map(|block| block.0) != index || index.is_none() {
                        self.invalidate("ambiguous");
                    } else {
                        message.block = None;
                    }
                } else {
                    self.invalidate("ambiguous");
                }
            }
            Some("message_delta") => {
                if let Some(message) = self.message.as_mut().filter(|m| !m.stopped) {
                    if let Some(reason) = event
                        .get("delta")
                        .and_then(|delta| delta.get("stop_reason"))
                        .and_then(Value::as_str)
                    {
                        message.complete = reason == "end_turn";
                    }
                    if event
                        .get("usage")
                        .is_some_and(|usage| message.usage(usage, true))
                    {
                        self.invalidate("reasoning");
                    }
                } else {
                    self.invalidate("ambiguous");
                }
            }
            Some("message_stop") => {
                if let Some(message) = self.message.as_mut().filter(|m| !m.stopped) {
                    message.stopped = true;
                    if message.block.is_some() {
                        self.invalidate("ambiguous");
                    }
                } else {
                    self.invalidate("ambiguous");
                }
            }
            Some("ping") => {}
            _ => self.invalidate("ambiguous"),
        }
    }

    fn assistant(&mut self, snapshot: &Value) {
        let id = snapshot.get("id").and_then(Value::as_str);
        if let Some(message) = self
            .message
            .as_mut()
            .filter(|message| id == Some(message.id.as_str()))
        {
            if let Some(reason) = snapshot.get("stop_reason").and_then(Value::as_str) {
                message.complete = reason == "end_turn";
            }
            // Assistant snapshots can be emitted before final message_delta;
            // their output count is a placeholder, never final stream usage.
        } else {
            self.invalidate("non_streaming");
        }
        if let Some(blocks) = snapshot.get("content").and_then(Value::as_array) {
            for block in blocks {
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => {}
                    Some("thinking" | "redacted_thinking") => self.invalidate("reasoning"),
                    Some("tool_use" | "server_tool_use") => self.invalidate("tools"),
                    _ => self.invalidate("ambiguous"),
                }
            }
        } else {
            self.invalidate("ambiguous");
        }
    }

    fn generation(&self) -> (Option<Value>, Option<&'static str>) {
        if let Some(reason) = self.reason {
            return (None, Some(reason));
        }
        let Some(message) = self.message.as_ref() else {
            return (None, Some("non_streaming"));
        };
        if !message.stopped {
            return (None, Some("insufficient_timing"));
        }
        if !message.complete {
            return (None, Some("ambiguous"));
        }
        let Some(tokens) = message.output_tokens.filter(|_| message.final_usage) else {
            return (None, Some("missing_usage"));
        };
        if !message.no_hidden_thinking {
            return (None, Some("reasoning"));
        }
        let elapsed = message
            .first_text
            .zip(message.last_text)
            .map(|(first, last)| last.saturating_duration_since(first).as_millis());
        if message.chunks < 2 || tokens <= 1 || !elapsed.is_some_and(|ms| ms > 0) {
            return (None, Some("insufficient_timing"));
        }
        (
            Some(json!({ "outputTokens": tokens, "elapsedMs": elapsed })),
            None,
        )
    }

    fn snapshot(&self, status: &str, output: Option<u64>, elapsed: Option<u64>) -> Value {
        let (generation, reason) = self.generation();
        json!({
            "version": 1,
            "source": "claude",
            "status": status,
            "outputTokens": output,
            "elapsedMs": elapsed,
            "generation": generation,
            "generationReason": reason,
        })
    }
}
