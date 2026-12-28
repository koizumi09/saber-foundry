use super::*;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
static CACHE_INIT: Once = Once::new();

pub(crate) fn init_test_cache() {
    CACHE_INIT.call_once(|| {
        let base = PathBuf::from("/tmp/opencode").join(format!(
            "saber-runtime-phase4-cache-{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&base);
        std::env::set_var("SABER_RUST_CACHE", base.join("rust"));
        std::env::set_var("SABER_PYTHON_CACHE", base.join("python"));
    });
}

pub(crate) struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub(crate) fn new() -> Self {
        let path = PathBuf::from("/tmp/opencode").join(format!(
            "saber-runtime-phase4-{}-{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub(crate) fn python_spec(
    root: &Path,
    name: &str,
    source: &str,
    inputs: Vec<PinSpec>,
    outputs: Vec<PinSpec>,
    exec_in: usize,
    exec_out: usize,
) -> NodeSpec {
    let script = root.join(format!("{name}.py"));
    fs::write(&script, source).unwrap();
    NodeSpec {
        name: name.to_string(),
        language: Some("python".to_string()),
        language_version: Some("3.14".to_string()),
        script: Some(script),
        exec: ExecSpec {
            inputs: exec_in,
            outputs: exec_out,
        },
        inputs,
        outputs,
        error: None,
        kind: NodeKind::Script,
        graph: None,
        files: Vec::new(),
        catalog_dir: Some(root.to_path_buf()),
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

pub(crate) fn persistent_spec(mut spec: NodeSpec) -> NodeSpec {
    spec.invocation = saber_compiler::catalog::Invocation::Persistent;
    spec
}

pub(crate) fn exec_binding(pin_id: &str, ordinal: usize, is_error: bool) -> ExecPinBinding {
    ExecPinBinding {
        pin_id: pin_id.to_string(),
        ordinal,
        is_error,
    }
}

pub(crate) fn data_binding(pin_id: &str, name: &str, ordinal: usize, type_name: &str) -> DataPinBinding {
    DataPinBinding {
        pin_id: pin_id.to_string(),
        name: name.to_string(),
        ordinal,
        type_name: type_name.to_string(),
        is_error: false,
        has_default: false,
        default: None,
        is_callable_ref: type_name == "callable" && name == "callable_ref",
    value_class: None,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn bnode(
    id: &str,
    name: &str,
    definition: Option<NodeSpec>,
    exec_in: Vec<ExecPinBinding>,
    exec_out: Vec<ExecPinBinding>,
    data_in: Vec<DataPinBinding>,
    data_out: Vec<DataPinBinding>,
    is_start: bool,
) -> BoundNode {
    BoundNode {
        id: id.to_string(),
        name: name.to_string(),
        is_start,
        definition,
        direction: Direction::LeftToRight,
        exec_inputs: exec_in,
        exec_outputs: exec_out,
        data_inputs: data_in,
        data_outputs: data_out,
        subgraph: None,
        literal_value: None,
        event_name: None,
        event_mode: None,
        event_listeners: Vec::new(),
        signal_id: None,
        signal_key: None,
        signal_unresolved: false,
        variable_name: None,
        expose_reference: false,
        callable_frozen: true,
    intrinsic: None,
    effects: Vec::new(),
    invocation: saber_compiler::catalog::Invocation::Stateless,
    type_params: Vec::new(),
    type_args: std::collections::BTreeMap::new(),
    }
}

pub(crate) fn bwire(
    id: &str,
    kind: PinKind,
    source: &str,
    source_port: usize,
    target: &str,
    target_port: usize,
) -> BoundWire {
    BoundWire {
        id: id.to_string(),
        kind,
        source_node_id: source.to_string(),
        source_pin_id: format!("{source}-{source_port}"),
        source_port,
        target_node_id: target.to_string(),
        target_pin_id: format!("{target}-{target_port}"),
        target_port,
        data_type: if kind == PinKind::Data {
            Some("Value".to_string())
        } else {
            None
        },
    }
}

pub(crate) fn input_graph(mut nodes: Vec<BoundNode>, wires: Vec<BoundWire>) -> BoundGraph {
    // Fill in variable names for var/var_set nodes from caller-created config.
    for node in &mut nodes {
        let _ = node;
    }
    BoundGraph {
        nodes,
        wires,
        variables: Vec::new(),
        local_signals: Vec::new(),
    }
}

pub(crate) fn run_ok(graph: &BoundGraph, inputs: &[CanonicalValue]) -> saber_runtime::RunResult {
    run_graph(graph, inputs, RunOptions::new()).unwrap()
}

pub(crate) struct BNodeBuilder {
    node: BoundNode,
    next_exec_in: usize,
    next_exec_out: usize,
    next_data_in: usize,
    next_data_out: usize,
}

impl BNodeBuilder {
    pub(crate) fn new(id: &str, name: &str, is_start: bool) -> Self {
        Self {
            node: bnode(
                id,
                name,
                None,
                vec![],
                vec![],
                vec![],
                vec![],
                is_start,
            ),
            next_exec_in: 0,
            next_exec_out: 0,
            next_data_in: 0,
            next_data_out: 0,
        }
    }

    pub(crate) fn definition(mut self, spec: NodeSpec) -> Self {
        self.node.definition = Some(spec);
        self
    }

    pub(crate) fn exec_in(mut self, ordinal: usize) -> Self {
        self.node.exec_inputs.push(exec_binding(
            &format!("{}-in-{ordinal}", self.node.id),
            ordinal,
            false,
        ));
        self.next_exec_in = ordinal + 1;
        self
    }

    pub(crate) fn exec_out(mut self, ordinal: usize) -> Self {
        self.node.exec_outputs.push(exec_binding(
            &format!("{}-out-{ordinal}", self.node.id),
            ordinal,
            false,
        ));
        self.next_exec_out = ordinal + 1;
        self
    }

    pub(crate) fn exec_out_error(mut self, ordinal: usize) -> Self {
        self.node.exec_outputs.push(exec_binding(
            &format!("{}-err-{ordinal}", self.node.id),
            ordinal,
            true,
        ));
        self.next_exec_out = ordinal + 1;
        self
    }

    pub(crate) fn data_in(mut self, name: &str, type_name: &str) -> Self {
        let ordinal = self.next_data_in;
        self.node.data_inputs.push(data_binding(
            &format!("{}-{name}-in", self.node.id),
            name,
            ordinal,
            type_name,
        ));
        self.next_data_in += 1;
        self
    }

    pub(crate) fn data_out(mut self, name: &str, type_name: &str) -> Self {
        let ordinal = self.next_data_out;
        self.node.data_outputs.push(data_binding(
            &format!("{}-{name}-out", self.node.id),
            name,
            ordinal,
            type_name,
        ));
        self.next_data_out += 1;
        self
    }

    pub(crate) fn build(self) -> BoundNode {
        self.node
    }
}
