//! Sequenced event envelopes and replay batches shared by task workers, their
//! archives and the desktop host.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub stream_id: String,
    pub seq: u64,
    pub name: String,
    pub payload: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReplayBatch {
    pub stream_id: String,
    pub through: u64,
    pub events: Vec<EventEnvelope>,
}
