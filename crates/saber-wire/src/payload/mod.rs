//! Schema-aware canonical protobuf codec for node input/output payloads.
//!
//! Pin ordinal `N` maps to field `pin_N = N` on `saber.NodeInput` /
//! `saber.NodeOutput`. Container and `Value` helper messages mirror the wire
//! layout produced by the Python reference implementation in `types.py`.
//!
//! Nominal and prelude types (Frozen Semantics 1.4) are encoded structurally
//! inside the existing `SaberAny` value tree: records as maps with exactly the
//! declared fields, enums as `{"tag", "fields"}` maps, `Result<T>` as a tagged
//! `Ok`/`Err` map, and `Error` as its frozen record fields. Nominal names never
//! appear in payload bytes. Aliases are erased transparently to their target
//! wire shape (including scalar aliases). Record fields, enum variant fields,
//! and `Error` fields are emitted in declaration order on encode; `Value` and
//! ordinary maps keep canonical sorted-key order.
//!
//! Limitation: decoded nominal values are represented as ordinary
//! `CanonicalValue::Map(BTreeMap)` structural values. Runtime equality is
//! order-independent and exact, but the declaration field order is not
//! retained in memory after decoding. Re-encoding through the same
//! registry-aware schema restores declaration order. Script workers lack the
//! catalog `NominalRegistry`, so they treat nominal/prelude pins as dynamic
//! `Value`-shaped maps/lists and rely on the core boundary schema as the
//! authority for record/enum/`Result`/`Error` shape validation (the Python
//! worker preserves incoming dict order for nominal pins; Rust's
//! `SaberValue::Map` uses `HashMap` and falls back to sorted-key encoding).

use std::fmt;

use crate::canonical::{CanonicalError, CanonicalValue};
use crate::nominal::{NominalRegistry, NominalType};
use crate::proto::MAX_NESTING_DEPTH;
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

    /// True when this pin is a `queue<T>` capability handle rather than a
    /// serialized canonical data value.
    pub fn is_queue_capability(&self) -> bool {
        matches!(self.spec, TypeSpec::Queue(_))
    }

    /// Element type of a `queue<T>` capability pin.
    pub fn queue_element_type(&self) -> Option<&TypeSpec> {
        self.spec.queue_element()
    }

    pub fn from_type(name: impl Into<String>, type_name: &str) -> Result<Self, PayloadError> {
        let spec = TypeSpec::parse(type_name)
            .map_err(|error| PayloadError::with_exception_type(error.message, "TypeParseError"))?;
        Ok(Self::new(name, spec))
    }

    /// Parse a pin type string in the context of a catalog's nominal
    /// declarations (`record`/`enum`/`alias`) plus prelude `Result<T>`/`Error`.
    pub fn from_type_with_types(
        name: impl Into<String>,
        type_name: &str,
        types: &NominalRegistry,
    ) -> Result<Self, PayloadError> {
        let schema = saber_schema::TypeSystemIndex::shared();
        let context = types.type_context();
        let spec = TypeSpec::parse_in_context(type_name, schema, &context)
            .map_err(|error| PayloadError::with_exception_type(error.message, "TypeParseError"))?;
        Ok(Self::new(name, spec))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodePayloadSchema {
    pub input_pins: Vec<PinSchema>,
    pub output_pins: Vec<PinSchema>,
    /// Catalog nominal declarations available to resolve pin nominal types.
    pub types: NominalRegistry,
}

impl NodePayloadSchema {
    pub fn new(
        input_pins: Vec<PinSchema>,
        output_pins: Vec<PinSchema>,
    ) -> Result<Self, PayloadError> {
        Self::new_with_types(input_pins, output_pins, NominalRegistry::new())
    }

    pub fn new_with_types(
        input_pins: Vec<PinSchema>,
        output_pins: Vec<PinSchema>,
        types: NominalRegistry,
    ) -> Result<Self, PayloadError> {
        for pin in input_pins.iter() {
            if pin.spec.contains_resource() && !matches!(pin.spec, TypeSpec::Queue(_)) {
                return Err(PayloadError::new(format!(
                    "resource type '{}' cannot cross script/protobuf boundaries",
                    format_type(&pin.spec)
                )));
            }
        }
        for pin in output_pins.iter() {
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
            types,
        })
    }

    pub fn from_type_pins(
        input_pins: &[(&str, &str)],
        output_pins: &[(&str, &str)],
    ) -> Result<Self, PayloadError> {
        Self::from_type_pins_with_types(input_pins, output_pins, &NominalRegistry::new())
    }

    pub fn from_type_pins_with_types(
        input_pins: &[(&str, &str)],
        output_pins: &[(&str, &str)],
        types: &NominalRegistry,
    ) -> Result<Self, PayloadError> {
        let inputs = input_pins
            .iter()
            .map(|(name, type_name)| PinSchema::from_type_with_types(*name, type_name, types))
            .collect::<Result<Vec<_>, _>>()?;
        let outputs = output_pins
            .iter()
            .map(|(name, type_name)| PinSchema::from_type_with_types(*name, type_name, types))
            .collect::<Result<Vec<_>, _>>()?;
        Self::new_with_types(inputs, outputs, types.clone())
    }

    /// Queue capability input pins in declaration order.
    pub fn queue_input_pins(&self) -> Vec<&PinSchema> {
        self.input_pins
            .iter()
            .filter(|pin| pin.is_queue_capability())
            .collect()
    }

    /// Non-queue input pins (the pins serialized in canonical `NodeInput`
    /// payloads) in declaration order.
    pub fn serialized_input_pins(&self) -> Vec<&PinSchema> {
        self.input_pins
            .iter()
            .filter(|pin| !pin.is_queue_capability())
            .collect()
    }

    /// Look up a queue capability input pin by name.
    pub fn queue_input_pin(&self, name: &str) -> Option<&PinSchema> {
        self.input_pins
            .iter()
            .find(|pin| pin.name == name && pin.is_queue_capability())
    }

    /// Encode canonical values for the non-queue input pins in declaration
    /// order. Queue capability pins are excluded from the payload and are
    /// delivered by the event-component session protocol instead.
    pub fn encode_inputs(&self, values: &[CanonicalValue]) -> Result<Vec<u8>, PayloadError> {
        let pins: Vec<PinSchema> = self.serialized_input_pins().into_iter().cloned().collect();
        encode_pins(&pins, values, Direction::Input, &self.types)
    }

    /// Decode canonical values for the non-queue input pins in declaration
    /// order. Queue capability pins are excluded.
    pub fn decode_inputs(&self, data: &[u8]) -> Result<Vec<CanonicalValue>, PayloadError> {
        let pins: Vec<PinSchema> = self.serialized_input_pins().into_iter().cloned().collect();
        decode_pins(&pins, data, Direction::Input, &self.types)
    }

    pub fn encode_outputs(&self, values: &[CanonicalValue]) -> Result<Vec<u8>, PayloadError> {
        encode_pins(&self.output_pins, values, Direction::Output, &self.types)
    }

    pub fn decode_outputs(&self, data: &[u8]) -> Result<Vec<CanonicalValue>, PayloadError> {
        decode_pins(&self.output_pins, data, Direction::Output, &self.types)
    }

    /// Encode one queue element as a standalone canonical `SaberAny` message
    /// for a queue capability input pin.
    pub fn encode_queue_item(
        &self,
        pin_name: &str,
        value: &CanonicalValue,
    ) -> Result<Vec<u8>, PayloadError> {
        let pin = self.queue_input_pin(pin_name).ok_or_else(|| {
            PayloadError::new(format!("unknown queue capability input pin '{pin_name}'"))
        })?;
        let element = pin
            .queue_element_type()
            .expect("queue pin has element type");
        let path = format!("queue '{pin_name}' item");
        let coerced = coerce_boundary(&self.types, value, element, &path)?;
        encode::encode_any_spec(&self.types, element, &coerced, &path, 0)
    }

    /// Decode one standalone canonical `SaberAny` queue item for a queue
    /// capability input pin into a validated canonical value.
    pub fn decode_queue_item(
        &self,
        pin_name: &str,
        data: &[u8],
    ) -> Result<CanonicalValue, PayloadError> {
        let pin = self.queue_input_pin(pin_name).ok_or_else(|| {
            PayloadError::new(format!("unknown queue capability input pin '{pin_name}'"))
        })?;
        let element = pin
            .queue_element_type()
            .expect("queue pin has element type");
        let path = format!("queue '{pin_name}' item");
        let value = decode::decode_any(data, &path, 0)?;
        coerce_boundary(&self.types, &value, element, &path)
    }
}

/// Encode one canonical value as a standalone `SaberAny` protobuf message.
/// Session operation IDs use this framing because they may carry any canonical
/// or nominal value independent of a dedicated pin schema.
pub fn encode_canonical_value(value: &CanonicalValue) -> Result<Vec<u8>, PayloadError> {
    encode::encode_any(value, "value", 0)
}

/// Decode one standalone `SaberAny` protobuf message into a canonical value.
pub fn decode_canonical_value(data: &[u8]) -> Result<CanonicalValue, PayloadError> {
    decode::decode_any(data, "value", 0)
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

fn check_depth(depth: usize, path: &str) -> Result<(), PayloadError> {
    if depth > MAX_NESTING_DEPTH {
        return Err(PayloadError::new(format!(
            "{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
        )));
    }
    Ok(())
}

/// Resolve transparent nominal aliases (including generic substitution) until a
/// non-alias type remains. Alias cycles fail with a payload error.
fn resolve_aliases(
    types: &NominalRegistry,
    spec: &TypeSpec,
    path: &str,
) -> Result<TypeSpec, PayloadError> {
    let mut current = spec.clone();
    let mut seen: Vec<String> = Vec::new();
    loop {
        let TypeSpec::Nominal { name, args } = &current else {
            return Ok(current);
        };
        if matches!(name.as_str(), "Value" | "Result" | "Error") {
            return Ok(current);
        }
        let Some(entry) = types.get(name) else {
            return Ok(current);
        };
        let NominalType::Alias(target) = &entry.decl else {
            return Ok(current);
        };
        if seen.iter().any(|seen| seen == name) {
            return Err(PayloadError::new(format!(
                "{path}: recursive nominal alias cycle involving '{name}'"
            )));
        }
        if entry.type_params.len() != args.len() {
            return Err(PayloadError::new(format!(
                "{path}: nominal type '{}' expects {} type argument(s), got {}",
                name,
                entry.type_params.len(),
                args.len()
            )));
        }
        seen.push(name.clone());
        let bindings: std::collections::BTreeMap<String, TypeSpec> = entry
            .type_params
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        current = target.substitute(&bindings);
    }
}

/// True when the resolved wire shape of `spec` is a length-delimited helper
/// message (`Value`/list/map/record/enum/`Result`/`Error`) rather than a
/// scalar pin field.
fn wire_is_message(
    types: &NominalRegistry,
    spec: &TypeSpec,
    path: &str,
) -> Result<bool, PayloadError> {
    let resolved = resolve_aliases(types, spec, path)?;
    Ok(match resolved {
        TypeSpec::Bool
        | TypeSpec::Int
        | TypeSpec::Float
        | TypeSpec::String
        | TypeSpec::Bytes
        | TypeSpec::Queue(_) => false,
        TypeSpec::Value
        | TypeSpec::Dynamic
        | TypeSpec::List(_)
        | TypeSpec::Map(_)
        | TypeSpec::Nominal { .. } => true,
    })
}

/// Validate/coerce a canonical value against a nominal-aware pin type,
/// projecting boundary errors to `PayloadError`.
fn coerce_boundary(
    types: &NominalRegistry,
    value: &CanonicalValue,
    spec: &TypeSpec,
    path: &str,
) -> Result<CanonicalValue, PayloadError> {
    if !spec.contains_nominal() {
        return crate::canonical::coerce_canonical_value(value, spec, path)
            .map_err(PayloadError::from);
    }
    types.coerce_value(value, spec, path).map_err(|error| {
        let exception_type = match error.category {
            crate::error::SemanticCategory::Invocation => "ValueError",
            _ => "TypeError",
        };
        PayloadError::with_exception_type(error.message, exception_type)
    })
}

mod decode;
mod encode;

use decode::decode_pins;
use encode::encode_pins;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::WIRE_LENGTH_DELIMITED;
    use std::collections::BTreeMap;

    fn schema() -> NodePayloadSchema {
        NodePayloadSchema::from_type_pins(
            &[
                ("flag", "bool"),
                ("count", "int"),
                ("ratio", "float"),
                ("label", "string"),
                ("blob", "bytes"),
                ("items", "list<map<string, int>>"),
                ("payload", "Value"),
            ],
            &[
                ("out_flag", "bool"),
                ("out_items", "list<string>"),
                ("out_map", "map<string, list<bytes>>"),
                ("out_any", "Value"),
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
                ("z".to_string(), CanonicalValue::List(Vec::new())),
            ])),
            CanonicalValue::Map(BTreeMap::from([(
                "mixed".to_string(),
                CanonicalValue::List(vec![
                    CanonicalValue::List(vec![CanonicalValue::Int(1), CanonicalValue::Int(2)]),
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
    fn value_bytes_roundtrip_uses_field_8() {
        let schema = NodePayloadSchema::from_type_pins(&[("payload", "Value")], &[]).unwrap();
        let value = CanonicalValue::Map(BTreeMap::from([
            ("blob".to_string(), CanonicalValue::Bytes(vec![0, 0xff, 1])),
            (
                "nested".to_string(),
                CanonicalValue::List(vec![
                    CanonicalValue::Bytes(Vec::new()),
                    CanonicalValue::Int(-7),
                ]),
            ),
        ]));
        let mut inner = Vec::new();
        inner.push(0x42); // Value field 8 (bytes_value), wire type length-delimited.
        write_varint(&mut inner, 3);
        inner.extend_from_slice(&[0, 0xff, 1]);
        assert_eq!(inner, vec![0x42, 0x03, 0x00, 0xff, 0x01]);
        let encoded = schema.encode_inputs(std::slice::from_ref(&value)).unwrap();
        assert_eq!(schema.decode_inputs(&encoded).unwrap(), vec![value]);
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
        // bytes are a canonical Value variant and round-trip at the boundary.
        let with_bytes = vec![
            CanonicalValue::Bool(true),
            CanonicalValue::Int(1),
            CanonicalValue::Float(1.0),
            CanonicalValue::String("x".to_string()),
            CanonicalValue::Bytes(Vec::new()),
            CanonicalValue::List(Vec::new()),
            CanonicalValue::Map(BTreeMap::from([(
                "blob".to_string(),
                CanonicalValue::Bytes(vec![1, 2, 255]),
            )])),
        ];
        let encoded = schema.encode_inputs(&with_bytes).unwrap();
        assert_eq!(schema.decode_inputs(&encoded).unwrap(), with_bytes);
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
        // (zigzag values 1 and 2)
        let payload = vec![
            (6 << 3) | WIRE_LENGTH_DELIMITED,
            4,
            (1 << 3) | WIRE_LENGTH_DELIMITED,
            2,
            2,
            4,
        ];
        let decoded = schema.decode_inputs(&payload).unwrap();
        assert_eq!(
            decoded[5],
            CanonicalValue::List(vec![CanonicalValue::Int(1), CanonicalValue::Int(2)])
        );
    }

    #[test]
    fn rejects_malformed_payloads() {
        let schema = NodePayloadSchema::from_type_pins(&[("x", "Value")], &[]).unwrap();
        // Missing Value is an error.
        let err = schema.decode_inputs(&[]).unwrap_err();
        assert!(err.message.contains("missing value for type 'Value'"));
        // Present but empty Value.
        let err = schema.decode_inputs(&[0x0a, 0x00]).unwrap_err();
        assert!(err.message.contains("empty 'Value' value"));
        // Truncated varint inside scalar field.
        let schema_int = NodePayloadSchema::from_type_pins(&[("x", "int")], &[]).unwrap();
        let err = schema_int.decode_inputs(&[0x08, 0x80]).unwrap_err();
        assert!(err.message.contains("input 'x'"));
        // Invalid UTF-8 string.
        let schema_string = NodePayloadSchema::from_type_pins(&[("x", "string")], &[]).unwrap();
        let err = schema_string
            .decode_inputs(&[0x0a, 0x01, 0xff])
            .unwrap_err();
        assert!(err.message.contains("invalid UTF-8"));
        // Wrong wire type.
        let err = schema_int.decode_inputs(&[0x0d]).unwrap_err();
        assert!(err.message.contains("wire type"));
    }

    #[test]
    fn rejects_excessive_nesting() {
        let schema = NodePayloadSchema::from_type_pins(&[("x", "Value")], &[]).unwrap();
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

    #[test]
    fn nesting_depth_boundary_is_128() {
        let schema = NodePayloadSchema::from_type_pins(&[("x", "Value")], &[]).unwrap();
        let nested_canonical = |depth: usize, leaf: CanonicalValue| {
            let mut value = leaf;
            for _ in 0..depth {
                value = CanonicalValue::List(vec![value]);
            }
            value
        };
        let ok = nested_canonical(MAX_NESTING_DEPTH, CanonicalValue::Int(1));
        let encoded = schema.encode_inputs(std::slice::from_ref(&ok)).unwrap();
        assert_eq!(schema.decode_inputs(&encoded).unwrap(), vec![ok]);
        let too_deep = nested_canonical(MAX_NESTING_DEPTH + 1, CanonicalValue::Int(1));
        let err = schema.encode_inputs(&[too_deep]).unwrap_err();
        assert!(err.message.contains("depth"), "{}", err.message);

        let encode_nested_any = |levels: usize| {
            let mut inner = vec![0x08, 0x01]; // SaberAny.null_value = true
            for _ in 0..levels {
                let mut list = vec![0x0a]; // ValueList.values[0]
                write_varint(&mut list, inner.len() as u64);
                list.extend_from_slice(&inner);
                let mut any = vec![0x32]; // SaberAny.list_value
                write_varint(&mut any, list.len() as u64);
                any.extend_from_slice(&list);
                inner = any;
            }
            let mut payload = vec![0x0a]; // NodeInput pin 1
            write_varint(&mut payload, inner.len() as u64);
            payload.extend_from_slice(&inner);
            payload
        };
        let ok_payload = encode_nested_any(MAX_NESTING_DEPTH);
        let ok_value = nested_canonical(MAX_NESTING_DEPTH, CanonicalValue::Null);
        assert_eq!(schema.decode_inputs(&ok_payload).unwrap(), vec![ok_value]);
        let too_deep_payload = encode_nested_any(MAX_NESTING_DEPTH + 1);
        let err = schema.decode_inputs(&too_deep_payload).unwrap_err();
        assert!(
            err.message.contains("maximum nesting depth"),
            "{}",
            err.message
        );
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
    fn queue_input_capability_pins_are_skipped_and_exposed() {
        let schema = NodePayloadSchema::from_type_pins(
            &[("commands", "queue<int>"), ("flag", "bool")],
            &[("out", "int")],
        )
        .unwrap();
        assert_eq!(schema.queue_input_pins().len(), 1);
        assert_eq!(schema.queue_input_pins()[0].name, "commands");
        assert_eq!(
            schema.queue_input_pins()[0].queue_element_type(),
            Some(&TypeSpec::Int)
        );
        assert_eq!(schema.serialized_input_pins().len(), 1);
        assert_eq!(schema.serialized_input_pins()[0].name, "flag");
        let encoded = schema.encode_inputs(&[CanonicalValue::Bool(true)]).unwrap();
        assert_eq!(
            schema.decode_inputs(&encoded).unwrap(),
            vec![CanonicalValue::Bool(true)]
        );
        let item = schema
            .encode_queue_item("commands", &CanonicalValue::Int(7))
            .unwrap();
        assert_eq!(
            schema.decode_queue_item("commands", &item).unwrap(),
            CanonicalValue::Int(7)
        );
        // Queue output pins cannot cross the boundary.
        let err = NodePayloadSchema::from_type_pins(&[], &[("q", "queue<int>")]).unwrap_err();
        assert!(err
            .message
            .contains("cannot cross script/protobuf boundaries"));
        // Bare queue is rejected by the type parser.
        let err = NodePayloadSchema::from_type_pins(&[("q", "queue")], &[]).unwrap_err();
        assert!(err.message.contains("queue<T>"));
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

        let schema_any = NodePayloadSchema::from_type_pins(&[("a", "Value")], &[]).unwrap();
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
        let schema = NodePayloadSchema::from_type_pins(&[("a", "Value")], &[]).unwrap();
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

    fn nominal_registry() -> NominalRegistry {
        let mut registry = NominalRegistry::new();
        registry
            .declare_record(
                "Point",
                Vec::new(),
                [("label", TypeSpec::String), ("count", TypeSpec::Int)],
            )
            .unwrap();
        registry
            .declare_enum(
                "Shape",
                Vec::new(),
                [
                    ("Empty".to_string(), Vec::new()),
                    (
                        "Rect".to_string(),
                        vec![
                            ("height".to_string(), TypeSpec::Float),
                            ("width".to_string(), TypeSpec::Float),
                        ],
                    ),
                ],
            )
            .unwrap();
        registry
            .declare_alias("Score", Vec::new(), TypeSpec::Int)
            .unwrap();
        registry
            .declare_alias(
                "PointAlias",
                Vec::new(),
                TypeSpec::Nominal {
                    name: "Point".into(),
                    args: Vec::new(),
                },
            )
            .unwrap();
        registry
            .declare_enum(
                "IntList",
                Vec::new(),
                [
                    ("Nil".to_string(), Vec::new()),
                    (
                        "Cons".to_string(),
                        vec![
                            ("head".to_string(), TypeSpec::Int),
                            (
                                "tail".to_string(),
                                TypeSpec::Nominal {
                                    name: "IntList".into(),
                                    args: Vec::new(),
                                },
                            ),
                        ],
                    ),
                ],
            )
            .unwrap();
        registry
    }

    fn map(entries: &[(&str, CanonicalValue)]) -> CanonicalValue {
        CanonicalValue::Map(
            entries
                .iter()
                .map(|(key, value)| (key.to_string(), value.clone()))
                .collect(),
        )
    }

    fn string(value: &str) -> CanonicalValue {
        CanonicalValue::String(value.to_string())
    }

    #[test]
    fn nominal_record_enum_alias_result_error_roundtrip() {
        let registry = nominal_registry();
        let schema = NodePayloadSchema::from_type_pins_with_types(
            &[
                ("point", "Point"),
                ("shape", "Shape"),
                ("empty_shape", "Shape"),
                ("score", "Score"),
                ("point_alias", "PointAlias"),
                ("points", "list<Point>"),
                ("shapes", "map<string, Shape>"),
                ("result", "Result<Point>"),
                ("error", "Error"),
                ("nested", "IntList"),
            ],
            &[("out", "Point")],
            &registry,
        )
        .unwrap();
        let point = map(&[
            ("label", string("origin")),
            ("count", CanonicalValue::Int(2)),
        ]);
        let rect = map(&[
            ("tag", string("Rect")),
            (
                "fields",
                map(&[
                    ("height", CanonicalValue::Float(2.5)),
                    ("width", CanonicalValue::Float(1.5)),
                ]),
            ),
        ]);
        let empty = map(&[("tag", string("Empty"))]);
        let error = map(&[
            ("category", string("invocation")),
            ("code", string("node.exception")),
            ("message", string("kaput")),
            (
                "blame",
                map(&[("side", string("worker")), ("node", string("fail"))]),
            ),
            ("details", map(&[("index", CanonicalValue::Int(3))])),
            ("trace", string("trace text")),
        ]);
        let ok_result = map(&[
            ("tag", string("Ok")),
            ("fields", map(&[("value", point.clone())])),
        ]);
        let err_result = map(&[
            ("tag", string("Err")),
            ("fields", map(&[("error", error.clone())])),
        ]);
        let nested = map(&[
            ("tag", string("Cons")),
            (
                "fields",
                map(&[
                    ("head", CanonicalValue::Int(1)),
                    (
                        "tail",
                        map(&[
                            ("tag", string("Cons")),
                            (
                                "fields",
                                map(&[
                                    ("head", CanonicalValue::Int(2)),
                                    ("tail", map(&[("tag", string("Nil"))])),
                                ]),
                            ),
                        ]),
                    ),
                ]),
            ),
        ]);
        let inputs = vec![
            point.clone(),
            rect.clone(),
            empty.clone(),
            CanonicalValue::Int(7),
            point.clone(),
            CanonicalValue::List(vec![point.clone(), point.clone()]),
            map(&[("a", rect.clone()), ("b", empty.clone())]),
            ok_result.clone(),
            error.clone(),
            nested.clone(),
        ];
        let encoded = schema.encode_inputs(&inputs).unwrap();
        // Nominal type names never appear in the wire payload.
        let as_text = String::from_utf8_lossy(&encoded);
        for name in [
            "Point",
            "Shape",
            "Score",
            "PointAlias",
            "IntList",
            "Result",
            "Error",
        ] {
            assert!(
                !as_text.contains(name),
                "payload leaked nominal name {name}"
            );
        }
        assert_eq!(schema.decode_inputs(&encoded).unwrap(), inputs);

        // Result<T> both variants plus Error output roundtrip on outputs too.
        let out_schema = NodePayloadSchema::from_type_pins_with_types(
            &[],
            &[
                ("ok", "Result<Point>"),
                ("err", "Result<Point>"),
                ("error", "Error"),
            ],
            &registry,
        )
        .unwrap();
        let outputs = vec![ok_result, err_result, error];
        let encoded_out = out_schema.encode_outputs(&outputs).unwrap();
        assert_eq!(out_schema.decode_outputs(&encoded_out).unwrap(), outputs);
    }

    #[test]
    fn nominal_record_and_enum_declaration_order_is_canonical_on_wire() {
        let registry = nominal_registry();
        let point_schema =
            NodePayloadSchema::from_type_pins_with_types(&[("point", "Point")], &[], &registry)
                .unwrap();
        let point = map(&[("label", string("abc")), ("count", CanonicalValue::Int(1))]);
        let encoded = point_schema.encode_inputs(&[point]).unwrap();
        let label_pos = encoded
            .windows(5)
            .position(|window| window == b"label")
            .expect("label key entry");
        let count_pos = encoded
            .windows(5)
            .position(|window| window == b"count")
            .expect("count key entry");
        assert!(
            label_pos < count_pos,
            "record fields must follow declaration order"
        );

        let shape_schema =
            NodePayloadSchema::from_type_pins_with_types(&[("shape", "Shape")], &[], &registry)
                .unwrap();
        let rect = map(&[
            ("tag", string("Rect")),
            (
                "fields",
                map(&[
                    ("height", CanonicalValue::Float(2.0)),
                    ("width", CanonicalValue::Float(3.0)),
                ]),
            ),
        ]);
        let encoded = shape_schema.encode_inputs(&[rect]).unwrap();
        let height_pos = encoded
            .windows(6)
            .position(|window| window == b"height")
            .expect("height key entry");
        let width_pos = encoded
            .windows(5)
            .position(|window| window == b"width")
            .expect("width key entry");
        assert!(
            height_pos < width_pos,
            "enum fields must follow declaration order"
        );
        let tag_pos = encoded
            .windows(3)
            .position(|window| window == b"tag")
            .expect("tag key entry");
        assert!(tag_pos < height_pos, "enum tag precedes fields");
    }

    #[test]
    fn alias_is_transparent_to_target_wire_shape() {
        let registry = nominal_registry();
        let alias =
            NodePayloadSchema::from_type_pins_with_types(&[("score", "Score")], &[], &registry)
                .unwrap();
        let plain = NodePayloadSchema::from_type_pins(&[("score", "int")], &[]).unwrap();
        let value = CanonicalValue::Int(42);
        assert_eq!(
            alias.encode_inputs(std::slice::from_ref(&value)).unwrap(),
            plain.encode_inputs(std::slice::from_ref(&value)).unwrap()
        );
        assert_eq!(
            alias
                .decode_inputs(&plain.encode_inputs(std::slice::from_ref(&value)).unwrap())
                .unwrap(),
            vec![value]
        );

        let point = map(&[("label", string("p")), ("count", CanonicalValue::Int(1))]);
        let alias_point =
            NodePayloadSchema::from_type_pins_with_types(&[("p", "PointAlias")], &[], &registry)
                .unwrap();
        let point_schema =
            NodePayloadSchema::from_type_pins_with_types(&[("p", "Point")], &[], &registry)
                .unwrap();
        assert_eq!(
            alias_point
                .encode_inputs(std::slice::from_ref(&point))
                .unwrap(),
            point_schema
                .encode_inputs(std::slice::from_ref(&point))
                .unwrap()
        );
        assert_eq!(
            alias_point
                .decode_inputs(&point_schema.encode_inputs(&[point]).unwrap())
                .unwrap(),
            vec![map(&[
                ("label", string("p")),
                ("count", CanonicalValue::Int(1)),
            ])]
        );
    }

    #[test]
    fn nominal_shapes_are_validated_on_encode_and_decode() {
        let registry = nominal_registry();
        let schema = NodePayloadSchema::from_type_pins_with_types(
            &[("point", "Point"), ("shape", "Shape"), ("error", "Error")],
            &[],
            &registry,
        )
        .unwrap();
        // Missing field on encode.
        let err = schema
            .encode_inputs(&[
                map(&[("label", string("p"))]),
                map(&[("tag", string("Empty"))]),
                map(&[
                    ("category", string("invocation")),
                    ("code", string("x")),
                    ("message", string("m")),
                ]),
            ])
            .unwrap_err();
        assert!(err.message.contains("missing"), "{}", err.message);
        assert!(err.message.contains("Point"), "{}", err.message);

        // Extra field on enum variant.
        let err = schema
            .encode_inputs(&[
                map(&[("label", string("p")), ("count", CanonicalValue::Int(1))]),
                map(&[
                    ("tag", string("Empty")),
                    ("fields", map(&[("x", CanonicalValue::Int(1))])),
                ]),
                map(&[
                    ("category", string("invocation")),
                    ("code", string("x")),
                    ("message", string("m")),
                ]),
            ])
            .unwrap_err();
        assert!(err.message.contains("unit variant"), "{}", err.message);

        // Unknown Error category / extra Error field.
        let err = schema
            .encode_inputs(&[
                map(&[("label", string("p")), ("count", CanonicalValue::Int(1))]),
                map(&[("tag", string("Empty"))]),
                map(&[
                    ("category", string("bogus")),
                    ("code", string("x")),
                    ("message", string("m")),
                ]),
            ])
            .unwrap_err();
        assert!(err.message.contains("category"), "{}", err.message);

        // Decode a structurally invalid Point (extra field) carried through
        // a generic Value schema to prove decode validation rejects it too.
        let value_schema = NodePayloadSchema::from_type_pins(&[("v", "Value")], &[]).unwrap();
        let malformed = map(&[
            ("label", string("p")),
            ("count", CanonicalValue::Int(1)),
            ("extra", CanonicalValue::Int(9)),
        ]);
        let bytes = value_schema.encode_inputs(&[malformed]).unwrap();
        let point_only =
            NodePayloadSchema::from_type_pins_with_types(&[("point", "Point")], &[], &registry)
                .unwrap();
        let err = point_only.decode_inputs(&bytes).unwrap_err();
        assert!(err.message.contains("extra"), "{}", err.message);

        // Missing nominal message field on decode is rejected (not defaulted).
        let err = schema.decode_inputs(&[]).unwrap_err();
        assert!(err.message.contains("missing value"), "{}", err.message);
    }

    #[test]
    fn dynamic_pins_share_canonical_value_wire_encoding() {
        let dynamic_schema =
            NodePayloadSchema::from_type_pins(&[("x", "dynamic")], &[("out", "dynamic")]).unwrap();
        let value_schema =
            NodePayloadSchema::from_type_pins(&[("x", "Value")], &[("out", "Value")]).unwrap();
        let values = vec![CanonicalValue::Map(BTreeMap::from([
            ("null".to_string(), CanonicalValue::Null),
            ("int".to_string(), CanonicalValue::Int(-3)),
            ("bytes".to_string(), CanonicalValue::Bytes(vec![0, 255])),
            (
                "list".to_string(),
                CanonicalValue::List(vec![CanonicalValue::Bool(true)]),
            ),
        ]))];
        let dynamic_bytes = dynamic_schema.encode_inputs(&values).unwrap();
        let value_bytes = value_schema.encode_inputs(&values).unwrap();
        assert_eq!(dynamic_bytes, value_bytes);
        assert_eq!(dynamic_schema.decode_inputs(&value_bytes).unwrap(), values);
        assert_eq!(value_schema.decode_inputs(&dynamic_bytes).unwrap(), values);

        let dynamic_out = dynamic_schema.encode_outputs(&values).unwrap();
        assert_eq!(value_schema.encode_outputs(&values).unwrap(), dynamic_out);
        assert_eq!(dynamic_schema.decode_outputs(&dynamic_out).unwrap(), values);

        // Missing dynamic Value message errors just like missing Value.
        let err = dynamic_schema.decode_inputs(&[]).unwrap_err();
        assert!(
            err.message.contains("missing value for type 'dynamic'"),
            "{}",
            err.message
        );
    }
}
