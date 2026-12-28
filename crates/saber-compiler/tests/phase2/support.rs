use super::*;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub(crate) struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub(crate) fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "saber-rust-test-{}-{}",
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

pub(crate) fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

pub(crate) fn fixture(name: &str) -> PathBuf {
    repo_root().join("tests/fixtures").join(name)
}

pub(crate) fn reference_raw() -> Value {
    serde_json::from_str(&fs::read_to_string(fixture("project/reference.excalidraw")).unwrap())
        .unwrap()
}

pub(crate) fn extract_raw(raw: &Value) -> saber_compiler::extract::GraphExtraction {
    extract_graph(&parse_scene(raw).unwrap())
}

pub(crate) fn codes(extraction: &saber_compiler::extract::GraphExtraction) -> Vec<&str> {
    extraction
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect()
}

pub(crate) fn raw_element_mut<'a>(raw: &'a mut Value, id: &str) -> &'a mut Value {
    raw["elements"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|element| element["id"] == id)
        .unwrap()
}

pub(crate) fn spec(
    name: &str,
    inputs: Vec<PinSpec>,
    outputs: Vec<PinSpec>,
    exec_in: usize,
    exec_out: usize,
    error: Option<PinSpec>,
) -> NodeSpec {
    NodeSpec {
        name: name.to_string(),
        display_name: None,
        function_name: name.to_string().clone(),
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
        abstract_node: false,
        comment: None,
        intrinsic: None,
        type_params: Vec::new(),
        effects: Vec::new(),
        invocation: saber_compiler::catalog::Invocation::Stateless,
        type_constraints: Default::default(),
        types: saber_compiler::catalog::NominalRegistry::new(),
    }
}

pub(crate) fn node_graph(title: &str, pins: Vec<Value>) -> Value {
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

pub(crate) fn pin(id: &str, kind: &str, side: &str, label: Option<&str>) -> Value {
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

pub(crate) fn spatial_from_nodes(nodes: Vec<Value>) -> saber_compiler::extract::SpatialGraph {
    serde_json::from_value(json!({
        "nodes": nodes,
        "wires": []
    }))
    .unwrap()
}

pub(crate) fn start_node() -> Value {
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
