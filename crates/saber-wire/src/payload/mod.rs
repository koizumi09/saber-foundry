//! Schema-aware canonical protobuf codec for node input/output payloads.
//!
//! Pin ordinal `N` maps to field `pin_N = N` on `saber.NodeInput` /
//! `saber.NodeOutput`. Container and `Value` helper messages mirror the wire
//! layout produced by the Python reference implementation in `types.py`.

use std::fmt;

use crate::canonical::{CanonicalError, CanonicalValue};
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

fn check_depth(depth: usize, path: &str) -> Result<(), PayloadError> {
    if depth > MAX_NESTING_DEPTH {
        return Err(PayloadError::new(format!(
            "{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
        )));
    }
    Ok(())
}


mod decode;
mod encode;

use decode::decode_pins;
use encode::encode_pins;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use crate::proto::WIRE_LENGTH_DELIMITED;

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
    fn value_bytes_roundtrip_uses_field_8() {
        let schema = NodePayloadSchema::from_type_pins(&[("payload", "Value")], &[]).unwrap();
        let value = CanonicalValue::Map(BTreeMap::from([
            (
                "blob".to_string(),
                CanonicalValue::Bytes(vec![0, 0xff, 1]),
            ),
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
        let encoded = schema.encode_inputs(&[value.clone()]).unwrap();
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
        let err = schema_string.decode_inputs(&[0x0a, 0x01, 0xff]).unwrap_err();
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
}
