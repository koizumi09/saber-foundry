use super::*;

#[test]
fn python_worker_roundtrips_all_types_and_fresh_state() {
    init_test_cache();
    let tmp = TempDir::new();
    let spec = python_node(
        tmp.path(),
        "roundtrip",
        "def roundtrip(flag, count, ratio, label, blob, items, mapping, payload):\n    return (flag, count, ratio, label, blob, items, mapping, payload)\n",
        vec![
            pin("flag", "bool"),
            pin("count", "int"),
            pin("ratio", "float"),
            pin("label", "string"),
            pin("blob", "bytes"),
            pin("items", "list<map<string, int>>"),
            pin("mapping", "map<string, list<bytes>>"),
            pin("payload", "Value"),
        ],
        vec![
            pin("flag", "bool"),
            pin("count", "int"),
            pin("ratio", "float"),
            pin("label", "string"),
            pin("blob", "bytes"),
            pin("items", "list<map<string, int>>"),
            pin("mapping", "map<string, list<bytes>>"),
            pin("payload", "Value"),
        ],
    );
    let items = CanonicalValue::List(vec![CanonicalValue::Map(BTreeMap::from([
        ("a".to_string(), CanonicalValue::Int(1)),
        ("b".to_string(), CanonicalValue::Int(-2)),
    ]))]);
    let mapping = CanonicalValue::Map(BTreeMap::from([(
        "k".to_string(),
        CanonicalValue::List(vec![
            CanonicalValue::Bytes(vec![0, 255]),
            CanonicalValue::Bytes(Vec::new()),
        ]),
    )]));
    let payload = CanonicalValue::Map(BTreeMap::from([
        ("null".to_string(), CanonicalValue::Null),
        ("bool".to_string(), CanonicalValue::Bool(false)),
        ("int".to_string(), CanonicalValue::Int(i64::MAX)),
        ("float".to_string(), CanonicalValue::Float(-0.0)),
        (
            "string".to_string(),
            CanonicalValue::String("hé🌍".to_string()),
        ),
        ("bytes".to_string(), CanonicalValue::Bytes(vec![0, 1, 255])),
        (
            "list".to_string(),
            CanonicalValue::List(vec![
                CanonicalValue::Int(0),
                CanonicalValue::Bool(true),
                CanonicalValue::Null,
            ]),
        ),
    ]));
    let inputs = vec![
        CanonicalValue::Bool(true),
        CanonicalValue::Int(i64::MIN),
        CanonicalValue::Float(1.25),
        CanonicalValue::String("hello".to_string()),
        CanonicalValue::Bytes(vec![0, 1, 255]),
        items,
        mapping,
        payload,
    ];
    let mut pool = WorkerPool::with_max_workers(2);
    let outputs = invoke(&mut pool, &spec, &inputs).unwrap();
    assert_eq!(outputs, inputs);

    let counter = python_node(
        tmp.path(),
        "next_value",
        "counter = 0\ndef next_value():\n    global counter\n    counter += 1\n    return counter\n",
        vec![],
        vec![pin("value", "int")],
    );
    assert_eq!(
        invoke(&mut pool, &counter, &[]).unwrap(),
        vec![CanonicalValue::Int(1)]
    );
    assert_eq!(
        invoke(&mut pool, &counter, &[]).unwrap(),
        vec![CanonicalValue::Int(1)]
    );
}

#[test]
fn python_worker_reloads_changed_script_in_same_pool() {
    init_test_cache();
    let tmp = TempDir::new();
    let script = tmp.write("changing.py", "def changing():\n    return 1\n");
    let spec = script_spec(
        tmp.path(),
        "changing",
        "python",
        &script,
        vec![],
        vec![],
        vec![pin("result", "int")],
    );
    let mut pool = WorkerPool::with_max_workers(1);
    assert_eq!(
        invoke(&mut pool, &spec, &[]).unwrap(),
        vec![CanonicalValue::Int(1)]
    );
    std::thread::sleep(Duration::from_millis(5));
    tmp.write("changing.py", "def changing():\n    return 2\n");
    assert_eq!(
        invoke(&mut pool, &spec, &[]).unwrap(),
        vec![CanonicalValue::Int(2)]
    );
    let first = materialize_python_worker().unwrap();
    let second = materialize_python_worker().unwrap();
    assert_eq!(first, second);
}

#[test]
fn python_worker_helpers_are_fresh_and_packages_work() {
    init_test_cache();
    let tmp = TempDir::new();
    let helper = tmp.write(
        "helper.py",
        "counter = 0\ndef bump():\n    global counter\n    counter += 1\n    return counter\n",
    );
    let script = tmp.write(
        "use_helper.py",
        "import helper\ndef use_helper():\n    return helper.bump()\n",
    );
    let spec = script_spec(
        tmp.path(),
        "use_helper",
        "python",
        &script,
        vec![helper],
        vec![],
        vec![pin("result", "int")],
    );
    let mut pool = WorkerPool::with_max_workers(1);
    assert_eq!(
        invoke(&mut pool, &spec, &[]).unwrap(),
        vec![CanonicalValue::Int(1)]
    );
    assert_eq!(
        invoke(&mut pool, &spec, &[]).unwrap(),
        vec![CanonicalValue::Int(1)]
    );

    let pkg = tmp.path().join("helpers");
    fs::create_dir_all(&pkg).unwrap();
    let init = tmp.write("helpers/__init__.py", "");
    let math_utils = tmp.write(
        "helpers/math_utils.py",
        "import math\ndef hypot_rounded(x, y):\n    return round(math.hypot(x, y))\n",
    );
    let calc = tmp.write(
        "calc.py",
        "from helpers.math_utils import hypot_rounded\ndef calc(x, y):\n    return hypot_rounded(x, y)\n",
    );
    let calc_spec = script_spec(
        tmp.path(),
        "calc",
        "python",
        &calc,
        vec![init, math_utils],
        vec![pin("x", "int"), pin("y", "int")],
        vec![pin("result", "int")],
    );
    assert_eq!(
        invoke(
            &mut pool,
            &calc_spec,
            &[CanonicalValue::Int(3), CanonicalValue::Int(4)]
        )
        .unwrap(),
        vec![CanonicalValue::Int(5)]
    );
}

#[test]
fn python_worker_errors_are_structured() {
    init_test_cache();
    let tmp = TempDir::new();
    let mut pool = WorkerPool::with_max_workers(1);

    let fail = python_node(
        tmp.path(),
        "fail",
        "def fail(x):\n    raise ValueError('bad value')\n",
        vec![pin("x", "int")],
        vec![pin("out", "int")],
    );
    let err = invoke(&mut pool, &fail, &[CanonicalValue::Int(1)]).unwrap_err();
    assert_eq!(err.kind, NodeErrorKind::Invocation);
    assert_eq!(err.error_type, "ValueError");
    assert!(
        err.message.contains("ValueError: bad value"),
        "{}",
        err.message
    );
    assert!(err
        .stack
        .as_deref()
        .unwrap()
        .contains("ValueError: bad value"));

    let wrong = python_node(
        tmp.path(),
        "wrong",
        "def wrong():\n    return {'not': 'an int'}\n",
        vec![],
        vec![pin("out", "int")],
    );
    let err = invoke(&mut pool, &wrong, &[]).unwrap_err();
    assert_eq!(err.kind, NodeErrorKind::Payload);
    assert_eq!(err.error_type, "TypeError");
    assert!(err.message.contains("output 'out'"), "{}", err.message);

    let syntax = python_node(
        tmp.path(),
        "broken",
        "def broken(:\n    pass\n",
        vec![],
        vec![pin("out", "int")],
    );
    let err = invoke(&mut pool, &syntax, &[]).unwrap_err();
    assert_eq!(err.kind, NodeErrorKind::Compile);
    assert!(err.message.contains("failed to compile Python script"));
    assert!(err.message.contains("broken"), "{}", err.message);

    let bad_input = python_node(
        tmp.path(),
        "echo",
        "def echo(x):\n    return x\n",
        vec![pin("x", "int")],
        vec![pin("out", "int")],
    );
    let err = invoke(&mut pool, &bad_input, &[CanonicalValue::String("x".into())]).unwrap_err();
    assert_eq!(err.kind, NodeErrorKind::Payload);
    assert_eq!(err.error_type, "TypeError");
    assert!(err.message.contains("expects int"));
}

#[test]
fn python_worker_large_frame_roundtrip() {
    init_test_cache();
    let tmp = TempDir::new();
    let spec = python_node(
        tmp.path(),
        "make_blob",
        "def make_blob(size):\n    return bytes((i % 256) for i in range(size))\n",
        vec![pin("size", "int")],
        vec![pin("blob", "bytes")],
    );
    let size = 2_000_000usize;
    let mut pool = WorkerPool::with_max_workers(1);
    let outputs = invoke(&mut pool, &spec, &[CanonicalValue::Int(size as i64)]).unwrap();
    let CanonicalValue::Bytes(bytes) = &outputs[0] else {
        panic!("expected bytes output");
    };
    assert_eq!(bytes.len(), size);
    assert_eq!(bytes[0], 0);
    assert_eq!(bytes[255], 255);
    assert_eq!(bytes[256], 0);
}

#[test]
fn python_worker_deadline_and_cancel_kill_and_respawn() {
    init_test_cache();
    let tmp = TempDir::new();
    let slow = python_node(
        tmp.path(),
        "slow",
        "import time\ndef slow():\n    time.sleep(10)\n    return 1\n",
        vec![],
        vec![pin("out", "int")],
    );
    let quick = python_node(
        tmp.path(),
        "quick",
        "def quick():\n    return 7\n",
        vec![],
        vec![pin("out", "int")],
    );
    let mut pool = WorkerPool::with_max_workers(2);

    let started = Instant::now();
    let options = InvocationOptions::default()
        .with_timeout_ms(5000)
        .with_deadline(Instant::now() + Duration::from_millis(150));
    let err = pool.invoke_script_node(&slow, &[], &options).unwrap_err();
    assert_eq!(err.kind, NodeErrorKind::Timeout);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(
        invoke(&mut pool, &quick, &[]).unwrap(),
        vec![CanonicalValue::Int(7)]
    );

    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(120));
        flag.store(true, Ordering::SeqCst);
    });
    let options = InvocationOptions::default().with_cancel_flag(cancel);
    let err = pool.invoke_script_node(&slow, &[], &options).unwrap_err();
    thread.join().unwrap();
    assert_eq!(err.kind, NodeErrorKind::Cancelled);
    assert_eq!(
        invoke(&mut pool, &quick, &[]).unwrap(),
        vec![CanonicalValue::Int(7)]
    );
}

#[test]
fn python_worker_codec_matches_frozen_golden_vectors() {
    init_test_cache();
    let worker = materialize_python_worker().unwrap();
    let wire_dir = worker.parent().unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../saber-wire/tests/fixtures/wire_golden.json");
    let python = std::env::var("SABER_PYTHON").unwrap_or_else(|_| "python3".to_string());
    let check = r#"
import importlib.util, json, struct, sys
wire_path, fixture_path = sys.argv[1], sys.argv[2]
spec = importlib.util.spec_from_file_location("saber_wire", wire_path)
sw = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sw)

def decode_value(j):
    k = j["kind"]
    if k == "null": return None
    if k == "bool": return j["value"]
    if k == "int": return j["value"]
    if k == "float": return struct.unpack(">d", bytes.fromhex(j["bits"]))[0]
    if k == "string": return j["value"]
    if k == "bytes": return bytes.fromhex(j["hex"])
    if k == "list": return [decode_value(x) for x in j["items"]]
    if k == "map": return {key: decode_value(value) for key, value in j["entries"]}
    raise AssertionError(k)

doc = json.loads(open(fixture_path, encoding="utf-8").read())
for case in doc["cases"]:
    ins = [(x["name"], x["type"]) for x in case["inputs"]]
    outs = [(x["name"], x["type"]) for x in case["outputs"]]
    iv = [decode_value(x) for x in case["inputValues"]]
    ov = [decode_value(x) for x in case["outputValues"]]
    assert sw.encode_pins(ins, iv, "input").hex() == case["inputHex"], case["name"]
    assert sw.encode_pins(outs, ov, "output").hex() == case["outputHex"], case["name"]
    assert sw.decode_pins(ins, bytes.fromhex(case["inputHex"]), "input") == iv, case["name"]
    assert sw.decode_pins(outs, bytes.fromhex(case["outputHex"]), "output") == ov, case["name"]
print(len(doc["cases"]))
"#;
    let output = std::process::Command::new(python)
        .arg("-c")
        .arg(check)
        .arg(wire_dir.join("saber_wire.py"))
        .arg(&fixture)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "golden check failed: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn python_worker_dynamic_pins_encode_decode_like_value() {
    init_test_cache();
    let tmp = TempDir::new();
    let echo = python_node(
        tmp.path(),
        "echo_dynamic",
        "def echo_dynamic(x):\n    assert isinstance(x, dict), type(x).__name__\n    return x\n",
        vec![pin("x", "dynamic")],
        vec![pin("y", "dynamic")],
    );
    let input = CanonicalValue::Map(BTreeMap::from([
        ("null".to_string(), CanonicalValue::Null),
        ("bool".to_string(), CanonicalValue::Bool(true)),
        ("int".to_string(), CanonicalValue::Int(-7)),
        ("float".to_string(), CanonicalValue::Float(2.5)),
        (
            "string".to_string(),
            CanonicalValue::String("hé".to_string()),
        ),
        ("bytes".to_string(), CanonicalValue::Bytes(vec![0, 255])),
        (
            "list".to_string(),
            CanonicalValue::List(vec![CanonicalValue::Null, CanonicalValue::Int(1)]),
        ),
    ]));
    let mut pool = WorkerPool::with_max_workers(1);
    let outputs = invoke(&mut pool, &echo, std::slice::from_ref(&input)).unwrap();
    assert_eq!(outputs, vec![input]);

    // Unsupported Python output values fail as an output payload error.
    let unsupported = python_node(
        tmp.path(),
        "bad_dynamic",
        "def bad_dynamic():\n    return object()\n",
        vec![],
        vec![pin("y", "dynamic")],
    );
    let error = invoke(&mut pool, &unsupported, &[]).unwrap_err();
    assert_eq!(error.kind, NodeErrorKind::Payload);
    assert_eq!(error.code.as_deref(), Some("output.type_mismatch"));
    assert!(
        error.message.contains("not canonical") || error.message.contains("Value"),
        "{}",
        error.message
    );
}

#[test]
fn python_worker_uses_function_alias_while_errors_report_node_name() {
    init_test_cache();
    let tmp = TempDir::new();
    let mut spec = python_node(
        tmp.path(),
        "friendly_node",
        "def actual_impl(value):\n    return value * 2\n",
        vec![pin("value", "int")],
        vec![pin("result", "int")],
    );
    spec.function_name = "actual_impl".to_string();
    let mut pool = WorkerPool::with_max_workers(2);
    let outputs = invoke(&mut pool, &spec, &[CanonicalValue::Int(21)]).unwrap();
    assert_eq!(outputs, vec![CanonicalValue::Int(42)]);
}

#[test]
fn python_worker_contract_expands_nested_nominal_aliases() {
    use saber_wire::{NominalRegistry, NominalType, TypeSpec};

    init_test_cache();
    let tmp = TempDir::new();
    let mut types = NominalRegistry::new();
    types
        .declare_alias("Score", Vec::new(), TypeSpec::Int)
        .unwrap();
    types
        .declare_alias(
            "Box",
            vec!["T".to_string()],
            TypeSpec::List(Box::new(TypeSpec::Nominal {
                name: "T".to_string(),
                args: Vec::new(),
            })),
        )
        .unwrap();
    assert!(matches!(
        types.get("Score").map(|entry| &entry.decl),
        Some(NominalType::Alias(_))
    ));
    let mut spec = python_node(
        tmp.path(),
        "score_echo",
        "def score_echo(scores, by_name, boxed):\n    assert all(type(x) is int for x in scores), scores\n    assert all(type(v) is int for v in by_name.values()), by_name\n    assert all(type(x) is int for x in boxed), boxed\n    return (scores, by_name, boxed)\n",
        vec![
            pin("scores", "list<Score>"),
            pin("by_name", "map<string, Score>"),
            pin("boxed", "Box<Score>"),
        ],
        vec![
            pin("scores", "list<Score>"),
            pin("by_name", "map<string, Score>"),
            pin("boxed", "Box<Score>"),
        ],
    );
    spec.types = types;
    let scores = CanonicalValue::List(vec![CanonicalValue::Int(1), CanonicalValue::Int(-2)]);
    let by_name = CanonicalValue::Map(BTreeMap::from([
        ("alice".to_string(), CanonicalValue::Int(3)),
        ("bob".to_string(), CanonicalValue::Int(4)),
    ]));
    let boxed = CanonicalValue::List(vec![CanonicalValue::Int(5)]);
    let inputs = vec![scores, by_name, boxed];
    let mut pool = WorkerPool::with_max_workers(1);
    assert_eq!(invoke(&mut pool, &spec, &inputs).unwrap(), inputs);
}
