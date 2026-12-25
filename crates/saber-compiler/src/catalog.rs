//! Loading and validation of `.saber` node catalogs.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use indexmap::IndexMap;
use serde_json::Value;

use saber_schema::TypeSystemIndex;
use saber_wire::{coerce_json_value, parse_type, CanonicalValue};

use crate::python_tool::top_level_functions;

pub const SABER_FILE: &str = ".saber";

const RESERVED_NODE_NAMES: &[&str] = &[
    "start",
    "branch",
    "return",
    "literal",
    "fork",
    "join",
    "sequence",
    "emit",
    "listen",
    "var",
    "queue_add",
    "queue_pop",
    "queue_close",
    "queue_wait",
    "activation",
    "callable_runner",
    "await",
    "break_tuple",
];

const SCRIPT_REQUIRED_FIELDS: &[&str] = &[
    "language",
    "languageVersion",
    "script",
    "exec",
    "inputs",
    "outputs",
];
const SCRIPT_ALLOWED_FIELDS: &[&str] = &[
    "language",
    "languageVersion",
    "script",
    "exec",
    "inputs",
    "outputs",
    "error",
    "kind",
    "files",
];
const GRAPH_REQUIRED_FIELDS: &[&str] = &["kind", "graph", "exec", "inputs", "outputs"];
const GRAPH_ALLOWED_FIELDS: &[&str] = &["kind", "graph", "exec", "inputs", "outputs", "error"];
const PIN_FIELDS: &[&str] = &["name", "type"];
const PIN_ALLOWED_FIELDS: &[&str] = &["name", "type", "default"];
const EXEC_FIELDS: &[&str] = &["in", "out"];
const SKIP_DIRS: &[&str] = &[".git", ".obsidian", ".venv", "venv", "__pycache__", "node_modules"];
const SUPPORTED_LANGUAGES: &[&str] = &["python", "rust"];
const RUST_KEYWORDS: &[&str] = &[
    "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn",
    "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
    "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe",
    "use", "where", "while", "async", "await", "dyn", "abstract", "become", "box", "do",
    "final", "macro", "override", "priv", "typeof", "unsized", "virtual", "yield", "try",
    "union", "gen",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogError {
    pub message: String,
}

impl CatalogError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CatalogError {}

fn error(path: &Path, message: impl Into<String>) -> CatalogError {
    CatalogError::new(format!("{}: {}", path.display(), message.into()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Script,
    Graph,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PinSpec {
    pub name: String,
    pub type_name: String,
    pub has_default: bool,
    pub default: Option<CanonicalValue>,
}

impl PinSpec {
    pub fn new(name: impl Into<String>, type_name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            type_name: type_name.into(),
            has_default: false,
            default: None,
        }
    }

    pub fn with_default(
        name: impl Into<String>,
        type_name: impl Into<String>,
        default: CanonicalValue,
    ) -> Self {
        Self {
            name: name.into(),
            type_name: type_name.into(),
            has_default: true,
            default: Some(default),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecSpec {
    pub inputs: usize,
    pub outputs: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NodeSpec {
    pub name: String,
    pub language: Option<String>,
    pub language_version: Option<String>,
    pub script: Option<PathBuf>,
    pub exec: ExecSpec,
    pub inputs: Vec<PinSpec>,
    pub outputs: Vec<PinSpec>,
    pub error: Option<PinSpec>,
    pub kind: NodeKind,
    pub graph: Option<PathBuf>,
    pub files: Vec<PathBuf>,
    pub catalog_dir: Option<PathBuf>,
}

impl NodeSpec {
    pub fn is_graph(&self) -> bool {
        self.kind == NodeKind::Graph
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Catalog {
    pub path: PathBuf,
    pub nodes: IndexMap<String, NodeSpec>,
}

pub fn resolve_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_default()
            .join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

fn require_object<'a>(
    value: &'a Value,
    path: &Path,
    context: &str,
) -> Result<&'a serde_json::Map<String, Value>, CatalogError> {
    value
        .as_object()
        .ok_or_else(|| error(path, format!("{context} must be an object")))
}

fn require_keys(
    value: &serde_json::Map<String, Value>,
    required: &[&str],
    allowed: &[&str],
    path: &Path,
    context: &str,
) -> Result<(), CatalogError> {
    let keys: BTreeSet<&str> = value.keys().map(String::as_str).collect();
    let required_set: BTreeSet<&str> = required.iter().copied().collect();
    let allowed_set: BTreeSet<&str> = allowed.iter().copied().collect();
    let missing: Vec<&str> = required_set.difference(&keys).copied().collect();
    if !missing.is_empty() {
        return Err(error(
            path,
            format!(
                "{context} is missing required field(s): {}",
                missing.join(", ")
            ),
        ));
    }
    let unknown: Vec<&str> = keys.difference(&allowed_set).copied().collect();
    if !unknown.is_empty() {
        return Err(error(
            path,
            format!("{context} has unknown field(s): {}", unknown.join(", ")),
        ));
    }
    Ok(())
}

fn require_string(value: &Value, path: &Path, context: &str) -> Result<String, CatalogError> {
    match value {
        Value::String(text) if !text.trim().is_empty() => Ok(text.clone()),
        _ => Err(error(
            path,
            format!("{context} must be a non-empty string"),
        )),
    }
}

fn require_count(value: &Value, path: &Path, context: &str) -> Result<usize, CatalogError> {
    let number = match value {
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                if value >= 0 {
                    Some(value as u64)
                } else {
                    None
                }
            } else {
                number.as_u64()
            }
        }
        _ => None,
    };
    match number.and_then(|value| usize::try_from(value).ok()) {
        Some(value) => Ok(value),
        None => Err(error(
            path,
            format!("{context} must be a non-negative integer"),
        )),
    }
}

fn parse_pins(
    value: &Value,
    path: &Path,
    context: &str,
    allow_defaults: bool,
) -> Result<Vec<PinSpec>, CatalogError> {
    let Some(items) = value.as_array() else {
        return Err(error(path, format!("{context} must be an array")));
    };
    let mut pins = Vec::with_capacity(items.len());
    let mut seen: HashSet<String> = HashSet::new();
    for (index, raw_pin) in items.iter().enumerate() {
        let pin_context = format!("{context}[{index}]");
        let pin_obj = require_object(raw_pin, path, &pin_context)?;
        require_keys(pin_obj, &PIN_FIELDS, &PIN_ALLOWED_FIELDS, path, &pin_context)?;
        let name = require_string(
            pin_obj
                .get("name")
                .unwrap_or(&Value::Null),
            path,
            &format!("{pin_context}.name"),
        )?;
        let type_name = require_string(
            pin_obj
                .get("type")
                .unwrap_or(&Value::Null),
            path,
            &format!("{pin_context}.type"),
        )?;
        if !seen.insert(name.clone()) {
            return Err(error(
                path,
                format!("{context} has duplicate pin name '{name}'"),
            ));
        }
        let has_default = pin_obj.contains_key("default");
        let mut default = None;
        if has_default {
            if !allow_defaults {
                return Err(error(
                    path,
                    format!("{pin_context}.default: defaults are only allowed on input pins"),
                ));
            }
            let parsed_type = parse_type(type_name.trim()).map_err(|exc| {
                error(path, format!("{pin_context}.type: {}", exc.message))
            })?;
            if parsed_type.is_resource() || parsed_type.contains_resource() {
                return Err(error(
                    path,
                    format!(
                        "{pin_context}.default: resource types cannot have default values"
                    ),
                ));
            }
            let raw_default = pin_obj.get("default").unwrap_or(&Value::Null);
            let coerced = coerce_json_value(raw_default, &parsed_type, &format!("{pin_context}.default"))
                .map_err(|exc| {
                    error(
                        path,
                        format!("{pin_context}.default: {}", exc.message),
                    )
                })?;
            default = Some(coerced);
        }
        pins.push(PinSpec {
            name,
            type_name,
            has_default,
            default,
        });
    }
    Ok(pins)
}

fn parse_exec(
    entry: &serde_json::Map<String, Value>,
    path: &Path,
    context: &str,
) -> Result<(usize, usize, ExecSpec), CatalogError> {
    let exec_context = format!("{context}.exec");
    let exec_obj = require_object(
        entry.get("exec").unwrap_or(&Value::Null),
        path,
        &exec_context,
    )?;
    require_keys(exec_obj, &EXEC_FIELDS, &EXEC_FIELDS, path, &exec_context)?;
    let exec_in = require_count(
        exec_obj.get("in").unwrap_or(&Value::Null),
        path,
        &format!("{exec_context}.in"),
    )?;
    let exec_out = require_count(
        exec_obj.get("out").unwrap_or(&Value::Null),
        path,
        &format!("{exec_context}.out"),
    )?;
    Ok((
        exec_in,
        exec_out,
        ExecSpec {
            inputs: exec_in,
            outputs: exec_out,
        },
    ))
}

fn parse_error_pin(
    entry: &serde_json::Map<String, Value>,
    path: &Path,
    context: &str,
    exec_in: usize,
    exec_out: usize,
    outputs: &[PinSpec],
) -> Result<Option<PinSpec>, CatalogError> {
    let Some(raw_error) = entry.get("error") else {
        return Ok(None);
    };
    if raw_error.is_null() {
        return Ok(None);
    }
    let error_context = format!("{context}.error");
    let error_obj = require_object(raw_error, path, &error_context)?;
    require_keys(error_obj, &PIN_FIELDS, &PIN_FIELDS, path, &error_context)?;
    let error_name = require_string(
        error_obj.get("name").unwrap_or(&Value::Null),
        path,
        &format!("{error_context}.name"),
    )?;
    let error_type = require_string(
        error_obj.get("type").unwrap_or(&Value::Null),
        path,
        &format!("{error_context}.type"),
    )?;
    if outputs.iter().any(|pin| pin.name == error_name) {
        return Err(error(
            path,
            format!(
                "{error_context}.name '{error_name}' conflicts with an output pin name"
            ),
        ));
    }
    if exec_in == 0 && exec_out == 0 {
        return Err(error(
            path,
            format!("{error_context} requires at least one normal exec pin"),
        ));
    }
    Ok(Some(PinSpec {
        name: error_name,
        type_name: error_type,
        has_default: false,
        default: None,
    }))
}

fn validate_script_pin_types(
    inputs: &[PinSpec],
    outputs: &[PinSpec],
    path: &Path,
    context: &str,
) -> Result<(), CatalogError> {
    let schema = TypeSystemIndex::shared();
    for (side, pins) in [("inputs", inputs), ("outputs", outputs)] {
        for (index, pin) in pins.iter().enumerate() {
            let type_text = pin.type_name.trim();
            if schema.is_resource(type_text) {
                return Err(error(
                    path,
                    format!(
                        "{context}.{side}[{index}].type: resource type '{type_text}' is not allowed on script nodes"
                    ),
                ));
            }
            if let Ok(parsed) = parse_type(type_text) {
                if parsed.contains_resource() {
                    return Err(error(
                        path,
                        format!(
                            "{context}.{side}[{index}].type: resource types are not allowed on script nodes"
                        ),
                    ));
                }
            }
        }
    }
    Ok(())
}

fn is_rust_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn validate_rust_node_contract(
    node_name: &str,
    inputs: &[PinSpec],
    outputs: &[PinSpec],
    path: &Path,
    context: &str,
) -> Result<(), CatalogError> {
    if !is_rust_identifier(node_name) || RUST_KEYWORDS.contains(&node_name) {
        return Err(error(
            path,
            format!(
                "{context}: Rust node name '{node_name}' must be a valid Rust function identifier"
            ),
        ));
    }
    validate_script_pin_types(inputs, outputs, path, context)?;
    for (side, pins) in [("inputs", inputs), ("outputs", outputs)] {
        for (index, pin) in pins.iter().enumerate() {
            if let Err(exc) = parse_type(pin.type_name.trim()) {
                return Err(error(
                    path,
                    format!("{context}.{side}[{index}].type: {}", exc.message),
                ));
            }
        }
    }
    Ok(())
}

fn parse_node_files(
    raw_files: Option<&Value>,
    catalog_path: &Path,
    context: &str,
) -> Result<Vec<PathBuf>, CatalogError> {
    let Some(raw_files) = raw_files else {
        return Ok(Vec::new());
    };
    if raw_files.is_null() {
        return Ok(Vec::new());
    }
    let Some(files) = raw_files.as_array() else {
        return Err(error(
            catalog_path,
            format!("{context}.files must be an array of relative paths"),
        ));
    };
    let catalog_dir = resolve_path(catalog_path.parent().unwrap_or(Path::new(".")));
    let mut collected: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let skip_dirs: HashSet<&str> = ["__pycache__", ".git", ".venv", "venv", "node_modules"]
        .into_iter()
        .collect();
    for (index, raw) in files.iter().enumerate() {
        let entry_context = format!("{context}.files[{index}]");
        let text = match raw {
            Value::String(text) if !text.trim().is_empty() => text,
            _ => {
                return Err(error(
                    catalog_path,
                    format!("{entry_context} must be a non-empty string"),
                ))
            }
        };
        let relative = Path::new(text);
        if relative.is_absolute() {
            return Err(error(
                catalog_path,
                format!("{entry_context} must be a relative path"),
            ));
        }
        let parent = catalog_path.parent().unwrap_or(Path::new("."));
        let target = resolve_path(&parent.join(relative));
        if !target.starts_with(&catalog_dir) {
            return Err(error(
                catalog_path,
                format!("{entry_context}: helper path must stay inside the catalog directory"),
            ));
        }
        if !target.exists() {
            return Err(error(
                catalog_path,
                format!("{entry_context}: path not found: {}", target.display()),
            ));
        }
        let mut candidates: Vec<PathBuf> = Vec::new();
        if target.is_file() {
            candidates.push(target.clone());
        } else if target.is_dir() {
            collect_directory_files(&target, &skip_dirs, &mut candidates);
        } else {
            return Err(error(
                catalog_path,
                format!("{entry_context}: not a file or directory: {}", target.display()),
            ));
        }
        for candidate in candidates {
            let resolved = resolve_path(&candidate);
            if seen.insert(resolved.clone()) {
                collected.push(resolved);
            }
        }
    }
    collected.sort_by(|a, b| a.to_string_lossy().cmp(&b.to_string_lossy()));
    Ok(collected)
}

fn collect_directory_files(dir: &Path, skip_dirs: &HashSet<&str>, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut files: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if !skip_dirs.contains(name.as_str()) {
                dirs.push(path);
            }
        } else if path.is_file() {
            if !name.ends_with(".pyc") && !name.ends_with(".pyo") {
                files.push(path);
            }
        }
    }
    dirs.sort();
    files.sort();
    for file in files {
        out.push(file);
    }
    for subdir in dirs {
        collect_directory_files(&subdir, skip_dirs, out);
    }
}

fn top_level_functions_cached(
    script: &Path,
    path: &Path,
    context: &str,
    function_cache: &mut HashMap<PathBuf, Vec<String>>,
) -> Result<Vec<String>, CatalogError> {
    if let Some(cached) = function_cache.get(script) {
        return Ok(cached.clone());
    }
    let functions = top_level_functions(script).map_err(|exc| {
        if exc.is_syntax {
            let location = match exc.line {
                Some(line) => format!("line {line}"),
                None => "unknown line".to_string(),
            };
            error(
                script,
                format!("Python syntax error ({location}): {}", exc.syntax_msg),
            )
        } else {
            error(script, exc.full_message())
        }
    })?;
    let _ = (path, context);
    function_cache.insert(script.to_path_buf(), functions.clone());
    Ok(functions)
}

fn parse_node_entry(
    node_name: &str,
    raw_entry: &Value,
    path: &Path,
    function_cache: &mut HashMap<PathBuf, Vec<String>>,
) -> Result<NodeSpec, CatalogError> {
    let context = format!("nodes.{node_name}");
    if node_name.trim().is_empty() {
        return Err(error(path, "node names must be non-empty"));
    }
    if RESERVED_NODE_NAMES.contains(&node_name) {
        return Err(error(
            path,
            format!("node name '{node_name}' is reserved for a built-in node"),
        ));
    }
    let entry = require_object(raw_entry, path, &context)?;
    let raw_kind = entry.get("kind").cloned().unwrap_or(Value::String("script".to_string()));
    let kind = match raw_kind.as_str() {
        Some("script") => NodeKind::Script,
        Some("graph") => NodeKind::Graph,
        _ => {
            return Err(error(
                path,
                format!("{context}.kind must be 'script' or 'graph'"),
            ))
        }
    };
    match kind {
        NodeKind::Script => require_keys(
            entry,
            &SCRIPT_REQUIRED_FIELDS,
            &SCRIPT_ALLOWED_FIELDS,
            path,
            &context,
        )?,
        NodeKind::Graph => require_keys(
            entry,
            &GRAPH_REQUIRED_FIELDS,
            &GRAPH_ALLOWED_FIELDS,
            path,
            &context,
        )?,
    }
    let (exec_inputs, exec_outputs, exec_spec) = parse_exec(entry, path, &context)?;
    let inputs = parse_pins(
        entry.get("inputs").unwrap_or(&Value::Null),
        path,
        &format!("{context}.inputs"),
        true,
    )?;
    let outputs = parse_pins(
        entry.get("outputs").unwrap_or(&Value::Null),
        path,
        &format!("{context}.outputs"),
        false,
    )?;
    let error_pin = parse_error_pin(
        entry,
        path,
        &context,
        exec_inputs,
        exec_outputs,
        &outputs,
    )?;

    if kind == NodeKind::Script {
        let language = require_string(
            entry.get("language").unwrap_or(&Value::Null),
            path,
            &format!("{context}.language"),
        )?;
        if !SUPPORTED_LANGUAGES.contains(&language.as_str()) {
            return Err(error(
                path,
                format!(
                    "{context}.language '{language}' is not supported; expected one of: {}",
                    SUPPORTED_LANGUAGES.join(", ")
                ),
            ));
        }
        let language_version = require_string(
            entry.get("languageVersion").unwrap_or(&Value::Null),
            path,
            &format!("{context}.languageVersion"),
        )?;
        let script_value = require_string(
            entry.get("script").unwrap_or(&Value::Null),
            path,
            &format!("{context}.script"),
        )?;
        let relative_script = Path::new(&script_value);
        if relative_script.is_absolute() {
            return Err(error(
                path,
                format!("{context}.script must be a relative path"),
            ));
        }
        let parent = path.parent().unwrap_or(Path::new("."));
        let script = resolve_path(&parent.join(relative_script));
        if !script.is_file() {
            return Err(error(
                path,
                format!(
                    "{context}.script: script file not found: {}",
                    script.display()
                ),
            ));
        }
        let files = parse_node_files(entry.get("files"), path, &context)?;
        if language == "python" {
            validate_script_pin_types(&inputs, &outputs, path, &context)?;
            let functions = top_level_functions_cached(&script, path, &context, function_cache)?;
            if !functions.iter().any(|name| name == node_name) {
                return Err(error(
                    path,
                    format!(
                        "{context}: script {} has no top-level function named '{node_name}'",
                        script.display()
                    ),
                ));
            }
        } else {
            validate_rust_node_contract(node_name, &inputs, &outputs, path, &context)?;
        }
        return Ok(NodeSpec {
            name: node_name.to_string(),
            language: Some(language),
            language_version: Some(language_version),
            script: Some(script),
            exec: exec_spec,
            inputs,
            outputs,
            error: error_pin,
            kind: NodeKind::Script,
            graph: None,
            files,
            catalog_dir: Some(resolve_path(parent)),
        });
    }

    let graph_value = require_string(
        entry.get("graph").unwrap_or(&Value::Null),
        path,
        &format!("{context}.graph"),
    )?;
    let relative_graph = Path::new(&graph_value);
    if relative_graph.is_absolute() {
        return Err(error(
            path,
            format!("{context}.graph must be a relative path"),
        ));
    }
    let parent = path.parent().unwrap_or(Path::new("."));
    let graph_path = resolve_path(&parent.join(relative_graph));
    if !graph_path.is_file() {
        return Err(error(
            path,
            format!(
                "{context}.graph: graph file not found: {}",
                graph_path.display()
            ),
        ));
    }
    if graph_path.extension().and_then(|ext| ext.to_str()) != Some("excalidraw") {
        return Err(error(
            path,
            format!("{context}.graph must point to an .excalidraw file"),
        ));
    }
    if !((exec_inputs == 0 && exec_outputs == 0)
        || (exec_inputs == 1 && exec_outputs == 1))
    {
        return Err(error(
            path,
            format!(
                "{context}.exec: graph nodes must have exec in/out of 0/0 (pure) or 1/1 (control)"
            ),
        ));
    }
    if exec_inputs == 0 && exec_outputs == 0 && outputs.is_empty() {
        return Err(error(
            path,
            format!("{context}: pure graph nodes require at least one output"),
        ));
    }
    Ok(NodeSpec {
        name: node_name.to_string(),
        language: None,
        language_version: None,
        script: None,
        exec: exec_spec,
        inputs,
        outputs,
        error: error_pin,
        kind: NodeKind::Graph,
        graph: Some(graph_path),
        files: Vec::new(),
        catalog_dir: None,
    })
}

fn read_catalog_nodes(path: &Path) -> Result<serde_json::Map<String, Value>, CatalogError> {
    let raw = fs::read_to_string(path).map_err(|exc| {
        error(
            path,
            format!("cannot read catalog: {exc}"),
        )
    })?;
    let data: Value = serde_json::from_str(&raw).map_err(|exc| {
        error(
            path,
            format!(
                "invalid JSON at line {}, column {}: {}",
                exc.line(),
                exc.column(),
                exc
            ),
        )
    })?;
    let top = require_object(&data, path, "catalog")?;
    require_keys(top, &["nodes"], &["nodes"], path, "catalog")?;
    let nodes = require_object(top.get("nodes").unwrap_or(&Value::Null), path, "nodes")?;
    Ok(nodes.clone())
}

pub fn load_catalog_node(path: &Path, node_name: &str) -> Result<NodeSpec, CatalogError> {
    let raw_nodes = read_catalog_nodes(path)?;
    let raw_entry = raw_nodes
        .get(node_name)
        .ok_or_else(|| error(path, format!("node '{node_name}' not found")))?;
    parse_node_entry(node_name, raw_entry, path, &mut HashMap::new())
}

pub fn load_catalog(path: &Path) -> Result<Catalog, CatalogError> {
    let raw_nodes = read_catalog_nodes(path)?;
    let mut function_cache: HashMap<PathBuf, Vec<String>> = HashMap::new();
    let mut nodes: IndexMap<String, NodeSpec> = IndexMap::new();
    for (node_name, raw_entry) in &raw_nodes {
        let spec = parse_node_entry(node_name, raw_entry, path, &mut function_cache)?;
        nodes.insert(node_name.clone(), spec);
    }
    Ok(Catalog {
        path: resolve_path(path),
        nodes,
    })
}

pub fn discover_catalogs(root: &Path) -> Result<Vec<PathBuf>, CatalogError> {
    if !root.is_dir() {
        return Err(CatalogError::new(format!(
            "{}: catalog search root is not a directory",
            root.display()
        )));
    }
    let mut found: Vec<PathBuf> = Vec::new();
    walk_catalogs(root, &mut found);
    found.sort();
    Ok(found)
}

fn walk_catalogs(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut has_catalog = false;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let path = entry.path();
        if path.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) {
                dirs.push(path);
            }
        } else if path.is_file() && name == SABER_FILE {
            has_catalog = true;
        }
    }
    if has_catalog {
        found.push(dir.join(SABER_FILE));
    }
    dirs.sort();
    for subdir in dirs {
        walk_catalogs(&subdir, found);
    }
}

pub fn load_workspace(root: &Path) -> Result<IndexMap<String, NodeSpec>, CatalogError> {
    let mut nodes: IndexMap<String, NodeSpec> = IndexMap::new();
    let mut origins: HashMap<String, PathBuf> = HashMap::new();
    for catalog_path in discover_catalogs(root)? {
        let catalog = load_catalog(&catalog_path)?;
        for (node_name, spec) in catalog.nodes {
            if let Some(origin) = origins.get(&node_name) {
                return Err(CatalogError::new(format!(
                    "duplicate node '{}' in {} and {}",
                    node_name,
                    origin.display(),
                    catalog.path.display()
                )));
            }
            origins.insert(node_name.clone(), catalog.path.clone());
            nodes.insert(node_name, spec);
        }
    }
    Ok(nodes)
}

struct IndexEntry {
    catalog_path: PathBuf,
    raw_entry: Value,
}

pub struct CatalogIndex {
    root: PathBuf,
    entries: HashMap<String, Vec<IndexEntry>>,
    function_cache: HashMap<PathBuf, Vec<String>>,
    resolved: HashMap<String, Option<NodeSpec>>,
}

impl CatalogIndex {
    pub fn new(root: &Path) -> Result<Self, CatalogError> {
        let mut index = Self {
            root: root.to_path_buf(),
            entries: HashMap::new(),
            function_cache: HashMap::new(),
            resolved: HashMap::new(),
        };
        index.scan()?;
        Ok(index)
    }

    fn scan(&mut self) -> Result<(), CatalogError> {
        for catalog_path in discover_catalogs(&self.root)? {
            let Ok(raw) = fs::read_to_string(&catalog_path) else {
                continue;
            };
            let Ok(data) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let Some(raw_nodes) = data.get("nodes").and_then(Value::as_object) else {
                continue;
            };
            for (node_name, raw_entry) in raw_nodes {
                if !node_name.trim().is_empty() {
                    self.entries
                        .entry(node_name.clone())
                        .or_default()
                        .push(IndexEntry {
                            catalog_path: catalog_path.clone(),
                            raw_entry: raw_entry.clone(),
                        });
                }
            }
        }
        Ok(())
    }

    pub fn resolve(&mut self, node_name: &str) -> Result<Option<NodeSpec>, CatalogError> {
        if let Some(cached) = self.resolved.get(node_name) {
            return Ok(cached.clone());
        }
        let Some(entries) = self.entries.get(node_name) else {
            self.resolved.insert(node_name.to_string(), None);
            return Ok(None);
        };
        if entries.len() > 1 {
            let paths = entries
                .iter()
                .map(|entry| entry.catalog_path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(CatalogError::new(format!(
                "duplicate node '{node_name}' in {paths}"
            )));
        }
        let entry = &entries[0];
        let spec = parse_node_entry(
            node_name,
            &entry.raw_entry,
            &entry.catalog_path,
            &mut self.function_cache,
        )?;
        self.resolved.insert(node_name.to_string(), Some(spec.clone()));
        Ok(Some(spec))
    }
}

