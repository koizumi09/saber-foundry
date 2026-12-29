//! Encoding of node input/output payloads into canonical protobuf bytes.

use std::collections::BTreeMap;

use crate::canonical::CanonicalValue;
use crate::nominal::{NominalRegistry, NominalType};
use crate::proto::Writer;
use crate::repr::py_repr_string;
use crate::types::{format_type, TypeSpec};

use super::{
    check_depth, coerce_boundary, resolve_aliases, wire_is_message, Direction, PayloadError,
    PinSchema,
};

pub(super) fn encode_pins(
    pins: &[PinSchema],
    values: &[CanonicalValue],
    direction: Direction,
    types: &NominalRegistry,
) -> Result<Vec<u8>, PayloadError> {
    if values.len() != pins.len() {
        return Err(match direction {
            Direction::Input => PayloadError::new(format!(
                "node expects {} input value(s) but got {}",
                pins.len(),
                values.len()
            )),
            Direction::Output => PayloadError::new(format!(
                "node produces {} output value(s) but got {}",
                pins.len(),
                values.len()
            )),
        });
    }
    let mut writer = Writer::new();
    for (index, (pin, value)) in pins.iter().zip(values.iter()).enumerate() {
        let field = (index + 1) as u32;
        let path = format!("{} '{}'", direction.label(), pin.name);
        let canonical = coerce_boundary(types, value, &pin.spec, &path)?;
        if wire_is_message(types, &pin.spec, &path)? {
            let bytes = encode_message_value(types, &pin.spec, &canonical, &path, 0)?;
            writer.write_bytes_field(field, &bytes);
        } else {
            let resolved = resolve_aliases(types, &pin.spec, &path)?;
            if canonical.is_default_scalar() {
                continue;
            }
            encode_scalar_field(&mut writer, field, &resolved, &canonical, &path)?;
        }
    }
    Ok(writer.into_bytes())
}

fn encode_scalar_field(
    writer: &mut Writer,
    field: u32,
    spec: &TypeSpec,
    value: &CanonicalValue,
    path: &str,
) -> Result<(), PayloadError> {
    match (spec, value) {
        (TypeSpec::Bool, CanonicalValue::Bool(value)) => writer.write_bool_field(field, *value),
        (TypeSpec::Int, CanonicalValue::Int(value)) => writer.write_sint64_field(field, *value),
        (TypeSpec::Float, CanonicalValue::Float(value)) => {
            if !value.is_finite() {
                return Err(PayloadError::new(format!(
                    "{path}: non-finite float is not canonical"
                )));
            }
            writer.write_f64_field(field, *value);
        }
        (TypeSpec::String, CanonicalValue::String(value)) => {
            writer.write_string_field(field, value)
        }
        (TypeSpec::Bytes, CanonicalValue::Bytes(value)) => writer.write_bytes_field(field, value),
        _ => {
            return Err(PayloadError::new(format!(
                "{path}: cannot encode {} as {}",
                value.type_name(),
                format_type(spec)
            )))
        }
    }
    Ok(())
}

fn encode_message_value(
    types: &NominalRegistry,
    spec: &TypeSpec,
    value: &CanonicalValue,
    path: &str,
    depth: usize,
) -> Result<Vec<u8>, PayloadError> {
    check_depth(depth, path)?;
    let resolved = resolve_aliases(types, spec, path)?;
    match resolved {
        TypeSpec::Value | TypeSpec::Dynamic => encode_any(value, path, depth),
        TypeSpec::List(item_spec) => encode_list(types, &item_spec, value, path, depth),
        TypeSpec::Map(value_spec) => encode_map(types, &value_spec, value, path, depth),
        TypeSpec::Nominal { .. } => encode_any_spec(types, &resolved, value, path, depth),
        _ => Err(PayloadError::new(format!(
            "{path}: unsupported message type {}",
            resolved.kind_name()
        ))),
    }
}

pub(super) fn encode_any(
    value: &CanonicalValue,
    path: &str,
    depth: usize,
) -> Result<Vec<u8>, PayloadError> {
    let mut writer = Writer::new();
    match value {
        CanonicalValue::Null => writer.write_bool_field(1, true),
        CanonicalValue::Bool(value) => writer.write_bool_field(2, *value),
        CanonicalValue::Int(value) => writer.write_sint64_field(3, *value),
        CanonicalValue::Float(value) => {
            if !value.is_finite() {
                return Err(PayloadError::new(format!(
                    "{path}: non-finite float is not JSON-compatible"
                )));
            }
            writer.write_f64_field(4, *value);
        }
        CanonicalValue::String(value) => writer.write_string_field(5, value),
        CanonicalValue::List(items) => {
            check_depth(depth + 1, path)?;
            let mut list_writer = Writer::new();
            for item in items {
                let item_bytes = encode_any(item, path, depth + 1)?;
                list_writer.write_bytes_field(1, &item_bytes);
            }
            writer.write_bytes_field(6, list_writer.as_bytes());
        }
        CanonicalValue::Map(entries) => {
            check_depth(depth + 1, path)?;
            let mut map_writer = Writer::new();
            for (key, item) in entries {
                let mut entry_writer = Writer::new();
                if !key.is_empty() {
                    entry_writer.write_string_field(1, key);
                }
                let item_bytes = encode_any(item, path, depth + 1)?;
                entry_writer.write_bytes_field(2, &item_bytes);
                map_writer.write_bytes_field(1, entry_writer.as_bytes());
            }
            writer.write_bytes_field(7, map_writer.as_bytes());
        }
        CanonicalValue::Bytes(value) => writer.write_bytes_field(8, value),
    }
    Ok(writer.into_bytes())
}

fn encode_any_list_field(encoded_items: &[Vec<u8>]) -> Vec<u8> {
    let mut list_writer = Writer::new();
    for item_bytes in encoded_items {
        list_writer.write_bytes_field(1, item_bytes);
    }
    let mut writer = Writer::new();
    writer.write_bytes_field(6, list_writer.as_bytes());
    writer.into_bytes()
}

fn encode_any_map_field(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut map_writer = Writer::new();
    for (key, item_bytes) in entries {
        let mut entry_writer = Writer::new();
        if !key.is_empty() {
            entry_writer.write_string_field(1, key);
        }
        entry_writer.write_bytes_field(2, item_bytes);
        map_writer.write_bytes_field(1, entry_writer.as_bytes());
    }
    let mut writer = Writer::new();
    writer.write_bytes_field(7, map_writer.as_bytes());
    writer.into_bytes()
}

/// Encode a canonical value as a SaberAny subtree using the schema's nominal
/// declarations. Record fields are emitted in declaration order; enum payloads
/// are `{"tag", "fields"}` with variant fields in declaration order; aliases
/// are resolved transparently. `Value` and plain maps keep sorted-key order.
pub(super) fn encode_any_spec(
    types: &NominalRegistry,
    spec: &TypeSpec,
    value: &CanonicalValue,
    path: &str,
    depth: usize,
) -> Result<Vec<u8>, PayloadError> {
    check_depth(depth, path)?;
    let resolved = resolve_aliases(types, spec, path)?;
    match &resolved {
        TypeSpec::Bool
        | TypeSpec::Int
        | TypeSpec::Float
        | TypeSpec::String
        | TypeSpec::Bytes
        | TypeSpec::Value
        | TypeSpec::Dynamic => encode_any(value, path, depth),
        TypeSpec::List(item_spec) => {
            let CanonicalValue::List(items) = value else {
                return Err(PayloadError::new(format!(
                    "{path}: expected list value, got {}",
                    value.type_name()
                )));
            };
            check_depth(depth + 1, path)?;
            let mut encoded = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let item_path = format!("{path}[{index}]");
                encoded.push(encode_any_spec(
                    types,
                    item_spec,
                    item,
                    &item_path,
                    depth + 1,
                )?);
            }
            Ok(encode_any_list_field(&encoded))
        }
        TypeSpec::Map(value_spec) => {
            let CanonicalValue::Map(entries) = value else {
                return Err(PayloadError::new(format!(
                    "{path}: expected map value, got {}",
                    value.type_name()
                )));
            };
            check_depth(depth + 1, path)?;
            let mut encoded = Vec::with_capacity(entries.len());
            for (key, item) in entries {
                let item_path = format!("{path}[{}]", py_repr_string(key));
                encoded.push((
                    key.clone(),
                    encode_any_spec(types, value_spec, item, &item_path, depth + 1)?,
                ));
            }
            Ok(encode_any_map_field(&encoded))
        }
        TypeSpec::Nominal { name, args } => match name.as_str() {
            "Value" => encode_any(value, path, depth),
            "Result" => encode_result_any(types, args, value, path, depth),
            "Error" => encode_error_any(types, value, path, depth),
            _ => {
                let Some(entry) = types.get(name) else {
                    return Err(PayloadError::new(format!(
                        "{path}: unknown nominal type '{name}'"
                    )));
                };
                if entry.type_params.len() != args.len() {
                    return Err(PayloadError::new(format!(
                        "{path}: nominal type '{}' expects {} type argument(s), got {}",
                        name,
                        entry.type_params.len(),
                        args.len()
                    )));
                }
                let bindings: BTreeMap<String, TypeSpec> = entry
                    .type_params
                    .iter()
                    .cloned()
                    .zip(args.iter().cloned())
                    .collect();
                match &entry.decl {
                    NominalType::Alias(_) => Err(PayloadError::new(format!(
                        "{path}: unresolved nominal alias '{name}'"
                    ))),
                    NominalType::Record { fields } => {
                        let CanonicalValue::Map(entries) = value else {
                            return Err(PayloadError::new(format!(
                                "{path}: record '{name}' expects a map, got {}",
                                value.type_name()
                            )));
                        };
                        check_depth(depth + 1, path)?;
                        let mut encoded = Vec::with_capacity(fields.len());
                        for (field, field_spec) in fields {
                            let Some(field_value) = entries.get(field) else {
                                return Err(PayloadError::new(format!(
                                    "{path}: record '{name}' is missing field '{field}'"
                                )));
                            };
                            let substituted = field_spec.substitute(&bindings);
                            let field_path = format!("{path}.{field}");
                            encoded.push((
                                field.clone(),
                                encode_any_spec(
                                    types,
                                    &substituted,
                                    field_value,
                                    &field_path,
                                    depth + 1,
                                )?,
                            ));
                        }
                        Ok(encode_any_map_field(&encoded))
                    }
                    NominalType::Enum { variants } => {
                        encode_enum_any(types, name, variants, &bindings, value, path, depth)
                    }
                }
            }
        },
        TypeSpec::Queue(_) => Err(PayloadError::new(format!(
            "{path}: resource type cannot cross script/protobuf boundaries"
        ))),
    }
}

fn encode_enum_any(
    types: &NominalRegistry,
    name: &str,
    variants: &[(String, Vec<(String, TypeSpec)>)],
    bindings: &BTreeMap<String, TypeSpec>,
    value: &CanonicalValue,
    path: &str,
    depth: usize,
) -> Result<Vec<u8>, PayloadError> {
    let CanonicalValue::Map(entries) = value else {
        return Err(PayloadError::new(format!(
            "{path}: enum '{name}' expects a tagged map, got {}",
            value.type_name()
        )));
    };
    let Some(CanonicalValue::String(tag)) = entries.get("tag") else {
        return Err(PayloadError::new(format!(
            "{path}: enum '{name}' tagged map requires a string 'tag'"
        )));
    };
    let Some((_, variant_fields)) = variants.iter().find(|(variant, _)| variant == tag) else {
        return Err(PayloadError::new(format!(
            "{path}: enum '{name}' has unknown variant '{tag}'"
        )));
    };
    check_depth(depth + 1, path)?;
    let tag_value = CanonicalValue::String(tag.clone());
    let mut encoded = vec![(
        "tag".to_string(),
        encode_any(&tag_value, &format!("{path}.tag"), depth + 1)?,
    )];
    if !variant_fields.is_empty() {
        let Some(CanonicalValue::Map(field_map)) = entries.get("fields") else {
            return Err(PayloadError::new(format!(
                "{path}: enum '{name}' variant '{tag}' requires 'fields'"
            )));
        };
        let mut field_entries = Vec::with_capacity(variant_fields.len());
        for (field, field_spec) in variant_fields {
            let Some(field_value) = field_map.get(field) else {
                return Err(PayloadError::new(format!(
                    "{path}: enum '{name}' variant '{tag}' is missing field '{field}'"
                )));
            };
            let substituted = field_spec.substitute(bindings);
            let field_path = format!("{path}.{field}");
            field_entries.push((
                field.clone(),
                encode_any_spec(types, &substituted, field_value, &field_path, depth + 1)?,
            ));
        }
        encoded.push(("fields".to_string(), encode_any_map_field(&field_entries)));
    }
    Ok(encode_any_map_field(&encoded))
}

fn encode_result_any(
    types: &NominalRegistry,
    args: &[TypeSpec],
    value: &CanonicalValue,
    path: &str,
    depth: usize,
) -> Result<Vec<u8>, PayloadError> {
    let ok_type = args.first();
    let CanonicalValue::Map(entries) = value else {
        return Err(PayloadError::new(format!(
            "{path}: Result<T> expects a tagged map, got {}",
            value.type_name()
        )));
    };
    let Some(CanonicalValue::String(tag)) = entries.get("tag") else {
        return Err(PayloadError::new(format!(
            "{path}: Result<T> tagged map requires a string 'tag'"
        )));
    };
    let Some(CanonicalValue::Map(fields)) = entries.get("fields") else {
        return Err(PayloadError::new(format!(
            "{path}: Result<T> requires a 'fields' map"
        )));
    };
    check_depth(depth + 1, path)?;
    let tag_value = CanonicalValue::String(tag.clone());
    let mut encoded = vec![(
        "tag".to_string(),
        encode_any(&tag_value, &format!("{path}.tag"), depth + 1)?,
    )];
    let (field_name, field_bytes) = match tag.as_str() {
        "Ok" => {
            let Some(ok_spec) = ok_type else {
                return Err(PayloadError::new(format!(
                    "{path}: Result<T> requires one type argument"
                )));
            };
            let Some(field_value) = fields.get("value") else {
                return Err(PayloadError::new(format!(
                    "{path}: Result Ok variant requires field 'value'"
                )));
            };
            (
                "value",
                encode_any_spec(
                    types,
                    ok_spec,
                    field_value,
                    &format!("{path}.value"),
                    depth + 1,
                )?,
            )
        }
        "Err" => {
            let Some(field_value) = fields.get("error") else {
                return Err(PayloadError::new(format!(
                    "{path}: Result Err variant requires field 'error'"
                )));
            };
            let error_spec = TypeSpec::Nominal {
                name: "Error".to_string(),
                args: Vec::new(),
            };
            (
                "error",
                encode_any_spec(
                    types,
                    &error_spec,
                    field_value,
                    &format!("{path}.error"),
                    depth + 1,
                )?,
            )
        }
        other => {
            return Err(PayloadError::new(format!(
                "{path}: Result<T> has unknown variant '{other}'"
            )))
        }
    };
    encoded.push((
        "fields".to_string(),
        encode_any_map_field(&[(field_name.to_string(), field_bytes)]),
    ));
    Ok(encode_any_map_field(&encoded))
}

fn encode_error_any(
    types: &NominalRegistry,
    value: &CanonicalValue,
    path: &str,
    depth: usize,
) -> Result<Vec<u8>, PayloadError> {
    let CanonicalValue::Map(entries) = value else {
        return Err(PayloadError::new(format!(
            "{path}: Error expects a record/map, got {}",
            value.type_name()
        )));
    };
    check_depth(depth + 1, path)?;
    let mut encoded = Vec::new();
    for field in ["category", "code", "message"] {
        let Some(field_value) = entries.get(field) else {
            return Err(PayloadError::new(format!(
                "{path}: Error record is missing required field '{field}'"
            )));
        };
        encoded.push((
            field.to_string(),
            encode_any_spec(
                types,
                &TypeSpec::String,
                field_value,
                &format!("{path}.{field}"),
                depth + 1,
            )?,
        ));
    }
    if let Some(blame_value) = entries.get("blame") {
        let CanonicalValue::Map(blame_fields) = blame_value else {
            return Err(PayloadError::new(format!(
                "{path}: Error field 'blame' must be a map"
            )));
        };
        let mut blame_entries = Vec::new();
        for field in ["side", "node", "pin"] {
            if let Some(field_value) = blame_fields.get(field) {
                blame_entries.push((
                    field.to_string(),
                    encode_any_spec(
                        types,
                        &TypeSpec::String,
                        field_value,
                        &format!("{path}.blame.{field}"),
                        depth + 1,
                    )?,
                ));
            }
        }
        encoded.push(("blame".to_string(), encode_any_map_field(&blame_entries)));
    }
    if let Some(details_value) = entries.get("details") {
        let CanonicalValue::Map(details_fields) = details_value else {
            return Err(PayloadError::new(format!(
                "{path}: Error field 'details' must be a map"
            )));
        };
        let mut detail_entries = Vec::with_capacity(details_fields.len());
        for (key, item) in details_fields {
            detail_entries.push((
                key.clone(),
                encode_any_spec(
                    types,
                    &TypeSpec::Value,
                    item,
                    &format!("{path}.details[{key:?}]"),
                    depth + 1,
                )?,
            ));
        }
        encoded.push(("details".to_string(), encode_any_map_field(&detail_entries)));
    }
    for field in ["trace", "stack"] {
        if let Some(field_value) = entries.get(field) {
            encoded.push((
                field.to_string(),
                encode_any_spec(
                    types,
                    &TypeSpec::String,
                    field_value,
                    &format!("{path}.{field}"),
                    depth + 1,
                )?,
            ));
        }
    }
    Ok(encode_any_map_field(&encoded))
}

fn encode_list(
    types: &NominalRegistry,
    item_spec: &TypeSpec,
    value: &CanonicalValue,
    path: &str,
    depth: usize,
) -> Result<Vec<u8>, PayloadError> {
    let CanonicalValue::List(items) = value else {
        return Err(PayloadError::new(format!("{path}: expected list value")));
    };
    let mut writer = Writer::new();
    for (index, item) in items.iter().enumerate() {
        let item_path = format!("{path}[{index}]");
        if wire_is_message(types, item_spec, &item_path)? {
            let bytes = encode_message_value(types, item_spec, item, &item_path, depth + 1)?;
            writer.write_bytes_field(1, &bytes);
        } else {
            let resolved = resolve_aliases(types, item_spec, &item_path)?;
            let coerced = if item_spec.contains_nominal() {
                coerce_boundary(types, item, item_spec, &item_path)?
            } else {
                item.clone()
            };
            encode_scalar_field(&mut writer, 1, &resolved, &coerced, &item_path)?;
        }
    }
    Ok(writer.into_bytes())
}

fn encode_map(
    types: &NominalRegistry,
    value_spec: &TypeSpec,
    value: &CanonicalValue,
    path: &str,
    depth: usize,
) -> Result<Vec<u8>, PayloadError> {
    let CanonicalValue::Map(entries) = value else {
        return Err(PayloadError::new(format!("{path}: expected map value")));
    };
    let mut writer = Writer::new();
    for (key, item) in entries {
        let item_path = format!("{path}[{}]", py_repr_string(key));
        let mut entry_writer = Writer::new();
        if !key.is_empty() {
            entry_writer.write_string_field(1, key);
        }
        if wire_is_message(types, value_spec, &item_path)? {
            let bytes = encode_message_value(types, value_spec, item, &item_path, depth + 1)?;
            if !bytes.is_empty() {
                entry_writer.write_bytes_field(2, &bytes);
            }
        } else {
            let resolved = resolve_aliases(types, value_spec, &item_path)?;
            let coerced = if value_spec.contains_nominal() {
                coerce_boundary(types, item, value_spec, &item_path)?
            } else {
                item.clone()
            };
            if !coerced.is_default_scalar() {
                encode_scalar_field(&mut entry_writer, 2, &resolved, &coerced, &item_path)?;
            }
        }
        writer.write_bytes_field(1, entry_writer.as_bytes());
    }
    Ok(writer.into_bytes())
}
