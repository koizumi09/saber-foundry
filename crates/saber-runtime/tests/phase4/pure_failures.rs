use super::*;

use saber_runtime::ErrorCategory;

fn pure_failing_node(id: &str, spec: NodeSpec, bindings: Vec<DataPinBinding>) -> BoundNode {
    bnode(
        id,
        &spec.name.clone(),
        Some(spec),
        vec![],
        vec![],
        bindings,
        vec![data_binding(&format!("{id}-result"), "result", 0, "int")],
        false,
    )
}

fn error_pin_consumer(id: &str, output_name: &str, error_type: &str) -> BoundNode {
    bnode(
        id,
        output_name,
        None,
        vec![exec_binding("c-in", 0, false)],
        vec![
            exec_binding("c-out", 0, false),
            exec_binding("c-err", 1, true),
        ],
        vec![data_binding("c-value", "value", 0, "int")],
        vec![
            data_binding("c-result", "result", 0, "int"),
            DataPinBinding {
                pin_id: "c-error".to_string(),
                name: "error".to_string(),
                ordinal: 1,
                type_name: error_type.to_string(),
                is_error: true,
                has_default: false,
                default: None,
                value_class: None,
                emits_on: None,
                output_group: 0,
            },
        ],
        false,
    )
}

fn value_handler(id: &str, tmp: &Path) -> (BoundNode, NodeSpec) {
    let spec = python_spec(
        tmp,
        "handler",
        "def handler(error):\n    return error\n",
        vec![PinSpec::new("error", "Value")],
        vec![PinSpec::new("result", "Value")],
        1,
        1,
    );
    let node = bnode(
        id,
        "handler",
        Some(spec.clone()),
        vec![exec_binding("h-in", 0, false)],
        vec![exec_binding("h-out", 0, false)],
        vec![data_binding("h-error", "error", 0, "Value")],
        vec![data_binding("h-result", "result", 0, "Value")],
        false,
    );
    (node, spec)
}

#[test]
fn pure_failure_short_circuits_downstream_and_routes_to_error_pin() {
    init_test_cache();
    let tmp = TempDir::new();
    let pure_fail = python_spec(
        tmp.path(),
        "pure_fail",
        "def pure_fail():\n    raise RuntimeError('pure boom')\n",
        vec![],
        vec![PinSpec::new("result", "int")],
        0,
        0,
    );
    let pure_mid = python_spec(
        tmp.path(),
        "pure_mid",
        "def pure_mid(x):\n    raise ValueError('mid must not run')\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
        0,
        0,
    );
    let pure_fail_node = pure_failing_node("pure-fail", pure_fail, vec![]);
    let pure_mid_node = bnode(
        "pure-mid",
        "pure_mid",
        Some(pure_mid),
        vec![],
        vec![],
        vec![data_binding("pm-x", "x", 0, "int")],
        vec![data_binding("pm-result", "result", 0, "int")],
        false,
    );
    let consumer = error_pin_consumer("consumer", "consumer", "Error");
    let (handler, _) = value_handler("handle", tmp.path());
    let normal_spec = python_spec(
        tmp.path(),
        "normal_path",
        "def normal_path():\n    raise RuntimeError('normal continuation must not run')\n",
        vec![],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let normal = bnode(
        "normal",
        "normal_path",
        Some(normal_spec),
        vec![exec_binding("n-in", 0, false)],
        vec![exec_binding("n-out", 0, false)],
        vec![],
        vec![data_binding("n-result", "result", 0, "int")],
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
        vec![
            start,
            pure_fail_node,
            pure_mid_node,
            consumer,
            normal,
            handler,
            ret,
        ],
        vec![
            bwire("w-sc", PinKind::Exec, "start", 0, "consumer", 0),
            bwire("w-fm", PinKind::Data, "pure-fail", 0, "pure-mid", 0),
            bwire("w-mc", PinKind::Data, "pure-mid", 0, "consumer", 0),
            bwire("w-cn", PinKind::Exec, "consumer", 0, "normal", 0),
            bwire("w-ch", PinKind::Exec, "consumer", 1, "handle", 0),
            bwire("w-ce", PinKind::Data, "consumer", 1, "handle", 0),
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
    let message = output["message"].as_str().unwrap();
    assert!(message.contains("pure boom"), "{message}");
    assert!(!message.contains("mid must not run"), "{message}");
    assert_eq!(output["blame"]["node"], "pure-fail");

    // Downstream pure node must not be evaluated, recorded, or traced.
    assert!(result
        .records
        .iter()
        .all(|record| record.node_id != "pure-mid"));
    assert!(result
        .records
        .iter()
        .all(|record| record.node_id != "normal"));
    let events = events.lock().unwrap();
    assert!(events
        .iter()
        .all(|event| event.node_id.as_deref() != Some("pure-mid")));
    assert!(events
        .iter()
        .all(|event| event.node_id.as_deref() != Some("normal")));
    assert!(events.iter().any(|event| {
        event.kind == "node_failed" && event.node_id.as_deref() == Some("pure-fail")
    }));
}

#[test]
fn pure_failure_without_error_pin_fails_with_original_structured_error() {
    init_test_cache();
    let tmp = TempDir::new();
    let pure_fail = python_spec(
        tmp.path(),
        "pure_fail",
        "def pure_fail():\n    raise RuntimeError('pure boom')\n",
        vec![],
        vec![PinSpec::new("result", "int")],
        0,
        0,
    );
    let pure_mid = python_spec(
        tmp.path(),
        "pure_mid",
        "def pure_mid(x):\n    raise ValueError('mid must not run')\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
        0,
        0,
    );
    let consumer = bnode(
        "consumer",
        "consumer",
        None,
        vec![exec_binding("c-in", 0, false)],
        vec![exec_binding("c-out", 0, false)],
        vec![data_binding("c-value", "value", 0, "int")],
        vec![data_binding("c-result", "result", 0, "int")],
        false,
    );
    let graph = input_graph(
        vec![
            bnode(
                "start",
                "start",
                None,
                vec![],
                vec![exec_binding("s-exec", 0, false)],
                vec![],
                vec![],
                true,
            ),
            pure_failing_node("pure-fail", pure_fail, vec![]),
            bnode(
                "pure-mid",
                "pure_mid",
                Some(pure_mid),
                vec![],
                vec![],
                vec![data_binding("pm-x", "x", 0, "int")],
                vec![data_binding("pm-result", "result", 0, "int")],
                false,
            ),
            consumer,
        ],
        vec![
            bwire("w-sc", PinKind::Exec, "start", 0, "consumer", 0),
            bwire("w-fm", PinKind::Data, "pure-fail", 0, "pure-mid", 0),
            bwire("w-mc", PinKind::Data, "pure-mid", 0, "consumer", 0),
        ],
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let callback = Arc::new(move |event: &ExecutionTraceEvent| {
        sink.lock().unwrap().push(event.clone());
    });
    let error = run_graph(&graph, &[], RunOptions::new().with_trace(callback)).unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Invocation);
    assert_eq!(structured.code, "node.exception");
    assert!(
        structured.message.contains("pure boom"),
        "{}",
        structured.message
    );
    assert!(!structured.message.contains("mid must not run"));
    assert_eq!(structured.blame.as_ref().unwrap().node, "pure-fail");
    assert!(error
        .records
        .iter()
        .all(|record| record.node_id != "pure-mid"));
    let events = events.lock().unwrap();
    assert!(events
        .iter()
        .all(|event| event.node_id.as_deref() != Some("pure-mid")));
}

#[test]
fn multiple_failing_pure_inputs_select_first_failing_in_pin_order() {
    init_test_cache();
    let tmp = TempDir::new();
    let first_spec = python_spec(
        tmp.path(),
        "first_pure",
        "def first_pure():\n    raise RuntimeError('first boom')\n",
        vec![],
        vec![PinSpec::new("result", "int")],
        0,
        0,
    );
    let second_spec = python_spec(
        tmp.path(),
        "second_pure",
        "def second_pure():\n    raise RuntimeError('second boom')\n",
        vec![],
        vec![PinSpec::new("result", "int")],
        0,
        0,
    );
    // Deliberately store bindings out of ordinal order; runtime must resolve
    // pin order deterministically.
    let consumer = bnode(
        "consumer",
        "consumer",
        None,
        vec![exec_binding("c-in", 0, false)],
        vec![
            exec_binding("c-out", 0, false),
            exec_binding("c-err", 1, true),
        ],
        vec![
            data_binding("c-b", "b", 1, "int"),
            data_binding("c-a", "a", 0, "int"),
        ],
        vec![
            data_binding("c-result", "result", 0, "int"),
            DataPinBinding {
                pin_id: "c-error".to_string(),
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
    let (handler, _) = value_handler("handle", tmp.path());
    let graph = input_graph(
        vec![
            bnode(
                "start",
                "start",
                None,
                vec![],
                vec![exec_binding("s-exec", 0, false)],
                vec![],
                vec![],
                true,
            ),
            pure_failing_node("first", first_spec, vec![]),
            pure_failing_node("second", second_spec, vec![]),
            consumer,
            handler,
            bnode(
                "ret",
                "return",
                None,
                vec![exec_binding("r-in", 0, false)],
                vec![],
                vec![data_binding("r-result", "result", 0, "Value")],
                vec![],
                false,
            ),
        ],
        vec![
            bwire("w-sc", PinKind::Exec, "start", 0, "consumer", 0),
            bwire("w-fa", PinKind::Data, "first", 0, "consumer", 0),
            bwire("w-sb", PinKind::Data, "second", 0, "consumer", 1),
            bwire("w-ch", PinKind::Exec, "consumer", 1, "handle", 0),
            bwire("w-ce", PinKind::Data, "consumer", 1, "handle", 0),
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
    let message = output["message"].as_str().unwrap();
    assert!(message.contains("first boom"), "{message}");
    assert!(!message.contains("second boom"), "{message}");
    assert_eq!(output["blame"]["node"], "first");
    // Second pure input is never evaluated after the first failure in pin order.
    let events = events.lock().unwrap();
    assert!(events
        .iter()
        .all(|event| event.node_id.as_deref() != Some("second")));
}
