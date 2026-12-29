use super::*;

use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::AtomicBool;

use saber_runtime::materialize_python_worker;
use saber_runtime::{ErrorCategory, StructuredError};
use saber_wire::{parse_type, NominalRegistry, SemanticError};

fn start_only_graph() -> BoundGraph {
    let start = bnode(
        "start",
        "start",
        None,
        vec![],
        vec![exec_binding("s-exec", 0, false)],
        vec![],
        vec![],
        true,
    );
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("r-in", 0, false)],
        vec![],
        vec![],
        vec![],
        false,
    );
    input_graph(
        vec![start, ret],
        vec![bwire("w-sr", PinKind::Exec, "start", 0, "ret", 0)],
    )
}

fn single_script_graph(node_id: &str, node_name: &str, spec: NodeSpec) -> BoundGraph {
    let start = bnode(
        "start",
        "start",
        None,
        vec![],
        vec![exec_binding("s-exec", 0, false)],
        vec![],
        vec![],
        true,
    );
    let script = bnode(
        node_id,
        node_name,
        Some(spec),
        vec![exec_binding("n-in", 0, false)],
        vec![exec_binding("n-out", 0, false)],
        vec![],
        vec![data_binding("n-result", "result", 0, "int")],
        false,
    );
    input_graph(
        vec![start, script],
        vec![bwire("w-sn", PinKind::Exec, "start", 0, node_id, 0)],
    )
}

#[test]
fn worker_failures_map_to_frozen_categories_and_codes() {
    init_test_cache();
    let tmp = TempDir::new();

    // Python exception -> invocation / node.exception.
    let failing = python_spec(
        tmp.path(),
        "failing",
        "def failing():\n    raise ValueError('kaput')\n",
        vec![],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let graph = single_script_graph("fail", "failing", failing);
    let error = run_graph(&graph, &[], RunOptions::new()).unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Invocation);
    assert_eq!(structured.code, "node.exception");
    assert!(
        structured.message.contains("ValueError: kaput"),
        "{}",
        structured.message
    );
    let blame = structured.blame.clone().unwrap();
    assert_eq!(blame.side, "worker");
    assert_eq!(blame.node, "fail");
    // Legacy fields are preserved.
    assert_eq!(error.node_id.as_deref(), Some("fail"));
    assert_eq!(error.node_name.as_deref(), Some("failing"));
    assert_eq!(error.original_type.as_deref(), Some("ValueError"));
    assert!(error.traceback.as_deref().unwrap().contains("kaput"));

    // Output type mismatch -> boundary / output.type_mismatch with blame.
    let wrong = python_spec(
        tmp.path(),
        "wrong",
        "def wrong():\n    return {'not': 'an int'}\n",
        vec![],
        vec![PinSpec::new("out", "int")],
        1,
        1,
    );
    let graph = single_script_graph("wrong", "wrong", wrong);
    let error = run_graph(&graph, &[], RunOptions::new()).unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Boundary);
    assert_eq!(structured.code, "output.type_mismatch");
    let blame = structured.blame.clone().unwrap();
    assert_eq!(blame.side, "source");
    assert_eq!(blame.node, "wrong");
    assert_eq!(blame.pin.as_deref(), Some("out"));
    assert_eq!(error.original_type.as_deref(), Some("TypeError"));

    // Setup failure (unavailable worker executable) -> setup / worker.setup.
    let mut missing = python_spec(
        tmp.path(),
        "missing_setup",
        "def missing_setup():\n    return 1\n",
        vec![],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    missing.language = Some("definitely-missing-worker".to_string());
    let graph = single_script_graph("setup", "missing_setup", missing);
    let error = run_graph(&graph, &[], RunOptions::new()).unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Setup);
    assert_eq!(structured.code, "worker.setup");
    assert_eq!(structured.blame.as_ref().unwrap().node, "setup");

    // Timeout -> timeout / timeout.
    let slow = python_spec(
        tmp.path(),
        "slow",
        "import time\ndef slow():\n    time.sleep(0.3)\n    return 1\n",
        vec![],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let graph = single_script_graph("slow", "slow", slow);
    let error = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_millis(60)),
    )
    .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Timeout);
    assert_eq!(structured.code, "timeout");
    assert!(
        structured.message.contains("timed out"),
        "{}",
        structured.message
    );

    // External cancellation -> cancelled / cancelled.
    let cancel = Arc::new(AtomicBool::new(true));
    let error = run_graph(
        &start_only_graph(),
        &[],
        RunOptions::new().with_cancel(cancel),
    )
    .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Cancelled);
    assert_eq!(structured.code, "cancelled");

    // Protocol version mismatch -> protocol / protocol.version.
    let worker_path = materialize_python_worker().unwrap();
    let wire_dir = worker_path.parent().unwrap();
    let fake_worker = format!(
        "#!/usr/bin/env python3\nimport os, sys\nsys.path.insert(0, {wire_dir:?})\nimport saber_wire\n\ndef read_exact(fd, n):\n    b = bytearray()\n    while len(b) < n:\n        c = os.read(fd, n - len(b))\n        if not c: return None\n        b.extend(c)\n    return bytes(b)\n\ninfd = int(os.environ['SABER_REQUEST_FD'])\noutfd = int(os.environ['SABER_RESPONSE_FD'])\nh = read_exact(infd, 4)\nn = int.from_bytes(h, 'big')\nbody = read_exact(infd, n)\nreq = saber_wire.decode_worker_request(body)\npayload = bytearray()\nsaber_wire.write_varint_field(payload, 1, 1)\nif req.request_id: saber_wire.write_varint_field(payload, 2, req.request_id)\nframe = len(payload).to_bytes(4, 'big') + bytes(payload)\nos.write(outfd, frame)\n",
        wire_dir = wire_dir.to_string_lossy()
    );
    let fake = tmp.path().join("proto_worker.py");
    fs::write(&fake, &fake_worker).unwrap();
    let mut perms = fs::metadata(&fake).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake, perms).unwrap();
    let language = "proto-check";
    let env_key = "SABER_WORKER_PROTO_CHECK";
    std::env::set_var(env_key, &fake);
    let mut proto = python_spec(
        tmp.path(),
        "proto",
        "def proto():\n    return 1\n",
        vec![],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    proto.language = Some(language.to_string());
    let graph = single_script_graph("proto", "proto", proto);
    let error = run_graph(&graph, &[], RunOptions::new()).unwrap_err();
    std::env::remove_var(env_key);
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Protocol);
    assert_eq!(structured.code, "protocol.version");
    assert!(
        structured.message.contains("protocol version"),
        "{}",
        structured.message
    );
}

#[test]
fn semantic_errors_convert_to_structured_prelude_error_shape() {
    let semantic = SemanticError::invocation("int.div_zero", "int.div: division by zero")
        .with_details(serde_json::json!({"intrinsic": "int.div", "x": 1, "y": 0}));
    let structured = saber_runtime::structured_error_from_semantic(&semantic);
    assert_eq!(structured.category, ErrorCategory::Invocation);
    assert_eq!(structured.code, "int.div_zero");
    assert_eq!(structured.message, "int.div: division by zero");
    assert_eq!(structured.details.as_ref().unwrap()["intrinsic"], "int.div");

    let with_blame = StructuredError::from_semantic_with_blame(
        &semantic,
        saber_runtime::ErrorBlame::new("operation", "int.div").with_pin("y"),
    );
    let canonical = with_blame.to_canonical_value();
    let registry = NominalRegistry::new();
    let error_type = parse_type("Error").unwrap();
    registry
        .validate_value(&canonical, &error_type, "error")
        .expect("structured error canonical value must validate as Error");
    let CanonicalValue::Map(fields) = canonical else {
        panic!("expected map");
    };
    assert_eq!(
        fields.get("category"),
        Some(&CanonicalValue::String("invocation".to_string()))
    );
    assert_eq!(
        fields.get("code"),
        Some(&CanonicalValue::String("int.div_zero".to_string()))
    );
    assert!(matches!(fields.get("blame"), Some(CanonicalValue::Map(_))));
    assert!(matches!(
        fields.get("details"),
        Some(CanonicalValue::Map(_))
    ));
}

#[test]
fn error_pin_script_failure_payload_shape_suppresses_normal_exec() {
    init_test_cache();
    let tmp = TempDir::new();
    let failing = python_spec(
        tmp.path(),
        "failing",
        "def failing():\n    raise ValueError('kaput')\n",
        vec![],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let handler = python_spec(
        tmp.path(),
        "handler",
        "def handler(error):\n    return error\n",
        vec![PinSpec::new("error", "Value")],
        vec![PinSpec::new("result", "Value")],
        1,
        1,
    );
    let normal = python_spec(
        tmp.path(),
        "normal",
        "def normal():\n    raise RuntimeError('normal path must not run')\n",
        vec![],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let mut fail_node = bnode(
        "fail",
        "failing",
        Some(failing),
        vec![exec_binding("f-in", 0, false)],
        vec![
            exec_binding("f-ok", 0, false),
            exec_binding("f-err", 1, true),
        ],
        vec![],
        vec![
            data_binding("f-result", "result", 0, "int"),
            DataPinBinding {
                pin_id: "f-error".to_string(),
                name: "error".to_string(),
                ordinal: 1,
                type_name: "Error".to_string(),
                is_error: true,
                has_default: false,
                default: None,
                value_class: None,
                emits_on: None,
                output_group: 0,
            },
        ],
        false,
    );
    fail_node.definition.as_mut().unwrap().error = Some(PinSpec::new("error", "Error"));
    let normal_node = bnode(
        "normal",
        "normal",
        Some(normal),
        vec![exec_binding("n-in", 0, false)],
        vec![exec_binding("n-out", 0, false)],
        vec![],
        vec![data_binding("n-result", "result", 0, "int")],
        false,
    );
    let handler_node = bnode(
        "handle",
        "handler",
        Some(handler),
        vec![exec_binding("h-in", 0, false)],
        vec![exec_binding("h-out", 0, false)],
        vec![data_binding("h-error", "error", 0, "Value")],
        vec![data_binding("h-result", "result", 0, "Value")],
        false,
    );
    let start = bnode(
        "start",
        "start",
        None,
        vec![],
        vec![exec_binding("s-exec", 0, false)],
        vec![],
        vec![],
        true,
    );
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("r-in", 0, false)],
        vec![],
        vec![data_binding("r-result", "result", 0, "Value")],
        vec![],
        false,
    );
    let graph = input_graph(
        vec![start, fail_node, normal_node, handler_node, ret],
        vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fail", 0),
            bwire("w-fn", PinKind::Exec, "fail", 0, "normal", 0),
            bwire("w-fh", PinKind::Exec, "fail", 1, "handle", 0),
            bwire("w-fe", PinKind::Data, "fail", 1, "handle", 0),
            bwire("w-hr", PinKind::Exec, "handle", 0, "ret", 0),
            bwire("w-hd", PinKind::Data, "handle", 0, "ret", 0),
        ],
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let callback = Arc::new(move |event: &ExecutionTraceEvent| {
        sink.lock().unwrap().push(event.clone());
    });
    let result = run_graph(&graph, &[], RunOptions::new().with_trace(callback)).unwrap();
    let output = &result.outputs[0];
    assert_eq!(output["category"], "invocation");
    assert_eq!(output["code"], "node.exception");
    assert!(output["message"].as_str().unwrap().contains("kaput"));
    assert_eq!(output["blame"]["node"], "fail");
    assert!(result
        .records
        .iter()
        .all(|record| record.node_id != "normal"));
    let events = events.lock().unwrap();
    assert!(events
        .iter()
        .all(|event| event.node_id.as_deref() != Some("normal")));
}

#[test]
fn error_pin_graph_node_failure_payload_is_structured_error() {
    init_test_cache();
    let tmp = TempDir::new();
    let inner_fail = python_spec(
        tmp.path(),
        "inner_fail",
        "def inner_fail():\n    raise RuntimeError('inner boom')\n",
        vec![],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let inner = Arc::new(input_graph(
        vec![
            bnode(
                "inner-start",
                "start",
                None,
                vec![],
                vec![exec_binding("is-exec", 0, false)],
                vec![],
                vec![],
                true,
            ),
            bnode(
                "inner-fail",
                "inner_fail",
                Some(inner_fail),
                vec![exec_binding("if-in", 0, false)],
                vec![exec_binding("if-out", 0, false)],
                vec![],
                vec![data_binding("if-result", "result", 0, "int")],
                false,
            ),
        ],
        vec![bwire(
            "w-if",
            PinKind::Exec,
            "inner-start",
            0,
            "inner-fail",
            0,
        )],
    ));
    let graph_spec = NodeSpec {
        name: "wrapper".to_string(),
        display_name: None,
        function_name: "wrapper".to_string(),
        language: None,
        language_version: None,
        script: None,
        exec: ExecSpec {
            inputs: 1,
            outputs: 1,
        },
        exec_in_names: Vec::new(),
        exec_out_names: Vec::new(),
        inputs: vec![],
        outputs: vec![PinSpec::new("result", "int")],
        error: Some(PinSpec::new("error", "Error")),
        kind: NodeKind::Graph,
        graph: Some(tmp.path().join("inner.excalidraw")),
        files: Vec::new(),
        catalog_dir: Some(tmp.path().to_path_buf()),
        abstract_node: false,
        comment: None,
        intrinsic: None,
        type_params: Vec::new(),
        effects: Vec::new(),
        type_constraints: Default::default(),
        types: saber_compiler::catalog::NominalRegistry::new(),
    };
    let handler = python_spec(
        tmp.path(),
        "handler",
        "def handler(error):\n    return error\n",
        vec![PinSpec::new("error", "Value")],
        vec![PinSpec::new("result", "Value")],
        1,
        1,
    );
    let mut wrapper = bnode(
        "wrapper",
        "wrapper",
        Some(graph_spec),
        vec![exec_binding("w-in", 0, false)],
        vec![
            exec_binding("w-out", 0, false),
            exec_binding("w-err", 1, true),
        ],
        vec![],
        vec![
            data_binding("w-result", "result", 0, "int"),
            DataPinBinding {
                pin_id: "w-error".to_string(),
                name: "error".to_string(),
                ordinal: 1,
                type_name: "Error".to_string(),
                is_error: true,
                has_default: false,
                default: None,
                value_class: None,
                emits_on: None,
                output_group: 0,
            },
        ],
        false,
    );
    wrapper.subgraph = Some(inner);
    let handler_node = bnode(
        "handle",
        "handler",
        Some(handler),
        vec![exec_binding("h-in", 0, false)],
        vec![exec_binding("h-out", 0, false)],
        vec![data_binding("h-error", "error", 0, "Value")],
        vec![data_binding("h-result", "result", 0, "Value")],
        false,
    );
    let start = bnode(
        "start",
        "start",
        None,
        vec![],
        vec![exec_binding("s-exec", 0, false)],
        vec![],
        vec![],
        true,
    );
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("r-in", 0, false)],
        vec![],
        vec![data_binding("r-result", "result", 0, "Value")],
        vec![],
        false,
    );
    let outer = input_graph(
        vec![start, wrapper, handler_node, ret],
        vec![
            bwire("w-sw", PinKind::Exec, "start", 0, "wrapper", 0),
            bwire("w-wh", PinKind::Exec, "wrapper", 1, "handle", 0),
            bwire("w-we", PinKind::Data, "wrapper", 1, "handle", 0),
            bwire("w-hr", PinKind::Exec, "handle", 0, "ret", 0),
            bwire("w-hd", PinKind::Data, "handle", 0, "ret", 0),
        ],
    );
    let result = run_graph(&outer, &[], RunOptions::new()).unwrap();
    let output = &result.outputs[0];
    assert_eq!(output["category"], "invocation");
    assert_eq!(output["code"], "node.exception");
    assert!(output["message"].as_str().unwrap().contains("inner boom"));
    assert_eq!(output["blame"]["node"], "inner-fail");
}

#[test]
fn error_pin_handler_declares_structured_error_input_pin() {
    init_test_cache();
    let tmp = TempDir::new();
    let mut failing = python_spec(
        tmp.path(),
        "failing",
        "def failing():\n    raise ValueError('kaput')\n",
        vec![],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    failing.error = Some(PinSpec::new("error", "Error"));
    let handler = python_spec(
        tmp.path(),
        "handler",
        "def handler(error):\n    return [error['category'], error['code'], error['blame']['node'], error['message']]\n",
        vec![PinSpec::new("error", "Error")],
        vec![PinSpec::new("result", "list<string>")],
        1,
        1,
    );
    let start = bnode(
        "start",
        "start",
        None,
        vec![],
        vec![exec_binding("s-exec", 0, false)],
        vec![],
        vec![],
        true,
    );
    let fail_node = bnode(
        "fail",
        "failing",
        Some(failing),
        vec![exec_binding("f-in", 0, false)],
        vec![
            exec_binding("f-ok", 0, false),
            exec_binding("f-err", 1, true),
        ],
        vec![],
        vec![
            data_binding("f-result", "result", 0, "int"),
            DataPinBinding {
                pin_id: "f-error".to_string(),
                name: "error".to_string(),
                ordinal: 1,
                type_name: "Error".to_string(),
                is_error: true,
                has_default: false,
                default: None,
                value_class: None,
                emits_on: None,
                output_group: 0,
            },
        ],
        false,
    );
    let handler_node = bnode(
        "handle",
        "handler",
        Some(handler),
        vec![exec_binding("h-in", 0, false)],
        vec![exec_binding("h-out", 0, false)],
        vec![data_binding("h-error", "error", 0, "Error")],
        vec![data_binding("h-result", "result", 0, "list<string>")],
        false,
    );
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("r-in", 0, false)],
        vec![],
        vec![data_binding("r-result", "result", 0, "list<string>")],
        vec![],
        false,
    );
    let graph = input_graph(
        vec![start, fail_node, handler_node, ret],
        vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fail", 0),
            bwire("w-fh", PinKind::Exec, "fail", 1, "handle", 0),
            bwire("w-fe", PinKind::Data, "fail", 1, "handle", 0),
            bwire("w-hr", PinKind::Exec, "handle", 0, "ret", 0),
            bwire("w-hd", PinKind::Data, "handle", 0, "ret", 0),
        ],
    );
    let result = run_graph(&graph, &[], RunOptions::new()).unwrap();
    let output = result.outputs[0].as_array().unwrap();
    assert_eq!(output[0], "invocation");
    assert_eq!(output[1], "node.exception");
    assert_eq!(output[2], "fail");
    assert!(output[3].as_str().unwrap().contains("kaput"), "{output:?}");
}
