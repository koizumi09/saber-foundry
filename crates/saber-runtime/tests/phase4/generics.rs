use super::*;
use saber_runtime::ErrorCategory;
use serde_json::json;

use saber_compiler::bind::bind_graph;
use saber_compiler::catalog::load_catalog;
use saber_wire::CanonicalValue;

fn write_catalog(tmp: &TempDir) -> indexmap::IndexMap<String, NodeSpec> {
    let catalog = json!({
        "version": 1,
        "nodes": {
            "value.as": {
                "kind": "primitive",
                "intrinsic": "value.as",
                "exec": {"in": 0, "out": 0},
                "typeParams": ["T"],
                "inputs": [{"name": "value", "type": "Value"}],
                "outputs": [{"name": "value", "type": "T"}]
            },
            "list.get": {
                "kind": "primitive",
                "intrinsic": "list.get",
                "exec": {"in": 0, "out": 0},
                "typeParams": ["T"],
                "inputs": [
                    {"name": "list", "type": "list<T>"},
                    {"name": "index", "type": "int"}
                ],
                "outputs": [{"name": "value", "type": "T"}]
            }
        }
    });
    let path = tmp.path().join(".saber");
    fs::write(&path, serde_json::to_string_pretty(&catalog).unwrap()).unwrap();
    load_catalog(&path).unwrap().nodes
}

fn runtime_pin(id: &str, kind: &str, side: &str, label: Option<&str>) -> serde_json::Value {
    json!({
        "id": id,
        "node_id": "n",
        "kind": kind,
        "side": side,
        "center": {"x": 0.0, "y": 0.0},
        "label": label,
        "label_id": null
    })
}

fn runtime_node(id: &str, title: &str, mut pins: Vec<serde_json::Value>) -> serde_json::Value {
    // Normalize pin node_id to the owning node.
    for pin in &mut pins {
        pin["node_id"] = json!(id);
    }
    json!({
        "id": id,
        "title": title,
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right",
        "direction_arrow_id": "dir",
        "pins": pins,
        "config": null
    })
}

fn start_node(labels: &[&str]) -> serde_json::Value {
    let mut pins = vec![runtime_pin("start-exec", "exec", "output", None)];
    for (index, label) in labels.iter().enumerate() {
        let id = format!("start-data-{index}");
        pins.push(runtime_pin(&id, "data", "output", Some(label)));
    }
    runtime_node("start", "start", pins)
}

fn return_node(label: &str) -> serde_json::Value {
    runtime_node(
        "ret",
        "return",
        vec![
            runtime_pin("ret-exec", "exec", "input", None),
            runtime_pin("ret-data", "data", "input", Some(label)),
        ],
    )
}

fn wire(id: &str, source: &str, target: &str) -> serde_json::Value {
    json!({"id": id, "source_pin_id": source, "target_pin_id": target})
}

fn spatial(
    nodes: Vec<serde_json::Value>,
    wires: Vec<serde_json::Value>,
) -> saber_compiler::extract::SpatialGraph {
    serde_json::from_value(json!({"nodes": nodes, "wires": wires})).unwrap()
}

#[test]
fn compiler_specialized_value_as_overrides_runtime_tag_fallback() {
    init_test_cache();
    let tmp = TempDir::new();
    let catalog = write_catalog(&tmp);
    let spatial = spatial(
        vec![
            start_node(&["x: Value"]),
            runtime_node(
                "cast",
                "value.as",
                vec![
                    runtime_pin("cast-in", "data", "input", Some("value")),
                    runtime_pin("cast-out", "data", "output", Some("value")),
                ],
            ),
            return_node("out: int"),
        ],
        vec![
            wire("w-exec", "start-exec", "ret-exec"),
            wire("w-in", "start-data-0", "cast-in"),
            wire("w-out", "cast-out", "ret-data"),
        ],
    );
    let binding = bind_graph(
        &spatial, &catalog, None, None, None, None, None, false, None,
    );
    assert!(binding.ok(), "{:?}", binding.diagnostics);
    let graph = binding.graph.unwrap();
    let cast = graph.nodes.iter().find(|node| node.id == "cast").unwrap();
    assert_eq!(cast.type_args.get("T").map(String::as_str), Some("int"));
    assert_eq!(
        cast.definition.as_ref().unwrap().outputs[0].type_name,
        "int"
    );

    // String input: compiler-specialized T=int forces checked cast failure
    // instead of the runtime Value tag fallback succeeding on a string.
    let error = run_graph(
        &graph,
        &[CanonicalValue::String("not an int".to_string())],
        RunOptions::new(),
    )
    .expect_err("value.as<int> must reject a string");
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Invocation);
    assert_eq!(structured.code, "value.cast");
    let details = structured.details.expect("cast details");
    assert_eq!(details["expected"], "int");
    assert_eq!(details["actual"], "string");

    // Int input succeeds and yields the typed int output.
    let result = run_graph(&graph, &[CanonicalValue::Int(41)], RunOptions::new()).unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(41)]);
}

#[test]
fn compiler_specialized_list_get_yields_typed_int_output() {
    init_test_cache();
    let tmp = TempDir::new();
    let catalog = write_catalog(&tmp);
    let spatial = spatial(
        vec![
            start_node(&["xs: list<int>", "idx: int"]),
            runtime_node(
                "get",
                "list.get",
                vec![
                    runtime_pin("get-in-list", "data", "input", Some("list")),
                    runtime_pin("get-in-index", "data", "input", Some("index")),
                    runtime_pin("get-out-value", "data", "output", Some("value")),
                ],
            ),
            return_node("out: int"),
        ],
        vec![
            wire("w-exec", "start-exec", "ret-exec"),
            wire("w-list", "start-data-0", "get-in-list"),
            wire("w-index", "start-data-1", "get-in-index"),
            wire("w-out", "get-out-value", "ret-data"),
        ],
    );
    let binding = bind_graph(
        &spatial, &catalog, None, None, None, None, None, false, None,
    );
    assert!(binding.ok(), "{:?}", binding.diagnostics);
    let graph = binding.graph.unwrap();
    let get = graph.nodes.iter().find(|node| node.id == "get").unwrap();
    assert_eq!(get.type_args.get("T").map(String::as_str), Some("int"));
    assert_eq!(get.data_inputs[0].type_name, "list<int>");
    assert_eq!(get.data_outputs[0].type_name, "int");

    let result = run_graph(
        &graph,
        &[
            CanonicalValue::List(vec![CanonicalValue::Int(10), CanonicalValue::Int(20)]),
            CanonicalValue::Int(1),
        ],
        RunOptions::new(),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(20)]);
}

fn dynamic_chain_graph(
    producer: NodeSpec,
    consumer: NodeSpec,
    producer_output_type: &str,
    consumer_input_type: &str,
    consumer_output_type: &str,
) -> BoundGraph {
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
    let producer_name = producer.name.clone();
    let producer_node = bnode(
        "producer",
        &producer_name,
        Some(producer),
        vec![exec_binding("p-in", 0, false)],
        vec![exec_binding("p-out", 0, false)],
        vec![],
        vec![data_binding(
            "p-value",
            "value",
            0,
            producer_output_type,
        )],
        false,
    );
    let consumer_name = consumer.name.clone();
    let consumer_node = bnode(
        "consumer",
        &consumer_name,
        Some(consumer),
        vec![exec_binding("c-in", 0, false)],
        vec![exec_binding("c-out", 0, false)],
        vec![data_binding("c-x", "x", 0, consumer_input_type)],
        vec![data_binding(
            "c-result",
            "result",
            0,
            consumer_output_type,
        )],
        false,
    );
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("r-in", 0, false)],
        vec![],
        vec![data_binding(
            "r-result",
            "result",
            0,
            consumer_output_type,
        )],
        vec![],
        false,
    );
    input_graph(
        vec![start, producer_node, consumer_node, ret],
        vec![
            bwire("w-sp", PinKind::Exec, "start", 0, "producer", 0),
            bwire("w-pc", PinKind::Exec, "producer", 0, "consumer", 0),
            bwire("w-cr", PinKind::Exec, "consumer", 0, "ret", 0),
            bwire("w-data", PinKind::Data, "producer", 0, "consumer", 0),
            bwire("w-out", PinKind::Data, "consumer", 0, "ret", 0),
        ],
    )
}

#[test]
fn dynamic_output_to_concrete_python_input_coerces_or_fails_before_execution() {
    init_test_cache();
    let tmp = TempDir::new();

    // dynamic int output -> concrete float Python input widens to float.
    let producer = python_spec(
        tmp.path(),
        "produce",
        "def produce():\n    return 2\n",
        vec![],
        vec![PinSpec::new("value", "dynamic")],
        1,
        1,
    );
    let consumer = python_spec(
        tmp.path(),
        "consume_float",
        "def consume_float(x):\n    assert isinstance(x, float), type(x).__name__\n    return x\n",
        vec![PinSpec::new("x", "float")],
        vec![PinSpec::new("result", "float")],
        1,
        1,
    );
    let graph = dynamic_chain_graph(producer, consumer, "dynamic", "float", "float");
    let result = run_graph(&graph, &[], RunOptions::new()).unwrap();
    assert_eq!(result.outputs, vec![json!(2.0)]);

    // Wrong runtime type fails at the target boundary before the target body
    // runs, with expected/actual/path and wire attribution details.
    let producer_wrong = python_spec(
        tmp.path(),
        "produce_wrong",
        "def produce_wrong():\n    return 'nope'\n",
        vec![],
        vec![PinSpec::new("value", "dynamic")],
        1,
        1,
    );
    let consumer_guard = python_spec(
        tmp.path(),
        "consume_int",
        "def consume_int(x):\n    raise AssertionError('consumer must not execute')\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let graph = dynamic_chain_graph(producer_wrong, consumer_guard, "dynamic", "int", "int");
    let error = run_graph(&graph, &[], RunOptions::new()).unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Boundary);
    assert_eq!(structured.code, "type.mismatch");
    let blame = structured.blame.clone().unwrap();
    assert_eq!(blame.side, "target");
    assert_eq!(blame.node, "consumer");
    assert_eq!(blame.pin.as_deref(), Some("x"));
    let details = structured.details.clone().expect("boundary details");
    assert_eq!(details["expected"], "int");
    assert_eq!(details["actual"], "string");
    assert!(details["path"]
        .as_str()
        .unwrap()
        .contains("input 'x' of node 'consumer'"));
    assert_eq!(details["wireId"], "w-data");
    assert_eq!(details["sourceNodeId"], "producer");
    assert_eq!(details["targetNodeId"], "consumer");
    assert_eq!(details["sourcePort"], 0);
    assert_eq!(details["targetPort"], 0);
}

#[test]
fn dynamic_output_to_nominal_python_input_validates_structure_at_runtime() {
    init_test_cache();
    let tmp = TempDir::new();
    let mut registry = saber_compiler::catalog::NominalRegistry::new();
    registry
        .declare_record(
            "Point",
            Vec::new(),
            [("x", saber_wire::TypeSpec::Int), ("y", saber_wire::TypeSpec::Float)],
        )
        .unwrap();
    let build_consumer = |name: &str| {
        let mut spec = python_spec(
            tmp.path(),
            name,
            &format!("def {name}(p):\n    return p['x']\n"),
            vec![PinSpec::new("x", "Point")],
            vec![PinSpec::new("result", "int")],
            1,
            1,
        );
        spec.types = registry.clone();
        spec
    };
    let producer_ok = python_spec(
        tmp.path(),
        "produce_point",
        "def produce_point():\n    return {'x': 1, 'y': 2}\n",
        vec![],
        vec![PinSpec::new("value", "dynamic")],
        1,
        1,
    );
    let graph = dynamic_chain_graph(
        producer_ok,
        build_consumer("consume_point"),
        "dynamic",
        "Point",
        "int",
    );
    let result = run_graph(&graph, &[], RunOptions::new()).unwrap();
    assert_eq!(result.outputs, vec![json!(1)]);

    let producer_bad = python_spec(
        tmp.path(),
        "produce_bad_point",
        "def produce_bad_point():\n    return {'x': 1}\n",
        vec![],
        vec![PinSpec::new("value", "dynamic")],
        1,
        1,
    );
    let graph = dynamic_chain_graph(
        producer_bad,
        build_consumer("consume_bad_point"),
        "dynamic",
        "Point",
        "int",
    );
    let error = run_graph(&graph, &[], RunOptions::new()).unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Boundary);
    assert_eq!(structured.code, "type.mismatch");
    assert!(structured.message.contains("missing"), "{}", structured.message);
    let details = structured.details.clone().expect("nominal boundary details");
    assert_eq!(details["expected"], "Point");
    assert_eq!(details["actual"], "map");
    assert_eq!(details["wireId"], "w-data");
}

#[test]
fn generic_node_bound_by_concrete_wire_checks_dynamic_edge_at_runtime() {
    init_test_cache();
    let tmp = TempDir::new();
    fs::write(
        tmp.path().join("produce_int.py"),
        "def produce_int():\n    return 2\n",
    )
    .unwrap();
    fs::write(
        tmp.path().join("produce_str.py"),
        "def produce_str():\n    return 'bad'\n",
    )
    .unwrap();
    fs::write(
        tmp.path().join("pair.py"),
        "def pair_dynamic(a, b):\n    return a + b\n",
    )
    .unwrap();
    let catalog_json = json!({
        "version": 1,
        "nodes": {
            "produce_int": {
                "language": "python", "languageVersion": "3.14", "script": "produce_int.py",
                "exec": {"in": 0, "out": 0},
                "inputs": [],
                "outputs": [{"name": "value", "type": "dynamic"}]
            },
            "produce_str": {
                "language": "python", "languageVersion": "3.14", "script": "produce_str.py",
                "exec": {"in": 0, "out": 0},
                "inputs": [],
                "outputs": [{"name": "value", "type": "dynamic"}]
            },
            "pair_dynamic": {
                "language": "python", "languageVersion": "3.14", "script": "pair.py",
                "exec": {"in": 0, "out": 0},
                "typeParams": ["T"],
                "inputs": [
                    {"name": "a", "type": "T"},
                    {"name": "b", "type": "T"}
                ],
                "outputs": [{"name": "result", "type": "T"}]
            }
        }
    });
    fs::write(
        tmp.path().join(".saber"),
        serde_json::to_string_pretty(&catalog_json).unwrap(),
    )
    .unwrap();
    let catalog = load_catalog(&tmp.path().join(".saber")).unwrap().nodes;

    let build_spatial = |source_title: &str| {
        spatial(
            vec![
                start_node(&["n: int"]),
                runtime_node(
                    "src",
                    source_title,
                    vec![runtime_pin("src-out", "data", "output", Some("value"))],
                ),
                runtime_node(
                    "pair",
                    "pair_dynamic",
                    vec![
                        runtime_pin("pair-a", "data", "input", Some("a")),
                        runtime_pin("pair-b", "data", "input", Some("b")),
                        runtime_pin("pair-result", "data", "output", Some("result")),
                    ],
                ),
                return_node("out: int"),
            ],
            vec![
                wire("w-exec", "start-exec", "ret-exec"),
                wire("w-b", "start-data-0", "pair-b"),
                wire("w-dyn", "src-out", "pair-a"),
                wire("w-out", "pair-result", "ret-data"),
            ],
        )
    };

    let spatial_ok = build_spatial("produce_int");
    let binding = bind_graph(
        &spatial_ok,
        &catalog,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(binding.ok(), "{:?}", binding.diagnostics);
    let graph = binding.graph.unwrap();
    let pair = graph.nodes.iter().find(|node| node.id == "pair").unwrap();
    assert_eq!(pair.type_args.get("T").map(String::as_str), Some("int"));
    assert_eq!(pair.data_inputs[0].type_name, "int");
    let result = run_graph(&graph, &[CanonicalValue::Int(1)], RunOptions::new()).unwrap();
    assert_eq!(result.outputs, vec![json!(3)]);

    let spatial_bad = build_spatial("produce_str");
    let binding = bind_graph(
        &spatial_bad,
        &catalog,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(binding.ok(), "{:?}", binding.diagnostics);
    let graph = binding.graph.unwrap();
    let error = run_graph(&graph, &[CanonicalValue::Int(1)], RunOptions::new()).unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Boundary);
    assert_eq!(structured.code, "type.mismatch");
    let details = structured.details.clone().expect("boundary details");
    assert_eq!(details["expected"], "int");
    assert_eq!(details["actual"], "string");
    assert_eq!(details["sourceNodeId"], "src");
    assert_eq!(details["targetNodeId"], "pair");
}
