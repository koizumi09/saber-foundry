//! Schema-aware canonical protobuf codec for node input/output payloads.
//!
//! Pin ordinal `N` maps to field `pin_N = N` on `saber.NodeInput` /
//! `saber.NodeOutput`. Container and `any` helper messages mirror the wire
//! layout produced by the Python reference implementation in `types.py`.

use std::collections::BTreeMap;
use std::fmt;

use crate::canonical::{coerce_canonical_value, CanonicalError, CanonicalValue};
use crate::proto::{
    Reader, Writer, MAX_MESSAGE_BYTES, MAX_NESTING_DEPTH, WIRE_FIXED64,
    WIRE_LENGTH_DELIMITED, WIRE_VARINT,
};
use crate::types::{format_type, TypeSpec};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayloadError {
    pub message: String,
    pub exception_type: String,
}

impl PayloadError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            exception_type: "TypeError".to_string(),
        }
    }

    pub fn with_exception_type(
        message: impl Into<String>,
        exception_type: impl Into<String>,
    ) -> Self {
        Self {
            message: message.into(),
            exception_type: exception_type.into(),
        }
    }
}

impl fmt::Display for PayloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for PayloadError {}

impl From<CanonicalError> for PayloadError {
    fn from(error: CanonicalError) -> Self {
        Self {
            message: error.message,
            exception_type: error.exception_type,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinSchema {
    pub name: String,
    pub spec: TypeSpec,
}

impl PinSchema {
    pub fn new(name: impl Into<String>, spec: TypeSpec) -> Self {
        Self {
            name: name.into(),
            spec,
        }
    }

    pub fn from_type(name: impl Into<String>, type_name: &str) -> Result<Self, PayloadError> {
        let spec = TypeSpec::parse(type_name).map_err(|error| {
            PayloadError::with_exception_type(error.message, "TypeParseError")
        })?;
        Ok(Self::new(name, spec))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodePayloadSchema {
    pub input_pins: Vec<PinSchema>,
    pub output_pins: Vec<PinSchema>,
}

impl NodePayloadSchema {
    pub fn new(
        input_pins: Vec<PinSchema>,
        output_pins: Vec<PinSchema>,
    ) -> Result<Self, PayloadError> {
        for pin in input_pins.iter().chain(output_pins.iter()) {
            if pin.spec.contains_resource() {
                return Err(PayloadError::new(format!(
                    "resource type '{}' cannot cross script/protobuf boundaries",
                    format_type(&pin.spec)
                )));
            }
        }
        Ok(Self {
            input_pins,
            output_pins,
        })
    }

    pub fn from_type_pins(
        input_pins: &[(&str, &str)],
        output_pins: &[(&str, &str)],
    ) -> Result<Self, PayloadError> {
        let inputs = input_pins
            .iter()
            .map(|(name, type_name)| PinSchema::from_type(*name, type_name))
            .collect::<Result<Vec<_>, _>>()?;
        let outputs = output_pins
            .iter()
            .map(|(name, type_name)| PinSchema::from_type(*name, type_name))
            .collect::<Result<Vec<_>, _>>()?;
        Self::new(inputs, outputs)
    }

    pub fn encode_inputs(&self, values: &[CanonicalValue]) -> Result<Vec<u8>, PayloadError> {
        encode_pins(&self.input_pins, values, Direction::Input)
    }

    pub fn decode_inputs(&self, data: &[u8]) -> Result<Vec<CanonicalValue>, PayloadError> {
        decode_pins(&self.input_pins, data, Direction::Input)
    }

    pub fn encode_outputs(&self, values: &[CanonicalValue]) -> Result<Vec<u8>, PayloadError> {
        encode_pins(&self.output_pins, values, Direction::Output)
    }

    pub fn decode_outputs(&self, data: &[u8]) -> Result<Vec<CanonicalValue>, PayloadError> {
        decode_pins(&self.output_pins, data, Direction::Output)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Input,
    Output,
}

impl Direction {
    fn label(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Output => "output",
        }
    }
}

fn encode_pins(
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

fn check_depth(depth: usize, path: &str) -> Result<(), PayloadError> {
    if depth > MAX_NESTING_DEPTH {
        return Err(PayloadError::new(format!(
            "{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
        )));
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

fn decode_pins(
    pins: &[PinSchema],
    data: &[u8],
    direction: Direction,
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

    loop {
        let Some((field, wire)) = reader
            .read_tag()
            .map_err(|error| decode_payload_error(direction, error))?
        else {
            break;
        };
        if field >= 1 && field <= pins.len() as u32 {
            let index = (field - 1) as usize;
            let pin = &pins[index];
            let path = format!("{} '{}'", direction.label(), pin.name);
            if pin.spec.is_message() {
                if wire != WIRE_LENGTH_DELIMITED {
                    return Err(PayloadError::new(format!(
                        "{path}: expected length-delimited wire type for {}, got {wire}",
                        pin.spec.kind_name()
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
                let value = decode_scalar(&mut reader, wire, &pin.spec, &path)?;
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
        if pin.spec.is_message() {
            match &message_buffers[index] {
                Some(bytes) => output.push(decode_message_value(bytes, &pin.spec, &path, 0)?),
                None => match &pin.spec {
                    TypeSpec::List(_) => output.push(CanonicalValue::List(Vec::new())),
                    TypeSpec::Map(_) => output.push(CanonicalValue::Map(BTreeMap::new())),
                    TypeSpec::Any => {
                        return Err(PayloadError::new(format!(
                            "{path}: missing value for type 'any'"
                        )))
                    }
                    _ => unreachable!(),
                },
            }
        } else if let Some(value) = scalar_values[index].take() {
            output.push(value);
        } else {
            output.push(default_scalar(&pin.spec));
        }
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
            let text = String::from_utf8(bytes.to_vec())
                .map_err(|error| PayloadError::new(format!("{path}: invalid UTF-8 string: {error}")))?;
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
    bytes: &[u8],
    spec: &TypeSpec,
    path: &str,
    depth: usize,
) -> Result<CanonicalValue, PayloadError> {
    check_depth(depth, path)?;
    match spec {
        TypeSpec::Any => decode_any(bytes, path, depth),
        TypeSpec::List(item_spec) => decode_list(bytes, item_spec, path, depth),
        TypeSpec::Map(value_spec) => decode_map(bytes, value_spec, path, depth),
        _ => Err(PayloadError::new(format!(
            "{path}: unsupported message type {}",
            spec.kind_name()
        ))),
    }
}

fn decode_list(
    bytes: &[u8],
    item_spec: &TypeSpec,
    path: &str,
    depth: usize,
) -> Result<CanonicalValue, PayloadError> {
    let mut reader = Reader::new(bytes);
    let mut items = Vec::new();
    let mut index = 0usize;
    loop {
        let Some((field, wire)) = reader
            .read_tag()
            .map_err(|error| PayloadError::new(format!("{path}: {error}")))?
        else {
            break;
        };
        if field != 1 {
            reader
                .skip(wire)
                .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
            continue;
        }
        let item_path = format!("{path}[{index}]");
        match item_spec {
            TypeSpec::Bool | TypeSpec::Int => match wire {
                WIRE_VARINT => {
                    let raw = reader
                        .read_varint()
                        .map_err(|error| PayloadError::new(format!("{item_path}: {error}")))?;
                    items.push(if matches!(item_spec, TypeSpec::Bool) {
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
                        items.push(if matches!(item_spec, TypeSpec::Bool) {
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
                        item_spec.kind_name()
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
                let value = decode_scalar(&mut reader, wire, item_spec, &item_path)?;
                items.push(value);
                index += 1;
            }
            TypeSpec::List(_) | TypeSpec::Map(_) | TypeSpec::Any => {
                if wire != WIRE_LENGTH_DELIMITED {
                    return Err(PayloadError::new(format!(
                        "{item_path}: expected length-delimited wire type for {}, got {wire}",
                        item_spec.kind_name()
                    )));
                }
                let nested = reader
                    .read_len()
                    .map_err(|error| PayloadError::new(format!("{item_path}: {error}")))?;
                let value = decode_message_value(nested, item_spec, &item_path, depth + 1)?;
                items.push(value);
                index += 1;
            }
            _ => {
                return Err(PayloadError::new(format!(
                    "{path}: unsupported list item type {}",
                    item_spec.kind_name()
                )))
            }
        }
    }
    Ok(CanonicalValue::List(items))
}

fn decode_map(
    bytes: &[u8],
    value_spec: &TypeSpec,
    path: &str,
    depth: usize,
) -> Result<CanonicalValue, PayloadError> {
    let mut reader = Reader::new(bytes);
    let mut map = BTreeMap::new();
    loop {
        let Some((field, wire)) = reader
            .read_tag()
            .map_err(|error| PayloadError::new(format!("{path}: {error}")))?
        else {
            break;
        };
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
        let (key, value) = decode_map_entry(entry, value_spec, path, depth)?;
        map.insert(key, value);
    }
    Ok(CanonicalValue::Map(map))
}

fn decode_map_entry(
    bytes: &[u8],
    value_spec: &TypeSpec,
    path: &str,
    depth: usize,
) -> Result<(String, CanonicalValue), PayloadError> {
    let mut reader = Reader::new(bytes);
    let mut key = String::new();
    let mut scalar_value: Option<CanonicalValue> = None;
    let mut message_value: Option<Vec<u8>> = None;
    let mut message_value_present = false;
    loop {
        let Some((field, wire)) = reader
            .read_tag()
            .map_err(|error| PayloadError::new(format!("{path}: {error}")))?
        else {
            break;
        };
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
                if value_spec.is_message() {
                    if wire != WIRE_LENGTH_DELIMITED {
                        return Err(PayloadError::new(format!(
                            "{item_path}: expected length-delimited wire type for {}, got {wire}",
                            value_spec.kind_name()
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
                    let value = decode_scalar(&mut reader, wire, value_spec, &item_path)?;
                    scalar_value = Some(value);
                }
            }
            _ => reader
                .skip(wire)
                .map_err(|error| PayloadError::new(format!("{path}: {error}")))?,
        }
    }
    let value = if value_spec.is_message() {
        let item_path = format!("{path}[{}]", py_repr_string(&key));
        if message_value_present {
            decode_message_value(
                message_value.as_deref().unwrap_or(&[]),
                value_spec,
                &item_path,
                depth + 1,
            )?
        } else {
            match value_spec {
                TypeSpec::Any => {
                    return Err(PayloadError::new(format!(
                        "{item_path}: empty 'any' value"
                    )))
                }
                TypeSpec::List(_) => CanonicalValue::List(Vec::new()),
                TypeSpec::Map(_) => CanonicalValue::Map(BTreeMap::new()),
                _ => unreachable!(),
            }
        }
    } else {
        scalar_value.unwrap_or_else(|| default_scalar(value_spec))
    };
    Ok((key, value))
}

fn decode_any(bytes: &[u8], path: &str, depth: usize) -> Result<CanonicalValue, PayloadError> {
    check_depth(depth, path)?;
    let mut reader = Reader::new(bytes);
    let mut result: Option<CanonicalValue> = None;
    loop {
        let Some((field, wire)) = reader
            .read_tag()
            .map_err(|error| PayloadError::new(format!("{path}: {error}")))?
        else {
            break;
        };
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
            _ => reader
                .skip(wire)
                .map_err(|error| PayloadError::new(format!("{path}: {error}")))?,
        }
    }
    result.ok_or_else(|| PayloadError::new(format!("{path}: empty 'any' value")))
}

fn require_wire(wire: u8, expected: u8, field: &str, path: &str) -> Result<(), PayloadError> {
    if wire != expected {
        return Err(PayloadError::new(format!(
            "{path}: {field} has wrong wire type {wire} (expected {expected})"
        )));
    }
    Ok(())
}

fn decode_any_list(
    bytes: &[u8],
    path: &str,
    depth: usize,
) -> Result<CanonicalValue, PayloadError> {
    check_depth(depth, path)?;
    let mut reader = Reader::new(bytes);
    let mut items = Vec::new();
    loop {
        let Some((field, wire)) = reader
            .read_tag()
            .map_err(|error| PayloadError::new(format!("{path}: {error}")))?
        else {
            break;
        };
        if field == 1 {
            require_wire(wire, WIRE_LENGTH_DELIMITED, "SaberAnyList.values", path)?;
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

fn decode_any_map(
    bytes: &[u8],
    path: &str,
    depth: usize,
) -> Result<CanonicalValue, PayloadError> {
    check_depth(depth, path)?;
    let mut reader = Reader::new(bytes);
    let mut entries = BTreeMap::new();
    loop {
        let Some((field, wire)) = reader
            .read_tag()
            .map_err(|error| PayloadError::new(format!("{path}: {error}")))?
        else {
            break;
        };
        if field == 1 {
            require_wire(wire, WIRE_LENGTH_DELIMITED, "SaberAnyMap.entries", path)?;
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
    loop {
        let Some((field, wire)) = reader
            .read_tag()
            .map_err(|error| PayloadError::new(format!("{path}: {error}")))?
        else {
            break;
        };
        match field {
            1 => {
                require_wire(wire, WIRE_LENGTH_DELIMITED, "SaberAnyMapEntry.key", path)?;
                let raw = reader
                    .read_len()
                    .map_err(|error| PayloadError::new(format!("{path}: {error}")))?;
                key = String::from_utf8(raw.to_vec()).map_err(|error| {
                    PayloadError::new(format!("{path}: invalid UTF-8 string: {error}"))
                })?;
            }
            2 => {
                require_wire(wire, WIRE_LENGTH_DELIMITED, "SaberAnyMapEntry.value", path)?;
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

fn py_repr_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len() + 2);
    escaped.push('\'');
    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '\'' => escaped.push_str("\\'"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            other => escaped.push(other),
        }
    }
    escaped.push('\'');
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> NodePayloadSchema {
        NodePayloadSchema::from_type_pins(
            &[
                ("flag", "bool"),
                ("count", "int"),
                ("ratio", "float"),
                ("label", "string"),
                ("blob", "bytes"),
                ("items", "list<map<string, int>>"),
                ("payload", "any"),
            ],
            &[
                ("out_flag", "bool"),
                ("out_items", "list<string>"),
                ("out_map", "map<string, list<bytes>>"),
                ("out_any", "any"),
            ],
        )
        .unwrap()
    }

    #[test]
    fn roundtrips_mixed_payload() {
        let schema = schema();
        let inputs = vec![
            CanonicalValue::Bool(true),
            CanonicalValue::Int(7),
            CanonicalValue::Float(1.25),
            CanonicalValue::String("hello".to_string()),
            CanonicalValue::Bytes(vec![0, 0xff]),
            CanonicalValue::List(vec![
                CanonicalValue::Map(BTreeMap::from([
                    ("a".to_string(), CanonicalValue::Int(1)),
                    ("b".to_string(), CanonicalValue::Int(2)),
                ])),
                CanonicalValue::Map(BTreeMap::from([(
                    "empty".to_string(),
                    CanonicalValue::Int(0),
                )])),
            ]),
            CanonicalValue::Map(BTreeMap::from([(
                "nested".to_string(),
                CanonicalValue::List(vec![
                    CanonicalValue::Null,
                    CanonicalValue::Bool(true),
                    CanonicalValue::Int(3),
                    CanonicalValue::String("x".to_string()),
                    CanonicalValue::Map(BTreeMap::from([(
                        "k".to_string(),
                        CanonicalValue::Float(1.5),
                    )])),
                ]),
            )])),
        ];
        let encoded = schema.encode_inputs(&inputs).unwrap();
        assert_eq!(schema.decode_inputs(&encoded).unwrap(), inputs);

        let outputs = vec![
            CanonicalValue::Bool(false),
            CanonicalValue::List(vec![
                CanonicalValue::String("a".to_string()),
                CanonicalValue::String("b".to_string()),
            ]),
            CanonicalValue::Map(BTreeMap::from([
                (
                    "k".to_string(),
                    CanonicalValue::List(vec![
                        CanonicalValue::Bytes(b"x".to_vec()),
                        CanonicalValue::Bytes(Vec::new()),
                    ]),
                ),
                (
                    "z".to_string(),
                    CanonicalValue::List(Vec::new()),
                ),
            ])),
            CanonicalValue::Map(BTreeMap::from([(
                "mixed".to_string(),
                CanonicalValue::List(vec![
                    CanonicalValue::List(vec![
                        CanonicalValue::Int(1),
                        CanonicalValue::Int(2),
                    ]),
                    CanonicalValue::Map(BTreeMap::from([(
                        "flag".to_string(),
                        CanonicalValue::Bool(false),
                    )])),
                ]),
            )])),
        ];
        let encoded = schema.encode_outputs(&outputs).unwrap();
        assert_eq!(schema.decode_outputs(&encoded).unwrap(), outputs);
    }

    #[test]
    fn validates_counts_and_types() {
        let schema = schema();
        let err = schema
            .encode_outputs(&[CanonicalValue::Bool(false)])
            .unwrap_err();
        assert!(err.message.contains("produces 4 output value"));
        let err = schema
            .encode_outputs(&[
                CanonicalValue::Int(1),
                CanonicalValue::List(Vec::new()),
                CanonicalValue::Map(BTreeMap::new()),
                CanonicalValue::Map(BTreeMap::new()),
            ])
            .unwrap_err();
        assert!(err.message.contains("expects bool"));
        let err = schema
            .encode_inputs(&[CanonicalValue::Bool(true)])
            .unwrap_err();
        assert!(err.message.contains("expects 7 input value"));
        let err = schema
            .encode_inputs(&[
                CanonicalValue::Bool(true),
                CanonicalValue::Bool(true),
                CanonicalValue::Float(1.0),
                CanonicalValue::String("x".to_string()),
                CanonicalValue::Bytes(Vec::new()),
                CanonicalValue::List(Vec::new()),
                CanonicalValue::Map(BTreeMap::new()),
            ])
            .unwrap_err();
        assert!(err.message.contains("expects int"));
        let err = schema
            .encode_inputs(&[
                CanonicalValue::Bool(true),
                CanonicalValue::Int(1),
                CanonicalValue::Float(1.0),
                CanonicalValue::String("x".to_string()),
                CanonicalValue::Bytes(Vec::new()),
                CanonicalValue::List(Vec::new()),
                CanonicalValue::Bytes(vec![1]),
            ])
            .unwrap_err();
        assert!(err.message.contains("not JSON-compatible"));
    }

    #[test]
    fn decode_defaults_and_packed_repeated_scalars() {
        let schema = NodePayloadSchema::from_type_pins(
            &[
                ("flag", "bool"),
                ("count", "int"),
                ("ratio", "float"),
                ("label", "string"),
                ("blob", "bytes"),
                ("items", "list<int>"),
                ("map", "map<string, int>"),
            ],
            &[],
        )
        .unwrap();
        let decoded = schema.decode_inputs(&[]).unwrap();
        assert_eq!(
            decoded,
            vec![
                CanonicalValue::Bool(false),
                CanonicalValue::Int(0),
                CanonicalValue::Float(0.0),
                CanonicalValue::String(String::new()),
                CanonicalValue::Bytes(Vec::new()),
                CanonicalValue::List(Vec::new()),
                CanonicalValue::Map(BTreeMap::new()),
            ]
        );

        // Packed list<int> field 6 values 1,2 zigzag-encoded. The NodeInput
        // field 6 carries a helper message whose field 1 is the packed field.
        let mut payload = Vec::new();
        payload.push((6 << 3) | WIRE_LENGTH_DELIMITED);
        payload.push(4);
        payload.push((1 << 3) | WIRE_LENGTH_DELIMITED);
        payload.push(2);
        payload.push(2); // zigzag 1
        payload.push(4); // zigzag 2
        let decoded = schema.decode_inputs(&payload).unwrap();
        assert_eq!(
            decoded[5],
            CanonicalValue::List(vec![CanonicalValue::Int(1), CanonicalValue::Int(2)])
        );
    }

    #[test]
    fn rejects_malformed_payloads() {
        let schema = NodePayloadSchema::from_type_pins(&[("x", "any")], &[]).unwrap();
        // Missing any is an error.
        let err = schema.decode_inputs(&[]).unwrap_err();
        assert!(err.message.contains("missing value for type 'any'"));
        // Present but empty any.
        let err = schema.decode_inputs(&[0x0a, 0x00]).unwrap_err();
        assert!(err.message.contains("empty 'any' value"));
        // Truncated varint inside scalar field.
        let schema_int = NodePayloadSchema::from_type_pins(&[("x", "int")], &[]).unwrap();
        let err = schema_int.decode_inputs(&[0x08, 0x80]).unwrap_err();
        assert!(err.message.contains("input 'x'"));
        // Invalid UTF-8 string.
        let schema_string = NodePayloadSchema::from_type_pins(&[("x", "string")], &[]).unwrap();
        let err = schema_string.decode_inputs(&[0x0a, 0x01, 0xff]).unwrap_err();
        assert!(err.message.contains("invalid UTF-8"));
        // Wrong wire type.
        let err = schema_int.decode_inputs(&[0x0d]).unwrap_err();
        assert!(err.message.contains("wire type"));
    }

    #[test]
    fn rejects_excessive_nesting() {
        let schema = NodePayloadSchema::from_type_pins(&[("x", "any")], &[]).unwrap();
        // Build 130 nested SaberAny list values from the inside out.
        let mut inner = Vec::new();
        // field 2 bool true? Use null field 1 = true.
        inner.extend_from_slice(&[0x08, 0x01]);
        for _ in 0..(MAX_NESTING_DEPTH + 5) {
            let mut list = Vec::new();
            list.push(0x0a); // field 1 values
            write_varint(&mut list, inner.len() as u64);
            list.extend_from_slice(&inner);
            let mut any = Vec::new();
            any.push(0x32); // field 6 list_value
            write_varint(&mut any, list.len() as u64);
            any.extend_from_slice(&list);
            inner = any;
        }
        let mut payload = Vec::new();
        payload.push(0x0a); // NodeInput pin 1
        write_varint(&mut payload, inner.len() as u64);
        payload.extend_from_slice(&inner);
        let err = schema.decode_inputs(&payload).unwrap_err();
        assert!(err.message.contains("maximum nesting depth"));
    }

    fn write_varint(out: &mut Vec<u8>, mut value: u64) {
        loop {
            let mut byte = (value & 0x7f) as u8;
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if value == 0 {
                break;
            }
        }
    }

    #[test]
    fn rejects_resource_pins() {
        let err = NodePayloadSchema::from_type_pins(&[("q", "queue")], &[]).unwrap_err();
        assert!(err.message.contains("cannot cross script/protobuf boundaries"));
    }

    #[test]
    fn skips_unknown_fields_and_accepts_duplicate_singular_scalars() {
        let schema = NodePayloadSchema::from_type_pins(&[("n", "int")], &[]).unwrap();
        let mut payload = Vec::new();
        // n = 5 (sint64 5 -> zigzag 10), then n = 7 (zigzag 14): last wins.
        payload.extend_from_slice(&[0x08, 10, 0x08, 14]);
        // Unknown varint field 99 and unknown length-delimited field 100.
        // key 99<<3 = 792 -> varint 98 06; key (100<<3)|2 = 802 -> a2 06.
        payload.extend_from_slice(&[0x98, 0x06, 0x7f]);
        payload.extend_from_slice(&[0xa2, 0x06, 0x02, 0xaa, 0xbb]);
        let decoded = schema.decode_inputs(&payload).unwrap();
        assert_eq!(decoded, vec![CanonicalValue::Int(7)]);
    }

    #[test]
    fn merges_duplicate_message_fields_like_protobuf() {
        let schema = NodePayloadSchema::from_type_pins(&[("items", "list<int>")], &[]).unwrap();
        let mut payload = Vec::new();
        // Pin field 1 contains list helper { values: [1] } then { values: [2] }.
        payload.extend_from_slice(&[0x0a, 0x02, 0x08, 0x02]);
        payload.extend_from_slice(&[0x0a, 0x02, 0x08, 0x04]);
        let decoded = schema.decode_inputs(&payload).unwrap();
        assert_eq!(
            decoded,
            vec![CanonicalValue::List(vec![
                CanonicalValue::Int(1),
                CanonicalValue::Int(2)
            ])]
        );
    }

    #[test]
    fn rejects_overlong_lengths_and_nonfinite_floats() {
        let schema_float = NodePayloadSchema::from_type_pins(&[("f", "float")], &[]).unwrap();
        let mut payload = vec![0x09];
        payload.extend_from_slice(&f64::NAN.to_bits().to_le_bytes());
        let err = schema_float.decode_inputs(&payload).unwrap_err();
        assert!(err.message.contains("non-finite float"));

        let schema_any = NodePayloadSchema::from_type_pins(&[("a", "any")], &[]).unwrap();
        let mut any_float = vec![0x21]; // SaberAny.float_value fixed64
        any_float.extend_from_slice(&f64::INFINITY.to_bits().to_le_bytes());
        let mut payload = vec![0x0a, any_float.len() as u8];
        payload.extend_from_slice(&any_float);
        let err = schema_any.decode_inputs(&payload).unwrap_err();
        assert!(err.message.contains("non-finite float"));

        let length_overrun = vec![0x0a, 0x7f, 0x00];
        let err = schema_any.decode_inputs(&length_overrun).unwrap_err();
        assert!(err.message.contains("overruns"));
    }

    #[test]
    fn rejects_invalid_utf8_inside_any() {
        let schema = NodePayloadSchema::from_type_pins(&[("a", "any")], &[]).unwrap();
        // SaberAny field 5 string_value with invalid UTF-8.
        let any = [0x2a, 0x01, 0xff];
        let mut payload = vec![0x0a, any.len() as u8];
        payload.extend_from_slice(&any);
        let err = schema.decode_inputs(&payload).unwrap_err();
        assert!(err.message.contains("invalid UTF-8"));
    }

    #[test]
    fn map_duplicate_keys_last_wins_and_defaults_compatibly() {
        let schema = NodePayloadSchema::from_type_pins(&[("m", "map<string, int>")], &[]).unwrap();
        // map helper entry { key: "a", value: 1 }, then { key: "a", value: 2 }.
        let entry1 = [0x0a, 0x01, b'a', 0x10, 0x02];
        let entry2 = [0x0a, 0x01, b'a', 0x10, 0x04];
        let mut map = Vec::new();
        map.extend_from_slice(&[0x0a, entry1.len() as u8]);
        map.extend_from_slice(&entry1);
        map.extend_from_slice(&[0x0a, entry2.len() as u8]);
        map.extend_from_slice(&entry2);
        let mut payload = vec![0x0a, map.len() as u8];
        payload.extend_from_slice(&map);
        let decoded = schema.decode_inputs(&payload).unwrap();
        assert_eq!(
            decoded,
            vec![CanonicalValue::Map(BTreeMap::from([(
                "a".to_string(),
                CanonicalValue::Int(2)
            )]))]
        );
    }
}
