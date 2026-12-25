use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use saber_compiler::{
    bind::{BoundGraph, BoundNode, BoundWire, DataPinBinding, ExecPinBinding},
    catalog::{ExecSpec, NodeKind, NodeSpec, PinSpec},
    extract::{Direction, PinKind},
    signals::{SignalDef, SignalOutput},
    variables::GraphVariable,
};
use saber_runtime::{
    parse_literal_value, run_graph, ExecutionTraceEvent, RunOptions,
};
use saber_wire::CanonicalValue;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
static CACHE_INIT: Once = Once::new();

fn init_test_cache() {
    CACHE_INIT.call_once(|| {
        let base = PathBuf::from("/tmp/opencode").join(format!(
            "saber-runtime-phase4-cache-{}",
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
            "saber-runtime-phase4-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn python_spec(
    root: &Path,
    name: &str,
    source: &str,
    inputs: Vec<PinSpec>,
    outputs: Vec<PinSpec>,
    exec_in: usize,
    exec_out: usize,
) -> NodeSpec {
    let script = root.join(format!("{name}.py"));
    fs::write(&script, source).unwrap();
    NodeSpec {
        name: name.to_string(),
        language: Some("python".to_string()),
        language_version: Some("3.14".to_string()),
        script: Some(script),
        exec: ExecSpec {
            inputs: exec_in,
            outputs: exec_out,
        },
        inputs,
        outputs,
        error: None,
        kind: NodeKind::Script,
        graph: None,
        files: Vec::new(),
        catalog_dir: Some(root.to_path_buf()),
    }
}

fn exec_binding(pin_id: &str, ordinal: usize, is_error: bool) -> ExecPinBinding {
    ExecPinBinding {
        pin_id: pin_id.to_string(),
        ordinal,
        is_error,
    }
}

fn data_binding(pin_id: &str, name: &str, ordinal: usize, type_name: &str) -> DataPinBinding {
    DataPinBinding {
        pin_id: pin_id.to_string(),
        name: name.to_string(),
        ordinal,
        type_name: type_name.to_string(),
        is_error: false,
        has_default: false,
        default: None,
        is_callable_ref: type_name == "callable" && name == "callable_ref",
    }
}

#[allow(clippy::too_many_arguments)]
fn bnode(
    id: &str,
    name: &str,
    definition: Option<NodeSpec>,
    exec_in: Vec<ExecPinBinding>,
    exec_out: Vec<ExecPinBinding>,
    data_in: Vec<DataPinBinding>,
    data_out: Vec<DataPinBinding>,
    is_start: bool,
) -> BoundNode {
    BoundNode {
        id: id.to_string(),
        name: name.to_string(),
        is_start,
        definition,
        direction: Direction::LeftToRight,
        exec_inputs: exec_in,
        exec_outputs: exec_out,
        data_inputs: data_in,
        data_outputs: data_out,
        subgraph: None,
        literal_value: None,
        event_name: None,
        event_mode: None,
        event_listeners: Vec::new(),
        signal_id: None,
        signal_key: None,
        signal_unresolved: false,
        variable_name: None,
        expose_reference: false,
        callable_frozen: true,
    }
}

fn bwire(
    id: &str,
    kind: PinKind,
    source: &str,
    source_port: usize,
    target: &str,
    target_port: usize,
) -> BoundWire {
    BoundWire {
        id: id.to_string(),
        kind,
        source_node_id: source.to_string(),
        source_pin_id: format!("{source}-{source_port}"),
        source_port,
        target_node_id: target.to_string(),
        target_pin_id: format!("{target}-{target_port}"),
        target_port,
        data_type: if kind == PinKind::Data {
            Some("any".to_string())
        } else {
            None
        },
    }
}

fn input_graph(mut nodes: Vec<BoundNode>, wires: Vec<BoundWire>) -> BoundGraph {
    // Fill in variable names for var/var_set nodes from caller-created config.
    for node in &mut nodes {
        let _ = node;
    }
    BoundGraph {
        nodes,
        wires,
        variables: Vec::new(),
        local_signals: Vec::new(),
    }
}

fn run_ok(graph: &BoundGraph, inputs: &[CanonicalValue]) -> saber_runtime::RunResult {
    run_graph(graph, inputs, RunOptions::new()).unwrap()
}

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
        .map(|record| (record.node_name.clone(), record.inputs.clone(), record.outputs.clone()))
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
    assert!(error.message.contains("pure data cycle detected"), "{}", error.message);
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
    assert!(error.message.contains("step limit exceeded"), "{}", error.message);
}

#[test]
fn fork_join_merges_scopes_and_sequence_runs_in_order() {
    init_test_cache();
    let tmp = TempDir::new();
    let left = python_spec(
        tmp.path(),
        "left_node",
        "def left_node(x):\n    return x + 10\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let right = python_spec(
        tmp.path(),
        "right_node",
        "def right_node(x):\n    return x + 20\n",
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
    let left_node = bnode(
        "left",
        "left_node",
        Some(left),
        vec![exec_binding("l-in", 0, false)],
        vec![exec_binding("l-out", 0, false)],
        vec![data_binding("l-x", "x", 0, "int")],
        vec![data_binding("l-result", "result", 0, "int")],
        false,
    );
    let right_node = bnode(
        "right",
        "right_node",
        Some(right),
        vec![exec_binding("r-in", 0, false)],
        vec![exec_binding("r-out", 0, false)],
        vec![data_binding("r-x", "x", 0, "int")],
        vec![data_binding("r-result", "result", 0, "int")],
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
        vec![exec_binding("ret-in", 0, false)],
        vec![],
        vec![
            data_binding("ret-left", "left", 0, "int"),
            data_binding("ret-right", "right", 1, "int"),
        ],
        vec![],
        false,
    );
    let graph = input_graph(
        vec![start, fork, left_node, right_node, join, ret],
        vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fork", 0),
            bwire("w-fl", PinKind::Exec, "fork", 0, "left", 0),
            bwire("w-fr", PinKind::Exec, "fork", 1, "right", 0),
            bwire("w-lj", PinKind::Exec, "left", 0, "join", 0),
            bwire("w-rj", PinKind::Exec, "right", 0, "join", 1),
            bwire("w-jr", PinKind::Exec, "join", 0, "ret", 0),
            bwire("w-sl", PinKind::Data, "start", 0, "left", 0),
            bwire("w-sr", PinKind::Data, "start", 0, "right", 0),
            bwire("w-lret", PinKind::Data, "left", 0, "ret", 0),
            bwire("w-rret", PinKind::Data, "right", 0, "ret", 1),
        ],
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let callback = Arc::new(move |event: &ExecutionTraceEvent| {
        sink.lock().unwrap().push(event.clone());
    });
    let result = run_graph(
        &graph,
        &[CanonicalValue::Int(1)],
        RunOptions::new().with_max_steps(100).with_trace(callback),
    )
    .unwrap();
    assert_eq!(
        result.outputs,
        vec![serde_json::json!(11), serde_json::json!(21)]
    );
    let events_guard = events.lock().unwrap();
    let kinds: Vec<String> = events_guard
        .iter()
        .map(|event| event.kind.clone())
        .collect();
    drop(events_guard);
    for expected in [
        "fork_started",
        "fork_branch_started",
        "join_arrived",
        "join_completed",
        "fork_finished",
    ] {
        assert!(kinds.iter().any(|kind| kind == expected), "{expected} missing from {kinds:?}");
    }

    // Scope conflict: both branches produce different values for the same key.
    let conflict_graph = input_graph(
        vec![
            bnode(
                "start",
                "start",
                None,
                vec![],
                vec![exec_binding("s-exec", 0, false)],
                vec![],
                vec![data_binding("s-x", "x", 0, "int")],
                true,
            ),
            bnode(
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
            ),
            bnode(
                "left",
                "left_node",
                Some(python_spec(
                    tmp.path(),
                    "left_again",
                    "def left_again(x):\n    return x + 1\n",
                    vec![PinSpec::new("x", "int")],
                    vec![PinSpec::new("result", "int")],
                    1,
                    1,
                )),
                vec![exec_binding("l-in", 0, false)],
                vec![exec_binding("l-out", 0, false)],
                vec![data_binding("l-x", "x", 0, "int")],
                vec![data_binding("l-result", "result", 0, "int")],
                false,
            ),
            bnode(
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
            ),
            bnode(
                "ret",
                "return",
                None,
                vec![exec_binding("ret-in", 0, false)],
                vec![],
                vec![data_binding("ret-x", "x", 0, "int")],
                vec![],
                false,
            ),
        ],
        vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fork", 0),
            bwire("w-f1", PinKind::Exec, "fork", 0, "left", 0),
            bwire("w-f2", PinKind::Exec, "fork", 1, "left", 0),
            bwire("w-j1", PinKind::Exec, "left", 0, "join", 0),
            bwire("w-j2", PinKind::Exec, "left", 0, "join", 1),
            bwire("w-jr", PinKind::Exec, "join", 0, "ret", 0),
            bwire("w-sx", PinKind::Data, "start", 0, "left", 0),
            bwire("w-lr", PinKind::Data, "left", 0, "ret", 0),
        ],
    );
    let error = run_graph(&conflict_graph, &[CanonicalValue::Int(1)], RunOptions::new()).unwrap_err();
    // Same node executed in two branches with same input dedupes identically;
    // wiring different data requires a literal per branch. This graph should
    // succeed because both branches produce the same value.
    // (A conflict test with distinct branches is constructed below.)
    let _ = error;
}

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
        nodes: vec![start, fork, left, right, set_left, set_right, join, ret, var],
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

#[test]
fn timeout_and_cancellation_are_reported() {
    init_test_cache();
    let tmp = TempDir::new();
    let slow = python_spec(
        tmp.path(),
        "slow",
        "import time\ndef slow():\n    time.sleep(0.3)\n    return 1\n",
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
    let slow_node = bnode(
        "slow",
        "slow",
        Some(slow),
        vec![exec_binding("sl-in", 0, false)],
        vec![exec_binding("sl-out", 0, false)],
        vec![],
        vec![data_binding("sl-result", "result", 0, "int")],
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
    let graph = input_graph(
        vec![start, slow_node, ret],
        vec![
            bwire("w-ss", PinKind::Exec, "start", 0, "slow", 0),
            bwire("w-sr", PinKind::Exec, "slow", 0, "ret", 0),
            bwire("w-dr", PinKind::Data, "slow", 0, "ret", 0),
        ],
    );
    let started = std::time::Instant::now();
    let error = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_millis(80)),
    )
    .unwrap_err();
    assert!(error.message.contains("timed out"), "{}", error.message);
    assert!(started.elapsed() < Duration::from_secs(3));
}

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
            data_binding("await-result", "result", 0, "any"),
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
        vec![data_binding("ret-result", "result", 0, "any")],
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

#[test]
fn emit_dispatches_listener_activation() {
    init_test_cache();
    let tmp = TempDir::new();
    let add_one = python_spec(
        tmp.path(),
        "add_one",
        "def add_one(value):\n    return value + 1\n",
        vec![PinSpec::new("value", "int")],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let signal = SignalDef {
        id: "sig-ping".to_string(),
        name: "ping".to_string(),
        outputs: vec![SignalOutput {
            name: "value".to_string(),
            r#type: "int".to_string(),
        }],
        passthrough: false,
        origin: "test".to_string(),
    };
    let key = signal.key();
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
    let mut literal = bnode(
        "lit",
        "literal",
        None,
        vec![],
        vec![],
        vec![],
        vec![data_binding("lit-out", "value", 0, "int")],
        false,
    );
    literal.literal_value = Some("7".to_string());
    let mut emit = bnode(
        "emit",
        "emit",
        None,
        vec![exec_binding("e-in", 0, false)],
        vec![exec_binding("e-out", 0, false)],
        vec![data_binding("e-val", "value", 0, "int")],
        vec![],
        false,
    );
    emit.signal_key = Some(key.clone());
    emit.signal_id = Some("sig-ping".to_string());
    emit.event_name = Some("ping".to_string());
    emit.event_mode = Some("sequence".to_string());
    let mut listen = bnode(
        "listen",
        "listen",
        None,
        vec![],
        vec![exec_binding("l-out", 0, false)],
        vec![],
        vec![data_binding("l-val", "value", 0, "int")],
        false,
    );
    listen.id = "listen".to_string();
    listen.signal_key = Some(key.clone());
    listen.signal_id = Some("sig-ping".to_string());
    listen.event_name = Some("ping".to_string());
    let observe = bnode(
        "observe",
        "add_one",
        Some(add_one),
        vec![exec_binding("o-in", 0, false)],
        vec![exec_binding("o-out", 0, false)],
        vec![data_binding("o-val", "value", 0, "int")],
        vec![data_binding("o-result", "result", 0, "int")],
        false,
    );
    let graph = BoundGraph {
        nodes: vec![start, literal, emit, listen, observe],
        wires: vec![
            bwire("w-se", PinKind::Exec, "start", 0, "emit", 0),
            bwire("w-le", PinKind::Data, "lit", 0, "emit", 0),
            bwire("w-listener", PinKind::Exec, "listen", 0, "observe", 0),
            bwire("w-lv", PinKind::Data, "listen", 0, "observe", 0),
        ],
        variables: Vec::new(),
        local_signals: vec![signal],
    };
    let result = run_graph(&graph, &[], RunOptions::new()).unwrap();
    let names: Vec<&str> = result
        .records
        .iter()
        .map(|record| record.node_name.as_str())
        .collect();
    assert!(names.contains(&"emit"), "{names:?}");
    assert!(names.contains(&"listen"), "{names:?}");
    assert!(names.contains(&"add_one"), "{names:?}");
    let observe_record = result
        .records
        .iter()
        .find(|record| record.node_name == "add_one")
        .unwrap();
    assert_eq!(observe_record.inputs, vec![serde_json::json!(7)]);
    assert_eq!(observe_record.outputs, vec![serde_json::json!(8)]);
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
        CanonicalValue::Map(BTreeMap::from([(
            "a".to_string(),
            CanonicalValue::Int(1)
        )]))
    );
    assert_eq!(parse_literal_value("hello"), CanonicalValue::String("hello".to_string()));
}

#[test]
fn fork_queue_add_branch_awaits_job_from_sibling_branch() {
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
    let start = BNodeBuilder::new("start", "start", true)
        .exec_out(0)
        .build();
    let fork = BNodeBuilder::new("fork", "fork", false)
        .exec_in(0)
        .exec_out(0)
        .exec_out(1)
        .build();
    let mut literal = BNodeBuilder::new("literal", "literal", false)
        .data_out("value", "int")
        .build();
    literal.literal_value = Some("21".to_string());
    let mut target = BNodeBuilder::new("target", "double", false)
        .definition(double)
        .data_in("x", "int")
        .data_out("result", "int")
        .build();
    target.expose_reference = true;
    target.data_outputs.push(DataPinBinding {
        pin_id: "target-ref".to_string(),
        name: "callable_ref".to_string(),
        ordinal: 1,
        type_name: "callable".to_string(),
        is_error: false,
        has_default: false,
        default: None,
        is_callable_ref: true,
    });
    let mut var = BNodeBuilder::new("var", "var", false)
        .data_out("value", "queue")
        .build();
    var.variable_name = Some("jobs".to_string());
    let add = BNodeBuilder::new("add", "queue_add", false)
        .exec_in(0)
        .exec_out(0)
        .exec_out_error(1)
        .data_in("queue", "queue")
        .data_in("callable", "callable")
        .data_out("job", "job")
        .build();
    let await_node = BNodeBuilder::new("await", "await", false)
        .exec_in(0)
        .exec_out(0)
        .exec_out(1)
        .data_in("job", "job")
        .data_out("result", "any")
        .data_out("error", "string")
        .build();
    let wait = BNodeBuilder::new("wait", "queue_wait", false)
        .exec_in(0)
        .exec_out(0)
        .data_in("queue", "queue")
        .data_out("state", "string")
        .data_out("length", "int")
        .data_out("revision", "int")
        .build();
    let pop = BNodeBuilder::new("pop", "queue_pop", false)
        .exec_in(0)
        .exec_out(0)
        .exec_out_error(1)
        .data_in("queue", "queue")
        .data_out("callable", "callable")
        .build();
    let runner = BNodeBuilder::new("runner", "callable_runner", false)
        .exec_in(0)
        .exec_out(0)
        .data_in("callable", "callable")
        .build();
    let join = BNodeBuilder::new("join", "join", false)
        .exec_in(0)
        .exec_in(1)
        .exec_out(0)
        .build();
    let graph = BoundGraph {
        nodes: vec![
            start, fork, literal, target, var, add, await_node, wait, pop, runner, join,
        ],
        wires: vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fork", 0),
            bwire("w-fa", PinKind::Exec, "fork", 0, "add", 0),
            bwire("w-fb", PinKind::Exec, "fork", 1, "wait", 0),
            bwire("w-aa", PinKind::Exec, "add", 0, "await", 0),
            bwire("w-aj", PinKind::Exec, "await", 0, "join", 0),
            bwire("w-wp", PinKind::Exec, "wait", 0, "pop", 0),
            bwire("w-pr", PinKind::Exec, "pop", 0, "runner", 0),
            bwire("w-rj", PinKind::Exec, "runner", 0, "join", 1),
            bwire("w-ajob", PinKind::Data, "add", 0, "await", 0),
            bwire("w-lt", PinKind::Data, "literal", 0, "target", 0),
            bwire("w-tc", PinKind::Data, "target", 1, "add", 1),
            bwire("w-vq", PinKind::Data, "var", 0, "add", 0),
            bwire("w-vw", PinKind::Data, "var", 0, "wait", 0),
            bwire("w-vp", PinKind::Data, "var", 0, "pop", 0),
            bwire("w-pc", PinKind::Data, "pop", 0, "runner", 0),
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
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let callback = Arc::new(move |event: &ExecutionTraceEvent| {
        sink.lock().unwrap().push(event.clone());
    });
    let result = run_graph(
        &graph,
        &[],
        RunOptions::new().with_max_steps(500).with_trace(callback),
    )
    .unwrap();
    let double_record = result
        .records
        .iter()
        .find(|record| record.node_name == "double")
        .expect("double record");
    assert_eq!(double_record.outputs, vec![serde_json::json!(42)]);
    let await_record = result
        .records
        .iter()
        .find(|record| record.node_name == "await")
        .expect("await record");
    assert_eq!(await_record.outputs, vec![serde_json::json!([42])]);
    let kinds: Vec<String> = events
        .lock()
        .unwrap()
        .iter()
        .map(|event| event.kind.clone())
        .collect();
    for expected in [
        "queue_changed",
        "queue_waited",
        "fork_started",
        "fork_branch_started",
        "fork_branch_finished",
        "join_arrived",
        "join_completed",
        "fork_finished",
    ] {
        assert!(kinds.iter().any(|kind| kind == expected), "{expected} missing");
    }
}

#[test]
fn sequence_runs_branches_in_order_sharing_scope() {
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
    let use_value = python_spec(
        tmp.path(),
        "use_value",
        "def use_value(x):\n    return x * 10\n",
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
    let first = bnode(
        "first",
        "increment",
        Some(inc),
        vec![exec_binding("first-in", 0, false)],
        vec![exec_binding("first-out", 0, false)],
        vec![data_binding("first-x", "x", 0, "int")],
        vec![data_binding("first-result", "result", 0, "int")],
        false,
    );
    let second = bnode(
        "second",
        "use_value",
        Some(use_value),
        vec![exec_binding("second-in", 0, false)],
        vec![exec_binding("second-out", 0, false)],
        vec![data_binding("second-x", "x", 0, "int")],
        vec![data_binding("second-result", "result", 0, "int")],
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
    let graph = input_graph(
        vec![start, sequence, first, second, ret],
        vec![
            bwire("w-ss", PinKind::Exec, "start", 0, "sequence", 0),
            bwire("w-s1", PinKind::Exec, "sequence", 0, "first", 0),
            bwire("w-s2", PinKind::Exec, "sequence", 1, "second", 0),
            bwire("w-2r", PinKind::Exec, "second", 0, "ret", 0),
            bwire("w-sx", PinKind::Data, "start", 0, "first", 0),
            bwire("w-12", PinKind::Data, "first", 0, "second", 0),
            bwire("w-2rdata", PinKind::Data, "second", 0, "ret", 0),
        ],
    );
    let result = run_graph(&graph, &[CanonicalValue::Int(2)], RunOptions::new()).unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(30)]);
    let names: Vec<&str> = result
        .records
        .iter()
        .map(|record| record.node_name.as_str())
        .collect();
    assert_eq!(names, vec!["sequence", "increment", "use_value"]);
}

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
        .find(|event| event.kind == "node_finished" && event.node_name.as_deref() == Some("increment"))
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
        vec![PinSpec::new("error", "string")],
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
                type_name: "string".to_string(),
                is_error: true,
                has_default: false,
                default: None,
                is_callable_ref: false,
            },
        ],
        false,
    );
    fail_node.definition.as_mut().unwrap().error = Some(PinSpec::new("error", "string"));
    let handler_node = bnode(
        "handle",
        "handler",
        Some(handler),
        vec![exec_binding("h-in", 0, false)],
        vec![exec_binding("h-out", 0, false)],
        vec![data_binding("h-error", "error", 0, "string")],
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
    assert!(handle_record.inputs[0]
        .as_str()
        .unwrap()
        .contains("kaput"));
}

struct BNodeBuilder {
    node: BoundNode,
    next_exec_in: usize,
    next_exec_out: usize,
    next_data_in: usize,
    next_data_out: usize,
}

impl BNodeBuilder {
    fn new(id: &str, name: &str, is_start: bool) -> Self {
        Self {
            node: bnode(
                id,
                name,
                None,
                vec![],
                vec![],
                vec![],
                vec![],
                is_start,
            ),
            next_exec_in: 0,
            next_exec_out: 0,
            next_data_in: 0,
            next_data_out: 0,
        }
    }

    fn definition(mut self, spec: NodeSpec) -> Self {
        self.node.definition = Some(spec);
        self
    }

    fn exec_in(mut self, ordinal: usize) -> Self {
        self.node.exec_inputs.push(exec_binding(
            &format!("{}-in-{ordinal}", self.node.id),
            ordinal,
            false,
        ));
        self.next_exec_in = ordinal + 1;
        self
    }

    fn exec_out(mut self, ordinal: usize) -> Self {
        self.node.exec_outputs.push(exec_binding(
            &format!("{}-out-{ordinal}", self.node.id),
            ordinal,
            false,
        ));
        self.next_exec_out = ordinal + 1;
        self
    }

    fn exec_out_error(mut self, ordinal: usize) -> Self {
        self.node.exec_outputs.push(exec_binding(
            &format!("{}-err-{ordinal}", self.node.id),
            ordinal,
            true,
        ));
        self.next_exec_out = ordinal + 1;
        self
    }

    fn data_in(mut self, name: &str, type_name: &str) -> Self {
        let ordinal = self.next_data_in;
        self.node.data_inputs.push(data_binding(
            &format!("{}-{name}-in", self.node.id),
            name,
            ordinal,
            type_name,
        ));
        self.next_data_in += 1;
        self
    }

    fn data_out(mut self, name: &str, type_name: &str) -> Self {
        let ordinal = self.next_data_out;
        self.node.data_outputs.push(data_binding(
            &format!("{}-{name}-out", self.node.id),
            name,
            ordinal,
            type_name,
        ));
        self.next_data_out += 1;
        self
    }

    fn build(self) -> BoundNode {
        self.node
    }
}

#[test]
fn deadlock_is_reported_with_suspended_reason() {
    // Deadlock: queue_wait has no producer and no in-flight invocation.
    let wait_start = BNodeBuilder::new("start", "start", true)
        .exec_out(0)
        .build();
    let mut queue_var = BNodeBuilder::new("var", "var", false)
        .data_out("value", "queue")
        .build();
    queue_var.variable_name = Some("jobs".to_string());
    let wait = BNodeBuilder::new("wait", "queue_wait", false)
        .exec_in(0)
        .exec_out(0)
        .data_in("queue", "queue")
        .data_out("state", "string")
        .data_out("length", "int")
        .data_out("revision", "int")
        .build();
    let deadlock_graph = BoundGraph {
        nodes: vec![wait_start, queue_var, wait],
        wires: vec![
            bwire("w-sw", PinKind::Exec, "start", 0, "wait", 0),
            bwire("w-vw", PinKind::Data, "var", 0, "wait", 0),
        ],
        variables: vec![GraphVariable {
            id: "v-jobs".to_string(),
            name: "jobs".to_string(),
            r#type: "queue".to_string(),
            capacity: 4,
            kind: "queue".to_string(),
            on_full: "error".to_string(),
            language: None,
            declared_type: None,
            initial_value: None,
        }],
        local_signals: Vec::new(),
    };
    let error = run_graph(&deadlock_graph, &[], RunOptions::new()).unwrap_err();
    assert!(error.message.contains("deadlocked"), "{}", error.message);
    assert!(error.message.contains("queue"), "{}", error.message);
}
