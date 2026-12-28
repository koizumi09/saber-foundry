use super::*;
use saber_compiler::bind::{BindingResult, GraphSignature};

fn make_node(id: &str, title: &str, pins: Vec<Value>) -> Value {
    let mut node = node_graph(title, pins);
    node["id"] = json!(id);
    node
}

fn exec_in(id: &str, label: Option<&str>) -> Value {
    pin(id, "exec", "input", label)
}

fn exec_out(id: &str, label: Option<&str>) -> Value {
    pin(id, "exec", "output", label)
}

fn data_in(id: &str, label: &str) -> Value {
    pin(id, "data", "input", Some(label))
}

fn data_out(id: &str, label: &str) -> Value {
    pin(id, "data", "output", Some(label))
}

fn mk_wire(id: &str, source: &str, target: &str) -> Value {
    json!({"id": id, "source_pin_id": source, "target_pin_id": target})
}

fn make_spatial(nodes: Vec<Value>, wires: Vec<Value>) -> saber_compiler::extract::SpatialGraph {
    serde_json::from_value(json!({"nodes": nodes, "wires": wires})).unwrap()
}

fn custom_spec(
    name: &str,
    inputs: Vec<PinSpec>,
    outputs: Vec<PinSpec>,
    exec_in: usize,
    exec_out: usize,
) -> NodeSpec {
    spec(name, inputs, outputs, exec_in, exec_out, None)
}

fn generic_spec(name: &str, inputs: Vec<PinSpec>, outputs: Vec<PinSpec>) -> NodeSpec {
    let mut node = spec(name, inputs, outputs, 0, 0, None);
    node.type_params = vec!["T".to_string()];
    node
}

fn queue_add_node(id: &str) -> Value {
    make_node(
        id,
        "queue_add",
        vec![
            exec_in(&format!("{id}-in"), None),
            exec_out(&format!("{id}-out0"), Some("0")),
            exec_out(&format!("{id}-out1"), Some("1")),
            data_in(&format!("{id}-queue"), "queue"),
            data_in(&format!("{id}-callable"), "callable"),
            data_out(&format!("{id}-job"), "job"),
            data_out(&format!("{id}-error"), "error"),
        ],
    )
}

fn await_node(id: &str) -> Value {
    make_node(
        id,
        "await",
        vec![
            exec_in(&format!("{id}-in"), None),
            exec_out(&format!("{id}-out0"), Some("0")),
            exec_out(&format!("{id}-out1"), Some("1")),
            data_in(&format!("{id}-job"), "job"),
            data_out(&format!("{id}-result"), "result"),
            data_out(&format!("{id}-error"), "error"),
        ],
    )
}

fn fork_node(id: &str, outputs: usize) -> Value {
    let mut pins = vec![exec_in(&format!("{id}-in"), None)];
    for port in 0..outputs {
        pins.push(exec_out(
            &format!("{id}-out{port}"),
            Some(&port.to_string()),
        ));
    }
    make_node(id, "fork", pins)
}

fn join_node(id: &str, inputs: usize) -> Value {
    let mut pins = Vec::new();
    for port in 0..inputs {
        pins.push(exec_in(&format!("{id}-in{port}"), Some(&port.to_string())));
    }
    pins.push(exec_out(&format!("{id}-out"), None));
    make_node(id, "join", pins)
}

fn noop_node(id: &str) -> Value {
    make_node(
        id,
        "noop",
        vec![
            exec_in(&format!("{id}-in"), None),
            exec_out(&format!("{id}-out"), None),
        ],
    )
}

fn return_node(id: &str, data_labels: &[&str]) -> Value {
    let mut pins = vec![exec_in(&format!("{id}-in"), None)];
    for (index, label) in data_labels.iter().enumerate() {
        pins.push(data_in(&format!("{id}-data{index}"), label));
    }
    make_node(id, "return", pins)
}

fn bind_none_vars(
    spatial: &saber_compiler::extract::SpatialGraph,
    catalog: &indexmap::IndexMap<String, NodeSpec>,
    signature: Option<GraphSignature>,
) -> BindingResult {
    bind_graph(
        spatial, catalog, signature, None, None, None, None, false, None,
    )
}

fn graph_var(name: &str, type_name: &str) -> GraphVariable {
    GraphVariable {
        id: format!("v-{name}"),
        name: name.to_string(),
        r#type: type_name.to_string(),
        capacity: 64,
        kind: if type_name == "queue" {
            "queue".to_string()
        } else {
            "value".to_string()
        },
        on_full: "error".to_string(),
        language: None,
        declared_type: None,
        initial_value: None,
    }
}

#[test]
fn copy_immutable_and_shared_fanout_allowed() {
    // copy: int, immutable: string and list<int>.
    let mut catalog = indexmap::IndexMap::new();
    catalog.insert(
        "make_int".to_string(),
        custom_spec("make_int", vec![], vec![PinSpec::new("value", "int")], 0, 0),
    );
    catalog.insert(
        "use_int".to_string(),
        custom_spec("use_int", vec![PinSpec::new("x", "int")], vec![], 0, 0),
    );
    catalog.insert(
        "make_string".to_string(),
        custom_spec(
            "make_string",
            vec![],
            vec![PinSpec::new("value", "string")],
            0,
            0,
        ),
    );
    catalog.insert(
        "use_string".to_string(),
        custom_spec(
            "use_string",
            vec![PinSpec::new("s", "string")],
            vec![],
            0,
            0,
        ),
    );
    catalog.insert(
        "make_list".to_string(),
        custom_spec(
            "make_list",
            vec![],
            vec![PinSpec::new("value", "list<int>")],
            0,
            0,
        ),
    );
    catalog.insert(
        "use_list".to_string(),
        custom_spec(
            "use_list",
            vec![PinSpec::new("items", "list<int>")],
            vec![],
            0,
            0,
        ),
    );

    let spatial = make_spatial(
        vec![
            start_node(),
            make_node("make_int", "make_int", vec![data_out("mi-value", "value")]),
            make_node("use_int_a", "use_int", vec![data_in("uia-x", "x")]),
            make_node("use_int_b", "use_int", vec![data_in("uib-x", "x")]),
            make_node(
                "make_string",
                "make_string",
                vec![data_out("ms-value", "value")],
            ),
            make_node("use_str_a", "use_string", vec![data_in("usa-s", "s")]),
            make_node("use_str_b", "use_string", vec![data_in("usb-s", "s")]),
            make_node(
                "make_list",
                "make_list",
                vec![data_out("ml-value", "value")],
            ),
            make_node(
                "use_list_a",
                "use_list",
                vec![data_in("ula-items", "items")],
            ),
            make_node(
                "use_list_b",
                "use_list",
                vec![data_in("ulb-items", "items")],
            ),
        ],
        vec![
            mk_wire("w-int-a", "mi-value", "uia-x"),
            mk_wire("w-int-b", "mi-value", "uib-x"),
            mk_wire("w-str-a", "ms-value", "usa-s"),
            mk_wire("w-str-b", "ms-value", "usb-s"),
            mk_wire("w-list-a", "ml-value", "ula-items"),
            mk_wire("w-list-b", "ml-value", "ulb-items"),
        ],
    );
    let result = bind_none_vars(&spatial, &catalog, None);
    assert!(result.ok(), "{:?}", result.diagnostics);
    assert!(!result
        .diagnostics
        .iter()
        .any(|d| d.code.starts_with("ownership-")));

    // shared: queue handle fan-out is allowed.
    let mut variables = indexmap::IndexMap::new();
    variables.insert("queue".to_string(), graph_var("queue", "queue"));
    let var = json!({
        "id": "var", "title": "var",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [data_out("var-q", "queue")],
        "config": "{\"variable\":\"queue\"}"
    });
    let close_a = make_node(
        "close_a",
        "queue_close",
        vec![
            exec_in("close-a-in", None),
            exec_out("close-a-out", None),
            data_in("close-a-queue", "queue"),
        ],
    );
    let close_b = make_node(
        "close_b",
        "queue_close",
        vec![
            exec_in("close-b-in", None),
            exec_out("close-b-out", None),
            data_in("close-b-queue", "queue"),
        ],
    );
    let spatial = make_spatial(
        vec![start_node(), var, close_a, close_b],
        vec![
            mk_wire("w-q-a", "var-q", "close-a-queue"),
            mk_wire("w-q-b", "var-q", "close-b-queue"),
        ],
    );
    let empty_catalog = indexmap::IndexMap::new();
    let result = bind_graph(
        &spatial,
        &empty_catalog,
        None,
        None,
        Some(&variables),
        None,
        None,
        false,
        None,
    );
    assert!(result.ok(), "{:?}", result.diagnostics);
    assert!(!result
        .diagnostics
        .iter()
        .any(|d| d.code.starts_with("ownership-")));
}

#[test]
fn linear_job_fanout_rejected() {
    let spatial = make_spatial(
        vec![
            start_node(),
            queue_add_node("add"),
            await_node("a1"),
            await_node("a2"),
        ],
        vec![
            mk_wire("w-job-1", "add-job", "a1-job"),
            mk_wire("w-job-2", "add-job", "a2-job"),
        ],
    );
    let catalog = indexmap::IndexMap::new();
    let result = bind_none_vars(&spatial, &catalog, None);
    assert!(!result.ok());
    let fanout = result
        .diagnostics
        .iter()
        .find(|d| d.code == "ownership-fanout")
        .unwrap_or_else(|| panic!("missing ownership-fanout: {:?}", result.diagnostics));
    assert!(fanout.message.contains("linear"), "{}", fanout.message);
    assert!(fanout.message.contains("job"), "{}", fanout.message);
    assert!(
        fanout.message.contains("cannot fan out"),
        "{}",
        fanout.message
    );
    assert!(fanout.message.contains("a1"), "{}", fanout.message);
    assert!(fanout.message.contains("a2"), "{}", fanout.message);
    assert!(!result
        .diagnostics
        .iter()
        .any(|d| d.code == "job-multiple-consumers"));
}

#[test]
fn fork_capture_rejected_but_linear_within_branch_allowed() {
    let mut catalog = indexmap::IndexMap::new();
    catalog.insert(
        "noop".to_string(),
        custom_spec("noop", vec![], vec![], 1, 1),
    );

    // A job produced before fork and captured into branch 0 is rejected.
    let captured = make_spatial(
        vec![
            start_node(),
            queue_add_node("add"),
            fork_node("fork", 2),
            await_node("await1"),
            noop_node("other"),
            join_node("join", 2),
        ],
        vec![
            mk_wire("w-start-add", "start-exec", "add-in"),
            mk_wire("w-add-fork", "add-out0", "fork-in"),
            mk_wire("w-fork-await", "fork-out0", "await1-in"),
            mk_wire("w-fork-other", "fork-out1", "other-in"),
            mk_wire("w-await-join", "await1-out0", "join-in0"),
            mk_wire("w-other-join", "other-out", "join-in1"),
            mk_wire("w-add-job", "add-job", "await1-job"),
        ],
    );
    let result = bind_none_vars(&captured, &catalog, None);
    assert!(!result.ok());
    let capture = result
        .diagnostics
        .iter()
        .find(|d| d.code == "ownership-fork-capture")
        .unwrap_or_else(|| panic!("missing ownership-fork-capture: {:?}", result.diagnostics));
    assert!(capture.message.contains("linear"), "{}", capture.message);
    assert!(capture.message.contains("fork"), "{}", capture.message);

    // Producing and consuming a job within the same branch is allowed.
    let within_branch = make_spatial(
        vec![
            start_node(),
            fork_node("fork", 2),
            queue_add_node("add"),
            await_node("await1"),
            noop_node("other"),
            join_node("join", 2),
        ],
        vec![
            mk_wire("w-start-fork", "start-exec", "fork-in"),
            mk_wire("w-fork-add", "fork-out0", "add-in"),
            mk_wire("w-fork-other", "fork-out1", "other-in"),
            mk_wire("w-add-await", "add-out0", "await1-in"),
            mk_wire("w-await-join", "await1-out0", "join-in0"),
            mk_wire("w-other-join", "other-out", "join-in1"),
            mk_wire("w-add-job", "add-job", "await1-job"),
        ],
    );
    let result = bind_none_vars(&within_branch, &catalog, None);
    assert!(result.ok(), "{:?}", result.diagnostics);
    assert!(!result
        .diagnostics
        .iter()
        .any(|d| d.code.starts_with("ownership-")));

    // A branch-produced job escaping past the join is rejected.
    let escaping_join = make_spatial(
        vec![
            start_node(),
            fork_node("fork", 2),
            queue_add_node("add"),
            await_node("await1"),
            noop_node("other"),
            join_node("join", 2),
        ],
        vec![
            mk_wire("w-start-fork", "start-exec", "fork-in"),
            mk_wire("w-fork-add", "fork-out0", "add-in"),
            mk_wire("w-fork-other", "fork-out1", "other-in"),
            mk_wire("w-add-join", "add-out0", "join-in0"),
            mk_wire("w-other-join", "other-out", "join-in1"),
            mk_wire("w-join-await", "join-out", "await1-in"),
            mk_wire("w-add-job", "add-job", "await1-job"),
        ],
    );
    let result = bind_none_vars(&escaping_join, &catalog, None);
    assert!(!result.ok());
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.code == "ownership-join"),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn sequence_linear_flow_allowed() {
    let sequence = make_node(
        "seq",
        "sequence",
        vec![
            exec_in("seq-in", None),
            exec_out("seq-out0", Some("0")),
            exec_out("seq-out1", Some("1")),
        ],
    );
    let spatial = make_spatial(
        vec![
            start_node(),
            sequence,
            queue_add_node("add"),
            await_node("await1"),
        ],
        vec![
            mk_wire("w-start-seq", "start-exec", "seq-in"),
            mk_wire("w-seq-add", "seq-out0", "add-in"),
            mk_wire("w-seq-await", "seq-out1", "await1-in"),
            mk_wire("w-add-job", "add-job", "await1-job"),
        ],
    );
    let catalog = indexmap::IndexMap::new();
    let result = bind_none_vars(&spatial, &catalog, None);
    assert!(result.ok(), "{:?}", result.diagnostics);
    assert!(!result
        .diagnostics
        .iter()
        .any(|d| d.code.starts_with("ownership-")));
}

#[test]
fn graph_variables_reject_linear_and_nonshared_resources() {
    let spatial = make_spatial(vec![start_node()], vec![]);
    let catalog = indexmap::IndexMap::new();

    for bad_type in ["job", "callable"] {
        let mut variables = indexmap::IndexMap::new();
        variables.insert("bad".to_string(), graph_var("bad", bad_type));
        let result = bind_graph(
            &spatial,
            &catalog,
            None,
            None,
            Some(&variables),
            None,
            None,
            false,
            None,
        );
        assert!(!result.ok(), "type {bad_type} should be rejected");
        let diag = result
            .diagnostics
            .iter()
            .find(|d| d.code == "ownership-variable")
            .unwrap_or_else(|| {
                panic!(
                    "missing ownership-variable for {bad_type}: {:?}",
                    result.diagnostics
                )
            });
        assert!(diag.message.contains("graph variable"), "{}", diag.message);
        assert!(diag.message.contains(bad_type), "{}", diag.message);
    }

    let mut queue_vars = indexmap::IndexMap::new();
    queue_vars.insert("jobs".to_string(), graph_var("jobs", "queue"));
    let result = bind_graph(
        &spatial,
        &catalog,
        None,
        None,
        Some(&queue_vars),
        None,
        None,
        false,
        None,
    );
    assert!(result.ok(), "{:?}", result.diagnostics);

    // The .vars sidecar path rejects resource variables with the value-class diagnostic too.
    let tmp = TempDir::new();
    let graph = tmp.write("flow.excalidraw", "{}");
    tmp.write(
        "flow.vars",
        r#"{"version":1,"variables":[
            {"id":"v-job","name":"job","type":"job","initializer":{"kind":"value"}},
            {"id":"v-call","name":"call","type":"callable","initializer":{"kind":"value"}}
        ]}"#,
    );
    let (variables, diagnostics) = load_graph_variables(&graph);
    assert!(variables.is_empty());
    assert_eq!(
        diagnostics
            .iter()
            .filter(|d| d.code == "ownership-variable")
            .count(),
        2,
        "{diagnostics:?}"
    );
    assert!(diagnostics
        .iter()
        .all(|d| d.message.contains("graph variable") && d.message.contains("value class")));
}

#[test]
fn loop_back_edge_rejected_but_same_iteration_allowed() {
    // job produced by queue_add then awaited in the same iteration.
    let same_iteration = make_spatial(
        vec![start_node(), queue_add_node("add"), await_node("await1")],
        vec![
            mk_wire("w-start-add", "start-exec", "add-in"),
            mk_wire("w-add-await", "add-out0", "await1-in"),
            mk_wire("w-await-add", "await1-out0", "add-in"),
            mk_wire("w-add-job", "add-job", "await1-job"),
        ],
    );
    let catalog = indexmap::IndexMap::new();
    let result = bind_none_vars(&same_iteration, &catalog, None);
    assert!(result.ok(), "{:?}", result.diagnostics);
    assert!(!result
        .diagnostics
        .iter()
        .any(|d| d.code.starts_with("ownership-")));

    // await executes before queue_add in the cycle, so add-job crosses the
    // back-edge into the next iteration's await.
    let back_edge = make_spatial(
        vec![start_node(), await_node("await1"), queue_add_node("add")],
        vec![
            mk_wire("w-start-await", "start-exec", "await1-in"),
            mk_wire("w-await-add", "await1-out0", "add-in"),
            mk_wire("w-add-await", "add-out0", "await1-in"),
            mk_wire("w-add-job", "add-job", "await1-job"),
        ],
    );
    let result = bind_none_vars(&back_edge, &catalog, None);
    assert!(!result.ok());
    let diag = result
        .diagnostics
        .iter()
        .find(|d| d.code == "ownership-loop-backedge")
        .unwrap_or_else(|| panic!("missing ownership-loop-backedge: {:?}", result.diagnostics));
    assert!(diag.message.contains("linear"), "{}", diag.message);
    assert!(diag.message.contains("loop"), "{}", diag.message);
}

#[test]
fn linear_value_return_rejected() {
    let spatial = make_spatial(
        vec![
            start_node(),
            queue_add_node("add"),
            return_node("ret", &["result: job"]),
        ],
        vec![mk_wire("w-add-ret", "add-job", "ret-data0")],
    );
    let catalog = indexmap::IndexMap::new();
    let result = bind_none_vars(&spatial, &catalog, None);
    assert!(!result.ok());
    let diag = result
        .diagnostics
        .iter()
        .find(|d| d.code == "ownership-return")
        .unwrap_or_else(|| panic!("missing ownership-return: {:?}", result.diagnostics));
    assert!(diag.message.contains("linear"), "{}", diag.message);
    assert!(diag.message.contains("return"), "{}", diag.message);
}

#[test]
fn explicit_value_class_metadata_respected() {
    // Manually constructed pin metadata overrides the intrinsic type class so
    // the binder still enforces linear fan-out.
    let mut linear_output = PinSpec::new("value", "int");
    linear_output.value_class = Some("linear".to_string());
    let mut catalog = indexmap::IndexMap::new();
    catalog.insert(
        "make_linear".to_string(),
        custom_spec("make_linear", vec![], vec![linear_output], 0, 0),
    );
    catalog.insert(
        "use_int".to_string(),
        custom_spec("use_int", vec![PinSpec::new("x", "int")], vec![], 0, 0),
    );
    let spatial = make_spatial(
        vec![
            start_node(),
            make_node(
                "make_linear",
                "make_linear",
                vec![data_out("ml-value", "value")],
            ),
            make_node("use_a", "use_int", vec![data_in("ua-x", "x")]),
            make_node("use_b", "use_int", vec![data_in("ub-x", "x")]),
        ],
        vec![
            mk_wire("w-a", "ml-value", "ua-x"),
            mk_wire("w-b", "ml-value", "ub-x"),
        ],
    );
    let result = bind_none_vars(&spatial, &catalog, None);
    assert!(!result.ok());
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.code == "ownership-fanout" && d.message.contains("linear")),
        "{:?}",
        result.diagnostics
    );

    // Explicit metadata on a graph-interface input is propagated into start
    // node bindings and therefore blocks capture into a fork branch.
    catalog.insert(
        "noop".to_string(),
        custom_spec("noop", vec![], vec![], 1, 1),
    );
    catalog.insert(
        "use_int_exec".to_string(),
        custom_spec("use_int_exec", vec![PinSpec::new("x", "int")], vec![], 1, 1),
    );
    let mut interface_pin = PinSpec::new("x", "int");
    interface_pin.value_class = Some("linear".to_string());
    let signature = GraphSignature {
        inputs: vec![interface_pin],
        outputs: vec![],
    };
    let start_with_data = json!({
        "id": "start", "title": "start",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            exec_out("start-exec", None),
            data_out("start-x", "x")
        ],
        "config": null
    });
    let use_inside_branch = make_node(
        "use",
        "use_int_exec",
        vec![
            exec_in("use-in", None),
            exec_out("use-out", None),
            data_in("use-x", "x"),
        ],
    );
    let spatial = make_spatial(
        vec![
            start_with_data,
            fork_node("fork", 2),
            use_inside_branch,
            noop_node("other"),
            join_node("join", 2),
            return_node("ret", &[]),
        ],
        vec![
            mk_wire("w-start-fork", "start-exec", "fork-in"),
            mk_wire("w-fork-use", "fork-out0", "use-in"),
            mk_wire("w-fork-other", "fork-out1", "other-in"),
            mk_wire("w-use-join", "use-out", "join-in0"),
            mk_wire("w-other-join", "other-out", "join-in1"),
            mk_wire("w-join-ret", "join-out", "ret-in"),
            mk_wire("w-start-x", "start-x", "use-x"),
        ],
    );
    let result = bind_none_vars(&spatial, &catalog, Some(signature));
    assert!(!result.ok());
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.code == "ownership-fork-capture" && d.message.contains("linear")),
        "{:?}",
        result.diagnostics
    );

    // A .saber JSON catalog with explicit matching valueClass metadata loads
    // and binds cleanly when used in valid fan-out.
    let tmp = TempDir::new();
    tmp.write(
        "lib.py",
        "def make_string():\n    return \"x\"\n\ndef use_string(s):\n    return s\n",
    );
    let path = tmp.write_json(
        ".saber",
        &json!({
            "version": 1,
            "nodes": {
                "make_string": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 0, "out": 0},
                    "inputs": [],
                    "outputs": [{"name": "value", "type": "string", "valueClass": "immutable"}]
                },
                "use_string": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 0, "out": 0},
                    "inputs": [{"name": "s", "type": "string", "valueClass": "immutable"}],
                    "outputs": []
                }
            }
        }),
    );
    let file_catalog = load_catalog(&path).unwrap();
    let spatial = make_spatial(
        vec![
            start_node(),
            make_node(
                "make_string",
                "make_string",
                vec![data_out("ms-value", "value")],
            ),
            make_node("use_a", "use_string", vec![data_in("ua-s", "s")]),
            make_node("use_b", "use_string", vec![data_in("ub-s", "s")]),
        ],
        vec![
            mk_wire("w-a", "ms-value", "ua-s"),
            mk_wire("w-b", "ms-value", "ub-s"),
        ],
    );
    let result = bind_none_vars(&spatial, &file_catalog.nodes, None);
    assert!(result.ok(), "{:?}", result.diagnostics);
}

#[test]
fn unknown_generic_type_parameter_does_not_false_positive() {
    let mut catalog = indexmap::IndexMap::new();
    catalog.insert(
        "generic_make".to_string(),
        generic_spec("generic_make", vec![], vec![PinSpec::new("value", "T")]),
    );
    catalog.insert(
        "generic_use".to_string(),
        generic_spec("generic_use", vec![PinSpec::new("x", "T")], vec![]),
    );
    let spatial = make_spatial(
        vec![
            start_node(),
            make_node(
                "generic_make",
                "generic_make",
                vec![data_out("gm-value", "value")],
            ),
            make_node("use_a", "generic_use", vec![data_in("ua-x", "x")]),
            make_node("use_b", "generic_use", vec![data_in("ub-x", "x")]),
        ],
        vec![
            mk_wire("w-a", "gm-value", "ua-x"),
            mk_wire("w-b", "gm-value", "ub-x"),
        ],
    );
    let result = bind_none_vars(&spatial, &catalog, None);
    // Static monomorphization reports unresolved generic arguments at bind
    // time, but the ownership verifier stays conservative and emits no false
    // positive ownership diagnostics for the unresolved generic wiring.
    assert!(!result.ok());
    let unresolved = result
        .diagnostics
        .iter()
        .filter(|d| d.code == "generic-unresolved")
        .count();
    assert_eq!(unresolved, 3, "{:?}", result.diagnostics);
    assert!(!result
        .diagnostics
        .iter()
        .any(|d| d.code.starts_with("ownership-")));
}
