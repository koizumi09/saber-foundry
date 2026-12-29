use super::*;
use std::os::unix::fs::PermissionsExt;
use std::time::Instant;

use saber_runtime::ErrorCategory;
use saber_wire::{CanonicalValue, NominalRegistry, TypeSpec};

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

fn group_pin(name: &str, type_name: &str, group: usize, exec_name: Option<&str>) -> PinSpec {
    let mut pin = PinSpec::new(name, type_name);
    if let Some(exec_name) = exec_name {
        pin.emits_on = Some(exec_name.to_string());
        pin.emits_on_ordinal = Some(group);
    }
    pin
}

#[allow(clippy::too_many_arguments)]
fn event_spec(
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

fn return_value_node() -> BoundNode {
    bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("ret-in", 0, false)],
        vec![],
        vec![data_binding("ret-value", "result", 0, "Value")],
        vec![],
        false,
    )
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
        vec![
            exec_binding(&format!("{id}-out"), 0, false),
            exec_binding(&format!("{id}-err-out"), 1, true),
        ],
        vec![data_binding(&format!("{id}-q"), "queue", 0, "queue<Value>")],
        vec![error_output_binding(0)],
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

fn queue_var_node(id: &str, variable: &str, type_name: &str) -> BoundNode {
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
    node.variable_name = Some(variable.to_string());
    node
}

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

fn write_fake_worker(tmp: &TempDir, file: &str, source: &str) -> PathBuf {
    let path = tmp.path().join(file);
    fs::write(&path, source).unwrap();
    let mut perms = fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&path, perms).unwrap();
    path
}

fn fake_python_frame_script(frame_expr: &str) -> String {
    format!(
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
frame = {frame_expr}
os.write(wfd, len(frame).to_bytes(4, "big") + frame)
time.sleep(5)
"#
    )
}

#[test]
fn event_component_boundary_event_error_routes_to_error_pin() {
    init_test_cache();
    let tmp = TempDir::new();
    let worker = write_fake_worker(
        &tmp,
        "bad_event_worker.py",
        &fake_python_frame_script(
            r#"b"".join([
    vfield(1, 6),
    vfield(2, 2),
    vfield(3, 0),
    bfield(4, b"end"),
    bfield(6, b"\xff"),
])"#,
        ),
    );
    let language = "bad-event-boundary";
    let env_key = "SABER_WORKER_BAD_EVENT_BOUNDARY";
    std::env::set_var(env_key, &worker);
    let mut spec = event_spec(
        &tmp,
        "bad_event",
        "def bad_event(ctx):\n    pass\n",
        vec![],
        vec![group_pin("done", "int", 0, Some("end"))],
        1,
        1,
        &["start"],
        &["end"],
        Some(PinSpec::new("error", "Error")),
    );
    spec.language = Some(language.to_string());
    spec.script = Some(write_fake_worker(
        &tmp,
        "bad_event_node.py",
        "def bad_event(ctx):\n    pass\n",
    ));
    let component = event_node("bad_event", &spec);
    let ret = return_value_node();
    let graph = input_graph(
        vec![start_node(), component, ret],
        vec![
            bwire("w-sc", PinKind::Exec, "start", 0, "bad_event", 0),
            bwire("w-error", PinKind::Exec, "bad_event", 1, "ret", 0),
            bwire("w-data", PinKind::Data, "bad_event", 1, "ret", 0),
        ],
    );
    let result = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(10)),
    )
    .unwrap();
    std::env::remove_var(env_key);
    let error = &result.outputs[0];
    assert_eq!(error["category"], "boundary");
    assert_eq!(error["code"], "output.type_mismatch");
    assert_eq!(error["blame"]["side"], "source");
    assert_eq!(error["blame"]["node"], "bad_event");
}

#[test]
fn event_component_protocol_and_decode_errors_route_to_error_pin() {
    init_test_cache();
    for (case, frame_expr, expected_category, expected_code, expected_side, expected_pin) in [
        (
            "protocol",
            r#"b"".join([vfield(1, 6), vfield(2, 2), vfield(3, 7), bfield(4, b"bogus")])"#,
            "protocol",
            "protocol.error",
            "worker",
            None,
        ),
        (
            "decode",
            r#"b"".join([
    vfield(1, 6),
    vfield(2, 3),
    vfield(7, 2),
    bfield(8, b"DecodeError"),
    bfield(9, b"type.mismatch"),
    bfield(10, b"input 'payload': expected int, got str"),
    bfield(11, b"input 'payload': expected int, got str"),
])"#,
            "boundary",
            "type.mismatch",
            "target",
            Some("payload"),
        ),
    ] {
        let tmp = TempDir::new();
        let worker = write_fake_worker(&tmp, "worker.py", &fake_python_frame_script(frame_expr));
        let env_key = format!("SABER_WORKER_SESSION_{}", case.to_ascii_uppercase());
        let language = format!("session-{case}");
        std::env::set_var(&env_key, &worker);
        let script = write_fake_worker(&tmp, "node.py", "def node(ctx):\n    pass\n");
        let name = format!("event_{case}");
        let mut spec = event_spec(
            &tmp,
            &name,
            "def node(ctx):\n    pass\n",
            vec![],
            vec![group_pin("done", "int", 0, Some("end"))],
            1,
            1,
            &["start"],
            &["end"],
            Some(PinSpec::new("error", "Error")),
        );
        spec.language = Some(language);
        spec.script = Some(script);
        let component = event_node("event", &spec);
        let ret = return_value_node();
        let graph = input_graph(
            vec![start_node(), component, ret],
            vec![
                bwire("w-sc", PinKind::Exec, "start", 0, "event", 0),
                bwire("w-error", PinKind::Exec, "event", 1, "ret", 0),
                bwire("w-data", PinKind::Data, "event", 1, "ret", 0),
            ],
        );
        let result = run_graph(
            &graph,
            &[],
            RunOptions::new().with_timeout(Duration::from_secs(10)),
        )
        .unwrap();
        std::env::remove_var(&env_key);
        let error = &result.outputs[0];
        assert_eq!(error["category"], expected_category, "{case}: {error}");
        assert_eq!(error["code"], expected_code, "{case}: {error}");
        assert_eq!(error["blame"]["side"], expected_side, "{case}: {error}");
        assert_eq!(error["blame"]["node"], "event", "{case}: {error}");
        assert_eq!(
            error["blame"]["pin"].as_str(),
            expected_pin,
            "{case}: {error}"
        );
    }
}

#[test]
fn fresh_event_component_instance_clears_previous_component_outputs() {
    init_test_cache();
    let tmp = TempDir::new();
    let source = r#"def worker(ctx):
    while True:
        cmd = ctx.recv()
        if cmd is None:
            return 0
        if cmd.exec_in == 0:
            ctx.emit("seen", 5)
            return 1
        return 2
"#;
    let spec = event_spec(
        &tmp,
        "worker",
        source,
        vec![],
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
    let component = event_node("worker", &spec);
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
        vec![data_binding("ret-value", "result", 0, "int")],
        vec![],
        false,
    );
    let graph = BoundGraph {
        nodes: vec![start_node(), sequence, component, ret],
        wires: vec![
            bwire("w-ss", PinKind::Exec, "start", 0, "seq", 0),
            bwire("w-s0", PinKind::Exec, "seq", 0, "worker", 0),
            bwire("w-s1", PinKind::Exec, "seq", 1, "worker", 1),
            bwire("w-s2", PinKind::Exec, "seq", 2, "ret", 0),
            bwire("w-data", PinKind::Data, "worker", 1, "ret", 0),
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
    assert_eq!(
        structured.category,
        ErrorCategory::Boundary,
        "{}",
        structured.message
    );
    assert_eq!(structured.code, "output.missing", "{}", structured.message);
    let blame = structured.blame.expect("blame");
    assert_eq!(blame.node, "worker");
    assert_eq!(blame.pin.as_deref(), Some("value"));
}

#[test]
fn queue_frame_construction_failure_preserves_earlier_queue_item() {
    init_test_cache();
    let tmp = TempDir::new();
    let spec = event_spec(
        &tmp,
        "consumer",
        "def consumer(ctx):\n    pass\n",
        vec![
            PinSpec::new("good", "queue<Value>"),
            PinSpec::new("bad", "queue<int>"),
        ],
        vec![group_pin("done", "int", 0, Some("end"))],
        1,
        1,
        &["start"],
        &["end"],
        Some(PinSpec::new("error", "Error")),
    );
    let component = event_node("consumer", &spec);
    let var_good = queue_var_node("var_good", "good", "queue<Value>");
    let var_bad = queue_var_node("var_bad", "bad", "queue<Value>");
    let lit_bad = literal_node("lit_bad", "'oops'", "Value");
    let lit_one = literal_node("lit_one", "1", "Value");
    let lit_two = literal_node("lit_two", "2", "Value");
    let add_bad = add_node("add_bad");
    let add_one = add_node("add_one");
    let add_two = add_node("add_two");
    let ret = return_value_node();
    let graph = BoundGraph {
        nodes: vec![
            start_node(),
            var_good,
            var_bad,
            lit_bad,
            lit_one,
            lit_two,
            add_bad,
            add_one,
            add_two,
            component,
            ret,
        ],
        wires: vec![
            bwire("w-sb", PinKind::Exec, "start", 0, "add_bad", 0),
            bwire("w-bo", PinKind::Exec, "add_bad", 0, "add_one", 0),
            bwire("w-oc", PinKind::Exec, "add_one", 0, "consumer", 0),
            bwire("w-ce", PinKind::Exec, "consumer", 1, "add_two", 0),
            bwire("w-te", PinKind::Exec, "add_two", 1, "ret", 0),
            bwire("w-td", PinKind::Data, "add_two", 0, "ret", 0),
            bwire("w-vb", PinKind::Data, "var_bad", 0, "add_bad", 0),
            bwire("w-lb", PinKind::Data, "lit_bad", 0, "add_bad", 1),
            bwire("w-v1", PinKind::Data, "var_good", 0, "add_one", 0),
            bwire("w-l1", PinKind::Data, "lit_one", 0, "add_one", 1),
            bwire("w-cg", PinKind::Data, "var_good", 0, "consumer", 0),
            bwire("w-cb", PinKind::Data, "var_bad", 0, "consumer", 1),
            bwire("w-v2", PinKind::Data, "var_good", 0, "add_two", 0),
            bwire("w-l2", PinKind::Data, "lit_two", 0, "add_two", 1),
        ],
        variables: vec![queue_var("good", "Value", 1), queue_var("bad", "Value", 4)],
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
    assert_eq!(error["code"], "queue.full");
    assert_eq!(error["blame"]["node"], "add_two");
}

#[test]
fn queue_spawn_failure_routes_error_pin_and_preserves_queue_item() {
    init_test_cache();
    let tmp = TempDir::new();
    let mut spec = event_spec(
        &tmp,
        "missing_worker",
        "def missing_worker(ctx):\n    pass\n",
        vec![PinSpec::new("jobs", "queue<Value>")],
        vec![group_pin("done", "int", 0, Some("end"))],
        1,
        1,
        &["start"],
        &["end"],
        Some(PinSpec::new("error", "Error")),
    );
    spec.language = Some("definitely-missing-session-worker".to_string());
    let component = event_node("missing_worker", &spec);
    let var = queue_var_node("var", "jobs", "queue<Value>");
    let lit_one = literal_node("lit_one", "1", "Value");
    let lit_two = literal_node("lit_two", "2", "Value");
    let add_one = add_node("add_one");
    let add_two = add_node("add_two");
    let ret = return_value_node();
    let graph = BoundGraph {
        nodes: vec![
            start_node(),
            var,
            lit_one,
            lit_two,
            add_one,
            add_two,
            component,
            ret,
        ],
        wires: vec![
            bwire("w-s1", PinKind::Exec, "start", 0, "add_one", 0),
            bwire("w-1c", PinKind::Exec, "add_one", 0, "missing_worker", 0),
            bwire("w-ce", PinKind::Exec, "missing_worker", 1, "add_two", 0),
            bwire("w-te", PinKind::Exec, "add_two", 1, "ret", 0),
            bwire("w-td", PinKind::Data, "add_two", 0, "ret", 0),
            bwire("w-v1", PinKind::Data, "var", 0, "add_one", 0),
            bwire("w-l1", PinKind::Data, "lit_one", 0, "add_one", 1),
            bwire("w-vc", PinKind::Data, "var", 0, "missing_worker", 0),
            bwire("w-v2", PinKind::Data, "var", 0, "add_two", 0),
            bwire("w-l2", PinKind::Data, "lit_two", 0, "add_two", 1),
        ],
        variables: vec![queue_var("jobs", "Value", 1)],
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
    assert_eq!(error["code"], "queue.full");
    assert_eq!(error["blame"]["node"], "add_two");
}

#[test]
fn activation_failure_cancels_sibling_invocation_promptly() {
    init_test_cache();
    let tmp = TempDir::new();
    let marker = tmp.path().join("sibling-ran");
    let marker_repr = serde_json::to_string(marker.to_str().unwrap()).unwrap();
    let failing = python_spec(
        tmp.path(),
        "fail_fast",
        "def fail_fast():\n    raise RuntimeError('boom')\n",
        vec![],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let slow = python_spec(
        tmp.path(),
        "slow_side_effect",
        &format!(
            "import time\ndef slow_side_effect():\n    time.sleep(5)\n    with open({marker_repr}, 'w') as f:\n        f.write('ran')\n    return 1\n"
        ),
        vec![],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let fail_node = bnode(
        "fail",
        "fail_fast",
        Some(failing),
        vec![exec_binding("fail-in", 0, false)],
        vec![exec_binding("fail-out", 0, false)],
        vec![],
        vec![data_binding("fail-result", "result", 0, "int")],
        false,
    );
    let slow_node = bnode(
        "slow",
        "slow_side_effect",
        Some(slow),
        vec![exec_binding("slow-in", 0, false)],
        vec![exec_binding("slow-out", 0, false)],
        vec![],
        vec![data_binding("slow-result", "result", 0, "int")],
        false,
    );
    let fork = bnode(
        "fork",
        "fork",
        None,
        vec![exec_binding("fork-in", 0, false)],
        vec![
            exec_binding("fork-out-0", 0, false),
            exec_binding("fork-out-1", 1, false),
        ],
        vec![],
        vec![],
        false,
    );
    let graph = input_graph(
        vec![start_node(), fork, fail_node, slow_node],
        vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fork", 0),
            bwire("w-ff", PinKind::Exec, "fork", 0, "fail", 0),
            bwire("w-fs", PinKind::Exec, "fork", 1, "slow", 0),
        ],
    );
    let started = Instant::now();
    let error = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(10)),
    )
    .unwrap_err();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "failed run waited for sibling invocation: {:?}",
        started.elapsed()
    );
    assert!(
        !marker.exists(),
        "sibling invocation completed side effect after activation failure"
    );
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Invocation);
    assert!(
        structured.message.contains("boom"),
        "{}",
        structured.message
    );
}

#[test]
fn queued_completion_after_retiring_stale_session_wakes_original_waiter() {
    init_test_cache();
    let tmp = TempDir::new();
    let shell = write_fake_worker(
        &tmp,
        "quick-complete.sh",
        "#!/bin/sh\nprintf '\\000\\000\\000\\004\\010\\006\\020\\003' >&$SABER_RESPONSE_FD\nsleep 1\n",
    );
    let env_key = "SABER_WORKER_RACE_QUICK";
    std::env::set_var(env_key, &shell);
    let script = write_fake_worker(&tmp, "race.py", "def race(ctx):\n    pass\n");
    let mut spec = event_spec(
        &tmp,
        "race",
        "def race(ctx):\n    pass\n",
        vec![],
        vec![],
        2,
        1,
        &["start", "wake"],
        &["end"],
        None,
    );
    spec.language = Some("race-quick".to_string());
    spec.script = Some(script);
    let component = event_node("race", &spec);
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
    let mut set = bnode(
        "set",
        "var_set",
        None,
        vec![exec_binding("set-in", 0, false)],
        vec![exec_binding("set-out", 0, false)],
        vec![data_binding("set-value", "value", 0, "int")],
        vec![],
        false,
    );
    set.variable_name = Some("counter".to_string());
    let lit = literal_node("lit", "1", "int");
    let delay_outputs = 4000usize;
    let sequence = bnode(
        "seq",
        "sequence",
        None,
        vec![exec_binding("seq-in", 0, false)],
        (0..=delay_outputs)
            .map(|ordinal| exec_binding(&format!("seq-out-{ordinal}"), ordinal, false))
            .collect(),
        vec![],
        vec![],
        false,
    );
    let mut wires = vec![
        bwire("w-sf", PinKind::Exec, "start", 0, "fork", 0),
        bwire("w-fc", PinKind::Exec, "fork", 0, "race", 0),
        bwire("w-fs", PinKind::Exec, "fork", 1, "seq", 0),
        bwire("w-final", PinKind::Exec, "seq", delay_outputs, "race", 0),
        bwire("w-dl", PinKind::Data, "lit", 0, "set", 0),
    ];
    for index in 0..delay_outputs {
        wires.push(bwire(
            &format!("w-delay-{index}"),
            PinKind::Exec,
            "seq",
            index,
            "set",
            0,
        ));
    }
    let graph = BoundGraph {
        nodes: vec![start_node(), fork, component, sequence, set, lit],
        wires,
        variables: vec![GraphVariable {
            id: "v-counter".to_string(),
            name: "counter".to_string(),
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
    let error = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(10)),
    )
    .unwrap_err();
    std::env::remove_var(env_key);
    let structured = error.structured_error();
    assert_ne!(
        structured.code, "graph.deadlock",
        "original component waiter was orphaned: {}",
        structured.message
    );
    assert!(
        !structured.message.contains("deadlocked"),
        "{}",
        structured.message
    );
}

fn graph_spec(
    tmp: &TempDir,
    name: &str,
    inputs: Vec<PinSpec>,
    outputs: Vec<PinSpec>,
    error: Option<PinSpec>,
    exec_in: usize,
    exec_out: usize,
) -> NodeSpec {
    NodeSpec {
        name: name.to_string(),
        display_name: None,
        function_name: name.to_string(),
        language: None,
        language_version: None,
        script: None,
        exec: ExecSpec {
            inputs: exec_in,
            outputs: exec_out,
        },
        exec_in_names: Vec::new(),
        exec_out_names: Vec::new(),
        inputs,
        outputs,
        error,
        kind: NodeKind::Graph,
        graph: Some(tmp.path().join(format!("{name}.excalidraw"))),
        files: Vec::new(),
        catalog_dir: Some(tmp.path().to_path_buf()),
        abstract_node: false,
        comment: None,
        intrinsic: None,
        type_params: Vec::new(),
        effects: Vec::new(),
        type_constraints: Default::default(),
        types: NominalRegistry::new(),
    }
}

fn graph_bound_node(id: &str, spec: NodeSpec, subgraph: Arc<BoundGraph>) -> BoundNode {
    let mut node = event_node_any(id, &spec);
    node.subgraph = Some(subgraph);
    node
}

fn event_node_any(id: &str, spec: &NodeSpec) -> BoundNode {
    let exec_in = (0..spec.exec.inputs)
        .map(|ordinal| exec_binding(&format!("{id}-in-{ordinal}"), ordinal, false))
        .collect();
    let mut exec_out: Vec<ExecPinBinding> = (0..spec.exec.outputs)
        .map(|ordinal| exec_binding(&format!("{id}-out-{ordinal}"), ordinal, false))
        .collect();
    let data_in = spec
        .inputs
        .iter()
        .enumerate()
        .map(|(ordinal, pin)| DataPinBinding {
            pin_id: format!("{id}-{}-in", pin.name),
            name: pin.name.clone(),
            ordinal,
            type_name: pin.type_name.clone(),
            is_error: false,
            has_default: pin.has_default,
            default: pin.default.clone(),
            value_class: None,
            emits_on: None,
            output_group: 0,
        })
        .collect();
    let mut data_out: Vec<DataPinBinding> = spec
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
        exec_out.push(exec_binding(&format!("{id}-err-out"), ordinal, true));
        data_out.push(DataPinBinding {
            pin_id: format!("{id}-error-out"),
            name: "error".to_string(),
            ordinal: data_out.len(),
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
        exec_in,
        exec_out,
        data_in,
        data_out,
        false,
    )
}

#[test]
fn graph_node_output_count_and_coercion_errors_route_to_error_pin() {
    init_test_cache();
    let tmp = TempDir::new();
    // Wrong output count.
    let inner = Arc::new(input_graph(
        vec![
            bnode(
                "inner-start",
                "start",
                None,
                vec![],
                vec![exec_binding("is-out", 0, false)],
                vec![],
                vec![],
                true,
            ),
            bnode(
                "inner-ret",
                "return",
                None,
                vec![exec_binding("ir-in", 0, false)],
                vec![],
                vec![],
                vec![],
                false,
            ),
        ],
        vec![bwire(
            "w-inner",
            PinKind::Exec,
            "inner-start",
            0,
            "inner-ret",
            0,
        )],
    ));
    let spec = graph_spec(
        &tmp,
        "count_wrapper",
        vec![],
        vec![PinSpec::new("result", "int")],
        Some(PinSpec::new("error", "Error")),
        1,
        1,
    );
    let wrapper = graph_bound_node("wrapper", spec, inner);
    let ret = return_value_node();
    let graph = input_graph(
        vec![start_node(), wrapper, ret],
        vec![
            bwire("w-sw", PinKind::Exec, "start", 0, "wrapper", 0),
            bwire("w-wr", PinKind::Exec, "wrapper", 1, "ret", 0),
            bwire("w-wd", PinKind::Data, "wrapper", 1, "ret", 0),
        ],
    );
    let result = run_graph(&graph, &[], RunOptions::new()).unwrap();
    let error = &result.outputs[0];
    assert_eq!(error["category"], "boundary");
    assert_eq!(error["code"], "output.type_mismatch");
    assert_eq!(error["blame"]["side"], "source");
    assert_eq!(error["blame"]["node"], "wrapper");

    // Output coercion failure.
    let inner_coerce = Arc::new(input_graph(
        vec![
            bnode(
                "inner-start",
                "start",
                None,
                vec![],
                vec![exec_binding("is-out", 0, false)],
                vec![],
                vec![],
                true,
            ),
            literal_node("inner-lit", "'not-an-int'", "Value"),
            bnode(
                "inner-ret",
                "return",
                None,
                vec![exec_binding("ir-in", 0, false)],
                vec![],
                vec![data_binding("ir-result", "result", 0, "Value")],
                vec![],
                false,
            ),
        ],
        vec![
            bwire("w-inner", PinKind::Exec, "inner-start", 0, "inner-ret", 0),
            bwire("w-lit", PinKind::Data, "inner-lit", 0, "inner-ret", 0),
        ],
    ));
    let spec = graph_spec(
        &tmp,
        "coerce_wrapper",
        vec![],
        vec![PinSpec::new("result", "int")],
        Some(PinSpec::new("error", "Error")),
        1,
        1,
    );
    let wrapper = graph_bound_node("wrapper", spec, inner_coerce);
    let ret = return_value_node();
    let graph = input_graph(
        vec![start_node(), wrapper, ret],
        vec![
            bwire("w-sw", PinKind::Exec, "start", 0, "wrapper", 0),
            bwire("w-wr", PinKind::Exec, "wrapper", 1, "ret", 0),
            bwire("w-wd", PinKind::Data, "wrapper", 1, "ret", 0),
        ],
    );
    let result = run_graph(&graph, &[], RunOptions::new()).unwrap();
    let error = &result.outputs[0];
    assert_eq!(error["category"], "boundary");
    assert_eq!(error["code"], "output.type_mismatch");
    assert_eq!(error["blame"]["node"], "wrapper");
    assert_eq!(error["blame"]["pin"], "result");
}

#[test]
fn pure_graph_node_output_failure_memoizes_and_propagates() {
    init_test_cache();
    let tmp = TempDir::new();
    let inner = Arc::new(input_graph(
        vec![
            bnode(
                "inner-start",
                "start",
                None,
                vec![],
                vec![exec_binding("is-out", 0, false)],
                vec![],
                vec![],
                true,
            ),
            literal_node("inner-lit", "'not-an-int'", "Value"),
            bnode(
                "inner-ret",
                "return",
                None,
                vec![exec_binding("ir-in", 0, false)],
                vec![],
                vec![data_binding("ir-result", "result", 0, "Value")],
                vec![],
                false,
            ),
        ],
        vec![
            bwire("w-inner", PinKind::Exec, "inner-start", 0, "inner-ret", 0),
            bwire("w-lit", PinKind::Data, "inner-lit", 0, "inner-ret", 0),
        ],
    ));
    let spec = graph_spec(
        &tmp,
        "pure_wrapper",
        vec![],
        vec![PinSpec::new("result", "int")],
        None,
        0,
        0,
    );
    let wrapper = graph_bound_node("wrapper", spec, inner);
    let consumer_spec = python_spec(
        tmp.path(),
        "consumer",
        "def consumer(x):\n    return x\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let consumer = bnode(
        "consumer",
        "consumer",
        Some(consumer_spec),
        vec![exec_binding("c-in", 0, false)],
        vec![exec_binding("c-out", 0, false)],
        vec![data_binding("c-x", "x", 0, "int")],
        vec![data_binding("c-result", "result", 0, "int")],
        false,
    );
    let graph = input_graph(
        vec![start_node(), wrapper, consumer],
        vec![
            bwire("w-sc", PinKind::Exec, "start", 0, "consumer", 0),
            bwire("w-d", PinKind::Data, "wrapper", 0, "consumer", 0),
        ],
    );
    let error = run_graph(&graph, &[], RunOptions::new()).unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Boundary);
    assert_eq!(structured.code, "output.type_mismatch");
    let blame = structured.blame.expect("blame");
    assert_eq!(blame.node, "wrapper");
    assert_eq!(blame.pin.as_deref(), Some("result"));
    assert!(error
        .records
        .iter()
        .all(|record| record.node_id != "consumer"));
}

#[test]
fn graph_node_child_seeding_failure_routes_to_error_pin() {
    init_test_cache();
    let tmp = TempDir::new();
    let inner = Arc::new(input_graph(
        vec![
            bnode(
                "inner-start",
                "start",
                None,
                vec![],
                vec![exec_binding("is-out", 0, false)],
                vec![],
                vec![data_binding("is-x", "x", 0, "int")],
                true,
            ),
            bnode(
                "inner-ret",
                "return",
                None,
                vec![exec_binding("ir-in", 0, false)],
                vec![],
                vec![],
                vec![],
                false,
            ),
        ],
        vec![bwire(
            "w-inner",
            PinKind::Exec,
            "inner-start",
            0,
            "inner-ret",
            0,
        )],
    ));
    let spec = graph_spec(
        &tmp,
        "seed_wrapper",
        vec![],
        vec![PinSpec::new("result", "int")],
        Some(PinSpec::new("error", "Error")),
        1,
        1,
    );
    let wrapper = graph_bound_node("wrapper", spec, inner);
    let ret = return_value_node();
    let graph = input_graph(
        vec![start_node(), wrapper, ret],
        vec![
            bwire("w-sw", PinKind::Exec, "start", 0, "wrapper", 0),
            bwire("w-wr", PinKind::Exec, "wrapper", 1, "ret", 0),
            bwire("w-wd", PinKind::Data, "wrapper", 1, "ret", 0),
        ],
    );
    let result = run_graph(&graph, &[], RunOptions::new()).unwrap();
    let error = &result.outputs[0];
    assert_eq!(error["category"], "boundary");
    assert_eq!(error["code"], "input.missing");
    assert_eq!(error["blame"]["node"], "inner-start");
    assert_eq!(error["blame"]["pin"], "x");
}

#[test]
fn builtin_contract_violations_are_structured_boundary_errors() {
    init_test_cache();

    // branch condition non-bool (bypassing static pin coercion with Value pin).
    let branch = bnode(
        "branch",
        "branch",
        None,
        vec![exec_binding("b-in", 0, false)],
        vec![
            exec_binding("b-out-0", 0, false),
            exec_binding("b-out-1", 1, false),
        ],
        vec![data_binding("b-condition", "condition", 0, "Value")],
        vec![],
        false,
    );
    let graph = input_graph(
        vec![start_node(), branch, literal_node("lit", "'yes'", "Value")],
        vec![
            bwire("w-sb", PinKind::Exec, "start", 0, "branch", 0),
            bwire("w-c", PinKind::Data, "lit", 0, "branch", 0),
        ],
    );
    let error = run_graph(&graph, &[], RunOptions::new()).unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Boundary);
    assert_eq!(structured.code, "type.mismatch");
    let blame = structured.blame.as_ref().unwrap();
    assert_eq!(blame.side, "target");
    assert_eq!(blame.node, "branch");
    assert_eq!(blame.pin.as_deref(), Some("condition"));
    assert!(structured.message.contains("must be bool"));

    // break_tuple non-list input.
    let break_tuple = bnode(
        "break_tuple",
        "break_tuple",
        None,
        vec![],
        vec![],
        vec![data_binding("bt-tuple", "tuple", 0, "Value")],
        vec![
            data_binding("bt-a", "a", 0, "Value"),
            data_binding("bt-b", "b", 1, "Value"),
        ],
        false,
    );
    let consumer = bnode(
        "consumer",
        "consumer",
        None,
        vec![exec_binding("c-in", 0, false)],
        vec![exec_binding("c-out", 0, false)],
        vec![data_binding("c-x", "x", 0, "Value")],
        vec![data_binding("c-r", "result", 0, "Value")],
        false,
    );
    let graph = input_graph(
        vec![
            start_node(),
            break_tuple,
            literal_node("lit", "5", "Value"),
            consumer,
        ],
        vec![
            bwire("w-sc", PinKind::Exec, "start", 0, "consumer", 0),
            bwire("w-in", PinKind::Data, "lit", 0, "break_tuple", 0),
            bwire("w-out", PinKind::Data, "break_tuple", 0, "consumer", 0),
        ],
    );
    let error = run_graph(&graph, &[], RunOptions::new()).unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Boundary);
    assert_eq!(structured.code, "type.mismatch");
    let blame = structured.blame.as_ref().unwrap();
    assert_eq!(blame.node, "break_tuple");
    assert_eq!(blame.pin.as_deref(), Some("tuple"));

    // break_tuple too few values.
    let break_tuple2 = bnode(
        "break_tuple",
        "break_tuple",
        None,
        vec![],
        vec![],
        vec![data_binding("bt-tuple", "tuple", 0, "Value")],
        vec![
            data_binding("bt-a", "a", 0, "Value"),
            data_binding("bt-b", "b", 1, "Value"),
        ],
        false,
    );
    let consumer2 = bnode(
        "consumer",
        "consumer",
        None,
        vec![exec_binding("c-in", 0, false)],
        vec![exec_binding("c-out", 0, false)],
        vec![data_binding("c-x", "x", 0, "Value")],
        vec![],
        false,
    );
    let graph = input_graph(
        vec![
            start_node(),
            break_tuple2,
            literal_node("lit", "[1]", "Value"),
            consumer2,
        ],
        vec![
            bwire("w-sc", PinKind::Exec, "start", 0, "consumer", 0),
            bwire("w-in", PinKind::Data, "lit", 0, "break_tuple", 0),
            bwire("w-out", PinKind::Data, "break_tuple", 0, "consumer", 0),
        ],
    );
    let error = run_graph(&graph, &[], RunOptions::new()).unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Boundary);
    assert_eq!(structured.code, "type.mismatch");
    assert_eq!(
        structured.blame.as_ref().unwrap().pin.as_deref(),
        Some("tuple")
    );

    // var_set coercion failure.
    let mut var_set = bnode(
        "set",
        "var_set",
        None,
        vec![exec_binding("set-in", 0, false)],
        vec![exec_binding("set-out", 0, false)],
        vec![data_binding("set-value", "value", 0, "Value")],
        vec![],
        false,
    );
    var_set.variable_name = Some("count".to_string());
    let graph = BoundGraph {
        nodes: vec![
            start_node(),
            var_set,
            literal_node("lit", "'oops'", "Value"),
        ],
        wires: vec![
            bwire("w-ss", PinKind::Exec, "start", 0, "set", 0),
            bwire("w-val", PinKind::Data, "lit", 0, "set", 0),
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
    let error = run_graph(&graph, &[], RunOptions::new()).unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Boundary);
    assert_eq!(structured.code, "type.mismatch");
    let blame = structured.blame.as_ref().unwrap();
    assert_eq!(blame.side, "target");
    assert_eq!(blame.node, "set");
    assert_eq!(blame.pin.as_deref(), Some("value"));

    // add_to_queue wrong input type.
    let var = queue_var_node("var", "jobs", "queue<Value>");
    let add = add_node("add");
    let ret = return_value_node();
    let graph = BoundGraph {
        nodes: vec![
            start_node(),
            var,
            add,
            ret,
            literal_node("queue_lit", "7", "Value"),
            literal_node("item_lit", "1", "Value"),
        ],
        wires: vec![
            bwire("w-sa", PinKind::Exec, "start", 0, "add", 0),
            bwire("w-ae", PinKind::Exec, "add", 1, "ret", 0),
            bwire("w-ad", PinKind::Data, "add", 0, "ret", 0),
            bwire("w-q", PinKind::Data, "queue_lit", 0, "add", 0),
            bwire("w-i", PinKind::Data, "item_lit", 0, "add", 1),
        ],
        variables: vec![queue_var("jobs", "Value", 4)],
        local_signals: Vec::new(),
    };
    let result = run_graph(&graph, &[], RunOptions::new()).unwrap();
    let error = &result.outputs[0];
    assert_eq!(error["category"], "boundary", "{error}");
    assert_eq!(error["code"], "type.mismatch", "{error}");
    assert_eq!(error["blame"]["node"], "add");
    assert_eq!(error["blame"]["pin"], "queue");

    // close_queue wrong input type.
    let var = queue_var_node("var", "jobs", "queue<Value>");
    let close = close_node("close");
    let ret = return_value_node();
    let graph = BoundGraph {
        nodes: vec![
            start_node(),
            var,
            close,
            ret,
            literal_node("queue_lit", "7", "Value"),
        ],
        wires: vec![
            bwire("w-sc", PinKind::Exec, "start", 0, "close", 0),
            bwire("w-ce", PinKind::Exec, "close", 1, "ret", 0),
            bwire("w-cd", PinKind::Data, "close", 0, "ret", 0),
            bwire("w-q", PinKind::Data, "queue_lit", 0, "close", 0),
        ],
        variables: vec![queue_var("jobs", "Value", 4)],
        local_signals: Vec::new(),
    };
    let result = run_graph(&graph, &[], RunOptions::new()).unwrap();
    let error = &result.outputs[0];
    assert_eq!(error["category"], "boundary", "{error}");
    assert_eq!(error["code"], "type.mismatch", "{error}");
    assert_eq!(error["blame"]["node"], "close");
    assert_eq!(error["blame"]["pin"], "queue");
}

#[test]
fn nominal_types_work_in_defaults_varset_and_builtin_boundaries() {
    init_test_cache();
    let tmp = TempDir::new();
    let mut registry = NominalRegistry::new();
    registry
        .declare_record(
            "Point",
            Vec::new(),
            [("x", TypeSpec::Int), ("y", TypeSpec::Int)],
        )
        .unwrap();
    let dummy_spec = {
        let mut spec = python_spec(
            tmp.path(),
            "dummy_types",
            "def dummy_types():\n    return 0\n",
            vec![],
            vec![PinSpec::new("result", "int")],
            0,
            0,
        );
        spec.types = registry.clone();
        spec
    };
    let dummy = bnode(
        "dummy",
        "dummy_types",
        Some(dummy_spec),
        vec![],
        vec![],
        vec![],
        vec![data_binding("dummy-result", "result", 0, "int")],
        false,
    );

    // Default value on a nominal pin is parsed/coerced with the activation registry.
    let default_map = CanonicalValue::Map(
        [
            ("x".to_string(), CanonicalValue::Int(1)),
            ("y".to_string(), CanonicalValue::Int(2)),
        ]
        .into_iter()
        .collect(),
    );
    let mut echo_spec = python_spec(
        tmp.path(),
        "echo_point",
        "def echo_point(p):\n    return p['x'] + p['y'] + 1\n",
        vec![PinSpec::new("p", "Point")],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    echo_spec.inputs[0].has_default = true;
    echo_spec.outputs[0].has_default = false;
    echo_spec.types = registry.clone();
    let mut echo = event_node("echo", &echo_spec);
    echo.data_inputs[0].has_default = true;
    echo.data_inputs[0].default = Some(default_map.clone());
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
        vec![start_node(), dummy.clone(), echo, ret],
        vec![
            bwire("w-se", PinKind::Exec, "start", 0, "echo", 0),
            bwire("w-er", PinKind::Exec, "echo", 0, "ret", 0),
            bwire("w-ed", PinKind::Data, "echo", 0, "ret", 0),
        ],
    );
    let result = run_graph(&graph, &[], RunOptions::new()).unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(4)]);

    // Start input + var_set nominal coercion.
    let mut var_set = bnode(
        "set",
        "var_set",
        None,
        vec![exec_binding("set-in", 0, false)],
        vec![exec_binding("set-out", 0, false)],
        vec![data_binding("set-value", "value", 0, "Point")],
        vec![data_binding("set-result", "result", 0, "Point")],
        false,
    );
    var_set.variable_name = Some("pt".to_string());
    let mut start_point = start_node();
    start_point.data_outputs = vec![data_binding("start-pt", "pt", 0, "Point")];
    let ret_point = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("ret-in", 0, false)],
        vec![],
        vec![data_binding("ret-result", "result", 0, "Point")],
        vec![],
        false,
    );
    let graph = BoundGraph {
        nodes: vec![start_point, dummy.clone(), var_set, ret_point],
        wires: vec![
            bwire("w-ss", PinKind::Exec, "start", 0, "set", 0),
            bwire("w-sr", PinKind::Exec, "set", 0, "ret", 0),
            bwire("w-sp", PinKind::Data, "start", 0, "set", 0),
            bwire("w-sd", PinKind::Data, "set", 0, "ret", 0),
        ],
        variables: vec![GraphVariable {
            id: "v-pt".to_string(),
            name: "pt".to_string(),
            r#type: "Point".to_string(),
            capacity: 64,
            kind: "value".to_string(),
            on_full: "error".to_string(),
            language: None,
            declared_type: None,
            initial_value: Some(default_map.clone()),
            element_type: None,
            element_spec: None,
        }],
        local_signals: Vec::new(),
    };
    let point_input = CanonicalValue::Map(
        [
            ("x".to_string(), CanonicalValue::Int(3)),
            ("y".to_string(), CanonicalValue::Int(4)),
        ]
        .into_iter()
        .collect(),
    );
    let result = run_graph(
        &graph,
        std::slice::from_ref(&point_input),
        RunOptions::new(),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!({"x": 3, "y": 4})]);

    // Invalid nominal var_set value fails with a structured boundary error.
    let mut var_set_bad = bnode(
        "set",
        "var_set",
        None,
        vec![exec_binding("set-in", 0, false)],
        vec![exec_binding("set-out", 0, false)],
        vec![data_binding("set-value", "value", 0, "Value")],
        vec![],
        false,
    );
    var_set_bad.variable_name = Some("pt".to_string());
    let graph = BoundGraph {
        nodes: vec![
            start_node(),
            dummy.clone(),
            var_set_bad,
            literal_node("bad", "{'x': 1}", "Value"),
        ],
        wires: vec![
            bwire("w-ss", PinKind::Exec, "start", 0, "set", 0),
            bwire("w-val", PinKind::Data, "bad", 0, "set", 0),
        ],
        variables: vec![GraphVariable {
            id: "v-pt".to_string(),
            name: "pt".to_string(),
            r#type: "Point".to_string(),
            capacity: 64,
            kind: "value".to_string(),
            on_full: "error".to_string(),
            language: None,
            declared_type: None,
            initial_value: Some(default_map),
            element_type: None,
            element_spec: None,
        }],
        local_signals: Vec::new(),
    };
    let error = run_graph(&graph, &[], RunOptions::new()).unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Boundary);
    assert_eq!(structured.code, "type.mismatch");
    assert_eq!(structured.blame.as_ref().unwrap().node, "set");
    assert_eq!(
        structured.blame.as_ref().unwrap().pin.as_deref(),
        Some("value")
    );

    // queue<Point> coercion uses the activation nominal registry.
    let var = queue_var_node("var", "pts", "queue<Point>");
    let add = add_node("add");
    let graph = BoundGraph {
        nodes: vec![
            start_node(),
            dummy.clone(),
            var,
            add,
            literal_node("pt_lit", "{'x': 5, 'y': 6}", "Value"),
        ],
        wires: vec![
            bwire("w-sa", PinKind::Exec, "start", 0, "add", 0),
            bwire("w-v", PinKind::Data, "var", 0, "add", 0),
            bwire("w-l", PinKind::Data, "pt_lit", 0, "add", 1),
        ],
        variables: vec![GraphVariable {
            id: "v-pts".to_string(),
            name: "pts".to_string(),
            r#type: "queue<Point>".to_string(),
            capacity: 4,
            kind: "queue".to_string(),
            on_full: "error".to_string(),
            language: None,
            declared_type: None,
            initial_value: None,
            element_type: None,
            element_spec: None,
        }],
        local_signals: Vec::new(),
    };
    let result = run_graph(&graph, &[], RunOptions::new()).unwrap();
    assert!(result.outputs.is_empty());
    // Invalid queue item is rejected with structured boundary details.
    let var = queue_var_node("var", "pts", "queue<Point>");
    let add = add_node("add");
    let ret = return_value_node();
    let graph = BoundGraph {
        nodes: vec![
            start_node(),
            dummy,
            var,
            add,
            ret,
            literal_node("bad_lit", "'nope'", "Value"),
        ],
        wires: vec![
            bwire("w-sa", PinKind::Exec, "start", 0, "add", 0),
            bwire("w-ae", PinKind::Exec, "add", 1, "ret", 0),
            bwire("w-ad", PinKind::Data, "add", 0, "ret", 0),
            bwire("w-v", PinKind::Data, "var", 0, "add", 0),
            bwire("w-l", PinKind::Data, "bad_lit", 0, "add", 1),
        ],
        variables: vec![GraphVariable {
            id: "v-pts".to_string(),
            name: "pts".to_string(),
            r#type: "queue<Point>".to_string(),
            capacity: 4,
            kind: "queue".to_string(),
            on_full: "error".to_string(),
            language: None,
            declared_type: None,
            initial_value: None,
            element_type: None,
            element_spec: None,
        }],
        local_signals: Vec::new(),
    };
    let result = run_graph(&graph, &[], RunOptions::new()).unwrap();
    let error = &result.outputs[0];
    assert_eq!(error["category"], "boundary");
    assert_eq!(error["code"], "type.mismatch");
    assert_eq!(error["blame"]["node"], "add");
    assert_eq!(error["blame"]["pin"], "item");
}

#[test]
fn session_teardown_kills_worker_blocked_on_large_frame_write() {
    init_test_cache();
    let tmp = TempDir::new();
    let pid_file = tmp.path().join("blocked-worker-pid");
    let pid_repr = serde_json::to_string(pid_file.to_str().unwrap()).unwrap();
    let shell = write_fake_worker(
        &tmp,
        "blocked-write.sh",
        &format!("#!/bin/sh\necho $$ > {pid_repr}\nexec sleep 30\n"),
    );
    let env_key = "SABER_WORKER_BLOCKED_WRITE";
    std::env::set_var(env_key, &shell);
    let script = write_fake_worker(&tmp, "blocked.py", "def blocked(ctx):\n    pass\n");
    let mut spec = event_spec(
        &tmp,
        "blocked",
        "def blocked(ctx):\n    pass\n",
        vec![PinSpec::new("payload", "string")],
        vec![],
        2,
        1,
        &["start", "wake"],
        &["end"],
        None,
    );
    spec.language = Some("blocked-write".to_string());
    spec.script = Some(script);
    let component = event_node("blocked", &spec);
    let mut start = start_node();
    start.data_outputs = vec![data_binding("start-payload", "payload", 0, "string")];
    let graph = input_graph(
        vec![start, component],
        vec![
            bwire("w-sc", PinKind::Exec, "start", 0, "blocked", 0),
            bwire("w-data", PinKind::Data, "start", 0, "blocked", 0),
        ],
    );
    let large = CanonicalValue::String("x".repeat(300_000));
    let started = Instant::now();
    let error = run_graph(
        &graph,
        &[large],
        RunOptions::new().with_timeout(Duration::from_millis(200)),
    )
    .unwrap_err();
    std::env::remove_var(env_key);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "teardown blocked joining manager: {:?}",
        started.elapsed()
    );
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Timeout);
    let pid: u32 = fs::read_to_string(&pid_file)
        .expect("blocked worker should have started and written its pid")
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
    assert!(gone, "blocked worker process {pid} was not killed promptly");
}
