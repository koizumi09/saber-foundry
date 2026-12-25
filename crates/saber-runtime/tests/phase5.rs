use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Once;

use serde_json::{json, Value};

use saber_runtime::node_tests::{
    discover_suites, load_tests_file, run_node_suite, run_test_suites,
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
static CACHE_INIT: Once = Once::new();

fn init_cache() {
    CACHE_INIT.call_once(|| {
        let base = PathBuf::from("/tmp/opencode").join(format!(
            "saber-runtime-phase5-cache-{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&base);
        std::env::set_var("SABER_PYTHON_CACHE", base.join("python"));
        std::env::set_var("SABER_RUST_CACHE", base.join("rust"));
    });
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> Self {
        let path = PathBuf::from("/tmp/opencode").join(format!(
            "saber-runtime-phase5-{}-{}",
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

fn build_identity_excalidraw() -> Value {
    let mut elements = Vec::new();
    let mut pins: BTreeMap<&str, (f64, f64, bool)> = BTreeMap::new();
    let nodes = [
        (
            "start",
            "start",
            0.0,
            vec![
                ("se", "diamond", "output", None::<&str>),
                ("sv", "ellipse", "output", Some("value: any")),
            ],
        ),
        (
            "ret",
            "return",
            400.0,
            vec![
                ("re", "diamond", "input", None),
                ("ro", "ellipse", "input", Some("out: any")),
            ],
        ),
    ];
    for (id, title, x, node_pins) in nodes {
        let height = 140.0;
        let width = 280.0;
        elements.push(json!({
            "id": id, "type": "rectangle", "x": x, "y": 0.0,
            "width": width, "height": height, "angle": 0,
            "boundElements": [{"type": "text", "id": format!("{id}-title")}]
        }));
        elements.push(json!({
            "id": format!("{id}-title"), "type": "text", "x": x, "y": 6.0,
            "width": width, "height": 25.0, "angle": 0,
            "text": title, "containerId": id
        }));
        elements.push(json!({
            "id": format!("{id}-dir"), "type": "arrow", "x": x + width / 2.0 - 20.0,
            "y": height - 16.0, "angle": 0, "points": [[0, 0], [40, 0]],
            "startBinding": null, "endBinding": null
        }));
        let rows = node_pins.len();
        for (index, (pin_id, shape, side, label)) in node_pins.into_iter().enumerate() {
            let row_y = 60.0 + index as f64 * 36.0;
            let center_x = if side == "input" { x + 16.0 } else { x + width - 16.0 };
            elements.push(json!({
                "id": pin_id, "type": shape,
                "x": center_x - 10.0, "y": row_y - 10.0,
                "width": 20.0, "height": 20.0, "angle": 0,
                "boundElements": null
            }));
            pins.insert(pin_id, (center_x, row_y, side == "input"));
            if let Some(label_text) = label {
                let label_width = (label_text.len() as f64 * 9.0).max(12.0);
                let label_x = if side == "input" {
                    center_x + 10.0 + 8.0
                } else {
                    center_x - 10.0 - 8.0 - label_width
                };
                elements.push(json!({
                    "id": format!("{pin_id}-label"), "type": "text",
                    "x": label_x, "y": row_y - 10.0,
                    "width": label_width, "height": 20.0, "angle": 0,
                    "text": label_text, "containerId": null
                }));
            }
        }
        let _ = rows;
    }
    for (index, (source, target)) in [("se", "re"), ("sv", "ro")].into_iter().enumerate() {
        let (sx, sy, _) = pins[source];
        let (tx, ty, _) = pins[target];
        let min_x = sx.min(tx);
        let min_y = sy.min(ty);
        elements.push(json!({
            "id": format!("wire-{index}"), "type": "arrow",
            "x": min_x, "y": min_y, "angle": 0,
            "points": [[sx - min_x, sy - min_y], [tx - min_x, ty - min_y]],
            "startBinding": {"elementId": source, "focus": 0, "gap": 0},
            "endBinding": {"elementId": target, "focus": 0, "gap": 0}
        }));
    }
    json!({"type": "excalidraw", "version": 2, "elements": elements})
}

fn write_basic_project(tmp: &TempDir) {
    tmp.write(
        "code.py",
        "def add(x: int, y: int) -> int:\n    return x + y\n\n\
         def scaled(x: int, factor: int = 2) -> int:\n    return x * factor\n\n\
         def fail_on_zero(x: int) -> int:\n    if x == 0:\n        raise ZeroDivisionError('zero not allowed')\n    return 10 // x\n",
    );
    tmp.write_json(
        ".saber",
        &json!({"nodes": {
            "add": {
                "language": "python", "languageVersion": "3.14", "script": "code.py",
                "exec": {"in": 0, "out": 0},
                "inputs": [
                    {"name": "x", "type": "int"},
                    {"name": "y", "type": "int"}
                ],
                "outputs": [{"name": "sum", "type": "int"}]
            },
            "scaled": {
                "language": "python", "languageVersion": "3.14", "script": "code.py",
                "exec": {"in": 0, "out": 0},
                "inputs": [
                    {"name": "x", "type": "int"},
                    {"name": "factor", "type": "int", "default": 3}
                ],
                "outputs": [{"name": "result", "type": "int"}]
            },
            "fail_on_zero": {
                "language": "python", "languageVersion": "3.14", "script": "code.py",
                "exec": {"in": 1, "out": 1},
                "inputs": [{"name": "x", "type": "int"}],
                "outputs": [{"name": "result", "type": "int"}],
                "error": {"name": "error", "type": "string"}
            }
        }}),
    );
    tmp.write_json(
        ".tests",
        &json!({"nodes": {
            "add": [
                {
                    "name": "adds ints",
                    "inputs": {"x": 2, "y": 3},
                    "outputs": {"sum": 5}
                },
                {
                    "name": "rejects bool at canonical boundary",
                    "inputs": {"x": true, "y": 1},
                    "raises": {
                        "type": "TypeError",
                        "messageContains": "expects int"
                    }
                }
            ],
            "scaled": [
                {
                    "inputs": {"x": 4},
                    "outputs": {"result": 12}
                }
            ],
            "fail_on_zero": [
                {
                    "name": "raises",
                    "inputs": {"x": 0},
                    "raises": {
                        "type": "ZeroDivisionError",
                        "messageContains": "zero not allowed"
                    }
                },
                {
                    "name": "error pin expectation",
                    "inputs": {"x": 0},
                    "error": "zero not allowed"
                }
            ]
        }}),
    );
}

#[test]
fn loads_validates_and_runs_basic_suites() {
    init_cache();
    let tmp = TempDir::new();
    write_basic_project(&tmp);

    let tests = load_tests_file(&tmp.path().join(".tests")).unwrap();
    assert_eq!(tests["add"].len(), 2);
    assert_eq!(tests["scaled"][0].name, "Case 1");
    assert_eq!(
        tests["fail_on_zero"][1]
            .error
            .as_ref()
            .unwrap()
            .message_contains
            .as_deref(),
        Some("zero not allowed")
    );

    let discovered = discover_suites(tmp.path());
    assert_eq!(discovered.errors, Vec::<String>::new());
    let names: Vec<&str> = discovered
        .suites
        .iter()
        .map(|suite| suite.node_name.as_str())
        .collect();
    assert_eq!(names, ["add", "fail_on_zero", "scaled"]);

    let report = run_test_suites(tmp.path(), Some(&[]), 30.0, None);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["errors"], json!([]));
    let nodes = report["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 3);
    for node in nodes {
        assert_eq!(node["status"], "passed", "{node}");
    }
    let scaled = nodes
        .iter()
        .find(|node| node["node"] == "scaled")
        .unwrap();
    assert_eq!(scaled["cases"][0]["actual"], json!({"result": 12}));
}

#[test]
fn failures_report_expected_actual_and_messages() {
    init_cache();
    let tmp = TempDir::new();
    write_basic_project(&tmp);
    let mut data: Value =
        serde_json::from_str(&fs::read_to_string(tmp.path().join(".tests")).unwrap()).unwrap();
    data["nodes"]["add"][0]["outputs"]["sum"] = json!(99);
    data["nodes"]["add"][1]["raises"] = json!({"type": "ValueError"});
    tmp.write_json(".tests", &data);

    let report = run_test_suites(tmp.path(), Some(&["add".to_string()]), 30.0, None);
    assert_eq!(report["ok"], false);
    assert_eq!(report["nodes"].as_array().unwrap().len(), 1);
    let suite = &report["nodes"][0];
    assert_eq!(suite["status"], "failed");
    let case = &suite["cases"][0];
    assert_eq!(case["status"], "failed");
    assert_eq!(case["expected"], json!({"sum": 99}));
    assert_eq!(case["actual"], json!({"sum": 5}));
    assert!(case["message"]
        .as_str()
        .unwrap()
        .contains("output mismatch"));
    let case2 = &suite["cases"][1];
    assert_eq!(case2["status"], "failed");
    assert!(case2["message"]
        .as_str()
        .unwrap()
        .contains("expected ValueError"));
}

#[test]
fn strict_equal_distinguishes_int_and_float_and_object_order() {
    init_cache();
    let tmp = TempDir::new();
    tmp.write(
        "code.py",
        "def f(value: any) -> any:\n    return value\n\n\
         def number() -> float:\n    return 1.0\n\n\
         def same(x: int, y: int) -> int:\n    return x + y\n",
    );
    tmp.write_json(
        ".saber",
        &json!({"nodes": {
            "f": {
                "language": "python", "languageVersion": "3.14", "script": "code.py",
                "exec": {"in": 0, "out": 0},
                "inputs": [{"name": "value", "type": "any"}],
                "outputs": [{"name": "result", "type": "any"}]
            },
            "number": {
                "language": "python", "languageVersion": "3.14", "script": "code.py",
                "exec": {"in": 0, "out": 0}, "inputs": [],
                "outputs": [{"name": "result", "type": "float"}]
            },
            "same": {
                "language": "python", "languageVersion": "3.14", "script": "code.py",
                "exec": {"in": 0, "out": 0},
                "inputs": [
                    {"name": "x", "type": "int"},
                    {"name": "y", "type": "int"}
                ],
                "outputs": [{"name": "result", "type": "int"}]
            }
        }}),
    );
    tmp.write_json(
        ".tests",
        &json!({"nodes": {
            "f": [{
                "name": "object order ignored",
                "inputs": {"value": {"b": 2, "a": 1}},
                "outputs": {"result": {"a": 1, "b": 2}}
            }],
            "number": [{
                "name": "int is not float",
                "inputs": {},
                "outputs": {"result": 1}
            }],
            "same": [{
                "name": "bool is not int",
                "inputs": {"x": true, "y": 1},
                "outputs": {"result": 2}
            }]
        }}),
    );
    let report = run_test_suites(tmp.path(), None, 30.0, None);
    assert_eq!(report["ok"], false);
    let nodes = report["nodes"].as_array().unwrap();
    let f = nodes.iter().find(|node| node["node"] == "f").unwrap();
    assert_eq!(f["status"], "passed", "{f}");
    let number = nodes.iter().find(|node| node["node"] == "number").unwrap();
    assert_eq!(number["status"], "failed");
    let same = nodes.iter().find(|node| node["node"] == "same").unwrap();
    assert_eq!(same["status"], "failed");
}

#[test]
fn discovery_reports_malformed_files_pins_and_filters() {
    init_cache();
    let tmp = TempDir::new();
    write_basic_project(&tmp);
    let path = tmp.path().join(".tests");
    let mut data: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    data["nodes"]["add"][0]["inputs"]["z"] = json!(1);
    tmp.write_json(".tests", &data);
    let report = run_test_suites(tmp.path(), None, 30.0, None);
    assert_eq!(report["ok"], false);
    assert!(report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .any(|error| error.as_str().unwrap().contains("unknown input")));
    // The invalid node is omitted, while valid sibling nodes still run.
    let nodes = report["nodes"].as_array().unwrap();
    assert!(!nodes.iter().any(|node| node["node"] == "add"));
    assert!(nodes.iter().any(|node| node["node"] == "scaled"));

    // Error expectations require an error output on the node.
    write_basic_project(&tmp);
    let mut data: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    data["nodes"]["add"][0].as_object_mut().unwrap().remove("outputs");
    data["nodes"]["add"][0]["error"] = json!({"messageContains": "x"});
    tmp.write_json(".tests", &data);
    let report = run_test_suites(tmp.path(), None, 30.0, None);
    assert!(report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .any(|error| error.as_str().unwrap().contains("no error output")));

    // Unknown requested node filter produces an error.
    write_basic_project(&tmp);
    let report = run_test_suites(tmp.path(), Some(&["missing".to_string()]), 30.0, None);
    assert_eq!(report["ok"], false);
    assert_eq!(report["nodes"], json!([]));
    assert!(report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .any(|error| error.as_str().unwrap().contains("no tests found for node 'missing'")));

    // Malformed JSON and unknown fields are reported.
    tmp.write(".tests", "{\"nodes\":");
    let report = run_test_suites(tmp.path(), None, 30.0, None);
    assert!(report["errors"][0]
        .as_str()
        .unwrap()
        .contains("invalid JSON"));
    tmp.write_json(".tests", &json!({"nodes": {}, "extra": 1}));
    let report = run_test_suites(tmp.path(), None, 30.0, None);
    assert!(report["errors"][0]
        .as_str()
        .unwrap()
        .contains("unknown field"));

    // Empty node list is skipped, and no tests is success.
    tmp.write_json(".tests", &json!({"nodes": {"add": []}}));
    let report = run_test_suites(tmp.path(), None, 30.0, None);
    assert_eq!(report["ok"], true);
    assert_eq!(report["nodes"], json!([]));
}

#[test]
fn graph_nodes_run_through_bound_inner_graphs() {
    init_cache();
    let tmp = TempDir::new();
    tmp.write_json("identity.excalidraw", &build_identity_excalidraw());
    tmp.write_json(
        ".saber",
        &json!({"nodes": {
            "identity": {
                "kind": "graph", "graph": "identity.excalidraw",
                "exec": {"in": 0, "out": 0},
                "inputs": [{"name": "value", "type": "any"}],
                "outputs": [{"name": "out", "type": "any"}]
            }
        }}),
    );
    tmp.write_json(
        ".tests",
        &json!({"nodes": {
            "identity": [{
                "name": "passes value through",
                "inputs": {"value": {"a": [1, 2]}},
                "outputs": {"out": {"a": [1, 2]}}
            }]
        }}),
    );
    let report = run_node_suite(
        tmp.path(),
        &tmp.path().join(".saber"),
        &tmp.path().join(".tests"),
        "identity",
    );
    assert_eq!(report["status"], "passed", "{report}");
    assert_eq!(report["cases"][0]["status"], "passed");
}

#[test]
fn run_node_suite_consumes_fragments_and_reports_unknown_nodes() {
    init_cache();
    let tmp = TempDir::new();
    tmp.write(
        "code.py",
        "def only(x: int) -> int:\n    return x + 1\n",
    );
    tmp.write_json(
        ".saber",
        &json!({"nodes": {}}),
    );
    tmp.write_json(
        "only.saber",
        &json!({"nodes": {
            "only": {
                "language": "python", "languageVersion": "3.14", "script": "code.py",
                "exec": {"in": 0, "out": 0},
                "inputs": [{"name": "x", "type": "int"}],
                "outputs": [{"name": "result", "type": "int"}]
            }
        }}),
    );
    tmp.write_json(
        ".tests",
        &json!({"nodes": {
            "only": [{"inputs": {"x": 1}, "outputs": {"result": 2}}],
            "missing": [{"inputs": {}, "outputs": {}}]
        }}),
    );
    let report = run_node_suite(
        tmp.path(),
        &tmp.path().join(".saber"),
        &tmp.path().join(".tests"),
        "only",
    );
    assert_eq!(report["status"], "passed", "{report}");
    assert!(!tmp.path().join("only.saber").exists());

    let report = run_node_suite(
        tmp.path(),
        &tmp.path().join(".saber"),
        &tmp.path().join(".tests"),
        "missing",
    );
    assert_eq!(report["status"], "failed");
    assert!(report["message"]
        .as_str()
        .unwrap()
        .contains("not defined in this catalog"));
}

// Keep BTreeMap referenced to make it easy to extend helpers with map assertions.
#[allow(dead_code)]
fn _map_anchor() -> BTreeMap<String, String> {
    BTreeMap::new()
}
