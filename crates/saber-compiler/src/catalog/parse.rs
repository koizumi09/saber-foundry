//! Catalog JSON parsing, node entry validation, and script-pin contract checks.

use super::*;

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
    allow_mocks: bool,
) -> Result<Vec<PinSpec>, CatalogError> {
    let Some(items) = value.as_array() else {
        return Err(error(path, format!("{context} must be an array")));
    };
    let mut pins = Vec::with_capacity(items.len());
    let mut seen: HashSet<String> = HashSet::new();
    for (index, raw_pin) in items.iter().enumerate() {
        let pin_context = format!("{context}[{index}]");
        let pin_obj = require_object(raw_pin, path, &pin_context)?;
        require_keys(pin_obj, PIN_FIELDS, PIN_ALLOWED_FIELDS, path, &pin_context)?;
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
        let has_mock = pin_obj.contains_key("mock");
        let mut mock = None;
        if has_mock {
            if allow_defaults {
                return Err(error(
                    path,
                    format!("{pin_context}.mock: mocks are only allowed on output pins"),
                ));
            }
            if !allow_mocks {
                return Err(error(
                    path,
                    format!("{pin_context}.mock: mocks are only allowed on abstract nodes"),
                ));
            }
            let mock_type_name = match type_name.trim().to_ascii_lowercase().as_str() {
                "str" => "string",
                "boolean" => "bool",
                "int64" => "int",
                "float64" | "double" => "float",
                "object" | "none" | "nonetype" => "Value",
                _ => type_name.trim(),
            };
            let parsed_type = parse_type(mock_type_name).map_err(|exc| {
                error(path, format!("{pin_context}.type: {}", exc.message))
            })?;
            if parsed_type.is_resource() || parsed_type.contains_resource() {
                return Err(error(
                    path,
                    format!("{pin_context}.mock: resource types cannot have mock values"),
                ));
            }
            let raw_mock = pin_obj.get("mock").unwrap_or(&Value::Null);
            let coerced = coerce_json_value(raw_mock, &parsed_type, &format!("{pin_context}.mock"))
                .map_err(|exc| {
                    error(path, format!("{pin_context}.mock: {}", exc.message))
                })?;
            mock = Some(coerced);
        }
        pins.push(PinSpec {
            name,
            type_name,
            has_default,
            default,
            has_mock,
            mock,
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
    require_keys(exec_obj, EXEC_FIELDS, EXEC_FIELDS, path, &exec_context)?;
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
    require_keys(error_obj, PIN_FIELDS, PIN_FIELDS, path, &error_context)?;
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
        has_mock: false,
        mock: None,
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
        } else if path.is_file() && !name.ends_with(".pyc") && !name.ends_with(".pyo") {
            files.push(path);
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

pub(super) fn parse_node_entry(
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
            SCRIPT_REQUIRED_FIELDS,
            SCRIPT_ALLOWED_FIELDS,
            path,
            &context,
        )?,
        NodeKind::Graph => require_keys(
            entry,
            GRAPH_REQUIRED_FIELDS,
            GRAPH_ALLOWED_FIELDS,
            path,
            &context,
        )?,
    }
    let abstract_node = match entry.get("abstract") {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => {
            return Err(error(
                path,
                format!("{context}.abstract must be a boolean"),
            ))
        }
    };
    let comment = match entry.get("comment") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Some(_) => {
            return Err(error(
                path,
                format!("{context}.comment must be a string"),
            ))
        }
    };
    let (exec_inputs, exec_outputs, exec_spec) = parse_exec(entry, path, &context)?;
    let inputs = parse_pins(
        entry.get("inputs").unwrap_or(&Value::Null),
        path,
        &format!("{context}.inputs"),
        true,
        false,
    )?;
    let outputs = parse_pins(
        entry.get("outputs").unwrap_or(&Value::Null),
        path,
        &format!("{context}.outputs"),
        false,
        abstract_node,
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
            abstract_node,
            comment,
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
        abstract_node,
        comment,
    })
}

pub(super) fn read_catalog_nodes(path: &Path) -> Result<serde_json::Map<String, Value>, CatalogError> {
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

