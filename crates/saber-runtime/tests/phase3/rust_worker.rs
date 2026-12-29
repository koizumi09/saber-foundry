use super::*;

#[test]
fn rust_worker_roundtrips_types_any_and_errors() {
    init_test_cache();
    let tmp = TempDir::new();
    let script = r#"
use std::collections::HashMap;

pub fn roundtrip(
    flag: bool,
    count: i64,
    ratio: f64,
    label: String,
    blob: Vec<u8>,
    items: Vec<HashMap<String, i64>>,
    payload: SaberValue,
) -> (bool, i64, f64, String, Vec<u8>, Vec<HashMap<String, i64>>, SaberValue) {
    (flag, count, ratio, label, blob, items, payload)
}

pub fn no_outputs(x: i64) {
    let _ = x + 1;
}

pub fn sum_map(value: HashMap<String, Vec<i64>>) -> i64 {
    value.values().flat_map(|items| items.iter()).sum()
}

pub fn make_any() -> SaberValue {
    let mut map = HashMap::new();
    map.insert("text".to_string(), SaberValue::String("ok".to_string()));
    map.insert(
        "items".to_string(),
        SaberValue::List(vec![SaberValue::Null, SaberValue::Bool(true), SaberValue::Int(9)]),
    );
    SaberValue::Map(map)
}

pub fn boom(x: i64) -> i64 {
    if x == 0 {
        panic!("boom on zero");
    }
    10 / x
}

pub fn crash() -> i64 {
    std::process::exit(3);
}

pub fn error_code(error: SaberValue) -> String {
    if let SaberValue::Map(entries) = error {
        if let Some(SaberValue::String(code)) = entries.get("code") {
            return code.clone();
        }
    }
    "missing".to_string()
}
"#;
    let spec = rust_node(
        tmp.path(),
        "roundtrip",
        script,
        vec![
            pin("flag", "bool"),
            pin("count", "int"),
            pin("ratio", "float"),
            pin("label", "string"),
            pin("blob", "bytes"),
            pin("items", "list<map<string, int>>"),
            pin("payload", "Value"),
        ],
        vec![
            pin("flag", "bool"),
            pin("count", "int"),
            pin("ratio", "float"),
            pin("label", "string"),
            pin("blob", "bytes"),
            pin("items", "list<map<string, int>>"),
            pin("payload", "Value"),
        ],
    );
    let items = CanonicalValue::List(vec![CanonicalValue::Map(BTreeMap::from([(
        "k".to_string(),
        CanonicalValue::Int(-5),
    )]))]);
    let payload = CanonicalValue::Map(BTreeMap::from([
        ("null".to_string(), CanonicalValue::Null),
        ("bool".to_string(), CanonicalValue::Bool(false)),
        ("int".to_string(), CanonicalValue::Int(i64::MIN)),
        ("float".to_string(), CanonicalValue::Float(2.5)),
        (
            "string".to_string(),
            CanonicalValue::String("hé".to_string()),
        ),
        ("bytes".to_string(), CanonicalValue::Bytes(vec![0, 1, 255])),
    ]));
    let inputs = vec![
        CanonicalValue::Bool(true),
        CanonicalValue::Int(i64::MAX),
        CanonicalValue::Float(-0.0),
        CanonicalValue::String("rust".to_string()),
        CanonicalValue::Bytes(vec![0, 2, 255]),
        items,
        payload,
    ];
    let mut pool = WorkerPool::with_max_workers(2);
    let outputs = invoke(&mut pool, &spec, &inputs).unwrap();
    assert_eq!(outputs, inputs);

    let no_outputs = rust_node(
        tmp.path(),
        "no_outputs",
        script,
        vec![pin("x", "int")],
        vec![],
    );
    assert_eq!(
        invoke(&mut pool, &no_outputs, &[CanonicalValue::Int(4)]).unwrap(),
        Vec::<CanonicalValue>::new()
    );

    let sum_map = rust_node(
        tmp.path(),
        "sum_map",
        script,
        vec![pin("value", "map<string, list<int>>")],
        vec![pin("total", "int")],
    );
    let mapping = CanonicalValue::Map(BTreeMap::from([
        (
            "a".to_string(),
            CanonicalValue::List(vec![CanonicalValue::Int(1), CanonicalValue::Int(2)]),
        ),
        (
            "b".to_string(),
            CanonicalValue::List(vec![CanonicalValue::Int(3)]),
        ),
    ]));
    assert_eq!(
        invoke(&mut pool, &sum_map, &[mapping]).unwrap(),
        vec![CanonicalValue::Int(6)]
    );

    let make_any = rust_node(
        tmp.path(),
        "make_any",
        script,
        vec![],
        vec![pin("value", "Value")],
    );
    let any_output = invoke(&mut pool, &make_any, &[]).unwrap();
    assert_eq!(
        any_output,
        vec![CanonicalValue::Map(BTreeMap::from([
            (
                "items".to_string(),
                CanonicalValue::List(vec![
                    CanonicalValue::Null,
                    CanonicalValue::Bool(true),
                    CanonicalValue::Int(9),
                ])
            ),
            ("text".to_string(), CanonicalValue::String("ok".to_string())),
        ]))]
    );

    let error_code = rust_node(
        tmp.path(),
        "error_code",
        script,
        vec![pin("error", "Error")],
        vec![pin("code", "string")],
    );
    let error_value = CanonicalValue::Map(BTreeMap::from([
        (
            "category".to_string(),
            CanonicalValue::String("invocation".to_string()),
        ),
        (
            "code".to_string(),
            CanonicalValue::String("node.exception".to_string()),
        ),
        (
            "message".to_string(),
            CanonicalValue::String("kaput".to_string()),
        ),
    ]));
    assert_eq!(
        invoke(&mut pool, &error_code, &[error_value]).unwrap(),
        vec![CanonicalValue::String("node.exception".to_string())]
    );

    let boom = rust_node(
        tmp.path(),
        "boom",
        script,
        vec![pin("x", "int")],
        vec![pin("out", "int")],
    );
    let err = invoke(&mut pool, &boom, &[CanonicalValue::Int(0)]).unwrap_err();
    assert_eq!(err.kind, NodeErrorKind::Invocation);
    assert_eq!(err.error_type, "panic");
    assert!(err.message.contains("boom on zero"), "{}", err.message);

    let crash = rust_node(tmp.path(), "crash", script, vec![], vec![pin("out", "int")]);
    let err = invoke(&mut pool, &crash, &[]).unwrap_err();
    assert_eq!(err.kind, NodeErrorKind::Setup);
    assert!(
        err.message.contains("exited before responding"),
        "{}",
        err.message
    );
    assert!(err.message.contains("exit code 3"), "{}", err.message);

    let bad = rust_node(
        tmp.path(),
        "bad",
        "pub fn bad() -> i64 { let x: i64 = \"no\"; x }\n",
        vec![],
        vec![pin("out", "int")],
    );
    let err = invoke(&mut pool, &bad, &[]).unwrap_err();
    assert_eq!(err.kind, NodeErrorKind::Compile);
    assert!(err.message.contains("failed to compile Rust script"));
}

#[test]
fn rust_worker_cargo_helper_and_path_dependency() {
    init_test_cache();
    let tmp = TempDir::new();
    let dep = tmp.path().join("depcrate");
    fs::create_dir_all(dep.join("src")).unwrap();
    tmp.write(
        "depcrate/Cargo.toml",
        "[package]\nname = \"depcrate\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    let dep_lib = tmp.write(
        "depcrate/src/lib.rs",
        "pub fn add_two(x: i64) -> i64 { x + 2 }\n",
    );
    let manifest = tmp.write(
        "Cargo.toml",
        "[package]\nname = \"unused\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[lib]\npath = \"depcrate/src/lib.rs\"\n[dependencies]\ndepcrate = { path = \"depcrate\" }\n",
    );
    let helper = tmp.write("helper.rs", "pub fn add_one(x: i64) -> i64 { x + 1 }\n");
    let script = tmp.write(
        "node.rs",
        "mod helper;\npub fn combined(x: i64) -> i64 { depcrate::add_two(helper::add_one(x)) }\n",
    );
    let spec = script_spec(
        tmp.path(),
        "combined",
        "rust",
        &script,
        vec![helper, manifest, dep_lib],
        vec![pin("x", "int")],
        vec![pin("result", "int")],
    );
    let mut pool = WorkerPool::with_max_workers(1);
    assert_eq!(
        invoke(&mut pool, &spec, &[CanonicalValue::Int(40)]).unwrap(),
        vec![CanonicalValue::Int(43)]
    );
}

#[test]
fn rust_worker_plain_output_encode_error_is_boundary_type_mismatch() {
    init_test_cache();
    let tmp = TempDir::new();
    let spec = rust_node(
        tmp.path(),
        "bad_output",
        "pub fn bad_output() -> SaberValue { SaberValue::Float(f64::NAN) }\n",
        vec![],
        vec![pin("out", "Value")],
    );
    let mut pool = WorkerPool::with_max_workers(1);
    let error = invoke(&mut pool, &spec, &[]).unwrap_err();
    assert_eq!(error.kind, NodeErrorKind::Payload);
    assert_eq!(error.code.as_deref(), Some("output.type_mismatch"));
    assert_eq!(error.error_type, "TypeError");
    assert_eq!(error.pin.as_deref(), Some("out"));
    assert!(error.message.contains("output 'out'"), "{}", error.message);
}

#[test]
fn rust_worker_cargo_harness_strips_inner_attributes() {
    init_test_cache();
    let tmp = TempDir::new();
    let helper = tmp.write("helper.rs", "pub fn bump(x: i64) -> i64 { x + 1 }\n");
    let script = tmp.write(
        "node.rs",
        "#![allow(dead_code, unused_variables)]\nmod helper;\npub fn node(x: i64) -> i64 {\n    let unused = 1;\n    helper::bump(x)\n}\n",
    );
    let spec = script_spec(
        tmp.path(),
        "node",
        "rust",
        &script,
        vec![helper],
        vec![pin("x", "int")],
        vec![pin("result", "int")],
    );
    let mut pool = WorkerPool::with_max_workers(1);
    assert_eq!(
        invoke(&mut pool, &spec, &[CanonicalValue::Int(41)]).unwrap(),
        vec![CanonicalValue::Int(42)]
    );
}
