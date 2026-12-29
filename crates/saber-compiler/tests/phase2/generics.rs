use super::*;
use saber_compiler::bind::{BoundGraph, BoundNode};
use std::collections::BTreeMap;
use std::sync::Arc;

fn primitive_entry(
    intrinsic: &str,
    type_params: Vec<&str>,
    constraints: Value,
    inputs: Value,
    outputs: Value,
) -> Value {
    json!({
        "kind": "primitive",
        "intrinsic": intrinsic,
        "exec": {"in": 0, "out": 0},
        "typeParams": type_params,
        "typeConstraints": constraints,
        "inputs": inputs,
        "outputs": outputs
    })
}

fn floor_catalog() -> (TempDir, indexmap::IndexMap<String, NodeSpec>) {
    let tmp = TempDir::new();
    tmp.write(
        "lib.py",
        "def work(value):\n    return value\n\ndef echo(x):\n    return x\n\ndef boxed(value):\n    return value\n\ndef id(value):\n    return value\n",
    );
    let path = tmp.write_json(
        ".saber",
        &json!({
            "version": 1,
            "types": {
                "Box": {
                    "kind": "record",
                    "typeParams": ["T"],
                    "fields": [{"name": "value", "type": "T"}]
                }
            },
            "nodes": {
                "list.get": primitive_entry(
                    "list.get",
                    vec!["T"],
                    json!({}),
                    json!([
                        {"name": "list", "type": "list<T>"},
                        {"name": "index", "type": "int"}
                    ]),
                    json!([{"name": "value", "type": "T"}])
                ),
                "list.push": primitive_entry(
                    "list.push",
                    vec!["T"],
                    json!({}),
                    json!([
                        {"name": "list", "type": "list<T>"},
                        {"name": "value", "type": "T"}
                    ]),
                    json!([{"name": "list", "type": "list<T>"}])
                ),
                "map.get": primitive_entry(
                    "map.get",
                    vec!["T"],
                    json!({}),
                    json!([
                        {"name": "map", "type": "map<string, T>"},
                        {"name": "key", "type": "string"}
                    ]),
                    json!([{"name": "value", "type": "T"}])
                ),
                "map.has": primitive_entry(
                    "map.has",
                    vec!["T"],
                    json!({}),
                    json!([
                        {"name": "map", "type": "map<string, T>"},
                        {"name": "key", "type": "string"}
                    ]),
                    json!([{"name": "has", "type": "bool"}])
                ),
                "equal": primitive_entry(
                    "equal",
                    vec!["T"],
                    json!({}),
                    json!([
                        {"name": "left", "type": "T"},
                        {"name": "right", "type": "T"}
                    ]),
                    json!([{"name": "equal", "type": "bool"}])
                ),
                "less": primitive_entry(
                    "less",
                    vec!["T"],
                    json!({"T": ["int", "float", "string", "bytes"]}),
                    json!([
                        {"name": "left", "type": "T"},
                        {"name": "right", "type": "T"}
                    ]),
                    json!([{"name": "less", "type": "bool"}])
                ),
                "value.as": primitive_entry(
                    "value.as",
                    vec!["T"],
                    json!({}),
                    json!([{"name": "value", "type": "Value"}]),
                    json!([{"name": "value", "type": "T"}])
                ),
                "value.of": primitive_entry(
                    "value.of",
                    vec!["T"],
                    json!({}),
                    json!([{"name": "value", "type": "T"}]),
                    json!([{"name": "value", "type": "Value"}])
                ),
                "int.add": primitive_entry(
                    "int.add",
                    vec![],
                    json!({}),
                    json!([
                        {"name": "x", "type": "int"},
                        {"name": "y", "type": "int"}
                    ]),
                    json!([{"name": "sum", "type": "int"}])
                ),
                "boxed": {
                    "language": "python",
                    "languageVersion": "3.14",
                    "script": "lib.py",
                    "exec": {"in": 0, "out": 0},
                    "typeParams": ["T"],
                    "inputs": [{"name": "value", "type": "Box<T>"}],
                    "outputs": [{"name": "value", "type": "list<T>"}]
                },
                "id": {
                    "language": "python",
                    "languageVersion": "3.14",
                    "script": "lib.py",
                    "exec": {"in": 0, "out": 0},
                    "typeParams": ["T"],
                    "inputs": [{"name": "x", "type": "T"}],
                    "outputs": [{"name": "y", "type": "T"}]
                }
            }
        }),
    );
    let catalog = load_catalog(&path).unwrap();
    (tmp, catalog.nodes)
}

fn start_with_data(labels: &[&str]) -> Value {
    let mut pins = vec![pin("start-exec", "exec", "output", None)];
    for (index, label) in labels.iter().enumerate() {
        pins.push(pin(
            &format!("start-data-{index}"),
            "data",
            "output",
            Some(label),
        ));
    }
    let mut node = node_graph("start", pins);
    node["id"] = json!("start");
    node
}

fn data_node(id: &str, title: &str, inputs: &[&str], outputs: &[&str]) -> Value {
    let mut pins = Vec::new();
    for name in inputs {
        pins.push(pin(&format!("{id}-in-{name}"), "data", "input", Some(name)));
    }
    for name in outputs {
        pins.push(pin(
            &format!("{id}-out-{name}"),
            "data",
            "output",
            Some(name),
        ));
    }
    let mut node = node_graph(title, pins);
    node["id"] = json!(id);
    node
}

fn data_node_with_exec(id: &str, title: &str, inputs: &[&str], outputs: &[&str]) -> Value {
    let mut node = data_node(id, title, inputs, outputs);
    node["pins"]
        .as_array_mut()
        .unwrap()
        .push(pin(&format!("{id}-exec-in"), "exec", "input", None));
    node["pins"].as_array_mut().unwrap().push(pin(
        &format!("{id}-exec-out"),
        "exec",
        "output",
        None,
    ));
    node
}

fn spatial_with(
    nodes: Vec<Value>,
    wires: Vec<(&str, &str, &str)>,
) -> saber_compiler::extract::SpatialGraph {
    let wires: Vec<Value> = wires
        .into_iter()
        .map(|(id, source, target)| {
            json!({"id": id, "source_pin_id": source, "target_pin_id": target})
        })
        .collect();
    serde_json::from_value(json!({"nodes": nodes, "wires": wires})).unwrap()
}

fn bind_simple(
    catalog: &indexmap::IndexMap<String, NodeSpec>,
    spatial: &saber_compiler::extract::SpatialGraph,
) -> saber_compiler::bind::BindingResult {
    bind_graph(spatial, catalog, None, None, None, None, None, false, None)
}

fn bound<'a>(result: &'a saber_compiler::bind::BindingResult, id: &str) -> &'a BoundNode {
    result
        .graph
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|node| node.id == id)
        .unwrap()
}

#[test]
fn floor_primitives_infer_from_upstream_and_downstream_wires() {
    let (_tmp, catalog) = floor_catalog();

    // list.get<T>: T = int from list<int> input.
    let spatial = spatial_with(
        vec![
            start_with_data(&["xs: list<int>", "i: int"]),
            data_node("get", "list.get", &["list", "index"], &["value"]),
        ],
        vec![
            ("w-list", "start-data-0", "get-in-list"),
            ("w-index", "start-data-1", "get-in-index"),
        ],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(result.ok(), "{:?}", result.diagnostics);
    let get = bound(&result, "get");
    assert_eq!(get.type_args.get("T").map(String::as_str), Some("int"));
    assert_eq!(get.data_inputs[0].type_name, "list<int>");
    assert_eq!(get.data_outputs[0].type_name, "int");
    let def = get.definition.as_ref().unwrap();
    assert!(def.type_params.is_empty());
    assert_eq!(def.inputs[0].type_name, "list<int>");
    assert_eq!(def.outputs[0].type_name, "int");

    // list.get<T>: T = int from downstream int consumer, with unconnected list input.
    let spatial = spatial_with(
        vec![
            start_with_data(&[]),
            data_node("get", "list.get", &["list", "index"], &["value"]),
            data_node("add", "int.add", &["x", "y"], &["sum"]),
        ],
        vec![("w-use", "get-out-value", "add-in-x")],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(result.ok(), "{:?}", result.diagnostics);
    let get = bound(&result, "get");
    assert_eq!(get.type_args.get("T").map(String::as_str), Some("int"));
    assert_eq!(get.data_outputs[0].type_name, "int");
    assert_eq!(get.definition.as_ref().unwrap().outputs[0].type_name, "int");

    // list.push<T>: both list<T> and T=float from input wires; int literal wire
    // remains compatible with float via boundary widening.
    let spatial = spatial_with(
        vec![
            start_with_data(&["xs: list<int>", "v: int"]),
            data_node("push", "list.push", &["list", "value"], &["list"]),
        ],
        vec![
            ("w-list", "start-data-0", "push-in-list"),
            ("w-value", "start-data-1", "push-in-value"),
        ],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(result.ok(), "{:?}", result.diagnostics);
    let push = bound(&result, "push");
    assert_eq!(push.type_args.get("T").map(String::as_str), Some("int"));
    assert_eq!(push.data_outputs[0].type_name, "list<int>");

    // map.get<T> / map.has<T> with map<string, int>.
    let spatial = spatial_with(
        vec![
            start_with_data(&["m: map<string, int>", "k: string"]),
            data_node("mget", "map.get", &["map", "key"], &["value"]),
            data_node("mhas", "map.has", &["map", "key"], &["has"]),
        ],
        vec![
            ("w-gmap", "start-data-0", "mget-in-map"),
            ("w-gkey", "start-data-1", "mget-in-key"),
            ("w-hmap", "start-data-0", "mhas-in-map"),
            ("w-hkey", "start-data-1", "mhas-in-key"),
        ],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(result.ok(), "{:?}", result.diagnostics);
    assert_eq!(
        bound(&result, "mget")
            .type_args
            .get("T")
            .map(String::as_str),
        Some("int")
    );
    assert_eq!(bound(&result, "mget").data_outputs[0].type_name, "int");
    assert_eq!(
        bound(&result, "mhas")
            .type_args
            .get("T")
            .map(String::as_str),
        Some("int")
    );
    assert_eq!(
        bound(&result, "mhas").definition.as_ref().unwrap().inputs[0].type_name,
        "map<string, int>"
    );

    // equal<T> from two int wires; value.as<T> output wired to int binds T=int
    // while its input stays Value; value.of<T> input int binds T=int.
    let spatial = spatial_with(
        vec![
            start_with_data(&["a: int", "b: int", "v: Value"]),
            data_node("eq", "equal", &["left", "right"], &["equal"]),
            data_node("cast", "value.as", &["value"], &["value"]),
            data_node("add", "int.add", &["x", "y"], &["sum"]),
            data_node("wrap", "value.of", &["value"], &["value"]),
        ],
        vec![
            ("w-eql", "start-data-0", "eq-in-left"),
            ("w-eqr", "start-data-1", "eq-in-right"),
            ("w-cast-in", "start-data-2", "cast-in-value"),
            ("w-cast-out", "cast-out-value", "add-in-x"),
            ("w-wrap-in", "start-data-0", "wrap-in-value"),
        ],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(result.ok(), "{:?}", result.diagnostics);
    assert_eq!(
        bound(&result, "eq").type_args.get("T").map(String::as_str),
        Some("int")
    );
    let cast = bound(&result, "cast");
    assert_eq!(cast.type_args.get("T").map(String::as_str), Some("int"));
    assert_eq!(cast.data_inputs[0].type_name, "Value");
    assert_eq!(cast.data_outputs[0].type_name, "int");
    assert_eq!(
        cast.definition.as_ref().unwrap().outputs[0].type_name,
        "int"
    );
    assert_eq!(
        bound(&result, "wrap")
            .type_args
            .get("T")
            .map(String::as_str),
        Some("int")
    );

    // less<T> with int inputs (\(T=int\), within constraints).
    let spatial = spatial_with(
        vec![
            start_with_data(&["a: int", "b: int"]),
            data_node("lt", "less", &["left", "right"], &["less"]),
        ],
        vec![
            ("w-l", "start-data-0", "lt-in-left"),
            ("w-r", "start-data-1", "lt-in-right"),
        ],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(result.ok(), "{:?}", result.diagnostics);
    assert_eq!(
        bound(&result, "lt").type_args.get("T").map(String::as_str),
        Some("int")
    );
}

#[test]
fn generic_conflicts_produce_compile_diagnostics() {
    let (_tmp, catalog) = floor_catalog();
    let spatial = spatial_with(
        vec![
            start_with_data(&["i: int", "s: string"]),
            data_node("eq", "equal", &["left", "right"], &["equal"]),
        ],
        vec![
            ("w-left", "start-data-0", "eq-in-left"),
            ("w-right", "start-data-1", "eq-in-right"),
        ],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(!result.ok());
    let diagnostic = result
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "generic-conflict")
        .unwrap_or_else(|| panic!("missing generic-conflict: {:?}", result.diagnostics));
    let message = &diagnostic.message;
    assert!(message.contains("'T'"), "{message}");
    assert!(message.contains("'eq'"), "{message}");
    assert!(message.contains("'int'"), "{message}");
    assert!(message.contains("'string'"), "{message}");
    assert!(message.contains("w-left"), "{message}");
    assert!(message.contains("w-right"), "{message}");
}

#[test]
fn generic_constraint_violation_and_unresolved_are_diagnosed() {
    let (_tmp, catalog) = floor_catalog();

    let spatial = spatial_with(
        vec![
            start_with_data(&["a: bool", "b: bool"]),
            data_node("lt", "less", &["left", "right"], &["less"]),
        ],
        vec![
            ("w-l", "start-data-0", "lt-in-left"),
            ("w-r", "start-data-1", "lt-in-right"),
        ],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(!result.ok());
    let diagnostic = result
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "generic-constraint")
        .unwrap_or_else(|| panic!("missing generic-constraint: {:?}", result.diagnostics));
    assert!(diagnostic.message.contains("'T'"), "{}", diagnostic.message);
    assert!(
        diagnostic.message.contains("'bool'"),
        "{}",
        diagnostic.message
    );
    assert!(
        diagnostic.message.contains("int, float, string, bytes"),
        "{}",
        diagnostic.message
    );

    // No constraining concrete wire: equal<T> with unconnected T pins.
    let spatial = spatial_with(
        vec![
            start_with_data(&[]),
            data_node("eq", "equal", &["left", "right"], &["equal"]),
        ],
        vec![],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(!result.ok());
    let diagnostic = result
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "generic-unresolved")
        .unwrap_or_else(|| panic!("missing generic-unresolved: {:?}", result.diagnostics));
    assert!(diagnostic.message.contains("'T'"), "{}", diagnostic.message);
    assert!(
        diagnostic.message.contains("'eq'"),
        "{}",
        diagnostic.message
    );

    // Value is not a wildcard: value.as<T> output wired only to a Value pin
    // remains unresolved rather than binding T=Value.
    let spatial = spatial_with(
        vec![
            start_with_data(&["v: Value"]),
            data_node("cast", "value.as", &["value"], &["value"]),
            data_node("echo", "value.of", &["value"], &["value"]),
        ],
        vec![
            ("w-in", "start-data-0", "cast-in-value"),
            ("w-out", "cast-out-value", "echo-in-value"),
        ],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(!result.ok());
    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "generic-unresolved"
                && diagnostic.message.contains("'cast'")),
        "{:?}",
        result.diagnostics
    );

    // Value wire into a T pin constrained to int is a mismatch, not a match.
    let spatial = spatial_with(
        vec![
            start_with_data(&["i: int", "v: Value"]),
            data_node("eq", "equal", &["left", "right"], &["equal"]),
        ],
        vec![
            ("w-i", "start-data-0", "eq-in-left"),
            ("w-v", "start-data-1", "eq-in-right"),
        ],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(!result.ok());
    assert!(
        result.diagnostics.iter().any(|diagnostic| {
            (diagnostic.code == "generic-conflict" || diagnostic.code == "data-type-mismatch")
                && diagnostic.message.contains("Value")
                && diagnostic.message.contains("'int'")
        }),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn generic_nominal_pin_types_substitute_concretely() {
    let (_tmp, catalog) = floor_catalog();
    let spatial = spatial_with(
        vec![
            start_with_data(&["b: Box<int>"]),
            data_node("boxed", "boxed", &["value"], &["value"]),
        ],
        vec![("w-box", "start-data-0", "boxed-in-value")],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(result.ok(), "{:?}", result.diagnostics);
    let node = bound(&result, "boxed");
    assert_eq!(node.type_args.get("T").map(String::as_str), Some("int"));
    assert_eq!(node.data_inputs[0].type_name, "Box<int>");
    assert_eq!(node.data_outputs[0].type_name, "list<int>");
    let def = node.definition.as_ref().unwrap();
    assert!(def.type_params.is_empty());
    assert_eq!(def.inputs[0].type_name, "Box<int>");
    assert_eq!(def.outputs[0].type_name, "list<int>");
}

#[test]
fn generic_graph_node_specializes_outer_and_inner_boundaries() {
    let (_tmp, _catalog) = floor_catalog();

    // Build an inner graph template with symbolic parameter T on its
    // start/return boundary (as the resolver produces for a generic graph
    // catalog entry) by binding a concrete inner graph and symbolizing it.
    let inner_catalog: indexmap::IndexMap<String, NodeSpec> = indexmap::IndexMap::new();
    let inner_spatial = spatial_with(
        vec![start_with_data(&["x: int"]), {
            let mut r = node_graph(
                "return",
                vec![
                    pin("ret-exec", "exec", "input", None),
                    pin("ret-y", "data", "input", Some("y")),
                ],
            );
            r["id"] = json!("ret");
            r
        }],
        vec![
            ("w-exec", "start-exec", "ret-exec"),
            ("w-data", "start-data-0", "ret-y"),
        ],
    );
    let signature = saber_compiler::bind::GraphSignature {
        inputs: vec![PinSpec::new("x", "int")],
        outputs: vec![PinSpec::new("y", "int")],
    };
    let inner = bind_graph(
        &inner_spatial,
        &inner_catalog,
        Some(signature),
        None,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(inner.ok(), "{:?}", inner.diagnostics);
    let mut template: BoundGraph = inner.graph.unwrap();
    // Symbolically declare T on the inner start/return boundary.
    for node in &mut template.nodes {
        if node.is_start {
            node.data_outputs[0].type_name = "Box<T>".to_string();
        }
        if node.is_return() {
            node.data_inputs[0].type_name = "Box<T>".to_string();
        }
    }
    for wire in &mut template.wires {
        if wire.kind == PinKind::Data {
            wire.data_type = Some("Box<T>".to_string());
        }
    }
    let template = Arc::new(template);

    // Outer catalog declares a generic graph node with nominal Box<T> pins.
    let graph_spec = NodeSpec {
        name: "passthrough".to_string(),
        display_name: None,
        function_name: "passthrough".to_string(),
        language: None,
        language_version: None,
        script: None,
        exec: ExecSpec {
            inputs: 1,
            outputs: 1,
        },
        inputs: vec![PinSpec::new("x", "Box<T>")],
        outputs: vec![PinSpec::new("y", "Box<T>")],
        error: None,
        kind: NodeKind::Graph,
        graph: Some(PathBuf::from("inner.excalidraw")),
        files: Vec::new(),
        catalog_dir: None,
        abstract_node: false,
        comment: None,
        intrinsic: None,
        type_params: vec!["T".to_string()],
        effects: Vec::new(),
        exec_in_names: Vec::new(),
        exec_out_names: Vec::new(),
        type_constraints: Default::default(),
        types: {
            let mut registry = saber_compiler::catalog::NominalRegistry::new();
            registry
                .declare_record(
                    "Box",
                    vec!["T".to_string()],
                    [(
                        "value",
                        saber_wire::TypeSpec::Nominal {
                            name: "T".into(),
                            args: Vec::new(),
                        },
                    )],
                )
                .unwrap();
            registry
        },
    };
    let mut catalog = indexmap::IndexMap::new();
    catalog.insert("passthrough".to_string(), graph_spec);

    let spatial = spatial_with(
        vec![
            start_with_data(&["b: Box<int>"]),
            data_node_with_exec("pass", "passthrough", &["x"], &["y"]),
        ],
        vec![("w-box", "start-data-0", "pass-in-x")],
    );
    let mut subgraphs: HashMap<String, Arc<BoundGraph>> = HashMap::new();
    subgraphs.insert("pass".to_string(), template.clone());
    let result = bind_graph(
        &spatial,
        &catalog,
        None,
        Some(&subgraphs),
        None,
        None,
        None,
        false,
        None,
    );
    assert!(result.ok(), "{:?}", result.diagnostics);
    let pass = bound(&result, "pass");
    assert_eq!(pass.type_args.get("T").map(String::as_str), Some("int"));
    assert_eq!(pass.data_inputs[0].type_name, "Box<int>");
    assert_eq!(pass.data_outputs[0].type_name, "Box<int>");
    let def = pass.definition.as_ref().unwrap();
    assert!(def.type_params.is_empty());
    assert_eq!(def.inputs[0].type_name, "Box<int>");
    assert_eq!(def.outputs[0].type_name, "Box<int>");
    let specialized = pass.subgraph.as_ref().unwrap();
    let specialized_start = specialized.start_node().unwrap();
    assert_eq!(specialized_start.data_outputs[0].type_name, "Box<int>");
    let specialized_ret = specialized.return_nodes()[0];
    assert_eq!(specialized_ret.data_inputs[0].type_name, "Box<int>");
}

#[test]
fn generic_graph_node_unresolved_argument_is_diagnosed() {
    let (_tmp, _catalog) = floor_catalog();
    let graph_spec = NodeSpec {
        name: "passthrough".to_string(),
        display_name: None,
        function_name: "passthrough".to_string(),
        language: None,
        language_version: None,
        script: None,
        exec: ExecSpec {
            inputs: 1,
            outputs: 1,
        },
        inputs: vec![PinSpec::new("x", "T")],
        outputs: vec![PinSpec::new("y", "T")],
        error: None,
        kind: NodeKind::Graph,
        graph: Some(PathBuf::from("inner.excalidraw")),
        files: Vec::new(),
        catalog_dir: None,
        abstract_node: false,
        comment: None,
        intrinsic: None,
        type_params: vec!["T".to_string()],
        effects: Vec::new(),
        exec_in_names: Vec::new(),
        exec_out_names: Vec::new(),
        type_constraints: Default::default(),
        types: saber_compiler::catalog::NominalRegistry::new(),
    };
    let mut catalog = indexmap::IndexMap::new();
    catalog.insert("passthrough".to_string(), graph_spec);
    let spatial = spatial_with(
        vec![
            start_with_data(&[]),
            data_node_with_exec("pass", "passthrough", &["x"], &["y"]),
        ],
        vec![],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(!result.ok());
    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "generic-unresolved"
                && diagnostic.message.contains("'pass'")),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn non_generic_graph_binding_is_unaffected() {
    let (_tmp, catalog) = floor_catalog();
    let spatial = spatial_with(
        vec![
            start_with_data(&["x: int", "y: int"]),
            data_node("add", "int.add", &["x", "y"], &["sum"]),
        ],
        vec![
            ("w-x", "start-data-0", "add-in-x"),
            ("w-y", "start-data-1", "add-in-y"),
        ],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(result.ok(), "{:?}", result.diagnostics);
    let add = bound(&result, "add");
    assert!(add.type_args.is_empty());
    assert!(add.type_params.is_empty());
    assert_eq!(add.definition.as_ref().unwrap().inputs[0].type_name, "int");
    let expected: BTreeMap<String, String> = BTreeMap::new();
    assert_eq!(add.type_args, expected);
}

#[test]
fn generic_inference_reaches_fixed_point_and_widens_int_to_float() {
    let (_tmp, catalog) = floor_catalog();

    // T propagates backwards through a chain of generic nodes:
    // id1: T -> id2: T -> int pin binds id2 T=int then id1 T=int.
    let spatial = spatial_with(
        vec![
            start_with_data(&[]),
            data_node("id1", "id", &["x"], &["y"]),
            data_node("id2", "id", &["x"], &["y"]),
            data_node("add", "int.add", &["x", "y"], &["sum"]),
        ],
        vec![
            ("w-12", "id1-out-y", "id2-in-x"),
            ("w-24", "id2-out-y", "add-in-x"),
        ],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(result.ok(), "{:?}", result.diagnostics);
    assert_eq!(
        bound(&result, "id1").type_args.get("T").map(String::as_str),
        Some("int")
    );
    assert_eq!(
        bound(&result, "id2").type_args.get("T").map(String::as_str),
        Some("int")
    );
    assert_eq!(bound(&result, "id1").data_outputs[0].type_name, "int");

    // less<T> with an int wire and a float wire widens T to float; the int
    // boundary remains valid through canonical int->float widening.
    let spatial = spatial_with(
        vec![
            start_with_data(&["i: int", "f: float"]),
            data_node("lt", "less", &["left", "right"], &["less"]),
        ],
        vec![
            ("w-i", "start-data-0", "lt-in-left"),
            ("w-f", "start-data-1", "lt-in-right"),
        ],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(result.ok(), "{:?}", result.diagnostics);
    let lt = bound(&result, "lt");
    assert_eq!(lt.type_args.get("T").map(String::as_str), Some("float"));
    assert_eq!(lt.data_inputs[0].type_name, "float");
    assert_eq!(lt.data_inputs[1].type_name, "float");
}

#[test]
fn dynamic_wire_static_matrix_and_signatures() {
    let dyn_source = spec(
        "produce_dynamic",
        vec![],
        vec![PinSpec::new("value", "dynamic")],
        0,
        0,
        None,
    );
    let py_float = spec(
        "take_float",
        vec![PinSpec::new("x", "float")],
        vec![PinSpec::new("y", "float")],
        0,
        0,
        None,
    );
    let py_dynamic = spec(
        "take_dynamic",
        vec![PinSpec::new("x", "dynamic")],
        vec![PinSpec::new("y", "dynamic")],
        0,
        0,
        None,
    );
    let mut rust_int = spec(
        "rust_int",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("y", "int")],
        0,
        0,
        None,
    );
    rust_int.language = Some("rust".to_string());
    let resource_sink = spec(
        "resource_sink",
        vec![PinSpec::new("q", "queue")],
        vec![],
        0,
        0,
        None,
    );
    let error_source = spec(
        "error_source",
        vec![],
        vec![],
        0,
        0,
        Some(PinSpec::new("error", "Error")),
    );
    let mut catalog = indexmap::IndexMap::new();
    catalog.insert("produce_dynamic".to_string(), dyn_source);
    catalog.insert("take_float".to_string(), py_float);
    catalog.insert("take_dynamic".to_string(), py_dynamic);
    catalog.insert("rust_int".to_string(), rust_int);
    catalog.insert("resource_sink".to_string(), resource_sink);
    catalog.insert("error_source".to_string(), error_source);

    // dynamic -> concrete is allowed between non-abstract Python script nodes.
    let spatial = spatial_with(
        vec![
            start_with_data(&[]),
            data_node("src", "produce_dynamic", &[], &["value"]),
            data_node("dst", "take_float", &["x"], &["y"]),
        ],
        vec![("w-dyn-concrete", "src-out-value", "dst-in-x")],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(result.ok(), "{:?}", result.diagnostics);
    assert_eq!(bound(&result, "dst").data_inputs[0].type_name, "float");

    // dynamic -> dynamic is allowed.
    let spatial = spatial_with(
        vec![
            start_with_data(&[]),
            data_node("src", "produce_dynamic", &[], &["value"]),
            data_node("dst", "take_dynamic", &["x"], &["y"]),
        ],
        vec![("w-dyn-dyn", "src-out-value", "dst-in-x")],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(result.ok(), "{:?}", result.diagnostics);
    assert_eq!(bound(&result, "dst").data_inputs[0].type_name, "dynamic");

    // concrete canonical data (int and Value) -> dynamic is allowed.
    let spatial = spatial_with(
        vec![
            start_with_data(&["n: int", "v: Value"]),
            data_node("from_int", "take_dynamic", &["x"], &["y"]),
            data_node("from_value", "take_dynamic", &["x"], &["y"]),
        ],
        vec![
            ("w-int-dyn", "start-data-0", "from_int-in-x"),
            ("w-value-dyn", "start-data-1", "from_value-in-x"),
        ],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(result.ok(), "{:?}", result.diagnostics);
    assert_eq!(
        bound(&result, "from_int").data_inputs[0].type_name,
        "dynamic"
    );
    assert_eq!(
        bound(&result, "from_value").data_inputs[0].type_name,
        "dynamic"
    );

    // dynamic -> Rust concrete is rejected statically with a helpful message.
    let spatial = spatial_with(
        vec![
            start_with_data(&[]),
            data_node("src", "produce_dynamic", &[], &["value"]),
            data_node("dst", "rust_int", &["x"], &["y"]),
        ],
        vec![("w-dyn-rust", "src-out-value", "dst-in-x")],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(!result.ok());
    assert!(
        result.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "data-type-mismatch"
                && diagnostic.message.contains("dynamic")
                && diagnostic.message.contains("annotated")
                && diagnostic.message.contains("Python")
        }),
        "{:?}",
        result.diagnostics
    );

    // dynamic -> resource is always rejected.
    let spatial = spatial_with(
        vec![
            start_with_data(&[]),
            data_node("src", "produce_dynamic", &[], &["value"]),
            data_node("dst", "resource_sink", &["q"], &[]),
        ],
        vec![("w-dyn-res", "src-out-value", "dst-in-q")],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(!result.ok());
    assert!(
        result.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "data-type-mismatch"
                && diagnostic.message.contains("dynamic")
                && diagnostic.message.contains("resource")
        }),
        "{:?}",
        result.diagnostics
    );

    // Error-pin outputs cannot feed dynamic pins.
    let error_node = json!({
        "id": "err",
        "title": "error_source",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right",
        "direction_arrow_id": "dir",
        "pins": [
            pin("err-out-error", "data", "output", Some("error")),
            pin("err-exec-error", "exec", "output", Some("1"))
        ],
        "config": null
    });
    let spatial = spatial_with(
        vec![
            start_with_data(&[]),
            error_node,
            data_node("dst", "take_dynamic", &["x"], &[]),
        ],
        vec![("w-err-dyn", "err-out-error", "dst-in-x")],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(!result.ok());
    assert!(
        result.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "data-type-mismatch"
                && diagnostic.message.contains("error pins")
                && diagnostic.message.contains("dynamic")
        }),
        "{:?}",
        result.diagnostics
    );

    // Graph start/return signatures cannot declare dynamic pins.
    let empty_catalog = indexmap::IndexMap::new();
    let spatial = spatial_with(vec![start_with_data(&["x: dynamic"])], vec![]);
    let result = bind_simple(&empty_catalog, &spatial);
    assert!(!result.ok());
    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "dynamic-pin-not-allowed"
                && diagnostic.message.contains("dynamic")),
        "{:?}",
        result.diagnostics
    );

    let spatial = spatial_with(
        vec![start_with_data(&["x: int"]), {
            let mut r = node_graph(
                "return",
                vec![
                    pin("ret-exec", "exec", "input", None),
                    pin("ret-data", "data", "input", Some("out: dynamic")),
                ],
            );
            r["id"] = json!("ret");
            r
        }],
        vec![
            ("w-exec", "start-exec", "ret-exec"),
            ("w-data", "start-data-0", "ret-data"),
        ],
    );
    let result = bind_simple(&empty_catalog, &spatial);
    assert!(!result.ok());
    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "dynamic-pin-not-allowed"
                && diagnostic.message.contains("dynamic")),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn dynamic_wires_do_not_bind_generic_type_parameters() {
    let dyn_source = spec(
        "produce_dynamic",
        vec![],
        vec![PinSpec::new("value", "dynamic")],
        0,
        0,
        None,
    );
    let mut pair = spec(
        "pair",
        vec![PinSpec::new("a", "T"), PinSpec::new("b", "T")],
        vec![PinSpec::new("result", "T")],
        0,
        0,
        None,
    );
    pair.type_params = vec!["T".to_string()];
    let mut catalog = indexmap::IndexMap::new();
    catalog.insert("produce_dynamic".to_string(), dyn_source);
    catalog.insert("pair".to_string(), pair);

    // Only a dynamic wire touches T: the wire is ignored and T stays unresolved.
    let spatial = spatial_with(
        vec![
            start_with_data(&[]),
            data_node("src", "produce_dynamic", &[], &["value"]),
            data_node("pair", "pair", &["a", "b"], &["result"]),
        ],
        vec![("w-dyn", "src-out-value", "pair-in-a")],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(!result.ok());
    assert!(
        result.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "generic-unresolved"
                && diagnostic.message.contains("'pair'")
                && diagnostic
                    .message
                    .contains("dynamic wires do not bind type parameters")
        }),
        "{:?}",
        result.diagnostics
    );

    // A concrete wire binds T=int; the dynamic edge into the now-concrete pin
    // is allowed statically and will be checked at the runtime boundary.
    let spatial = spatial_with(
        vec![
            start_with_data(&["n: int"]),
            data_node("src", "produce_dynamic", &[], &["value"]),
            data_node("pair", "pair", &["a", "b"], &["result"]),
        ],
        vec![
            ("w-dyn", "src-out-value", "pair-in-a"),
            ("w-concrete", "start-data-0", "pair-in-b"),
        ],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(result.ok(), "{:?}", result.diagnostics);
    let node = bound(&result, "pair");
    assert_eq!(node.type_args.get("T").map(String::as_str), Some("int"));
    assert_eq!(node.data_inputs[0].type_name, "int");
    assert_eq!(node.data_inputs[1].type_name, "int");
    assert_eq!(node.data_outputs[0].type_name, "int");
    let definition = node.definition.as_ref().unwrap();
    assert_eq!(definition.inputs[0].type_name, "int");
    assert_eq!(definition.inputs[1].type_name, "int");
    assert_eq!(definition.outputs[0].type_name, "int");
}

#[test]
fn generic_type_arguments_reject_resource_types() {
    let mut identity = spec(
        "identity",
        vec![PinSpec::new("x", "T")],
        vec![PinSpec::new("y", "T")],
        0,
        0,
        None,
    );
    identity.type_params = vec!["T".to_string()];
    let mut catalog = indexmap::IndexMap::new();
    catalog.insert("identity".to_string(), identity);

    let spatial = spatial_with(
        vec![
            start_with_data(&["q: queue<int>"]),
            data_node("id1", "identity", &["x"], &["y"]),
        ],
        vec![("w-q", "start-data-0", "id1-in-x")],
    );
    let result = bind_simple(&catalog, &spatial);
    assert!(!result.ok());
    let diagnostic = result
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "generic-constraint")
        .unwrap_or_else(|| panic!("missing generic-constraint: {:?}", result.diagnostics));
    assert!(
        diagnostic.message.contains("resource") && diagnostic.message.contains("queue<int>"),
        "{}",
        diagnostic.message
    );
}

#[test]
fn nominal_aliases_are_transparent_for_wires_and_generic_constraints() {
    let tmp = TempDir::new();
    tmp.write(
        "lib.py",
        "def int_sink(x):\n    return x\n\ndef score_sink(x):\n    return x\n\ndef use_int(x):\n    return x\n\ndef use_score(x):\n    return x\n\ndef alias_pair(a, b):\n    return a == b\n",
    );
    let path = tmp.write_json(
        ".saber",
        &json!({
            "version": 1,
            "types": {
                "Score": {"kind": "alias", "type": "int"}
            },
            "nodes": {
                "int_sink": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 0, "out": 0},
                    "inputs": [{"name": "x", "type": "int"}],
                    "outputs": []
                },
                "score_sink": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 0, "out": 0},
                    "inputs": [{"name": "x", "type": "Score"}],
                    "outputs": []
                },
                "use_int": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 0, "out": 0},
                    "typeParams": ["T"],
                    "typeConstraints": {"T": ["int"]},
                    "inputs": [{"name": "x", "type": "T"}],
                    "outputs": [{"name": "y", "type": "T"}]
                },
                "use_score": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 0, "out": 0},
                    "typeParams": ["T"],
                    "typeConstraints": {"T": ["Score"]},
                    "inputs": [{"name": "x", "type": "T"}],
                    "outputs": [{"name": "y", "type": "T"}]
                },
                "alias_pair": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 0, "out": 0},
                    "typeParams": ["T"],
                    "inputs": [
                        {"name": "a", "type": "T"},
                        {"name": "b", "type": "T"}
                    ],
                    "outputs": [{"name": "equal", "type": "bool"}]
                }
            }
        }),
    );
    let catalog = load_catalog(&path).unwrap();
    let spatial = spatial_with(
        vec![
            start_with_data(&["s: Score", "n: int"]),
            data_node("int_sink", "int_sink", &["x"], &[]),
            data_node("score_sink", "score_sink", &["x"], &[]),
            data_node("use_int", "use_int", &["x"], &["y"]),
            data_node("use_score", "use_score", &["x"], &["y"]),
            data_node("pair", "alias_pair", &["a", "b"], &["equal"]),
        ],
        vec![
            ("w-s-int", "start-data-0", "int_sink-in-x"),
            ("w-n-score", "start-data-1", "score_sink-in-x"),
            ("w-s-use-int", "start-data-0", "use_int-in-x"),
            ("w-n-use-score", "start-data-1", "use_score-in-x"),
            ("w-pair-a", "start-data-0", "pair-in-a"),
            ("w-pair-b", "start-data-1", "pair-in-b"),
        ],
    );
    let result = bind_simple(&catalog.nodes, &spatial);
    assert!(result.ok(), "{:?}", result.diagnostics);
    let pair = bound(&result, "pair");
    assert_eq!(pair.type_args.get("T").map(String::as_str), Some("Score"));
}
