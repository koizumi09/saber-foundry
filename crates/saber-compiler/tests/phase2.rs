use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use saber_compiler::bind::bind_graph;
use saber_compiler::catalog::{
    discover_catalogs, load_catalog, load_catalog_node, load_workspace, CatalogIndex, ExecSpec,
    NodeKind, NodeSpec, PinSpec,
};
use saber_compiler::compiler::compile_script_node;
use saber_compiler::extract::{extract_graph, Direction, PinKind, PinSide};
use saber_compiler::fragments::{consume_catalog_fragments, discover_fragments};
use saber_compiler::graph_loader::load_bound_graph;
use saber_compiler::scene::{parse_scene, SceneElement};
use saber_compiler::signals::load_graph_signals;
use saber_compiler::variables::{
    infer_python_type, load_graph_variables, parse_rust_variable_type, GraphVariable,
};
use serde_json::{json, Value};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "saber-rust-test-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn write(&self, relative: &str, content: &str) -> PathBuf {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, content).unwrap();
        path
    }

    fn write_json(&self, relative: &str, value: &Value) -> PathBuf {
        self.write(relative, &serde_json::to_string_pretty(value).unwrap())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn fixture(name: &str) -> PathBuf {
    repo_root().join("tests/fixtures").join(name)
}

fn reference_raw() -> Value {
    serde_json::from_str(
        &fs::read_to_string(fixture("project/reference.excalidraw")).unwrap(),
    )
    .unwrap()
}

fn extract_raw(raw: &Value) -> saber_compiler::extract::GraphExtraction {
    extract_graph(&parse_scene(raw).unwrap())
}

fn codes(extraction: &saber_compiler::extract::GraphExtraction) -> Vec<&str> {
    extraction
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect()
}

fn raw_element_mut<'a>(raw: &'a mut Value, id: &str) -> &'a mut Value {
    raw["elements"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|element| element["id"] == id)
        .unwrap()
}

fn spec(
    name: &str,
    inputs: Vec<PinSpec>,
    outputs: Vec<PinSpec>,
    exec_in: usize,
    exec_out: usize,
    error: Option<PinSpec>,
) -> NodeSpec {
    NodeSpec {
        name: name.to_string(),
        language: Some("python".to_string()),
        language_version: Some("3.14".to_string()),
        script: Some(PathBuf::from(format!("{name}.py"))),
        exec: ExecSpec {
            inputs: exec_in,
            outputs: exec_out,
        },
        inputs,
        outputs,
        error,
        kind: NodeKind::Script,
        graph: None,
        files: Vec::new(),
        catalog_dir: None,
    }
}

fn node_graph(title: &str, pins: Vec<Value>) -> Value {
    json!({
        "id": format!("node-{title}"),
        "title": title,
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right",
        "direction_arrow_id": "dir",
        "pins": pins,
        "config": null
    })
}

fn pin(id: &str, kind: &str, side: &str, label: Option<&str>) -> Value {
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

fn spatial_from_nodes(nodes: Vec<Value>) -> saber_compiler::extract::SpatialGraph {
    serde_json::from_value(json!({
        "nodes": nodes,
        "wires": []
    }))
    .unwrap()
}

fn start_node() -> Value {
    json!({
        "id": "start",
        "title": "start",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right",
        "direction_arrow_id": "dir",
        "pins": [{
            "id": "start-exec", "node_id": "start", "kind": "exec", "side": "output",
            "center": {"x": 0.0, "y": 0.0}, "label": null, "label_id": null
        }],
        "config": null
    })
}

#[test]
fn reference_scene_extract_bind_and_validate() {
    let raw = reference_raw();
    let scene = parse_scene(&raw).unwrap();
    let shapes = scene
        .elements
        .iter()
        .filter(|element| matches!(element, SceneElement::Shape(_)))
        .count();
    let arrows = scene
        .elements
        .iter()
        .filter(|element| matches!(element, SceneElement::Arrow(_)))
        .count();
    let texts = scene
        .elements
        .iter()
        .filter(|element| matches!(element, SceneElement::Text(_)))
        .count();
    assert_eq!((shapes, arrows, texts), (13, 8, 8));

    let extraction = extract_graph(&scene);
    assert!(extraction.ok(), "{:?}", extraction.diagnostics);
    assert!(extraction.diagnostics.is_empty());
    let spatial = extraction.graph.unwrap();
    assert_eq!(
        spatial.nodes.iter().map(|n| n.title.as_str()).collect::<Vec<_>>(),
        ["start", "source", "increment", "print"]
    );
    assert!(spatial.nodes.iter().all(|node| node.direction == Direction::LeftToRight));
    let pins: HashMap<&str, _> = spatial
        .nodes
        .iter()
        .flat_map(|node| node.pins.iter())
        .map(|pin| (pin.id.as_str(), pin))
        .collect();
    assert_eq!(pins["pin-start-exec-out"].kind, PinKind::Exec);
    assert_eq!(pins["pin-start-exec-out"].side, PinSide::Output);
    assert_eq!(pins["pin-source-value"].label.as_deref(), Some("value"));
    assert_eq!(pins["pin-source-value"].label_id.as_deref(), Some("label-source-value"));
    assert_eq!(pins["pin-increment-exec-in"].label, None);
    assert_eq!(spatial.wires.len(), 4);

    let catalog = load_workspace(&fixture("project")).unwrap();
    let binding = bind_graph(&spatial, &catalog, None, None, None, None, None, false, None);
    assert!(binding.ok(), "{:?}", binding.diagnostics);
    assert!(binding.diagnostics.is_empty());
    let graph = binding.graph.unwrap();
    assert_eq!(
        graph.nodes.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(),
        ["node-start", "node-source", "node-increment", "node-print"]
    );
    let start = graph.start_node().unwrap();
    assert_eq!(start.exec_outputs.len(), 1);
    assert_eq!(start.exec_outputs[0].pin_id, "pin-start-exec-out");
    let increment = graph
        .nodes
        .iter()
        .find(|node| node.id == "node-increment")
        .unwrap();
    assert_eq!(increment.name, "increment");
    assert_eq!(increment.data_inputs[0].name, "x");
    assert_eq!(increment.data_inputs[0].type_name, "int");
    let wire = graph
        .wires
        .iter()
        .find(|wire| wire.id == "wire-source-x")
        .unwrap();
    assert_eq!(wire.kind, PinKind::Data);
    assert_eq!(wire.source_port, 0);
    assert_eq!(wire.target_port, 0);
    assert_eq!(wire.data_type.as_deref(), Some("int"));
}

#[test]
fn extraction_diagnostics_match_contract() {
    let mut raw = reference_raw();
    raw_element_mut(&mut raw, "node-start")["boundElements"] = json!([]);
    let result = extract_raw(&raw);
    assert!(!result.ok());
    assert_eq!(codes(&result), ["node-title-missing"]);
    assert_eq!(result.diagnostics[0].element_id.as_deref(), Some("node-start"));

    let mut raw = reference_raw();
    raw_element_mut(&mut raw, "text-start")["containerId"] = json!("node-print");
    assert!(codes(&extract_raw(&raw)).contains(&"node-title-binding-mismatch"));

    let mut raw = reference_raw();
    let pin = raw_element_mut(&mut raw, "pin-print-value");
    pin["x"] = json!(2000);
    pin["y"] = json!(2000);
    assert!(codes(&extract_raw(&raw)).contains(&"pin-outside-node"));

    let mut raw = reference_raw();
    raw_element_mut(&mut raw, "wire-start-increment")["endBinding"] = Value::Null;
    let result = extract_raw(&raw);
    assert_eq!(codes(&result), ["dangling-wire"]);
    assert!(result.ok());
    assert_eq!(result.diagnostics[0].severity, "warning");

    let mut raw = reference_raw();
    raw_element_mut(&mut raw, "wire-start-increment")["startBinding"]["elementId"] =
        json!("node-start");
    let result = extract_raw(&raw);
    assert_eq!(codes(&result), ["dangling-wire"]);
    assert!(result.ok());
    assert!(result.diagnostics[0].message.contains("rectangle"));
    assert!(result.diagnostics[0].message.contains("not a pin"));
}

#[test]
fn extraction_wire_and_label_rules() {
    let mut raw = reference_raw();
    raw["elements"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "id": "stray-arrow", "type": "arrow", "x": 2000, "y": 2000, "angle": 0,
            "points": [[0, 0], [40, 0]],
            "startBinding": null, "endBinding": null
        }));
    let result = extract_raw(&raw);
    assert_eq!(codes(&result), ["dangling-wire"]);
    assert_eq!(result.diagnostics[0].element_id.as_deref(), Some("stray-arrow"));

    // Wire direction and kind validation.
    let mut raw = reference_raw();
    raw_element_mut(&mut raw, "wire-start-increment")["startBinding"]["elementId"] =
        json!("pin-increment-exec-in");
    raw_element_mut(&mut raw, "wire-start-increment")["endBinding"]["elementId"] =
        json!("pin-increment-exec-in");
    assert!(codes(&extract_raw(&raw)).contains(&"wire-source-not-output"));
}

#[test]
fn catalog_and_fragments_contract() {
    let catalog = load_catalog(&fixture("project/.saber")).unwrap();
    assert_eq!(
        catalog.nodes.keys().cloned().collect::<Vec<_>>(),
        ["source", "increment", "print", "is_positive", "is_negative"]
    );
    let increment = &catalog.nodes["increment"];
    assert_eq!(increment.exec, ExecSpec { inputs: 1, outputs: 1 });
    assert_eq!(increment.inputs[0].name, "x");
    assert_eq!(increment.outputs[0].type_name, "int");
    assert_eq!(load_workspace(&fixture("project")).unwrap().len(), 5);

    let tmp = TempDir::new();
    tmp.write("lib.py", "def add(a, b):\n    return a + b\n\ndef sub():\n    pass\n");
    let catalog_path = tmp.write_json(
        ".saber",
        &json!({
            "nodes": {
                "add": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 0, "out": 0}, "inputs": [], "outputs": []
                },
                "sub": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 0, "out": 0}, "inputs": [], "outputs": []
                }
            }
        }),
    );
    let loaded = load_catalog(&catalog_path).unwrap();
    assert_eq!(loaded.nodes.len(), 2);
    assert!(load_catalog_node(&catalog_path, "add").is_ok());
    assert!(load_catalog_node(&catalog_path, "missing").is_err());

    let tmp = TempDir::new();
    tmp.write("lib.py", "def add():\n    pass\n");
    let path = tmp.write_json(
        ".saber",
        &json!({"nodes": {"add": {
            "language": "python", "languageVersion": "3.14", "script": "lib.py",
            "exec": {"in": 0, "out": 0}, "inputs": [], "outputs": [], "typo": true
        }}}),
    );
    assert!(load_catalog(&path).unwrap_err().message.contains("unknown field"));
    let path = tmp.write_json(
        ".saber",
        &json!({"nodes": {"foo": {
            "language": "python", "languageVersion": "3.14", "script": "lib.py",
            "exec": {"in": 1, "out": 1},
            "inputs": [], "outputs": [{"name": "error", "type": "string"}],
            "error": {"name": "error", "type": "string"}
        }}}),
    );
    tmp.write("lib.py", "def foo():\n    pass\n");
    assert!(load_catalog(&path)
        .unwrap_err()
        .message
        .contains("conflicts with an output pin name"));
    let path = tmp.write_json(
        ".saber",
        &json!({"nodes": {"start": {
            "language": "python", "languageVersion": "3.14", "script": "lib.py",
            "exec": {"in": 0, "out": 0}, "inputs": [], "outputs": []
        }}}),
    );
    assert!(load_catalog(&path)
        .unwrap_err()
        .message
        .contains("reserved for a built-in node"));

    // Fragments: consume and idempotent cleanup.
    let tmp = TempDir::new();
    tmp.write("add.py", "def add(x, y):\n    return x + y\n\ndef existing():\n    return 1\n");
    let existing = json!({
        "language": "python", "languageVersion": "3.14", "script": "add.py",
        "exec": {"in": 0, "out": 0}, "inputs": [], "outputs": []
    });
    tmp.write_json(".saber", &json!({"nodes": {"existing": existing}}));
    tmp.write_json("add.saber", &json!({"nodes": {"add": {
        "language": "python", "languageVersion": "3.14", "script": "add.py",
        "exec": {"in": 1, "out": 1},
        "inputs": [{"name": "x", "type": "int"}, {"name": "y", "type": "int"}],
        "outputs": [{"name": "sum", "type": "int"}]
    }}}));
    let consumed = consume_catalog_fragments(tmp.path()).unwrap();
    assert_eq!(consumed.len(), 1);
    assert!(!tmp.path().join("add.saber").exists());
    let merged: Value =
        serde_json::from_str(&fs::read_to_string(tmp.path().join(".saber")).unwrap()).unwrap();
    assert!(merged["nodes"].get("add").is_some());
    // Recreate an already-merged identical fragment -> cleaned up idempotently.
    let existing_add = merged["nodes"]["add"].clone();
    tmp.write_json("add.saber", &json!({"nodes": {"add": existing_add}}));
    let consumed = consume_catalog_fragments(tmp.path()).unwrap();
    assert_eq!(consumed.len(), 1);
    assert!(!tmp.path().join("add.saber").exists());

    // Invalid fragment must not modify catalog or remove any fragment.
    let tmp = TempDir::new();
    tmp.write("add.py", "def add():\n    pass\n");
    let original = serde_json::to_string_pretty(&json!({"nodes": {}})).unwrap() + "\n";
    tmp.write(".saber", &original);
    tmp.write("bad.saber", "{bad");
    let other = json!({"nodes": {"other": {
        "language": "python", "languageVersion": "3.14", "script": "add.py",
        "exec": {"in": 0, "out": 0}, "inputs": [], "outputs": []
    }}});
    tmp.write_json("other.saber", &other);
    assert!(consume_catalog_fragments(tmp.path()).is_err());
    assert_eq!(fs::read_to_string(tmp.path().join(".saber")).unwrap(), original);
    assert!(tmp.path().join("bad.saber").exists());
    assert!(tmp.path().join("other.saber").exists());

    assert!(discover_catalogs(tmp.path()).unwrap().contains(&tmp.path().join(".saber")));
    assert_eq!(discover_fragments(tmp.path()).unwrap().len(), 2);
}

#[test]
fn rust_catalog_contract_and_lazy_index() {
    let tmp = TempDir::new();
    tmp.write("bad.rs", "pub fn bad() -> i64 { 1 }\n");
    let node = json!({
        "language": "rust", "languageVersion": "1.99", "script": "bad.rs",
        "exec": {"in": 0, "out": 0}, "inputs": [], "outputs": []
    });
    let mut bad_type = node.clone();
    bad_type["inputs"] = json!([{"name": "x", "type": "wat"}]);
    tmp.write_json(
        ".saber",
        &json!({"nodes": {"bad": node, "badType": bad_type}}),
    );
    assert!(load_catalog_node(&tmp.path().join(".saber"), "bad").is_ok());
    assert!(load_catalog_node(&tmp.path().join(".saber"), "badType").is_err());

    let mut index = CatalogIndex::new(tmp.path()).unwrap();
    assert!(index.resolve("bad").unwrap().is_some());
    assert!(index.resolve("missing").unwrap().is_none());
    assert!(index.resolve("badType").is_err());
}

#[test]
fn signals_and_variables_sidecars() {
    let tmp = TempDir::new();
    let graph = tmp.write("flow.excalidraw", "{}");
    tmp.write_json(
        "flow.signals",
        &json!({
            "version": 1,
            "signals": [
                {"id": "sig-order", "name": "order_ready", "passthrough": true,
                 "outputs": [{"name": "order", "type": "int"}, {"name": "total", "type": "float"}]},
                {"id": "sig-ping", "name": "ping", "outputs": []},
                {"id": "sig-legacy", "name": "legacy"}
            ]
        }),
    );
    let (signals, diagnostics) = load_graph_signals(&graph);
    assert!(diagnostics.is_empty());
    assert_eq!(signals["sig-order"].outputs.len(), 2);
    assert!(signals["sig-order"].passthrough);
    assert!(signals["sig-ping"].outputs.is_empty());
    assert_eq!(signals["sig-legacy"].outputs[0].name, "payload");

    tmp.write("flow.signals", "{bad");
    let (signals, diagnostics) = load_graph_signals(&graph);
    assert!(signals.is_empty());
    assert!(diagnostics.iter().any(|d| d.code == "signals-invalid"));

    let tmp = TempDir::new();
    let graph = tmp.write("flow.excalidraw", "{}");
    tmp.write(
        "flow.vars",
        r#"{"version":1,"variables":[
            {"id":"v1","name":"count","type":"int","initializer":{"kind":"value","value":3}},
            {"id":"v2","name":"py","language":"python","initializer":{"kind":"value","value":{"a":1}}},
            {"id":"v3","name":"rs","language":"rust","type":"i32","initializer":{"kind":"value","value":7}},
            {"id":"v4","name":"jobs","type":"queue","initializer":{"kind":"queue","capacity":8}}
        ]}"#,
    );
    let (variables, diagnostics) = load_graph_variables(&graph);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(variables["count"].r#type, "int");
    assert_eq!(variables["py"].r#type, "map<string, int>");
    assert_eq!(variables["rs"].declared_type.as_deref(), Some("i32"));
    assert_eq!(variables["rs"].r#type, "int");
    assert!(variables["jobs"].is_queue());
    assert_eq!(variables["jobs"].capacity, 8);

    assert_eq!(infer_python_type(&json!([1, 2])), "list<int>");
    assert_eq!(infer_python_type(&json!({"a": 1.5})), "map<string, float>");
    assert_eq!(parse_rust_variable_type("Vec<i32>").unwrap(), "list<int>");
    assert_eq!(
        parse_rust_variable_type("HashMap<String, f64>").unwrap(),
        "map<string, float>"
    );
    assert_eq!(parse_rust_variable_type("Vec<u8>").unwrap(), "bytes");
    assert!(parse_rust_variable_type("Option<i32>").is_err());

    tmp.write(
        "flow.vars",
        r#"{"version":1,"variables":[
            {"id":"v1","name":"rs","language":"rust","initializer":{"kind":"value","value":1}},
            {"id":"v2","name":"py","language":"python","type":"string","initializer":{"kind":"value","value":1}},
            {"id":"v3","name":"bad","type":"int","initializer":{"kind":"value","value":"nope"}},
            {"id":"v4","name":"lang","language":"ruby","initializer":{"kind":"value","value":1}}
        ]}"#,
    );
    let (variables, diagnostics) = load_graph_variables(&graph);
    assert!(variables.is_empty());
    let codes: std::collections::HashSet<_> =
        diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(codes.contains("vars-type"));
    assert!(codes.contains("vars-value"));
    assert!(codes.contains("vars-language"));
}

#[test]
fn binding_diagnostics_and_builtin_contracts() {
    let catalog: indexmap::IndexMap<String, NodeSpec> = indexmap::IndexMap::new();
    let graph = spatial_from_nodes(vec![start_node()]);
    let result = bind_graph(&graph, &catalog, None, None, None, None, None, false, None);
    assert!(result.ok(), "{:?}", result.diagnostics);

    // Start constraints.
    let bad_start = json!({
        "id": "start", "title": "start",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            pin("start-in", "exec", "input", None),
            pin("start-out-a", "exec", "output", None),
            pin("start-out-b", "exec", "output", None),
            pin("start-data-in", "data", "input", None),
            pin("start-data-out", "data", "output", None)
        ],
        "config": null
    });
    let result = bind_graph(
        &spatial_from_nodes(vec![bad_start]),
        &catalog,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    );
    let got: Vec<&str> = result.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert_eq!(
        got,
        [
            "start-exec-inputs-not-allowed",
            "start-exec-output-count-mismatch",
            "start-data-inputs-not-allowed",
            "data-pin-missing-label"
        ]
    );

    // Literal type inference and branch binding.
    let literal_pin = pin("lit-out", "data", "output", Some("15"));
    let mut literal = node_graph("literal", vec![literal_pin]);
    literal["id"] = json!("lit");
    let branch = json!({
        "id": "branch", "title": "branch",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            pin("branch-in", "exec", "input", None),
            pin("branch-false", "exec", "output", Some("2")),
            pin("branch-true", "exec", "output", Some("1")),
            pin("branch-condition", "data", "input", Some("condition"))
        ],
        "config": null
    });
    let result = bind_graph(
        &spatial_from_nodes(vec![start_node(), literal, branch]),
        &catalog,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(result.ok(), "{:?}", result.diagnostics);
    let graph = result.graph.unwrap();
    let bound_literal = graph.nodes.iter().find(|n| n.id == "lit").unwrap();
    assert!(bound_literal.is_literal());
    assert_eq!(bound_literal.data_outputs[0].type_name, "int");
    let bound_branch = graph.nodes.iter().find(|n| n.id == "branch").unwrap();
    assert!(bound_branch.is_branch());
    assert_eq!(bound_branch.exec_outputs[0].pin_id, "branch-true");
    assert_eq!(bound_branch.exec_outputs[1].pin_id, "branch-false");

    // Exec label diagnostics.
    let target = node_graph(
        "n",
        vec![
            pin("n-out-none", "exec", "output", None),
            pin("n-out-text", "exec", "output", Some("x")),
            pin("n-out-1a", "exec", "output", Some("1")),
            pin("n-out-1b", "exec", "output", Some("1")),
        ],
    );
    let mut catalog = indexmap::IndexMap::new();
    catalog.insert(
        "n".to_string(),
        spec("n", vec![], vec![], 0, 4, None),
    );
    let result = bind_graph(
        &spatial_from_nodes(vec![start_node(), target]),
        &catalog,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    );
    let got: Vec<&str> = result.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert_eq!(
        got,
        [
            "exec-pin-missing-label",
            "exec-pin-non-numeric-label",
            "exec-pin-duplicate-label"
        ]
    );

    // Error pins.
    let foo = node_graph(
        "foo",
        vec![
            pin("foo-exec-in", "exec", "input", None),
            pin("foo-exec-out", "exec", "output", Some("1")),
            pin("foo-exec-error", "exec", "output", Some("2")),
            pin("foo-out-error", "data", "output", Some("error")),
        ],
    );
    let mut catalog = indexmap::IndexMap::new();
    catalog.insert(
        "foo".to_string(),
        spec(
            "foo",
            vec![],
            vec![],
            1,
            1,
            Some(PinSpec::new("error", "string")),
        ),
    );
    let result = bind_graph(
        &spatial_from_nodes(vec![start_node(), foo]),
        &catalog,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(result.ok(), "{:?}", result.diagnostics);
    let graph = result.graph.unwrap();
    let bound = graph.nodes.iter().find(|n| n.id == "node-foo").unwrap();
    assert_eq!(bound.exec_outputs.len(), 2);
    assert!(!bound.exec_outputs[0].is_error);
    assert!(bound.exec_outputs[1].is_error);
    assert_eq!(bound.normal_exec_outputs().len(), 1);
    assert!(bound.data_outputs[0].is_error);
}

#[test]
fn binding_signals_variables_and_resources() {
    // Value variable var / var_set.
    let mut variables = indexmap::IndexMap::new();
    variables.insert(
        "count".to_string(),
        GraphVariable {
            id: "v1".to_string(),
            name: "count".to_string(),
            r#type: "int".to_string(),
            capacity: 64,
            kind: "value".to_string(),
            on_full: "error".to_string(),
            language: None,
            declared_type: None,
            initial_value: Some(saber_wire::CanonicalValue::Int(0)),
        },
    );
    let var = json!({
        "id": "var", "title": "var",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [{
            "id": "var-value", "node_id": "var", "kind": "data", "side": "output",
            "center": {"x": 0.0, "y": 0.0}, "label": "count", "label_id": null
        }],
        "config": "{\"variable\":\"count\"}"
    });
    let var_set = json!({
        "id": "set", "title": "var_set",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            pin("set-in", "exec", "input", None),
            pin("set-out", "exec", "output", None),
            pin("set-value", "data", "input", Some("count")),
            pin("set-updated", "data", "output", Some("count"))
        ],
        "config": "{\"variable\":\"count\"}"
    });
    let catalog = indexmap::IndexMap::new();
    let result = bind_graph(
        &spatial_from_nodes(vec![start_node(), var, var_set]),
        &catalog,
        None,
        None,
        Some(&variables),
        None,
        None,
        false,
        None,
    );
    assert!(result.ok(), "{:?}", result.diagnostics);
    let graph = result.graph.unwrap();
    let bound_var = graph.nodes.iter().find(|n| n.id == "var").unwrap();
    assert!(bound_var.is_var());
    assert_eq!(bound_var.data_outputs[0].name, "count");
    let bound_set = graph.nodes.iter().find(|n| n.id == "set").unwrap();
    assert_eq!(bound_set.data_inputs[0].type_name, "int");
    assert_eq!(bound_set.data_outputs[0].type_name, "int");

    // Job handle fan-out and resource boundary diagnostics.
    let await1 = json!({
        "id": "a1", "title": "await",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            pin("a1-in", "exec", "input", None),
            pin("a1-out0", "exec", "output", Some("0")),
            pin("a1-out1", "exec", "output", Some("1")),
            pin("a1-job", "data", "input", Some("job")),
            pin("a1-result", "data", "output", Some("result")),
            pin("a1-error", "data", "output", Some("error"))
        ],
        "config": null
    });
    let queue_add = json!({
        "id": "add", "title": "queue_add",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            pin("add-in", "exec", "input", None),
            pin("add-out0", "exec", "output", Some("0")),
            pin("add-out1", "exec", "output", Some("1")),
            pin("add-queue", "data", "input", Some("queue")),
            pin("add-callable", "data", "input", Some("callable")),
            pin("add-job", "data", "output", Some("job")),
            pin("add-error", "data", "output", Some("error"))
        ],
        "config": null
    });
    let await2 = await1.clone();
    let mut await2 = await2;
    await2["id"] = json!("a2");
    await2["pins"][0]["id"] = json!("a2-in");
    await2["pins"][1]["id"] = json!("a2-out0");
    await2["pins"][2]["id"] = json!("a2-out1");
    await2["pins"][3]["id"] = json!("a2-job");
    await2["pins"][4]["id"] = json!("a2-result");
    await2["pins"][5]["id"] = json!("a2-error");
    let spatial: saber_compiler::extract::SpatialGraph = serde_json::from_value(json!({
        "nodes": [start_node(), queue_add, await1, await2],
        "wires": [
            {"id": "w1", "source_pin_id": "add-job", "target_pin_id": "a1-job"},
            {"id": "w2", "source_pin_id": "add-job", "target_pin_id": "a2-job"}
        ]
    }))
    .unwrap();
    let result = bind_graph(&spatial, &catalog, None, None, None, None, None, false, None);
    assert!(result
        .diagnostics
        .iter()
        .any(|d| d.code == "job-multiple-consumers"));

    // Resource handle can't cross a script node boundary.
    let mut catalog = indexmap::IndexMap::new();
    catalog.insert(
        "handle".to_string(),
        spec(
            "handle",
            vec![PinSpec::new("q", "queue")],
            vec![],
            1,
            1,
            None,
        ),
    );
    let handle = node_graph(
        "handle",
        vec![
            pin("handle-in", "exec", "input", None),
            pin("handle-out", "exec", "output", None),
            pin("handle-q", "data", "input", Some("q")),
        ],
    );
    let var = json!({
        "id": "var", "title": "var",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [{
            "id": "var-value", "node_id": "var", "kind": "data", "side": "output",
            "center": {"x": 0.0, "y": 0.0}, "label": "value", "label_id": null
        }],
        "config": "{\"variable\":\"jobs\"}"
    });
    let mut variables = indexmap::IndexMap::new();
    variables.insert(
        "jobs".to_string(),
        GraphVariable {
            id: "v-jobs".to_string(),
            name: "jobs".to_string(),
            r#type: "queue".to_string(),
            capacity: 64,
            kind: "queue".to_string(),
            on_full: "error".to_string(),
            language: None,
            declared_type: None,
            initial_value: None,
        },
    );
    let spatial: saber_compiler::extract::SpatialGraph = serde_json::from_value(json!({
        "nodes": [start_node(), var, handle],
        "wires": [{"id": "wq", "source_pin_id": "var-value", "target_pin_id": "handle-q"}]
    }))
    .unwrap();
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
    assert!(result.diagnostics.iter().any(|d| d.code == "resource-boundary"));
}

#[test]
fn validation_warnings_orphaned_and_unconnected() {
    let scene = parse_scene(&reference_raw()).unwrap();
    let spatial = extract_graph(&scene).graph.unwrap();
    let catalog = load_workspace(&fixture("project")).unwrap();
    let without_start_wire = saber_compiler::extract::SpatialGraph {
        nodes: spatial.nodes.clone(),
        wires: spatial
            .wires
            .iter()
            .filter(|wire| wire.id != "wire-start-increment")
            .cloned()
            .collect(),
    };
    let result = bind_graph(
        &without_start_wire,
        &catalog,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(result.ok(), "{:?}", result.diagnostics);
    let got: Vec<&str> = result.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert_eq!(
        got,
        [
            "orphaned-node",
            "orphaned-node",
            "orphaned-node",
            "disconnected-wire",
            "disconnected-wire",
            "disconnected-wire"
        ]
    );
    assert!(result.diagnostics.iter().all(|d| d.severity == "warning"));

    let without_data_wire = saber_compiler::extract::SpatialGraph {
        nodes: spatial.nodes.clone(),
        wires: spatial
            .wires
            .iter()
            .filter(|wire| wire.id != "wire-source-x")
            .cloned()
            .collect(),
    };
    let result = bind_graph(
        &without_data_wire,
        &catalog,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    );
    let got: Vec<&str> = result.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert_eq!(got, ["orphaned-node", "unconnected-input"]);
}

#[test]
fn preflight_and_graph_loader_contract() {
    let reference = fixture("project/reference.excalidraw");
    let loaded = load_bound_graph(
        &reference,
        &fixture("project"),
        None,
        false,
    )
    .unwrap();
    let result = saber_compiler::preflight_bound_graph(&loaded.graph);
    assert!(result.ok, "{:?}", result.nodes);
    assert_eq!(result.nodes.len(), 3);
    assert_eq!(
        result.nodes.iter().map(|n| n.node_name.as_str()).collect::<Vec<_>>(),
        ["source", "increment", "print"]
    );
    assert!(result
        .nodes
        .iter()
        .all(|n| n.artifact_kind.as_deref() == Some("python-code")));
    assert!(result
        .nodes
        .iter()
        .all(|n| n.cache_key.as_deref().unwrap_or("").starts_with("py:")));

    // Helper compile failures are reported and top-level code is not executed.
    let tmp = TempDir::new();
    tmp.write("good.py", "def good():\n    print('SIDE EFFECT RAN')\n");
    tmp.write(
        "bad.py",
        "import badhelper\ndef bad():\n    return badhelper.value()\n",
    );
    tmp.write("badhelper.py", "def value(:\n    pass\n");
    tmp.write_json(
        ".saber",
        &json!({"nodes": {
            "good": {"language":"python","languageVersion":"3.14","script":"good.py",
                     "exec":{"in":0,"out":0},"inputs":[],"outputs":[]},
            "bad": {"language":"python","languageVersion":"3.14","script":"bad.py",
                    "files":["badhelper.py"],"exec":{"in":0,"out":0},"inputs":[],"outputs":[]}
        }}),
    );
    let spec_bad = load_catalog_node(&tmp.path().join(".saber"), "bad").unwrap();
    let err = compile_script_node(&spec_bad).unwrap_err();
    assert!(err.message.contains("failed to compile Python helper file"));
    assert!(err.message.contains("badhelper"));
    assert!(!err.message.contains("SIDE EFFECT RAN"));

    // Rust compile failure is a structured NodeCompileError.
    let tmp = TempDir::new();
    tmp.write("bad.rs", "pub fn bad() -> i64 { let x: i64 = \"no\"; x }\n");
    tmp.write_json(
        ".saber",
        &json!({"nodes": {"bad": {
            "language":"rust","languageVersion":"1.99","script":"bad.rs",
            "exec":{"in":0,"out":0},"inputs":[],"outputs":[]
        }}}),
    );
    let old = std::env::var_os("SABER_RUST_CACHE");
    std::env::set_var("SABER_RUST_CACHE", tmp.path().join("rust-cache"));
    let spec_bad = load_catalog_node(&tmp.path().join(".saber"), "bad").unwrap();
    let err = compile_script_node(&spec_bad).unwrap_err();
    assert_eq!(err.error_type, "NodeCompileError");
    assert!(err.message.contains("failed to compile Rust script"));
    match old {
        Some(value) => std::env::set_var("SABER_RUST_CACHE", value),
        None => std::env::remove_var("SABER_RUST_CACHE"),
    }
}
