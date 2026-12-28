//! Structured semantic error candidate shared by nominal validation,
//! checked casts, and the floor intrinsic provider.
//!
//! Frozen Semantics 1.3 fixes the stable error categories and the starter
//! code registry. Floor-operation failures use category `invocation`;
//! boundary/type-contract failures use `boundary` or `invocation`
//! (`type.mismatch` / `value.cast`). The full code registry is documented in
//! [`crate::semantics`].

use std::fmt;

use serde_json::Value as JsonValue;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SemanticCategory {
    Compile,
    Setup,
    Boundary,
    Invocation,
    Protocol,
    Timeout,
    Cancelled,
}

impl SemanticCategory {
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
}

impl fmt::Display for SemanticCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl PartialEq<str> for SemanticCategory {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for SemanticCategory {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

/// Lightweight structured error candidate used by the semantics floor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticError {
    pub category: SemanticCategory,
    pub code: String,
    pub message: String,
    /// Optional structured diagnostic details. Boxed to keep `Result<_, SemanticError>` small.
    pub details: Option<Box<JsonValue>>,
}

impl SemanticError {
    pub fn new(
        category: SemanticCategory,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            category,
            code: code.into(),
            message: message.into(),
            details: None,
        }
    }

    pub fn invocation(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(SemanticCategory::Invocation, code, message)
    }

    pub fn boundary(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(SemanticCategory::Boundary, code, message)
    }

    pub fn compile(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(SemanticCategory::Compile, code, message)
    }

    pub fn with_details(mut self, details: JsonValue) -> Self {
        self.details = Some(Box::new(details));
        self
    }

    pub fn to_json(&self) -> JsonValue {
        let mut object = serde_json::Map::new();
        object.insert(
            "category".to_string(),
            JsonValue::String(self.category.as_str().to_string()),
        );
        object.insert("code".to_string(), JsonValue::String(self.code.clone()));
        object.insert(
            "message".to_string(),
            JsonValue::String(self.message.clone()),
        );
        if let Some(details) = &self.details {
            object.insert("details".to_string(), (**details).clone());
        }
        JsonValue::Object(object)
    }
}

impl fmt::Display for SemanticError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}: {}", self.category, self.code, self.message)
    }
}

impl std::error::Error for SemanticError {}
