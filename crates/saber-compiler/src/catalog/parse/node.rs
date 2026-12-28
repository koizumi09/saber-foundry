//! Node entry parsing and assembly for script, graph, and primitive nodes,
//! including helper-file collection and script-function checks.

use super::metadata::{parse_effects, parse_invocation, parse_type_constraints, parse_type_params};
use super::pins::{
    parse_error_pin, parse_exec, parse_pins, validate_no_dynamic_pins, validate_rust_node_contract,
    validate_script_pin_types,
};
use super::primitive::validate_primitive_contract;
use super::*;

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
                format!(
                    "{entry_context}: not a file or directory: {}",
                    target.display()
                ),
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
    function_cache.insert(script.to_path_buf(), functions.clone());
    Ok(functions)
}

fn validate_script_function_identifier(
    function_name: &str,
    language: &str,
    path: &Path,
    context: &str,
) -> Result<(), CatalogError> {
    if !is_identifier(function_name) {
        return Err(error(
            path,
            format!("{context}: '{function_name}' must be a valid function identifier"),
        ));
    }
    if language == "rust" && RUST_KEYWORDS.contains(&function_name) {
        return Err(error(
            path,
            format!("{context}: '{function_name}' is a Rust keyword"),
        ));
    }
    Ok(())
}

pub(in crate::catalog) fn parse_node_entry(
    node_name: &str,
    raw_entry: &Value,
    path: &Path,
    function_cache: &mut HashMap<PathBuf, Vec<String>>,
    types: &NominalRegistry,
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
    let raw_kind = entry
        .get("kind")
        .cloned()
        .unwrap_or(Value::String("script".to_string()));
    let kind = match raw_kind.as_str() {
        Some("script") => NodeKind::Script,
        Some("graph") => NodeKind::Graph,
        Some("primitive") => NodeKind::Primitive,
        _ => {
            return Err(error(
                path,
                format!("{context}.kind must be 'script', 'graph', or 'primitive'"),
            ))
        }
    };
    if kind == NodeKind::Primitive {
        for forbidden in PRIMITIVE_FORBIDDEN_FIELDS {
            if entry.contains_key(*forbidden) {
                return Err(error(
                    path,
                    format!(
                        "{context}.{forbidden}: field '{forbidden}' is not allowed on primitive nodes"
                    ),
                ));
            }
        }
    }
    match kind {
        NodeKind::Script => {
            let mut allowed = SCRIPT_ALLOWED_FIELDS.to_vec();
            allowed.extend(COMMON_NODE_METADATA_FIELDS);
            require_keys(entry, SCRIPT_REQUIRED_FIELDS, &allowed, path, &context)?;
        }
        NodeKind::Graph => {
            let mut allowed = GRAPH_ALLOWED_FIELDS.to_vec();
            allowed.extend(COMMON_NODE_METADATA_FIELDS);
            require_keys(entry, GRAPH_REQUIRED_FIELDS, &allowed, path, &context)?;
        }
        NodeKind::Primitive => require_keys(
            entry,
            PRIMITIVE_REQUIRED_FIELDS,
            PRIMITIVE_ALLOWED_FIELDS,
            path,
            &context,
        )?,
    }
    let abstract_node = match entry.get("abstract") {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err(error(path, format!("{context}.abstract must be a boolean"))),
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
        Some(_) => return Err(error(path, format!("{context}.comment must be a string"))),
    };
    let display_name = match entry.get("displayName") {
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
                format!("{context}.displayName must be a string"),
            ));
        }
    };
    let type_params = parse_type_params(entry.get("typeParams"), path, &context, types)?;
    let exec_spec = parse_exec(entry, path, &context)?;
    let exec_inputs = exec_spec.inputs;
    let exec_outputs = exec_spec.outputs;
    let type_constraints = parse_type_constraints(
        entry.get("typeConstraints"),
        path,
        &context,
        &type_params,
        types,
    )?;
    let effects = parse_effects(entry.get("effects"), path, &context)?;
    if exec_inputs == 0 && exec_outputs == 0 && !effects.is_empty() {
        return Err(error(
            path,
            format!("{context}.effects: pure nodes (exec 0/0) must not declare effects"),
        ));
    }
    let invocation = parse_invocation(entry.get("invocation"), path, &context, exec_spec, kind)?;
    let inputs = parse_pins(
        entry.get("inputs").unwrap_or(&Value::Null),
        path,
        &format!("{context}.inputs"),
        true,
        false,
        types,
        &type_params,
    )?;
    let outputs = parse_pins(
        entry.get("outputs").unwrap_or(&Value::Null),
        path,
        &format!("{context}.outputs"),
        false,
        abstract_node,
        types,
        &type_params,
    )?;

    if kind == NodeKind::Primitive {
        validate_no_dynamic_pins(&inputs, &outputs, path, &context, types, &type_params)?;
        if entry
            .get("error")
            .map(|value| !value.is_null())
            .unwrap_or(false)
        {
            return Err(error(
                path,
                format!(
                    "{context}: primitive nodes cannot declare an error pin; intrinsic contracts have no error interface"
                ),
            ));
        }
        if inputs.iter().any(|pin| pin.has_default) || outputs.iter().any(|pin| pin.has_mock) {
            return Err(error(
                path,
                format!(
                    "{context}: primitive pins cannot declare defaults or mocks; built-in intrinsic contracts are authoritative"
                ),
            ));
        }
    }
    let error_pin = if kind == NodeKind::Primitive {
        None
    } else {
        parse_error_pin(
            entry,
            path,
            &context,
            exec_inputs,
            exec_outputs,
            &outputs,
            types,
            &type_params,
        )?
    };
    if kind == NodeKind::Graph {
        validate_no_dynamic_pins(&inputs, &outputs, path, &context, types, &type_params)?;
    }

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
        let function_name = match entry.get("function") {
            None | Some(Value::Null) => node_name.to_string(),
            Some(Value::String(text)) if !text.trim().is_empty() => text.trim().to_string(),
            Some(_) => {
                return Err(error(
                    path,
                    format!("{context}.function must be a non-empty string"),
                ));
            }
        };
        validate_script_function_identifier(
            &function_name,
            &language,
            path,
            &format!("{context}.function"),
        )?;
        let files = parse_node_files(entry.get("files"), path, &context)?;
        validate_script_pin_types(
            &inputs,
            &outputs,
            language == "python" && !abstract_node,
            path,
            &context,
            types,
            &type_params,
        )?;
        if language == "python" {
            let functions = top_level_functions_cached(&script, function_cache)?;
            if !functions.iter().any(|name| name == &function_name) {
                return Err(error(
                    path,
                    format!(
                        "{context}: script {} has no top-level function named '{function_name}'",
                        script.display()
                    ),
                ));
            }
        } else {
            validate_rust_node_contract(
                &function_name,
                &inputs,
                &outputs,
                path,
                &context,
                types,
                &type_params,
            )?;
        }
        return Ok(NodeSpec {
            name: node_name.to_string(),
            display_name,
            function_name,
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
            intrinsic: None,
            type_params,
            effects,
            invocation,
            type_constraints,
            types: types.clone(),
        });
    }

    if kind == NodeKind::Primitive {
        let intrinsic = require_string(
            entry.get("intrinsic").unwrap_or(&Value::Null),
            path,
            &format!("{context}.intrinsic"),
        )?;
        if !is_intrinsic_identifier(&intrinsic) {
            return Err(error(
                path,
                format!(
                    "{context}.intrinsic: '{intrinsic}' must be a dot-namespaced intrinsic identifier (e.g. 'int.add')"
                ),
            ));
        }
        validate_primitive_contract(
            node_name,
            &context,
            path,
            &intrinsic,
            &exec_spec,
            &inputs,
            &outputs,
            &type_params,
            &type_constraints,
            &effects,
            types,
        )?;
        return Ok(NodeSpec {
            name: node_name.to_string(),
            display_name,
            function_name: node_name.to_string(),
            language: None,
            language_version: None,
            script: None,
            exec: exec_spec,
            inputs,
            outputs,
            error: None,
            kind: NodeKind::Primitive,
            graph: None,
            files: Vec::new(),
            catalog_dir: None,
            abstract_node: false,
            comment,
            intrinsic: Some(intrinsic),
            type_params,
            effects,
            invocation,
            type_constraints,
            types: types.clone(),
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
    if !((exec_inputs == 0 && exec_outputs == 0) || (exec_inputs == 1 && exec_outputs == 1)) {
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
        display_name,
        function_name: node_name.to_string(),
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
        intrinsic: None,
        type_params,
        effects,
        invocation,
        type_constraints,
        types: types.clone(),
    })
}
