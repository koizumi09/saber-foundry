//! Pin parsing and validation: pins, defaults, mocks, error pins, exec specs,
//! and script/Rust pin contracts.

use super::*;
use saber_wire::format_type;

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

pub(super) fn parse_pins(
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
                    format!("{pin_context}.default: resource types cannot have default values"),
                ));
            }
            if parsed_type.contains_dynamic() {
                return Err(error(
                    path,
                    format!(
                        "{pin_context}.default: the 'dynamic' pin type cannot have default values"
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
            if parsed_mock_type.contains_dynamic() {
                return Err(error(
                    path,
                    format!(
                        "{pin_context}.mock: the 'dynamic' pin type cannot have mock values"
                    ),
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

pub(super) fn parse_exec(
    entry: &serde_json::Map<String, Value>,
    path: &Path,
    context: &str,
) -> Result<ExecSpec, CatalogError> {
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
    Ok(ExecSpec {
        inputs: exec_in,
        outputs: exec_out,
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn parse_error_pin(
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
            format!("{error_context}.name '{error_name}' conflicts with an output pin name"),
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

pub(super) fn validate_script_pin_types(
    inputs: &[PinSpec],
    outputs: &[PinSpec],
    allow_dynamic: bool,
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
            let parsed =
                TypeSpec::parse_in_context(type_text, schema, &type_context).map_err(|exc| {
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
            if parsed.contains_dynamic() && !allow_dynamic {
                return Err(error(
                    path,
                    format!(
                        "{context}.{side}[{index}].type: the 'dynamic' pin type is only allowed on non-abstract Python script nodes"
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// Reject the `dynamic` pin type on node kinds/signatures where it is not
/// allowed (graph nodes, primitives, Rust scripts, and abstract nodes).
pub(super) fn validate_no_dynamic_pins(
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
            let parsed = TypeSpec::parse_in_context(pin.type_name.trim(), schema, &type_context)
                .map_err(|exc| {
                    error(
                        path,
                        format!("{context}.{side}[{index}].type: {}", exc.message),
                    )
                })?;
            if parsed.contains_dynamic() {
                return Err(error(
                    path,
                    format!(
                        "{context}.{side}[{index}].type: the 'dynamic' pin type is only allowed on non-abstract Python script nodes"
                    ),
                ));
            }
        }
    }
    Ok(())
}

pub(super) fn validate_rust_node_contract(
    node_name: &str,
    inputs: &[PinSpec],
    outputs: &[PinSpec],
    path: &Path,
    context: &str,
    registry: &NominalRegistry,
    type_params: &[String],
) -> Result<(), CatalogError> {
    if !is_identifier(node_name) || RUST_KEYWORDS.contains(&node_name) {
        return Err(error(
            path,
            format!(
                "{context}: Rust node name '{node_name}' must be a valid Rust function identifier"
            ),
        ));
    }
    validate_script_pin_types(inputs, outputs, false, path, context, registry, type_params)
}
