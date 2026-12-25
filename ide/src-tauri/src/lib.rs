mod opencode;
mod terminal;
mod workspace;

use opencode::{
    OpenCodeConnection, OpenCodeConnectionStatus, OpenCodeSessionResult,
    OpenCodeSessionWaitResult,
};
use std::sync::Arc;
use tauri::Emitter;
use terminal::{TerminalManager, TerminalOpenResult};
use workspace::{
    BackendStatus, CheckGraphResult, RunGraphResult, ScriptCheckResult, TestRunResult,
    WorkspaceFiles,
};

#[tauri::command]
fn create_project_directory(parent: String, name: String) -> Result<String, String> {
    workspace::create_project_directory(&parent, &name)
}

#[tauri::command]
fn scan_workspace(root: String) -> Result<WorkspaceFiles, String> {
    workspace::scan_workspace(&root)
}

#[tauri::command]
fn read_text_file(root: String, relative_path: String) -> Result<String, String> {
    workspace::read_text_file(&root, &relative_path)
}

#[tauri::command]
fn write_text_file(root: String, relative_path: String, content: String) -> Result<(), String> {
    workspace::write_text_file(&root, &relative_path, &content)
}

#[tauri::command]
fn create_new_text_file(root: String, relative_path: String, content: String) -> Result<(), String> {
    workspace::create_new_text_file(&root, &relative_path, &content)
}

#[tauri::command]
fn delete_file(root: String, relative_path: String) -> Result<(), String> {
    workspace::delete_file(&root, &relative_path)
}

#[tauri::command]
fn open_in_default_editor(root: String, relative_path: String) -> Result<(), String> {
    workspace::open_in_default_editor(&root, &relative_path)
}

#[tauri::command]
fn detect_python_version() -> Result<String, String> {
    workspace::detect_python_version()
}

#[tauri::command]
fn detect_rust_version() -> Result<String, String> {
    workspace::detect_rust_version()
}

#[tauri::command]
async fn check_node_compiles(
    root: String,
    catalog_path: String,
    node_name: String,
) -> Result<ScriptCheckResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        workspace::check_node_compiles(&root, &catalog_path, &node_name)
    })
    .await
    .map_err(|error| format!("compile check task failed: {error}"))?
}

#[tauri::command]
async fn rust_node_docstring(
    root: String,
    relative_path: String,
    function_name: String,
) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        workspace::rust_node_docstring(&root, &relative_path, &function_name)
    })
    .await
    .map_err(|error| format!("docstring task failed: {error}"))?
}

#[tauri::command]
async fn python_node_docstring(
    root: String,
    relative_path: String,
    function_name: String,
) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        workspace::python_node_docstring(&root, &relative_path, &function_name)
    })
    .await
    .map_err(|error| format!("docstring task failed: {error}"))?
}

#[tauri::command]
fn canonicalize_workspace(root: String) -> Result<String, String> {
    workspace::canonicalize_workspace(&root)
}

#[tauri::command]
async fn run_graph(
    app: tauri::AppHandle,
    root: String,
    relative_path: String,
    run_id: Option<String>,
) -> Result<RunGraphResult, String> {
    tauri::async_runtime::spawn_blocking(move || match run_id {
        Some(run_id) => {
            let app = app.clone();
            let observer: Arc<dyn Fn(serde_json::Value) + Send + Sync> =
                Arc::new(move |event| {
                    let payload = serde_json::json!({
                        "runId": run_id,
                        "event": event,
                    });
                    let _ = app.emit("saber-graph-trace", payload);
                });
            workspace::run_graph_with_trace(&root, &relative_path, Some(observer))
        }
        None => workspace::run_graph(&root, &relative_path),
    })
    .await
    .map_err(|error| format!("run task failed: {error}"))?
}

#[tauri::command]
async fn check_graph(root: String, relative_path: String) -> Result<CheckGraphResult, String> {
    tauri::async_runtime::spawn_blocking(move || workspace::check_graph(&root, &relative_path))
        .await
        .map_err(|error| format!("check task failed: {error}"))?
}

#[tauri::command]
async fn run_node_tests(
    root: String,
    nodes: Vec<String>,
    timeout_secs: Option<u64>,
) -> Result<TestRunResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        workspace::run_node_tests(&root, &nodes, timeout_secs)
    })
    .await
    .map_err(|error| format!("test task failed: {error}"))?
}

#[tauri::command]
fn terminal_open(
    app: tauri::AppHandle,
    manager: tauri::State<'_, TerminalManager>,
    root: String,
    cols: u16,
    rows: u16,
) -> Result<TerminalOpenResult, String> {
    let emitter: terminal::TerminalEmitter = Arc::new(move |name, payload| {
        let _ = app.emit(name, payload);
    });
    manager.open(&root, cols, rows, emitter)
}

#[tauri::command]
fn terminal_write(
    manager: tauri::State<'_, TerminalManager>,
    session_id: String,
    data: String,
) -> Result<(), String> {
    manager.write(&session_id, &data)
}

#[tauri::command]
fn terminal_resize(
    manager: tauri::State<'_, TerminalManager>,
    session_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    manager.resize(&session_id, cols, rows)
}

#[tauri::command]
fn terminal_close(
    manager: tauri::State<'_, TerminalManager>,
    session_id: String,
) -> Result<(), String> {
    manager.close(&session_id)
}

#[tauri::command]
fn backend_status() -> BackendStatus {
    workspace::backend_status()
}

#[tauri::command]
fn test_opencode_connection(
    connection: OpenCodeConnection,
) -> Result<OpenCodeConnectionStatus, String> {
    opencode::test_connection(&connection)
}

#[tauri::command]
async fn create_opencode_session(
    root: String,
    connection: OpenCodeConnection,
    title: String,
    prompt: String,
    autonomous: bool,
    editable_paths: Vec<String>,
    protected_paths: Vec<String>,
) -> Result<OpenCodeSessionResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        opencode::create_session(
            &root,
            &connection,
            &title,
            &prompt,
            autonomous,
            &editable_paths,
            &protected_paths,
        )
    })
    .await
    .map_err(|error| format!("OpenCode session task failed: {error}"))?
}

#[tauri::command]
async fn wait_opencode_session(
    connection: OpenCodeConnection,
    session_id: String,
) -> Result<OpenCodeSessionWaitResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        opencode::wait_for_session(&connection, &session_id)
    })
    .await
    .map_err(|error| format!("OpenCode wait task failed: {error}"))?
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    workspace::open_external_url(&url)
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(TerminalManager::default())
        .invoke_handler(tauri::generate_handler![
            create_project_directory,
            scan_workspace,
            read_text_file,
            write_text_file,
            create_new_text_file,
            delete_file,
            open_in_default_editor,
            detect_python_version,
            detect_rust_version,
            check_node_compiles,
            python_node_docstring,
            rust_node_docstring,
            canonicalize_workspace,
            run_graph,
            check_graph,
            run_node_tests,
            terminal_open,
            terminal_write,
            terminal_resize,
            terminal_close,
            backend_status,
            test_opencode_connection,
            create_opencode_session,
            wait_opencode_session,
            open_external_url,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Saber IDE");
}
