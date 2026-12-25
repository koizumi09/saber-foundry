//! Small formatting helpers matching Python diagnostics/messages.

use serde_json::Value;

pub fn py_repr_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len() + 2);
    escaped.push('\'');
    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '\'' => escaped.push_str("\\'"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            other => escaped.push(other),
        }
    }
    escaped.push('\'');
    escaped
}

pub fn py_repr_option(value: Option<&str>) -> String {
    match value {
        Some(text) => py_repr_string(text),
        None => "None".to_string(),
    }
}

pub fn py_repr_json(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => py_repr_string(text),
        Value::Array(items) => {
            let parts = items.iter().map(py_repr_json).collect::<Vec<_>>();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(entries) => {
            let parts = entries
                .iter()
                .map(|(key, value)| format!("{}: {}", py_repr_string(key), py_repr_json(value)))
                .collect::<Vec<_>>();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

pub fn format_diagnostics(diagnostics: &[crate::Diagnostic]) -> String {
    diagnostics
        .iter()
        .map(|diagnostic| {
            let location = match &diagnostic.element_id {
                Some(id) => format!(" [{id}]"),
                None => String::new(),
            };
            format!("{}{}: {}", diagnostic.code, location, diagnostic.message)
        })
        .collect::<Vec<_>>()
        .join("; ")
}
