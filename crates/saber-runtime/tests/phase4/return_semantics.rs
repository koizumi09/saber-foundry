use super::*;

fn marker_script(path: &std::path::Path, name: &str, sleep_seconds: f64) -> String {
    let path = path
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('\'', "\\'");
    if sleep_seconds > 0.0 {
        format!(
            "import time\ndef {name}():\n    time.sleep({sleep_seconds})\n    open('{path}', 'w').write('ran')\n    return 1\n"
        )
    } else {
        format!("def {name}():\n    open('{path}', 'w').write('ran')\n    return 1\n")
    }
}

#[test]
fn return_in_fork_branch_cancels_active_sibling_and_returns_promptly() {
    init_test_cache();
    let tmp = TempDir::new();
    let marker_path = tmp.path().join("slow-sibling-marker");
    let slow = python_spec(
        tmp.path(),
        "slow_marker",
        &marker_script(&marker_path, "slow_marker", 3.0),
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
    let slow_node = bnode(
        "slow",
        "slow_marker",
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
        vec![start, fork, slow_node, ret],
        vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fork", 0),
            bwire("w-fs", PinKind::Exec, "fork", 0, "slow", 0),
            bwire("w-fr", PinKind::Exec, "fork", 1, "ret", 0),
            bwire("w-sr", PinKind::Data, "start", 0, "ret", 0),
        ],
    );
    let started = std::time::Instant::now();
    let result = run_graph(
        &graph,
        &[CanonicalValue::Int(42)],
        RunOptions::new()
            .with_max_steps(200)
            .with_timeout(Duration::from_secs(10)),
    )
    .unwrap();
    let elapsed = started.elapsed();
    assert_eq!(result.outputs, vec![serde_json::json!(42)]);
    assert_eq!(result.output_names, vec!["result".to_string()]);
    assert!(
        elapsed < Duration::from_secs(2),
        "return waited for cancelled sibling: {elapsed:?}"
    );
    assert!(
        !marker_path.exists(),
        "cancelled fork branch still executed a side effect"
    );
    assert!(
        !result
            .records
            .iter()
            .any(|record| record.node_name == "slow_marker"),
        "cancelled sibling produced a record"
    );
}

#[test]
fn return_in_fork_branch_cancels_suspended_sibling() {
    init_test_cache();
    let start = BNodeBuilder::new("start", "start", true)
        .exec_out(0)
        .build();
    let fork = BNodeBuilder::new("fork", "fork", false)
        .exec_in(0)
        .exec_out(0)
        .exec_out(1)
        .build();
    let wait = BNodeBuilder::new("wait", "queue_wait", false)
        .exec_in(0)
        .data_in("queue", "queue")
        .data_out("state", "string")
        .data_out("length", "int")
        .data_out("revision", "int")
        .build();
    let ret = BNodeBuilder::new("ret", "return", false)
        .exec_in(0)
        .data_in("result", "int")
        .build();
    let mut lit = BNodeBuilder::new("lit", "literal", false)
        .data_out("value", "int")
        .build();
    lit.literal_value = Some("7".to_string());
    let mut var = BNodeBuilder::new("var", "var", false)
        .data_out("value", "queue")
        .build();
    var.variable_name = Some("jobs".to_string());
    let graph = BoundGraph {
        nodes: vec![start, fork, var, wait, ret, lit],
        wires: vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fork", 0),
            bwire("w-fw", PinKind::Exec, "fork", 0, "wait", 0),
            bwire("w-fr", PinKind::Exec, "fork", 1, "ret", 0),
            bwire("w-vw", PinKind::Data, "var", 0, "wait", 0),
            bwire("w-lr", PinKind::Data, "lit", 0, "ret", 0),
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
    let result = run_graph(
        &graph,
        &[],
        RunOptions::new()
            .with_max_steps(200)
            .with_timeout(Duration::from_secs(5)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(7)]);
}

#[test]
fn return_inside_nested_fork_cancels_all_outstanding_branches() {
    init_test_cache();
    let tmp = TempDir::new();
    let inner_marker = tmp.path().join("inner-slow-marker");
    let outer_marker = tmp.path().join("outer-slow-marker");
    let inner_slow = python_spec(
        tmp.path(),
        "inner_slow_marker",
        &marker_script(&inner_marker, "inner_slow_marker", 3.0),
        vec![],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let outer_slow = python_spec(
        tmp.path(),
        "outer_slow_marker",
        &marker_script(&outer_marker, "outer_slow_marker", 3.0),
        vec![],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let start = BNodeBuilder::new("start", "start", true)
        .exec_out(0)
        .build();
    let outer_fork = BNodeBuilder::new("outer-fork", "fork", false)
        .exec_in(0)
        .exec_out(0)
        .exec_out(1)
        .build();
    let inner_fork = BNodeBuilder::new("inner-fork", "fork", false)
        .exec_in(0)
        .exec_out(0)
        .exec_out(1)
        .build();
    let inner_slow_node = BNodeBuilder::new("inner-slow", "inner_slow_marker", false)
        .definition(inner_slow)
        .exec_in(0)
        .exec_out(0)
        .data_out("result", "int")
        .build();
    let outer_slow_node = BNodeBuilder::new("outer-slow", "outer_slow_marker", false)
        .definition(outer_slow)
        .exec_in(0)
        .exec_out(0)
        .data_out("result", "int")
        .build();
    let ret = BNodeBuilder::new("ret", "return", false)
        .exec_in(0)
        .data_in("result", "int")
        .build();
    let mut lit = BNodeBuilder::new("lit", "literal", false)
        .data_out("value", "int")
        .build();
    lit.literal_value = Some("5".to_string());
    let graph = BoundGraph {
        nodes: vec![
            start,
            outer_fork,
            inner_fork,
            inner_slow_node,
            outer_slow_node,
            ret,
            lit,
        ],
        wires: vec![
            bwire("w-sof", PinKind::Exec, "start", 0, "outer-fork", 0),
            bwire("w-ofi", PinKind::Exec, "outer-fork", 0, "inner-fork", 0),
            bwire("w-ofo", PinKind::Exec, "outer-fork", 1, "outer-slow", 0),
            bwire("w-ifi", PinKind::Exec, "inner-fork", 0, "inner-slow", 0),
            bwire("w-ifr", PinKind::Exec, "inner-fork", 1, "ret", 0),
            bwire("w-lr", PinKind::Data, "lit", 0, "ret", 0),
        ],
        variables: Vec::new(),
        local_signals: Vec::new(),
    };
    let started = std::time::Instant::now();
    let result = run_graph(
        &graph,
        &[],
        RunOptions::new()
            .with_max_steps(200)
            .with_timeout(Duration::from_secs(10)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(5)]);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "return in nested fork waited for cancelled branches"
    );
    assert!(!inner_marker.exists(), "cancelled inner sibling ran");
    assert!(!outer_marker.exists(), "cancelled outer sibling ran");
}

#[test]
fn return_in_sequence_branch_skips_later_branches() {
    init_test_cache();
    let tmp = TempDir::new();
    let marker_path = tmp.path().join("sequence-marker");
    let marker = python_spec(
        tmp.path(),
        "sequence_marker",
        &marker_script(&marker_path, "sequence_marker", 0.0),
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
    let marker_node = bnode(
        "marker",
        "sequence_marker",
        Some(marker),
        vec![exec_binding("m-in", 0, false)],
        vec![exec_binding("m-out", 0, false)],
        vec![],
        vec![data_binding("m-result", "result", 0, "int")],
        false,
    );
    let graph = input_graph(
        vec![start, sequence, ret, marker_node],
        vec![
            bwire("w-ss", PinKind::Exec, "start", 0, "sequence", 0),
            bwire("w-sr", PinKind::Exec, "sequence", 0, "ret", 0),
            bwire("w-sm", PinKind::Exec, "sequence", 1, "marker", 0),
            bwire("w-sx", PinKind::Data, "start", 0, "ret", 0),
        ],
    );
    let result = run_graph(
        &graph,
        &[CanonicalValue::Int(11)],
        RunOptions::new()
            .with_max_steps(100)
            .with_timeout(Duration::from_secs(5)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(11)]);
    assert!(
        !marker_path.exists(),
        "sequence branch after return still executed"
    );
    assert!(
        !result
            .records
            .iter()
            .any(|record| record.node_name == "sequence_marker"),
        "sequence branch after return produced a record"
    );
}

#[test]
fn return_inside_loop_cycle_terminates_activation() {
    init_test_cache();
    let tmp = TempDir::new();
    let less = python_spec(
        tmp.path(),
        "less_than_two",
        "def less_than_two(x):\n    return x < 2\n",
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
        "less_than_two",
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
    let result = run_graph(
        &graph,
        &[],
        RunOptions::new()
            .with_max_steps(200)
            .with_timeout(Duration::from_secs(5)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(2)]);
}

#[test]
fn return_in_listener_activation_is_isolated_from_root() {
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
        vec![data_binding("s-x", "x", 0, "int")],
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
    let root_ret = bnode(
        "root-ret",
        "return",
        None,
        vec![exec_binding("rr-in", 0, false)],
        vec![],
        vec![data_binding("rr-result", "root_result", 0, "int")],
        vec![],
        false,
    );
    let listener_ret = bnode(
        "listener-ret",
        "return",
        None,
        vec![exec_binding("lr-in", 0, false)],
        vec![],
        vec![data_binding("lr-result", "listener_result", 0, "int")],
        vec![],
        false,
    );
    let graph = BoundGraph {
        nodes: vec![
            start,
            literal,
            emit,
            listen,
            observe,
            root_ret,
            listener_ret,
        ],
        wires: vec![
            bwire("w-se", PinKind::Exec, "start", 0, "emit", 0),
            bwire("w-er", PinKind::Exec, "emit", 0, "root-ret", 0),
            bwire("w-le", PinKind::Data, "lit", 0, "emit", 0),
            bwire("w-sr", PinKind::Data, "start", 0, "root-ret", 0),
            bwire("w-lo", PinKind::Exec, "listen", 0, "observe", 0),
            bwire("w-lv", PinKind::Data, "listen", 0, "observe", 0),
            bwire("w-olr", PinKind::Exec, "observe", 0, "listener-ret", 0),
            bwire("w-olv", PinKind::Data, "observe", 0, "listener-ret", 0),
        ],
        variables: Vec::new(),
        local_signals: vec![signal],
    };
    let result = run_graph(
        &graph,
        &[CanonicalValue::Int(99)],
        RunOptions::new()
            .with_max_steps(200)
            .with_timeout(Duration::from_secs(5)),
    )
    .unwrap();
    assert_eq!(result.output_names, vec!["root_result".to_string()]);
    assert_eq!(result.outputs, vec![serde_json::json!(99)]);
    let observe_record = result
        .records
        .iter()
        .find(|record| record.node_name == "add_one")
        .expect("listener activation ran observe before returning");
    assert_eq!(observe_record.outputs, vec![serde_json::json!(8)]);
}

#[test]
fn concurrent_var_set_last_writer_wins_with_warning() {
    init_test_cache();
    let start = BNodeBuilder::new("start", "start", true)
        .exec_out(0)
        .build();
    let fork = BNodeBuilder::new("fork", "fork", false)
        .exec_in(0)
        .exec_out(0)
        .exec_out(1)
        .build();
    let mut lit_one = BNodeBuilder::new("lit-one", "literal", false)
        .data_out("value", "int")
        .build();
    lit_one.literal_value = Some("1".to_string());
    let mut lit_two = BNodeBuilder::new("lit-two", "literal", false)
        .data_out("value", "int")
        .build();
    lit_two.literal_value = Some("2".to_string());
    let mut set_one = BNodeBuilder::new("set-one", "var_set", false)
        .exec_in(0)
        .exec_out(0)
        .data_in("value", "int")
        .build();
    set_one.variable_name = Some("count".to_string());
    let mut set_two = BNodeBuilder::new("set-two", "var_set", false)
        .exec_in(0)
        .exec_out(0)
        .data_in("value", "int")
        .build();
    set_two.variable_name = Some("count".to_string());
    let join = BNodeBuilder::new("join", "join", false)
        .exec_in(0)
        .exec_in(1)
        .exec_out(0)
        .build();
    let mut var = BNodeBuilder::new("var", "var", false)
        .data_out("value", "int")
        .build();
    var.variable_name = Some("count".to_string());
    let ret = BNodeBuilder::new("ret", "return", false)
        .exec_in(0)
        .data_in("result", "int")
        .build();
    let graph = BoundGraph {
        nodes: vec![
            start, fork, lit_one, lit_two, set_one, set_two, join, var, ret,
        ],
        wires: vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fork", 0),
            bwire("w-f1", PinKind::Exec, "fork", 0, "set-one", 0),
            bwire("w-f2", PinKind::Exec, "fork", 1, "set-two", 0),
            bwire("w-l1", PinKind::Data, "lit-one", 0, "set-one", 0),
            bwire("w-l2", PinKind::Data, "lit-two", 0, "set-two", 0),
            bwire("w-j1", PinKind::Exec, "set-one", 0, "join", 0),
            bwire("w-j2", PinKind::Exec, "set-two", 0, "join", 1),
            bwire("w-jr", PinKind::Exec, "join", 0, "ret", 0),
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
    let result = run_graph(
        &graph,
        &[],
        RunOptions::new()
            .with_max_steps(200)
            .with_timeout(Duration::from_secs(5)),
    )
    .unwrap();
    assert_eq!(result.warnings.len(), 1);
    assert_eq!(result.warnings[0].code, "variable_conflict");
    assert!(
        result.outputs == vec![serde_json::json!(1)]
            || result.outputs == vec![serde_json::json!(2)],
        "unexpected committed value: {:?}",
        result.outputs
    );
}
