//! Decoding of canonical protobuf node payloads with proto3-compatible defaults.

use std::collections::BTreeMap;

use crate::canonical::CanonicalValue;
use crate::nominal::NominalRegistry;
use crate::proto::{Reader, MAX_MESSAGE_BYTES, WIRE_FIXED64, WIRE_LENGTH_DELIMITED, WIRE_VARINT};
use crate::repr::py_repr_string;
use crate::types::{format_type, TypeSpec};

use super::{
    check_depth, coerce_boundary, resolve_aliases, wire_is_message, Direction, PayloadError,
    PinSchema,
};

pub(super) fn decode_pins(
    pins: &[PinSchema],
    data: &[u8],
    direction: Direction,
    types: &NominalRegistry,
) -> Result<Vec<CanonicalValue>, PayloadError> {
    if data.len() > MAX_MESSAGE_BYTES {
        return Err(PayloadError::new(format!(
            "cannot decode node {} payload: message exceeds {MAX_MESSAGE_BYTES} bytes",
            direction.label()
        )));
    }
    let mut reader = Reader::new(data);
    let mut scalar_values: Vec<Option<CanonicalValue>> = vec![None; pins.len()];
    let mut message_buffers: Vec<Option<Vec<u8>>> = vec![None; pins.len()];

    while let Some((field, wire)) = reader
        .read_tag()
        .map_err(|error| decode_payload_error(direction, error))?
    {
        if field >= 1 && field <= pins.len() as u32 {
            let index = (field - 1) as usize;
            let pin = &pins[index];
            let path = format!("{} '{}'", direction.label(), pin.name);
            if wire_is_message(types, &pin.spec, &path)? {
                if wire != WIRE_LENGTH_DELIMITED {
                    let resolved = resolve_aliases(types, &pin.spec, &path)?;
                    return Err(PayloadError::new(format!(
                        "{path}: expected length-delimited wire type for {}, got {wire}",
                        resolved.kind_name()
                    )));
                }
                let chunk = reader
                    .read_len()
                    .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
                match &mut message_buffers[index] {
                    Some(buffer) => buffer.extend_from_slice(chunk),
                    None => message_buffers[index] = Some(chunk.to_vec()),
                }
            } else {
                let resolved = resolve_aliases(types, &pin.spec, &path)?;
                let value = decode_scalar(&mut reader, wire, &resolved, &path)?;
                scalar_values[index] = Some(value);
            }
        } else {
            reader
                .skip(wire)
                .map_err(|error| decode_payload_error(direction, error))?;
        }
    }

    let mut output = Vec::with_capacity(pins.len());
    for (index, pin) in pins.iter().enumerate() {
        let path = format!("{} '{}'", direction.label(), pin.name);
        let resolved = resolve_aliases(types, &pin.spec, &path)?;
        let value = if wire_is_message(types, &pin.spec, &path)? {
            match &message_buffers[index] {
                Some(bytes) => decode_message_value(types, bytes, &pin.spec, &path, 0)?,
                None => match &resolved {
                    TypeSpec::List(_) => CanonicalValue::List(Vec::new()),
                    TypeSpec::Map(_) => CanonicalValue::Map(BTreeMap::new()),
                    TypeSpec::Value | TypeSpec::Dynamic => {
                        return Err(PayloadError::new(format!(
                            "{path}: missing value for type '{}'",
                            format_type(&resolved)
                        )))
                    }
                    TypeSpec::Nominal { name, .. } if name == "Value" => {
                        return Err(PayloadError::new(format!(
                            "{path}: missing value for type 'Value'"
                        )))
                    }
                    TypeSpec::Nominal { .. } => {
                        return Err(PayloadError::new(format!(
                            "{path}: missing value for type '{}'",
                            format_type(&resolved)
                        )))
                    }
                    _ => unreachable!(),
                },
            }
        } else if let Some(value) = scalar_values[index].take() {
            value
        } else {
            default_scalar(&resolved)
        };
        let value = if pin.spec.contains_nominal() {
            coerce_boundary(types, &value, &pin.spec, &path)?
        } else {
            value
        };
        output.push(value);
    }
    Ok(output)
}

fn decode_payload_error(direction: Direction, error: crate::proto::ProtoError) -> PayloadError {
    PayloadError::new(format!(
        "cannot decode node {} payload: {}",
        direction.label(),
        error
    ))
}

fn default_scalar(spec: &TypeSpec) -> CanonicalValue {
    match spec {
        TypeSpec::Bool => CanonicalValue::Bool(false),
        TypeSpec::Int => CanonicalValue::Int(0),
        TypeSpec::Float => CanonicalValue::Float(0.0),
        TypeSpec::String => CanonicalValue::String(String::new()),
        TypeSpec::Bytes => CanonicalValue::Bytes(Vec::new()),
        _ => CanonicalValue::Null,
    }
}

fn decode_scalar(
    reader: &mut Reader<'_>,
    wire: u8,
    spec: &TypeSpec,
    path: &str,
) -> Result<CanonicalValue, PayloadError> {
    match spec {
        TypeSpec::Bool => {
            if wire != WIRE_VARINT {
                return Err(PayloadError::new(format!(
                    "{path}: expected varint wire type for bool, got {wire}"
                )));
            }
            let value = reader
                .read_varint()
                .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
            Ok(CanonicalValue::Bool(value != 0))
        }
        TypeSpec::Int => {
            if wire != WIRE_VARINT {
                return Err(PayloadError::new(format!(
                    "{path}: expected varint wire type for int, got {wire}"
                )));
            }
            let value = reader
                .read_varint()
                .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
            Ok(CanonicalValue::Int(crate::proto::zigzag_decode(value)))
        }
        TypeSpec::Float => {
            if wire != WIRE_FIXED64 {
                return Err(PayloadError::new(format!(
                    "{path}: expected fixed64 wire type for float, got {wire}"
                )));
            }
            let bits = reader
                .read_fixed64()
                .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
            let value = f64::from_bits(bits);
            if !value.is_finite() {
                return Err(PayloadError::new(format!(
                    "{path}: non-finite float is not canonical"
                )));
            }
            Ok(CanonicalValue::Float(value))
        }
        TypeSpec::String => {
            if wire != WIRE_LENGTH_DELIMITED {
                return Err(PayloadError::new(format!(
                    "{path}: expected length-delimited wire type for string, got {wire}"
                )));
            }
            let bytes = reader
                .read_len()
                .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
            let text = String::from_utf8(bytes.to_vec()).map_err(|error| {
                PayloadError::new(format!("{path}: invalid UTF-8 string: {error}"))
            })?;
            Ok(CanonicalValue::String(text))
        }
        TypeSpec::Bytes => {
            if wire != WIRE_LENGTH_DELIMITED {
                return Err(PayloadError::new(format!(
                    "{path}: expected length-delimited wire type for bytes, got {wire}"
                )));
            }
            let bytes = reader
                .read_len()
                .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
            Ok(CanonicalValue::Bytes(bytes.to_vec()))
        }
        _ => Err(PayloadError::new(format!(
            "{path}: unsupported scalar type {}",
            spec.kind_name()
        ))),
    }
}

fn decode_message_value(
    types: &NominalRegistry,
    bytes: &[u8],
    spec: &TypeSpec,
    path: &str,
    depth: usize,
) -> Result<CanonicalValue, PayloadError> {
    check_depth(depth, path)?;
    let resolved = resolve_aliases(types, spec, path)?;
    match resolved {
        TypeSpec::Value | TypeSpec::Dynamic => decode_any(bytes, path, depth),
        TypeSpec::List(item_spec) => decode_list(types, &item_spec, bytes, path, depth),
        TypeSpec::Map(value_spec) => decode_map(types, &value_spec, bytes, path, depth),
        TypeSpec::Nominal { .. } => decode_any(bytes, path, depth),
        _ => Err(PayloadError::new(format!(
            "{path}: unsupported message type {}",
            resolved.kind_name()
        ))),
    }
}

fn decode_list(
    types: &NominalRegistry,
    item_spec: &TypeSpec,
    bytes: &[u8],
    path: &str,
    depth: usize,
) -> Result<CanonicalValue, PayloadError> {
    let mut reader = Reader::new(bytes);
    let mut items = Vec::new();
    let mut index = 0usize;
    let resolved_item = resolve_aliases(types, item_spec, path)?;
    while let Some((field, wire)) = reader
        .read_tag()
        .map_err(|error| PayloadError::new(format!("{path}: {error}")))?
    {
        if field != 1 {
            reader
                .skip(wire)
                .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
            continue;
        }
        let item_path = format!("{path}[{index}]");
        match &resolved_item {
            TypeSpec::Bool | TypeSpec::Int => match wire {
                WIRE_VARINT => {
                    let raw = reader
                        .read_varint()
                        .map_err(|error| PayloadError::new(format!("{item_path}: {error}")))?;
                    items.push(if matches!(resolved_item, TypeSpec::Bool) {
                        CanonicalValue::Bool(raw != 0)
                    } else {
                        CanonicalValue::Int(crate::proto::zigzag_decode(raw))
                    });
                    index += 1;
                }
                WIRE_LENGTH_DELIMITED => {
                    let packed = reader
                        .read_len()
                        .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
                    let mut packed_reader = Reader::new(packed);
                    while !packed_reader.is_empty() {
                        let raw = packed_reader
                            .read_varint()
                            .map_err(|error| PayloadError::new(format!("{item_path}: {error}")))?;
                        items.push(if matches!(resolved_item, TypeSpec::Bool) {
                            CanonicalValue::Bool(raw != 0)
                        } else {
                            CanonicalValue::Int(crate::proto::zigzag_decode(raw))
                        });
                        index += 1;
                    }
                }
                other => {
                    return Err(PayloadError::new(format!(
                        "{item_path}: expected varint or packed wire type for {}, got {other}",
                        resolved_item.kind_name()
                    )))
                }
            },
            TypeSpec::Float => match wire {
                WIRE_FIXED64 => {
                    let bits = reader
                        .read_fixed64()
                        .map_err(|error| PayloadError::new(format!("{item_path}: {error}")))?;
                    let value = f64::from_bits(bits);
                    if !value.is_finite() {
                        return Err(PayloadError::new(format!(
                            "{item_path}: non-finite float is not canonical"
                        )));
                    }
                    items.push(CanonicalValue::Float(value));
                    index += 1;
                }
                WIRE_LENGTH_DELIMITED => {
                    let packed = reader
                        .read_len()
                        .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
                    if packed.len() % 8 != 0 {
                        return Err(PayloadError::new(format!(
                            "{path}: packed double field has invalid length"
                        )));
                    }
                    let mut packed_reader = Reader::new(packed);
                    while !packed_reader.is_empty() {
                        let bits = packed_reader
                            .read_fixed64()
                            .map_err(|error| PayloadError::new(format!("{item_path}: {error}")))?;
                        let value = f64::from_bits(bits);
                        if !value.is_finite() {
                            return Err(PayloadError::new(format!(
                                "{item_path}: non-finite float is not canonical"
                            )));
                        }
                        items.push(CanonicalValue::Float(value));
                        index += 1;
                    }
                }
                other => {
                    return Err(PayloadError::new(format!(
                        "{item_path}: expected fixed64 or packed wire type for float, got {other}"
                    )))
                }
            },
            TypeSpec::String | TypeSpec::Bytes => {
                let value = decode_scalar(&mut reader, wire, &resolved_item, &item_path)?;
                items.push(value);
                index += 1;
            }
            TypeSpec::List(_)
            | TypeSpec::Map(_)
            | TypeSpec::Value
            | TypeSpec::Dynamic
            | TypeSpec::Nominal { .. } => {
                if wire != WIRE_LENGTH_DELIMITED {
                    return Err(PayloadError::new(format!(
                        "{item_path}: expected length-delimited wire type for {}, got {wire}",
                        resolved_item.kind_name()
                    )));
                }
                let nested = reader
                    .read_len()
                    .map_err(|error| PayloadError::new(format!("{item_path}: {error}")))?;
                let value = decode_message_value(types, nested, item_spec, &item_path, depth + 1)?;
                items.push(value);
                index += 1;
            }
            TypeSpec::Resource(_) => {
                return Err(PayloadError::new(format!(
                    "{path}: resource type cannot cross script/protobuf boundaries"
                )))
            }
        }
    }
    Ok(CanonicalValue::List(items))
}

fn decode_map(
    types: &NominalRegistry,
    value_spec: &TypeSpec,
    bytes: &[u8],
    path: &str,
    depth: usize,
) -> Result<CanonicalValue, PayloadError> {
    let mut reader = Reader::new(bytes);
    let mut map = BTreeMap::new();
    while let Some((field, wire)) = reader
        .read_tag()
        .map_err(|error| PayloadError::new(format!("{path}: {error}")))?
    {
        if field != 1 {
            reader
                .skip(wire)
                .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
            continue;
        }
        if wire != WIRE_LENGTH_DELIMITED {
            return Err(PayloadError::new(format!(
                "{path}: expected length-delimited wire type for map entry, got {wire}"
            )));
        }
        let entry = reader
            .read_len()
            .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
        let (key, value) = decode_map_entry(types, entry, value_spec, path, depth)?;
        map.insert(key, value);
    }
    Ok(CanonicalValue::Map(map))
}

fn decode_map_entry(
    types: &NominalRegistry,
    bytes: &[u8],
    value_spec: &TypeSpec,
    path: &str,
    depth: usize,
) -> Result<(String, CanonicalValue), PayloadError> {
    let resolved = resolve_aliases(types, value_spec, path)?;
    let is_message = wire_is_message(types, value_spec, path)?;
    let mut reader = Reader::new(bytes);
    let mut key = String::new();
    let mut scalar_value: Option<CanonicalValue> = None;
    let mut message_value: Option<Vec<u8>> = None;
    let mut message_value_present = false;
    while let Some((field, wire)) = reader
        .read_tag()
        .map_err(|error| PayloadError::new(format!("{path}: {error}")))?
    {
        match field {
            1 => {
                if wire != WIRE_LENGTH_DELIMITED {
                    return Err(PayloadError::new(format!(
                        "{path}: expected length-delimited wire type for map key, got {wire}"
                    )));
                }
                let raw = reader
                    .read_len()
                    .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
                key = String::from_utf8(raw.to_vec()).map_err(|error| {
                    PayloadError::new(format!("{path}: invalid UTF-8 string: {error}"))
                })?;
            }
            2 => {
                let item_path = format!("{path}[{}]", py_repr_string(&key));
                if is_message {
                    if wire != WIRE_LENGTH_DELIMITED {
                        return Err(PayloadError::new(format!(
                            "{item_path}: expected length-delimited wire type for {}, got {wire}",
                            resolved.kind_name()
                        )));
                    }
                    let chunk = reader
                        .read_len()
                        .map_err(|error| PayloadError::new(format!("{item_path}: {error}")))?;
                    match &mut message_value {
                        Some(buffer) => buffer.extend_from_slice(chunk),
                        None => message_value = Some(chunk.to_vec()),
                    }
                    message_value_present = true;
                } else {
                    let item_path = format!("{path}[{}]", py_repr_string(&key));
                    let value = decode_scalar(&mut reader, wire, &resolved, &item_path)?;
                    scalar_value = Some(value);
                }
            }
            _ => reader
                .skip(wire)
                .map_err(|error| PayloadError::new(format!("{path}: {error}")))?,
        }
    }
    let value = if is_message {
        let item_path = format!("{path}[{}]", py_repr_string(&key));
        if message_value_present {
            decode_message_value(
                types,
                message_value.as_deref().unwrap_or(&[]),
                value_spec,
                &item_path,
                depth + 1,
            )?
        } else {
            match &resolved {
                TypeSpec::Value | TypeSpec::Dynamic => {
                    return Err(PayloadError::new(format!(
                        "{item_path}: empty '{}' value",
                        format_type(&resolved)
                    )))
                }
                TypeSpec::List(_) => CanonicalValue::List(Vec::new()),
                TypeSpec::Map(_) => CanonicalValue::Map(BTreeMap::new()),
                TypeSpec::Nominal { .. } => {
                    return Err(PayloadError::new(format!(
                        "{item_path}: empty '{}' value",
                        format_type(&resolved)
                    )))
                }
                _ => unreachable!(),
            }
        }
    } else {
        scalar_value.unwrap_or_else(|| default_scalar(&resolved))
    };
    Ok((key, value))
}

pub(super) fn decode_any(
    bytes: &[u8],
    path: &str,
    depth: usize,
) -> Result<CanonicalValue, PayloadError> {
    check_depth(depth, path)?;
    let mut reader = Reader::new(bytes);
    let mut result: Option<CanonicalValue> = None;
    while let Some((field, wire)) = reader
        .read_tag()
        .map_err(|error| PayloadError::new(format!("{path}: {error}")))?
    {
        match field {
            1 => {
                require_wire(wire, WIRE_VARINT, "null_value", path)?;
                reader
                    .read_varint()
                    .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
                result = Some(CanonicalValue::Null);
            }
            2 => {
                require_wire(wire, WIRE_VARINT, "bool_value", path)?;
                let raw = reader
                    .read_varint()
                    .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
                result = Some(CanonicalValue::Bool(raw != 0));
            }
            3 => {
                require_wire(wire, WIRE_VARINT, "int_value", path)?;
                let raw = reader
                    .read_varint()
                    .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
                result = Some(CanonicalValue::Int(crate::proto::zigzag_decode(raw)));
            }
            4 => {
                require_wire(wire, WIRE_FIXED64, "float_value", path)?;
                let bits = reader
                    .read_fixed64()
                    .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
                let value = f64::from_bits(bits);
                if !value.is_finite() {
                    return Err(PayloadError::new(format!(
                        "{path}: non-finite float is not canonical"
                    )));
                }
                result = Some(CanonicalValue::Float(value));
            }
            5 => {
                require_wire(wire, WIRE_LENGTH_DELIMITED, "string_value", path)?;
                let raw = reader
                    .read_len()
                    .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
                let text = String::from_utf8(raw.to_vec()).map_err(|error| {
                    PayloadError::new(format!("{path}: invalid UTF-8 string: {error}"))
                })?;
                result = Some(CanonicalValue::String(text));
            }
            6 => {
                require_wire(wire, WIRE_LENGTH_DELIMITED, "list_value", path)?;
                let nested = reader
                    .read_len()
                    .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
                let decoded = decode_any_list(nested, path, depth + 1)?;
                result = Some(match result {
                    Some(CanonicalValue::List(mut items)) => {
                        if let CanonicalValue::List(more) = decoded {
                            items.extend(more);
                        }
                        CanonicalValue::List(items)
                    }
                    _ => decoded,
                });
            }
            7 => {
                require_wire(wire, WIRE_LENGTH_DELIMITED, "map_value", path)?;
                let nested = reader
                    .read_len()
                    .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
                let decoded = decode_any_map(nested, path, depth + 1)?;
                result = Some(match result {
                    Some(CanonicalValue::Map(mut entries)) => {
                        if let CanonicalValue::Map(more) = decoded {
                            entries.extend(more);
                        }
                        CanonicalValue::Map(entries)
                    }
                    _ => decoded,
                });
            }
            8 => {
                require_wire(wire, WIRE_LENGTH_DELIMITED, "bytes_value", path)?;
                let raw = reader
                    .read_len()
                    .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
                result = Some(CanonicalValue::Bytes(raw.to_vec()));
            }
            _ => reader
                .skip(wire)
                .map_err(|error| PayloadError::new(format!("{path}: {error}")))?,
        }
    }
    result.ok_or_else(|| PayloadError::new(format!("{path}: empty 'Value' value")))
}

fn require_wire(wire: u8, expected: u8, field: &str, path: &str) -> Result<(), PayloadError> {
    if wire != expected {
        return Err(PayloadError::new(format!(
            "{path}: {field} has wrong wire type {wire} (expected {expected})"
        )));
    }
    Ok(())
}

fn decode_any_list(bytes: &[u8], path: &str, depth: usize) -> Result<CanonicalValue, PayloadError> {
    check_depth(depth, path)?;
    let mut reader = Reader::new(bytes);
    let mut items = Vec::new();
    while let Some((field, wire)) = reader
        .read_tag()
        .map_err(|error| PayloadError::new(format!("{path}: {error}")))?
    {
        if field == 1 {
            require_wire(wire, WIRE_LENGTH_DELIMITED, "ValueList.values", path)?;
            let nested = reader
                .read_len()
                .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
            items.push(decode_any(nested, path, depth)?);
        } else {
            reader
                .skip(wire)
                .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
        }
    }
    Ok(CanonicalValue::List(items))
}

fn decode_any_map(bytes: &[u8], path: &str, depth: usize) -> Result<CanonicalValue, PayloadError> {
    check_depth(depth, path)?;
    let mut reader = Reader::new(bytes);
    let mut entries = BTreeMap::new();
    while let Some((field, wire)) = reader
        .read_tag()
        .map_err(|error| PayloadError::new(format!("{path}: {error}")))?
    {
        if field == 1 {
            require_wire(wire, WIRE_LENGTH_DELIMITED, "ValueMap.entries", path)?;
            let entry = reader
                .read_len()
                .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
            let (key, value) = decode_any_entry(entry, path, depth)?;
            entries.insert(key, value);
        } else {
            reader
                .skip(wire)
                .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
        }
    }
    Ok(CanonicalValue::Map(entries))
}

fn decode_any_entry(
    bytes: &[u8],
    path: &str,
    depth: usize,
) -> Result<(String, CanonicalValue), PayloadError> {
    let mut reader = Reader::new(bytes);
    let mut key = String::new();
    let mut value_bytes: Option<Vec<u8>> = None;
    while let Some((field, wire)) = reader
        .read_tag()
        .map_err(|error| PayloadError::new(format!("{path}: {error}")))?
    {
        match field {
            1 => {
                require_wire(wire, WIRE_LENGTH_DELIMITED, "ValueMapEntry.key", path)?;
                let raw = reader
                    .read_len()
                    .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
                key = String::from_utf8(raw.to_vec()).map_err(|error| {
                    PayloadError::new(format!("{path}: invalid UTF-8 string: {error}"))
                })?;
            }
            2 => {
                require_wire(wire, WIRE_LENGTH_DELIMITED, "ValueMapEntry.value", path)?;
                let chunk = reader
                    .read_len()
                    .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
                match &mut value_bytes {
                    Some(buffer) => buffer.extend_from_slice(chunk),
                    None => value_bytes = Some(chunk.to_vec()),
                }
            }
            _ => reader
                .skip(wire)
                .map_err(|error| PayloadError::new(format!("{path}: {error}")))?,
        }
    }
    let entry_path = format!("{path}[{}]", py_repr_string(&key));
    let value = decode_any(value_bytes.as_deref().unwrap_or(&[]), &entry_path, depth)?;
    Ok((key, value))
}
