use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Once};
use std::time::{Duration, Instant};

use saber_compiler::{ExecSpec, NodeKind, NodeSpec, PinSpec};
use saber_runtime::materialize_python_worker;
use saber_wire::CanonicalValue;
use saber_runtime::{
    InvocationOptions, NodeErrorKind, NodeRuntimeError, WorkerPool,
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
static CACHE_INIT: Once = Once::new();

fn init_test_cache() {
    CACHE_INIT.call_once(|| {
        let base = PathBuf::from("/tmp/opencode").join(format!(
            "saber-runtime-test-cache-{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&base);
        std::env::set_var("SABER_RUST_CACHE", base.join("rust"));
        std::env::set_var("SABER_PYTHON_CACHE", base.join("python"));
    });
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> Self {
        let path = PathBuf::from("/tmp/opencode").join(format!(
            "saber-runtime-test-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn write(&self, relative: &str, content: &str) -> PathBuf {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, content).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn pin(name: &str, type_name: &str) -> PinSpec {
    PinSpec::new(name, type_name)
}

fn script_spec(
    dir: &Path,
    name: &str,
    language: &str,
    script: &Path,
    files: Vec<PathBuf>,
    inputs: Vec<PinSpec>,
    outputs: Vec<PinSpec>,
) -> NodeSpec {
    NodeSpec {
        name: name.to_string(),
        language: Some(language.to_string()),
        language_version: Some(if language == "python" {
            "3.14".to_string()
        } else {
            "1.99".to_string()
        }),
        script: Some(script.to_path_buf()),
        exec: ExecSpec { inputs: 0, outputs: 0 },
        inputs,
        outputs,
        error: None,
        kind: NodeKind::Script,
        graph: None,
        files,
        catalog_dir: Some(dir.to_path_buf()),
    }
}

fn python_node(
    dir: &Path,
    name: &str,
    source: &str,
    inputs: Vec<PinSpec>,
    outputs: Vec<PinSpec>,
) -> NodeSpec {
    let script = dir.join(format!("{name}.py"));
    fs::write(&script, source).unwrap();
    script_spec(dir, name, "python", &script, Vec::new(), inputs, outputs)
}

fn rust_node(
    dir: &Path,
    name: &str,
    source: &str,
    inputs: Vec<PinSpec>,
    outputs: Vec<PinSpec>,
) -> NodeSpec {
    let script = dir.join(format!("{name}.rs"));
    fs::write(&script, source).unwrap();
    script_spec(dir, name, "rust", &script, Vec::new(), inputs, outputs)
}

fn invoke(
    pool: &mut WorkerPool,
    spec: &NodeSpec,
    inputs: &[CanonicalValue],
) -> Result<Vec<CanonicalValue>, NodeRuntimeError> {
    pool.invoke_script_node(spec, inputs, &InvocationOptions::default())
}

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
            pin("payload", "any"),
        ],
        vec![
            pin("flag", "bool"),
            pin("count", "int"),
            pin("ratio", "float"),
            pin("label", "string"),
            pin("blob", "bytes"),
            pin("items", "list<map<string, int>>"),
            pin("mapping", "map<string, list<bytes>>"),
            pin("payload", "any"),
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
        ("string".to_string(), CanonicalValue::String("hé🌍".to_string())),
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
    assert!(err.message.contains("ValueError: bad value"), "{}", err.message);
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
    assert!(err
        .message
        .contains("failed to compile Python script"));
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
            pin("payload", "any"),
        ],
        vec![
            pin("flag", "bool"),
            pin("count", "int"),
            pin("ratio", "float"),
            pin("label", "string"),
            pin("blob", "bytes"),
            pin("items", "list<map<string, int>>"),
            pin("payload", "any"),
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
        ("string".to_string(), CanonicalValue::String("hé".to_string())),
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
        vec![pin("value", "any")],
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
            (
                "text".to_string(),
                CanonicalValue::String("ok".to_string())
            ),
        ]))]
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

    let crash = rust_node(
        tmp.path(),
        "crash",
        script,
        vec![],
        vec![pin("out", "int")],
    );
    let err = invoke(&mut pool, &crash, &[]).unwrap_err();
    assert_eq!(err.kind, NodeErrorKind::Setup);
    assert!(err.message.contains("exited before responding"), "{}", err.message);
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
    let helper = tmp.write(
        "helper.rs",
        "pub fn add_one(x: i64) -> i64 { x + 1 }\n",
    );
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
fn external_worker_discovery_stale_response_and_protocol_mismatch() {
    init_test_cache();
    let tmp = TempDir::new();
    let worker_path = materialize_python_worker().unwrap();
    let wire_dir = worker_path.parent().unwrap();
    let script_path = tmp.write("dummy.py", "def anything():\n    return 1\n");

    // Build the fake workers with straightforward os.read/os.write loops.
    let fake_worker = format!(
        "#!/usr/bin/env python3\nimport os, sys\nsys.path.insert(0, {wire_dir:?})\nimport saber_wire\n\ndef read_exact(fd, n):\n    b = bytearray()\n    while len(b) < n:\n        c = os.read(fd, n - len(b))\n        if not c: return None\n        b.extend(c)\n    return bytes(b)\n\ndef write_frame(fd, data):\n    frame = len(data).to_bytes(4, 'big') + data\n    off = 0\n    while off < len(frame):\n        off += os.write(fd, frame[off:])\n\ninfd = int(os.environ['SABER_REQUEST_FD'])\noutfd = int(os.environ['SABER_RESPONSE_FD'])\nwhile True:\n    h = read_exact(infd, 4)\n    if h is None: break\n    n = int.from_bytes(h, 'big')\n    body = read_exact(infd, n)\n    if body is None: break\n    req = saber_wire.decode_worker_request(body)\n    values = saber_wire.decode_pins(req.inputs_pins, req.input_bytes, 'input')\n    outputs = saber_wire.encode_pins(req.output_pins, [values[0] * 2], 'output')\n    stale = saber_wire.encode_worker_response(req.request_id + 999, 0, outputs=outputs)\n    write_frame(outfd, stale)\n    real = saber_wire.encode_worker_response(req.request_id, 0, outputs=outputs)\n    write_frame(outfd, real)\n",
        wire_dir = wire_dir.to_string_lossy()
    );
    let worker = tmp.write("fake_worker.py", &fake_worker);
    let mut perms = fs::metadata(&worker).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&worker, perms).unwrap();

    let language = "fakelang";
    let env_key = "SABER_WORKER_FAKELANG";
    std::env::set_var(env_key, &worker);
    let spec = script_spec(
        tmp.path(),
        "double",
        language,
        &script_path,
        Vec::new(),
        vec![pin("x", "int")],
        vec![pin("out", "int")],
    );
    let mut pool = WorkerPool::with_max_workers(2);
    let result = invoke(&mut pool, &spec, &[CanonicalValue::Int(21)]);
    std::env::remove_var(env_key);
    assert_eq!(result.unwrap(), vec![CanonicalValue::Int(42)]);

    let mismatch_worker = format!(
        "#!/usr/bin/env python3\nimport os, sys\nsys.path.insert(0, {wire_dir:?})\nimport saber_wire\n\ndef read_exact(fd, n):\n    b = bytearray()\n    while len(b) < n:\n        c = os.read(fd, n - len(b))\n        if not c: return None\n        b.extend(c)\n    return bytes(b)\n\ninfd = int(os.environ['SABER_REQUEST_FD'])\noutfd = int(os.environ['SABER_RESPONSE_FD'])\nwhile True:\n    h = read_exact(infd, 4)\n    if h is None: break\n    body = read_exact(infd, int.from_bytes(h, 'big'))\n    if body is None: break\n    req = saber_wire.decode_worker_request(body)\n    payload = bytearray()\n    saber_wire.write_varint_field(payload, 1, 1)\n    if req.request_id: saber_wire.write_varint_field(payload, 2, req.request_id)\n    frame = len(payload).to_bytes(4, 'big') + bytes(payload)\n    os.write(outfd, frame)\n",
        wire_dir = wire_dir.to_string_lossy()
    );
    let mismatch = tmp.write("mismatch_worker.py", &mismatch_worker);
    let mut perms = fs::metadata(&mismatch).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&mismatch, perms).unwrap();
    let language2 = "mismatchlang";
    std::env::set_var("SABER_WORKER_MISMATCHLANG", &mismatch);
    let spec2 = script_spec(
        tmp.path(),
        "anything",
        language2,
        &script_path,
        Vec::new(),
        vec![],
        vec![pin("out", "int")],
    );
    let err = invoke(&mut pool, &spec2, &[]).unwrap_err();
    std::env::remove_var("SABER_WORKER_MISMATCHLANG");
    assert_eq!(err.kind, NodeErrorKind::Protocol);
    assert!(err.message.contains("protocol version"), "{}", err.message);

    let missing_spec = script_spec(
        tmp.path(),
        "anything",
        "nonexistentlang",
        &script_path,
        Vec::new(),
        vec![],
        vec![pin("out", "int")],
    );
    let err = invoke(&mut pool, &missing_spec, &[]).unwrap_err();
    assert_eq!(err.kind, NodeErrorKind::Setup);
    assert!(
        err.message.contains("was not found") || err.message.contains("failed to start"),
        "{}",
        err.message
    );
}

#[test]
fn python_worker_codec_matches_frozen_golden_vectors() {
    init_test_cache();
    let worker = materialize_python_worker().unwrap();
    let wire_dir = worker.parent().unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../saber-wire/tests/fixtures/wire_golden.json");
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
