//! Embedded Python worker materialization and language worker discovery.

use std::collections::HashMap;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use sha2::{Digest, Sha256};

use crate::error::NodeRuntimeError;

const PYTHON_WIRE_SOURCE: &str = include_str!("python/saber_wire.py");
const PYTHON_WORKER_SOURCE: &str = include_str!("python/worker.py");

static WRITE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WorkerCommand {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub label: String,
}

impl WorkerCommand {
    pub fn new(program: impl Into<OsString>) -> Self {
        let program = program.into();
        let label = Path::new(&program)
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| program.to_string_lossy().to_string());
        Self {
            program,
            args: Vec::new(),
            label,
        }
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn display_command(&self) -> String {
        let mut parts = vec![self.program.to_string_lossy().to_string()];
        parts.extend(
            self.args
                .iter()
                .map(|arg| arg.to_string_lossy().to_string()),
        );
        parts.join(" ")
    }
}

fn hex_digest(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn write_if_changed(path: &Path, content: &str) -> Result<(), NodeRuntimeError> {
    if let Ok(existing) = fs::read_to_string(path) {
        if existing == content {
            return Ok(());
        }
    }
    let temp = path.with_extension(format!(
        "tmp{}_{}",
        std::process::id(),
        WRITE_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&temp, content).map_err(|error| {
        NodeRuntimeError::setup(
            format!(
                "cannot materialize Python worker file '{}': {error}",
                temp.display()
            ),
            None,
            Some("python".to_string()),
        )
    })?;
    fs::rename(&temp, path).map_err(|error| {
        let _ = fs::remove_file(&temp);
        NodeRuntimeError::setup(
            format!(
                "cannot materialize Python worker file '{}': {error}",
                path.display()
            ),
            None,
            Some("python".to_string()),
        )
    })
}

static MATERIALIZED_WORKERS: OnceLock<Mutex<HashMap<PathBuf, PathBuf>>> = OnceLock::new();

/// Materialize the embedded standalone Python worker into a content-hashed
/// cache directory and return the path to `worker.py`. The result is cached
/// per cache base directory for the lifetime of the process so repeated node
/// invocations do not re-hash and re-read the embedded sources.
pub fn materialize_python_worker() -> Result<PathBuf, NodeRuntimeError> {
    let base = env::var_os("SABER_PYTHON_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| env::temp_dir().join("saber-foundry-python-worker"));
    let cache = MATERIALIZED_WORKERS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(cache) = cache.lock() {
        if let Some(path) = cache.get(&base) {
            if path.is_file() {
                return Ok(path.clone());
            }
        }
    }
    let mut hasher = Sha256::new();
    hasher.update(PYTHON_WIRE_SOURCE.as_bytes());
    hasher.update([0u8]);
    hasher.update(PYTHON_WORKER_SOURCE.as_bytes());
    let digest = hex_digest(&hasher.finalize());
    let directory = base.join(&digest[..16.min(digest.len())]);
    fs::create_dir_all(&directory).map_err(|error| {
        NodeRuntimeError::setup(
            format!(
                "cannot create Python worker cache directory '{}': {error}",
                directory.display()
            ),
            None,
            Some("python".to_string()),
        )
    })?;
    write_if_changed(&directory.join("saber_wire.py"), PYTHON_WIRE_SOURCE)?;
    let worker_path = directory.join("worker.py");
    write_if_changed(&worker_path, PYTHON_WORKER_SOURCE)?;
    if let Ok(mut cache) = cache.lock() {
        cache.insert(base, worker_path.clone());
    }
    Ok(worker_path)
}

pub fn python_worker_command() -> Result<WorkerCommand, NodeRuntimeError> {
    let python = env::var("SABER_PYTHON").unwrap_or_else(|_| "python3".to_string());
    let worker = materialize_python_worker()?;
    Ok(WorkerCommand::new(python).arg(worker).with_label("python"))
}

impl WorkerCommand {
    fn with_label(mut self, label: &str) -> Self {
        self.label = label.to_string();
        self
    }
}

pub fn external_worker_command(language: &str) -> Result<WorkerCommand, NodeRuntimeError> {
    let env_key: String = format!(
        "SABER_WORKER_{}",
        language
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() {
                    ch.to_ascii_uppercase()
                } else {
                    '_'
                }
            })
            .collect::<String>()
    );
    let program = env::var_os(&env_key)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| OsString::from(format!("saber-worker-{language}")));
    Ok(WorkerCommand::new(program).with_label(language))
}

pub fn language_worker_command(language: &str) -> Result<WorkerCommand, NodeRuntimeError> {
    match language {
        "python" => python_worker_command(),
        "rust" => Err(NodeRuntimeError::setup(
            "Rust nodes use the host-compiled worker backend, not a discovered language worker"
                .to_string(),
            None,
            Some("rust".to_string()),
        )),
        other => external_worker_command(other),
    }
}
