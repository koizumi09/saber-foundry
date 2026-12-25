use serde::Serialize;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const DEFAULT_RUN_TIMEOUT_SECS: u64 = 30;

const SKIP_DIRS: &[&str] = &[
    ".git",
    ".obsidian",
    ".venv",
    "venv",
    "__pycache__",
    "node_modules",
];

const PYTHON_NODE_DOCSTRING: &str = r#"
import ast
import sys

path, function_name = sys.argv[1], sys.argv[2]
try:
    source = open(path, encoding="utf-8").read()
    tree = ast.parse(source, filename=path)
except Exception:
    raise SystemExit(0)
for node in tree.body:
    if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and node.name == function_name:
        doc = ast.get_docstring(node)
        if doc:
            sys.stdout.write(doc)
        break
"#;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub relative_path: String,
    pub name: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFiles {
    pub root: String,
    pub entries: Vec<FileEntry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptCheckResult {
    pub ok: bool,
    pub available: bool,
    pub message: Option<String>,
    pub interpreter: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunGraphResult {
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub report: Option<serde_json::Value>,
    pub timed_out: bool,
    pub duration_ms: u64,
    pub interpreter: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckGraphResult {
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub report: Option<serde_json::Value>,
    pub timed_out: bool,
    pub duration_ms: u64,
    pub interpreter: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestRunResult {
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub report: Option<serde_json::Value>,
    pub timed_out: bool,
    pub duration_ms: u64,
    pub interpreter: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackendStatus {
    pub ok: bool,
    pub python_version: Option<String>,
    pub interpreter: Option<String>,
    pub backend_path: Option<String>,
    pub message: Option<String>,
}

struct CapturedProcess {
    status: ExitStatus,
    stdout: String,
    stderr: String,
    timed_out: bool,
    duration_ms: u64,
}

pub fn canonicalize_workspace(root: &str) -> Result<String, String> {
    let path = fs::canonicalize(root)
        .map_err(|error| format!("cannot open project '{root}': {error}"))?;
    if !path.is_dir() {
        return Err(format!("project path is not a directory: {}", path.display()));
    }
    Ok(path.to_string_lossy().to_string())
}

pub fn scan_workspace(root: &str) -> Result<WorkspaceFiles, String> {
    let root_path = fs::canonicalize(root)
        .map_err(|error| format!("cannot open project '{root}': {error}"))?;
    if !root_path.is_dir() {
        return Err(format!("project path is not a directory: {}", root_path.display()));
    }
    let mut entries = Vec::new();
    walk(&root_path, &root_path, &mut entries)?;
    entries.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(WorkspaceFiles {
        root: root_path.to_string_lossy().to_string(),
        entries,
    })
}

fn walk(root: &Path, dir: &Path, entries: &mut Vec<FileEntry>) -> Result<(), String> {
    let mut children = Vec::new();
    for entry in fs::read_dir(dir).map_err(|error| format!("cannot read {}: {error}", dir.display()))? {
        children.push(entry.map_err(|error| format!("cannot read directory entry: {error}"))?);
    }
    children.sort_by_key(|entry| entry.file_name());

    for entry in children {
        let name = entry.file_name().to_string_lossy().to_string();
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?;
        if file_type.is_dir() {
            if SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            entries.push(FileEntry {
                relative_path: relative_path(root, &path)?,
                name,
                kind: "dir".to_string(),
            });
            walk(root, &path, entries)?;
        } else if file_type.is_file() {
            entries.push(FileEntry {
                relative_path: relative_path(root, &path)?,
                name,
                kind: "file".to_string(),
            });
        }
    }
    Ok(())
}

fn relative_path(root: &Path, path: &Path) -> Result<String, String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| format!("path is outside project: {}", path.display()))?;
    let parts: Vec<String> = relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy().to_string())
        .collect();
    Ok(parts.join("/"))
}

fn resolve_relative(root: &str, relative: &str) -> Result<(PathBuf, PathBuf), String> {
    let root_path = fs::canonicalize(root)
        .map_err(|error| format!("cannot open project '{root}': {error}"))?;
    if !root_path.is_dir() {
        return Err(format!("project path is not a directory: {}", root_path.display()));
    }
    let relative_path = Path::new(relative);
    if relative_path.is_absolute() {
        return Err("path must be relative to the project root".to_string());
    }
    for component in relative_path.components() {
        match component {
            Component::CurDir | Component::Normal(_) => {}
            _ => return Err("path must stay inside the project root".to_string()),
        }
    }
    let joined = root_path.join(relative_path);
    Ok((root_path, joined))
}

pub fn create_project_directory(parent: &str, name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("project folder name is required".to_string());
    }
    if trimmed == "." || trimmed == ".." || trimmed.contains('/') || trimmed.contains('\\') {
        return Err("project folder name must be a plain folder name".to_string());
    }
    if trimmed.contains('\0') {
        return Err("project folder name contains an invalid character".to_string());
    }
    let parent_path = fs::canonicalize(parent)
        .map_err(|error| format!("cannot open project location '{parent}': {error}"))?;
    if !parent_path.is_dir() {
        return Err(format!(
            "project location is not a directory: {}",
            parent_path.display()
        ));
    }
    let target = parent_path.join(trimmed);
    if target.exists() {
        return Err(format!("directory already exists: {}", target.display()));
    }
    fs::create_dir(&target)
        .map_err(|error| format!("cannot create directory {}: {error}", target.display()))?;
    let canonical = fs::canonicalize(&target)
        .map_err(|error| format!("cannot resolve {}: {error}", target.display()))?;
    Ok(canonical.to_string_lossy().to_string())
}

pub fn read_text_file(root: &str, relative: &str) -> Result<String, String> {
    let (_, path) = resolve_relative(root, relative)?;
    fs::read_to_string(&path).map_err(|error| format!("cannot read {}: {error}", path.display()))
}

pub fn write_text_file(root: &str, relative: &str, content: &str) -> Result<(), String> {
    let (root_path, path) = resolve_relative(root, relative)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    let parent = path
        .parent()
        .ok_or_else(|| "invalid destination path".to_string())?;
    let canonical_parent = fs::canonicalize(parent)
        .map_err(|error| format!("cannot resolve {}: {error}", parent.display()))?;
    if !canonical_parent.starts_with(&root_path) {
        return Err("destination must stay inside the project root".to_string());
    }
    fs::write(&path, content).map_err(|error| format!("cannot write {}: {error}", path.display()))
}

pub fn create_new_text_file(root: &str, relative: &str, content: &str) -> Result<(), String> {
    let (root_path, path) = resolve_relative(root, relative)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    let parent = path
        .parent()
        .ok_or_else(|| "invalid destination path".to_string())?;
    let canonical_parent = fs::canonicalize(parent)
        .map_err(|error| format!("cannot resolve {}: {error}", parent.display()))?;
    if !canonical_parent.starts_with(&root_path) {
        return Err("destination must stay inside the project root".to_string());
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                format!("file already exists: {}", path.display())
            } else {
                format!("cannot create {}: {error}", path.display())
            }
        })?;
    file.write_all(content.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

pub fn delete_file(root: &str, relative: &str) -> Result<(), String> {
    let (root_path, path) = resolve_relative(root, relative)?;
    if !path.exists() {
        return Err(format!("file not found: {}", path.display()));
    }
    let canonical_path = fs::canonicalize(&path)
        .map_err(|error| format!("cannot resolve {}: {error}", path.display()))?;
    if !canonical_path.starts_with(&root_path) {
        return Err("path must stay inside the project root".to_string());
    }
    if !canonical_path.is_file() {
        return Err(format!("not a file: {}", path.display()));
    }
    fs::remove_file(&canonical_path)
        .map_err(|error| format!("cannot delete {}: {error}", path.display()))
}

pub fn open_in_default_editor(root: &str, relative: &str) -> Result<(), String> {
    let (_, path) = resolve_relative(root, relative)?;
    if !path.is_file() {
        return Err(format!("file not found: {}", path.display()));
    }
    let mut command = {
        #[cfg(target_os = "macos")]
        {
            let mut command = Command::new("open");
            command.arg(&path);
            command
        }
        #[cfg(target_os = "windows")]
        {
            let mut command = Command::new("cmd");
            command.args(["/C", "start", ""]);
            command.arg(&path);
            command
        }
        #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
        {
            let mut command = Command::new("xdg-open");
            command.arg(&path);
            command
        }
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("cannot open {} in default editor: {error}", path.display()))
}

pub fn open_external_url(url: &str) -> Result<(), String> {
    let validated = crate::opencode::validate_open_url(url)?;
    let mut command = {
        #[cfg(target_os = "macos")]
        {
            let mut command = Command::new("open");
            command.arg(&validated);
            command
        }
        #[cfg(target_os = "windows")]
        {
            let mut command = Command::new("cmd");
            command.args(["/C", "start", ""]).arg(&validated);
            command
        }
        #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
        {
            let mut command = Command::new("xdg-open");
            command.arg(&validated);
            command
        }
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("cannot open URL in browser: {error}"))
}

fn python_candidates() -> Vec<String> {
    let mut candidates = Vec::new();
    if let Ok(configured) = env::var("SABER_PYTHON") {
        if !configured.trim().is_empty() {
            candidates.push(configured);
        }
    }
    candidates.push("python3".to_string());
    candidates.push("python".to_string());
    candidates
}

fn parse_python_version(output: &str) -> Option<String> {
    let version_token = output
        .split_whitespace()
        .find(|token| token.chars().next().is_some_and(|c| c.is_ascii_digit()))?;
    let mut parts = version_token.split('.');
    let major = parts.next()?;
    let minor = parts.next()?;
    Some(format!("{major}.{minor}"))
}

fn parse_rust_version(output: &str) -> Option<String> {
    let token = output
        .split_whitespace()
        .find(|token| token.chars().next().is_some_and(|c| c.is_ascii_digit()))?;
    let mut parts = token.split('.');
    let major = parts.next()?;
    let minor = parts.next()?;
    Some(format!("{major}.{minor}"))
}

fn rustc_candidates() -> Vec<String> {
    let mut candidates = Vec::new();
    if let Ok(configured) = env::var("SABER_RUSTC") {
        if !configured.trim().is_empty() {
            candidates.push(configured);
        }
    }
    candidates.push("rustc".to_string());
    candidates
}

pub fn detect_rust_version() -> Result<String, String> {
    for compiler in rustc_candidates() {
        let output = Command::new(&compiler).arg("--version").output();
        match output {
            Ok(output) => {
                let text = format!(
                    "{} {}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                if let Some(version) = parse_rust_version(&text) {
                    return Ok(version);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("cannot run '{compiler}': {error}")),
        }
    }
    Err("Rust compiler not found (tried SABER_RUSTC, rustc)".to_string())
}

pub fn detect_python_version() -> Result<String, String> {
    for interpreter in python_candidates() {
        let output = Command::new(&interpreter).arg("--version").output();
        match output {
            Ok(output) => {
                let text = format!(
                    "{} {}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                if let Some(version) = parse_python_version(&text) {
                    return Ok(version);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("cannot run '{interpreter}': {error}")),
        }
    }
    Err("Python interpreter not found (tried SABER_PYTHON, python3, python)".to_string())
}

pub fn python_node_docstring(
    root: &str,
    relative: &str,
    function_name: &str,
) -> Result<Option<String>, String> {
    let (_, path) = resolve_relative(root, relative)?;
    if !path.is_file() {
        return Err(format!("script file not found: {}", path.display()));
    }
    for interpreter in python_candidates() {
        let output = Command::new(&interpreter)
            .arg("-c")
            .arg(PYTHON_NODE_DOCSTRING)
            .arg(&path)
            .arg(function_name)
            .stdin(Stdio::null())
            .output();
        match output {
            Ok(output) if output.status.success() => {
                let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
                return Ok(if text.is_empty() { None } else { Some(text) });
            }
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("cannot run '{interpreter}': {error}")),
        }
    }
    Ok(None)
}

fn rust_fn_line_matches(line: &str, function_name: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") || trimmed.starts_with("/*") {
        return false;
    }
    let needle = format!("fn {function_name}(");
    let Some(position) = trimmed.find(&needle) else {
        return false;
    };
    let before = trimmed[..position].trim();
    if before.is_empty() {
        return true;
    }
    before.split_whitespace().all(|token| {
        matches!(token, "pub" | "async" | "unsafe" | "extern")
            || (token.starts_with("pub(") && token.ends_with(')'))
    })
}

pub fn rust_node_docstring(
    root: &str,
    relative: &str,
    function_name: &str,
) -> Result<Option<String>, String> {
    let (_, path) = resolve_relative(root, relative)?;
    if !path.is_file() {
        return Err(format!("script file not found: {}", path.display()));
    }
    let source = fs::read_to_string(&path)
        .map_err(|error| format!("cannot read script '{}': {error}", path.display()))?;
    let lines: Vec<&str> = source.lines().collect();
    let Some(index) = lines
        .iter()
        .position(|line| rust_fn_line_matches(line, function_name))
    else {
        return Ok(None);
    };
    let mut docs: Vec<String> = Vec::new();
    let mut cursor = index;
    while cursor > 0 {
        cursor -= 1;
        let trimmed = lines[cursor].trim();
        if let Some(rest) = trimmed.strip_prefix("///") {
            docs.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
        } else if trimmed.starts_with("#[") {
            continue;
        } else {
            break;
        }
    }
    docs.reverse();
    if docs.is_empty() {
        Ok(None)
    } else {
        Ok(Some(docs.join("\n")))
    }
}

pub fn check_node_compiles(
    root: &str,
    catalog_relative: &str,
    node_name: &str,
) -> Result<ScriptCheckResult, String> {
    let (_, catalog_path) = resolve_relative(root, catalog_relative)?;
    if !catalog_path.is_file() {
        return Ok(ScriptCheckResult {
            ok: false,
            available: true,
            message: Some(format!("catalog file not found: {}", catalog_path.display())),
            interpreter: None,
        });
    }
    let backend = match resolve_python_backend() {
        Ok(backend) => backend,
        Err(message) => {
            return Ok(ScriptCheckResult {
                ok: true,
                available: false,
                message: Some(message),
                interpreter: None,
            })
        }
    };
    let pythonpath = match &backend.pythonpath {
        Some(path) => Some(backend_pythonpath(path)?),
        None => None,
    };
    let mut command = Command::new(&backend.interpreter);
    command
        .arg("-m")
        .arg("saber_foundry")
        .arg("check-node")
        .arg(&catalog_path)
        .arg("--node")
        .arg(node_name)
        .arg("--json")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(pythonpath) = pythonpath {
        command.env("PYTHONPATH", pythonpath);
    }
    let output = command
        .output()
        .map_err(|error| format!("cannot run '{}': {error}", backend.interpreter))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let payload: serde_json::Value = match serde_json::from_str(&stdout) {
        Ok(value) => value,
        Err(error) => {
            let message = if stderr.is_empty() {
                format!("could not parse check-node report: {error}")
            } else {
                stderr
            };
            return Ok(ScriptCheckResult {
                ok: false,
                available: true,
                message: Some(message),
                interpreter: Some(backend.interpreter),
            });
        }
    };
    let ok = payload
        .get("ok")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let message = payload
        .get("message")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .filter(|text| !text.is_empty())
        .or_else(|| {
            if ok {
                None
            } else if stderr.is_empty() {
                Some("node preflight compilation failed".to_string())
            } else {
                Some(stderr)
            }
        });
    Ok(ScriptCheckResult {
        ok,
        available: true,
        message,
        interpreter: Some(backend.interpreter),
    })
}

fn read_pipe<R: Read + Send + 'static>(pipe: Option<R>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

fn capture_process(mut child: Child, timeout: Duration) -> Result<CapturedProcess, String> {
    let stdout_handle = read_pipe(child.stdout.take());
    let stderr_handle = read_pipe(child.stderr.take());
    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if started.elapsed() >= timeout {
                    timed_out = true;
                    let _ = child.kill();
                    break child
                        .wait()
                        .map_err(|error| format!("cannot wait for process: {error}"))?;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("cannot wait for process: {error}"));
            }
        }
    };
    let duration_ms = started.elapsed().as_millis() as u64;
    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();
    Ok(CapturedProcess {
        status,
        stdout,
        stderr,
        timed_out,
        duration_ms,
    })
}

fn capture_process_with_observer(
    mut child: Child,
    timeout: Duration,
    observer: Arc<dyn Fn(serde_json::Value) + Send + Sync>,
) -> Result<CapturedProcess, String> {
    let stdout_handle = read_pipe(child.stdout.take());
    let stderr_pipe = child.stderr.take();
    let stderr_handle = std::thread::spawn(move || {
        let mut raw = String::new();
        if let Some(pipe) = stderr_pipe {
            let reader = BufReader::new(pipe);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<serde_json::Value>(trimmed) {
                    Ok(value)
                        if value.get("kind").and_then(|item| item.as_str()).is_some() =>
                    {
                        observer(value);
                    }
                    _ => {
                        raw.push_str(&line);
                        raw.push('\n');
                    }
                }
            }
        }
        raw
    });
    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if started.elapsed() >= timeout {
                    timed_out = true;
                    let _ = child.kill();
                    break child
                        .wait()
                        .map_err(|error| format!("cannot wait for process: {error}"))?;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("cannot wait for process: {error}"));
            }
        }
    };
    let duration_ms = started.elapsed().as_millis() as u64;
    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();
    Ok(CapturedProcess {
        status,
        stdout,
        stderr,
        timed_out,
        duration_ms,
    })
}

fn run_timeout() -> Duration {
    env::var("SABER_RUN_TIMEOUT_SECS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|seconds| *seconds > 0)
        .map(Duration::from_secs)
        .unwrap_or(Duration::from_secs(DEFAULT_RUN_TIMEOUT_SECS))
}

fn valid_backend_path(path: &Path) -> bool {
    path.join("saber_foundry").join("__init__.py").is_file()
}

fn dev_backend_path() -> Option<PathBuf> {
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("src");
    let dev = fs::canonicalize(&dev).unwrap_or(dev);
    if valid_backend_path(&dev) {
        Some(dev)
    } else {
        None
    }
}

fn find_python_interpreter() -> Option<String> {
    for interpreter in python_candidates() {
        if let Ok(output) = Command::new(&interpreter).arg("--version").output() {
            if output.status.success() {
                return Some(interpreter);
            }
        }
    }
    None
}

const PYTHON_BACKEND_PROBE: &str = r#"
import pathlib
import sys
import saber_foundry
print(sys.version_info[0], sys.version_info[1])
print(pathlib.Path(saber_foundry.__file__).resolve().parent.parent)
"#;

fn probe_python_backend(interpreter: &str) -> Option<(String, String)> {
    let output = Command::new(interpreter)
        .arg("-c")
        .arg(PYTHON_BACKEND_PROBE)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.lines();
    let major = lines.next()?.trim();
    let minor = lines.next()?.trim();
    let base = lines.next()?.trim().to_string();
    if major.is_empty() || minor.is_empty() || base.is_empty() {
        return None;
    }
    Some((format!("{major}.{minor}"), base))
}

pub(crate) fn backend_pythonpath(backend: &Path) -> Result<OsString, String> {
    let mut paths = vec![backend.to_path_buf()];
    if let Some(existing) = env::var_os("PYTHONPATH") {
        paths.extend(env::split_paths(&existing));
    }
    env::join_paths(paths).map_err(|error| format!("invalid PYTHONPATH: {error}"))
}

pub(crate) struct ResolvedBackend {
    pub(crate) interpreter: String,
    pub(crate) pythonpath: Option<PathBuf>,
    pub(crate) backend_path: String,
    pub(crate) python_version: Option<String>,
}

pub(crate) fn resolve_python_backend() -> Result<ResolvedBackend, String> {
    if let Ok(configured) = env::var("SABER_FOUNDRY_PYTHONPATH") {
        let trimmed = configured.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            if !valid_backend_path(&path) {
                return Err(format!(
                    "SABER_FOUNDRY_PYTHONPATH does not contain a saber_foundry package: {trimmed}"
                ));
            }
            let interpreter = find_python_interpreter().ok_or_else(|| {
                "Python interpreter not found (tried SABER_PYTHON, python3, python). Install Python 3.14+ or set SABER_PYTHON."
                    .to_string()
            })?;
            let python_version = Command::new(&interpreter)
                .arg("--version")
                .output()
                .ok()
                .and_then(|output| {
                    parse_python_version(&format!(
                        "{} {}",
                        String::from_utf8_lossy(&output.stdout),
                        String::from_utf8_lossy(&output.stderr)
                    ))
                });
            return Ok(ResolvedBackend {
                interpreter,
                pythonpath: Some(path.clone()),
                backend_path: path.to_string_lossy().to_string(),
                python_version,
            });
        }
    }

    if let Some(dev) = dev_backend_path() {
        let interpreter = find_python_interpreter().ok_or_else(|| {
            "Python interpreter not found (tried SABER_PYTHON, python3, python). Install Python 3.14+ or set SABER_PYTHON."
                .to_string()
        })?;
        let python_version = Command::new(&interpreter)
            .arg("--version")
            .output()
            .ok()
            .and_then(|output| {
                parse_python_version(&format!(
                    "{} {}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                ))
            });
        return Ok(ResolvedBackend {
            interpreter,
            pythonpath: Some(dev.clone()),
            backend_path: dev.to_string_lossy().to_string(),
            python_version,
        });
    }

    for interpreter in python_candidates() {
        if let Some((version, backend_path)) = probe_python_backend(&interpreter) {
            return Ok(ResolvedBackend {
                interpreter,
                pythonpath: None,
                backend_path,
                python_version: Some(version),
            });
        }
    }

    Err(
        "Saber Foundry Python backend not found. Install Python 3.14+ and run `pip install .` from the Saber Foundry repository (or set SABER_FOUNDRY_PYTHONPATH to the backend src directory)."
            .to_string(),
    )
}

pub fn backend_status() -> BackendStatus {
    match resolve_python_backend() {
        Ok(backend) => BackendStatus {
            ok: true,
            python_version: backend.python_version,
            interpreter: Some(backend.interpreter),
            backend_path: Some(backend.backend_path),
            message: None,
        },
        Err(message) => BackendStatus {
            ok: false,
            python_version: None,
            interpreter: find_python_interpreter(),
            backend_path: None,
            message: Some(message),
        },
    }
}

pub fn run_graph(root: &str, relative: &str) -> Result<RunGraphResult, String> {
    run_graph_with_trace(root, relative, None)
}

pub fn run_graph_with_trace(
    root: &str,
    relative: &str,
    on_trace: Option<Arc<dyn Fn(serde_json::Value) + Send + Sync>>,
) -> Result<RunGraphResult, String> {
    let (root_path, graph_path) = resolve_relative(root, relative)?;
    if !graph_path.is_file() {
        return Err(format!("graph file not found: {}", graph_path.display()));
    }
    let backend = resolve_python_backend()?;
    let pythonpath = match &backend.pythonpath {
        Some(path) => Some(backend_pythonpath(path)?),
        None => None,
    };
    let timeout = run_timeout();

    let mut command = Command::new(&backend.interpreter);
    command
        .arg("-m")
        .arg("saber_foundry")
        .arg("run")
        .arg(&graph_path)
        .arg("--root")
        .arg(&root_path)
        .arg("--json");
    if on_trace.is_some() {
        command.arg("--trace-jsonl");
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(pythonpath) = pythonpath {
        command.env("PYTHONPATH", pythonpath);
    }
    match command.spawn() {
        Ok(child) => {
            let captured = match on_trace {
                Some(observer) => {
                    capture_process_with_observer(child, timeout, observer)?
                }
                None => capture_process(child, timeout)?,
            };
            let mut report = None;
            let mut message = None;
            if captured.timed_out {
                message = Some(format!("graph run timed out after {}s", timeout.as_secs()));
            } else {
                match serde_json::from_str::<serde_json::Value>(&captured.stdout) {
                    Ok(value) => report = Some(value),
                    Err(error) => {
                        message = Some(format!("could not parse run report: {error}"));
                    }
                }
            }
            let report_ok = report
                .as_ref()
                .and_then(|value| value.get("ok"))
                .and_then(|value| value.as_bool())
                .unwrap_or(false);
            let ok = captured.status.success() && !captured.timed_out && report_ok;
            let stdout = report
                .as_ref()
                .and_then(|value| value.get("stdout"))
                .and_then(|value| value.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if report.is_some() {
                        String::new()
                    } else {
                        captured.stdout.clone()
                    }
                });
            let stderr = report
                .as_ref()
                .and_then(|value| value.get("stderr"))
                .and_then(|value| value.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if report.is_some() {
                        String::new()
                    } else {
                        captured.stderr.clone()
                    }
                });
            Ok(RunGraphResult {
                ok,
                exit_code: captured.status.code(),
                stdout,
                stderr,
                report,
                timed_out: captured.timed_out,
                duration_ms: captured.duration_ms,
                interpreter: Some(backend.interpreter),
                message,
            })
        }
        Err(error) => Err(format!(
            "cannot run '{}': {error}",
            backend.interpreter
        )),
    }
}

pub fn check_graph(root: &str, relative: &str) -> Result<CheckGraphResult, String> {
    let (root_path, graph_path) = resolve_relative(root, relative)?;
    if !graph_path.is_file() {
        return Err(format!("graph file not found: {}", graph_path.display()));
    }
    let backend = resolve_python_backend()?;
    let pythonpath = match &backend.pythonpath {
        Some(path) => Some(backend_pythonpath(path)?),
        None => None,
    };
    let timeout = run_timeout();

    let mut command = Command::new(&backend.interpreter);
    command
        .arg("-m")
        .arg("saber_foundry")
        .arg("check")
        .arg(&graph_path)
        .arg("--root")
        .arg(&root_path)
        .arg("--json")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(pythonpath) = pythonpath {
        command.env("PYTHONPATH", pythonpath);
    }
    match command.spawn() {
        Ok(child) => {
            let captured = capture_process(child, timeout)?;
            let mut report = None;
            let mut message = None;
            if captured.timed_out {
                message = Some(format!(
                    "graph check timed out after {}s",
                    timeout.as_secs()
                ));
            } else {
                match serde_json::from_str::<serde_json::Value>(&captured.stdout) {
                    Ok(value) => report = Some(value),
                    Err(error) => {
                        message = Some(format!(
                            "could not parse graph check report: {error}"
                        ));
                    }
                }
            }
            let report_ok = report
                .as_ref()
                .and_then(|value| value.get("ok"))
                .and_then(|value| value.as_bool())
                .unwrap_or(false);
            let ok = captured.status.success() && !captured.timed_out && report_ok;
            Ok(CheckGraphResult {
                ok,
                exit_code: captured.status.code(),
                stdout: captured.stdout,
                stderr: captured.stderr,
                report,
                timed_out: captured.timed_out,
                duration_ms: captured.duration_ms,
                interpreter: Some(backend.interpreter),
                message,
            })
        }
        Err(error) => Err(format!(
            "cannot run '{}': {error}",
            backend.interpreter
        )),
    }
}

pub fn run_node_tests(
    root: &str,
    nodes: &[String],
    suite_timeout_secs: Option<u64>,
) -> Result<TestRunResult, String> {
    let (root_path, _) = resolve_relative(root, ".")?;
    let backend = resolve_python_backend()?;
    let pythonpath = match &backend.pythonpath {
        Some(path) => Some(backend_pythonpath(path)?),
        None => None,
    };
    let suite_timeout = suite_timeout_secs.unwrap_or(30).max(1);
    let suite_count = (nodes.len().max(1) as u64) + 1;
    let overall_timeout = Duration::from_secs(suite_timeout * suite_count + 15);

    let mut command = Command::new(&backend.interpreter);
    command
        .arg("-m")
        .arg("saber_foundry")
        .arg("test")
        .arg("--root")
        .arg(&root_path)
        .arg("--json")
        .arg("--timeout")
        .arg(suite_timeout.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for node in nodes {
        command.arg("--node").arg(node);
    }
    if let Some(pythonpath) = pythonpath {
        command.env("PYTHONPATH", pythonpath);
    }
    let child = command
        .spawn()
        .map_err(|error| format!("cannot run '{}': {error}", backend.interpreter))?;
    let captured = capture_process(child, overall_timeout)?;
    let mut report = None;
    let mut message = None;
    if !captured.timed_out {
        match serde_json::from_str::<serde_json::Value>(&captured.stdout) {
            Ok(value) => report = Some(value),
            Err(error) => {
                message = Some(format!("could not parse test report: {error}"));
            }
        }
    } else {
        message = Some(format!(
            "node test run timed out after {}s",
            overall_timeout.as_secs()
        ));
    }
    let report_ok = report
        .as_ref()
        .and_then(|value| value.get("ok"))
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let ok = captured.status.success() && !captured.timed_out && report_ok;
    Ok(TestRunResult {
        ok,
        exit_code: captured.status.code(),
        stdout: captured.stdout,
        stderr: captured.stderr,
        report,
        timed_out: captured.timed_out,
        duration_ms: captured.duration_ms,
        interpreter: Some(backend.interpreter),
        message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_project() -> tempfile::TempDir {
        tempfile::tempdir().expect("temp dir")
    }

    #[test]
    fn scan_lists_files_and_dirs_but_skips_ignored_dirs() {
        let dir = temp_project();
        fs::create_dir_all(dir.path().join("scripts")).unwrap();
        fs::write(dir.path().join("scripts").join("math.py"), "def x():\n    pass\n").unwrap();
        fs::write(dir.path().join(".saber"), "{\"nodes\":{}}").unwrap();
        fs::create_dir_all(dir.path().join(".git")).unwrap();
        fs::write(dir.path().join(".git").join("config"), "ignored").unwrap();

        let result = scan_workspace(&dir.path().to_string_lossy()).unwrap();
        let paths: Vec<String> = result.entries.iter().map(|e| e.relative_path.clone()).collect();
        assert!(paths.contains(&".saber".to_string()));
        assert!(paths.contains(&"scripts".to_string()));
        assert!(paths.contains(&"scripts/math.py".to_string()));
        assert!(!paths.iter().any(|p| p.starts_with(".git")));
        let scripts = result.entries.iter().find(|e| e.relative_path == "scripts").unwrap();
        assert_eq!(scripts.kind, "dir");
    }

    #[test]
    fn read_write_roundtrip_and_traversal_rejected() {
        let dir = temp_project();
        let root = dir.path().to_string_lossy().to_string();
        write_text_file(&root, "nested/graph.excalidraw", "{\"elements\":[]}").unwrap();
        assert_eq!(
            read_text_file(&root, "nested/graph.excalidraw").unwrap(),
            "{\"elements\":[]}"
        );
        let error = read_text_file(&root, "../outside.txt").unwrap_err();
        assert!(error.contains("stay inside"));
    }

    fn write_catalog(dir: &tempfile::TempDir, nodes: &str) {
        fs::write(
            dir.path().join(".saber"),
            format!(r#"{{"nodes":{{{nodes}}}}}"#),
        )
        .unwrap();
    }

    fn python_node(script: &str, outputs: &str, extra: &str) -> String {
        format!(
            r#""language":"python","languageVersion":"3.14","script":"{script}","exec":{{"in":0,"out":0}},"inputs":[],"outputs":{outputs}{extra}"#
        )
    }

    #[test]
    fn python_compile_check_detects_script_and_helper_syntax_errors() {
        let dir = temp_project();
        fs::write(dir.path().join("ok.py"), "def ok():\n    return 1\n").unwrap();
        fs::write(
            dir.path().join("helper.py"),
            "def broken(:\n    pass\n",
        )
        .unwrap();
        fs::write(
            dir.path().join("uses_helper.py"),
            "import helper\ndef uses_helper():\n    return helper.broken()\n",
        )
        .unwrap();
        let outputs = r#"[{"name":"result","type":"int"}]"#;
        write_catalog(
            &dir,
            &format!(
                r#""ok":{{{}}},"uses_helper":{{{}}}"#,
                python_node("ok.py", outputs, ""),
                python_node(
                    "uses_helper.py",
                    outputs,
                    r#","files":["helper.py"]"#,
                ),
            ),
        );
        let root = dir.path().to_string_lossy().to_string();

        let ok = check_node_compiles(&root, ".saber", "ok").unwrap();
        if !ok.available {
            return;
        }
        assert!(ok.ok, "{:?}", ok.message);
        let bad = check_node_compiles(&root, ".saber", "uses_helper").unwrap();
        assert!(!bad.ok);
        assert!(bad
            .message
            .unwrap_or_default()
            .contains("failed to compile Python helper file"));
    }

    #[test]
    fn compile_check_rejects_missing_declared_helper_files() {
        let dir = temp_project();
        fs::write(
            dir.path().join("node.py"),
            "def node():\n    return 1\n",
        )
        .unwrap();
        write_catalog(
            &dir,
            &format!(
                r#""node":{{{}}}"#,
                python_node(
                    "node.py",
                    r#"[{"name":"result","type":"int"}]"#,
                    r#","files":["missing.py"]"#,
                ),
            ),
        );
        let root = dir.path().to_string_lossy().to_string();
        let result = check_node_compiles(&root, ".saber", "node").unwrap();
        if !result.available {
            return;
        }
        assert!(!result.ok);
        assert!(result
            .message
            .unwrap_or_default()
            .contains("path not found"));
    }

    #[test]
    fn rust_compile_check_detects_syntax_errors_and_knows_saber_value() {
        let dir = temp_project();
        fs::write(
            dir.path().join("ok.rs"),
            "pub fn ok(x: i64) -> i64 { x }\n",
        )
        .unwrap();
        fs::write(dir.path().join("bad.rs"), "pub fn bad( {\n").unwrap();
        write_catalog(
            &dir,
            &format!(
                r#""ok":{{"language":"rust","languageVersion":"1.99","script":"ok.rs","exec":{{"in":0,"out":0}},"inputs":[{{"name":"x","type":"int"}}],"outputs":[{{"name":"result","type":"int"}}]}},"bad":{{"language":"rust","languageVersion":"1.99","script":"bad.rs","exec":{{"in":0,"out":0}},"inputs":[],"outputs":[{{"name":"result","type":"int"}}]}}"#
            ),
        );
        let root = dir.path().to_string_lossy().to_string();
        let ok = check_node_compiles(&root, ".saber", "ok").unwrap();
        if !ok.available {
            return;
        }
        assert!(ok.ok, "{:?}", ok.message);
        let bad = check_node_compiles(&root, ".saber", "bad").unwrap();
        assert!(!bad.ok);
        assert!(bad
            .message
            .unwrap_or_default()
            .contains("failed to compile Rust script"));
    }

    #[test]
    fn rust_node_docstring_reads_line_doc_comments() {
        let dir = temp_project();
        fs::write(
            dir.path().join("lib.rs"),
            "/// Adds two values.\n/// Returns the sum.\n#[inline]\npub fn add(x: i64, y: i64) -> i64 { x + y }\n",
        )
        .unwrap();
        let root = dir.path().to_string_lossy().to_string();
        assert_eq!(
            rust_node_docstring(&root, "lib.rs", "add").unwrap().as_deref(),
            Some("Adds two values.\nReturns the sum.")
        );
        assert_eq!(rust_node_docstring(&root, "lib.rs", "missing").unwrap(), None);
    }

    #[test]
    fn parses_rust_version_output() {
        assert_eq!(
            parse_rust_version("rustc 1.99.1 (58cf8f9c0 2026-10-13)\n").as_deref(),
            Some("1.99")
        );
        assert_eq!(parse_rust_version("garbage"), None);
    }

    #[test]
    fn create_project_directory_makes_empty_directory_and_validates_name() {
        let dir = temp_project();
        let parent = dir.path().to_string_lossy().to_string();
        let created = create_project_directory(&parent, "my-project").unwrap();
        let created_path = PathBuf::from(&created);
        assert!(created_path.is_dir());
        assert_eq!(created_path.file_name().unwrap(), "my-project");
        assert_eq!(fs::read_dir(&created_path).unwrap().count(), 0);

        let error = create_project_directory(&parent, "my-project").unwrap_err();
        assert!(error.contains("already exists"));
        let error = create_project_directory(&parent, "../escape").unwrap_err();
        assert!(error.contains("plain folder name"));
        let error = create_project_directory(&parent, " ").unwrap_err();
        assert!(error.contains("required"));
        let missing = dir.path().join("missing").to_string_lossy().to_string();
        let error = create_project_directory(&missing, "child").unwrap_err();
        assert!(error.contains("cannot open project location"));
    }

    #[test]
    fn delete_file_removes_file_and_rejects_traversal() {
        let dir = temp_project();
        let root = dir.path().to_string_lossy().to_string();
        write_text_file(&root, "flow.vars", "{}").unwrap();
        delete_file(&root, "flow.vars").unwrap();
        assert!(!dir.path().join("flow.vars").exists());
        let error = delete_file(&root, "../outside.vars").unwrap_err();
        assert!(error.contains("stay inside"));
        let error = delete_file(&root, "missing.vars").unwrap_err();
        assert!(error.contains("file not found"));
    }

    #[test]
    fn create_new_file_is_exclusive() {
        let dir = temp_project();
        let root = dir.path().to_string_lossy().to_string();
        create_new_text_file(&root, "new.py", "def new():\n    pass\n").unwrap();
        let error = create_new_text_file(&root, "new.py", "overwrite").unwrap_err();
        assert!(error.contains("already exists"));
        assert_eq!(
            read_text_file(&root, "new.py").unwrap(),
            "def new():\n    pass\n"
        );
    }

    #[test]
    fn open_in_default_editor_rejects_missing_file() {
        let dir = temp_project();
        let root = dir.path().to_string_lossy().to_string();
        let error = open_in_default_editor(&root, "missing.py").unwrap_err();
        assert!(error.contains("file not found"));
    }

    #[test]
    fn parses_python_version_output() {
        assert_eq!(parse_python_version("Python 3.14.9\n").as_deref(), Some("3.14"));
        assert_eq!(parse_python_version("Python 3.12.1").as_deref(), Some("3.12"));
        assert_eq!(parse_python_version("garbage"), None);
    }

    #[test]
    fn run_graph_executes_reference_example() {
        let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("fixtures")
            .join("project");
        let result = match run_graph(&examples.to_string_lossy(), "reference.excalidraw") {
            Ok(result) => result,
            Err(error) if error.contains("Python interpreter not found") => return,
            Err(error) => panic!("run_graph failed: {error}"),
        };
        assert!(result.ok, "stderr: {}", result.stderr);
        assert_eq!(result.exit_code, Some(0));
        assert_eq!(result.stdout.trim(), "42");
        assert!(!result.timed_out);
        assert!(result.stderr.is_empty(), "stderr: {}", result.stderr);
        assert!(result.message.is_none());
        let report = result.report.expect("structured run report");
        assert_eq!(report["ok"], true);
        let records = report["records"].as_array().expect("run records");
        assert!(!records.is_empty());
        assert!(records.iter().all(|record| {
            record["sequence"].as_u64().is_some()
                && record["context"].as_str().is_some()
                && record["durationMs"].as_f64().is_some()
        }));
    }

    #[test]
    fn run_graph_streams_trace_events_during_execution() {
        let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("fixtures")
            .join("project");
        let collected = Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
        let sink = Arc::clone(&collected);
        let observer: Arc<dyn Fn(serde_json::Value) + Send + Sync> =
            Arc::new(move |event| {
                sink.lock().expect("trace sink").push(event);
            });
        let result = match run_graph_with_trace(
            &examples.to_string_lossy(),
            "reference.excalidraw",
            Some(observer),
        ) {
            Ok(result) => result,
            Err(error) if error.contains("Python interpreter not found") => return,
            Err(error) => panic!("run_graph_with_trace failed: {error}"),
        };
        assert!(result.ok, "stderr: {}", result.stderr);
        assert_eq!(result.stdout.trim(), "42");
        let events = collected.lock().expect("trace sink");
        let kinds: Vec<&str> = events
            .iter()
            .filter_map(|event| event.get("kind").and_then(|kind| kind.as_str()))
            .collect();
        assert_eq!(kinds.first(), Some(&"run_started"));
        assert_eq!(kinds.last(), Some(&"run_finished"));
        assert!(kinds.contains(&"edge_fired"));
        assert!(kinds.contains(&"data_delivered"));
        assert!(kinds.contains(&"node_started"));
        assert!(kinds.contains(&"node_finished"));
        let edge = events
            .iter()
            .find(|event| event.get("kind").and_then(|kind| kind.as_str()) == Some("edge_fired"))
            .expect("edge event");
        assert!(edge["details"]["wireId"].as_str().is_some());
    }

    #[test]
    fn run_graph_reports_structured_failure_report() {
        let dir = temp_project();
        fs::write(dir.path().join("broken.excalidraw"), "not valid json").unwrap();
        let result = run_graph(&dir.path().to_string_lossy(), "broken.excalidraw").unwrap();
        assert!(!result.ok);
        assert_eq!(result.exit_code, Some(1));
        assert!(!result.timed_out);
        let report = result.report.expect("structured failure report");
        assert_eq!(report["ok"], false);
        assert!(report["error"]["message"].as_str().is_some());
    }

    #[test]
    fn run_graph_rejects_missing_graph_and_traversal() {
        let dir = temp_project();
        let root = dir.path().to_string_lossy().to_string();
        assert!(run_graph(&root, "missing.excalidraw")
            .unwrap_err()
            .contains("graph file not found"));
        assert!(run_graph(&root, "../outside.excalidraw")
            .unwrap_err()
            .contains("stay inside"));
    }

    #[test]
    fn check_graph_preflights_reference_example_with_structured_report() {
        let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("tests")
            .join("fixtures")
            .join("project");
        let result = match check_graph(
            &examples.to_string_lossy(),
            "reference.excalidraw",
        ) {
            Ok(result) => result,
            Err(error)
                if error.contains("Python interpreter not found")
                    || error.contains("backend not found") =>
            {
                return;
            }
            Err(error) => panic!("check_graph failed: {error}"),
        };
        assert!(result.ok, "message: {:?}, stderr: {}", result.message, result.stderr);
        assert_eq!(result.exit_code, Some(0));
        assert!(!result.timed_out);
        let report = result.report.expect("structured check report");
        assert_eq!(report["ok"], true);
        assert_eq!(report["compiled"], 3);
        assert_eq!(report["failed"], 0);
        assert_eq!(report["nodes"].as_array().map(Vec::len), Some(3));
    }

    #[test]
    fn check_graph_reports_load_failure_as_json_report() {
        let dir = temp_project();
        fs::write(dir.path().join("broken.excalidraw"), "not valid json").unwrap();
        let result = check_graph(&dir.path().to_string_lossy(), "broken.excalidraw").unwrap();
        assert!(!result.ok);
        assert_eq!(result.exit_code, Some(1));
        assert!(!result.timed_out);
        let report = result.report.expect("structured check report");
        assert_eq!(report["ok"], false);
        assert_eq!(report["compiled"], 0);
        assert!(report["error"]["message"].as_str().is_some());
    }

    #[test]
    fn check_graph_rejects_missing_graph_and_traversal() {
        let dir = temp_project();
        let root = dir.path().to_string_lossy().to_string();
        assert!(check_graph(&root, "missing.excalidraw")
            .unwrap_err()
            .contains("graph file not found"));
        assert!(check_graph(&root, "../outside.excalidraw")
            .unwrap_err()
            .contains("stay inside"));
    }

    #[test]
    fn python_node_docstring_reads_function_docstring() {
        let dir = temp_project();
        fs::write(
            dir.path().join("code.py"),
            "def greet():\n    \"\"\"Say hello.\n\n    More details.\n    \"\"\"\n    return 1\n\ndef bare():\n    return 2\n",
        )
        .unwrap();
        let root = dir.path().to_string_lossy().to_string();
        let doc = python_node_docstring(&root, "code.py", "greet").unwrap();
        assert_eq!(doc.as_deref(), Some("Say hello.\n\nMore details."));
        assert_eq!(python_node_docstring(&root, "code.py", "bare").unwrap(), None);
        assert_eq!(python_node_docstring(&root, "code.py", "missing").unwrap(), None);
    }

    #[test]
    fn capture_process_enforces_timeout() {
        let interpreter = match python_candidates().into_iter().find(|candidate| {
            Command::new(candidate)
                .arg("--version")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok()
        }) {
            Some(interpreter) => interpreter,
            None => return,
        };
        let child = Command::new(&interpreter)
            .arg("-c")
            .arg("import time; time.sleep(5)")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let captured = capture_process(child, Duration::from_millis(250)).unwrap();
        assert!(captured.timed_out);
        assert!(!captured.status.success());
    }
    #[test]
    fn backend_status_resolves_dev_source() {
        let status = backend_status();
        if !status.ok {
            return;
        }
        assert!(status.interpreter.is_some());
        assert!(status.backend_path.is_some());
        assert!(status.python_version.is_some());
    }

    #[test]
    fn run_node_tests_executes_tests_file() {
        let dir = temp_project();
        fs::write(
            dir.path().join("code.py"),
            "def add(x: int, y: int) -> int:\n    return x + y\n",
        )
        .unwrap();
        fs::write(
            dir.path().join(".saber"),
            r#"{"nodes":{"add":{"language":"python","languageVersion":"3.14","script":"code.py","exec":{"in":0,"out":0},"inputs":[{"name":"x","type":"int"},{"name":"y","type":"int"}],"outputs":[{"name":"sum","type":"int"}]}}}"#,
        )
        .unwrap();
        fs::write(
            dir.path().join(".tests"),
            r#"{"nodes":{"add":[{"name":"adds","inputs":{"x":2,"y":3},"outputs":{"sum":5}}]}}"#,
        )
        .unwrap();
        let result = match run_node_tests(&dir.path().to_string_lossy(), &[], Some(10)) {
            Ok(result) => result,
            Err(error) if error.contains("Python interpreter not found") || error.contains("backend not found") => return,
            Err(error) => panic!("run_node_tests failed: {error}"),
        };
        assert!(result.ok, "message: {:?}, stderr: {}", result.message, result.stderr);
        assert!(result.report.is_some());
    }
}
