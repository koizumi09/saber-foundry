use super::*;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
static CACHE_INIT: Once = Once::new();

pub(crate) fn init_test_cache() {
    CACHE_INIT.call_once(|| {
        let base = PathBuf::from("/tmp/opencode")
            .join(format!("saber-runtime-test-cache-{}", std::process::id()));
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
            "saber-runtime-test-{}-{}",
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
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub(crate) fn pin(name: &str, type_name: &str) -> PinSpec {
    PinSpec::new(name, type_name)
}

pub(crate) fn script_spec(
    dir: &Path,
    name: &str,
    language: &str,
    script: &Path,
    files: Vec<PathBuf>,
    inputs: Vec<PinSpec>,
    outputs: Vec<PinSpec>,
) -> NodeSpec {
    NodeSpec {
        name: name.to_string(),
        display_name: None,
        function_name: name.to_string().clone(),
        language: Some(language.to_string()),
        language_version: Some(if language == "python" {
            "3.14".to_string()
        } else {
            "1.99".to_string()
        }),
        script: Some(script.to_path_buf()),
        exec: ExecSpec {
            inputs: 0,
            outputs: 0,
        },
        inputs,
        outputs,
        error: None,
        kind: NodeKind::Script,
        graph: None,
        files,
        catalog_dir: Some(dir.to_path_buf()),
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

pub(crate) fn python_node(
    dir: &Path,
    name: &str,
    source: &str,
    inputs: Vec<PinSpec>,
    outputs: Vec<PinSpec>,
) -> NodeSpec {
    let script = dir.join(format!("{name}.py"));
    fs::write(&script, source).unwrap();
    script_spec(dir, name, "python", &script, Vec::new(), inputs, outputs)
}

pub(crate) fn rust_node(
    dir: &Path,
    name: &str,
    source: &str,
    inputs: Vec<PinSpec>,
    outputs: Vec<PinSpec>,
) -> NodeSpec {
    let script = dir.join(format!("{name}.rs"));
    fs::write(&script, source).unwrap();
    script_spec(dir, name, "rust", &script, Vec::new(), inputs, outputs)
}

pub(crate) fn invoke(
    pool: &mut WorkerPool,
    spec: &NodeSpec,
    inputs: &[CanonicalValue],
) -> Result<Vec<CanonicalValue>, NodeRuntimeError> {
    pool.invoke_script_node(spec, inputs, &InvocationOptions::default())
}
