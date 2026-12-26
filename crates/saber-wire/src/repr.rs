//! Python-compatible repr formatting shared by diagnostics and wire errors.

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

pub fn py_repr_json(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => "None".to_string(),
        serde_json::Value::Bool(true) => "True".to_string(),
        serde_json::Value::Bool(false) => "False".to_string(),
        serde_json::Value::Number(number) => number.to_string(),
        serde_json::Value::String(text) => py_repr_string(text),
        serde_json::Value::Array(items) => {
            let parts = items.iter().map(py_repr_json).collect::<Vec<_>>();
            format!("[{}]", parts.join(", "))
        }
        serde_json::Value::Object(entries) => {
            let parts = entries
                .iter()
                .map(|(key, value)| format!("{}: {}", py_repr_string(key), py_repr_json(value)))
                .collect::<Vec<_>>();
            format!("{{{}}}", parts.join(", "))
        }
    }
}
