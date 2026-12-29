use super::*;

#[test]
fn variable_conflict_warns_and_includes_warning_trace() {
    init_test_cache();
    let tmp = TempDir::new();
    let spec = python_spec(
        tmp.path(),
        "constant",
        "def constant():\n    return 1\n",
        vec![],
        vec![PinSpec::new("result", "int")],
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
    let fork = bnode(
        "fork",
        "fork",
        None,
        vec![exec_binding("f-in", 0, false)],
        vec![
            exec_binding("f-out-0", 0, false),
            exec_binding("f-out-1", 1, false),
        ],
        vec![],
        vec![],
        false,
    );
    let left = bnode(
        "left",
        "constant",
        Some(spec.clone()),
        vec![exec_binding("l-in", 0, false)],
        vec![exec_binding("l-out", 0, false)],
        vec![],
        vec![data_binding("l-result", "result", 0, "int")],
        false,
    );
    let right = bnode(
        "right",
        "constant",
        Some(spec),
        vec![exec_binding("r-in", 0, false)],
        vec![exec_binding("r-out", 0, false)],
        vec![],
        vec![data_binding("r-result", "result", 0, "int")],
        false,
    );
    let mut set_left = bnode(
        "set-left",
        "var_set",
        None,
        vec![exec_binding("sl-in", 0, false)],
        vec![exec_binding("sl-out", 0, false)],
        vec![data_binding("sl-value", "value", 0, "int")],
        vec![],
        false,
    );
    set_left.variable_name = Some("count".to_string());
    let mut set_right = bnode(
        "set-right",
        "var_set",
        None,
        vec![exec_binding("sr-in", 0, false)],
        vec![exec_binding("sr-out", 0, false)],
        vec![data_binding("sr-value", "value", 0, "int")],
        vec![],
        false,
    );
    set_right.variable_name = Some("count".to_string());
    let join = bnode(
        "join",
        "join",
        None,
        vec![
            exec_binding("j-in-0", 0, false),
            exec_binding("j-in-1", 1, false),
        ],
        vec![exec_binding("j-out", 0, false)],
        vec![],
        vec![],
        false,
    );
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("ret-in", 0, false)],
        vec![],
        vec![data_binding("ret-result", "result", 0, "int")],
        vec![],
        false,
    );
    let mut var = bnode(
        "var",
        "var",
        None,
        vec![],
        vec![],
        vec![],
        vec![data_binding("var-value", "value", 0, "int")],
        false,
    );
    var.variable_name = Some("count".to_string());
    let graph = BoundGraph {
        nodes: vec![
            start, fork, left, right, set_left, set_right, join, ret, var,
        ],
        wires: vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fork", 0),
            bwire("w-fl", PinKind::Exec, "fork", 0, "left", 0),
            bwire("w-fr", PinKind::Exec, "fork", 1, "right", 0),
            bwire("w-ls", PinKind::Exec, "left", 0, "set-left", 0),
            bwire("w-rs", PinKind::Exec, "right", 0, "set-right", 0),
            bwire("w-lj", PinKind::Exec, "set-left", 0, "join", 0),
            bwire("w-rj", PinKind::Exec, "set-right", 0, "join", 1),
            bwire("w-jr", PinKind::Exec, "join", 0, "ret", 0),
            bwire("w-dl", PinKind::Data, "left", 0, "set-left", 0),
            bwire("w-dr", PinKind::Data, "right", 0, "set-right", 0),
            bwire("w-vr", PinKind::Data, "var", 0, "ret", 0),
        ],
        variables: vec![GraphVariable {
            id: "v-count".to_string(),
            name: "count".to_string(),
            r#type: "int".to_string(),
            capacity: 64,
            kind: "value".to_string(),
            on_full: "error".to_string(),
            language: None,
            declared_type: None,
            initial_value: Some(CanonicalValue::Int(0)),
            element_type: None,
            element_spec: None,
        }],
        local_signals: Vec::new(),
    };
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let callback = Arc::new(move |event: &ExecutionTraceEvent| {
        sink.lock().unwrap().push(event.clone());
    });
    let result = run_graph(
        &graph,
        &[],
        RunOptions::new().with_max_steps(200).with_trace(callback),
    )
    .unwrap();
    // Variable conflict warning emitted once.
    assert_eq!(result.warnings.len(), 1);
    assert_eq!(result.warnings[0].code, "variable_conflict");
    assert!(result.warnings[0].message.contains("count"));
    let warning_events = events
        .lock()
        .unwrap()
        .iter()
        .filter(|event| event.kind == "warning")
        .count();
    assert_eq!(warning_events, 1);
    let _ = result.outputs;
}
