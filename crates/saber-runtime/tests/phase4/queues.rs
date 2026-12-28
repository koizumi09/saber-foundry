use super::*;

#[test]
fn queue_callable_job_await_flow() {
    init_test_cache();
    let tmp = TempDir::new();
    let double = python_spec(
        tmp.path(),
        "double",
        "def double(x):\n    return x * 2\n",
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
        vec![],
        true,
    );
    let literal = bnode(
        "literal",
        "literal",
        None,
        vec![],
        vec![],
        vec![],
        vec![data_binding("lit-value", "value", 0, "int")],
        false,
    );
    let mut literal = literal;
    literal.literal_value = Some("21".to_string());
    let mut target = bnode(
        "target",
        "double",
        Some(double),
        vec![],
        vec![],
        vec![data_binding("t-x", "x", 0, "int")],
        vec![
            data_binding("t-result", "result", 0, "int"),
            DataPinBinding {
                pin_id: "t-ref".to_string(),
                name: "callable_ref".to_string(),
                ordinal: 1,
                type_name: "callable".to_string(),
                is_error: false,
                has_default: false,
                default: None,
                is_callable_ref: true,
            value_class: None,
            },
        ],
        false,
    );
    target.expose_reference = true;
    let mut var = bnode(
        "var",
        "var",
        None,
        vec![],
        vec![],
        vec![],
        vec![data_binding("var-value", "value", 0, "queue")],
        false,
    );
    var.variable_name = Some("jobs".to_string());
    let add = bnode(
        "add",
        "queue_add",
        None,
        vec![exec_binding("add-in", 0, false)],
        vec![
            exec_binding("add-out", 0, false),
            exec_binding("add-err-out", 1, true),
        ],
        vec![
            data_binding("add-q", "queue", 0, "queue"),
            data_binding("add-c", "callable", 1, "callable"),
        ],
        vec![
            data_binding("add-job", "job", 0, "job"),
            DataPinBinding {
                pin_id: "add-err".to_string(),
                name: "error".to_string(),
                ordinal: 1,
                type_name: "string".to_string(),
                is_error: true,
                has_default: false,
                default: None,
                is_callable_ref: false,
            value_class: None,
            },
        ],
        false,
    );
    let wait = bnode(
        "wait",
        "queue_wait",
        None,
        vec![exec_binding("wait-in", 0, false)],
        vec![exec_binding("wait-out", 0, false)],
        vec![data_binding("wait-q", "queue", 0, "queue")],
        vec![
            data_binding("wait-state", "state", 0, "string"),
            data_binding("wait-len", "length", 1, "int"),
            data_binding("wait-rev", "revision", 2, "int"),
        ],
        false,
    );
    let pop = bnode(
        "pop",
        "queue_pop",
        None,
        vec![exec_binding("pop-in", 0, false)],
        vec![
            exec_binding("pop-out", 0, false),
            exec_binding("pop-err-out", 1, true),
        ],
        vec![data_binding("pop-q", "queue", 0, "queue")],
        vec![
            data_binding("pop-callable", "callable", 0, "callable"),
            DataPinBinding {
                pin_id: "pop-err".to_string(),
                name: "error".to_string(),
                ordinal: 1,
                type_name: "string".to_string(),
                is_error: true,
                has_default: false,
                default: None,
                is_callable_ref: false,
            value_class: None,
            },
        ],
        false,
    );
    let runner = bnode(
        "runner",
        "callable_runner",
        None,
        vec![exec_binding("runner-in", 0, false)],
        vec![exec_binding("runner-out", 0, false)],
        vec![data_binding("runner-c", "callable", 0, "callable")],
        vec![],
        false,
    );
    let await_node = bnode(
        "await",
        "await",
        None,
        vec![exec_binding("await-in", 0, false)],
        vec![
            exec_binding("await-out", 0, false),
            exec_binding("await-err-out", 1, false),
        ],
        vec![data_binding("await-job", "job", 0, "job")],
        vec![
            data_binding("await-result", "result", 0, "Value"),
            data_binding("await-error", "error", 1, "string"),
        ],
        false,
    );
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("ret-in", 0, false)],
        vec![],
        vec![data_binding("ret-result", "result", 0, "Value")],
        vec![],
        false,
    );
    let graph = BoundGraph {
        nodes: vec![
            start,
            literal,
            target,
            var,
            add,
            wait,
            pop,
            runner,
            await_node,
            ret,
        ],
        wires: vec![
            bwire("w-sa", PinKind::Exec, "start", 0, "add", 0),
            bwire("w-aw", PinKind::Exec, "add", 0, "wait", 0),
            bwire("w-wp", PinKind::Exec, "wait", 0, "pop", 0),
            bwire("w-pr", PinKind::Exec, "pop", 0, "runner", 0),
            bwire("w-ra", PinKind::Exec, "runner", 0, "await", 0),
            bwire("w-ar", PinKind::Exec, "await", 0, "ret", 0),
            bwire("w-aj", PinKind::Data, "add", 0, "await", 0),
            bwire("w-lt", PinKind::Data, "literal", 0, "target", 0),
            bwire("w-tc", PinKind::Data, "target", 1, "add", 1),
            bwire("w-vq", PinKind::Data, "var", 0, "add", 0),
            bwire("w-vw", PinKind::Data, "var", 0, "wait", 0),
            bwire("w-vp", PinKind::Data, "var", 0, "pop", 0),
            bwire("w-pc", PinKind::Data, "pop", 0, "runner", 0),
            bwire("w-res", PinKind::Data, "await", 0, "ret", 0),
        ],
        variables: vec![GraphVariable {
            id: "v-jobs".to_string(),
            name: "jobs".to_string(),
            r#type: "queue".to_string(),
            capacity: 8,
            kind: "queue".to_string(),
            on_full: "error".to_string(),
            language: None,
            declared_type: None,
            initial_value: None,
        }],
        local_signals: Vec::new(),
    };
    let result = run_graph(&graph, &[], RunOptions::new().with_max_steps(500)).unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!([42])]);
    let names: Vec<&str> = result
        .records
        .iter()
        .map(|record| record.node_name.as_str())
        .collect();
    for expected in ["queue_add", "queue_wait", "queue_pop", "callable_runner", "double", "await"] {
        assert!(names.contains(&expected), "{expected} missing from {names:?}");
    }
}
