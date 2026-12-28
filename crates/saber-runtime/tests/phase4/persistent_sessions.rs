use super::*;
use saber_runtime::ErrorCategory;

fn persistent_python(
    tmp: &TempDir,
    name: &str,
    source: &str,
    inputs: Vec<PinSpec>,
    outputs: Vec<PinSpec>,
) -> NodeSpec {
    persistent_spec(python_spec(
        tmp.path(),
        name,
        source,
        inputs,
        outputs,
        1,
        1,
    ))
}

fn pure_node(
    id: &str,
    name: &str,
    definition: NodeSpec,
    data_in: Vec<DataPinBinding>,
    data_out: Vec<DataPinBinding>,
) -> BoundNode {
    bnode(
        id,
        name,
        Some(definition),
        vec![],
        vec![],
        data_in,
        data_out,
        false,
    )
}

/// Build a fork graph where branch 0 owns persistent node `server` and branch 1
/// drives `adds` add messages followed by one close message through a loop that
/// re-triggers the *same* node instance with `step`-derived `op`/`value` inputs.
///
/// The server convention is: add reply = positive loop signal, close reply = 0,
/// body return = negative owner signal. The owner continuation reaches `return`
/// while the message branch ends naturally, so no scope merge is required.
fn multi_message_graph(
    tmp: &TempDir,
    mut server: NodeSpec,
    _adds: usize,
    error_handler: Option<NodeSpec>,
) -> BoundGraph {
    let has_error_pin = error_handler.is_some();
    if has_error_pin {
        server.error = Some(PinSpec::new("error", "Error"));
    }
    let server_name = server.name.clone();
    let next_step = python_spec(
        tmp.path(),
        "next_step",
        "def next_step(step):\n    return step + 1\n",
        vec![PinSpec::new("step", "int")],
        vec![PinSpec::new("result", "int")],
        0,
        0,
    );
    let can_loop = python_spec(
        tmp.path(),
        "can_loop",
        "def can_loop(value):\n    return value > 0\n",
        vec![PinSpec::new("value", "int")],
        vec![PinSpec::new("result", "bool")],
        0,
        0,
    );
    let is_owner = python_spec(
        tmp.path(),
        "is_owner",
        "def is_owner(value):\n    return value < 0\n",
        vec![PinSpec::new("value", "int")],
        vec![PinSpec::new("result", "bool")],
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
    let mut step_var = bnode(
        "step-var",
        "var",
        None,
        vec![],
        vec![],
        vec![],
        vec![data_binding("sv-value", "value", 0, "int")],
        false,
    );
    step_var.variable_name = Some("step".to_string());
    let mut op_literal = bnode(
        "op-literal",
        "literal",
        None,
        vec![],
        vec![],
        vec![],
        vec![data_binding("ol-value", "value", 0, "string")],
        false,
    );
    op_literal.literal_value = Some("'msg'".to_string());
    let next_step_node = pure_node(
        "next-step",
        "next_step",
        next_step,
        vec![data_binding("ns-step", "step", 0, "int")],
        vec![data_binding("ns-result", "result", 0, "int")],
    );
    let mut advance = bnode(
        "advance",
        "var_set",
        None,
        vec![exec_binding("a-in", 0, false)],
        vec![exec_binding("a-out", 0, false)],
        vec![data_binding("a-value", "value", 0, "int")],
        vec![],
        false,
    );
    advance.variable_name = Some("step".to_string());

    let mut server_exec_out = vec![exec_binding("p-out", 0, false)];
    let mut server_data_outputs = vec![data_binding("p-result-out", "result", 0, "int")];
    if has_error_pin {
        server_exec_out.push(exec_binding("p-err", 1, true));
        server_data_outputs.push(DataPinBinding {
            pin_id: "p-error-out".to_string(),
            name: "error".to_string(),
            ordinal: 1,
            type_name: "Error".to_string(),
            is_error: true,
            has_default: false,
            default: None,
            is_callable_ref: false,
            value_class: None,
        });
    }
    let mut server_node = bnode(
        "server",
        &server_name,
        Some(server),
        vec![exec_binding("p-in", 0, false)],
        server_exec_out,
        vec![
            data_binding("p-op-in", "op", 0, "string"),
            data_binding("p-value-in", "value", 1, "int"),
        ],
        server_data_outputs,
        false,
    );
    server_node.invocation = Invocation::Persistent;

    let loop1 = bnode(
        "loop1",
        "branch",
        None,
        vec![exec_binding("l1-in", 0, false)],
        vec![
            exec_binding("l1-true", 0, false),
            exec_binding("l1-false", 1, false),
        ],
        vec![data_binding("l1-condition", "condition", 0, "bool")],
        vec![],
        false,
    );
    let can_loop_node = pure_node(
        "can-loop",
        "can_loop",
        can_loop,
        vec![data_binding("cl-value", "value", 0, "int")],
        vec![data_binding("cl-result", "result", 0, "bool")],
    );
    let loop2 = bnode(
        "loop2",
        "branch",
        None,
        vec![exec_binding("l2-in", 0, false)],
        vec![
            exec_binding("l2-true", 0, false),
            exec_binding("l2-false", 1, false),
        ],
        vec![data_binding("l2-condition", "condition", 0, "bool")],
        vec![],
        false,
    );
    let is_owner_node = pure_node(
        "is-owner",
        "is_owner",
        is_owner,
        vec![data_binding("io-value", "value", 0, "int")],
        vec![data_binding("io-result", "result", 0, "bool")],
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

    let mut nodes = vec![
        start,
        fork,
        step_var,
        op_literal,
        next_step_node,
        advance,
        server_node,
        loop1,
        can_loop_node,
        loop2,
        is_owner_node,
        ret,
    ];
    let mut wires = vec![
        bwire("w-sf", PinKind::Exec, "start", 0, "fork", 0),
        bwire("w-f0", PinKind::Exec, "fork", 0, "server", 0),
        bwire("w-f1", PinKind::Exec, "fork", 1, "advance", 0),
        bwire("w-var-val", PinKind::Data, "step-var", 0, "server", 1),
        bwire("w-var-next", PinKind::Data, "step-var", 0, "next-step", 0),
        bwire("w-op-server", PinKind::Data, "op-literal", 0, "server", 0),
        bwire("w-next-advance", PinKind::Data, "next-step", 0, "advance", 0),
        bwire("w-advance-server", PinKind::Exec, "advance", 0, "server", 0),
        bwire("w-server-loop1", PinKind::Exec, "server", 0, "loop1", 0),
        bwire("w-result-loop", PinKind::Data, "server", 0, "can-loop", 0),
        bwire("w-can-loop", PinKind::Data, "can-loop", 0, "loop1", 0),
        bwire("w-loop1-advance", PinKind::Exec, "loop1", 0, "advance", 0),
        bwire("w-loop1-loop2", PinKind::Exec, "loop1", 1, "loop2", 0),
        bwire("w-result-owner", PinKind::Data, "server", 0, "is-owner", 0),
        bwire("w-is-owner", PinKind::Data, "is-owner", 0, "loop2", 0),
        bwire("w-loop2-ret", PinKind::Exec, "loop2", 0, "ret", 0),
        bwire("w-result-ret", PinKind::Data, "server", 0, "ret", 0),
    ];
    if let Some(handler_spec) = error_handler {
        let handler = bnode(
            "error-handler",
            &handler_spec.name.clone(),
            Some(handler_spec),
            vec![exec_binding("eh-in", 0, false)],
            vec![exec_binding("eh-out", 0, false)],
            vec![data_binding("eh-error", "error", 0, "Error")],
            vec![data_binding("eh-result", "result", 0, "string")],
            false,
        );
        nodes.push(handler);
        wires.push(bwire("w-server-eh", PinKind::Exec, "server", 1, "error-handler", 0));
        wires.push(bwire("w-server-err-data", PinKind::Data, "server", 1, "error-handler", 0));
        wires.push(bwire("w-eh-advance", PinKind::Exec, "error-handler", 0, "advance", 0));
    }
    BoundGraph {
        nodes,
        wires,
        variables: vec![GraphVariable {
            id: "v-step".to_string(),
            name: "step".to_string(),
            r#type: "int".to_string(),
            capacity: 64,
            kind: "value".to_string(),
            on_full: "error".to_string(),
            language: None,
            declared_type: None,
            initial_value: Some(CanonicalValue::Int(0)),
        }],
        local_signals: Vec::new(),
    }
}

fn server_records(result: &saber_runtime::RunResult) -> Vec<Vec<serde_json::Value>> {
    result
        .records
        .iter()
        .filter(|record| record.node_name == "server")
        .map(|record| record.outputs.clone())
        .collect()
}

#[test]
fn persistent_node_owner_return_delivers_outputs() {
    init_test_cache();
    let tmp = TempDir::new();
    let spec = persistent_python(
        &tmp,
        "echo",
        "def echo(inbox, x):\n    return x + 1\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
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
    let mut echo = bnode(
        "echo",
        "echo",
        Some(spec),
        vec![exec_binding("e-in", 0, false)],
        vec![exec_binding("e-out", 0, false)],
        vec![data_binding("e-x", "x", 0, "int")],
        vec![data_binding("e-result", "result", 0, "int")],
        false,
    );
    echo.invocation = Invocation::Persistent;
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
        vec![start, echo, ret],
        vec![
            bwire("w-start", PinKind::Exec, "start", 0, "echo", 0),
            bwire("w-out", PinKind::Exec, "echo", 0, "ret", 0),
            bwire("w-x", PinKind::Data, "start", 0, "echo", 0),
            bwire("w-result", PinKind::Data, "echo", 0, "ret", 0),
        ],
    );
    let result = run_graph(
        &graph,
        &[CanonicalValue::Int(41)],
        RunOptions::new().with_timeout(Duration::from_secs(5)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(42)]);
    assert_eq!(result.records.len(), 1);
    assert_eq!(result.records[0].node_name, "echo");
}

#[test]
fn persistent_owner_completion_flows_through_join() {
    init_test_cache();
    let tmp = TempDir::new();
    let echo = persistent_python(
        &tmp,
        "echo",
        "def echo(inbox, x):\n    return x + 1\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
    );
    let inc = python_spec(
        tmp.path(),
        "inc",
        "def inc(x):\n    return x + 10\n",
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
    let mut echo_node = bnode(
        "echo",
        "echo",
        Some(echo),
        vec![exec_binding("e-in", 0, false)],
        vec![exec_binding("e-out", 0, false)],
        vec![data_binding("e-x", "x", 0, "int")],
        vec![data_binding("e-result", "result", 0, "int")],
        false,
    );
    echo_node.invocation = Invocation::Persistent;
    let inc_node = bnode(
        "inc",
        "inc",
        Some(inc),
        vec![exec_binding("i-in", 0, false)],
        vec![exec_binding("i-out", 0, false)],
        vec![data_binding("i-x", "x", 0, "int")],
        vec![data_binding("i-result", "result", 0, "int")],
        false,
    );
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
        vec![exec_binding("r-in", 0, false)],
        vec![],
        vec![
            data_binding("r-left", "left", 0, "int"),
            data_binding("r-right", "right", 1, "int"),
        ],
        vec![],
        false,
    );
    let graph = input_graph(
        vec![start, fork, echo_node, inc_node, join, ret],
        vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fork", 0),
            bwire("w-fe", PinKind::Exec, "fork", 0, "echo", 0),
            bwire("w-fi", PinKind::Exec, "fork", 1, "inc", 0),
            bwire("w-ej", PinKind::Exec, "echo", 0, "join", 0),
            bwire("w-ij", PinKind::Exec, "inc", 0, "join", 1),
            bwire("w-jr", PinKind::Exec, "join", 0, "ret", 0),
            bwire("w-sx-e", PinKind::Data, "start", 0, "echo", 0),
            bwire("w-sx-i", PinKind::Data, "start", 0, "inc", 0),
            bwire("w-er", PinKind::Data, "echo", 0, "ret", 0),
            bwire("w-ir", PinKind::Data, "inc", 0, "ret", 1),
        ],
    );
    let events: Arc<Mutex<Vec<ExecutionTraceEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let callback = Arc::new(move |event: &ExecutionTraceEvent| {
        sink.lock().unwrap().push(event.clone());
    });
    let result = run_graph(
        &graph,
        &[CanonicalValue::Int(1)],
        RunOptions::new()
            .with_timeout(Duration::from_secs(5))
            .with_trace(callback),
    )
    .unwrap();
    assert_eq!(
        result.outputs,
        vec![serde_json::json!(2), serde_json::json!(11)]
    );
    let events = events.lock().unwrap();
    assert!(events.iter().any(|event| event.kind == "join_completed"));
}

#[test]
fn persistent_session_serves_owner_and_ordered_messages_single_worker() {
    init_test_cache();
    let tmp = TempDir::new();
    let marker = tmp.path().join("session-marker");
    let log = tmp.path().join("session-log");
    let source = format!(
        r#"with open({marker:?}, 'a') as _f:
    _f.write('load\n')

def server(inbox, op, value):
    with open({log:?}, 'a') as _f:
        _f.write('init:' + str(op) + ':' + str(value) + '\n')
    state = 0
    while True:
        msg = inbox.recv()
        if msg.op != 'msg':
            msg.fail('unexpected op ' + str(msg.op))
            continue
        value = msg.inputs['value']
        if value <= 2:
            state += 1
            with open({log:?}, 'a') as _f:
                _f.write('add:' + str(msg.id) + ':' + str(msg.args) + ':' + str(value) + '\n')
            msg.reply(state)
        elif value == 3:
            with open({log:?}, 'a') as _f:
                _f.write('close:' + str(msg.id) + ':' + str(msg.args) + '\n')
            msg.reply(0)
            return -1
        else:
            msg.fail('unexpected value ' + str(value))
"#,
        marker = marker.to_string_lossy(),
        log = log.to_string_lossy(),
    );
    let server = persistent_python(
        &tmp,
        "server",
        &source,
        vec![
            PinSpec::new("op", "string"),
            PinSpec::new("value", "int"),
        ],
        vec![PinSpec::new("result", "int")],
    );
    let graph = multi_message_graph(&tmp, server, 2, None);
    let result = run_graph(&graph, &[], RunOptions::new().with_timeout(Duration::from_secs(5)))
        .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(-1)]);
    assert_eq!(
        server_records(&result),
        vec![
            vec![serde_json::json!(1)],
            vec![serde_json::json!(2)],
            vec![serde_json::json!(0)],
            vec![serde_json::json!(-1)],
        ]
    );
    let marker_text = fs::read_to_string(&marker).unwrap();
    assert_eq!(
        marker_text.lines().collect::<Vec<_>>(),
        vec!["load"],
        "exactly one persistent session/worker should be created"
    );
    let log_text = fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = log_text.lines().collect();
    assert_eq!(lines.len(), 4, "{log_text}");
    assert_eq!(lines[0], "init:msg:0");
    assert!(lines[1].starts_with("add:"), "{lines:?}");
    assert!(lines[1].ends_with(":1"), "{lines:?}");
    assert!(lines[2].starts_with("add:"), "{lines:?}");
    assert!(lines[2].ends_with(":2"), "{lines:?}");
    assert!(lines[3].starts_with("close:"), "{lines:?}");
    assert!(lines[3].ends_with(", 3]"), "{lines:?}");
}

#[test]
fn persistent_handler_failure_routes_to_error_pin_and_session_continues() {
    init_test_cache();
    let tmp = TempDir::new();
    let source = "\
def server(inbox, op, value):
    while True:
        msg = inbox.recv()
        if msg.op != 'msg':
            msg.fail('unexpected op')
            continue
        value = msg.inputs['value']
        if value <= 2:
            if value == 1:
                msg.fail('rejected first')
            else:
                msg.reply(value)
        elif value == 3:
            msg.reply(0)
            return -1
        else:
            msg.fail('unexpected value')
";
    let server = persistent_python(
        &tmp,
        "server",
        source,
        vec![
            PinSpec::new("op", "string"),
            PinSpec::new("value", "int"),
        ],
        vec![PinSpec::new("result", "int")],
    );
    let handler = python_spec(
        tmp.path(),
        "on_error",
        "def on_error(error):\n    return error['category'] + ':' + error['code']\n",
        vec![PinSpec::new("error", "Error")],
        vec![PinSpec::new("result", "string")],
        1,
        1,
    );
    let graph = multi_message_graph(&tmp, server, 2, Some(handler));
    let result = run_graph(&graph, &[], RunOptions::new().with_timeout(Duration::from_secs(5)))
        .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(-1)]);
    let records = server_records(&result);
    assert_eq!(
        records,
        vec![
            vec![],
            vec![serde_json::json!(2)],
            vec![serde_json::json!(0)],
            vec![serde_json::json!(-1)],
        ]
    );
    let failed = result
        .records
        .iter()
        .find(|record| record.node_name == "server" && record.error.is_some())
        .expect("first add trigger should have failed");
    let error_text = failed.error.as_ref().unwrap();
    assert!(error_text.contains("rejected first"), "{error_text}");
    let handler_record = result
        .records
        .iter()
        .find(|record| record.node_name == "on_error")
        .expect("error handler should run");
    assert_eq!(
        handler_record.outputs,
        vec![serde_json::json!("invocation:handler.error")]
    );
}

#[test]
fn persistent_handler_failure_without_error_pin_fails_activation() {
    init_test_cache();
    let tmp = TempDir::new();
    let source = "\
def server(inbox, op, value):
    while True:
        msg = inbox.recv()
        value = msg.inputs['value']
        if value <= 1:
            msg.fail('no error pin')
        else:
            msg.reply(0)
            return -1
";
    let server = persistent_python(
        &tmp,
        "server",
        source,
        vec![
            PinSpec::new("op", "string"),
            PinSpec::new("value", "int"),
        ],
        vec![PinSpec::new("result", "int")],
    );
    let graph = multi_message_graph(&tmp, server, 1, None);
    let error = run_graph(&graph, &[], RunOptions::new().with_timeout(Duration::from_secs(5)))
        .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Invocation);
    assert_eq!(structured.code, "handler.error");
    assert!(structured.message.contains("no error pin"), "{}", structured.message);
}

#[test]
fn persistent_fatal_loop_exception_fails_owner_and_waiting_triggers() {
    init_test_cache();
    let tmp = TempDir::new();
    let spec = persistent_python(
        &tmp,
        "fatal",
        "def fatal(inbox, x):\n    msg = inbox.recv()\n    raise RuntimeError('loop boom')\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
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
    let mut fatal = bnode(
        "fatal",
        "fatal",
        Some(spec),
        vec![exec_binding("p-in", 0, false)],
        vec![exec_binding("p-out", 0, false)],
        vec![data_binding("p-x", "x", 0, "int")],
        vec![data_binding("p-result", "result", 0, "int")],
        false,
    );
    fatal.invocation = Invocation::Persistent;
    let graph = input_graph(
        vec![start, fork, fatal],
        vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fork", 0),
            bwire("w-f0", PinKind::Exec, "fork", 0, "fatal", 0),
            bwire("w-f1", PinKind::Exec, "fork", 1, "fatal", 0),
            bwire("w-x", PinKind::Data, "start", 0, "fatal", 0),
        ],
    );
    let error = run_graph(
        &graph,
        &[CanonicalValue::Int(3)],
        RunOptions::new().with_timeout(Duration::from_secs(5)),
    )
    .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Invocation);
    assert_eq!(structured.code, "node.exception");
    assert!(structured.message.contains("loop boom"), "{}", structured.message);
    assert_eq!(error.original_type.as_deref(), Some("RuntimeError"));
}

#[test]
fn persistent_worker_death_is_structured_fatal_error() {
    init_test_cache();
    let tmp = TempDir::new();
    let spec = persistent_python(
        &tmp,
        "crash",
        "import os\ndef crash(inbox, x):\n    os._exit(7)\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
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
    let mut crash = bnode(
        "crash",
        "crash",
        Some(spec),
        vec![exec_binding("c-in", 0, false)],
        vec![exec_binding("c-out", 0, false)],
        vec![data_binding("c-x", "x", 0, "int")],
        vec![data_binding("c-result", "result", 0, "int")],
        false,
    );
    crash.invocation = Invocation::Persistent;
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
        vec![start, crash, ret],
        vec![
            bwire("w-start", PinKind::Exec, "start", 0, "crash", 0),
            bwire("w-out", PinKind::Exec, "crash", 0, "ret", 0),
            bwire("w-x", PinKind::Data, "start", 0, "crash", 0),
            bwire("w-result", PinKind::Data, "crash", 0, "ret", 0),
        ],
    );
    let error = run_graph(
        &graph,
        &[CanonicalValue::Int(1)],
        RunOptions::new().with_timeout(Duration::from_secs(5)),
    )
    .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Protocol);
    assert_eq!(structured.code, "session.worker_exited");
}

#[test]
fn persistent_trigger_after_closed_session_routes_session_closed() {
    init_test_cache();
    let tmp = TempDir::new();
    let mut spec = persistent_python(
        &tmp,
        "once",
        "def once(inbox, x):\n    return x + 1\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
    );
    spec.error = Some(PinSpec::new("error", "Error"));
    let handler = python_spec(
        tmp.path(),
        "on_error",
        "def on_error(error):\n    return error['code']\n",
        vec![PinSpec::new("error", "Error")],
        vec![PinSpec::new("result", "string")],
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
    let mut once = bnode(
        "once",
        "once",
        Some(spec),
        vec![exec_binding("o-in", 0, false)],
        vec![
            exec_binding("o-out", 0, false),
            exec_binding("o-err", 1, true),
        ],
        vec![data_binding("o-x", "x", 0, "int")],
        vec![
            data_binding("o-result", "result", 0, "int"),
            DataPinBinding {
                pin_id: "o-error".to_string(),
                name: "error".to_string(),
                ordinal: 1,
                type_name: "Error".to_string(),
                is_error: true,
                has_default: false,
                default: None,
                is_callable_ref: false,
                value_class: None,
            },
        ],
        false,
    );
    once.invocation = Invocation::Persistent;
    let handler_node = bnode(
        "handle",
        "on_error",
        Some(handler),
        vec![exec_binding("h-in", 0, false)],
        vec![exec_binding("h-out", 0, false)],
        vec![data_binding("h-error", "error", 0, "Error")],
        vec![data_binding("h-result", "result", 0, "string")],
        false,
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
        vec![start, once, handler_node, ret],
        vec![
            bwire("w-so", PinKind::Exec, "start", 0, "once", 0),
            // Self-loop retriggers the same node instance after closure.
            bwire("w-loop", PinKind::Exec, "once", 0, "once", 0),
            bwire("w-he", PinKind::Exec, "once", 1, "handle", 0),
            bwire("w-hd", PinKind::Data, "once", 1, "handle", 0),
            bwire("w-hr", PinKind::Exec, "handle", 0, "ret", 0),
            bwire("w-rd", PinKind::Data, "handle", 0, "ret", 0),
            bwire("w-sx", PinKind::Data, "start", 0, "once", 0),
        ],
    );
    let result = run_graph(
        &graph,
        &[CanonicalValue::Int(5)],
        RunOptions::new().with_timeout(Duration::from_secs(5)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!("session.closed")]);
}

#[test]
fn persistent_scope_teardown_return_kills_worker_process() {
    init_test_cache();
    let tmp = TempDir::new();
    let pid_file = tmp.path().join("worker-pid");
    let source = format!(
        r#"import os, time

def sleeper(inbox, x):
    with open({pid:?}, 'w') as _f:
        _f.write(str(os.getpid()))
    while True:
        time.sleep(0.05)
"#,
        pid = pid_file.to_string_lossy(),
    );
    let spec = persistent_python(
        &tmp,
        "sleeper",
        &source,
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
    );
    let delay = python_spec(
        tmp.path(),
        "delay",
        "import time\ndef delay():\n    time.sleep(0.25)\n    return 42\n",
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
        vec![data_binding("s-x", "x", 0, "int")],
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
    let mut sleeper = bnode(
        "sleeper",
        "sleeper",
        Some(spec),
        vec![exec_binding("sl-in", 0, false)],
        vec![exec_binding("sl-out", 0, false)],
        vec![data_binding("sl-x", "x", 0, "int")],
        vec![data_binding("sl-result", "result", 0, "int")],
        false,
    );
    sleeper.invocation = Invocation::Persistent;
    let delay_node = bnode(
        "delay",
        "delay",
        Some(delay),
        vec![exec_binding("d-in", 0, false)],
        vec![exec_binding("d-out", 0, false)],
        vec![],
        vec![data_binding("d-result", "result", 0, "int")],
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
        vec![start, fork, sleeper, delay_node, ret],
        vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fork", 0),
            bwire("w-f0", PinKind::Exec, "fork", 0, "sleeper", 0),
            bwire("w-f1", PinKind::Exec, "fork", 1, "delay", 0),
            bwire("w-x", PinKind::Data, "start", 0, "sleeper", 0),
            bwire("w-dr", PinKind::Exec, "delay", 0, "ret", 0),
            bwire("w-dv", PinKind::Data, "delay", 0, "ret", 0),
        ],
    );
    let result = run_graph(
        &graph,
        &[CanonicalValue::Int(1)],
        RunOptions::new().with_timeout(Duration::from_secs(5)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(42)]);
    let pid_text = fs::read_to_string(&pid_file).expect("worker body should have started");
    let pid: u32 = pid_text.trim().parse().unwrap();
    let proc_path = PathBuf::from(format!("/proc/{pid}"));
    let mut gone = !proc_path.exists();
    for _ in 0..50 {
        if gone {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        gone = !proc_path.exists();
    }
    assert!(gone, "persistent worker process {pid} was not killed on scope teardown");
}

#[test]
fn persistent_timeout_while_parked_kills_session_worker() {
    init_test_cache();
    let tmp = TempDir::new();
    let pid_file = tmp.path().join("timeout-worker-pid");
    let source = format!(
        r#"import os
with open({pid:?}, 'w') as _f:
    _f.write(str(os.getpid()))

def waiter(inbox, x):
    while True:
        inbox.recv()
"#,
        pid = pid_file.to_string_lossy(),
    );
    let spec = persistent_python(
        &tmp,
        "waiter",
        &source,
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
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
    let mut waiter = bnode(
        "waiter",
        "waiter",
        Some(spec),
        vec![exec_binding("w-in", 0, false)],
        vec![exec_binding("w-out", 0, false)],
        vec![data_binding("w-x", "x", 0, "int")],
        vec![data_binding("w-result", "result", 0, "int")],
        false,
    );
    waiter.invocation = Invocation::Persistent;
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
        vec![start, waiter, ret],
        vec![
            bwire("w-start", PinKind::Exec, "start", 0, "waiter", 0),
            bwire("w-out", PinKind::Exec, "waiter", 0, "ret", 0),
            bwire("w-x", PinKind::Data, "start", 0, "waiter", 0),
            bwire("w-result", PinKind::Data, "waiter", 0, "ret", 0),
        ],
    );
    let error = run_graph(
        &graph,
        &[CanonicalValue::Int(1)],
        RunOptions::new().with_timeout(Duration::from_millis(1000)),
    )
    .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Timeout);
    assert_eq!(structured.code, "timeout");
    let pid_text = fs::read_to_string(&pid_file).expect("worker should have started");
    let pid: u32 = pid_text.trim().parse().unwrap();
    let proc_path = PathBuf::from(format!("/proc/{pid}"));
    let mut gone = !proc_path.exists();
    for _ in 0..50 {
        if gone {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        gone = !proc_path.exists();
    }
    assert!(gone, "persistent worker process {pid} was not killed on timeout");
}

#[test]
fn persistent_external_cancel_while_parked_kills_session_worker() {
    init_test_cache();
    let tmp = TempDir::new();
    let pid_file = tmp.path().join("cancel-worker-pid");
    let source = format!(
        r#"import os
with open({pid:?}, 'w') as _f:
    _f.write(str(os.getpid()))

def waiter(inbox, x):
    while True:
        inbox.recv()
"#,
        pid = pid_file.to_string_lossy(),
    );
    let spec = persistent_python(
        &tmp,
        "waiter",
        &source,
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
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
    let mut waiter = bnode(
        "waiter",
        "waiter",
        Some(spec),
        vec![exec_binding("w-in", 0, false)],
        vec![exec_binding("w-out", 0, false)],
        vec![data_binding("w-x", "x", 0, "int")],
        vec![data_binding("w-result", "result", 0, "int")],
        false,
    );
    waiter.invocation = Invocation::Persistent;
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
        vec![start, waiter, ret],
        vec![
            bwire("w-start", PinKind::Exec, "start", 0, "waiter", 0),
            bwire("w-out", PinKind::Exec, "waiter", 0, "ret", 0),
            bwire("w-x", PinKind::Data, "start", 0, "waiter", 0),
            bwire("w-result", PinKind::Data, "waiter", 0, "ret", 0),
        ],
    );
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cancel_flag = cancel.clone();
    let handle = std::thread::spawn(move || {
        run_graph(
            &graph,
            &[CanonicalValue::Int(1)],
            RunOptions::new()
                .with_timeout(Duration::from_secs(5))
                .with_cancel(cancel_flag),
        )
    });
    let mut started = false;
    for _ in 0..200 {
        if pid_file.exists() {
            started = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(started, "persistent worker should start before cancel");
    cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    let error = handle.join().unwrap().unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Cancelled);
    assert_eq!(structured.code, "cancelled");
    let pid: u32 = fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
    let proc_path = PathBuf::from(format!("/proc/{pid}"));
    let mut gone = !proc_path.exists();
    for _ in 0..50 {
        if gone {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        gone = !proc_path.exists();
    }
    assert!(gone, "persistent worker process {pid} was not killed on cancel");
}

#[test]
fn persistent_setup_and_output_boundary_errors_are_structured() {
    init_test_cache();
    let tmp = TempDir::new();

    // Script load failure -> setup error.
    let setup_spec = persistent_python(
        &tmp,
        "bad_setup",
        "raise ValueError('load boom')\n",
        vec![],
        vec![PinSpec::new("result", "int")],
    );
    let make_graph = |spec: NodeSpec| -> BoundGraph {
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
        let mut node = bnode(
            "node",
            &spec.name.clone(),
            Some(spec),
            vec![exec_binding("n-in", 0, false)],
            vec![exec_binding("n-out", 0, false)],
            vec![],
            vec![data_binding("n-result", "result", 0, "int")],
            false,
        );
        node.invocation = Invocation::Persistent;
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
        input_graph(
            vec![start, node, ret],
            vec![
                bwire("w-start", PinKind::Exec, "start", 0, "node", 0),
                bwire("w-out", PinKind::Exec, "node", 0, "ret", 0),
                bwire("w-result", PinKind::Data, "node", 0, "ret", 0),
            ],
        )
    };
    let error = run_graph(
        &make_graph(setup_spec),
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(5)),
    )
    .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Setup);
    assert!(structured.message.contains("load boom"), "{}", structured.message);

    // Body returns a value that fails output contract validation -> boundary.
    let bad_output = persistent_python(
        &tmp,
        "bad_output",
        "def bad_output(inbox):\n    return 'not an int'\n",
        vec![],
        vec![PinSpec::new("result", "int")],
    );
    let error = run_graph(
        &make_graph(bad_output),
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(5)),
    )
    .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Boundary);
    assert_eq!(structured.code, "output.type_mismatch");
}

#[test]
fn persistent_nested_graph_activations_have_independent_sessions() {
    init_test_cache();
    let tmp = TempDir::new();
    let marker = tmp.path().join("nested-marker");
    let source = format!(
        r#"with open({marker:?}, 'a') as _f:
    _f.write('load\n')
state = 0
def counter(inbox, x):
    global state
    state += x
    return state
"#,
        marker = marker.to_string_lossy(),
    );
    let counter = persistent_python(
        &tmp,
        "counter",
        &source,
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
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
    let mut inner_counter = bnode(
        "inner-counter",
        "counter",
        Some(counter),
        vec![exec_binding("ic-in", 0, false)],
        vec![exec_binding("ic-out", 0, false)],
        vec![data_binding("ic-x", "x", 0, "int")],
        vec![data_binding("ic-result", "result", 0, "int")],
        false,
    );
    inner_counter.invocation = Invocation::Persistent;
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
        vec![inner_start, inner_counter, inner_ret],
        vec![
            bwire("w-is", PinKind::Exec, "inner-start", 0, "inner-counter", 0),
            bwire("w-io", PinKind::Exec, "inner-counter", 0, "inner-ret", 0),
            bwire("w-ix", PinKind::Data, "inner-start", 0, "inner-counter", 0),
            bwire("w-ir", PinKind::Data, "inner-counter", 0, "inner-ret", 0),
        ],
    ));
    let graph_spec = NodeSpec {
        name: "wrapper".to_string(),
        language: None,
        language_version: None,
        script: None,
        exec: ExecSpec { inputs: 1, outputs: 1 },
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
        invocation: Invocation::Stateless,
        type_constraints: Default::default(),
        types: sabre_nominal_registry(),
    };
    let outer_start = bnode(
        "outer-start",
        "start",
        None,
        vec![],
        vec![exec_binding("os-exec", 0, false)],
        vec![],
        vec![
            data_binding("os-a", "a", 0, "int"),
            data_binding("os-b", "b", 1, "int"),
        ],
        true,
    );
    let sequence = bnode(
        "sequence",
        "sequence",
        None,
        vec![exec_binding("seq-in", 0, false)],
        vec![
            exec_binding("seq-out-0", 0, false),
            exec_binding("seq-out-1", 1, false),
        ],
        vec![],
        vec![],
        false,
    );
    let mut wrapper1 = bnode(
        "wrapper1",
        "wrapper",
        Some(graph_spec.clone()),
        vec![exec_binding("w1-in", 0, false)],
        vec![exec_binding("w1-out", 0, false)],
        vec![data_binding("w1-x", "x", 0, "int")],
        vec![data_binding("w1-result", "result", 0, "int")],
        false,
    );
    wrapper1.subgraph = Some(inner.clone());
    let mut wrapper2 = bnode(
        "wrapper2",
        "wrapper",
        Some(graph_spec),
        vec![exec_binding("w2-in", 0, false)],
        vec![exec_binding("w2-out", 0, false)],
        vec![data_binding("w2-x", "x", 0, "int")],
        vec![data_binding("w2-result", "result", 0, "int")],
        false,
    );
    wrapper2.subgraph = Some(inner);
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
        vec![
            outer_start,
            sequence,
            wrapper1,
            wrapper2,
            outer_ret,
        ],
        vec![
            bwire("w-os", PinKind::Exec, "outer-start", 0, "sequence", 0),
            bwire("w-s1", PinKind::Exec, "sequence", 0, "wrapper1", 0),
            bwire("w-s2", PinKind::Exec, "sequence", 1, "wrapper2", 0),
            bwire("w-w2r", PinKind::Exec, "wrapper2", 0, "outer-ret", 0),
            bwire("w-oa", PinKind::Data, "outer-start", 0, "wrapper1", 0),
            bwire("w-ob", PinKind::Data, "outer-start", 1, "wrapper2", 0),
            bwire("w-w2d", PinKind::Data, "wrapper2", 0, "outer-ret", 0),
        ],
    );
    let result = run_graph(
        &outer,
        &[CanonicalValue::Int(10), CanonicalValue::Int(20)],
        RunOptions::new().with_timeout(Duration::from_secs(5)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(20)]);
    let marker_text = fs::read_to_string(&marker).unwrap();
    assert_eq!(marker_text.lines().count(), 2);
}

fn sabre_nominal_registry() -> saber_compiler::catalog::NominalRegistry {
    saber_compiler::catalog::NominalRegistry::new()
}

#[test]
fn persistent_scheduler_parks_while_live_session_awaits_delayed_trigger() {
    init_test_cache();
    let tmp = TempDir::new();
    let spec = persistent_python(
        &tmp,
        "park",
        "def park(inbox, x):\n    msg = inbox.recv()\n    msg.reply(x)\n    return x + 2\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
    );
    let delay = python_spec(
        tmp.path(),
        "delay",
        "import time\ndef delay():\n    time.sleep(0.2)\n    return None\n",
        vec![],
        vec![],
        1,
        1,
    );
    let is_owner = python_spec(
        tmp.path(),
        "is_owner",
        "def is_owner(value):\n    return value == 7\n",
        vec![PinSpec::new("value", "int")],
        vec![PinSpec::new("result", "bool")],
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
    let delay_node = bnode(
        "delay",
        "delay",
        Some(delay),
        vec![exec_binding("d-in", 0, false)],
        vec![exec_binding("d-out", 0, false)],
        vec![],
        vec![],
        false,
    );
    let mut park = bnode(
        "park",
        "park",
        Some(spec),
        vec![exec_binding("p-in", 0, false)],
        vec![exec_binding("p-out", 0, false)],
        vec![data_binding("p-x", "x", 0, "int")],
        vec![data_binding("p-result", "result", 0, "int")],
        false,
    );
    park.invocation = Invocation::Persistent;
    let owner_branch = bnode(
        "owner-branch",
        "branch",
        None,
        vec![exec_binding("ob-in", 0, false)],
        vec![
            exec_binding("ob-true", 0, false),
            exec_binding("ob-false", 1, false),
        ],
        vec![data_binding("ob-condition", "condition", 0, "bool")],
        vec![],
        false,
    );
    let is_owner_node = pure_node(
        "is-owner",
        "is_owner",
        is_owner,
        vec![data_binding("io-value", "value", 0, "int")],
        vec![data_binding("io-result", "result", 0, "bool")],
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
        vec![
            start,
            fork,
            delay_node,
            park,
            owner_branch,
            is_owner_node,
            ret,
        ],
        vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fork", 0),
            bwire("w-f0", PinKind::Exec, "fork", 0, "park", 0),
            bwire("w-f1", PinKind::Exec, "fork", 1, "delay", 0),
            bwire("w-dp", PinKind::Exec, "delay", 0, "park", 0),
            bwire("w-x", PinKind::Data, "start", 0, "park", 0),
            bwire("w-pb", PinKind::Exec, "park", 0, "owner-branch", 0),
            bwire("w-pd", PinKind::Data, "park", 0, "is-owner", 0),
            bwire("w-cb", PinKind::Data, "is-owner", 0, "owner-branch", 0),
            bwire("w-br", PinKind::Exec, "owner-branch", 0, "ret", 0),
            bwire("w-rd", PinKind::Data, "park", 0, "ret", 0),
        ],
    );
    let result = run_graph(
        &graph,
        &[CanonicalValue::Int(5)],
        RunOptions::new().with_timeout(Duration::from_secs(5)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(7)]);
}

#[test]
fn persistent_python_inbox_try_recv_and_set_wakeup() {
    init_test_cache();
    let tmp = TempDir::new();
    let source = "\
import threading

def server(inbox, op, value):
    event = threading.Event()
    inbox.set_wakeup(event.set)
    received = 0
    while True:
        msg = inbox.try_recv()
        if msg is None:
            event.wait(2.0)
            event.clear()
            continue
        if msg.op != 'msg':
            msg.fail('unexpected op')
            continue
        received += 1
        if msg.inputs['value'] == 3:
            msg.reply(0)
            return -1
        msg.reply(received)
";
    let server = persistent_python(
        &tmp,
        "server",
        source,
        vec![
            PinSpec::new("op", "string"),
            PinSpec::new("value", "int"),
        ],
        vec![PinSpec::new("result", "int")],
    );
    let graph = multi_message_graph(&tmp, server, 2, None);
    let result = run_graph(&graph, &[], RunOptions::new().with_timeout(Duration::from_secs(5)))
        .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(-1)]);
    assert_eq!(
        server_records(&result),
        vec![
            vec![serde_json::json!(1)],
            vec![serde_json::json!(2)],
            vec![serde_json::json!(0)],
            vec![serde_json::json!(-1)],
        ]
    );
}

#[test]
fn persistent_rust_node_returns_structured_setup_error() {
    init_test_cache();
    let tmp = TempDir::new();
    let script = tmp.path().join("rust_persistent.rs");
    fs::write(&script, "pub fn rust_persistent(x: i64) -> i64 { x }\n").unwrap();
    let mut spec = python_spec(
        tmp.path(),
        "rust_persistent",
        "unused",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    spec.language = Some("rust".to_string());
    spec.script = Some(script);
    spec.invocation = Invocation::Persistent;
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
    let mut node = bnode(
        "rust-persistent",
        "rust_persistent",
        Some(spec),
        vec![exec_binding("rp-in", 0, false)],
        vec![exec_binding("rp-out", 0, false)],
        vec![data_binding("rp-x", "x", 0, "int")],
        vec![data_binding("rp-result", "result", 0, "int")],
        false,
    );
    node.invocation = Invocation::Persistent;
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
        vec![start, node, ret],
        vec![
            bwire("w-start", PinKind::Exec, "start", 0, "rust-persistent", 0),
            bwire("w-out", PinKind::Exec, "rust-persistent", 0, "ret", 0),
            bwire("w-x", PinKind::Data, "start", 0, "rust-persistent", 0),
            bwire("w-result", PinKind::Data, "rust-persistent", 0, "ret", 0),
        ],
    );
    let error = run_graph(
        &graph,
        &[CanonicalValue::Int(3)],
        RunOptions::new().with_timeout(Duration::from_secs(5)),
    )
    .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Setup);
    assert_eq!(structured.code, "persistent.rust_unsupported");
    assert!(
        structured.message.contains("persistent invocation is not supported for Rust"),
        "{}",
        structured.message
    );
}

#[test]
fn persistent_graph_node_returns_structured_unsupported_error() {
    init_test_cache();
    let tmp = TempDir::new();
    let inner_start = bnode(
        "inner-start",
        "start",
        None,
        vec![],
        vec![exec_binding("is-exec", 0, false)],
        vec![],
        vec![],
        true,
    );
    let inner_ret = bnode(
        "inner-ret",
        "return",
        None,
        vec![exec_binding("ir-in", 0, false)],
        vec![],
        vec![],
        vec![],
        false,
    );
    let inner = Arc::new(input_graph(
        vec![inner_start, inner_ret],
        vec![bwire("w-is", PinKind::Exec, "inner-start", 0, "inner-ret", 0)],
    ));
    let graph_spec = NodeSpec {
        name: "graph_persistent".to_string(),
        language: None,
        language_version: None,
        script: None,
        exec: ExecSpec { inputs: 1, outputs: 1 },
        inputs: vec![],
        outputs: vec![],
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
        invocation: Invocation::Persistent,
        type_constraints: Default::default(),
        types: sabre_nominal_registry(),
    };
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
    let mut graph_node = bnode(
        "graph-node",
        "graph_persistent",
        Some(graph_spec),
        vec![exec_binding("g-in", 0, false)],
        vec![exec_binding("g-out", 0, false)],
        vec![],
        vec![],
        false,
    );
    graph_node.subgraph = Some(inner);
    graph_node.invocation = Invocation::Persistent;
    let graph = input_graph(
        vec![start, graph_node],
        vec![bwire("w-sg", PinKind::Exec, "start", 0, "graph-node", 0)],
    );
    let error = run_graph(&graph, &[], RunOptions::new().with_timeout(Duration::from_secs(5)))
        .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Setup);
    assert_eq!(structured.code, "invocation.unsupported");
    assert!(
        structured.message.contains("persistent invocation is not supported for graph node"),
        "{}",
        structured.message
    );
}
