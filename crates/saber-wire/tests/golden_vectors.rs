use std::collections::BTreeMap;

use saber_wire::{CanonicalValue, NodePayloadSchema, PinSchema, TypeSpec};

fn decode_hex(text: &str) -> Vec<u8> {
    assert!(text.len() % 2 == 0);
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}

fn parse_value(json: &serde_json::Value) -> CanonicalValue {
    match json["kind"].as_str().unwrap() {
        "null" => CanonicalValue::Null,
        "bool" => CanonicalValue::Bool(json["value"].as_bool().unwrap()),
        "int" => CanonicalValue::Int(json["value"].as_i64().unwrap()),
        "float" => {
            let bits = u64::from_str_radix(json["bits"].as_str().unwrap(), 16).unwrap();
            CanonicalValue::Float(f64::from_bits(bits))
        }
        "string" => CanonicalValue::String(json["value"].as_str().unwrap().to_string()),
        "bytes" => CanonicalValue::Bytes(decode_hex(json["hex"].as_str().unwrap())),
        "list" => CanonicalValue::List(
            json["items"].as_array().unwrap().iter().map(parse_value).collect(),
        ),
        "map" => {
            let mut entries = BTreeMap::new();
            for entry in json["entries"].as_array().unwrap() {
                let pair = entry.as_array().unwrap();
                entries.insert(
                    pair[0].as_str().unwrap().to_string(),
                    parse_value(&pair[1]),
                );
            }
            CanonicalValue::Map(entries)
        }
        other => panic!("unknown tagged value kind {other}"),
    }
}

fn parse_pins(json: &serde_json::Value) -> Vec<PinSchema> {
    json.as_array()
        .unwrap()
        .iter()
        .map(|pin| {
            PinSchema::new(
                pin["name"].as_str().unwrap(),
                TypeSpec::parse(pin["type"].as_str().unwrap()).unwrap(),
            )
        })
        .collect()
}

#[test]
fn golden_vectors_match_frozen_contract() {
    let document: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/wire_golden.json")).unwrap();
    let cases = document["cases"].as_array().unwrap();
    assert!(!cases.is_empty());

    for case in cases {
        let name = case["name"].as_str().unwrap();
        let schema = NodePayloadSchema::new(
            parse_pins(&case["inputs"]),
            parse_pins(&case["outputs"]),
        )
        .unwrap();
        let input_values: Vec<CanonicalValue> = case["inputValues"]
            .as_array()
            .unwrap()
            .iter()
            .map(parse_value)
            .collect();
        let output_values: Vec<CanonicalValue> = case["outputValues"]
            .as_array()
            .unwrap()
            .iter()
            .map(parse_value)
            .collect();
        let expected_input = decode_hex(case["inputHex"].as_str().unwrap());
        let expected_output = decode_hex(case["outputHex"].as_str().unwrap());

        let encoded_input = schema
            .encode_inputs(&input_values)
            .unwrap_or_else(|error| panic!("{name}: encode_inputs failed: {error}"));
        assert_eq!(
            encoded_input, expected_input,
            "{name}: input bytes diverged from frozen golden vector\nrust: {}\nvector: {}",
            hex(&encoded_input),
            hex(&expected_input)
        );
        assert_eq!(
            schema
                .decode_inputs(&expected_input)
                .unwrap_or_else(|error| panic!("{name}: decode_inputs failed: {error}")),
            input_values,
            "{name}: decoded inputs diverged from frozen golden vector"
        );

        let encoded_output = schema
            .encode_outputs(&output_values)
            .unwrap_or_else(|error| panic!("{name}: encode_outputs failed: {error}"));
        assert_eq!(
            encoded_output, expected_output,
            "{name}: output bytes diverged from frozen golden vector\nrust: {}\nvector: {}",
            hex(&encoded_output),
            hex(&expected_output)
        );
        assert_eq!(
            schema
                .decode_outputs(&expected_output)
                .unwrap_or_else(|error| panic!("{name}: decode_outputs failed: {error}")),
            output_values,
            "{name}: decoded outputs diverged from frozen golden vector"
        );
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
