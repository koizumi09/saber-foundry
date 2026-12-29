use super::*;

fn queue_var(name: &str, element: &str, capacity: i64) -> GraphVariable {
    GraphVariable {
        id: format!("v-{name}"),
        name: name.to_string(),
        r#type: format!("queue<{element}>"),
        capacity,
        kind: "queue".to_string(),
        on_full: "error".to_string(),
        language: None,
        declared_type: None,
        initial_value: None,
        element_type: Some(element.to_string()),
        element_spec: None,
    }
}

fn error_output_binding(ordinal: usize) -> DataPinBinding {
    DataPinBinding {
        pin_id: "error-out".to_string(),
        name: "error".to_string(),
        ordinal,
        type_name: "Error".to_string(),
        is_error: true,
        has_default: false,
        default: None,
        value_class: None,
        emits_on: None,
        output_group: 0,
    }
}

fn add_node(id: &str) -> BoundNode {
    bnode(
        id,
        "add_to_queue",
        None,
        vec![exec_binding(&format!("{id}-in"), 0, false)],
        vec![
            exec_binding(&format!("{id}-out"), 0, false),
            exec_binding(&format!("{id}-err-out"), 1, true),
        ],
        vec![
            data_binding(&format!("{id}-q"), "queue", 0, "queue<Value>"),
            data_binding(&format!("{id}-item"), "item", 1, "Value"),
        ],
        vec![error_output_binding(0)],
        false,
    )
}

fn close_node(id: &str) -> BoundNode {
    bnode(
        id,
        "close_queue",
        None,
        vec![exec_binding(&format!("{id}-in"), 0, false)],
        vec![exec_binding(&format!("{id}-out"), 0, false)],
        vec![data_binding(&format!("{id}-q"), "queue", 0, "queue<Value>")],
        vec![],
        false,
    )
}

fn literal_node(id: &str, value: &str, type_name: &str) -> BoundNode {
    let mut node = bnode(
        id,
        "literal",
        None,
        vec![],
        vec![],
        vec![],
        vec![data_binding(&format!("{id}-value"), "value", 0, type_name)],
        false,
    );
    node.literal_value = Some(value.to_string());
    node
}

fn queue_var_node(id: &str, type_name: &str) -> BoundNode {
    let mut node = bnode(
        id,
        "var",
        None,
        vec![],
        vec![],
        vec![],
        vec![data_binding(&format!("{id}-value"), "value", 0, type_name)],
        false,
    );
    node.variable_name = Some("jobs".to_string());
    node
}

fn return_result_node() -> BoundNode {
    bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("ret-in", 0, false)],
        vec![],
        vec![data_binding("ret-result", "result", 0, "Value")],
        vec![],
        false,
    )
}

fn status_node() -> BoundNode {
    bnode(
        "start",
        "start",
        None,
        vec![],
        vec![exec_binding("start-out", 0, false)],
        vec![],
        vec![],
        true,
    )
}

#[test]
fn add_to_queue_close_queue_fifo_capacity_and_var_handle() {
    let start = status_node();
    let var = queue_var_node("var", "queue<Value>");
    let lit1 = literal_node("lit1", "1", "Value");
    let lit2 = literal_node("lit2", "2", "Value");
    let add1 = add_node("add1");
    let add2 = add_node("add2");
    let close = close_node("close");
    let graph = BoundGraph {
        nodes: vec![start, var, lit1, lit2, add1, add2, close],
        wires: vec![
            bwire("w-s1", PinKind::Exec, "start", 0, "add1", 0),
            bwire("w-12", PinKind::Exec, "add1", 0, "add2", 0),
            bwire("w-2c", PinKind::Exec, "add2", 0, "close", 0),
            bwire("w-v1", PinKind::Data, "var", 0, "add1", 0),
            bwire("w-v2", PinKind::Data, "var", 0, "add2", 0),
            bwire("w-vc", PinKind::Data, "var", 0, "close", 0),
            bwire("w-l1", PinKind::Data, "lit1", 0, "add1", 1),
            bwire("w-l2", PinKind::Data, "lit2", 0, "add2", 1),
        ],
        variables: vec![queue_var("jobs", "Value", 2)],
        local_signals: Vec::new(),
    };
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let callback = Arc::new(move |event: &ExecutionTraceEvent| {
        sink.lock().unwrap().push(event.clone());
    });
    let result = run_graph(&graph, &[], RunOptions::new().with_trace(callback)).unwrap();
    assert!(result.outputs.is_empty());
    let events = events.lock().unwrap();
    let queue_events: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "queue_changed")
        .collect();
    assert_eq!(queue_events.len(), 3, "{queue_events:?}");
    assert_eq!(queue_events[0].details["action"], "add");
    assert_eq!(queue_events[0].details["length"], 1);
    assert_eq!(queue_events[0].details["revision"], 1);
    assert_eq!(queue_events[1].details["length"], 2);
    assert_eq!(queue_events[1].details["revision"], 2);
    assert_eq!(queue_events[1].details["state"], "full");
    assert_eq!(queue_events[2].details["action"], "close");
    assert_eq!(queue_events[2].details["state"], "closed");
    assert_eq!(queue_events[2].details["revision"], 3);
    let var_read = events
        .iter()
        .find(|event| event.kind == "variable_read")
        .expect("var read trace");
    assert_eq!(var_read.details["isQueue"], true);
}

#[test]
fn add_to_queue_full_routes_structured_error_with_details_job() {
    let start = status_node();
    let var = queue_var_node("var", "queue<Value>");
    let lit1 = literal_node("lit1", "10", "Value");
    let lit2 = literal_node("lit2", "20", "Value");
    let lit3 = literal_node("lit3", "30", "Value");
    let add1 = add_node("add1");
    let add2 = add_node("add2");
    let add3 = add_node("add3");
    let ret = return_result_node();
    let graph = BoundGraph {
        nodes: vec![start, var, lit1, lit2, lit3, add1, add2, add3, ret],
        wires: vec![
            bwire("w-s1", PinKind::Exec, "start", 0, "add1", 0),
            bwire("w-12", PinKind::Exec, "add1", 0, "add2", 0),
            bwire("w-23", PinKind::Exec, "add2", 0, "add3", 0),
            bwire("w-3e", PinKind::Exec, "add3", 1, "ret", 0),
            bwire("w-v1", PinKind::Data, "var", 0, "add1", 0),
            bwire("w-v2", PinKind::Data, "var", 0, "add2", 0),
            bwire("w-v3", PinKind::Data, "var", 0, "add3", 0),
            bwire("w-l1", PinKind::Data, "lit1", 0, "add1", 1),
            bwire("w-l2", PinKind::Data, "lit2", 0, "add2", 1),
            bwire("w-l3", PinKind::Data, "lit3", 0, "add3", 1),
            bwire("w-err", PinKind::Data, "add3", 0, "ret", 0),
        ],
        variables: vec![queue_var("jobs", "Value", 2)],
        local_signals: Vec::new(),
    };
    let result = run_graph(&graph, &[], RunOptions::new()).unwrap();
    assert_eq!(result.outputs.len(), 1);
    let error = &result.outputs[0];
    assert_eq!(error["category"], "invocation");
    assert_eq!(error["code"], "queue.full");
    assert_eq!(error["details"]["job"], serde_json::json!(30));
    assert_eq!(error["blame"]["node"], "add3");
    assert_eq!(error["blame"]["pin"], "queue");
}

#[test]
fn add_to_queue_closed_routes_structured_error_with_details_job() {
    let start = status_node();
    let var = queue_var_node("var", "queue<Value>");
    let lit = literal_node("lit", "7", "Value");
    let close = close_node("close");
    let add = add_node("add");
    let ret = return_result_node();
    let graph = BoundGraph {
        nodes: vec![start, var, lit, close, add, ret],
        wires: vec![
            bwire("w-sc", PinKind::Exec, "start", 0, "close", 0),
            bwire("w-ca", PinKind::Exec, "close", 0, "add", 0),
            bwire("w-ae", PinKind::Exec, "add", 1, "ret", 0),
            bwire("w-vc", PinKind::Data, "var", 0, "close", 0),
            bwire("w-va", PinKind::Data, "var", 0, "add", 0),
            bwire("w-la", PinKind::Data, "lit", 0, "add", 1),
            bwire("w-err", PinKind::Data, "add", 0, "ret", 0),
        ],
        variables: vec![queue_var("jobs", "Value", 4)],
        local_signals: Vec::new(),
    };
    let result = run_graph(&graph, &[], RunOptions::new()).unwrap();
    let error = &result.outputs[0];
    assert_eq!(error["category"], "invocation");
    assert_eq!(error["code"], "queue.closed");
    assert_eq!(error["details"]["job"], serde_json::json!(7));
    assert_eq!(error["blame"]["node"], "add");
}

#[test]
fn add_to_queue_coerces_and_validates_against_actual_queue_element_type() {
    let start = status_node();
    let var = queue_var_node("var", "queue<int>");
    let lit = literal_node("lit", "'not-an-int'", "Value");
    let add = add_node("add");
    let ret = return_result_node();
    let graph = BoundGraph {
        nodes: vec![start, var, lit, add, ret],
        wires: vec![
            bwire("w-sa", PinKind::Exec, "start", 0, "add", 0),
            bwire("w-ae", PinKind::Exec, "add", 1, "ret", 0),
            bwire("w-va", PinKind::Data, "var", 0, "add", 0),
            bwire("w-la", PinKind::Data, "lit", 0, "add", 1),
            bwire("w-err", PinKind::Data, "add", 0, "ret", 0),
        ],
        variables: vec![queue_var("jobs", "int", 4)],
        local_signals: Vec::new(),
    };
    let result = run_graph(&graph, &[], RunOptions::new()).unwrap();
    let error = &result.outputs[0];
    assert_eq!(error["category"], "boundary");
    assert_eq!(error["code"], "type.mismatch");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("element type 'int'"),
        "{}",
        error["message"]
    );

    // A valid int literal is accepted against queue<int>.
    let ok_graph = BoundGraph {
        nodes: vec![
            status_node(),
            queue_var_node("var", "queue<int>"),
            literal_node("lit", "42", "int"),
            add_node("add"),
        ],
        wires: vec![
            bwire("w-sa", PinKind::Exec, "start", 0, "add", 0),
            bwire("w-va", PinKind::Data, "var", 0, "add", 0),
            bwire("w-la", PinKind::Data, "lit", 0, "add", 1),
        ],
        variables: vec![queue_var("jobs", "int", 4)],
        local_signals: Vec::new(),
    };
    run_graph(&ok_graph, &[], RunOptions::new()).unwrap();
}
