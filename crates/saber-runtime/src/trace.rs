//! Execution records, trace events, and runtime warnings.

use std::sync::Arc;

use saber_wire::CanonicalValue;
use serde_json::{Map, Value as JsonValue};

use crate::value::RuntimeValue;

#[derive(Debug, Clone, PartialEq)]
pub struct ExecutionRecord {
    pub sequence: u64,
    pub node_id: String,
    pub node_name: String,
    pub context: String,
    pub duration_ms: f64,
    pub inputs: Vec<JsonValue>,
    pub outputs: Vec<JsonValue>,
    pub error: Option<String>,
    pub abstract_node: bool,
}

impl ExecutionRecord {
    pub fn to_json(&self) -> JsonValue {
        let mut obj = Map::new();
        obj.insert("sequence".to_string(), JsonValue::from(self.sequence));
        obj.insert("nodeId".to_string(), JsonValue::from(self.node_id.clone()));
        obj.insert(
            "nodeName".to_string(),
            JsonValue::from(self.node_name.clone()),
        );
        obj.insert("context".to_string(), JsonValue::from(self.context.clone()));
        obj.insert(
            "durationMs".to_string(),
            JsonValue::from(round3(self.duration_ms)),
        );
        obj.insert(
            "inputs".to_string(),
            JsonValue::Array(self.inputs.clone()),
        );
        obj.insert(
            "outputs".to_string(),
            JsonValue::Array(self.outputs.clone()),
        );
        obj.insert(
            "error".to_string(),
            self.error
                .clone()
                .map(JsonValue::String)
                .unwrap_or(JsonValue::Null),
        );
        if self.abstract_node {
            obj.insert("abstract".to_string(), JsonValue::Bool(true));
        }
        JsonValue::Object(obj)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExecutionTraceEvent {
    pub sequence: u64,
    pub kind: String,
    pub elapsed_ms: f64,
    pub node_id: Option<String>,
    pub node_name: Option<String>,
    pub context: Option<String>,
    pub duration_ms: Option<f64>,
    pub inputs: Vec<JsonValue>,
    pub outputs: Vec<JsonValue>,
    pub error: Option<String>,
    pub details: Map<String, JsonValue>,
}

impl ExecutionTraceEvent {
    pub fn to_json(&self) -> JsonValue {
        let mut obj = Map::new();
        obj.insert("sequence".to_string(), JsonValue::from(self.sequence));
        obj.insert("kind".to_string(), JsonValue::from(self.kind.clone()));
        obj.insert(
            "elapsedMs".to_string(),
            JsonValue::from(round3(self.elapsed_ms)),
        );
        obj.insert(
            "nodeId".to_string(),
            self.node_id
                .clone()
                .map(JsonValue::String)
                .unwrap_or(JsonValue::Null),
        );
        obj.insert(
            "nodeName".to_string(),
            self.node_name
                .clone()
                .map(JsonValue::String)
                .unwrap_or(JsonValue::Null),
        );
        obj.insert(
            "context".to_string(),
            self.context
                .clone()
                .map(JsonValue::String)
                .unwrap_or(JsonValue::Null),
        );
        obj.insert(
            "durationMs".to_string(),
            self.duration_ms
                .map(|value| JsonValue::from(round3(value)))
                .unwrap_or(JsonValue::Null),
        );
        obj.insert(
            "inputs".to_string(),
            JsonValue::Array(self.inputs.clone()),
        );
        obj.insert(
            "outputs".to_string(),
            JsonValue::Array(self.outputs.clone()),
        );
        obj.insert(
            "error".to_string(),
            self.error
                .clone()
                .map(JsonValue::String)
                .unwrap_or(JsonValue::Null),
        );
        obj.insert(
            "details".to_string(),
            JsonValue::Object(self.details.clone()),
        );
        JsonValue::Object(obj)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeWarning {
    pub code: String,
    pub message: String,
    pub details: Map<String, JsonValue>,
    pub abstract_node: bool,
}

impl RuntimeWarning {
    pub fn to_json(&self) -> JsonValue {
        let mut obj = Map::new();
        obj.insert("code".to_string(), JsonValue::from(self.code.clone()));
        obj.insert("message".to_string(), JsonValue::from(self.message.clone()));
        obj.insert(
            "details".to_string(),
            JsonValue::Object(self.details.clone()),
        );
        if self.abstract_node {
            obj.insert("abstract".to_string(), JsonValue::Bool(true));
        }
        JsonValue::Object(obj)
    }
}

pub type TraceCallback = Arc<dyn Fn(&ExecutionTraceEvent) + Send + Sync>;

pub(crate) struct TraceSession {
    callback: Option<TraceCallback>,
    record_sequence: u64,
    event_sequence: u64,
    started: std::time::Instant,
}

impl TraceSession {
    pub(crate) fn new(callback: Option<TraceCallback>) -> Self {
        Self {
            callback,
            record_sequence: 0,
            event_sequence: 0,
            started: std::time::Instant::now(),
        }
    }

    pub(crate) fn next_record_sequence(&mut self) -> u64 {
        self.record_sequence += 1;
        self.record_sequence
    }

    pub(crate) fn elapsed_ms(&self) -> f64 {
        self.started.elapsed().as_secs_f64() * 1000.0
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn emit(
        &mut self,
        kind: &str,
        context: &str,
        node_id: Option<&str>,
        node_name: Option<&str>,
        duration_ms: Option<f64>,
        inputs: Vec<JsonValue>,
        outputs: Vec<JsonValue>,
        error: Option<String>,
        details: Map<String, JsonValue>,
    ) {
        let Some(callback) = self.callback.clone() else {
            return;
        };
        self.event_sequence += 1;
        let event = ExecutionTraceEvent {
            sequence: self.event_sequence,
            kind: kind.to_string(),
            elapsed_ms: self.elapsed_ms().max(0.0),
            node_id: node_id.map(str::to_string),
            node_name: node_name.map(str::to_string),
            context: Some(context.to_string()),
            duration_ms,
            inputs,
            outputs,
            error,
            details,
        };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(&event)));
    }
}

pub(crate) fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

pub(crate) fn details_from(pairs: Vec<(&str, JsonValue)>) -> Map<String, JsonValue> {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    map
}

/// Convert a canonical value to its CLI/JSON representation. Bytes use UTF-8
/// replacement decoding like the Python reference CLI's `_json_default`.
pub fn canonical_to_json(value: &CanonicalValue) -> JsonValue {
    match value {
        CanonicalValue::Null => JsonValue::Null,
        CanonicalValue::Bool(value) => JsonValue::Bool(*value),
        CanonicalValue::Int(value) => JsonValue::from(*value),
        CanonicalValue::Float(value) => JsonValue::from(*value),
        CanonicalValue::String(value) => JsonValue::String(value.clone()),
        CanonicalValue::Bytes(bytes) => {
            JsonValue::String(String::from_utf8_lossy(bytes).to_string())
        }
        CanonicalValue::List(items) => {
            JsonValue::Array(items.iter().map(canonical_to_json).collect())
        }
        CanonicalValue::Map(entries) => {
            let mut obj = Map::new();
            for (key, value) in entries {
                obj.insert(key.clone(), canonical_to_json(value));
            }
            JsonValue::Object(obj)
        }
    }
}

pub fn runtime_value_to_json(value: &RuntimeValue) -> JsonValue {
    match value {
        RuntimeValue::Canonical(value) => canonical_to_json(value),
        RuntimeValue::Queue(queue) => JsonValue::String(format!("<queue:{}>", queue.name)),
        RuntimeValue::Job(job) => JsonValue::String(format!("<job:{job}>")),
        RuntimeValue::CallableRef { target_id, .. } => {
            JsonValue::String(format!("<callable:{target_id}>"))
        }
        RuntimeValue::QueuedCallable(id) => JsonValue::String(format!("<callable:{id}>")),
    }
}
