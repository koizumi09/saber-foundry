use std::collections::BTreeMap;
use std::process::Command;

use saber_wire::canonical::{coerce_canonical_value, coerce_json_value};
use saber_wire::nominal::NominalRegistry;
use saber_wire::rust_support::{
    __SaberType, __saber_decode_payload, __saber_encode_payload, SaberValue,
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
            map(&[
                ("expected", string("int")),
                ("index", CanonicalValue::Int(2)),
            ]),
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
            (
                "blame",
                map(&[("side", string("worker")), ("node", CanonicalValue::Int(1))]),
            ),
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
        let err = registry
            .coerce_value(&bad, &error_spec, "error")
            .unwrap_err();
        if index == 5 {
            assert_eq!(err.code, "float.non_finite", "{:?}", bad);
        } else {
            assert_eq!(err.code, "type.mismatch", "{:?}", bad);
        }
        let err = registry
            .checked_cast(&bad, &error_spec, "error")
            .unwrap_err();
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

fn nominal_wire_fixture() -> (NominalRegistry, NodePayloadSchema, Vec<CanonicalValue>) {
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
    let schema = NodePayloadSchema::from_type_pins_with_types(
        &[
            ("point", "Point"),
            ("shape", "Shape"),
            ("error", "Error"),
            ("result", "Result<Point>"),
        ],
        &[],
        &registry,
    )
    .unwrap();
    let point = map(&[
        ("label", string("origin")),
        ("count", CanonicalValue::Int(2)),
    ]);
    let shape = map(&[
        ("tag", string("Rect")),
        (
            "fields",
            map(&[
                ("height", CanonicalValue::Float(2.5)),
                ("width", CanonicalValue::Float(1.5)),
            ]),
        ),
    ]);
    let error = map(&[
        ("category", string("invocation")),
        ("code", string("node.exception")),
        ("message", string("kaput")),
        (
            "blame",
            map(&[("side", string("worker")), ("node", string("fail"))]),
        ),
        ("details", map(&[("index", CanonicalValue::Int(3))])),
    ]);
    let result = map(&[
        ("tag", string("Ok")),
        ("fields", map(&[("value", point.clone())])),
    ]);
    (registry, schema, vec![point, shape, error, result])
}

#[test]
fn rust_support_roundtrips_nominal_dynamic_shapes() {
    let (_, schema, values) = nominal_wire_fixture();
    let core_bytes = schema.encode_inputs(&values).unwrap();

    let ty = __SaberType::Value;
    let pins = [
        ("point", &ty),
        ("shape", &ty),
        ("error", &ty),
        ("result", &ty),
    ];
    let decoded = __saber_decode_payload(&core_bytes, &pins, "input").unwrap();
    let support_point = match &decoded[0] {
        SaberValue::Map(entries) => entries,
        other => panic!("expected map, got {other:?}"),
    };
    assert_eq!(
        support_point.get("label"),
        Some(&SaberValue::String("origin".to_string()))
    );
    assert_eq!(support_point.get("count"), Some(&SaberValue::Int(2)));
    let SaberValue::Map(shape) = &decoded[1] else {
        panic!("expected shape map");
    };
    assert_eq!(
        shape.get("tag"),
        Some(&SaberValue::String("Rect".to_string()))
    );
    let Some(SaberValue::Map(shape_fields)) = shape.get("fields") else {
        panic!("expected shape fields map");
    };
    assert_eq!(shape_fields.get("height"), Some(&SaberValue::Float(2.5)));
    assert_eq!(shape_fields.get("width"), Some(&SaberValue::Float(1.5)));
    let SaberValue::Map(error) = &decoded[2] else {
        panic!("expected error map");
    };
    assert_eq!(
        error.get("category"),
        Some(&SaberValue::String("invocation".to_string()))
    );
    assert_eq!(
        error.get("code"),
        Some(&SaberValue::String("node.exception".to_string()))
    );
    let SaberValue::Map(result) = &decoded[3] else {
        panic!("expected result map");
    };
    assert_eq!(
        result.get("tag"),
        Some(&SaberValue::String("Ok".to_string()))
    );

    // rust_support canonicalizes dynamic maps with sorted keys; the core
    // decoder accepts that order and returns the same structural values.
    let support_bytes = __saber_encode_payload(&decoded, &pins, "input").unwrap();
    assert_eq!(schema.decode_inputs(&support_bytes).unwrap(), values);
}

#[test]
fn python_wire_codec_roundtrips_nominal_dynamic_shapes() {
    let (_, schema, values) = nominal_wire_fixture();
    let core_bytes = schema.encode_inputs(&values).unwrap();
    let core_hex: String = core_bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let wire_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../saber-runtime/src/python/saber_wire.py"
    );
    let script = r#"
import importlib.util, sys
path, payload_hex = sys.argv[1], sys.argv[2]
spec = importlib.util.spec_from_file_location("saber_wire", path)
sw = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sw)

pins = [
    ("point", "Point"),
    ("shape", "Shape"),
    ("error", "Error"),
    ("result", "Result<Point>"),
]
# Worker parser accepts nominal/prelude names generically as dynamic shapes.
for text in ["Point", "Shape", "Error", "Result<Point>", "list<Point>", "map<string, Shape>", "Pair<int, Point>"]:
    parsed = sw.parse_type(text)
    assert parsed.is_message, text
    assert sw.format_type(parsed) == text, (sw.format_type(parsed), text)
for bad in ["Result", "Result<int, string>", "Error<int>", "Point<queue>"]:
    try:
        sw.parse_type(bad)
        raise AssertionError(f"expected parse failure for {bad}")
    except sw.PayloadError:
        pass

values = sw.decode_pins(pins, bytes.fromhex(payload_hex), "input")
point, shape, error, result = values
assert point == {"label": "origin", "count": 2}, point
assert shape == {"tag": "Rect", "fields": {"height": 2.5, "width": 1.5}}, shape
assert error["category"] == "invocation" and error["code"] == "node.exception", error
assert error["blame"] == {"side": "worker", "node": "fail"}, error
assert error["details"] == {"index": 3}, error
assert result == {"tag": "Ok", "fields": {"value": {"label": "origin", "count": 2}}}, result

# Re-encode the dynamic dict shapes; core validation remains the authority.
encoded = sw.encode_pins(pins, [point, shape, error, result], "input")
assert sw.decode_pins(pins, encoded, "input") == values
print(encoded.hex())
"#;
    let output = Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(wire_path)
        .arg(&core_hex)
        .output()
        .expect("python3 should be available for wire parity test");
    assert!(
        output.status.success(),
        "python nominal parity script failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let py_hex = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let py_bytes: Vec<u8> = (0..py_hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&py_hex[index..index + 2], 16).unwrap())
        .collect();
    assert_eq!(schema.decode_inputs(&py_bytes).unwrap(), values);
}

#[test]
fn python_wire_codec_handles_dynamic_pins_like_value() {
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

parsed = sw.parse_type("dynamic")
assert parsed.kind == "dynamic"
assert parsed.is_message
assert sw.format_type(parsed) == "dynamic"
for bad in ["list<dynamic>", "map<string, dynamic>", "Result<dynamic>"]:
    try:
        sw.parse_type(bad)
        raise AssertionError(f"expected parse failure for {bad}")
    except sw.PayloadError:
        pass

value = {"a": [None, True, 2, 2.5, "x"], "b": b"\x00\xff"}
dynamic_bytes = sw.encode_pins([("x", "dynamic")], [value], "input")
value_bytes = sw.encode_pins([("x", "Value")], [value], "input")
assert dynamic_bytes == value_bytes
assert sw.decode_pins([("x", "dynamic")], value_bytes, "input") == [value]

# Unsupported Python values fail output payload encoding.
class Custom:
    pass
try:
    sw.encode_pins([("out", "dynamic")], [Custom()], "output")
    raise AssertionError("expected unsupported value to fail")
except sw.PayloadError:
    pass

# Missing dynamic payload is an error like Value.
try:
    sw.decode_pins([("x", "dynamic")], b"", "input")
    raise AssertionError("expected missing dynamic value to fail")
except sw.PayloadError as exc:
    assert "missing value for type 'dynamic'" in str(exc), str(exc)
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
        "python dynamic parity script failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok");
}

#[test]
fn python_wire_codec_queue_type_and_event_frames_roundtrip() {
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

for text in ["queue<int>", "queue<Value>", "queue<list<map<string, int>>>"]:
    parsed = sw.parse_type(text)
    assert parsed.kind == "queue", text
    assert not parsed.is_message, text
    assert sw.format_type(parsed) == text, (sw.format_type(parsed), text)
    assert sw._contains_resource(parsed), text

for bad in ["queue", "callable", "job", "queue<queue<int>>", "list<queue<int>>", "queue<dynamic>"]:
    try:
        sw.parse_type(bad)
        raise AssertionError(f"expected parse failure for {bad}")
    except sw.PayloadError:
        pass

batch = sw.QueueBatch("commands", 1, [sw.encode_canonical_value(7), sw.encode_canonical_value({"a": 1})], True)
frame_bytes = sw.encode_session_frame(
    sw.SESSION_FRAME_COMMAND,
    exec_ordinal=1,
    exec_name="wake",
    queues=[batch],
    payload=b"\\x08\\x02",
)
frame = sw.decode_session_frame(frame_bytes)
assert frame.protocol_version == sw.PROTOCOL_VERSION == 6
assert frame.kind == sw.SESSION_FRAME_COMMAND
assert frame.exec_ordinal == 1 and frame.exec_name == "wake"
assert len(frame.queues) == 1
q = frame.queues[0]
assert q.pin_name == "commands" and q.pin_ordinal == 1 and q.closed
assert [sw.decode_canonical_value(item) for item in q.items] == [7, {"a": 1}]
assert frame.payload == b"\\x08\\x02"

event_bytes = sw.encode_session_frame(
    sw.SESSION_FRAME_EVENT,
    exec_ordinal=2,
    exec_name="clicked",
    payload=b"\\x01",
)
event = sw.decode_session_frame(event_bytes)
assert event.kind == sw.SESSION_FRAME_EVENT and event.exec_ordinal == 2
assert event.exec_name == "clicked" and event.payload == b"\\x01"
complete = sw.decode_session_frame(
    sw.encode_session_frame(sw.SESSION_FRAME_COMPLETE, status=0, payload=b"\\x02")
)
assert complete.kind == sw.SESSION_FRAME_COMPLETE and complete.payload == b"\\x02"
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
        "python queue/frame parity script failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok");
}

#[test]
fn python_session_frame_decoder_matches_core_version_and_kind_bounds() {
    use saber_wire::SessionFrame;

    // Missing field 1 decodes as protocol_version 0 (rejected by handshake).
    let missing_version = [0x10u8, 0x01];
    let core = SessionFrame::decode(&missing_version).unwrap();
    assert_eq!(core.protocol_version, 0);
    assert_eq!(core.kind, 1);

    // Kind is a uint32; values beyond u32 are rejected like core/Rust support.
    let kind_overflow = [0x10u8, 0x80, 0x80, 0x80, 0x80, 0x10];
    assert!(SessionFrame::decode(&kind_overflow).is_err());
    let kind_max = [0x10u8, 0xff, 0xff, 0xff, 0xff, 0x0f];
    assert_eq!(SessionFrame::decode(&kind_max).unwrap().kind, u32::MAX);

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

missing = sw.decode_session_frame(bytes([0x10, 0x01]))
assert missing.protocol_version == 0, missing.protocol_version
assert missing.protocol_version != sw.PROTOCOL_VERSION
assert missing.kind == 1, missing.kind

try:
    sw.decode_session_frame(bytes([0x10, 0x80, 0x80, 0x80, 0x80, 0x10]))
    raise AssertionError("expected kind overflow to fail")
except sw.WireError as exc:
    assert "uint32 range" in str(exc), str(exc)

max_kind = sw.decode_session_frame(bytes([0x10, 0xff, 0xff, 0xff, 0xff, 0x0f]))
assert max_kind.kind == 0xFFFFFFFF, max_kind.kind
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
        "python session-frame parity script failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok");
}

#[test]
fn worker_support_encodes_plain_maps_and_values_in_sorted_key_order() {
    use std::collections::HashMap;

    let value = CanonicalValue::Map(BTreeMap::from([
        (
            "a".to_string(),
            CanonicalValue::Map(BTreeMap::from([
                ("b".to_string(), CanonicalValue::Int(3)),
                ("y".to_string(), CanonicalValue::Int(2)),
            ])),
        ),
        (
            "m".to_string(),
            CanonicalValue::List(vec![CanonicalValue::Map(BTreeMap::from([
                ("c".to_string(), CanonicalValue::Int(5)),
                ("q".to_string(), CanonicalValue::Int(4)),
            ]))]),
        ),
        ("z".to_string(), CanonicalValue::Int(1)),
    ]));
    let schema = NodePayloadSchema::from_type_pins(&[("payload", "Value")], &[]).unwrap();
    let core_bytes = schema.encode_inputs(&[value]).unwrap();

    // Rust support stores maps in HashMaps; encoding must still sort keys.
    let mut nested_a = HashMap::new();
    nested_a.insert("y".to_string(), SaberValue::Int(2));
    nested_a.insert("b".to_string(), SaberValue::Int(3));
    let mut nested_m = HashMap::new();
    nested_m.insert("q".to_string(), SaberValue::Int(4));
    nested_m.insert("c".to_string(), SaberValue::Int(5));
    let mut root = HashMap::new();
    root.insert("z".to_string(), SaberValue::Int(1));
    root.insert("a".to_string(), SaberValue::Map(nested_a));
    root.insert(
        "m".to_string(),
        SaberValue::List(vec![SaberValue::Map(nested_m)]),
    );
    let ty = __SaberType::Value;
    let pins = [("payload", &ty)];
    let support_bytes = __saber_encode_payload(&[SaberValue::Map(root)], &pins, "input").unwrap();
    assert_eq!(support_bytes, core_bytes);

    let wire_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../saber-runtime/src/python/saber_wire.py"
    );
    let core_hex: String = core_bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let script = r#"
import importlib.util, sys
path, expected = sys.argv[1], sys.argv[2]
spec = importlib.util.spec_from_file_location("saber_wire", path)
sw = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sw)

# Deliberately unsorted insertion order at every nesting level.
value = {"z": 1, "a": {"y": 2, "b": 3}, "m": [{"q": 4, "c": 5}]}
encoded = sw.encode_pins([("payload", "Value")], [value], "input")
assert encoded.hex() == expected, (encoded.hex(), expected)
print("ok")
"#;
    let output = Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(wire_path)
        .arg(&core_hex)
        .output()
        .expect("python3 should be available for wire parity test");
    assert!(
        output.status.success(),
        "python sorted-map parity script failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok");
}

#[test]
fn python_worker_sorts_plain_maps_nested_in_nominal_dynamic_shapes() {
    use saber_wire::{NominalRegistry, TypeSpec};

    let mut registry = NominalRegistry::new();
    registry
        .declare_record(
            "Point",
            Vec::new(),
            [
                ("zeta", TypeSpec::String),
                ("payload", TypeSpec::Map(Box::new(TypeSpec::Int))),
            ],
        )
        .unwrap();
    let schema =
        NodePayloadSchema::from_type_pins_with_types(&[("point", "Point")], &[], &registry)
            .unwrap();
    let point = CanonicalValue::Map(BTreeMap::from([
        (
            "payload".to_string(),
            CanonicalValue::Map(BTreeMap::from([
                ("a".to_string(), CanonicalValue::Int(2)),
                ("z".to_string(), CanonicalValue::Int(1)),
            ])),
        ),
        ("zeta".to_string(), string("p")),
    ]));
    let point_bytes = schema.encode_inputs(&[point]).unwrap();

    let result_schema =
        NodePayloadSchema::from_type_pins(&[("result", "Result<map<string, int>>")], &[]).unwrap();
    let result = CanonicalValue::Map(BTreeMap::from([
        (
            "fields".to_string(),
            CanonicalValue::Map(BTreeMap::from([(
                "value".to_string(),
                CanonicalValue::Map(BTreeMap::from([
                    ("a".to_string(), CanonicalValue::Int(2)),
                    ("z".to_string(), CanonicalValue::Int(1)),
                ])),
            )])),
        ),
        ("tag".to_string(), CanonicalValue::String("Ok".to_string())),
    ]));
    let result_bytes = result_schema.encode_inputs(&[result]).unwrap();

    let wire_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../saber-runtime/src/python/saber_wire.py"
    );
    let point_hex: String = point_bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let result_hex: String = result_bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let script = r#"
import importlib.util, sys
path, point_expected, result_expected = sys.argv[1], sys.argv[2], sys.argv[3]
spec = importlib.util.spec_from_file_location("saber_wire", path)
sw = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sw)

point = {"zeta": "p", "payload": {"z": 1, "a": 2}}
point_bytes = sw.encode_pins([("point", "Point")], [point], "input")
assert point_bytes.hex() == point_expected, (point_bytes.hex(), point_expected)

result = {"tag": "Ok", "fields": {"value": {"z": 1, "a": 2}}}
result_bytes = sw.encode_pins(
    [("result", "Result<map<string, int>>")], [result], "input"
)
assert result_bytes.hex() == result_expected, (result_bytes.hex(), result_expected)
print("ok")
"#;
    let output = Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(wire_path)
        .arg(&point_hex)
        .arg(&result_hex)
        .output()
        .expect("python3 should be available for wire parity test");
    assert!(
        output.status.success(),
        "python nominal map-order parity script failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok");
}
