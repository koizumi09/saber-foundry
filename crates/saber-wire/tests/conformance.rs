//! Executable conformance runner for the frozen canonical floor semantics.
//!
//! Vectors live in `tests/conformance/semantics_v1.json` and are language
//! neutral; this test is one backend runner (`FloorProvider` + `NominalRegistry`).

use std::collections::{BTreeMap, BTreeSet};

use saber_schema::{IntrinsicsIndex, TypeSystemIndex, CANONICAL_SEMANTICS_VERSION};
use saber_wire::{
    values_equal, CanonicalValue, FloorProvider, NominalRegistry, NominalType, SemanticCategory,
    TypeContext, TypeSpec,
};

const VECTORS_JSON: &str = include_str!("../../../tests/conformance/semantics_v1.json");

fn load_document() -> serde_json::Value {
    serde_json::from_str(VECTORS_JSON).expect("conformance vector file must be valid JSON")
}

fn decode_hex(text: &str, path: &str) -> Vec<u8> {
    assert!(
        text.len() % 2 == 0,
        "{path}: hex byte string must have even length"
    );
    (0..text.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&text[index..index + 2], 16).unwrap_or_else(|_| {
                panic!("{path}: invalid hex byte '{}'", &text[index..index + 2])
            })
        })
        .collect()
}

fn decode_value(json: &serde_json::Value, path: &str) -> CanonicalValue {
    let kind = json
        .get("kind")
        .and_then(|value| value.as_str())
        .unwrap_or_else(|| panic!("{path}: value is missing string 'kind'"));
    match kind {
        "null" => CanonicalValue::Null,
        "bool" => CanonicalValue::Bool(
            json.get("value")
                .and_then(|value| value.as_bool())
                .unwrap_or_else(|| panic!("{path}: bool value must have boolean 'value'")),
        ),
        "int" => {
            let value = json
                .get("value")
                .and_then(|value| value.as_i64())
                .unwrap_or_else(|| panic!("{path}: int value must have signed 64-bit 'value'"));
            CanonicalValue::Int(value)
        }
        "float" => {
            let value = if let Some(bits) = json.get("bits") {
                let bits = bits
                    .as_str()
                    .unwrap_or_else(|| panic!("{path}: float 'bits' must be a hex string"));
                assert_eq!(bits.len(), 16, "{path}: float bits must be 16 hex digits");
                let bits = u64::from_str_radix(bits, 16)
                    .unwrap_or_else(|_| panic!("{path}: invalid float bits '{bits}'"));
                f64::from_bits(bits)
            } else {
                json.get("value")
                    .and_then(|value| value.as_f64())
                    .unwrap_or_else(|| panic!("{path}: float value must have 'value' or 'bits'"))
            };
            assert!(
                value.is_finite(),
                "{path}: non-finite floats are not canonical input values"
            );
            CanonicalValue::Float(value)
        }
        "string" => CanonicalValue::String(
            json.get("value")
                .and_then(|value| value.as_str())
                .unwrap_or_else(|| panic!("{path}: string value must have string 'value'"))
                .to_string(),
        ),
        "bytes" => CanonicalValue::Bytes(decode_hex(
            json.get("hex")
                .and_then(|value| value.as_str())
                .unwrap_or_else(|| panic!("{path}: bytes value must have string 'hex'")),
            path,
        )),
        "list" => {
            let items = json
                .get("items")
                .and_then(|value| value.as_array())
                .unwrap_or_else(|| panic!("{path}: list value must have array 'items'"));
            CanonicalValue::List(
                items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| decode_value(item, &format!("{path}[{index}]")))
                    .collect(),
            )
        }
        "map" => {
            let entries = json
                .get("entries")
                .and_then(|value| value.as_array())
                .unwrap_or_else(|| panic!("{path}: map value must have array 'entries'"));
            let mut map = BTreeMap::new();
            for (index, entry) in entries.iter().enumerate() {
                let pair = entry.as_array().unwrap_or_else(|| {
                    panic!("{path}.entries[{index}]: entry must be [key, value]")
                });
                assert_eq!(
                    pair.len(),
                    2,
                    "{path}.entries[{index}]: entry must be [key, value]"
                );
                let key = pair[0]
                    .as_str()
                    .unwrap_or_else(|| panic!("{path}.entries[{index}]: map key must be a string"))
                    .to_string();
                let value = decode_value(&pair[1], &format!("{path}[{key:?}]"));
                assert!(
                    map.insert(key.clone(), value).is_none(),
                    "{path}: duplicate map key {key:?}"
                );
            }
            CanonicalValue::Map(map)
        }
        other => panic!("{path}: unknown value kind '{other}'"),
    }
}

fn build_registry(document: &serde_json::Value) -> NominalRegistry {
    let mut registry = NominalRegistry::new();
    let Some(types) = document
        .get("nominalTypes")
        .and_then(|value| value.as_object())
    else {
        return registry;
    };
    let schema = TypeSystemIndex::shared();

    // Two-pass declaration like the production catalog parser: collect every
    // nominal name/arity first so recursive and forward references resolve
    // while fields are parsed.
    let mut raw_types = Vec::with_capacity(types.len());
    for (name, decl) in types {
        let type_params: Vec<String> = decl
            .get("typeParams")
            .and_then(|value| value.as_array())
            .map(|params| {
                params
                    .iter()
                    .map(|param| {
                        param
                            .as_str()
                            .unwrap_or_else(|| {
                                panic!("nominalTypes.{name}: typeParams must be strings")
                            })
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default();
        raw_types.push((name.clone(), decl.clone(), type_params));
    }
    let mut base_context = TypeContext::new();
    for (name, _, type_params) in &raw_types {
        base_context.declare_nominal(name.clone(), type_params.len());
    }
    for (name, decl, type_params) in raw_types {
        let mut context = base_context.clone();
        for param in &type_params {
            context.declare_type_param(param.clone());
        }
        let kind = decl
            .get("kind")
            .and_then(|value| value.as_str())
            .unwrap_or_else(|| panic!("nominalTypes.{name}: missing kind"));
        let parse_type = |text: &str| {
            TypeSpec::parse_in_context(text, schema, &context).unwrap_or_else(|error| {
                panic!("nominalTypes.{name}: invalid type '{text}': {error}")
            })
        };
        let nominal = match kind {
            "record" => NominalType::record(
                decl.get("fields")
                    .and_then(|value| value.as_array())
                    .unwrap_or_else(|| panic!("nominalTypes.{name}: record needs 'fields'"))
                    .iter()
                    .map(|field| {
                        (
                            field["name"]
                                .as_str()
                                .unwrap_or_else(|| panic!("nominalTypes.{name}: field missing name"))
                                .to_string(),
                            parse_type(
                                field["type"]
                                    .as_str()
                                    .unwrap_or_else(|| panic!("nominalTypes.{name}: field missing type")),
                            ),
                        )
                    }),
            ),
            "enum" => NominalType::enum_variants(
                decl.get("variants")
                    .and_then(|value| value.as_array())
                    .unwrap_or_else(|| panic!("nominalTypes.{name}: enum needs 'variants'"))
                    .iter()
                    .map(|variant| {
                        let fields = variant
                            .get("fields")
                            .and_then(|value| value.as_array())
                            .map(|fields| {
                                fields
                                    .iter()
                                    .map(|field| {
                                        (
                                            field["name"]
                                                .as_str()
                                                .unwrap_or_else(|| {
                                                    panic!("nominalTypes.{name}: variant field missing name")
                                                })
                                                .to_string(),
                                            parse_type(
                                                field["type"].as_str().unwrap_or_else(|| {
                                                    panic!("nominalTypes.{name}: variant field missing type")
                                                }),
                                            ),
                                        )
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        (
                            variant["name"]
                                .as_str()
                                .unwrap_or_else(|| panic!("nominalTypes.{name}: variant missing name"))
                                .to_string(),
                            fields,
                        )
                    }),
            ),
            "alias" => NominalType::alias(parse_type(
                decl.get("type")
                    .and_then(|value| value.as_str())
                    .unwrap_or_else(|| panic!("nominalTypes.{name}: alias needs 'type'")),
            )),
            other => panic!("nominalTypes.{name}: unknown nominal kind '{other}'"),
        };
        registry
            .declare(name.clone(), type_params, nominal)
            .unwrap_or_else(|error| panic!("nominalTypes.{name}: declaration failed: {error}"));
    }
    registry
}

fn parse_type_args(
    case: &serde_json::Value,
    registry: &NominalRegistry,
    id: &str,
) -> Vec<TypeSpec> {
    let schema = TypeSystemIndex::shared();
    let context = registry.type_context();
    case.get("typeArgs")
        .and_then(|value| value.as_array())
        .unwrap_or_else(|| panic!("{id}: typeArgs must be an array"))
        .iter()
        .map(|arg| {
            let text = arg
                .as_str()
                .unwrap_or_else(|| panic!("{id}: typeArgs entries must be strings"));
            TypeSpec::parse_in_context(text, schema, &context)
                .unwrap_or_else(|error| panic!("{id}: invalid type argument '{text}': {error}"))
        })
        .collect()
}

fn json_subset(expected: &serde_json::Value, actual: &serde_json::Value) -> bool {
    match (expected, actual) {
        (serde_json::Value::Object(expected), serde_json::Value::Object(actual)) => {
            expected.iter().all(|(key, expected_value)| {
                actual
                    .get(key)
                    .map(|actual_value| json_subset(expected_value, actual_value))
                    .unwrap_or(false)
            })
        }
        (serde_json::Value::Array(expected), serde_json::Value::Array(actual)) => {
            expected.len() == actual.len()
                && expected
                    .iter()
                    .zip(actual.iter())
                    .all(|(expected_item, actual_item)| json_subset(expected_item, actual_item))
        }
        _ => expected == actual,
    }
}

#[test]
fn conformance_vectors_match_floor_semantics() {
    let document = load_document();
    let registry = build_registry(&document);
    let provider = FloorProvider;
    let cases = document["cases"]
        .as_array()
        .expect("cases must be an array");
    assert!(
        !cases.is_empty(),
        "conformance vector file must not be empty"
    );

    for case in cases {
        let id = case["id"].as_str().expect("case id must be a string");
        let intrinsic = case["intrinsic"]
            .as_str()
            .expect("case intrinsic must be a string");
        let type_args = parse_type_args(case, &registry, id);
        let raw_inputs = case["inputs"]
            .as_array()
            .unwrap_or_else(|| panic!("{id}: inputs must be an array"));
        let inputs: Vec<CanonicalValue> = raw_inputs
            .iter()
            .enumerate()
            .map(|(index, input)| decode_value(input, &format!("{id}.inputs[{index}]")))
            .collect();

        let result = provider.call_with_registry(intrinsic, &type_args, &inputs, &registry);
        let expect = case["expect"]
            .as_object()
            .unwrap_or_else(|| panic!("{id}: expect must be an object"));

        if let Some(expected_outputs) = expect.get("outputs") {
            let actual = result.unwrap_or_else(|error| {
                panic!(
                    "{id}: expected success, got {error} (details: {:?})",
                    error.details
                )
            });
            let expected_outputs = expected_outputs
                .as_array()
                .unwrap_or_else(|| panic!("{id}: expect.outputs must be an array"));
            assert_eq!(
                actual.len(),
                expected_outputs.len(),
                "{id}: output count mismatch"
            );
            for (index, (expected_json, actual_value)) in
                expected_outputs.iter().zip(actual.iter()).enumerate()
            {
                let expected =
                    decode_value(expected_json, &format!("{id}.expect.outputs[{index}]"));
                assert!(
                    values_equal(&expected, actual_value),
                    "{id}: output {index} mismatch\n  expected: {expected:?}\n  actual:   {actual_value:?}"
                );
            }
        } else if let Some(expected_error) = expect.get("error") {
            let error = match result {
                Ok(_) => panic!("{id}: expected error, got success"),
                Err(error) => error,
            };
            let expected_category = expected_error["category"]
                .as_str()
                .unwrap_or_else(|| panic!("{id}: expect.error.category must be a string"));
            let expected_code = expected_error["code"]
                .as_str()
                .unwrap_or_else(|| panic!("{id}: expect.error.code must be a string"));
            assert_eq!(
                error.category.as_str(),
                expected_category,
                "{id}: error category mismatch ({error})"
            );
            assert_eq!(
                error.code, expected_code,
                "{id}: error code mismatch ({error})"
            );
            if let Some(expected_details) = expected_error.get("details") {
                let actual_details = error
                    .details
                    .as_ref()
                    .unwrap_or_else(|| panic!("{id}: expected details, but error had none"));
                assert!(
                    json_subset(expected_details, actual_details),
                    "{id}: error details mismatch\n  expected subset: {expected_details}\n  actual:          {actual_details}"
                );
            }
        } else {
            panic!("{id}: expect must contain exactly one of 'outputs' or 'error'");
        }
    }
}

#[test]
fn vector_file_schema_metadata_and_error_codes_are_valid() {
    let document = load_document();
    assert_eq!(
        document["schemaVersion"].as_u64(),
        Some(1),
        "vector file schemaVersion must be 1"
    );
    assert_eq!(
        document["semanticsVersion"].as_u64(),
        Some(CANONICAL_SEMANTICS_VERSION as u64),
        "vector semanticsVersion must match CANONICAL_SEMANTICS_VERSION"
    );
    assert!(
        document["description"]
            .as_str()
            .map(|text| !text.is_empty())
            .unwrap_or(false),
        "vector file must carry a description"
    );
    assert!(
        document["valueEncoding"]
            .as_str()
            .map(|text| !text.is_empty())
            .unwrap_or(false),
        "vector file must document its value encoding"
    );
    build_registry(&document);

    let semantics_source = include_str!("../src/semantics.rs");
    let mut documented_codes = BTreeSet::new();
    for line in semantics_source.lines() {
        let line = line.trim_start();
        let Some(rest) = line.strip_prefix("//! | `") else {
            continue;
        };
        if let Some(end) = rest.find('`') {
            documented_codes.insert(rest[..end].to_string());
        }
    }
    assert!(
        !documented_codes.is_empty(),
        "failed to read error code registry from semantics.rs module docs"
    );

    let cases = document["cases"]
        .as_array()
        .expect("cases must be an array");
    let mut ids = BTreeSet::new();
    for case in cases {
        let id = case["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .expect("each case needs a non-empty string id");
        assert!(ids.insert(id.to_string()), "duplicate case id '{id}'");
        assert!(
            case["intrinsic"]
                .as_str()
                .map(|text| !text.is_empty())
                .unwrap_or(false),
            "{id}: intrinsic must be a non-empty string"
        );
        assert!(
            case.get("typeArgs")
                .map(|value| value.is_array())
                .unwrap_or(false),
            "{id}: typeArgs must be an array"
        );
        assert!(
            case.get("inputs")
                .map(|value| value.is_array())
                .unwrap_or(false),
            "{id}: inputs must be an array"
        );
        let expect = case["expect"]
            .as_object()
            .unwrap_or_else(|| panic!("{id}: expect must be an object"));
        let has_outputs = expect.contains_key("outputs");
        let has_error = expect.contains_key("error");
        assert!(
            has_outputs ^ has_error,
            "{id}: expect must contain exactly one of 'outputs' or 'error'"
        );
        if let Some(error) = expect.get("error") {
            assert!(
                error.get("details").is_none() || error["details"].is_object(),
                "{id}: error details must be an object"
            );
            let category = error["category"]
                .as_str()
                .unwrap_or_else(|| panic!("{id}: error category must be a string"));
            assert!(
                SemanticCategory::parse(category).is_some(),
                "{id}: unknown semantic category '{category}'"
            );
            let code = error["code"]
                .as_str()
                .unwrap_or_else(|| panic!("{id}: error code must be a string"));
            assert!(
                documented_codes.contains(code),
                "{id}: stable error code '{code}' is not documented in semantics.rs module docs"
            );
        }
    }
}

#[test]
fn coverage_covers_all_intrinsics_with_partial_failures() {
    let document = load_document();
    let cases = document["cases"]
        .as_array()
        .expect("cases must be an array");
    let intrinsics = IntrinsicsIndex::shared();

    let mut success_counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut error_counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut referenced = BTreeSet::new();
    for case in cases {
        let intrinsic = case["intrinsic"]
            .as_str()
            .expect("case intrinsic must be a string");
        let spec = intrinsics
            .get(intrinsic)
            .unwrap_or_else(|| panic!("vector references unknown intrinsic '{intrinsic}'"));
        referenced.insert(spec.intrinsic.as_str());
        let expect = case["expect"]
            .as_object()
            .expect("expect must be an object");
        if expect.contains_key("outputs") {
            *success_counts.entry(spec.intrinsic.as_str()).or_default() += 1;
        } else {
            *error_counts.entry(spec.intrinsic.as_str()).or_default() += 1;
        }
    }

    for spec in intrinsics.all() {
        let name = spec.intrinsic.as_str();
        assert!(
            success_counts.get(name).copied().unwrap_or(0) >= 1,
            "intrinsic '{name}' has no successful conformance vector"
        );
        if spec.partial {
            assert!(
                error_counts.get(name).copied().unwrap_or(0) >= 1,
                "partial intrinsic '{name}' has no failure conformance vector"
            );
        }
    }
    let catalog: BTreeSet<&str> = intrinsics
        .all()
        .iter()
        .map(|spec| spec.intrinsic.as_str())
        .collect();
    assert_eq!(
        referenced, catalog,
        "vector file must cover exactly the built-in intrinsic catalog"
    );
}
