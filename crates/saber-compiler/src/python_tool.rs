//! Python parse/compile inspection used by catalog loading and preflight.
//!
//! This invokes the configured Python interpreter with `ast.parse`/`compile`
//! only; it never executes user top-level code or imports user modules.

use std::path::Path;
use std::process::Command;

use serde_json::Value;

const PYTHON_THUNK: &str = r#"
import json, sys
mode, path = sys.argv[1], sys.argv[2]
try:
    with open(path, encoding="utf-8") as handle:
        text = handle.read()
    if mode == "functions":
        import ast
        tree = ast.parse(text, filename=path)
        funcs = [n.name for n in tree.body if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef))]
        print(json.dumps({"ok": True, "functions": funcs}))
    else:
        compile(text, path, "exec", dont_inherit=True)
        print(json.dumps({"ok": True}))
except SyntaxError as exc:
    print(json.dumps({
        "ok": False,
        "errorType": type(exc).__name__,
        "message": str(exc),
        "msg": exc.msg,
        "line": exc.lineno,
    }))
except Exception as exc:
    print(json.dumps({
        "ok": False,
        "errorType": type(exc).__name__,
        "message": str(exc),
        "msg": str(exc),
        "line": None,
    }))
"#;

#[derive(Debug, Clone)]
pub struct PythonInspectionError {
    pub error_type: String,
    pub message: String,
    pub syntax_msg: String,
    pub line: Option<u64>,
    pub is_syntax: bool,
}

impl PythonInspectionError {
    pub fn full_message(&self) -> String {
        format!("{}: {}", self.error_type, self.message)
    }
}

fn python_executable() -> String {
    std::env::var("SABER_PYTHON").unwrap_or_else(|_| "python3".to_string())
}

fn run_python(mode: &str, path: &Path) -> Result<Value, PythonInspectionError> {
    let python = python_executable();
    let output = Command::new(&python)
        .arg("-c")
        .arg(PYTHON_THUNK)
        .arg(mode)
        .arg(path)
        .output()
        .map_err(|error| PythonInspectionError {
            error_type: "OSError".to_string(),
            message: format!("failed to run Python interpreter '{python}': {error}"),
            syntax_msg: format!("failed to run Python interpreter '{python}': {error}"),
            line: None,
            is_syntax: false,
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(PythonInspectionError {
            error_type: "PythonError".to_string(),
            message: if stderr.is_empty() {
                format!("Python interpreter exited with status {}", output.status)
            } else {
                stderr.clone()
            },
            syntax_msg: stderr,
            line: None,
            is_syntax: false,
        });
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let value: Value = serde_json::from_str(stdout.trim()).map_err(|error| {
        PythonInspectionError {
            error_type: "PythonError".to_string(),
            message: format!("invalid response from Python helper: {error}"),
            syntax_msg: format!("invalid response from Python helper: {error}"),
            line: None,
            is_syntax: false,
        }
    })?;
    Ok(value)
}

/// Return top-level function names parsed with Python's AST.
pub fn top_level_functions(path: &Path) -> Result<Vec<String>, PythonInspectionError> {
    let raw = run_python("functions", path)?;
    if raw.get("ok").and_then(Value::as_bool) == Some(true) {
        return Ok(raw
            .get("functions")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default());
    }
    Err(inspection_error(&raw))
}

/// Syntax-compile one Python file without executing it.
pub fn compile_python_file(path: &Path) -> Result<(), PythonInspectionError> {
    let raw = run_python("compile", path)?;
    if raw.get("ok").and_then(Value::as_bool) == Some(true) {
        return Ok(());
    }
    Err(inspection_error(&raw))
}

fn inspection_error(value: &Value) -> PythonInspectionError {
    let error_type = value
        .get("errorType")
        .and_then(Value::as_str)
        .unwrap_or("Error")
        .to_string();
    let message = value
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let syntax_msg = value
        .get("msg")
        .and_then(Value::as_str)
        .unwrap_or(&message)
        .to_string();
    let line = value.get("line").and_then(Value::as_u64);
    PythonInspectionError {
        is_syntax: error_type == "SyntaxError",
        error_type,
        message,
        syntax_msg,
        line,
    }
}
