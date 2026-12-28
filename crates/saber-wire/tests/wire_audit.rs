use std::collections::BTreeMap;
use std::process::Command;

use saber_wire::canonical::{coerce_canonical_value, coerce_json_value};
use saber_wire::nominal::NominalRegistry;
use saber_wire::rust_support::{
    __saber_decode_payload, __saber_encode_payload, __SaberType, SaberValue,
};
use saber_wire::{CanonicalValue, NodePayloadSchema, TypeSpec};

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
fn substitute_terminates_on_cyclic_or_self_bindings() {
    let t = TypeSpec::Nominal {
        name: "T".into(),
        args: vec![],
    };
    let u = TypeSpec::Nominal {
        name: "U".into(),
        args: vec![],
    };

    let mut self_binding = BTreeMap::new();
    self_binding.insert("T".to_string(), t.clone());
    assert_eq!(t.substitute(&self_binding), t);

    let list_t = TypeSpec::List(Box::new(t.clone()));
    let mut list_binding = BTreeMap::new();
    list_binding.insert("T".to_string(), list_t.clone());
    assert_eq!(t.substitute(&list_binding), list_t);

    let mut cycle = BTreeMap::new();
    cycle.insert("T".to_string(), u.clone());
    cycle.insert("U".to_string(), t.clone());
    let result = t.substitute(&cycle);
    assert!(matches!(
        result,
        TypeSpec::Nominal { ref name, args } if (name == "T" || name == "U") && args.is_empty()
    ));
}

#[test]
fn canonical_coercion_rejects_excessive_value_nesting() {
    let mut value = CanonicalValue::Int(7);
    for _ in 0..300 {
        value = CanonicalValue::List(vec![value]);
    }
    let spec = TypeSpec::parse("Value").unwrap();
    let err = coerce_canonical_value(&value, &spec, "value").unwrap_err();
    assert!(err.message.contains("depth"), "{}", err.message);

    let mut json = serde_json::Value::from(7);
    for _ in 0..300 {
        json = serde_json::Value::Array(vec![json]);
    }
    let err = coerce_json_value(&json, &spec, "value").unwrap_err();
    assert!(err.message.contains("depth"), "{}", err.message);
}

#[test]
fn enum_unit_variant_rejects_null_fields() {
    let mut registry = NominalRegistry::new();
    registry
        .declare_enum("Shape", Vec::new(), [("Empty", Vec::new())])
        .unwrap();
    let shape = TypeSpec::Nominal {
        name: "Shape".into(),
        args: vec![],
    };
    let bad = map(&[("tag", string("Empty")), ("fields", CanonicalValue::Null)]);
    let err = registry.coerce_value(&bad, &shape, "shape").unwrap_err();
    assert_eq!(err.code, "type.mismatch");
    let err = registry.checked_cast(&bad, &shape, "shape").unwrap_err();
    assert_eq!(err.code, "value.cast");
}

#[test]
fn error_validation_checks_category_and_optional_field_shapes() {
    let registry = NominalRegistry::new();
    let error_spec = TypeSpec::parse("Error").unwrap();
    let valid = map(&[
        ("category", string("invocation")),
        ("code", string("int.div_zero")),
        ("message", string("division by zero")),
        (
            "blame",
            map(&[
                ("side", string("operation")),
                ("node", string("node.a")),
                ("pin", string("x")),
            ]),
        ),
        (
            "details",
            map(&[("expected", string("int")), ("index", CanonicalValue::Int(2))]),
        ),
        ("trace", string("trace")),
        ("stack", string("stack")),
    ]);
    assert_eq!(
        registry.checked_cast(&valid, &error_spec, "error").unwrap(),
        valid
    );

    let cases: Vec<CanonicalValue> = vec![
        map(&[
            ("category", string("bogus")),
            ("code", string("x")),
            ("message", string("m")),
        ]),
        map(&[
            ("category", string("invocation")),
            ("code", string("x")),
            ("message", string("m")),
            ("blame", CanonicalValue::Int(1)),
        ]),
        map(&[
            ("category", string("invocation")),
            ("code", string("x")),
            ("message", string("m")),
            ("blame", map(&[("side", string("worker"))])),
        ]),
        map(&[
            ("category", string("invocation")),
            ("code", string("x")),
            ("message", string("m")),
            ("blame", map(&[("side", string("worker")), ("node", CanonicalValue::Int(1))])),
        ]),
        map(&[
            ("category", string("invocation")),
            ("code", string("x")),
            ("message", string("m")),
            ("details", string("not a map")),
        ]),
        map(&[
            ("category", string("invocation")),
            ("code", string("x")),
            ("message", string("m")),
            ("details", map(&[("bad", CanonicalValue::Float(f64::NAN))])),
        ]),
        map(&[
            ("category", string("invocation")),
            ("code", string("x")),
            ("message", string("m")),
            ("trace", CanonicalValue::Int(1)),
        ]),
    ];
    for (index, bad) in cases.into_iter().enumerate() {
        let err = registry.coerce_value(&bad, &error_spec, "error").unwrap_err();
        if index == 5 {
            assert_eq!(err.code, "float.non_finite", "{:?}", bad);
        } else {
            assert_eq!(err.code, "type.mismatch", "{:?}", bad);
        }
        let err = registry.checked_cast(&bad, &error_spec, "error").unwrap_err();
        assert_eq!(err.code, "value.cast", "{:?}", bad);
    }
}

#[test]
fn rust_payload_and_worker_support_agree_on_nested_value_depth() {
    const DEPTH: usize = 70;
    let mut canonical = CanonicalValue::Null;
    let mut support_value = SaberValue::Null;
    for _ in 0..DEPTH {
        canonical = CanonicalValue::List(vec![canonical]);
        support_value = SaberValue::List(vec![support_value]);
    }

    let schema = NodePayloadSchema::from_type_pins(&[("payload", "Value")], &[]).unwrap();
    let core_bytes = schema.encode_inputs(&[canonical.clone()]).unwrap();
    let core_decoded = schema.decode_inputs(&core_bytes).unwrap();
    assert_eq!(core_decoded, vec![canonical.clone()]);

    let ty = __SaberType::Value;
    let pins = [("payload", &ty)];
    let support_bytes = __saber_encode_payload(&[support_value.clone()], &pins, "input").unwrap();
    assert_eq!(support_bytes, core_bytes);
    let support_decoded = __saber_decode_payload(&core_bytes, &pins, "input").unwrap();
    assert_eq!(support_decoded, vec![support_value]);

    // Both reject beyond the frozen nesting limit.
    let mut too_deep_canonical = CanonicalValue::Null;
    let mut too_deep_support = SaberValue::Null;
    for _ in 0..129 {
        too_deep_canonical = CanonicalValue::List(vec![too_deep_canonical]);
        too_deep_support = SaberValue::List(vec![too_deep_support]);
    }
    assert!(schema.encode_inputs(&[too_deep_canonical]).is_err());
    assert!(__saber_encode_payload(&[too_deep_support], &pins, "input").is_err());

}

#[test]
fn python_wire_codec_depth_and_numeric_parity() {
    let wire_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../saber-runtime/src/python/saber_wire.py"
    );
    let script = r#"
import importlib.util, sys
path = sys.argv[1]
spec = importlib.util.spec_from_file_location("saber_wire", path)
sw = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sw)

# Type parser depth matches Rust's 128-level limit.
ok_type = "list<" * 128 + "int" + ">" * 128
sw.parse_type(ok_type)
deep_type = "list<" * 129 + "int" + ">" * 129
try:
    sw.parse_type(deep_type)
    raise AssertionError("expected deep type to fail")
except sw.PayloadError:
    pass

# Nested Value values round-trip up to the wire nesting limit and fail past it.
x = None
for _ in range(70):
    x = [x]
encoded = sw.encode_pins([("v", "Value")], [x], "input")
assert sw.decode_pins([("v", "Value")], encoded, "input") == [x]

deep = None
for _ in range(140):
    deep = [deep]
try:
    sw.encode_pins([("v", "Value")], [deep], "input")
    raise AssertionError("expected deep value to fail")
except sw.PayloadError:
    pass

# Out-of-range ints rejected structurally even where float is expected.
try:
    sw.coerce_value(10**400, sw.parse_type("float"), "value")
    raise AssertionError("expected huge int to fail")
except sw.PayloadError:
    pass
assert sw.coerce_value(2**63 - 1, sw.parse_type("float"), "value") == float(2**63 - 1)
print("ok")
"#;
    let output = Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(wire_path)
        .output()
        .expect("python3 should be available for wire parity test");
    assert!(
        output.status.success(),
        "python parity script failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok");
}
