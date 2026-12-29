use super::*;

#[test]
fn script_node_chain_runs_with_records_and_trace() {
    init_test_cache();
    let tmp = TempDir::new();
    let inc = python_spec(
        tmp.path(),
        "increment",
        "def increment(x):\n    return x + 1\n",
        vec![PinSpec::new("x", "int")],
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
        vec![data_binding("s-x", "x", 0, "int")],
        true,
    );
    let script = bnode(
        "inc",
        "increment",
        Some(inc),
        vec![exec_binding("i-in", 0, false)],
        vec![exec_binding("i-out", 0, false)],
        vec![data_binding("i-x", "x", 0, "int")],
        vec![data_binding("i-result", "result", 0, "int")],
        false,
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
        vec![start, script, ret],
        vec![
            bwire("w-start", PinKind::Exec, "start", 0, "inc", 0),
            bwire("w-out", PinKind::Exec, "inc", 0, "ret", 0),
            bwire("w-x", PinKind::Data, "start", 0, "inc", 0),
            bwire("w-result", PinKind::Data, "inc", 0, "ret", 0),
        ],
    );
    let events: Arc<Mutex<Vec<ExecutionTraceEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let callback = Arc::new(move |event: &ExecutionTraceEvent| {
        sink.lock().unwrap().push(event.clone());
    });
    let result = run_graph(
        &graph,
        &[CanonicalValue::Int(41)],
        RunOptions::new().with_trace(callback),
    )
    .unwrap();
    assert_eq!(result.output_names, vec!["result".to_string()]);
    assert_eq!(result.outputs, vec![serde_json::json!(42)]);
    let names: Vec<(String, Vec<serde_json::Value>, Vec<serde_json::Value>)> = result
        .records
        .iter()
        .map(|record| {
            (
                record.node_name.clone(),
                record.inputs.clone(),
                record.outputs.clone(),
            )
        })
        .collect();
    assert_eq!(
        names,
        vec![(
            "increment".to_string(),
            vec![serde_json::json!(41)],
            vec![serde_json::json!(42)]
        )]
    );
    let events = events.lock().unwrap();
    let kinds: Vec<&str> = events.iter().map(|event| event.kind.as_str()).collect();
    assert_eq!(
        kinds,
        vec![
            "run_started",
            "edge_fired",
            "node_started",
            "data_delivered",
            "node_finished",
            "edge_fired",
            "node_started",
            "data_delivered",
            "node_finished",
            "run_finished"
        ]
    );
    assert_eq!(events.last().unwrap().outputs, vec![serde_json::json!(42)]);
}

#[test]
fn pure_node_evaluates_on_demand_and_cycle_is_detected() {
    init_test_cache();
    let tmp = TempDir::new();
    let double = python_spec(
        tmp.path(),
        "double",
        "def double(x):\n    return x * 2\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
        0,
        0,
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
    let pure = bnode(
        "double",
        "double",
        Some(double),
        vec![],
        vec![],
        vec![data_binding("d-x", "x", 0, "int")],
        vec![data_binding("d-out", "result", 0, "int")],
        false,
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
        vec![start, pure, ret],
        vec![
            bwire("w-sr", PinKind::Exec, "start", 0, "ret", 0),
            bwire("w-sx", PinKind::Data, "start", 0, "double", 0),
            bwire("w-dr", PinKind::Data, "double", 0, "ret", 0),
        ],
    );
    let result = run_ok(&graph, &[CanonicalValue::Int(21)]);
    assert_eq!(result.outputs, vec![serde_json::json!(42)]);
    assert_eq!(result.records.len(), 1);
    assert_eq!(result.records[0].node_name, "double");
    assert!(result.duration_ms >= 0.0);

    // Pure cycle a -> b -> a.
    let spec = |name: &str| {
        python_spec(
            tmp.path(),
            name,
            &format!("def {name}(x):\n    return x\n"),
            vec![PinSpec::new("i", "int")],
            vec![PinSpec::new("o", "int")],
            0,
            0,
        )
    };
    let a = bnode(
        "a",
        "a",
        Some(spec("a")),
        vec![],
        vec![],
        vec![data_binding("a-in", "i", 0, "int")],
        vec![data_binding("a-out", "o", 0, "int")],
        false,
    );
    let b = bnode(
        "b",
        "b",
        Some(spec("b")),
        vec![],
        vec![],
        vec![data_binding("b-in", "i", 0, "int")],
        vec![data_binding("b-out", "o", 0, "int")],
        false,
    );
    let sink = bnode(
        "sink",
        "sink",
        Some(python_spec(
            tmp.path(),
            "sink",
            "def sink(value):\n    return value\n",
            vec![PinSpec::new("value", "int")],
            vec![PinSpec::new("result", "int")],
            1,
            1,
        )),
        vec![exec_binding("sink-in", 0, false)],
        vec![exec_binding("sink-out", 0, false)],
        vec![data_binding("sink-value", "value", 0, "int")],
        vec![data_binding("sink-out-data", "result", 0, "int")],
        false,
    );
    let cycle_graph = input_graph(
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
            a,
            b,
            sink,
        ],
        vec![
            bwire("w-s", PinKind::Exec, "start", 0, "sink", 0),
            bwire("w-a-sink", PinKind::Data, "a", 0, "sink", 0),
            bwire("w-b-a", PinKind::Data, "b", 0, "a", 0),
            bwire("w-a-b", PinKind::Data, "a", 0, "b", 0),
        ],
    );
    let error = run_graph(&cycle_graph, &[], RunOptions::new()).unwrap_err();
    assert!(
        error.message.contains("pure data cycle detected"),
        "{}",
        error.message
    );
    assert!(error.message.contains('a') && error.message.contains('b'));
}

#[test]
fn loop_variable_branch_var_set_until_exit() {
    init_test_cache();
    let tmp = TempDir::new();
    let less = python_spec(
        tmp.path(),
        "less_than_three",
        "def less_than_three(x):\n    return x < 3\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "bool")],
        0,
        0,
    );
    let inc = python_spec(
        tmp.path(),
        "increment",
        "def increment(x):\n    return x + 1\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
        0,
        0,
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
    let cond = bnode(
        "cond",
        "less_than_three",
        Some(less),
        vec![],
        vec![],
        vec![data_binding("cond-x", "x", 0, "int")],
        vec![data_binding("cond-result", "result", 0, "bool")],
        false,
    );
    let inc_node = bnode(
        "inc",
        "increment",
        Some(inc),
        vec![],
        vec![],
        vec![data_binding("inc-x", "x", 0, "int")],
        vec![data_binding("inc-result", "result", 0, "int")],
        false,
    );
    let branch = bnode(
        "branch",
        "branch",
        None,
        vec![exec_binding("b-in", 0, false)],
        vec![
            exec_binding("b-true", 0, false),
            exec_binding("b-false", 1, false),
        ],
        vec![data_binding("b-condition", "condition", 0, "bool")],
        vec![],
        false,
    );
    let mut set_node = bnode(
        "set",
        "var_set",
        None,
        vec![exec_binding("set-in", 0, false)],
        vec![exec_binding("set-out", 0, false)],
        vec![data_binding("set-value", "value", 0, "int")],
        vec![],
        false,
    );
    set_node.variable_name = Some("count".to_string());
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
    let graph = BoundGraph {
        nodes: vec![start, var, cond, inc_node, branch, set_node, ret],
        wires: vec![
            bwire("w-sb", PinKind::Exec, "start", 0, "branch", 0),
            bwire("w-bt", PinKind::Exec, "branch", 0, "set", 0),
            bwire("w-bf", PinKind::Exec, "branch", 1, "ret", 0),
            bwire("w-set-loop", PinKind::Exec, "set", 0, "branch", 0),
            bwire("w-var-cond", PinKind::Data, "var", 0, "cond", 0),
            bwire("w-cond-branch", PinKind::Data, "cond", 0, "branch", 0),
            bwire("w-var-inc", PinKind::Data, "var", 0, "inc", 0),
            bwire("w-inc-set", PinKind::Data, "inc", 0, "set", 0),
            bwire("w-var-ret", PinKind::Data, "var", 0, "ret", 0),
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
    let result = run_graph(&graph, &[], RunOptions::new().with_max_steps(100)).unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(3)]);
    let set_inputs: Vec<_> = result
        .records
        .iter()
        .filter(|record| record.node_name == "var_set")
        .map(|record| record.inputs.clone())
        .collect();
    assert_eq!(
        set_inputs,
        vec![
            vec![serde_json::json!(1)],
            vec![serde_json::json!(2)],
            vec![serde_json::json!(3)]
        ]
    );
    let error = run_graph(&graph, &[], RunOptions::new().with_max_steps(0)).unwrap_err();
    assert!(
        error.message.contains("step limit exceeded"),
        "{}",
        error.message
    );
}

#[test]
fn literal_parser_handles_python_literals() {
    assert_eq!(parse_literal_value("41"), CanonicalValue::Int(41));
    assert_eq!(parse_literal_value("-2"), CanonicalValue::Int(-2));
    assert_eq!(parse_literal_value("True"), CanonicalValue::Bool(true));
    assert_eq!(parse_literal_value("None"), CanonicalValue::Null);
    assert_eq!(
        parse_literal_value("[1, 'a', None]"),
        CanonicalValue::List(vec![
            CanonicalValue::Int(1),
            CanonicalValue::String("a".to_string()),
            CanonicalValue::Null
        ])
    );
    assert_eq!(
        parse_literal_value("{'a': 1}"),
        CanonicalValue::Map(BTreeMap::from([("a".to_string(), CanonicalValue::Int(1))]))
    );
    assert_eq!(
        parse_literal_value("hello"),
        CanonicalValue::String("hello".to_string())
    );
}
