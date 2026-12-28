use super::*;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub(crate) struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub(crate) fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "saber-cli-test-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn write(&self, relative: &str, content: &str) -> PathBuf {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, content).unwrap();
        path
    }

    pub(crate) fn write_json(&self, relative: &str, value: &Value) -> PathBuf {
        self.write(relative, &serde_json::to_string_pretty(value).unwrap())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub(crate) fn repo_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
        .join("tests/fixtures")
        .join(name)
}

pub(crate) fn run_saber(args: &[&str]) -> (i32, String, String) {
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

pub(crate) struct BNode {
    pub(crate) id: &'static str,
    pub(crate) title: &'static str,
    pub(crate) x: f64,
    pub(crate) pins: Vec<(
        &'static str,
        &'static str,
        &'static str,
        Option<&'static str>,
    )>,
}

pub(crate) fn build_excalidraw(nodes: Vec<BNode>, wires: Vec<(&str, &str)>) -> Value {
    let mut elements: Vec<Value> = Vec::new();
    let mut pin_nodes: std::collections::HashMap<&str, (&str, f64, f64, bool)> =
        std::collections::HashMap::new();
    for node in nodes {
        let inputs: Vec<_> = node.pins.iter().filter(|pin| pin.2 == "input").collect();
        let outputs: Vec<_> = node.pins.iter().filter(|pin| pin.2 == "output").collect();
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
                        Some(
                            exec_inputs
                                .iter()
                                .position(|p| p.0 == pin.0)
                                .unwrap()
                                .to_string(),
                        )
                    } else if pin.2 == "output" && exec_outputs.len() > 1 {
                        Some(
                            exec_outputs
                                .iter()
                                .position(|p| p.0 == pin.0)
                                .unwrap()
                                .to_string(),
                        )
                    } else {
                        None
                    }
                } else {
                    pin.3.map(str::to_string)
                };
                let Some(label_text) = label_text else {
                    continue;
                };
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
            if s_input {
                s_x + 16.0
            } else {
                s_x + 280.0 - 16.0
            },
            s_row,
        );
        let end = (
            if t_input {
                t_x + 16.0
            } else {
                t_x + 280.0 - 16.0
            },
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

pub(crate) fn run_saber_env(args: &[&str], envs: &[(&str, &str)]) -> (i32, String, String) {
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

pub(crate) fn write_node_test_project(tmp: &TempDir) {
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
                "error": {"name": "error", "type": "Error"}
            },
            "slow": {
                "language": "python", "languageVersion": "3.14", "script": "code.py",
                "exec": {"in": 0, "out": 0}, "inputs": [],
                "outputs": [{"name": "result", "type": "int"}]
            },
            "identity": {
                "kind": "graph", "graph": "identity.excalidraw",
                "exec": {"in": 0, "out": 0},
                "inputs": [{"name": "value", "type": "Value"}],
                "outputs": [{"name": "out", "type": "Value"}]
            }
        }}),
    );
    tmp.write_json(
        "identity.excalidraw",
        &build_excalidraw(
            vec![
                BNode {
                    id: "start",
                    title: "start",
                    x: 0.0,
                    pins: vec![
                        ("se", "diamond", "output", None),
                        ("sv", "ellipse", "output", Some("value: Value")),
                    ],
                },
                BNode {
                    id: "ret",
                    title: "return",
                    x: 300.0,
                    pins: vec![
                        ("re", "diamond", "input", None),
                        ("ro", "ellipse", "input", Some("out: Value")),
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
