//! Structured node runtime errors and the frozen error taxonomy.
//!
//! Frozen Semantics 1.3 fixes the stable error categories, the core fields of
//! the structured `Error` prelude value, and the error-pin payload rule. This
//! module is the runtime counterpart of `saber_wire::SemanticError`.

use std::collections::BTreeMap;
use std::fmt;

use saber_wire::{CanonicalValue, SemanticCategory, SemanticError};
use serde_json::{Map as JsonMap, Value as JsonValue};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeErrorKind {
    Compile,
    Setup,
    Payload,
    Invocation,
    Protocol,
    Timeout,
    Cancelled,
}

/// Stable structured error categories (Frozen Semantics 1.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorCategory {
    Compile,
    Setup,
    Boundary,
    Invocation,
    Protocol,
    Timeout,
    Cancelled,
}

impl ErrorCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Compile => "compile",
            Self::Setup => "setup",
            Self::Boundary => "boundary",
            Self::Invocation => "invocation",
            Self::Protocol => "protocol",
            Self::Timeout => "timeout",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "compile" => Some(Self::Compile),
            "setup" => Some(Self::Setup),
            "boundary" => Some(Self::Boundary),
            "invocation" => Some(Self::Invocation),
            "protocol" => Some(Self::Protocol),
            "timeout" => Some(Self::Timeout),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    pub fn from_semantic(category: SemanticCategory) -> Self {
        match category {
            SemanticCategory::Compile => Self::Compile,
            SemanticCategory::Setup => Self::Setup,
            SemanticCategory::Boundary => Self::Boundary,
            SemanticCategory::Invocation => Self::Invocation,
            SemanticCategory::Protocol => Self::Protocol,
            SemanticCategory::Timeout => Self::Timeout,
            SemanticCategory::Cancelled => Self::Cancelled,
        }
    }

    pub fn to_semantic(self) -> SemanticCategory {
        match self {
            Self::Compile => SemanticCategory::Compile,
            Self::Setup => SemanticCategory::Setup,
            Self::Boundary => SemanticCategory::Boundary,
            Self::Invocation => SemanticCategory::Invocation,
            Self::Protocol => SemanticCategory::Protocol,
            Self::Timeout => SemanticCategory::Timeout,
            Self::Cancelled => SemanticCategory::Cancelled,
        }
    }

    pub fn from_node_error_kind(kind: NodeErrorKind) -> Self {
        match kind {
            NodeErrorKind::Compile => Self::Compile,
            NodeErrorKind::Setup => Self::Setup,
            NodeErrorKind::Payload => Self::Boundary,
            NodeErrorKind::Invocation => Self::Invocation,
            NodeErrorKind::Protocol => Self::Protocol,
            NodeErrorKind::Timeout => Self::Timeout,
            NodeErrorKind::Cancelled => Self::Cancelled,
        }
    }
}

impl fmt::Display for ErrorCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl PartialEq<str> for ErrorCategory {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for ErrorCategory {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

/// Optional structured attribution `{ side, node, pin? }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorBlame {
    pub side: String,
    pub node: String,
    pub pin: Option<String>,
}

impl ErrorBlame {
    pub fn new(side: impl Into<String>, node: impl Into<String>) -> Self {
        Self {
            side: side.into(),
            node: node.into(),
            pin: None,
        }
    }

    pub fn with_pin(mut self, pin: impl Into<String>) -> Self {
        self.pin = Some(pin.into());
        self
    }

    pub fn to_canonical_value(&self) -> CanonicalValue {
        let mut map = BTreeMap::new();
        map.insert(
            "side".to_string(),
            CanonicalValue::String(self.side.clone()),
        );
        map.insert(
            "node".to_string(),
            CanonicalValue::String(self.node.clone()),
        );
        if let Some(pin) = &self.pin {
            map.insert("pin".to_string(), CanonicalValue::String(pin.clone()));
        }
        CanonicalValue::Map(map)
    }

    pub fn to_json(&self) -> JsonValue {
        let mut object = JsonMap::new();
        object.insert("side".to_string(), JsonValue::String(self.side.clone()));
        object.insert("node".to_string(), JsonValue::String(self.node.clone()));
        if let Some(pin) = &self.pin {
            object.insert("pin".to_string(), JsonValue::String(pin.clone()));
        }
        JsonValue::Object(object)
    }
}

/// Structured runtime error record matching the frozen `Error` prelude shape.
#[derive(Debug, Clone, PartialEq)]
pub struct StructuredError {
    pub category: ErrorCategory,
    pub code: String,
    pub message: String,
    pub blame: Option<ErrorBlame>,
    pub details: Option<JsonValue>,
    pub trace: Option<String>,
    pub stack: Option<String>,
}

impl StructuredError {
    pub fn new(
        category: ErrorCategory,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            category,
            code: code.into(),
            message: message.into(),
            blame: None,
            details: None,
            trace: None,
            stack: None,
        }
    }

    pub fn compile(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(ErrorCategory::Compile, code, message)
    }

    pub fn setup(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(ErrorCategory::Setup, code, message)
    }

    pub fn boundary(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(ErrorCategory::Boundary, code, message)
    }

    pub fn invocation(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(ErrorCategory::Invocation, code, message)
    }

    pub fn protocol(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(ErrorCategory::Protocol, code, message)
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self::new(ErrorCategory::Timeout, "timeout", message)
    }

    pub fn cancelled(message: impl Into<String>) -> Self {
        Self::new(ErrorCategory::Cancelled, "cancelled", message)
    }

    pub fn with_blame(mut self, blame: ErrorBlame) -> Self {
        self.blame = Some(blame);
        self
    }

    pub fn with_optional_blame(mut self, blame: Option<ErrorBlame>) -> Self {
        self.blame = blame;
        self
    }

    pub fn with_details(mut self, details: JsonValue) -> Self {
        self.details = Some(details);
        self
    }

    pub fn with_optional_details(mut self, details: Option<JsonValue>) -> Self {
        self.details = details;
        self
    }

    pub fn with_trace(mut self, trace: impl Into<String>) -> Self {
        self.trace = Some(trace.into());
        self
    }

    pub fn with_stack(mut self, stack: impl Into<String>) -> Self {
        self.stack = Some(stack.into());
        self
    }

    pub fn with_optional_stack(mut self, stack: Option<String>) -> Self {
        self.stack = stack.filter(|value| !value.is_empty());
        self
    }

    /// Convert a wire/semantics error into the runtime structured error model.
    pub fn from_semantic(error: &SemanticError) -> Self {
        let mut structured = Self::new(
            ErrorCategory::from_semantic(error.category),
            error.code.clone(),
            error.message.clone(),
        );
        if let Some(details) = &error.details {
            structured.details = Some((**details).clone());
        }
        structured
    }

    pub fn from_semantic_with_blame(error: &SemanticError, blame: ErrorBlame) -> Self {
        Self::from_semantic(error).with_blame(blame)
    }

    /// Canonical `Error` prelude value projection (record/map with required
    /// `category`, `code`, `message`, and optional `blame`, `details`, `trace`,
    /// `stack`). Matches the wire-validation shape in `saber-wire/src/nominal.rs`.
    pub fn to_canonical_value(&self) -> CanonicalValue {
        let mut map = BTreeMap::new();
        map.insert(
            "category".to_string(),
            CanonicalValue::String(self.category.as_str().to_string()),
        );
        map.insert(
            "code".to_string(),
            CanonicalValue::String(self.code.clone()),
        );
        map.insert(
            "message".to_string(),
            CanonicalValue::String(self.message.clone()),
        );
        if let Some(blame) = &self.blame {
            map.insert("blame".to_string(), blame.to_canonical_value());
        }
        if let Some(details) = &self.details {
            map.insert("details".to_string(), json_to_canonical(details));
        }
        if let Some(trace) = &self.trace {
            map.insert("trace".to_string(), CanonicalValue::String(trace.clone()));
        }
        if let Some(stack) = &self.stack {
            map.insert("stack".to_string(), CanonicalValue::String(stack.clone()));
        }
        CanonicalValue::Map(map)
    }

    /// JSON projection used by CLI failure reports.
    pub fn to_json(&self) -> JsonValue {
        let mut object = JsonMap::new();
        object.insert(
            "category".to_string(),
            JsonValue::String(self.category.as_str().to_string()),
        );
        object.insert("code".to_string(), JsonValue::String(self.code.clone()));
        object.insert(
            "message".to_string(),
            JsonValue::String(self.message.clone()),
        );
        if let Some(blame) = &self.blame {
            object.insert("blame".to_string(), blame.to_json());
        }
        if let Some(details) = &self.details {
            object.insert("details".to_string(), details.clone());
        }
        if let Some(trace) = &self.trace {
            object.insert("trace".to_string(), JsonValue::String(trace.clone()));
        }
        if let Some(stack) = &self.stack {
            object.insert("stack".to_string(), JsonValue::String(stack.clone()));
        }
        JsonValue::Object(object)
    }

    pub fn is_catchable_at_error_pin(&self) -> bool {
        !matches!(
            self.category,
            ErrorCategory::Timeout | ErrorCategory::Cancelled
        )
    }
}

/// Convert an arbitrary JSON value into a canonical value suitable for the
/// `details` field of a structured `Error` record.
pub fn json_to_canonical(value: &JsonValue) -> CanonicalValue {
    match value {
        JsonValue::Null => CanonicalValue::Null,
        JsonValue::Bool(value) => CanonicalValue::Bool(*value),
        JsonValue::Number(number) => {
            if let Some(value) = number.as_i64() {
                CanonicalValue::Int(value)
            } else if let Some(value) = number.as_u64() {
                if let Ok(value) = i64::try_from(value) {
                    CanonicalValue::Int(value)
                } else {
                    CanonicalValue::Float(value as f64)
                }
            } else {
                CanonicalValue::Float(number.as_f64().unwrap_or(0.0))
            }
        }
        JsonValue::String(value) => CanonicalValue::String(value.clone()),
        JsonValue::Array(items) => {
            CanonicalValue::List(items.iter().map(json_to_canonical).collect())
        }
        JsonValue::Object(entries) => CanonicalValue::Map(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), json_to_canonical(value)))
                .collect(),
        ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeRuntimeError {
    pub kind: NodeErrorKind,
    pub error_type: String,
    pub message: String,
    pub original_message: Option<String>,
    pub stack: Option<String>,
    pub node_name: Option<String>,
    pub language: Option<String>,
    /// Optional explicit stable error code from the worker boundary.
    pub code: Option<String>,
    /// Optional blamed pin name from the worker boundary.
    pub pin: Option<String>,
}

impl NodeRuntimeError {
    fn base(
        kind: NodeErrorKind,
        error_type: impl Into<String>,
        message: impl Into<String>,
        original_message: Option<String>,
        stack: Option<String>,
        node_name: Option<String>,
        language: Option<String>,
    ) -> Self {
        Self {
            kind,
            error_type: error_type.into(),
            message: message.into(),
            original_message,
            stack,
            node_name,
            language,
            code: None,
            pin: None,
        }
    }

    pub fn compile(
        message: impl Into<String>,
        node_name: Option<String>,
        language: Option<String>,
    ) -> Self {
        Self::base(
            NodeErrorKind::Compile,
            "NodeCompileError",
            message,
            None,
            None,
            node_name,
            language,
        )
    }

    pub fn setup(
        message: impl Into<String>,
        node_name: Option<String>,
        language: Option<String>,
    ) -> Self {
        Self::base(
            NodeErrorKind::Setup,
            "NodeSetupError",
            message,
            None,
            None,
            node_name,
            language,
        )
    }

    pub fn protocol(
        message: impl Into<String>,
        node_name: Option<String>,
        language: Option<String>,
    ) -> Self {
        Self::base(
            NodeErrorKind::Protocol,
            "WorkerProtocolError",
            message,
            None,
            None,
            node_name,
            language,
        )
    }

    pub fn payload(
        error_type: impl Into<String>,
        message: impl Into<String>,
        node_name: Option<String>,
        language: Option<String>,
    ) -> Self {
        let message = message.into();
        Self::base(
            NodeErrorKind::Payload,
            error_type,
            message.clone(),
            Some(message),
            None,
            node_name,
            language,
        )
    }

    pub fn invocation(
        error_type: impl Into<String>,
        message: impl Into<String>,
        stack: Option<String>,
        node_name: Option<String>,
        language: Option<String>,
    ) -> Self {
        let error_type = error_type.into();
        let detail = message.into();
        let full = format!("{error_type}: {detail}");
        Self::base(
            NodeErrorKind::Invocation,
            error_type,
            full,
            Some(detail),
            Some(stack.unwrap_or_default()),
            node_name,
            language,
        )
    }

    pub fn timeout(
        message: impl Into<String>,
        node_name: Option<String>,
        language: Option<String>,
    ) -> Self {
        Self::base(
            NodeErrorKind::Timeout,
            "TimeoutError",
            message,
            None,
            None,
            node_name,
            language,
        )
    }

    pub fn cancelled(
        message: impl Into<String>,
        node_name: Option<String>,
        language: Option<String>,
    ) -> Self {
        Self::base(
            NodeErrorKind::Cancelled,
            "CancelledError",
            message,
            None,
            None,
            node_name,
            language,
        )
    }

    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }

    pub fn with_pin(mut self, pin: Option<String>) -> Self {
        if pin.is_some() {
            self.pin = pin;
        }
        self
    }

    pub fn with_language_if_missing(mut self, language: &str) -> Self {
        if self.language.is_none() {
            self.language = Some(language.to_string());
        }
        self
    }

    pub fn category(&self) -> ErrorCategory {
        ErrorCategory::from_node_error_kind(self.kind)
    }

    pub fn stable_code(&self) -> String {
        if let Some(code) = &self.code {
            return code.clone();
        }
        match self.kind {
            NodeErrorKind::Compile => "node.compile".to_string(),
            NodeErrorKind::Setup => "worker.setup".to_string(),
            NodeErrorKind::Payload => "type.mismatch".to_string(),
            NodeErrorKind::Invocation => {
                if self.error_type == "panic" {
                    "node.panic".to_string()
                } else {
                    "node.exception".to_string()
                }
            }
            NodeErrorKind::Protocol => "protocol.error".to_string(),
            NodeErrorKind::Timeout => "timeout".to_string(),
            NodeErrorKind::Cancelled => "cancelled".to_string(),
        }
    }

    /// Convert this worker error into the structured runtime error record.
    pub fn to_structured_error(
        &self,
        node_id: Option<&str>,
        node_name: Option<&str>,
        side: &str,
    ) -> StructuredError {
        let code = self.stable_code();
        let mut structured =
            StructuredError::new(self.category(), code.clone(), self.message.clone());
        let node = node_id
            .map(str::to_string)
            .or_else(|| self.node_name.clone())
            .or_else(|| node_name.map(str::to_string));
        if let Some(node) = node {
            let mut blame = ErrorBlame::new(side, node);
            if let Some(pin) = &self.pin {
                blame = blame.with_pin(pin.clone());
            }
            structured.blame = Some(blame);
        }
        if let Some(stack) = &self.stack {
            if !stack.is_empty() {
                structured.stack = Some(stack.clone());
            }
        }
        structured
    }
}

impl fmt::Display for NodeRuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for NodeRuntimeError {}
