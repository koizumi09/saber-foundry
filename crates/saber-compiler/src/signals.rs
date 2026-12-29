//! Typed signal interface sidecar (`.signals`) loading and validation.

use std::fs;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde_json::Value;

use saber_schema::TypeSystemIndex;
use saber_wire::{NominalRegistry, TypeSpec};

use crate::bind::resolve_nominal_aliases;
use crate::catalog::resolve_path;
use crate::util::py_repr_json;
use crate::Diagnostic;

pub const SIGNALS_SUFFIX: &str = ".signals";
pub const DEFAULT_LEGACY_OUTPUTS: &[&str] = &["payload"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalOutput {
    pub name: String,
    pub r#type: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalDef {
    pub id: String,
    pub name: String,
    pub outputs: Vec<SignalOutput>,
    pub passthrough: bool,
    pub origin: String,
}

impl SignalDef {
    pub fn key(&self) -> String {
        format!("{}::{}", self.origin, self.id)
    }
}

pub fn legacy_signal_def(name: &str, origin: &str, signal_id: Option<&str>) -> SignalDef {
    SignalDef {
        id: signal_id.unwrap_or(name).to_string(),
        name: name.to_string(),
        outputs: vec![SignalOutput {
            name: "payload".to_string(),
            r#type: "Value".to_string(),
        }],
        passthrough: false,
        origin: origin.to_string(),
    }
}

pub fn signals_path_for(graph_path: &Path) -> PathBuf {
    let mut path = graph_path.to_path_buf();
    path.set_extension("signals");
    path
}

fn diagnostic(code: &str, message: String) -> Diagnostic {
    Diagnostic::error(code, message)
}

fn type_contains_error(spec: &TypeSpec) -> bool {
    match spec {
        TypeSpec::Nominal { name, args } => name == "Error" || args.iter().any(type_contains_error),
        TypeSpec::List(item) | TypeSpec::Map(item) | TypeSpec::Queue(item) => {
            type_contains_error(item)
        }
        _ => false,
    }
}

/// Load `<graph>.signals` declarations. Missing file means no declarations.
pub fn load_graph_signals(graph_path: &Path) -> (IndexMap<String, SignalDef>, Vec<Diagnostic>) {
    let directory = graph_path.parent().unwrap_or(Path::new("."));
    let registry = crate::catalog::directory_catalog_types(directory);
    load_graph_signals_with_types(graph_path, &registry)
}

/// Load `<graph>.signals` with a catalog nominal registry available for
/// validating nominal output types.
pub fn load_graph_signals_with_types(
    graph_path: &Path,
    registry: &NominalRegistry,
) -> (IndexMap<String, SignalDef>, Vec<Diagnostic>) {
    let path = signals_path_for(graph_path);
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    if !path.is_file() {
        return (IndexMap::new(), diagnostics);
    }
    let origin = resolve_path(&path).to_string_lossy().to_string();
    let raw: Value = match fs::read_to_string(&path)
        .map_err(|exc| exc.to_string())
        .and_then(|text| serde_json::from_str(&text).map_err(|exc| exc.to_string()))
    {
        Ok(value) => value,
        Err(exc) => {
            diagnostics.push(diagnostic(
                "signals-invalid",
                format!(
                    "{}: invalid signal declarations JSON: {exc}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ),
            ));
            return (IndexMap::new(), diagnostics);
        }
    };
    let Some(root) = raw.as_object() else {
        diagnostics.push(diagnostic(
            "signals-invalid",
            format!(
                "{}: root must be a JSON object",
                path.file_name().unwrap_or_default().to_string_lossy()
            ),
        ));
        return (IndexMap::new(), diagnostics);
    };
    let file_label = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    let version = root.get("version").cloned().unwrap_or(Value::from(1));
    if version != 1 {
        diagnostics.push(diagnostic(
            "signals-version",
            format!(
                "{file_label}: unsupported signals version {}",
                py_repr_json(&version)
            ),
        ));
    }
    let empty_signals = Value::Array(Vec::new());
    let raw_signals = match root.get("signals") {
        None => &empty_signals,
        Some(value) => value,
    };
    let Some(entries) = raw_signals.as_array() else {
        diagnostics.push(diagnostic(
            "signals-invalid",
            format!("{file_label}: 'signals' must be an array"),
        ));
        return (IndexMap::new(), diagnostics);
    };
    let mut signals: IndexMap<String, SignalDef> = IndexMap::new();
    let mut seen_names: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (index, entry) in entries.iter().enumerate() {
        let Some(entry_obj) = entry.as_object() else {
            diagnostics.push(diagnostic(
                "signals-invalid",
                format!("{file_label}: signals[{index}] must be an object"),
            ));
            continue;
        };
        let raw_id = entry_obj.get("id");
        let raw_name = entry_obj.get("name");
        let Some(signal_id) = raw_id
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
        else {
            diagnostics.push(diagnostic(
                "signals-invalid",
                format!("{file_label}: signals[{index}].id must be a non-empty string"),
            ));
            continue;
        };
        let Some(name) = raw_name
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
        else {
            diagnostics.push(diagnostic(
                "signals-invalid",
                format!("{file_label}: signal '{signal_id}' needs a non-empty name"),
            ));
            continue;
        };
        let signal_id = signal_id.trim().to_string();
        let name = name.trim().to_string();
        if signals.contains_key(&signal_id) || seen_names.contains(&name) {
            diagnostics.push(diagnostic(
                "signals-duplicate",
                format!("{file_label}: duplicate signal id '{signal_id}' or name '{name}'"),
            ));
            continue;
        }
        let passthrough = match entry_obj.get("passthrough") {
            None => false,
            Some(Value::Bool(value)) => *value,
            Some(_) => {
                diagnostics.push(diagnostic(
                    "signals-passthrough",
                    format!("{file_label}: signal '{name}' passthrough must be a boolean"),
                ));
                false
            }
        };
        let mut outputs: Vec<SignalOutput> = Vec::new();
        match entry_obj.get("outputs") {
            None | Some(Value::Null) => outputs.push(SignalOutput {
                name: "payload".to_string(),
                r#type: "Value".to_string(),
            }),
            Some(Value::Array(raw_outputs)) => {
                let mut seen_output_names: std::collections::HashSet<String> =
                    std::collections::HashSet::new();
                for (output_index, raw_output) in raw_outputs.iter().enumerate() {
                    let Some(output_obj) = raw_output.as_object() else {
                        diagnostics.push(diagnostic(
                            "signals-invalid",
                            format!(
                                "{file_label}: signal '{name}' outputs[{output_index}] must be an object"
                            ),
                        ));
                        continue;
                    };
                    let output_name = match output_obj.get("name").and_then(Value::as_str) {
                        Some(text) if !text.trim().is_empty() => text.trim().to_string(),
                        _ => {
                            diagnostics.push(diagnostic(
                                "signals-output",
                                format!(
                                    "{file_label}: signal '{name}' outputs[{output_index}] needs a non-empty name"
                                ),
                            ));
                            continue;
                        }
                    };
                    let output_type = match output_obj.get("type").and_then(Value::as_str) {
                        Some(text) if !text.trim().is_empty() => text.trim().to_string(),
                        _ => {
                            diagnostics.push(diagnostic(
                                "signals-output",
                                format!(
                                    "{file_label}: signal '{name}' output '{output_name}' needs a type"
                                ),
                            ));
                            continue;
                        }
                    };
                    if seen_output_names.contains(&output_name) {
                        diagnostics.push(diagnostic(
                            "signals-output",
                            format!(
                                "{file_label}: signal '{name}' duplicates output name '{output_name}'"
                            ),
                        ));
                        continue;
                    }
                    let schema = TypeSystemIndex::shared();
                    let type_context = registry.type_context();
                    match TypeSpec::parse_in_context(&output_type, schema, &type_context) {
                        Ok(parsed) if parsed.contains_dynamic() => {
                            diagnostics.push(diagnostic(
                                "signals-output",
                                format!(
                                    "{file_label}: signal '{name}' output '{output_name}': the 'dynamic' pin type is only allowed on non-abstract Python script node pins"
                                ),
                            ));
                            continue;
                        }
                        Ok(parsed) => {
                            let resolved = resolve_nominal_aliases(&parsed, registry);
                            if resolved.is_resource() || resolved.contains_resource() {
                                diagnostics.push(diagnostic(
                                    "signals-output",
                                    format!(
                                        "{file_label}: signal '{name}' output '{output_name}': resource type '{}' is not allowed as a signal data output",
                                        output_type
                                    ),
                                ));
                                continue;
                            }
                            if type_contains_error(&resolved) {
                                diagnostics.push(diagnostic(
                                    "signals-output",
                                    format!(
                                        "{file_label}: signal '{name}' output '{output_name}': structured Error type is not allowed as a signal data output"
                                    ),
                                ));
                                continue;
                            }
                        }
                        Err(exc) => {
                            diagnostics.push(diagnostic(
                                "signals-output",
                                format!(
                                    "{file_label}: signal '{name}' output '{output_name}': {}",
                                    exc.message
                                ),
                            ));
                            continue;
                        }
                    }
                    seen_output_names.insert(output_name.clone());
                    outputs.push(SignalOutput {
                        name: output_name,
                        r#type: output_type,
                    });
                }
            }
            Some(_) => {
                diagnostics.push(diagnostic(
                    "signals-invalid",
                    format!("{file_label}: signal '{name}' outputs must be an array"),
                ));
                continue;
            }
        }
        seen_names.insert(name.clone());
        let signal_def = SignalDef {
            id: signal_id.clone(),
            name,
            outputs,
            passthrough,
            origin: origin.clone(),
        };
        signals.insert(signal_id, signal_def);
    }
    (signals, diagnostics)
}

/// Merge local signal declarations over inherited passthrough declarations.
pub fn merge_signal_scope(
    inherited: &IndexMap<String, SignalDef>,
    local: &IndexMap<String, SignalDef>,
) -> (IndexMap<String, SignalDef>, Vec<Diagnostic>) {
    let mut effective = inherited.clone();
    let mut diagnostics = Vec::new();
    for (signal_id, signal_def) in local {
        let shadowed: Vec<String> = effective
            .iter()
            .filter(|(other_id, other)| *other_id == signal_id || other.name == signal_def.name)
            .map(|(other_id, _)| other_id.clone())
            .collect();
        for other_id in shadowed {
            if let Some(other) = effective.get(&other_id).cloned() {
                diagnostics.push(Diagnostic::warning(
                    "signal-shadowed",
                    format!(
                        "local signal '{}' ({}) shadows inherited passthrough signal '{}' ({})",
                        signal_def.name, signal_def.id, other.name, other.id
                    ),
                ));
            }
            effective.shift_remove(&other_id);
        }
        effective.insert(signal_id.clone(), signal_def.clone());
    }
    (effective, diagnostics)
}

pub fn passthrough_signals(signals: &IndexMap<String, SignalDef>) -> IndexMap<String, SignalDef> {
    signals
        .iter()
        .filter(|(_, signal)| signal.passthrough)
        .map(|(key, signal)| (key.clone(), signal.clone()))
        .collect()
}
