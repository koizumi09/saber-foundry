use super::*;
use saber_runtime::ErrorCategory;

fn queue_var(name: &str, element: &str, capacity: i64, language: Option<&str>) -> GraphVariable {
    GraphVariable {
        id: format!("v-{name}"),
        name: name.to_string(),
        r#type: format!("queue<{element}>"),
        capacity,
        kind: "queue".to_string(),
        on_full: "error".to_string(),
        language: language.map(str::to_string),
        declared_type: None,
        initial_value: None,
        element_type: Some(element.to_string()),
        element_spec: None,
    }
}

fn group_pin(name: &str, type_name: &str, group: usize, exec_name: Option<&str>) -> PinSpec {
    let mut pin = PinSpec::new(name, type_name);
    if let Some(exec_name) = exec_name {
        pin.emits_on = Some(exec_name.to_string());
        pin.emits_on_ordinal = Some(group);
    }
    pin
}

#[allow(clippy::too_many_arguments)]
fn event_python_spec(
    tmp: &TempDir,
    name: &str,
    source: &str,
    inputs: Vec<PinSpec>,
    outputs: Vec<PinSpec>,
    exec_in: usize,
    exec_out: usize,
    exec_in_names: &[&str],
    exec_out_names: &[&str],
    error: Option<PinSpec>,
) -> NodeSpec {
    let mut spec = python_spec(tmp.path(), name, source, inputs, outputs, exec_in, exec_out);
    spec.exec_in_names = exec_in_names.iter().map(|s| s.to_string()).collect();
    spec.exec_out_names = exec_out_names.iter().map(|s| s.to_string()).collect();
    spec.error = error;
    spec
}

fn event_rust_spec(
    tmp: &TempDir,
    name: &str,
    source: &str,
    inputs: Vec<PinSpec>,
    outputs: Vec<PinSpec>,
    exec_in: usize,
    exec_out: usize,
) -> NodeSpec {
    let script = tmp.path().join(format!("{name}.rs"));
    fs::write(&script, source).unwrap();
    let mut spec = python_spec(
        tmp.path(),
        name,
        "unused",
        inputs,
        outputs,
        exec_in,
        exec_out,
    );
    spec.language = Some("rust".to_string());
    spec.script = Some(script);
    spec
}

fn event_node(id: &str, spec: &NodeSpec) -> BoundNode {
    let mut exec_outputs: Vec<ExecPinBinding> = (0..spec.exec.outputs)
        .map(|ordinal| exec_binding(&format!("{id}-out-{ordinal}"), ordinal, false))
        .collect();
    let mut data_outputs: Vec<DataPinBinding> = spec
        .outputs
        .iter()
        .enumerate()
        .map(|(ordinal, pin)| DataPinBinding {
            pin_id: format!("{id}-{}-out", pin.name),
            name: pin.name.clone(),
            ordinal,
            type_name: pin.type_name.clone(),
            is_error: false,
            has_default: false,
            default: None,
            value_class: None,
            emits_on: pin.emits_on.clone(),
            output_group: pin.output_group(),
        })
        .collect();
    if spec.error.is_some() {
        let ordinal = spec.exec.outputs;
        exec_outputs.push(exec_binding(&format!("{id}-err-out"), ordinal, true));
        data_outputs.push(DataPinBinding {
            pin_id: format!("{id}-error-out"),
            name: "error".to_string(),
            ordinal: data_outputs.len(),
            type_name: "Error".to_string(),
            is_error: true,
            has_default: false,
            default: None,
            value_class: None,
            emits_on: None,
            output_group: 0,
        });
    }
    bnode(
        id,
        &spec.name,
        Some(spec.clone()),
        (0..spec.exec.inputs)
            .map(|ordinal| exec_binding(&format!("{id}-in-{ordinal}"), ordinal, false))
            .collect(),
        exec_outputs,
        spec.inputs
            .iter()
            .enumerate()
            .map(|(ordinal, pin)| {
                data_binding(
                    &format!("{id}-{}-in", pin.name),
                    &pin.name,
                    ordinal,
                    &pin.type_name,
                )
            })
            .collect(),
        data_outputs,
        false,
    )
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

fn start_node() -> BoundNode {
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
fn python_event_component_drains_queues_wakes_live_worker_and_emits_groups() {
    init_test_cache();
    let tmp = TempDir::new();
    let log = tmp.path().join("worker-log");
    let log_repr = serde_json::to_string(log.to_str().unwrap()).unwrap();
    let source = format!(
        r#"import os
LOG = {log_repr}
with open(LOG, "a") as _f:
    _f.write(str(os.getpid()) + "\n")

def worker(ctx):
    total = 0
    while True:
        cmd = ctx.recv()
        if cmd is None:
            break
        batch = cmd.queue("commands")
        for item in batch.items:
            total += item
            ctx.emit("seen", total)
        if batch.closed:
            return total
    return total
"#
    );
    let spec = event_python_spec(
        &tmp,
        "worker",
        &source,
        vec![PinSpec::new("commands", "queue<Value>")],
        vec![
            group_pin("done", "int", 0, None),
            group_pin("value", "int", 1, Some("seen")),
        ],
        2,
        2,
        &["start", "wake"],
        &["end", "seen"],
        None,
    );
    let worker = event_node("worker", &spec);
    let start = start_node();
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
    let sequence = bnode(
        "seq",
        "sequence",
        None,
        vec![exec_binding("seq-in", 0, false)],
        (0..5)
            .map(|ordinal| exec_binding(&format!("seq-out-{ordinal}"), ordinal, false))
            .collect(),
        vec![],
        vec![],
        false,
    );
    let join = bnode(
        "join",
        "join",
        None,
        vec![
            exec_binding("join-in-0", 0, false),
            exec_binding("join-in-1", 1, false),
        ],
        vec![exec_binding("join-out", 0, false)],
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
        vec![
            data_binding("ret-done", "done", 0, "int"),
            data_binding("ret-value", "value", 1, "int"),
        ],
        vec![],
        false,
    );
    let var = queue_var_node("var", "queue<Value>");
    let lit1 = literal_node("lit1", "1", "Value");
    let lit2 = literal_node("lit2", "2", "Value");
    let add1 = add_node("add1");
    let add2 = add_node("add2");
    let close = close_node("close");
    let graph = BoundGraph {
        nodes: vec![
            start, fork, var, lit1, lit2, add1, add2, close, sequence, worker, join, ret,
        ],
        wires: vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fork", 0),
            bwire("w-fw", PinKind::Exec, "fork", 0, "worker", 0),
            bwire("w-fs", PinKind::Exec, "fork", 1, "seq", 0),
            bwire("w-s1", PinKind::Exec, "seq", 0, "add1", 0),
            bwire("w-s2", PinKind::Exec, "seq", 1, "add2", 0),
            bwire("w-s3", PinKind::Exec, "seq", 2, "close", 0),
            bwire("w-sw", PinKind::Exec, "seq", 3, "worker", 1),
            bwire("w-sj", PinKind::Exec, "seq", 4, "join", 1),
            bwire("w-wj", PinKind::Exec, "worker", 0, "join", 0),
            bwire("w-jr", PinKind::Exec, "join", 0, "ret", 0),
            bwire("w-v1", PinKind::Data, "var", 0, "add1", 0),
            bwire("w-v2", PinKind::Data, "var", 0, "add2", 0),
            bwire("w-vc", PinKind::Data, "var", 0, "close", 0),
            bwire("w-vw", PinKind::Data, "var", 0, "worker", 0),
            bwire("w-l1", PinKind::Data, "lit1", 0, "add1", 1),
            bwire("w-l2", PinKind::Data, "lit2", 0, "add2", 1),
            bwire("w-done", PinKind::Data, "worker", 0, "ret", 0),
            bwire("w-value", PinKind::Data, "worker", 1, "ret", 1),
        ],
        variables: vec![queue_var("jobs", "Value", 8, Some("python"))],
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
        RunOptions::new()
            .with_timeout(Duration::from_secs(10))
            .with_trace(callback),
    )
    .unwrap();
    assert_eq!(
        result.outputs,
        vec![serde_json::json!(3), serde_json::json!(3)]
    );
    let log_lines = fs::read_to_string(&log).unwrap();
    assert_eq!(
        log_lines.lines().count(),
        1,
        "later exec-in spawned a second worker: {log_lines:?}"
    );
    let events = events.lock().unwrap();
    let emitted: Vec<&ExecutionTraceEvent> = events
        .iter()
        .filter(|event| event.kind == "event_emitted")
        .collect();
    assert_eq!(emitted.len(), 2, "{emitted:?}");
    assert_eq!(emitted[0].outputs, vec![serde_json::json!(1)]);
    assert_eq!(emitted[1].outputs, vec![serde_json::json!(3)]);
    assert_eq!(emitted[0].details["execOut"], "seen");
}

#[test]
fn python_event_component_error_pin_routes_complete_failure() {
    init_test_cache();
    let tmp = TempDir::new();
    let source = "def boom(ctx):\n    cmd = ctx.recv()\n    raise ValueError('bad item')\n";
    let spec = event_python_spec(
        &tmp,
        "boom",
        source,
        vec![],
        vec![group_pin("done", "int", 0, Some("end"))],
        1,
        1,
        &["start"],
        &["end"],
        Some(PinSpec::new("error", "Error")),
    );
    let component = event_node("boom", &spec);
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("ret-in", 0, false)],
        vec![],
        vec![data_binding("ret-error", "result", 0, "Value")],
        vec![],
        false,
    );
    let graph = BoundGraph {
        nodes: vec![start_node(), component, ret],
        wires: vec![
            bwire("w-sc", PinKind::Exec, "start", 0, "boom", 0),
            bwire("w-er", PinKind::Exec, "boom", 1, "ret", 0),
            bwire("w-err", PinKind::Data, "boom", 1, "ret", 0),
        ],
        variables: Vec::new(),
        local_signals: Vec::new(),
    };
    let result = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(10)),
    )
    .unwrap();
    let error = &result.outputs[0];
    assert_eq!(error["category"], "invocation");
    assert_eq!(error["code"], "node.exception");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("ValueError: bad item"),
        "{}",
        error["message"]
    );
    assert_eq!(error["blame"]["node"], "boom");
}

#[test]
fn python_event_component_failure_without_error_pin_fails_activation() {
    init_test_cache();
    let tmp = TempDir::new();
    let source = "def boom(ctx):\n    ctx.recv()\n    raise RuntimeError('explode')\n";
    let spec = event_python_spec(
        &tmp,
        "boom",
        source,
        vec![],
        vec![group_pin("done", "int", 0, Some("end"))],
        1,
        1,
        &["start"],
        &["end"],
        None,
    );
    let component = event_node("boom", &spec);
    let graph = BoundGraph {
        nodes: vec![start_node(), component],
        wires: vec![bwire("w-sc", PinKind::Exec, "start", 0, "boom", 0)],
        variables: Vec::new(),
        local_signals: Vec::new(),
    };
    let error = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(10)),
    )
    .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Invocation);
    assert_eq!(structured.code, "node.exception");
    assert!(
        structured.message.contains("RuntimeError: explode"),
        "{}",
        structured.message
    );
}

#[test]
fn python_event_component_output_missing_blames_source_pin() {
    init_test_cache();
    let tmp = TempDir::new();
    let source = "def emitter(ctx):\n    cmd = ctx.recv()\n    ctx.emit('seen', 5)\n    while ctx.recv() is not None:\n        pass\n    return 0\n";
    let spec = event_python_spec(
        &tmp,
        "emitter",
        source,
        vec![],
        vec![
            group_pin("done", "int", 0, None),
            group_pin("value", "int", 1, Some("seen")),
        ],
        1,
        2,
        &["start"],
        &["end", "seen"],
        None,
    );
    let component = event_node("emitter", &spec);
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("ret-in", 0, false)],
        vec![],
        vec![data_binding("ret-done", "done", 0, "int")],
        vec![],
        false,
    );
    let graph = BoundGraph {
        nodes: vec![start_node(), component, ret],
        wires: vec![
            bwire("w-sc", PinKind::Exec, "start", 0, "emitter", 0),
            bwire("w-seen", PinKind::Exec, "emitter", 1, "ret", 0),
            bwire("w-done", PinKind::Data, "emitter", 0, "ret", 0),
        ],
        variables: Vec::new(),
        local_signals: Vec::new(),
    };
    let error = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(10)),
    )
    .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Boundary);
    assert_eq!(structured.code, "output.missing");
    let blame = structured.blame.expect("blame");
    assert_eq!(blame.node, "emitter");
    assert_eq!(blame.pin.as_deref(), Some("done"));
}

#[test]
fn live_event_component_counts_as_wakeup_source_until_timeout() {
    init_test_cache();
    let tmp = TempDir::new();
    let source =
        "def waiter(ctx):\n    while ctx.recv() is not None:\n        pass\n    return 0\n";
    let spec = event_python_spec(
        &tmp,
        "waiter",
        source,
        vec![PinSpec::new("commands", "queue<Value>")],
        vec![PinSpec::new("done", "int")],
        1,
        1,
        &["start"],
        &["end"],
        None,
    );
    let component = event_node("waiter", &spec);
    let var = queue_var_node("var", "queue<Value>");
    let graph = BoundGraph {
        nodes: vec![start_node(), var, component],
        wires: vec![
            bwire("w-sc", PinKind::Exec, "start", 0, "waiter", 0),
            bwire("w-vq", PinKind::Data, "var", 0, "waiter", 0),
        ],
        variables: vec![queue_var("jobs", "Value", 4, Some("python"))],
        local_signals: Vec::new(),
    };
    let error = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_millis(250)),
    )
    .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Timeout);
    assert!(
        structured.message.contains("timed out"),
        "unexpected error: {}",
        structured.message
    );
}

#[test]
fn returning_sibling_cancels_and_tears_down_live_component_worker() {
    init_test_cache();
    let tmp = TempDir::new();
    let pid_file = tmp.path().join("component-pid");
    let pid_repr = serde_json::to_string(pid_file.to_str().unwrap()).unwrap();
    let source = format!(
        r#"import os
def waiter(ctx):
    with open({pid_repr}, "w") as f:
        f.write(str(os.getpid()))
    while ctx.recv() is not None:
        pass
    return 0
"#
    );
    let spec = event_python_spec(
        &tmp,
        "waiter",
        &source,
        vec![],
        vec![group_pin("done", "int", 0, Some("end"))],
        1,
        1,
        &["start"],
        &["end"],
        None,
    );
    let component = event_node("waiter", &spec);
    let finish_spec = python_spec(
        tmp.path(),
        "finish",
        "import time\ndef finish():\n    time.sleep(0.25)\n    return 7\n",
        vec![],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let finish = bnode(
        "finish",
        "finish",
        Some(finish_spec),
        vec![exec_binding("finish-in", 0, false)],
        vec![exec_binding("finish-out", 0, false)],
        vec![],
        vec![data_binding("finish-result", "result", 0, "int")],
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
    let graph = BoundGraph {
        nodes: vec![start_node(), fork, component, finish, ret],
        wires: vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fork", 0),
            bwire("w-fc", PinKind::Exec, "fork", 0, "waiter", 0),
            bwire("w-ff", PinKind::Exec, "fork", 1, "finish", 0),
            bwire("w-fr", PinKind::Exec, "finish", 0, "ret", 0),
            bwire("w-data", PinKind::Data, "finish", 0, "ret", 0),
        ],
        variables: Vec::new(),
        local_signals: Vec::new(),
    };
    let started = std::time::Instant::now();
    let result = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(10)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(7)]);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "teardown waited for blocking component body: {:?}",
        started.elapsed()
    );
    let pid: u32 = fs::read_to_string(&pid_file)
        .expect("component should have started and reported its pid")
        .trim()
        .parse()
        .unwrap();
    let proc_path = PathBuf::from(format!("/proc/{pid}"));
    let mut gone = !proc_path.exists();
    for _ in 0..100 {
        if gone {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        gone = !proc_path.exists();
    }
    assert!(gone, "component worker process {pid} was not torn down");
}

#[test]
fn rust_event_component_drains_typed_queue_and_returns_default_group() {
    init_test_cache();
    let tmp = TempDir::new();
    let source = r#"
pub fn worker(ctx: &mut ComponentContext) -> i64 {
    let mut total: i64 = 0;
    while let Some(command) = ctx.recv() {
        let items = command.typed_queue::<i64>("commands").unwrap();
        for item in items {
            total += item;
        }
        if command
            .queue("commands")
            .map(|batch| batch.closed)
            .unwrap_or(false)
        {
            return total;
        }
    }
    total
}
"#;
    let spec = event_rust_spec(
        &tmp,
        "worker",
        source,
        vec![PinSpec::new("commands", "queue<int>")],
        vec![PinSpec::new("done", "int")],
        1,
        1,
    );
    let component = event_node("worker", &spec);
    let var = queue_var_node("var", "queue<int>");
    let lit1 = literal_node("lit1", "1", "int");
    let lit2 = literal_node("lit2", "2", "int");
    let add1 = add_node("add1");
    let add2 = add_node("add2");
    let close = close_node("close");
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("ret-in", 0, false)],
        vec![],
        vec![data_binding("ret-done", "done", 0, "int")],
        vec![],
        false,
    );
    let graph = BoundGraph {
        nodes: vec![
            start_node(),
            var,
            lit1,
            lit2,
            add1,
            add2,
            close,
            component,
            ret,
        ],
        wires: vec![
            bwire("w-s1", PinKind::Exec, "start", 0, "add1", 0),
            bwire("w-12", PinKind::Exec, "add1", 0, "add2", 0),
            bwire("w-2c", PinKind::Exec, "add2", 0, "close", 0),
            bwire("w-cw", PinKind::Exec, "close", 0, "worker", 0),
            bwire("w-wr", PinKind::Exec, "worker", 0, "ret", 0),
            bwire("w-v1", PinKind::Data, "var", 0, "add1", 0),
            bwire("w-v2", PinKind::Data, "var", 0, "add2", 0),
            bwire("w-vc", PinKind::Data, "var", 0, "close", 0),
            bwire("w-vw", PinKind::Data, "var", 0, "worker", 0),
            bwire("w-l1", PinKind::Data, "lit1", 0, "add1", 1),
            bwire("w-l2", PinKind::Data, "lit2", 0, "add2", 1),
            bwire("w-done", PinKind::Data, "worker", 0, "ret", 0),
        ],
        variables: vec![queue_var("jobs", "int", 8, Some("rust"))],
        local_signals: Vec::new(),
    };
    let result = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(30)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(3)]);
}

#[test]
fn completed_event_component_starts_fresh_instance_on_later_exec_in() {
    init_test_cache();
    let tmp = TempDir::new();
    let log = tmp.path().join("fresh-log");
    let log_repr = serde_json::to_string(log.to_str().unwrap()).unwrap();
    let source = format!(
        r#"import os
LOG = {log_repr}
with open(LOG, "a") as _f:
    _f.write(str(os.getpid()) + "\n")

def once(ctx):
    ctx.recv()
    return 1
"#
    );
    let spec = event_python_spec(
        &tmp,
        "once",
        &source,
        vec![],
        vec![group_pin("done", "int", 0, Some("end"))],
        1,
        1,
        &["start"],
        &["end"],
        None,
    );
    let component = event_node("once", &spec);
    let sequence = bnode(
        "seq",
        "sequence",
        None,
        vec![exec_binding("seq-in", 0, false)],
        vec![
            exec_binding("seq-out-0", 0, false),
            exec_binding("seq-out-1", 1, false),
            exec_binding("seq-out-2", 2, false),
        ],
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
        vec![data_binding("ret-done", "done", 0, "int")],
        vec![],
        false,
    );
    let graph = BoundGraph {
        nodes: vec![start_node(), sequence, component, ret],
        wires: vec![
            bwire("w-ss", PinKind::Exec, "start", 0, "seq", 0),
            bwire("w-s1", PinKind::Exec, "seq", 0, "once", 0),
            bwire("w-s2", PinKind::Exec, "seq", 1, "once", 0),
            bwire("w-s3", PinKind::Exec, "seq", 2, "ret", 0),
            bwire("w-done", PinKind::Data, "once", 0, "ret", 0),
        ],
        variables: Vec::new(),
        local_signals: Vec::new(),
    };
    let result = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(10)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(1)]);
    let log_lines = fs::read_to_string(&log).unwrap();
    assert_eq!(
        log_lines.lines().count(),
        2,
        "expected two fresh component instances: {log_lines:?}"
    );
}

#[test]
fn malformed_event_frame_payload_is_boundary_error() {
    use std::os::unix::fs::PermissionsExt;
    init_test_cache();
    let tmp = TempDir::new();
    let worker = tmp.path().join("fake-worker.py");
    fs::write(
        &worker,
        r#"#!/usr/bin/env python3
import os, time

def varint(n):
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        if n:
            b |= 0x80
        out.append(b)
        if not n:
            return bytes(out)

def vfield(field, value):
    return varint((field << 3) | 0) + varint(value)

def bfield(field, data):
    return varint((field << 3) | 2) + varint(len(data)) + data

rfd = int(os.environ["SABER_REQUEST_FD"])
wfd = int(os.environ["SABER_RESPONSE_FD"])
header = b""
while len(header) < 4:
    chunk = os.read(rfd, 4 - len(header))
    if not chunk:
        raise SystemExit(0)
    header += chunk
length = int.from_bytes(header, "big")
remaining = length
while remaining:
    chunk = os.read(rfd, remaining)
    if not chunk:
        raise SystemExit(0)
    remaining -= len(chunk)
frame = b"".join([
    vfield(1, 6),
    vfield(2, 2),
    vfield(3, 0),
    bfield(4, b"end"),
    bfield(6, b"\xff"),
])
os.write(wfd, len(frame).to_bytes(4, "big") + frame)
time.sleep(2)
"#,
    )
    .unwrap();
    let mut permissions = fs::metadata(&worker).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&worker, permissions).unwrap();
    std::env::set_var("SABER_WORKER_FAKE", &worker);
    let script = tmp.path().join("fake.py");
    fs::write(&script, "def fake(ctx):\n    pass\n").unwrap();
    let mut spec = python_spec(
        tmp.path(),
        "fake",
        "def fake(ctx):\n    pass\n",
        vec![],
        vec![group_pin("done", "int", 0, Some("end"))],
        1,
        1,
    );
    spec.language = Some("fake".to_string());
    spec.script = Some(script);
    spec.exec_out_names = vec!["end".to_string()];
    let component = event_node("fake", &spec);
    let graph = BoundGraph {
        nodes: vec![start_node(), component],
        wires: vec![bwire("w-sc", PinKind::Exec, "start", 0, "fake", 0)],
        variables: Vec::new(),
        local_signals: Vec::new(),
    };
    let error = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(10)),
    )
    .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Boundary);
    assert_eq!(structured.code, "output.type_mismatch");
    assert_eq!(structured.blame.as_ref().unwrap().node, "fake");
}

#[test]
fn python_event_component_resolves_event_aliases_to_declared_names() {
    init_test_cache();
    let tmp = TempDir::new();
    let source = "def worker(ctx):\n    ctx.recv()\n    ctx.emit('out1', 7)\n    ctx.emit('1', 8)\n    ctx.emit(1, 9)\n    return 0\n";
    let spec = event_python_spec(
        &tmp,
        "worker",
        source,
        vec![],
        vec![
            group_pin("done", "int", 0, Some("end")),
            group_pin("value", "int", 1, Some("seen")),
        ],
        1,
        2,
        &["start"],
        &["end", "seen"],
        None,
    );
    let component = event_node("worker", &spec);
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("ret-in", 0, false)],
        vec![],
        vec![data_binding("ret-done", "done", 0, "int")],
        vec![],
        false,
    );
    let graph = BoundGraph {
        nodes: vec![start_node(), component, ret],
        wires: vec![
            bwire("w-sw", PinKind::Exec, "start", 0, "worker", 0),
            bwire("w-wr", PinKind::Exec, "worker", 0, "ret", 0),
            bwire("w-done", PinKind::Data, "worker", 0, "ret", 0),
        ],
        variables: Vec::new(),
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
        RunOptions::new()
            .with_timeout(Duration::from_secs(10))
            .with_trace(callback),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(0)]);
    let events = events.lock().unwrap();
    let emitted: Vec<&ExecutionTraceEvent> = events
        .iter()
        .filter(|event| event.kind == "event_emitted")
        .collect();
    assert_eq!(emitted.len(), 3, "{emitted:?}");
    assert_eq!(emitted[0].outputs, vec![serde_json::json!(7)]);
    assert_eq!(emitted[1].outputs, vec![serde_json::json!(8)]);
    assert_eq!(emitted[2].outputs, vec![serde_json::json!(9)]);
    assert!(emitted
        .iter()
        .all(|event| event.details["execOut"] == "seen"));
}

#[test]
fn python_event_component_rejects_out_of_range_emit_ordinals_before_sending() {
    init_test_cache();
    let tmp = TempDir::new();
    let source = r#"def worker(ctx):
    ctx.recv()
    for bad in (2, -1, 'out2', '2', 'nope'):
        try:
            ctx.emit(bad, 1)
        except (ValueError, TypeError):
            pass
        else:
            raise AssertionError(f'accepted {bad!r}')
    try:
        ctx.emit_at(2, 1)
    except (ValueError, TypeError):
        pass
    else:
        raise AssertionError('emit_at accepted out-of-range ordinal')
    return 5
"#;
    let spec = event_python_spec(
        &tmp,
        "worker",
        source,
        vec![],
        vec![
            group_pin("done", "int", 0, Some("end")),
            group_pin("value", "int", 1, Some("seen")),
        ],
        1,
        2,
        &["start"],
        &["end", "seen"],
        None,
    );
    let component = event_node("worker", &spec);
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("ret-in", 0, false)],
        vec![],
        vec![data_binding("ret-done", "done", 0, "int")],
        vec![],
        false,
    );
    let graph = BoundGraph {
        nodes: vec![start_node(), component, ret],
        wires: vec![
            bwire("w-sw", PinKind::Exec, "start", 0, "worker", 0),
            bwire("w-wr", PinKind::Exec, "worker", 0, "ret", 0),
            bwire("w-done", PinKind::Data, "worker", 0, "ret", 0),
        ],
        variables: Vec::new(),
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
        RunOptions::new()
            .with_timeout(Duration::from_secs(10))
            .with_trace(callback),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(5)]);
    let events = events.lock().unwrap();
    assert!(events.iter().all(|event| event.kind != "event_emitted"));
}

#[test]
fn python_event_component_emit_payload_and_normalization_failures_are_boundary_errors() {
    init_test_cache();
    let tmp = TempDir::new();

    let payload_source =
        "def bad_emit_payload(ctx):\n    ctx.recv()\n    ctx.emit('seen', 'not an int')\n";
    let payload_spec = event_python_spec(
        &tmp,
        "bad_emit_payload",
        payload_source,
        vec![],
        vec![
            group_pin("done", "int", 0, Some("end")),
            group_pin("value", "int", 1, Some("seen")),
        ],
        1,
        2,
        &["start"],
        &["end", "seen"],
        None,
    );
    let component = event_node("bad_emit_payload", &payload_spec);
    let graph = BoundGraph {
        nodes: vec![start_node(), component],
        wires: vec![bwire(
            "w-sw",
            PinKind::Exec,
            "start",
            0,
            "bad_emit_payload",
            0,
        )],
        variables: Vec::new(),
        local_signals: Vec::new(),
    };
    let error = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(10)),
    )
    .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Boundary);
    assert_eq!(structured.code, "output.type_mismatch");
    assert_eq!(structured.blame.as_ref().unwrap().node, "bad_emit_payload");
    assert_eq!(
        structured.blame.as_ref().unwrap().pin.as_deref(),
        Some("value")
    );

    let normalization_source =
        "def bad_emit_shape(ctx):\n    ctx.recv()\n    ctx.emit('seen', 1)\n";
    let normalization_spec = event_python_spec(
        &tmp,
        "bad_emit_shape",
        normalization_source,
        vec![],
        vec![
            group_pin("done", "int", 0, Some("end")),
            group_pin("value", "int", 1, Some("seen")),
            group_pin("extra", "int", 1, Some("seen")),
        ],
        1,
        2,
        &["start"],
        &["end", "seen"],
        None,
    );
    let component = event_node("bad_emit_shape", &normalization_spec);
    let graph = BoundGraph {
        nodes: vec![start_node(), component],
        wires: vec![bwire(
            "w-sw",
            PinKind::Exec,
            "start",
            0,
            "bad_emit_shape",
            0,
        )],
        variables: Vec::new(),
        local_signals: Vec::new(),
    };
    let error = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(10)),
    )
    .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Boundary);
    assert_eq!(structured.code, "output.type_mismatch");
    assert!(
        structured.message.contains("tuple of 2 values"),
        "{}",
        structured.message
    );
}

#[test]
fn rust_event_component_resolves_event_aliases_and_rejects_unknown_events() {
    init_test_cache();
    let tmp = TempDir::new();
    let source = r#"
pub fn worker(ctx: &mut ComponentContext) -> i64 {
    let _ = ctx.recv();
    let err = ctx.emit_at(5, 1i64).unwrap_err();
    assert!(err.contains("no exec output"), "{err}");
    let err = ctx.emit("missing", 1i64).unwrap_err();
    assert!(err.contains("no exec-out event"), "{err}");
    let err = ctx.emit("out2", 1i64).unwrap_err();
    assert!(err.contains("no exec-out event"), "{err}");
    ctx.emit("out1", 7i64).unwrap();
    ctx.emit("1", 8i64).unwrap();
    0
}
"#;
    let mut spec = event_rust_spec(
        &tmp,
        "worker",
        source,
        vec![],
        vec![
            group_pin("done", "int", 0, Some("end")),
            group_pin("value", "int", 1, Some("seen")),
        ],
        1,
        2,
    );
    spec.exec_out_names = vec!["end".to_string(), "seen".to_string()];
    let component = event_node("worker", &spec);
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("ret-in", 0, false)],
        vec![],
        vec![data_binding("ret-done", "done", 0, "int")],
        vec![],
        false,
    );
    let graph = BoundGraph {
        nodes: vec![start_node(), component, ret],
        wires: vec![
            bwire("w-sw", PinKind::Exec, "start", 0, "worker", 0),
            bwire("w-wr", PinKind::Exec, "worker", 0, "ret", 0),
            bwire("w-done", PinKind::Data, "worker", 0, "ret", 0),
        ],
        variables: Vec::new(),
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
        RunOptions::new()
            .with_timeout(Duration::from_secs(30))
            .with_trace(callback),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(0)]);
    let events = events.lock().unwrap();
    let emitted: Vec<&ExecutionTraceEvent> = events
        .iter()
        .filter(|event| event.kind == "event_emitted")
        .collect();
    assert_eq!(emitted.len(), 2, "{emitted:?}");
    assert_eq!(emitted[0].outputs, vec![serde_json::json!(7)]);
    assert_eq!(emitted[1].outputs, vec![serde_json::json!(8)]);
    assert!(emitted
        .iter()
        .all(|event| event.details["execOut"] == "seen"));
}
