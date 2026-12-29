use super::*;

#[test]
fn graph_node_runs_nested_activation_and_error_routing_works() {
    init_test_cache();
    let tmp = TempDir::new();
    let inc_spec = python_spec(
        tmp.path(),
        "increment",
        "def increment(x):\n    return x + 1\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let inner_start = bnode(
        "inner-start",
        "start",
        None,
        vec![],
        vec![exec_binding("is-exec", 0, false)],
        vec![],
        vec![data_binding("is-x", "x", 0, "int")],
        true,
    );
    let inner_inc = bnode(
        "inner-inc",
        "increment",
        Some(inc_spec),
        vec![exec_binding("ii-in", 0, false)],
        vec![exec_binding("ii-out", 0, false)],
        vec![data_binding("ii-x", "x", 0, "int")],
        vec![data_binding("ii-res", "result", 0, "int")],
        false,
    );
    let inner_ret = bnode(
        "inner-ret",
        "return",
        None,
        vec![exec_binding("ir-in", 0, false)],
        vec![],
        vec![data_binding("ir-result", "result", 0, "int")],
        vec![],
        false,
    );
    let inner = Arc::new(input_graph(
        vec![inner_start, inner_inc, inner_ret],
        vec![
            bwire("w-is", PinKind::Exec, "inner-start", 0, "inner-inc", 0),
            bwire("w-io", PinKind::Exec, "inner-inc", 0, "inner-ret", 0),
            bwire("w-ix", PinKind::Data, "inner-start", 0, "inner-inc", 0),
            bwire("w-ir", PinKind::Data, "inner-inc", 0, "inner-ret", 0),
        ],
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
        inputs: vec![PinSpec::new("x", "int")],
        outputs: vec![PinSpec::new("result", "int")],
        error: None,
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
    let outer_start = bnode(
        "outer-start",
        "start",
        None,
        vec![],
        vec![exec_binding("os-exec", 0, false)],
        vec![],
        vec![data_binding("os-x", "x", 0, "int")],
        true,
    );
    let mut wrapper = bnode(
        "wrapper",
        "wrapper",
        Some(graph_spec),
        vec![exec_binding("w-in", 0, false)],
        vec![exec_binding("w-out", 0, false)],
        vec![data_binding("w-x", "x", 0, "int")],
        vec![data_binding("w-result", "result", 0, "int")],
        false,
    );
    wrapper.subgraph = Some(inner);
    let outer_ret = bnode(
        "outer-ret",
        "return",
        None,
        vec![exec_binding("or-in", 0, false)],
        vec![],
        vec![data_binding("or-result", "result", 0, "int")],
        vec![],
        false,
    );
    let outer = input_graph(
        vec![outer_start, wrapper, outer_ret],
        vec![
            bwire("w-os", PinKind::Exec, "outer-start", 0, "wrapper", 0),
            bwire("w-ow", PinKind::Exec, "wrapper", 0, "outer-ret", 0),
            bwire("w-ox", PinKind::Data, "outer-start", 0, "wrapper", 0),
            bwire("w-or", PinKind::Data, "wrapper", 0, "outer-ret", 0),
        ],
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let callback = Arc::new(move |event: &ExecutionTraceEvent| {
        sink.lock().unwrap().push(event.clone());
    });
    let result = run_graph(
        &outer,
        &[CanonicalValue::Int(4)],
        RunOptions::new().with_trace(callback),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(5)]);
    let events_guard = events.lock().unwrap();
    let inner_finished = events_guard
        .iter()
        .find(|event| {
            event.kind == "node_finished" && event.node_name.as_deref() == Some("increment")
        })
        .unwrap();
    assert!(inner_finished
        .context
        .as_deref()
        .unwrap()
        .starts_with("root/wrapper:1"));
    assert_eq!(inner_finished.outputs, vec![serde_json::json!(5)]);

    // Error routing on script node error pin.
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
        "def handler(error):\n    return 99\n",
        vec![PinSpec::new("error", "Value")],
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
    let handler_node = bnode(
        "handle",
        "handler",
        Some(handler),
        vec![exec_binding("h-in", 0, false)],
        vec![exec_binding("h-out", 0, false)],
        vec![data_binding("h-error", "error", 0, "Value")],
        vec![data_binding("h-result", "result", 0, "int")],
        false,
    );
    let route_start = bnode(
        "start",
        "start",
        None,
        vec![],
        vec![exec_binding("s-exec", 0, false)],
        vec![],
        vec![],
        true,
    );
    let route_ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("r-in", 0, false)],
        vec![],
        vec![data_binding("r-result", "result", 0, "int")],
        vec![],
        false,
    );
    let route_graph = input_graph(
        vec![route_start, fail_node, handler_node, route_ret],
        vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fail", 0),
            bwire("w-fh", PinKind::Exec, "fail", 1, "handle", 0),
            bwire("w-fe", PinKind::Data, "fail", 1, "handle", 0),
            bwire("w-hr", PinKind::Exec, "handle", 0, "ret", 0),
            bwire("w-hd", PinKind::Data, "handle", 0, "ret", 0),
        ],
    );
    let result = run_graph(&route_graph, &[], RunOptions::new()).unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(99)]);
    let fail_record = result
        .records
        .iter()
        .find(|record| record.node_id == "fail")
        .unwrap();
    assert!(fail_record.error.as_deref().unwrap().contains("ValueError"));
    let handle_record = result
        .records
        .iter()
        .find(|record| record.node_id == "handle")
        .unwrap();
    let error_payload = &handle_record.inputs[0];
    assert_eq!(error_payload["category"], "invocation");
    assert_eq!(error_payload["code"], "node.exception");
    assert!(error_payload["message"].as_str().unwrap().contains("kaput"));
    assert_eq!(error_payload["blame"]["side"], "worker");
    assert_eq!(error_payload["blame"]["node"], "fail");
}

#[test]
fn abstract_node_errors_continue_and_are_tagged() {
    let tmp = TempDir::new();
    let mut failing = python_spec(
        tmp.path(),
        "abstract_fail",
        "def abstract_fail(x):\n    raise RuntimeError('not ready')\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    failing.abstract_node = true;
    failing.outputs[0].mock = Some(CanonicalValue::Int(123));
    let fail_node = bnode(
        "fail",
        "abstract_fail",
        Some(failing),
        vec![exec_binding("f-in", 0, false)],
        vec![exec_binding("f-out", 0, false)],
        vec![data_binding("f-x", "x", 0, "int")],
        vec![data_binding("f-result", "result", 0, "int")],
        false,
    );
    let downstream = python_spec(
        tmp.path(),
        "finish",
        "def finish(result):\n    return result + 1\n",
        vec![PinSpec::new("result", "int")],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let finish_node = bnode(
        "finish",
        "finish",
        Some(downstream),
        vec![exec_binding("fin-in", 0, false)],
        vec![exec_binding("fin-out", 0, false)],
        vec![data_binding("fin-result", "result", 0, "int")],
        vec![data_binding("fin-out-result", "result", 0, "int")],
        false,
    );
    let start = bnode(
        "start",
        "start",
        None,
        vec![],
        vec![exec_binding("s-exec", 0, false)],
        vec![],
        vec![data_binding("s-x", "x", 0, "int")],
        true,
    );
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("r-in", 0, false)],
        vec![],
        vec![data_binding("r-result", "result", 0, "int")],
        vec![],
        false,
    );
    let graph = input_graph(
        vec![start, fail_node, finish_node, ret],
        vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fail", 0),
            bwire("w-sx", PinKind::Data, "start", 0, "fail", 0),
            bwire("w-ff", PinKind::Exec, "fail", 0, "finish", 0),
            bwire("w-fr", PinKind::Data, "fail", 0, "finish", 0),
            bwire("w-fo", PinKind::Exec, "finish", 0, "ret", 0),
            bwire("w-fd", PinKind::Data, "finish", 0, "ret", 0),
        ],
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let callback = Arc::new(move |event: &ExecutionTraceEvent| {
        sink.lock().unwrap().push(event.clone());
    });
    let result = run_graph(
        &graph,
        &[CanonicalValue::Int(4)],
        RunOptions::new().with_trace(callback),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(124)]);
    assert_eq!(result.warnings.len(), 1);
    assert_eq!(result.warnings[0].code, "abstract_node_error");
    assert!(result.warnings[0].abstract_node);
    assert!(result.warnings[0].message.contains("not ready"));
    assert_eq!(result.warnings[0].to_json()["abstract"], true);
    assert_eq!(result.records[0].node_id, "fail");
    assert!(result.records[0].abstract_node);
    assert_eq!(result.records[0].to_json()["abstract"], true);
    assert!(result.records[0]
        .error
        .as_deref()
        .is_some_and(|error| error.contains("not ready")));
    assert_eq!(result.records[0].outputs, vec![serde_json::json!(123)]);
    assert_eq!(result.records[1].node_id, "finish");
    assert_eq!(result.records[1].to_json().get("abstract"), None);
    let events = events.lock().unwrap();
    let failed = events
        .iter()
        .find(|event| {
            event.kind == "node_failed" && event.node_name.as_deref() == Some("abstract_fail")
        })
        .unwrap();
    assert_eq!(failed.details["abstract"], true);
    let warning = events.iter().find(|event| event.kind == "warning").unwrap();
    assert_eq!(warning.details["abstract"], true);
    assert_eq!(warning.details["warning"], "abstract_node_error");
}

#[test]
fn abstract_node_with_error_pin_keeps_error_route_and_tags_records() {
    let tmp = TempDir::new();
    let mut failing = python_spec(
        tmp.path(),
        "abstract_fail",
        "def abstract_fail():\n    raise ValueError('kaput')\n",
        vec![],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    failing.abstract_node = true;
    failing.error = Some(PinSpec::new("error", "Error"));
    let handler = python_spec(
        tmp.path(),
        "handler",
        "def handler(error):\n    return 99\n",
        vec![PinSpec::new("error", "Value")],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let fail_node = bnode(
        "fail",
        "abstract_fail",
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
        vec![data_binding("h-error", "error", 0, "Value")],
        vec![data_binding("h-result", "result", 0, "int")],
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
        vec![data_binding("r-result", "result", 0, "int")],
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
    assert_eq!(result.outputs, vec![serde_json::json!(99)]);
    assert_eq!(result.warnings.len(), 1);
    assert!(result.warnings[0].abstract_node);
    assert_eq!(result.warnings[0].code, "abstract_node_error");
    let fail_record = result
        .records
        .iter()
        .find(|record| record.node_id == "fail")
        .unwrap();
    assert!(fail_record.abstract_node);
    assert!(fail_record.error.as_deref().unwrap().contains("kaput"));
}
