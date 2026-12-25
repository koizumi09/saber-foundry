use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Value};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "saber-cli-test-{}-{}",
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

fn repo_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
        .join("tests/fixtures")
        .join(name)
}

fn run_saber(args: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_saber"))
        .args(args)
        .output()
        .unwrap();
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

struct BNode {
    id: &'static str,
    title: &'static str,
    x: f64,
    pins: Vec<(&'static str, &'static str, &'static str, Option<&'static str>)>,
}

fn build_excalidraw(nodes: Vec<BNode>, wires: Vec<(&str, &str)>) -> Value {
    let mut elements: Vec<Value> = Vec::new();
    let mut pin_nodes: std::collections::HashMap<&str, (&str, f64, f64, bool)> =
        std::collections::HashMap::new();
    for node in nodes {
        let inputs: Vec<_> = node
            .pins
            .iter()
            .filter(|pin| pin.2 == "input")
            .collect();
        let outputs: Vec<_> = node
            .pins
            .iter()
            .filter(|pin| pin.2 == "output")
            .collect();
        let rows = inputs.len().max(outputs.len());
        let width = 280.0;
        let height = (55.0 + (rows.saturating_sub(1)) as f64 * 36.0 + 30.0).max(140.0);
        elements.push(json!({
            "id": node.id, "type": "rectangle", "x": node.x, "y": 0.0,
            "width": width, "height": height, "angle": 0,
            "boundElements": [{"type": "text", "id": format!("{}-title", node.id)}]
        }));
        elements.push(json!({
            "id": format!("{}-title", node.id), "type": "text",
            "x": node.x, "y": 6.0, "width": width, "height": 25.0, "angle": 0,
            "text": node.title, "containerId": node.id
        }));
        elements.push(json!({
            "id": format!("{}-dir", node.id), "type": "arrow",
            "x": node.x + width / 2.0 - 20.0, "y": height - 16.0, "angle": 0,
            "points": [[0, 0], [40, 0]], "startBinding": null, "endBinding": null
        }));
        let exec_inputs: Vec<_> = inputs.iter().filter(|pin| pin.1 == "diamond").collect();
        let exec_outputs: Vec<_> = outputs.iter().filter(|pin| pin.1 == "diamond").collect();
        for index in 0..rows {
            let row_y = 60.0 + index as f64 * 36.0;
            for (side_pins, center_x, is_input) in [
                (&inputs, node.x + 16.0, true),
                (&outputs, node.x + width - 16.0, false),
            ] {
                let Some(pin) = side_pins.get(index) else {
                    continue;
                };
                elements.push(json!({
                    "id": pin.0, "type": pin.1,
                    "x": center_x - 10.0, "y": row_y - 10.0,
                    "width": 20.0, "height": 20.0, "angle": 0,
                    "boundElements": null
                }));
                pin_nodes.insert(pin.0, (node.id, node.x, row_y, is_input));
                let label_text = if pin.1 == "diamond" {
                    if pin.2 == "input" && exec_inputs.len() > 1 {
                        Some(exec_inputs.iter().position(|p| p.0 == pin.0).unwrap().to_string())
                    } else if pin.2 == "output" && exec_outputs.len() > 1 {
                        Some(exec_outputs.iter().position(|p| p.0 == pin.0).unwrap().to_string())
                    } else {
                        None
                    }
                } else {
                    pin.3.map(str::to_string)
                };
                let Some(label_text) = label_text else { continue };
                let label_width = (label_text.len() as f64 * 9.0).max(12.0);
                let label_x = if is_input {
                    center_x + 10.0 + 8.0
                } else {
                    center_x - 10.0 - 8.0 - label_width
                };
                elements.push(json!({
                    "id": format!("{}-label", pin.0), "type": "text",
                    "x": label_x, "y": row_y - 10.0, "width": label_width,
                    "height": 20.0, "angle": 0, "text": label_text, "containerId": null
                }));
            }
        }
        let _ = node.id;
    }
    for (wire_index, (source_pin, target_pin)) in wires.iter().enumerate() {
        let (s_node, s_x, s_row, s_input) = pin_nodes[source_pin];
        let (t_node, t_x, t_row, t_input) = pin_nodes[target_pin];
        let _ = (s_node, t_node);
        let start = (
            if s_input { s_x + 16.0 } else { s_x + 280.0 - 16.0 },
            s_row,
        );
        let end = (
            if t_input { t_x + 16.0 } else { t_x + 280.0 - 16.0 },
            t_row,
        );
        let min_x = start.0.min(end.0);
        let min_y = start.1.min(end.1);
        elements.push(json!({
            "id": format!("wire-{wire_index}-{source_pin}-{target_pin}"),
            "type": "arrow", "x": min_x, "y": min_y, "angle": 0,
            "points": [[start.0 - min_x, start.1 - min_y], [end.0 - min_x, end.1 - min_y]],
            "startBinding": {"elementId": source_pin, "focus": 0, "gap": 0},
            "endBinding": {"elementId": target_pin, "focus": 0, "gap": 0}
        }));
    }
    json!({"type": "excalidraw", "version": 2, "elements": elements})
}

#[test]
fn check_reference_graph_json_and_human_output() {
    let reference = repo_fixture("project/reference.excalidraw");
    let (code, stdout, stderr) = run_saber(&["check", reference.to_str().unwrap(), "--json"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stderr, "");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["exitCode"], 0);
    assert_eq!(payload["compiled"], 3);
    assert_eq!(payload["failed"], 0);
    let names: Vec<&str> = payload["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["nodeName"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["source", "increment", "print"]);
    assert!(payload["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .all(|node| node["artifactKind"] == "python-code" && node["status"] == "ok"));

    let (code, stdout, stderr) = run_saber(&["check", reference.to_str().unwrap()]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("Check passed"));
    assert!(stdout.contains("3 node(s) compiled"));

    let missing = std::env::temp_dir().join("saber-cli-missing-excalidraw");
    let (code, stdout, stderr) = run_saber(&["check", missing.to_str().unwrap(), "--json"]);
    assert_eq!(code, 1);
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], false);
    assert_eq!(payload["error"]["phase"], "load");
    assert_eq!(payload["graph"], missing.to_str().unwrap());
    let _ = stderr;
}

#[test]
fn check_node_compiles_single_node_and_reports_helper_errors() {
    let tmp = TempDir::new();
    tmp.write("ok.py", "def ok() -> int:\n    return 1\n");
    tmp.write("helper.py", "def broken(:\n    pass\n");
    tmp.write("uses.py", "import helper\ndef uses() -> int:\n    return 1\n");
    tmp.write_json(
        ".saber",
        &json!({"nodes": {
            "ok": {"language":"python","languageVersion":"3.14","script":"ok.py",
                   "exec":{"in":0,"out":0},"inputs":[],"outputs":[{"name":"result","type":"int"}]},
            "uses": {"language":"python","languageVersion":"3.14","script":"uses.py",
                     "files":["helper.py"],"exec":{"in":0,"out":0},"inputs":[],
                     "outputs":[{"name":"result","type":"int"}]},
            "ignoredInvalidSibling": {"language":"ruby","languageVersion":"3.4","script":"ok.py",
                     "exec":{"in":0,"out":0},"inputs":[],"outputs":[]}
        }}),
    );
    let catalog = tmp.path().join(".saber");
    let (code, stdout, stderr) = run_saber(&[
        "check-node",
        catalog.to_str().unwrap(),
        "--node",
        "ok",
        "--json",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["status"], "ok");
    assert_eq!(payload["artifactKind"], "python-code");
    assert!(payload["cacheKey"].as_str().unwrap().starts_with("py:"));

    let (code, stdout, _) = run_saber(&[
        "check-node",
        catalog.to_str().unwrap(),
        "--node",
        "uses",
        "--json",
    ]);
    assert_eq!(code, 1);
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], false);
    assert_eq!(payload["status"], "error");
    assert!(payload["message"]
        .as_str()
        .unwrap()
        .contains("failed to compile Python helper file"));

    let (code, stdout, stderr) = run_saber(&[
        "check-node",
        catalog.to_str().unwrap(),
        "--node",
        "ok",
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("Node check passed"));
}

#[test]
fn check_recurses_into_graph_node_subgraphs_and_consumes_fragments() {
    let tmp = TempDir::new();
    tmp.write(
        "broken.py",
        "import brokenhelper\ndef broken():\n    return brokenhelper.run()\n",
    );
    tmp.write("brokenhelper.py", "def run(:\n    pass\n");
    tmp.write_json(
        ".saber",
        &json!({"nodes": {
            "broken": {"language":"python","languageVersion":"3.14","script":"broken.py",
                       "files":["brokenhelper.py"],"exec":{"in":1,"out":1},"inputs":[],"outputs":[]},
            "wrapper": {"kind":"graph","graph":"inner.excalidraw","exec":{"in":1,"out":1},
                        "inputs":[],"outputs":[]}
        }}),
    );
    tmp.write_json(
        "inner.excalidraw",
        &build_excalidraw(
            vec![
                BNode {
                    id: "start",
                    title: "start",
                    x: 0.0,
                    pins: vec![("is-exec", "diamond", "output", None)],
                },
                BNode {
                    id: "broken",
                    title: "broken",
                    x: 300.0,
                    pins: vec![
                        ("i-exec", "diamond", "input", None),
                        ("i-out", "diamond", "output", None),
                    ],
                },
                BNode {
                    id: "ret",
                    title: "return",
                    x: 600.0,
                    pins: vec![("r-exec", "diamond", "input", None)],
                },
            ],
            vec![("is-exec", "i-exec"), ("i-out", "r-exec")],
        ),
    );
    let outer = tmp.write_json(
        "outer.excalidraw",
        &build_excalidraw(
            vec![
                BNode {
                    id: "start",
                    title: "start",
                    x: 0.0,
                    pins: vec![("os-exec", "diamond", "output", None)],
                },
                BNode {
                    id: "wrapper",
                    title: "wrapper",
                    x: 300.0,
                    pins: vec![
                        ("ow-in", "diamond", "input", None),
                        ("ow-out", "diamond", "output", None),
                    ],
                },
            ],
            vec![("os-exec", "ow-in")],
        ),
    );
    let (code, stdout, stderr) = run_saber(&[
        "check",
        outer.to_str().unwrap(),
        "--root",
        tmp.path().to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 1, "{stderr}{stdout}");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], false);
    assert_eq!(payload["failed"], 1);
    assert_eq!(payload["error"]["nodeName"], "broken");

    // Fragment consumption via check.
    let tmp = TempDir::new();
    tmp.write("add.py", "def add():\n    return 1\n\ndef existing():\n    return 2\n");
    tmp.write_json(
        ".saber",
        &json!({"nodes": {"existing": {
            "language":"python","languageVersion":"3.14","script":"add.py",
            "exec":{"in":0,"out":0},"inputs":[],"outputs":[]
        }}}),
    );
    let graph = tmp.write_json(
        "flow.excalidraw",
        &build_excalidraw(
            vec![
                BNode {
                    id: "start",
                    title: "start",
                    x: 0.0,
                    pins: vec![("s-exec", "diamond", "output", None)],
                },
                BNode {
                    id: "add",
                    title: "add",
                    x: 300.0,
                    pins: vec![
                        ("a-in", "diamond", "input", None),
                        ("a-out", "diamond", "output", None),
                    ],
                },
            ],
            vec![("s-exec", "a-in")],
        ),
    );
    tmp.write_json(
        "add.saber",
        &json!({"nodes": {"add": {
            "language":"python","languageVersion":"3.14","script":"add.py",
            "exec":{"in":1,"out":1},"inputs":[],"outputs":[]
        }}}),
    );
    let (code, stdout, stderr) = run_saber(&[
        "check",
        graph.to_str().unwrap(),
        "--root",
        tmp.path().to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 0, "{stderr}{stdout}");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], true);
    assert!(!tmp.path().join("add.saber").exists());
    let catalog: Value =
        serde_json::from_str(&fs::read_to_string(tmp.path().join(".saber")).unwrap()).unwrap();
    assert!(catalog["nodes"].get("add").is_some());
}

#[test]
fn check_reports_rust_compile_failure() {
    let tmp = TempDir::new();
    tmp.write("bad.rs", "pub fn bad() -> i64 { let x: i64 = \"no\"; x }\n");
    tmp.write_json(
        ".saber",
        &json!({"nodes": {"bad": {
            "language":"rust","languageVersion":"1.99","script":"bad.rs",
            "exec":{"in":1,"out":1},"inputs":[],"outputs":[]
        }}}),
    );
    let graph = tmp.write_json(
        "rust_flow.excalidraw",
        &build_excalidraw(
            vec![
                BNode {
                    id: "start",
                    title: "start",
                    x: 0.0,
                    pins: vec![("s-exec", "diamond", "output", None)],
                },
                BNode {
                    id: "bad",
                    title: "bad",
                    x: 300.0,
                    pins: vec![
                        ("b-in", "diamond", "input", None),
                        ("b-out", "diamond", "output", None),
                    ],
                },
            ],
            vec![("s-exec", "b-in")],
        ),
    );
    let cache = tmp.path().join("rust-cache");
    let output = Command::new(env!("CARGO_BIN_EXE_saber"))
        .args([
            "check",
            graph.to_str().unwrap(),
            "--root",
            tmp.path().to_str().unwrap(),
            "--json",
        ])
        .env("SABER_RUST_CACHE", &cache)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], false);
    assert_eq!(payload["failed"], 1);
    assert_eq!(payload["nodes"][0]["language"], "rust");
    assert!(payload["error"]["message"]
        .as_str()
        .unwrap()
        .contains("failed to compile Rust script"));
}

fn run_saber_env(args: &[&str], envs: &[(&str, &str)]) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_saber"));
    command.args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    let output = command.output().unwrap();
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    )
}

#[test]
fn run_reference_graph_json_human_and_trace_jsonl() {
    let reference = repo_fixture("project/reference.excalidraw");
    let py_cache = "/tmp/opencode/saber-cli-fixture-cache/python";
    let (code, stdout, stderr) = run_saber_env(
        &[
            "run",
            reference.to_str().unwrap(),
            "--root",
            repo_fixture("project").to_str().unwrap(),
            "--json",
            "--trace-jsonl",
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 0, "{stderr}{stdout}");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["exitCode"], 0);
    assert_eq!(payload["outputs"], json!({}));
    assert_eq!(payload["stdout"], "42\n");
    assert_eq!(payload["stderr"], "");
    assert_eq!(payload["error"], Value::Null);
    assert_eq!(payload["warnings"], json!([]));
    let names: Vec<&str> = payload["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| record["nodeName"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["source", "increment", "print"]);
    let trace: Vec<Value> = stderr
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(trace.first().unwrap()["kind"], "run_started");
    assert_eq!(trace.last().unwrap()["kind"], "run_finished");
    let kinds: Vec<&str> = trace
        .iter()
        .map(|event| event["kind"].as_str().unwrap())
        .collect();
    for expected in ["edge_fired", "node_started", "data_delivered", "node_finished"] {
        assert!(kinds.contains(&expected), "{expected} missing from {kinds:?}");
    }
}

#[test]
fn run_variables_and_signals_fixtures() {
    let py_cache = "/tmp/opencode/saber-cli-fixture-cache/python";
    let variables = repo_fixture("variables/flow.excalidraw");
    let (code, stdout, stderr) = run_saber_env(
        &[
            "run",
            variables.to_str().unwrap(),
            "--root",
            repo_fixture("variables").to_str().unwrap(),
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(serde_json::from_str::<Value>(&stdout).unwrap(), json!({"result": 41}));
    assert_eq!(stderr, "");

    let signals = repo_fixture("signals/flow.excalidraw");
    let (code, stdout, stderr) = run_saber_env(
        &[
            "run",
            signals.to_str().unwrap(),
            "--root",
            repo_fixture("signals").to_str().unwrap(),
            "--input",
            "x=7",
            "--json",
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 0, "{stderr}{stdout}");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], true);
    let names: Vec<&str> = payload["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| record["nodeName"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"emit"));
    assert!(names.contains(&"listen"));
    assert!(names.contains(&"observe"));
}

#[test]
fn run_reports_input_runtime_and_preflight_errors() {
    let py_cache = "/tmp/opencode/saber-cli-fixture-cache/python";
    let variables = repo_fixture("variables/flow.excalidraw");
    let root = repo_fixture("variables");
    let (code, stdout, stderr) = run_saber_env(
        &[
            "run",
            variables.to_str().unwrap(),
            "--root",
            root.to_str().unwrap(),
            "--input",
            "unknown=1",
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert!(stderr.contains("unknown graph input"), "{stderr}");

    let tmp = TempDir::new();
    tmp.write("code.py", "def boom():\n    raise ValueError('kaput')\n");
    tmp.write_json(
        ".saber",
        &json!({"nodes": {"boom": {
            "language": "python", "languageVersion": "3.14", "script": "code.py",
            "exec": {"in": 1, "out": 1}, "inputs": [], "outputs": []
        }}}),
    );
    let graph = tmp.write_json(
        "flow.excalidraw",
        &build_excalidraw(
            vec![
                BNode {
                    id: "start",
                    title: "start",
                    x: 0.0,
                    pins: vec![("s-exec", "diamond", "output", None)],
                },
                BNode {
                    id: "boom",
                    title: "boom",
                    x: 300.0,
                    pins: vec![
                        ("b-in", "diamond", "input", None),
                        ("b-out", "diamond", "output", None),
                    ],
                },
            ],
            vec![("s-exec", "b-in")],
        ),
    );
    let (code, stdout, stderr) = run_saber_env(
        &[
            "run",
            graph.to_str().unwrap(),
            "--root",
            tmp.path().to_str().unwrap(),
            "--json",
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 2, "{stderr}{stdout}");
    assert_eq!(stderr, "");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], false);
    assert_eq!(payload["phase"], "runtime");
    assert_eq!(payload["error"]["nodeName"], "boom");
    assert_eq!(payload["error"]["type"], "ValueError");
    assert!(payload["error"]["traceback"]
        .as_str()
        .unwrap()
        .contains("kaput"));

    // Syntax error compiles during preflight and exits 1.
    tmp.write("bad.py", "def broken(:\n    pass\n");
    tmp.write_json(
        ".saber",
        &json!({"nodes": {"broken": {
            "language": "python", "languageVersion": "3.14", "script": "bad.py",
            "exec": {"in": 1, "out": 1}, "inputs": [], "outputs": []
        }}}),
    );
    tmp.write_json(
        "bad.excalidraw",
        &build_excalidraw(
            vec![
                BNode {
                    id: "start",
                    title: "start",
                    x: 0.0,
                    pins: vec![("s-exec", "diamond", "output", None)],
                },
                BNode {
                    id: "broken",
                    title: "broken",
                    x: 300.0,
                    pins: vec![
                        ("b-in", "diamond", "input", None),
                        ("b-out", "diamond", "output", None),
                    ],
                },
            ],
            vec![("s-exec", "b-in")],
        ),
    );
    let (code, stdout, stderr) = run_saber_env(
        &[
            "run",
            tmp.path().join("bad.excalidraw").to_str().unwrap(),
            "--root",
            tmp.path().to_str().unwrap(),
            "--preflight",
            "--json",
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 1, "{stderr}{stdout}");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], false);
    assert_eq!(payload["phase"], "compile");
    assert!(
        payload["message"]
            .as_str()
            .unwrap_or("")
            .contains("Python syntax error"),
        "{}",
        payload
    );
}

#[test]
fn run_rust_node_through_runtime() {
    let tmp = TempDir::new();
    tmp.write(
        "lib.rs",
        "pub fn add(x: i64, y: i64) -> i64 { x + y }\n",
    );
    tmp.write_json(
        ".saber",
        &json!({"nodes": {"add": {
            "language": "rust", "languageVersion": "1.99", "script": "lib.rs",
            "exec": {"in": 0, "out": 0},
            "inputs": [{"name": "x", "type": "int"}, {"name": "y", "type": "int"}],
            "outputs": [{"name": "sum", "type": "int"}]
        }}}),
    );
    let graph = tmp.write_json(
        "flow.excalidraw",
        &build_excalidraw(
            vec![
                BNode {
                    id: "start",
                    title: "start",
                    x: 0.0,
                    pins: vec![
                        ("s-exec", "diamond", "output", None),
                        ("s-x", "ellipse", "output", Some("x: int")),
                        ("s-y", "ellipse", "output", Some("y: int")),
                    ],
                },
                BNode {
                    id: "add",
                    title: "add",
                    x: 300.0,
                    pins: vec![
                        ("a-x", "ellipse", "input", Some("x")),
                        ("a-y", "ellipse", "input", Some("y")),
                        ("a-sum", "ellipse", "output", Some("sum")),
                    ],
                },
                BNode {
                    id: "ret",
                    title: "return",
                    x: 600.0,
                    pins: vec![
                        ("r-exec", "diamond", "input", None),
                        ("r-sum", "ellipse", "input", Some("sum: int")),
                    ],
                },
            ],
            vec![
                ("s-exec", "r-exec"),
                ("s-x", "a-x"),
                ("s-y", "a-y"),
                ("a-sum", "r-sum"),
            ],
        ),
    );
    let rust_cache = tmp.path().join("rust-cache");
    let (code, stdout, stderr) = run_saber_env(
        &[
            "run",
            graph.to_str().unwrap(),
            "--root",
            tmp.path().to_str().unwrap(),
            "--input",
            "x=2",
            "--input",
            "y=3",
            "--json",
        ],
        &[("SABER_RUST_CACHE", rust_cache.to_str().unwrap())],
    );
    assert_eq!(code, 0, "{stderr}{stdout}");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["outputs"], json!({"sum": 5}));
    assert_eq!(payload["records"][0]["nodeName"], "add");
}

fn write_node_test_project(tmp: &TempDir) {
    tmp.write(
        "code.py",
        "def add(x: int, y: int) -> int:\n    return x + y\n\n\
         def fail_on_zero(x: int) -> int:\n    if x == 0:\n        raise ZeroDivisionError('zero not allowed')\n    return 10 // x\n\n\
         def slow() -> int:\n    import time\n    time.sleep(5)\n    return 1\n",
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
            "fail_on_zero": {
                "language": "python", "languageVersion": "3.14", "script": "code.py",
                "exec": {"in": 1, "out": 1},
                "inputs": [{"name": "x", "type": "int"}],
                "outputs": [{"name": "result", "type": "int"}],
                "error": {"name": "error", "type": "string"}
            },
            "slow": {
                "language": "python", "languageVersion": "3.14", "script": "code.py",
                "exec": {"in": 0, "out": 0}, "inputs": [],
                "outputs": [{"name": "result", "type": "int"}]
            },
            "identity": {
                "kind": "graph", "graph": "identity.excalidraw",
                "exec": {"in": 0, "out": 0},
                "inputs": [{"name": "value", "type": "any"}],
                "outputs": [{"name": "out", "type": "any"}]
            }
        }}),
    );
    tmp.write_json(
        "identity.excalidraw",
        &build_excalidraw(
            vec![
                BNode {
                    id: "start", title: "start", x: 0.0,
                    pins: vec![
                        ("se", "diamond", "output", None),
                        ("sv", "ellipse", "output", Some("value: any")),
                    ],
                },
                BNode {
                    id: "ret", title: "return", x: 300.0,
                    pins: vec![
                        ("re", "diamond", "input", None),
                        ("ro", "ellipse", "input", Some("out: any")),
                    ],
                },
            ],
            vec![("se", "re"), ("sv", "ro")],
        ),
    );
    tmp.write_json(
        ".tests",
        &json!({"nodes": {
            "add": [
                {"name": "adds ints", "inputs": {"x": 2, "y": 3}, "outputs": {"sum": 5}},
                {
                    "name": "rejects bool",
                    "inputs": {"x": true, "y": 1},
                    "raises": {"type": "TypeError", "messageContains": "expects int"}
                }
            ],
            "fail_on_zero": [
                {"name": "divides", "inputs": {"x": 2}, "outputs": {"result": 5}},
                {
                    "name": "raises on zero",
                    "inputs": {"x": 0},
                    "raises": {"type": "ZeroDivisionError", "messageContains": "zero not allowed"}
                }
            ],
            "slow": [
                {"name": "hangs", "inputs": {}, "outputs": {"result": 1}}
            ],
            "identity": [
                {
                    "name": "passes value through",
                    "inputs": {"value": {"a": [1, 2]}},
                    "outputs": {"out": {"a": [1, 2]}}
                }
            ]
        }}),
    );
}

#[test]
fn test_command_json_human_and_filters() {
    let tmp = TempDir::new();
    write_node_test_project(&tmp);
    let py_cache = "/tmp/opencode/saber-cli-phase5-cache/python";
    let root = tmp.path().to_str().unwrap();
    let (code, stdout, stderr) = run_saber_env(
        &["test", "--root", root, "--json"],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 0, "{stderr}{stdout}");
    assert_eq!(stderr, "");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["ok"], true);
    assert_eq!(report["errors"], json!([]));
    let nodes = report["nodes"].as_array().unwrap();
    let names: Vec<&str> = nodes
        .iter()
        .map(|suite| suite["node"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["add", "fail_on_zero", "identity", "slow"]);
    for suite in nodes {
        assert_eq!(suite["status"], "passed", "{suite}");
        let expected_cases = if suite["node"] == "add" || suite["node"] == "fail_on_zero" {
            2
        } else {
            1
        };
        assert_eq!(suite["cases"].as_array().unwrap().len(), expected_cases);
        assert!(suite["stdout"].is_string());
        assert!(suite["stderr"].is_string());
    }

    let (code, stdout, stderr) = run_saber_env(
        &[
            "test", "--root", root, "--node", "add", "--node", "identity", "--json",
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 0, "{stderr}{stdout}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    let names: Vec<&str> = report["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|suite| suite["node"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["add", "identity"]);

    let (code, stdout, stderr) = run_saber_env(
        &["test", "--root", root, "--node", "add", "--node", "fail_on_zero"],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 0, "{stderr}{stdout}");
    assert!(stdout.contains("PASS add"));
    assert!(stdout.contains("PASS fail_on_zero"));
    assert!(stdout.contains("Tests passed."));

    let (code, _, stderr) = run_saber_env(
        &["test", "--root", root, "--node", "missing", "--json"],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 1);
    assert_eq!(stderr, "");
}

#[test]
fn test_command_failure_diff_and_discovery_errors() {
    let tmp = TempDir::new();
    write_node_test_project(&tmp);
    let py_cache = "/tmp/opencode/saber-cli-phase5-cache/python";
    let tests_path = tmp.path().join(".tests");
    let mut data: Value =
        serde_json::from_str(&fs::read_to_string(&tests_path).unwrap()).unwrap();
    data["nodes"]["add"][0]["outputs"]["sum"] = json!(99);
    tmp.write_json(".tests", &data);
    let root = tmp.path().to_str().unwrap();
    let (code, stdout, stderr) = run_saber_env(
        &[
            "test", "--root", root, "--node", "add", "--json",
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 1, "{stderr}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["ok"], false);
    let suite = &report["nodes"][0];
    assert_eq!(suite["status"], "failed");
    let case = &suite["cases"][0];
    assert_eq!(case["status"], "failed");
    assert_eq!(case["expected"], json!({"sum": 99}));
    assert_eq!(case["actual"], json!({"sum": 5}));
    assert!(case["message"].as_str().unwrap().contains("mismatch"));

    let (code, stdout, stderr) = run_saber_env(
        &[
            "test", "--root", root, "--node", "add", "--node", "fail_on_zero",
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 1, "{stderr}{stdout}");
    assert!(stdout.contains("FAIL add"));
    assert!(stdout.contains("Tests failed."));

    // Malformed test pins become discovery errors in JSON.
    let mut data: Value =
        serde_json::from_str(&fs::read_to_string(&tests_path).unwrap()).unwrap();
    data["nodes"]["add"][0]["inputs"]["z"] = json!(1);
    tmp.write_json(".tests", &data);
    let (code, stdout, _) = run_saber_env(
        &["test", "--root", root, "--json"],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 1);
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert!(report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .any(|error| error.as_str().unwrap().contains("unknown input")));

    // Invalid timeout is a usage error.
    let (code, _, stderr) = run_saber_env(
        &["test", "--root", root, "--timeout", "0"],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 1);
    assert!(stderr.contains("--timeout must be positive"), "{stderr}");

    // Empty project reports no tests and succeeds in human mode.
    let empty = TempDir::new();
    let (code, stdout, _) = run_saber_env(
        &["test", "--root", empty.path().to_str().unwrap()],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 0);
    assert!(stdout.contains("No node tests found."));
    assert!(stdout.contains("Tests passed."));
}

#[test]
fn test_command_enforces_per_suite_timeout_in_isolation() {
    let tmp = TempDir::new();
    write_node_test_project(&tmp);
    let py_cache = "/tmp/opencode/saber-cli-phase5-cache/python";
    let root = tmp.path().to_str().unwrap();
    let (code, stdout, stderr) = run_saber_env(
        &[
            "test", "--root", root, "--node", "slow", "--timeout", "0.2", "--json",
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 1, "{stderr}{stdout}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["ok"], false);
    let suite = &report["nodes"][0];
    assert_eq!(suite["status"], "failed");
    assert_eq!(suite["cases"], json!([]));
    assert_eq!(suite["message"], "test suite timed out after 0.2s");
    assert!(suite["stdout"].is_string());
    assert!(suite["stderr"].is_string());
}
