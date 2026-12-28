use super::*;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
static CACHE_INIT: Once = Once::new();

pub(crate) fn init_cache() {
    CACHE_INIT.call_once(|| {
        let base = PathBuf::from("/tmp/opencode")
            .join(format!("saber-runtime-phase5-cache-{}", std::process::id()));
        let _ = fs::create_dir_all(&base);
        std::env::set_var("SABER_PYTHON_CACHE", base.join("python"));
        std::env::set_var("SABER_RUST_CACHE", base.join("rust"));
    });
}

pub(crate) struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub(crate) fn new() -> Self {
        let path = PathBuf::from("/tmp/opencode").join(format!(
            "saber-runtime-phase5-{}-{}",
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

pub(crate) fn build_identity_excalidraw() -> Value {
    let mut elements = Vec::new();
    let mut pins: BTreeMap<&str, (f64, f64, bool)> = BTreeMap::new();
    let nodes = [
        (
            "start",
            "start",
            0.0,
            vec![
                ("se", "diamond", "output", None::<&str>),
                ("sv", "ellipse", "output", Some("value: Value")),
            ],
        ),
        (
            "ret",
            "return",
            400.0,
            vec![
                ("re", "diamond", "input", None),
                ("ro", "ellipse", "input", Some("out: Value")),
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
            let center_x = if side == "input" {
                x + 16.0
            } else {
                x + width - 16.0
            };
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

pub(crate) fn write_basic_project(tmp: &TempDir) {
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
                "error": {"name": "error", "type": "Error"}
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
