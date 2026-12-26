//! Encoding of node input/output payloads into canonical protobuf bytes.

use crate::canonical::{coerce_canonical_value, CanonicalValue};
use crate::proto::Writer;
use crate::repr::py_repr_string;
use crate::types::{format_type, TypeSpec};

use super::{check_depth, Direction, PayloadError, PinSchema};

pub(super) fn encode_pins(
    pins: &[PinSchema],
    values: &[CanonicalValue],
    direction: Direction,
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
        let canonical = coerce_canonical_value(value, &pin.spec, &path)?;
        encode_singular(&mut writer, field, &pin.spec, &canonical, &path)?;
    }
    Ok(writer.into_bytes())
}

fn encode_singular(
    writer: &mut Writer,
    field: u32,
    spec: &TypeSpec,
    value: &CanonicalValue,
    path: &str,
) -> Result<(), PayloadError> {
    if spec.is_message() {
        let bytes = encode_message_value(spec, value, path, 0)?;
        writer.write_bytes_field(field, &bytes);
        return Ok(());
    }
    if value.is_default_scalar() {
        return Ok(());
    }
    encode_scalar_field(writer, field, spec, value, path)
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
        (TypeSpec::Bytes, CanonicalValue::Bytes(value)) => {
            writer.write_bytes_field(field, value)
        }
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
    spec: &TypeSpec,
    value: &CanonicalValue,
    path: &str,
    depth: usize,
) -> Result<Vec<u8>, PayloadError> {
    check_depth(depth, path)?;
    match spec {
        TypeSpec::Any => encode_any(value, path, depth),
        TypeSpec::List(item_spec) => encode_list(item_spec, value, path, depth),
        TypeSpec::Map(value_spec) => encode_map(value_spec, value, path, depth),
        _ => Err(PayloadError::new(format!(
            "{path}: unsupported message type {}",
            spec.kind_name()
        ))),
    }
}

fn encode_any(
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
        CanonicalValue::Bytes(_) => {
            return Err(PayloadError::new(format!(
                "{path}: value of type bytes is not JSON-compatible for type 'any'"
            )))
        }
    }
    Ok(writer.into_bytes())
}

fn encode_list(
    item_spec: &TypeSpec,
    value: &CanonicalValue,
    path: &str,
    depth: usize,
) -> Result<Vec<u8>, PayloadError> {
    let CanonicalValue::List(items) = value else {
        return Err(PayloadError::new(format!(
            "{path}: expected list value"
        )));
    };
    let mut writer = Writer::new();
    for (index, item) in items.iter().enumerate() {
        let item_path = format!("{path}[{index}]");
        if item_spec.is_message() {
            let bytes = encode_message_value(item_spec, item, &item_path, depth + 1)?;
            writer.write_bytes_field(1, &bytes);
        } else {
            encode_scalar_field(&mut writer, 1, item_spec, item, &item_path)?;
        }
    }
    Ok(writer.into_bytes())
}

fn encode_map(
    value_spec: &TypeSpec,
    value: &CanonicalValue,
    path: &str,
    depth: usize,
) -> Result<Vec<u8>, PayloadError> {
    let CanonicalValue::Map(entries) = value else {
        return Err(PayloadError::new(format!(
            "{path}: expected map value"
        )));
    };
    let mut writer = Writer::new();
    for (key, item) in entries {
        let item_path = format!("{path}[{}]", py_repr_string(key));
        let mut entry_writer = Writer::new();
        if !key.is_empty() {
            entry_writer.write_string_field(1, key);
        }
        if value_spec.is_message() {
            let bytes = encode_message_value(value_spec, item, &item_path, depth + 1)?;
            if !bytes.is_empty() {
                entry_writer.write_bytes_field(2, &bytes);
            }
        } else if !item.is_default_scalar() {
            encode_scalar_field(&mut entry_writer, 2, value_spec, item, &item_path)?;
        }
        writer.write_bytes_field(1, entry_writer.as_bytes());
    }
    Ok(writer.into_bytes())
}

