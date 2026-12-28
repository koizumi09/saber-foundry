//! Catalog JSON parsing, node entry validation, and script-pin contract checks.

use super::*;
use serde::Deserialize;
use saber_schema::{IntrinsicPin, IntrinsicSpec, IntrinsicsIndex};
use saber_wire::{format_type, TypeContext};

const TOP_LEVEL_FIELDS: &[&str] = &["version", "nodes", "types", "extensions"];
const COMMON_NODE_METADATA_FIELDS: &[&str] =
    &["typeParams", "effects", "invocation", "typeConstraints"];
const PRIMITIVE_REQUIRED_FIELDS: &[&str] = &["kind", "intrinsic", "exec", "inputs", "outputs"];
const PRIMITIVE_ALLOWED_FIELDS: &[&str] = &[
    "kind",
    "intrinsic",
    "exec",
    "inputs",
    "outputs",
    "error",
    "comment",
    "typeParams",
    "effects",
    "invocation",
    "typeConstraints",
];
const PRIMITIVE_FORBIDDEN_FIELDS: &[&str] = &[
    "language",
    "languageVersion",
    "script",
    "files",
    "abstract",
];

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

fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn is_pascal_type_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_uppercase() {
        return false;
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn is_reserved_type_name(name: &str) -> bool {
    let schema = TypeSystemIndex::shared();
    name == "any"
        || schema.is_primitive(name)
        || schema.is_resource(name)
        || schema.is_container(name)
        || schema.is_prelude_type(name)
}

fn is_intrinsic_identifier(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    text.split('.').all(|segment| {
        let mut chars = segment.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        if !first.is_ascii_lowercase() {
            return false;
        }
        chars.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
    })
}

fn set_type_params_field(
    value: &Value,
    path: &Path,
    context: &str,
) -> Result<Vec<String>, CatalogError> {
    let Some(items) = value.as_array() else {
        return Err(error(path, format!("{context} must be an array")));
    };
    let mut params = Vec::with_capacity(items.len());
    let mut seen: HashSet<String> = HashSet::new();
    for (index, item) in items.iter().enumerate() {
        let Some(text) = item.as_str() else {
            return Err(error(
                path,
                format!("{context}[{index}] must be a non-empty string"),
            ));
        };
        if text.trim().is_empty() || !is_identifier(text) {
            return Err(error(
                path,
                format!("{context}[{index}]: type parameter '{text}' is not a valid identifier"),
            ));
        }
        if is_reserved_type_name(text) {
            return Err(error(
                path,
                format!(
                    "{context}[{index}]: type parameter '{text}' cannot shadow a canonical/prelude type"
                ),
            ));
        }
        if !seen.insert(text.to_string()) {
            return Err(error(
                path,
                format!("{context} repeats type parameter '{text}'"),
            ));
        }
        params.push(text.to_string());
    }
    Ok(params)
}

fn parse_type_params(
    raw: Option<&Value>,
    path: &Path,
    context: &str,
    types: &NominalRegistry,
) -> Result<Vec<String>, CatalogError> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let params = set_type_params_field(raw, path, &format!("{context}.typeParams"))?;
    for param in &params {
        if types.contains(param) {
            return Err(error(
                path,
                format!(
                    "{context}.typeParams: type parameter '{param}' conflicts with declared nominal type '{param}'"
                ),
            ));
        }
    }
    Ok(params)
}

fn parse_effects(
    raw: Option<&Value>,
    path: &Path,
    context: &str,
) -> Result<Vec<String>, CatalogError> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let Some(items) = raw.as_array() else {
        return Err(error(
            path,
            format!("{context}.effects must be an array"),
        ));
    };
    let mut effects = Vec::with_capacity(items.len());
    let mut seen = HashSet::new();
    for (index, item) in items.iter().enumerate() {
        let Some(text) = item.as_str() else {
            return Err(error(
                path,
                format!("{context}.effects[{index}] must be a non-empty string"),
            ));
        };
        let valid = !text.is_empty()
            && text.split('.').all(|segment| {
                let mut chars = segment.chars();
                let Some(first) = chars.next() else {
                    return false;
                };
                first.is_ascii_lowercase()
                    && chars.all(|ch| {
                        ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_'
                    })
            });
        if !valid {
            return Err(error(
                path,
                format!(
                    "{context}.effects[{index}]: effect label '{text}' must be dot-separated lowercase identifier segments (e.g. 'fs.read')"
                ),
            ));
        }
        if !seen.insert(text.to_string()) {
            return Err(error(
                path,
                format!("{context}.effects repeats label '{text}'"),
            ));
        }
        effects.push(text.to_string());
    }
    Ok(effects)
}

fn parse_invocation(
    raw: Option<&Value>,
    path: &Path,
    context: &str,
    exec: ExecSpec,
    kind: NodeKind,
) -> Result<Invocation, CatalogError> {
    let invocation = match raw {
        None => Invocation::Stateless,
        Some(Value::String(text)) => Invocation::parse(text).ok_or_else(|| {
            error(
                path,
                format!(
                    "{context}.invocation must be 'stateless' or 'persistent', got '{text}'"
                ),
            )
        })?,
        Some(_) => {
            return Err(error(
                path,
                format!("{context}.invocation must be 'stateless' or 'persistent'"),
            ))
        }
    };
    if invocation == Invocation::Persistent {
        match kind {
            NodeKind::Graph => {
                return Err(error(
                    path,
                    format!(
                        "{context}.invocation: persistent invocation is supported only for script nodes"
                    ),
                ));
            }
            NodeKind::Script => {
                if exec.inputs != 1 || exec.outputs != 1 {
                    return Err(error(
                        path,
                        format!(
                            "{context}.invocation: persistent invocation requires an exec interface of exec {{in: 1, out: 1}} (got {}/{})",
                            exec.inputs, exec.outputs
                        ),
                    ));
                }
            }
            NodeKind::Primitive => {
                if exec.inputs == 0 && exec.outputs == 0 {
                    return Err(error(
                        path,
                        format!(
                            "{context}.invocation: persistent invocation requires an exec interface (nonzero exec pins)"
                        ),
                    ));
                }
            }
        }
    }
    Ok(invocation)
}

fn parse_type_constraints(
    raw: Option<&Value>,
    path: &Path,
    context: &str,
    type_params: &[String],
    types: &NominalRegistry,
) -> Result<BTreeMap<String, Vec<String>>, CatalogError> {
    let Some(raw) = raw else {
        return Ok(BTreeMap::new());
    };
    let Some(obj) = raw.as_object() else {
        return Err(error(
            path,
            format!("{context}.typeConstraints must be an object"),
        ));
    };
    let schema = TypeSystemIndex::shared();
    let base_context = types.type_context();
    let mut constraints = BTreeMap::new();
    for (param, raw_values) in obj {
        if !type_params.iter().any(|declared| declared == param) {
            return Err(error(
                path,
                format!(
                    "{context}.typeConstraints: constraint for undeclared type parameter '{param}'"
                ),
            ));
        }
        let Some(values) = raw_values.as_array() else {
            return Err(error(
                path,
                format!("{context}.typeConstraints.{param} must be an array of type strings"),
            ));
        };
        let mut normalized = Vec::with_capacity(values.len());
        for (index, value) in values.iter().enumerate() {
            let Some(text) = value.as_str() else {
                return Err(error(
                    path,
                    format!(
                        "{context}.typeConstraints.{param}[{index}] must be a non-empty string"
                    ),
                ));
            };
            if text.trim().is_empty() {
                return Err(error(
                    path,
                    format!(
                        "{context}.typeConstraints.{param}[{index}] must be a non-empty string"
                    ),
                ));
            }
            let parsed = TypeSpec::parse_in_context(text.trim(), schema, &base_context)
                .map_err(|exc| {
                    error(
                        path,
                        format!("{context}.typeConstraints.{param}[{index}]: {}", exc.message),
                    )
                })?;
            normalized.push(format_type(&parsed));
        }
        constraints.insert(param.clone(), normalized);
    }
    Ok(constraints)
}

fn parse_value_class(
    raw: Option<&Value>,
    path: &Path,
    context: &str,
) -> Result<Option<String>, CatalogError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let Some(text) = raw.as_str() else {
        return Err(error(
            path,
            format!("{context}.valueClass must be a string"),
        ));
    };
    let Some(parsed) = ValueClass::parse(text) else {
        return Err(error(
            path,
            format!(
                "{context}.valueClass must be one of copy, immutable, shared, affine, linear; got '{text}'"
            ),
        ));
    };
    Ok(Some(parsed.as_str().to_string()))
}

fn validate_pin_value_class(
    explicit: &Option<String>,
    parsed_type: &TypeSpec,
    registry: &NominalRegistry,
    type_params: &[String],
    path: &Path,
    pin_context: &str,
) -> Result<(), CatalogError> {
    let Some(text) = explicit else {
        return Ok(());
    };
    let class = ValueClass::parse(text).expect("valueClass already validated");
    let schema = TypeSystemIndex::shared();
    // `list<T>`/`map<string, T>` still have the fixed container class
    // `immutable` even when their element type is a node type parameter.
    // Bare type parameters and nominal generics remain polymorphic until
    // monomorphization, so we only require the safe `immutable`/`copy`
    // vocabulary there (documented pragmatic choice for Phase 2).
    if !matches!(parsed_type, TypeSpec::List(_) | TypeSpec::Map(_))
        && crate::catalog::spec_contains_type_param(parsed_type, type_params)
    {
        if class != ValueClass::Immutable && class != ValueClass::Copy {
            return Err(error(
                path,
                format!(
                    "{pin_context}.valueClass: generic/type-parameter pin '{}' supports 'immutable' or 'copy', got '{}'",
                    format_type(parsed_type),
                    text
                ),
            ));
        }
        return Ok(());
    }
    if let TypeSpec::Resource(name) = parsed_type {
        let Some(expected_text) = schema.value_class(name) else {
            return Err(error(
                path,
                format!("{pin_context}: unknown resource type '{name}' has no value class"),
            ));
        };
        let expected = ValueClass::parse(expected_text).unwrap_or(ValueClass::Immutable);
        if class != expected {
            return Err(error(
                path,
                format!(
                    "{pin_context}.valueClass: resource type '{name}' has fixed valueClass '{expected}', got '{text}'"
                ),
            ));
        }
        return Ok(());
    }
    let expected = registry.value_class(parsed_type, schema);
    if class != expected {
        return Err(error(
            path,
            format!(
                "{pin_context}.valueClass: type '{}' has fixed valueClass '{expected}', got '{text}'",
                format_type(parsed_type)
            ),
        ));
    }
    Ok(())
}

fn parse_pins(
    value: &Value,
    path: &Path,
    context: &str,
    allow_defaults: bool,
    allow_mocks: bool,
    registry: &NominalRegistry,
    type_params: &[String],
) -> Result<Vec<PinSpec>, CatalogError> {
    let Some(items) = value.as_array() else {
        return Err(error(path, format!("{context} must be an array")));
    };
    let schema = TypeSystemIndex::shared();
    let type_context = registry.type_context_with_params(type_params.iter().cloned());
    let mut pins = Vec::with_capacity(items.len());
    let mut seen: HashSet<String> = HashSet::new();
    for (index, raw_pin) in items.iter().enumerate() {
        let pin_context = format!("{context}[{index}]");
        let pin_obj = require_object(raw_pin, path, &pin_context)?;
        require_keys(pin_obj, PIN_FIELDS, PIN_ALLOWED_FIELDS, path, &pin_context)?;
        let name = require_string(
            pin_obj.get("name").unwrap_or(&Value::Null),
            path,
            &format!("{pin_context}.name"),
        )?;
        let type_name = require_string(
            pin_obj.get("type").unwrap_or(&Value::Null),
            path,
            &format!("{pin_context}.type"),
        )?;
        if !seen.insert(name.clone()) {
            return Err(error(
                path,
                format!("{context} has duplicate pin name '{name}'"),
            ));
        }
        let parsed_type = TypeSpec::parse_in_context(type_name.trim(), schema, &type_context)
            .map_err(|exc| error(path, format!("{pin_context}.type: {}", exc.message)))?;
        let value_class = parse_value_class(pin_obj.get("valueClass"), path, &pin_context)?;
        validate_pin_value_class(
            &value_class,
            &parsed_type,
            registry,
            type_params,
            path,
            &pin_context,
        )?;

        let has_default = pin_obj.contains_key("default");
        let mut default = None;
        if has_default {
            if !allow_defaults {
                return Err(error(
                    path,
                    format!("{pin_context}.default: defaults are only allowed on input pins"),
                ));
            }
            if parsed_type.is_resource() || parsed_type.contains_resource() {
                return Err(error(
                    path,
                    format!(
                        "{pin_context}.default: resource types cannot have default values"
                    ),
                ));
            }
            let raw_default = pin_obj.get("default").unwrap_or(&Value::Null);
            let coerced = crate::catalog::coerce_json_in_catalog(
                raw_default,
                &parsed_type,
                registry,
                type_params,
                &format!("{pin_context}.default"),
            )
            .map_err(|message| error(path, format!("{pin_context}.default: {message}")))?;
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
            let parsed_mock_type =
                TypeSpec::parse_in_context(mock_type_name, schema, &type_context)
                    .map_err(|exc| error(path, format!("{pin_context}.type: {}", exc.message)))?;
            if parsed_mock_type.is_resource() || parsed_mock_type.contains_resource() {
                return Err(error(
                    path,
                    format!("{pin_context}.mock: resource types cannot have mock values"),
                ));
            }
            let raw_mock = pin_obj.get("mock").unwrap_or(&Value::Null);
            let coerced = crate::catalog::coerce_json_in_catalog(
                raw_mock,
                &parsed_mock_type,
                registry,
                type_params,
                &format!("{pin_context}.mock"),
            )
            .map_err(|message| error(path, format!("{pin_context}.mock: {message}")))?;
            mock = Some(coerced);
        }
        pins.push(PinSpec {
            name,
            type_name,
            has_default,
            default,
            has_mock,
            mock,
            value_class,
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

#[allow(clippy::too_many_arguments)]
fn parse_error_pin(
    entry: &serde_json::Map<String, Value>,
    path: &Path,
    context: &str,
    exec_in: usize,
    exec_out: usize,
    outputs: &[PinSpec],
    registry: &NominalRegistry,
    type_params: &[String],
) -> Result<Option<PinSpec>, CatalogError> {
    let Some(raw_error) = entry.get("error") else {
        return Ok(None);
    };
    if raw_error.is_null() {
        return Ok(None);
    }
    let error_context = format!("{context}.error");
    let error_obj = require_object(raw_error, path, &error_context)?;
    require_keys(
        error_obj,
        PIN_FIELDS,
        &["name", "type", "valueClass"],
        path,
        &error_context,
    )?;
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
    if error_type.trim() != "Error" && error_type.trim() != "string" {
        return Err(error(
            path,
            format!(
                "{error_context}.type: error pins must use structured 'Error' (legacy 'string' is still accepted), got '{error_type}'"
            ),
        ));
    }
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
    let schema = TypeSystemIndex::shared();
    let type_context = registry.type_context_with_params(type_params.iter().cloned());
    let parsed_type = TypeSpec::parse_in_context(error_type.trim(), schema, &type_context)
        .map_err(|exc| error(path, format!("{error_context}.type: {}", exc.message)))?;
    let value_class = parse_value_class(error_obj.get("valueClass"), path, &error_context)?;
    validate_pin_value_class(
        &value_class,
        &parsed_type,
        registry,
        type_params,
        path,
        &error_context,
    )?;
    // Frozen 1.3: the error pin payload is always the structured `Error`
    // prelude value. Legacy catalogs declaring `"string"` still load, but the
    // canonical in-memory contract normalizes to `"Error"` so downstream
    // binding/runtime/contract code sees one shape.
    Ok(Some(PinSpec {
        name: error_name,
        type_name: "Error".to_string(),
        has_default: false,
        default: None,
        has_mock: false,
        mock: None,
        value_class,
    }))
}

fn validate_script_pin_types(
    inputs: &[PinSpec],
    outputs: &[PinSpec],
    path: &Path,
    context: &str,
    registry: &NominalRegistry,
    type_params: &[String],
) -> Result<(), CatalogError> {
    let schema = TypeSystemIndex::shared();
    let type_context = registry.type_context_with_params(type_params.iter().cloned());
    for (side, pins) in [("inputs", inputs), ("outputs", outputs)] {
        for (index, pin) in pins.iter().enumerate() {
            let type_text = pin.type_name.trim();
            let parsed = TypeSpec::parse_in_context(type_text, schema, &type_context)
                .map_err(|exc| {
                    error(
                        path,
                        format!("{context}.{side}[{index}].type: {}", exc.message),
                    )
                })?;
            if parsed.is_resource() || parsed.contains_resource() {
                return Err(error(
                    path,
                    format!(
                        "{context}.{side}[{index}].type: resource type '{}' is not allowed on script nodes",
                        pin.type_name
                    ),
                ));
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
    registry: &NominalRegistry,
    type_params: &[String],
) -> Result<(), CatalogError> {
    if !is_rust_identifier(node_name) || RUST_KEYWORDS.contains(&node_name) {
        return Err(error(
            path,
            format!(
                "{context}: Rust node name '{node_name}' must be a valid Rust function identifier"
            ),
        ));
    }
    validate_script_pin_types(inputs, outputs, path, context, registry, type_params)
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

fn parse_field_declarations(
    raw: &Value,
    path: &Path,
    context: &str,
) -> Result<Vec<(String, String)>, CatalogError> {
    let Some(items) = raw.as_array() else {
        return Err(error(path, format!("{context} must be an array")));
    };
    let mut fields = Vec::with_capacity(items.len());
    let mut seen = HashSet::new();
    for (index, raw_field) in items.iter().enumerate() {
        let field_context = format!("{context}[{index}]");
        let field_obj = require_object(raw_field, path, &field_context)?;
        require_keys(
            field_obj,
            &["name", "type"],
            &["name", "type"],
            path,
            &field_context,
        )?;
        let name = require_string(
            field_obj.get("name").unwrap_or(&Value::Null),
            path,
            &format!("{field_context}.name"),
        )?;
        if name.trim().is_empty() {
            return Err(error(
                path,
                format!("{field_context}.name must be non-empty"),
            ));
        }
        if !seen.insert(name.clone()) {
            return Err(error(
                path,
                format!("{context} repeats field name '{name}'"),
            ));
        }
        let type_name = require_string(
            field_obj.get("type").unwrap_or(&Value::Null),
            path,
            &format!("{field_context}.type"),
        )?;
        fields.push((name, type_name));
    }
    Ok(fields)
}

enum RawTypeKind {
    Record(Vec<(String, String)>),
    Enum(Vec<(String, Vec<(String, String)>)>),
    Alias(String),
}

struct RawTypeDecl {
    name: String,
    type_params: Vec<String>,
    kind: RawTypeKind,
}

fn parse_top_level_types(
    raw: Option<&Value>,
    path: &Path,
) -> Result<(NominalRegistry, Vec<TypeDeclarationSummary>), CatalogError> {
    let Some(raw) = raw else {
        return Ok((NominalRegistry::new(), Vec::new()));
    };
    let Some(entries) = raw.as_object() else {
        return Err(error(path, "catalog.types must be an object"));
    };
    let mut raw_types: Vec<RawTypeDecl> = Vec::with_capacity(entries.len());
    for (name, raw_entry) in entries {
        let context = format!("types.{name}");
        if name.trim().is_empty() || !is_pascal_type_identifier(name) {
            return Err(error(
                path,
                format!(
                    "types: type name '{name}' must be a valid PascalCase identifier"
                ),
            ));
        }
        if is_reserved_type_name(name) {
            return Err(error(
                path,
                format!(
                    "types.{name}: prelude/canonical type '{name}' cannot be redefined"
                ),
            ));
        }
        let entry = require_object(raw_entry, path, &context)?;
        let Some(kind_value) = entry.get("kind") else {
            return Err(error(
                path,
                format!("{context} is missing required field(s): kind"),
            ));
        };
        let Some(kind_text) = kind_value.as_str() else {
            return Err(error(path, format!("{context}.kind must be a string")));
        };
        let type_params = match entry.get("typeParams") {
            None => Vec::new(),
            Some(raw_params) => {
                let params =
                    set_type_params_field(raw_params, path, &format!("{context}.typeParams"))?;
                for param in &params {
                    if schema_type_name_conflicts(param) {
                        return Err(error(
                            path,
                            format!(
                                "{context}.typeParams: type parameter '{param}' cannot shadow a canonical/prelude type"
                            ),
                        ));
                    }
                }
                params
            }
        };
        let kind = match kind_text {
            "record" => {
                require_keys(
                    entry,
                    &["kind", "fields"],
                    &["kind", "fields", "typeParams"],
                    path,
                    &context,
                )?;
                let fields = parse_field_declarations(
                    entry.get("fields").unwrap_or(&Value::Null),
                    path,
                    &format!("{context}.fields"),
                )?;
                RawTypeKind::Record(fields)
            }
            "enum" => {
                require_keys(
                    entry,
                    &["kind", "variants"],
                    &["kind", "variants", "typeParams"],
                    path,
                    &context,
                )?;
                let raw_variants = entry.get("variants").unwrap_or(&Value::Null);
                let Some(items) = raw_variants.as_array() else {
                    return Err(error(path, format!("{context}.variants must be an array")));
                };
                let mut variants = Vec::with_capacity(items.len());
                let mut seen_variants = HashSet::new();
                for (index, raw_variant) in items.iter().enumerate() {
                    let variant_context = format!("{context}.variants[{index}]");
                    let variant_obj = require_object(raw_variant, path, &variant_context)?;
                    require_keys(
                        variant_obj,
                        &["name"],
                        &["name", "fields"],
                        path,
                        &variant_context,
                    )?;
                    let variant_name = require_string(
                        variant_obj.get("name").unwrap_or(&Value::Null),
                        path,
                        &format!("{variant_context}.name"),
                    )?;
                    if !seen_variants.insert(variant_name.clone()) {
                        return Err(error(
                            path,
                            format!(
                                "{context}.variants repeats variant name '{variant_name}'"
                            ),
                        ));
                    }
                    let fields = match variant_obj.get("fields") {
                        None | Some(Value::Null) => Vec::new(),
                        Some(raw_fields) => parse_field_declarations(
                            raw_fields,
                            path,
                            &format!("{variant_context}.fields"),
                        )?,
                    };
                    variants.push((variant_name, fields));
                }
                RawTypeKind::Enum(variants)
            }
            "alias" => {
                require_keys(
                    entry,
                    &["kind", "type"],
                    &["kind", "type", "typeParams"],
                    path,
                    &context,
                )?;
                let target = require_string(
                    entry.get("type").unwrap_or(&Value::Null),
                    path,
                    &format!("{context}.type"),
                )?;
                RawTypeKind::Alias(target)
            }
            other => {
                return Err(error(
                    path,
                    format!(
                        "{context}.kind must be 'record', 'enum', or 'alias', got '{other}'"
                    ),
                ))
            }
        };
        raw_types.push(RawTypeDecl {
            name: name.clone(),
            type_params,
            kind,
        });
    }

    let schema = TypeSystemIndex::shared();
    let mut base_context = TypeContext::new();
    for decl in &raw_types {
        base_context.declare_nominal(&decl.name, decl.type_params.len());
    }
    let mut registry = NominalRegistry::new();
    let mut summaries = Vec::with_capacity(raw_types.len());
    for decl in raw_types {
        let name = decl.name;
        let context = format!("types.{name}");
        let mut type_context = base_context.clone();
        for param in &decl.type_params {
            type_context.declare_type_param(param.clone());
        }
        let parse_type = |text: &str, field_context: &str| -> Result<TypeSpec, CatalogError> {
            TypeSpec::parse_in_context(text.trim(), schema, &type_context)
                .map_err(|exc| error(path, format!("{field_context}: {}", exc.message)))
        };
        let (nominal_type, kind) = match decl.kind {
            RawTypeKind::Record(fields) => {
                let mut parsed_fields = Vec::with_capacity(fields.len());
                for (index, (field_name, type_name)) in fields.into_iter().enumerate() {
                    let field_context = format!("{context}.fields[{index}].type");
                    let parsed = parse_type(&type_name, &field_context)?;
                    parsed_fields.push((field_name, parsed));
                }
                (NominalType::Record { fields: parsed_fields }, TypeDeclKind::Record)
            }
            RawTypeKind::Enum(variants) => {
                let mut parsed_variants = Vec::with_capacity(variants.len());
                for (variant_index, (variant_name, fields)) in
                    variants.into_iter().enumerate()
                {
                    let mut parsed_fields = Vec::with_capacity(fields.len());
                    for (field_index, (field_name, type_name)) in
                        fields.into_iter().enumerate()
                    {
                        let field_context = format!(
                            "{context}.variants[{variant_index}].fields[{field_index}].type"
                        );
                        let parsed = parse_type(&type_name, &field_context)?;
                        parsed_fields.push((field_name, parsed));
                    }
                    parsed_variants.push((variant_name, parsed_fields));
                }
                (
                    NominalType::Enum {
                        variants: parsed_variants,
                    },
                    TypeDeclKind::Enum,
                )
            }
            RawTypeKind::Alias(type_name) => {
                let parsed = parse_type(&type_name, &format!("{context}.type"))?;
                (NominalType::Alias(parsed), TypeDeclKind::Alias)
            }
        };
        registry
            .declare(name.clone(), decl.type_params.clone(), nominal_type)
            .map_err(|exc| error(path, format!("{context}: {}", exc.message)))?;
        summaries.push(TypeDeclarationSummary {
            name,
            kind,
            type_params: decl.type_params,
        });
    }
    Ok((registry, summaries))
}

fn schema_type_name_conflicts(name: &str) -> bool {
    is_reserved_type_name(name)
}

fn normalize_contract_type(
    text: &str,
    path: &Path,
    context: &str,
    registry: &NominalRegistry,
    type_params: &[String],
) -> Result<String, CatalogError> {
    let schema = TypeSystemIndex::shared();
    let type_context = registry.type_context_with_params(type_params.iter().cloned());
    let parsed = TypeSpec::parse_in_context(text.trim(), schema, &type_context)
        .map_err(|exc| error(path, format!("{context}: {}", exc.message)))?;
    Ok(format_type(&parsed))
}

fn normalize_intrinsic_constraints(
    intrinsic: &IntrinsicSpec,
) -> BTreeMap<String, Vec<String>> {
    let schema = TypeSystemIndex::shared();
    let context = TypeContext::with_type_params(intrinsic.type_params.iter().cloned());
    intrinsic
        .type_constraints
        .iter()
        .map(|(param, values)| {
            let normalized = values
                .iter()
                .map(|text| {
                    TypeSpec::parse_in_context(text.trim(), schema, &context)
                        .map(|spec| format_type(&spec))
                        .unwrap_or_else(|_| text.clone())
                })
                .collect();
            (param.clone(), normalized)
        })
        .collect()
}

fn format_canonical_pins(
    pins: &[IntrinsicPin],
    intrinsic: &IntrinsicSpec,
) -> Result<Vec<String>, CatalogError> {
    let schema = TypeSystemIndex::shared();
    let context = TypeContext::with_type_params(intrinsic.type_params.iter().cloned());
    let mut formatted = Vec::with_capacity(pins.len());
    for pin in pins {
        let parsed = TypeSpec::parse_in_context(pin.type_name.trim(), schema, &context)
            .map_err(|exc| {
                CatalogError::new(format!(
                    "built-in intrinsic '{}' has invalid schema pin type '{}': {}",
                    intrinsic.intrinsic, pin.type_name, exc.message
                ))
            })?;
        formatted.push(format!("{}: {}", pin.name, format_type(&parsed)));
    }
    Ok(formatted)
}

fn format_project_pins(
    pins: &[PinSpec],
    path: &Path,
    context: &str,
    registry: &NominalRegistry,
    type_params: &[String],
) -> Result<Vec<String>, CatalogError> {
    let mut formatted = Vec::with_capacity(pins.len());
    for (index, pin) in pins.iter().enumerate() {
        let normalized = normalize_contract_type(
            &pin.type_name,
            path,
            &format!("{context}[{index}]"),
            registry,
            type_params,
        )?;
        formatted.push(format!("{}: {}", pin.name, normalized));
    }
    Ok(formatted)
}

#[allow(clippy::too_many_arguments)]
fn compare_primitive_pins(
    node_name: &str,
    side: &str,
    project_pins: &[PinSpec],
    canonical_pins: &[IntrinsicPin],
    intrinsic: &IntrinsicSpec,
    path: &Path,
    registry: &NominalRegistry,
    type_params: &[String],
) -> Result<(), CatalogError> {
    let expected = format_canonical_pins(canonical_pins, intrinsic)
        .map_err(|exc| error(path, exc.message))?;
    let actual = format_project_pins(
        project_pins,
        path,
        &format!("nodes.{node_name}.{side}"),
        registry,
        type_params,
    )?;
    if expected.len() != actual.len() {
        return Err(error(
            path,
            format!(
                "nodes.{node_name}: primitive node '{node_name}' intrinsic '{}' contract mismatch: {} expected [{}], got [{}]",
                intrinsic.intrinsic,
                side,
                expected.join(", "),
                actual.join(", ")
            ),
        ));
    }
    for (index, (expected_pin, actual_pin)) in
        expected.iter().zip(actual.iter()).enumerate()
    {
        if expected_pin != actual_pin {
            let (expected_name, expected_type) = expected_pin
                .split_once(": ")
                .unwrap_or((expected_pin.as_str(), ""));
            let (actual_name, actual_type) = actual_pin
                .split_once(": ")
                .unwrap_or((actual_pin.as_str(), ""));
            let detail = if expected_name != actual_name {
                format!(
                    "{side}[{index}].name: expected '{expected_name}', got '{actual_name}'"
                )
            } else {
                format!(
                    "{side}[{index}].type: expected '{expected_type}', got '{actual_type}'"
                )
            };
            return Err(error(
                path,
                format!(
                    "nodes.{node_name}: primitive node '{node_name}' intrinsic '{}' contract mismatch: {}",
                    intrinsic.intrinsic,
                    detail
                ),
            ));
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn validate_primitive_contract(
    node_name: &str,
    context: &str,
    path: &Path,
    intrinsic: &str,
    exec: &ExecSpec,
    inputs: &[PinSpec],
    outputs: &[PinSpec],
    type_params: &[String],
    type_constraints: &BTreeMap<String, Vec<String>>,
    effects: &[String],
    registry: &NominalRegistry,
) -> Result<(), CatalogError> {
    let intrinsics = IntrinsicsIndex::shared();
    let Some(canonical) = intrinsics.get(intrinsic) else {
        return Err(error(
            path,
            format!(
                "{context}: primitive node '{node_name}' references unknown intrinsic '{intrinsic}'"
            ),
        ));
    };
    let mismatch = |detail: String| {
        error(
            path,
            format!(
                "{context}: primitive node '{node_name}' intrinsic '{intrinsic}' contract mismatch: {detail}"
            ),
        )
    };
    if exec.inputs != canonical.exec.inputs || exec.outputs != canonical.exec.outputs {
        return Err(mismatch(format!(
            "exec expected in={}, out={}, got in={}, out={}",
            canonical.exec.inputs, canonical.exec.outputs, exec.inputs, exec.outputs
        )));
    }
    if type_params != canonical.type_params.as_slice() {
        return Err(mismatch(format!(
            "typeParams expected {:?}, got {:?}",
            canonical.type_params, type_params
        )));
    }
    let expected_constraints = normalize_intrinsic_constraints(canonical);
    if type_constraints != &expected_constraints {
        return Err(mismatch(format!(
            "typeConstraints expected {:?}, got {:?}",
            expected_constraints, type_constraints
        )));
    }
    if effects != canonical.effects.as_slice() {
        return Err(mismatch(format!(
            "effects expected {:?}, got {:?}",
            canonical.effects, effects
        )));
    }
    let _ = context;
    compare_primitive_pins(
        node_name,
        "inputs",
        inputs,
        &canonical.inputs,
        canonical,
        path,
        registry,
        type_params,
    )?;
    compare_primitive_pins(
        node_name,
        "outputs",
        outputs,
        &canonical.outputs,
        canonical,
        path,
        registry,
        type_params,
    )?;
    Ok(())
}

pub(super) fn parse_node_entry(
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
    let raw_kind = entry.get("kind").cloned().unwrap_or(Value::String("script".to_string()));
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
    let type_params = parse_type_params(entry.get("typeParams"), path, &context, types)?;
    let (exec_inputs, exec_outputs, exec_spec) = parse_exec(entry, path, &context)?;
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
            format!(
                "{context}.effects: pure nodes (exec 0/0) must not declare effects"
            ),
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
        validate_script_pin_types(
            &inputs,
            &outputs,
            path,
            &context,
            types,
            &type_params,
        )?;
        if language == "python" {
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
            validate_rust_node_contract(
                node_name,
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
        intrinsic: None,
        type_params,
        effects,
        invocation,
        type_constraints,
        types: types.clone(),
    })
}

#[derive(Debug, Clone)]
pub(super) struct ParsedCatalogDocument {
    pub nodes: serde_json::Map<String, Value>,
    pub types: NominalRegistry,
    pub type_declarations: Vec<TypeDeclarationSummary>,
}

struct DuplicateKeyCheck;

impl<'de> serde::Deserialize<'de> for DuplicateKeyCheck {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct CheckVisitor;

        impl<'de> serde::de::Visitor<'de> for CheckVisitor {
            type Value = DuplicateKeyCheck;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut seen: BTreeSet<String> = BTreeSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key.clone()) {
                        return Err(serde::de::Error::custom(format!(
                            "duplicate key '{key}'"
                        )));
                    }
                    let _ = map.next_value::<DuplicateKeyCheck>()?;
                }
                Ok(DuplicateKeyCheck)
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::SeqAccess<'de>,
            {
                while seq.next_element::<DuplicateKeyCheck>()?.is_some() {}
                Ok(DuplicateKeyCheck)
            }

            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(DuplicateKeyCheck)
            }
            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(DuplicateKeyCheck)
            }
            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(DuplicateKeyCheck)
            }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(DuplicateKeyCheck)
            }
            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                Ok(DuplicateKeyCheck)
            }
            fn visit_string<E>(self, _: String) -> Result<Self::Value, E> {
                Ok(DuplicateKeyCheck)
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(DuplicateKeyCheck)
            }
            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(DuplicateKeyCheck)
            }
            fn visit_some<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                DuplicateKeyCheck::deserialize(deserializer)
            }
        }

        deserializer.deserialize_any(CheckVisitor)
    }
}

pub(super) fn parse_catalog_document_value(
    path: &Path,
    data: &Value,
) -> Result<ParsedCatalogDocument, CatalogError> {
    let top = require_object(data, path, "catalog")?;
    if top.contains_key("interfaces") {
        return Err(error(
            path,
            "catalog field 'interfaces' is reserved: formal interfaces are a reserved extension and are not accepted in .saber schema v1",
        ));
    }
    let unknown: Vec<&str> = top
        .keys()
        .map(String::as_str)
        .filter(|key| !TOP_LEVEL_FIELDS.contains(key))
        .collect();
    if !unknown.is_empty() {
        return Err(error(
            path,
            format!("catalog has unknown field(s): {}", unknown.join(", ")),
        ));
    }
    if let Some(raw_version) = top.get("version") {
        if raw_version.as_u64() != Some(CATALOG_SCHEMA_VERSION as u64) {
            let rendered = serde_json::to_string(raw_version)
                .unwrap_or_else(|_| raw_version.to_string());
            return Err(error(
                path,
                format!(
                    "catalog-version: unsupported .saber catalog schema version {} (expected {})",
                    rendered, CATALOG_SCHEMA_VERSION
                ),
            ));
        }
    }
    if let Some(extensions) = top.get("extensions") {
        if !extensions.is_object() {
            return Err(error(path, "catalog.extensions must be an object"));
        }
    }
    let Some(raw_nodes) = top.get("nodes") else {
        return Err(error(
            path,
            "catalog is missing required field(s): nodes",
        ));
    };
    let Some(nodes_obj) = raw_nodes.as_object() else {
        return Err(error(path, "nodes must be an object"));
    };
    let (types, type_declarations) = parse_top_level_types(top.get("types"), path)?;
    Ok(ParsedCatalogDocument {
        nodes: nodes_obj.clone(),
        types,
        type_declarations,
    })
}

pub(super) fn read_catalog_document(path: &Path) -> Result<ParsedCatalogDocument, CatalogError> {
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
    if let Err(exc) = serde_json::from_str::<DuplicateKeyCheck>(&raw) {
        return Err(error(
            path,
            format!("invalid JSON: {exc}"),
        ));
    }
    parse_catalog_document_value(path, &data)
}
