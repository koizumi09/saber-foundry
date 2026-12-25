//! Structured node runtime errors.

use std::fmt;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeRuntimeError {
    pub kind: NodeErrorKind,
    pub error_type: String,
    pub message: String,
    pub original_message: Option<String>,
    pub stack: Option<String>,
    pub node_name: Option<String>,
    pub language: Option<String>,
}

impl NodeRuntimeError {
    pub fn compile(
        message: impl Into<String>,
        node_name: Option<String>,
        language: Option<String>,
    ) -> Self {
        Self {
            kind: NodeErrorKind::Compile,
            error_type: "NodeCompileError".to_string(),
            message: message.into(),
            original_message: None,
            stack: None,
            node_name,
            language,
        }
    }

    pub fn setup(
        message: impl Into<String>,
        node_name: Option<String>,
        language: Option<String>,
    ) -> Self {
        Self {
            kind: NodeErrorKind::Setup,
            error_type: "NodeSetupError".to_string(),
            message: message.into(),
            original_message: None,
            stack: None,
            node_name,
            language,
        }
    }

    pub fn protocol(
        message: impl Into<String>,
        node_name: Option<String>,
        language: Option<String>,
    ) -> Self {
        Self {
            kind: NodeErrorKind::Protocol,
            error_type: "WorkerProtocolError".to_string(),
            message: message.into(),
            original_message: None,
            stack: None,
            node_name,
            language,
        }
    }

    pub fn payload(
        error_type: impl Into<String>,
        message: impl Into<String>,
        node_name: Option<String>,
        language: Option<String>,
    ) -> Self {
        let message = message.into();
        Self {
            kind: NodeErrorKind::Payload,
            error_type: error_type.into(),
            message: message.clone(),
            original_message: Some(message),
            stack: None,
            node_name,
            language,
        }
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
        Self {
            kind: NodeErrorKind::Invocation,
            error_type,
            message: full,
            original_message: Some(detail),
            stack: Some(stack.unwrap_or_default()),
            node_name,
            language,
        }
    }

    pub fn timeout(
        message: impl Into<String>,
        node_name: Option<String>,
        language: Option<String>,
    ) -> Self {
        Self {
            kind: NodeErrorKind::Timeout,
            error_type: "TimeoutError".to_string(),
            message: message.into(),
            original_message: None,
            stack: None,
            node_name,
            language,
        }
    }

    pub fn cancelled(
        message: impl Into<String>,
        node_name: Option<String>,
        language: Option<String>,
    ) -> Self {
        Self {
            kind: NodeErrorKind::Cancelled,
            error_type: "CancelledError".to_string(),
            message: message.into(),
            original_message: None,
            stack: None,
            node_name,
            language,
        }
    }

    pub fn with_language_if_missing(mut self, language: &str) -> Self {
        if self.language.is_none() {
            self.language = Some(language.to_string());
        }
        self
    }
}

impl fmt::Display for NodeRuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for NodeRuntimeError {}
