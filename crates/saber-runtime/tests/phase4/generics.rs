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
