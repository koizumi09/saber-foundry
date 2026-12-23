use serde::Serialize;
use std::env;
use std::fs;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

const SKIP_DIRS: &[&str] = &[
    ".git",
    ".obsidian",
    ".venv",
    "venv",
    "__pycache__",
    "node_modules",
];

const PYTHON_SYNTAX_CHECK: &str = r#"
import sys

try:
    compile(open(sys.argv[1], "rb").read(), sys.argv[1], "exec")
except SyntaxError as exc:
    sys.stderr.write(
        f"{type(exc).__name__}: {exc.msg} (line {exc.lineno}, column {exc.offset})\n"
    )
    raise SystemExit(1)
except Exception as exc:
    sys.stderr.write(f"{type(exc).__name__}: {exc}\n")
    raise SystemExit(1)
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

pub fn check_script_compiles(
    language: &str,
    root: &str,
    relative: &str,
) -> Result<ScriptCheckResult, String> {
    if language != "python" {
        return Ok(ScriptCheckResult {
            ok: true,
            available: false,
            message: Some(format!(
                "no compile checker available for language '{language}'"
            )),
            interpreter: None,
        });
    }
    let (_, path) = resolve_relative(root, relative)?;
    if !path.is_file() {
        return Ok(ScriptCheckResult {
            ok: false,
            available: true,
            message: Some(format!("script file not found: {}", path.display())),
            interpreter: None,
        });
    }

    let candidates = python_candidates();

    for interpreter in candidates {
        let output = Command::new(&interpreter)
            .arg("-I")
            .arg("-c")
            .arg(PYTHON_SYNTAX_CHECK)
            .arg(&path)
            .output();
        match output {
            Ok(output) => {
                let ok = output.status.success();
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                let message = if stderr.is_empty() { None } else { Some(stderr) };
                return Ok(ScriptCheckResult {
                    ok,
                    available: true,
                    message,
                    interpreter: Some(interpreter),
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Ok(ScriptCheckResult {
                    ok: false,
                    available: false,
                    message: Some(format!("cannot run '{interpreter}': {error}")),
                    interpreter: Some(interpreter),
                });
            }
        }
    }

    Ok(ScriptCheckResult {
        ok: true,
        available: false,
        message: Some("Python interpreter not found (tried SABER_PYTHON, python3, python)".to_string()),
        interpreter: None,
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

    #[test]
    fn python_compile_check_detects_syntax_errors() {
        let dir = temp_project();
        fs::write(dir.path().join("ok.py"), "def f():\n    return 1\n").unwrap();
        fs::write(dir.path().join("bad.py"), "def f(:\n").unwrap();
        let root = dir.path().to_string_lossy().to_string();

        let ok = check_script_compiles("python", &root, "ok.py").unwrap();
        if !ok.available {
            return;
        }
        assert!(ok.ok, "{:?}", ok.message);
        let bad = check_script_compiles("python", &root, "bad.py").unwrap();
        assert!(!bad.ok);
        assert!(bad.message.unwrap_or_default().contains("SyntaxError"));
    }

    #[test]
    fn unsupported_language_reports_unavailable_checker() {
        let dir = temp_project();
        let root = dir.path().to_string_lossy().to_string();
        let result = check_script_compiles("rust", &root, "main.rs").unwrap();
        assert!(!result.available);
        assert!(result.message.unwrap_or_default().contains("no compile checker"));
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
}
