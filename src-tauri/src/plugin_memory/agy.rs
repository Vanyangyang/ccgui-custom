use super::{automation::Usage, protocol::AGY_MODEL};
use crate::engine::{
    agy_vertex::memory::{self, CallFailure, Reply},
    side_call::{AgyNativeMemoryCall, SideCallError, StructuredCall},
};
use serde_json::Value;
use std::time::Duration;

pub(super) struct Call {
    transport: AgyNativeMemoryCall,
    prompt: String,
    schema: Value,
    input: String,
}

impl Call {
    pub(super) fn new(input: &Value) -> Result<Self, &'static str> {
        let (prompt, mut schema) = memory::extraction_contract(input);
        json_schema_types(&mut schema);
        let input = input.to_string();
        if input.len() > 16 * 1024 {
            return Err("request_token_limit");
        }
        Ok(Self {
            transport: AgyNativeMemoryCall::open().map_err(|_| "agy_unavailable")?,
            prompt,
            schema,
            input,
        })
    }

    pub(super) fn config_fingerprint(&self) -> String {
        self.transport.fingerprint()
    }

    pub(super) async fn generate(self) -> Result<Reply, CallFailure> {
        let reply = self.transport.run(StructuredCall {
            system_prompt: &self.prompt,
            input: &self.input,
            json_schema: &self.schema,
            model: AGY_MODEL,
            provider_id: Some(crate::config::LOCAL_PROVIDER_ID),
            effort: "medium",
            timeout: Duration::from_secs(85),
        }).await.map_err(|error| match error {
            SideCallError::Unavailable => CallFailure::Unavailable,
            SideCallError::InvalidRequest | SideCallError::BadOutput => CallFailure::Invalid,
            SideCallError::Timeout | SideCallError::Failed => CallFailure::Unknown,
        })?;
        Ok(Reply {
            text: Ok(reply.structured.to_string()),
            usage: reply.usage.as_ref().and_then(measure_usage),
        })
    }
}

fn json_schema_types(schema: &mut Value) {
    if let Some(node) = schema.as_object_mut() {
        if let Some(kind) = node.get("type").and_then(Value::as_str) {
            let kind = kind.to_ascii_lowercase();
            node.insert("type".into(), kind.into());
        }
        if let Some(properties) = node.get_mut("properties").and_then(Value::as_object_mut) {
            properties.values_mut().for_each(json_schema_types);
        }
        if let Some(items) = node.get_mut("items") {
            json_schema_types(items);
        }
    }
}

fn measure_usage(value: &Value) -> Option<Usage> {
    // Cached input is separate from uncached input in the CLI. Keep the
    // durable reservation when telemetry omits the thinking counter.
    let input = value["input_tokens"].as_u64()?;
    let candidates = value["output_tokens"].as_u64()?;
    let cached = value.get("cache_read_tokens").map(Value::as_u64).unwrap_or(Some(0))?;
    let thoughts = value["thinking_tokens"].as_u64()?;
    let prompt = input.checked_add(cached)?;
    let accounted = prompt.checked_add(candidates)?.checked_add(thoughts)?;
    let total = accounted.max(value.get("total_tokens").map(Value::as_u64).unwrap_or(Some(0))?);
    (total > 0).then_some(Usage { total, prompt, candidates, thoughts, cached })
}
