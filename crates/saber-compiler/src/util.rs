//! Small formatting helpers matching Python diagnostics/messages.


pub use saber_wire::repr::{py_repr_json, py_repr_string};

pub fn py_repr_option(value: Option<&str>) -> String {
    match value {
        Some(text) => py_repr_string(text),
        None => "None".to_string(),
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
