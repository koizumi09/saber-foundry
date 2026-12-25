//! `saber` CLI entry point (Rust port).
//!
//! Phase 2 implements the `check` and `check-node` commands with the JSON
//! report contract consumed by the IDE.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use saber_compiler::{
    compile_script_node, load_bound_graph, load_catalog_node, preflight_bound_graph,
    Diagnostic, GraphLoadError,
};
use saber_runtime::{
    parse_literal_value, run_graph, ExecutionError, RunOptions, RunResult,
};

fn format_diagnostic(diagnostic: &Diagnostic) -> String {
    let location = diagnostic
        .element_id
        .as_ref()
        .map(|id| format!(" [{id}]"))
        .unwrap_or_default();
    format!(
        "{}: {}{}: {}",
        diagnostic.severity, diagnostic.code, location, diagnostic.message
    )
}

fn print_diagnostics(diagnostics: &[Diagnostic]) {
    for diagnostic in diagnostics {
        eprintln!("{}", format_diagnostic(diagnostic));
    }
}

fn diagnostic_json(diagnostic: &Diagnostic) -> Value {
    json!({
        "severity": diagnostic.severity,
        "code": diagnostic.code,
        "message": diagnostic.message,
        "elementId": diagnostic.element_id,
    })
}

fn print_json(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_string())
    );
}

fn print_help() {
    println!(
        "usage: saber <command> [options]\n\n\
         Saber Foundry: compile and run Excalidraw flowcharts.\n\n\
         commands:\n  \
         check        load and preflight-compile a graph without running it\n  \
         check-node   validate and preflight-compile one catalog node\n  \
         run          compile and execute a graph\n  \
         test         run nodewise .tests suites\n\n\
         options:\n  \
         --json       emit a single machine-readable JSON document on stdout\n  \
         --root PATH  directory to search recursively for .saber catalogs"
    );
}

fn parse_flag_value(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{flag} requires a value"))
}

fn run_check(args: &[String]) -> ExitCode {
    let mut graph: Option<PathBuf> = None;
    let mut root: Option<PathBuf> = None;
    let mut output_json = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "--json" => output_json = true,
            "--root" => match parse_flag_value(args, &mut index, "--root") {
                Ok(value) => root = Some(PathBuf::from(value)),
                Err(message) => {
                    eprintln!("error: {message}");
                    return ExitCode::from(1);
                }
            },
            "--help" | "-h" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            other if other.starts_with("--root=") => {
                root = Some(PathBuf::from(&other["--root=".len()..]));
            }
            other if other.starts_with('-') => {
                eprintln!("error: unrecognized argument: {other}");
                return ExitCode::from(1);
            }
            other => {
                if graph.is_some() {
                    eprintln!("error: unrecognized argument: {other}");
                    return ExitCode::from(1);
                }
                graph = Some(PathBuf::from(other));
            }
        }
        index += 1;
    }
    let Some(graph_path) = graph else {
        eprintln!("error: the following arguments are required: graph");
        return ExitCode::from(1);
    };
    let root_path = root.unwrap_or_else(|| {
        graph_path
            .parent()
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| PathBuf::from("."))
    });

    match load_bound_graph(&graph_path, &root_path, None, true) {
        Err(error) => {
            let failure = CheckFailure::from_load_error(error);
            emit_check_failure_with_graph(&failure, &graph_path, output_json);
            ExitCode::from(1)
        }
        Ok(loaded) => {
            let diagnostics = loaded.diagnostics.clone();
            let result = preflight_bound_graph(&loaded.graph);
            if output_json {
                let errors = result.errors();
                let payload = json!({
                    "ok": result.ok,
                    "exitCode": if result.ok { 0 } else { 1 },
                    "graph": graph_path.display().to_string(),
                    "compiled": result.nodes.iter().filter(|report| report.status == "ok").count(),
                    "failed": errors.len(),
                    "nodes": result.nodes.iter().map(|report| report.to_json()).collect::<Vec<_>>(),
                    "diagnostics": diagnostics.iter().map(diagnostic_json).collect::<Vec<_>>(),
                    "error": if result.ok {
                        Value::Null
                    } else {
                        let first = errors[0];
                        json!({
                            "phase": "compile",
                            "message": result.error_summary(),
                            "nodeId": first.node_id,
                            "nodeName": first.node_name,
                            "type": first.error_type,
                            "traceback": Value::Null,
                        })
                    },
                });
                print_json(&payload);
            } else {
                let warnings: Vec<Diagnostic> = diagnostics
                    .iter()
                    .filter(|diagnostic| !diagnostic.is_error())
                    .cloned()
                    .collect();
                print_diagnostics(&warnings);
                let errors = result.errors();
                for report in &errors {
                    eprintln!(
                        "error: node '{}' ({}) [{}]: {}",
                        report.node_name,
                        report.node_id,
                        report.language.as_deref().unwrap_or("?"),
                        report.message.as_deref().unwrap_or("")
                    );
                }
                if result.ok {
                    let compiled = result
                        .nodes
                        .iter()
                        .filter(|report| report.status == "ok")
                        .count();
                    println!(
                        "Check passed: {} ({} node(s) compiled)",
                        graph_path.display(),
                        compiled
                    );
                } else {
                    eprintln!(
                        "Check failed: {} node(s) failed preflight.",
                        errors.len()
                    );
                }
            }
            if result.ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
    }
}

struct CheckFailure {
    phase: String,
    message: String,
    diagnostics: Vec<Diagnostic>,
}

impl CheckFailure {
    fn from_load_error(error: GraphLoadError) -> Self {
        Self {
            phase: error.phase.clone(),
            message: error.message.clone(),
            diagnostics: error.diagnostics,
        }
    }
}

fn emit_check_failure_with_graph(
    failure: &CheckFailure,
    graph_path: &PathBuf,
    output_json: bool,
) {
    if output_json {
        let payload = json!({
            "ok": false,
            "exitCode": 1,
            "graph": graph_path.display().to_string(),
            "compiled": 0,
            "failed": 0,
            "nodes": [],
            "diagnostics": failure.diagnostics.iter().map(diagnostic_json).collect::<Vec<_>>(),
            "error": {
                "phase": failure.phase,
                "message": failure.message,
                "nodeId": Value::Null,
                "nodeName": Value::Null,
                "type": Value::Null,
                "traceback": Value::Null,
            },
        });
        print_json(&payload);
        return;
    }
    let errors: Vec<Diagnostic> = failure
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.is_error())
        .cloned()
        .collect();
    if !errors.is_empty() {
        print_diagnostics(&errors);
    } else {
        eprintln!("error: {}", failure.message);
    }
}

fn run_check_node(args: &[String]) -> ExitCode {
    let mut catalog: Option<PathBuf> = None;
    let mut node_name: Option<String> = None;
    let mut output_json = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "--json" => output_json = true,
            "--node" => match parse_flag_value(args, &mut index, "--node") {
                Ok(value) => node_name = Some(value),
                Err(message) => {
                    eprintln!("error: {message}");
                    return ExitCode::from(1);
                }
            },
            "--help" | "-h" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            other if other.starts_with("--node=") => {
                node_name = Some(other["--node=".len()..].to_string());
            }
            other if other.starts_with('-') => {
                eprintln!("error: unrecognized argument: {other}");
                return ExitCode::from(1);
            }
            other => {
                if catalog.is_some() {
                    eprintln!("error: unrecognized argument: {other}");
                    return ExitCode::from(1);
                }
                catalog = Some(PathBuf::from(other));
            }
        }
        index += 1;
    }
    let (Some(catalog_path), Some(node_name)) = (catalog, node_name) else {
        eprintln!("error: catalog and --node are required");
        return ExitCode::from(1);
    };

    let spec = match load_catalog_node(&catalog_path, &node_name) {
        Ok(spec) => Some(spec),
        Err(error) => {
            emit_check_node_failure(
                &catalog_path,
                &node_name,
                None,
                &error.message,
                "CatalogError",
                output_json,
            );
            return ExitCode::from(1);
        }
    };
    let spec = spec.unwrap();
    match compile_script_node(&spec) {
        Err(error) => {
            emit_check_node_failure(
                &catalog_path,
                &node_name,
                error
                    .language
                    .clone()
                    .or_else(|| spec.language.clone()),
                &error.message,
                &error.error_type,
                output_json,
            );
            ExitCode::from(1)
        }
        Ok(artifact) => {
            if output_json {
                let payload = json!({
                    "ok": true,
                    "exitCode": 0,
                    "catalog": catalog_path.display().to_string(),
                    "nodeName": node_name,
                    "language": spec.language,
                    "status": "ok",
                    "artifactKind": artifact.artifact_kind,
                    "cacheKey": artifact.cache_key,
                    "message": Value::Null,
                    "errorType": Value::Null,
                });
                print_json(&payload);
            } else {
                println!(
                    "Node check passed: {} ({}, {})",
                    node_name,
                    spec.language.as_deref().unwrap_or("?"),
                    artifact.artifact_kind
                );
            }
            ExitCode::SUCCESS
        }
    }
}

fn emit_check_node_failure(
    catalog_path: &PathBuf,
    node_name: &str,
    language: Option<String>,
    message: &str,
    error_type: &str,
    output_json: bool,
) {
    if output_json {
        let payload = json!({
            "ok": false,
            "exitCode": 1,
            "catalog": catalog_path.display().to_string(),
            "nodeName": node_name,
            "language": language,
            "status": "error",
            "artifactKind": Value::Null,
            "cacheKey": Value::Null,
            "message": message,
            "errorType": error_type,
        });
        print_json(&payload);
    } else {
        eprintln!("error: {message}");
    }
}


struct RunArgs {
    graph: PathBuf,
    root: Option<PathBuf>,
    inputs: Vec<String>,
    max_steps: Option<u64>,
    timeout: Option<f64>,
    preflight: bool,
    trace_jsonl: bool,
    output_json: bool,
}

fn parse_run_args(args: &[String]) -> Result<RunArgs, String> {
    let mut graph: Option<PathBuf> = None;
    let mut root: Option<PathBuf> = None;
    let mut inputs = Vec::new();
    let mut max_steps = None;
    let mut timeout = None;
    let mut preflight = false;
    let mut trace_jsonl = false;
    let mut output_json = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "--json" => output_json = true,
            "--preflight" => preflight = true,
            "--trace-jsonl" => trace_jsonl = true,
            "--root" => root = Some(PathBuf::from(parse_flag_value(args, &mut index, "--root")?)),
            "--input" => inputs.push(parse_flag_value(args, &mut index, "--input")?),
            "--max-steps" => {
                let value = parse_flag_value(args, &mut index, "--max-steps")?;
                max_steps = Some(
                    value
                        .parse::<u64>()
                        .map_err(|_| format!("argument --max-steps: invalid int value: '{value}'"))?,
                );
            }
            "--timeout" => {
                let value = parse_flag_value(args, &mut index, "--timeout")?;
                timeout = Some(
                    value
                        .parse::<f64>()
                        .map_err(|_| format!("argument --timeout: invalid float value: '{value}'"))?,
                );
            }
            "--help" | "-h" => return Err("__help__".to_string()),
            other if other.starts_with("--root=") => {
                root = Some(PathBuf::from(&other["--root=".len()..]));
            }
            other if other.starts_with("--input=") => {
                inputs.push(other["--input=".len()..].to_string());
            }
            other if other.starts_with("--max-steps=") => {
                let value = &other["--max-steps=".len()..];
                max_steps = Some(
                    value
                        .parse::<u64>()
                        .map_err(|_| format!("argument --max-steps: invalid int value: '{value}'"))?,
                );
            }
            other if other.starts_with("--timeout=") => {
                let value = &other["--timeout=".len()..];
                timeout = Some(
                    value
                        .parse::<f64>()
                        .map_err(|_| format!("argument --timeout: invalid float value: '{value}'"))?,
                );
            }
            other if other.starts_with('-') => {
                return Err(format!("unrecognized argument: {other}"));
            }
            other => {
                if graph.is_some() {
                    return Err(format!("unrecognized argument: {other}"));
                }
                graph = Some(PathBuf::from(other));
            }
        }
        index += 1;
    }
    let Some(graph) = graph else {
        return Err("the following arguments are required: graph".to_string());
    };
    Ok(RunArgs {
        graph,
        root,
        inputs,
        max_steps,
        timeout,
        preflight,
        trace_jsonl,
        output_json,
    })
}

fn parse_run_inputs(raw_inputs: &[String]) -> Result<Vec<(String, saber_wire::CanonicalValue)>, String> {
    let mut values: Vec<(String, saber_wire::CanonicalValue)> = Vec::new();
    for raw in raw_inputs {
        let Some((name, raw_value)) = raw.split_once('=') else {
            return Err(format!("input must be NAME=VALUE: {raw:?}"));
        };
        let name = name.trim();
        if name.is_empty() {
            return Err(format!("input name cannot be empty: {raw:?}"));
        }
        if values.iter().any(|(existing, _)| existing == name) {
            return Err(format!("input '{name}' was supplied more than once"));
        }
        values.push((name.to_string(), parse_literal_value(raw_value)));
    }
    Ok(values)
}

fn ordered_inputs(
    graph: &saber_compiler::BoundGraph,
    supplied: &[(String, saber_wire::CanonicalValue)],
) -> Result<Vec<saber_wire::CanonicalValue>, String> {
    let start = graph
        .start_node()
        .ok_or_else(|| "validated graph has no start node".to_string())?;
    let mut bindings = start.data_outputs.clone();
    bindings.sort_by_key(|binding| binding.ordinal);
    let names: Vec<String> = bindings.iter().map(|binding| binding.name.clone()).collect();
    let mut unknown: Vec<&str> = supplied
        .iter()
        .map(|(name, _)| name.as_str())
        .filter(|name| !names.iter().any(|declared| declared == name))
        .collect();
    unknown.sort_unstable();
    if !unknown.is_empty() {
        let declared = if names.is_empty() {
            "(graph declares no inputs)".to_string()
        } else {
            format!(" (declared: {})", names.join(", "))
        };
        return Err(format!(
            "unknown graph input(s): {}{}",
            unknown.join(", "),
            declared
        ));
    }
    let missing: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| !supplied.iter().any(|(supplied, _)| supplied == name))
        .collect();
    if !missing.is_empty() {
        return Err(format!("missing graph input(s): {}", missing.join(", ")));
    }
    Ok(names
        .iter()
        .map(|name| {
            supplied
                .iter()
                .find(|(supplied, _)| supplied == name)
                .map(|(_, value)| value.clone())
                .unwrap()
        })
        .collect())
}

fn record_json(record: &saber_runtime::ExecutionRecord) -> Value {
    record.to_json()
}

fn runtime_warning_json(warning: &saber_runtime::RuntimeWarning) -> Value {
    warning.to_json()
}

fn emit_run_failure_json(
    phase: &str,
    message: &str,
    exit_code: i32,
    node_id: Option<&str>,
    node_name: Option<&str>,
    error_type: Option<&str>,
    traceback: Option<&str>,
    diagnostics: &[Diagnostic],
    stdout: &str,
    stderr: &str,
    records: &[saber_runtime::ExecutionRecord],
    warnings: &[saber_runtime::RuntimeWarning],
) -> ExitCode {
    let payload = json!({
        "ok": false,
        "exitCode": exit_code,
        "phase": phase,
        "message": message,
        "outputs": Value::Null,
        "stdout": stdout,
        "stderr": stderr,
        "diagnostics": diagnostics.iter().map(diagnostic_json).collect::<Vec<_>>(),
        "error": {
            "phase": phase,
            "message": message,
            "nodeId": node_id,
            "nodeName": node_name,
            "type": error_type,
            "traceback": traceback,
        },
        "records": records.iter().map(record_json).collect::<Vec<_>>(),
        "warnings": warnings.iter().map(runtime_warning_json).collect::<Vec<_>>(),
    });
    print_json(&payload);
    ExitCode::from(exit_code as u8)
}

fn run_run(args: &[String]) -> ExitCode {
    let parsed = match parse_run_args(args) {
        Ok(parsed) => parsed,
        Err(message) if message == "__help__" => {
            print_help();
            return ExitCode::SUCCESS;
        }
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(1);
        }
    };
    let root = parsed.root.clone().unwrap_or_else(|| {
        parsed
            .graph
            .parent()
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| PathBuf::from("."))
    });
    let supplied = match parse_run_inputs(&parsed.inputs) {
        Ok(values) => values,
        Err(message) => {
            if parsed.output_json {
                return emit_run_failure_json(
                    "input", &message, 1, None, None, None, None, &[], "", "", &[], &[],
                );
            }
            eprintln!("error: {message}");
            return ExitCode::from(1);
        }
    };
    let loaded = match load_bound_graph(&parsed.graph, &root, None, true) {
        Ok(loaded) => loaded,
        Err(error) => {
            let diagnostics = error.diagnostics.clone();
            if parsed.output_json {
                return emit_run_failure_json(
                    &error.phase,
                    &error.message,
                    1,
                    None,
                    None,
                    None,
                    None,
                    &diagnostics,
                    "",
                    "",
                    &[],
                    &[],
                );
            }
            let errors: Vec<&Diagnostic> =
                diagnostics.iter().filter(|d| d.is_error()).collect();
            if !errors.is_empty() {
                for diagnostic in errors {
                    eprintln!("{}", format_diagnostic(diagnostic));
                }
            } else {
                eprintln!("error: {}", error.message);
            }
            return ExitCode::from(1);
        }
    };
    let diagnostics = loaded.diagnostics.clone();
    let ordered = match ordered_inputs(&loaded.graph, &supplied) {
        Ok(values) => values,
        Err(message) => {
            if parsed.output_json {
                return emit_run_failure_json(
                    "input", &message, 1, None, None, None, None, &diagnostics, "", "", &[], &[],
                );
            }
            eprintln!("error: {message}");
            return ExitCode::from(1);
        }
    };
    if parsed.preflight {
        let result = preflight_bound_graph(&loaded.graph);
        if !result.ok {
            let first = result.errors()[0].clone();
            let message = format!(
                "preflight compilation failed: {}",
                result.error_summary()
            );
            if parsed.output_json {
                return emit_run_failure_json(
                    "compile",
                    &message,
                    1,
                    Some(&first.node_id),
                    Some(&first.node_name),
                    first.error_type.as_deref(),
                    None,
                    &diagnostics,
                    "",
                    "",
                    &[],
                    &[],
                );
            }
            eprintln!("error: {message}");
            return ExitCode::from(1);
        }
    }
    let warnings: Vec<Diagnostic> = diagnostics
        .iter()
        .filter(|diagnostic| !diagnostic.is_error())
        .cloned()
        .collect();
    let mut options = RunOptions::new();
    if let Some(max_steps) = parsed.max_steps {
        options = options.with_max_steps(max_steps);
    }
    if let Some(timeout) = parsed.timeout {
        if timeout < 0.0 || !timeout.is_finite() {
            let message = "--timeout must be a finite non-negative number";
            if parsed.output_json {
                return emit_run_failure_json(
                    "input", message, 1, None, None, None, None, &diagnostics, "", "", &[], &[],
                );
            }
            eprintln!("error: {message}");
            return ExitCode::from(1);
        }
        options = options.with_timeout(Duration::from_secs_f64(timeout));
    }
    if parsed.trace_jsonl {
        let callback = Arc::new(|event: &saber_runtime::ExecutionTraceEvent| {
            if let Ok(line) = serde_json::to_string(&event.to_json()) {
                let mut stderr = std::io::stderr().lock();
                let _ = writeln!(stderr, "{line}");
                let _ = stderr.flush();
            }
        });
        options = options.with_trace(callback);
    }
    if parsed.output_json {
        saber_runtime::output::enable_capture();
    } else {
        for diagnostic in &warnings {
            eprintln!("{}", format_diagnostic(diagnostic));
        }
    }
    let outcome: Result<RunResult, ExecutionError> =
        run_graph(&loaded.graph, &ordered, options);
    let (captured_stdout, captured_stderr) = if parsed.output_json {
        saber_runtime::output::disable_capture()
    } else {
        (String::new(), String::new())
    };
    match outcome {
        Ok(result) => {
            for warning in &result.warnings {
                eprintln!(
                    "warning: {}: {}",
                    warning.code, warning.message
                );
            }
            if parsed.output_json {
                let payload = json!({
                    "ok": true,
                    "exitCode": 0,
                    "outputs": result.output_object(),
                    "stdout": captured_stdout,
                    "stderr": captured_stderr,
                    "diagnostics": diagnostics.iter().map(diagnostic_json).collect::<Vec<_>>(),
                    "error": Value::Null,
                    "records": result.records.iter().map(record_json).collect::<Vec<_>>(),
                    "warnings": result.warnings.iter().map(runtime_warning_json).collect::<Vec<_>>(),
                });
                print_json(&payload);
            } else if !result.output_names.is_empty() {
                print_json(&result.output_object());
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            let compile_phase = error.original_type.as_deref() == Some("NodeCompileError");
            let phase = if compile_phase { "compile" } else { "runtime" };
            let exit_code = if compile_phase { 1 } else { 2 };
            if parsed.output_json {
                emit_run_failure_json(
                    phase,
                    &error.message,
                    exit_code,
                    error.node_id.as_deref(),
                    error.node_name.as_deref(),
                    error.original_type.as_deref(),
                    error.traceback.as_deref(),
                    &diagnostics,
                    &captured_stdout,
                    &captured_stderr,
                    &error.records,
                    &error.warnings,
                )
            } else {
                eprintln!("error: {}", error.message);
                if let Some(traceback) = &error.traceback {
                    eprint!("{traceback}");
                    if !traceback.ends_with('\n') {
                        eprintln!();
                    }
                }
                ExitCode::from(exit_code as u8)
            }
        }
    }
}


struct TestArgs {
    root: PathBuf,
    nodes: Vec<String>,
    timeout: f64,
    output_json: bool,
}

fn parse_test_args(args: &[String]) -> Result<TestArgs, String> {
    let mut root = PathBuf::from(".");
    let mut nodes = Vec::new();
    let mut timeout = 30.0_f64;
    let mut output_json = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "--json" => output_json = true,
            "--root" => {
                root = PathBuf::from(parse_flag_value(args, &mut index, "--root")?)
            }
            "--node" => nodes.push(parse_flag_value(args, &mut index, "--node")?),
            "--timeout" => {
                let value = parse_flag_value(args, &mut index, "--timeout")?;
                timeout = value
                    .parse::<f64>()
                    .map_err(|_| format!("argument --timeout: invalid float value: '{value}'"))?;
            }
            "--help" | "-h" => return Err("__help__".to_string()),
            other if other.starts_with("--root=") => {
                root = PathBuf::from(&other["--root=".len()..]);
            }
            other if other.starts_with("--node=") => {
                nodes.push(other["--node=".len()..].to_string());
            }
            other if other.starts_with("--timeout=") => {
                let value = &other["--timeout=".len()..];
                timeout = value
                    .parse::<f64>()
                    .map_err(|_| format!("argument --timeout: invalid float value: '{value}'"))?;
            }
            other if other.starts_with('-') => {
                return Err(format!("unrecognized argument: {other}"));
            }
            other => return Err(format!("unrecognized argument: {other}")),
        }
        index += 1;
    }
    Ok(TestArgs {
        root,
        nodes,
        timeout,
        output_json,
    })
}

fn run_test(args: &[String]) -> ExitCode {
    let parsed = match parse_test_args(args) {
        Ok(parsed) => parsed,
        Err(message) if message == "__help__" => {
            print_help();
            return ExitCode::SUCCESS;
        }
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(1);
        }
    };
    if parsed.timeout <= 0.0 || !parsed.timeout.is_finite() {
        eprintln!("error: --timeout must be positive");
        return ExitCode::from(1);
    }
    let worker = std::env::current_exe().ok();
    let report = saber_runtime::node_tests::run_test_suites(
        &parsed.root,
        Some(&parsed.nodes),
        parsed.timeout,
        worker.as_deref(),
    );
    let ok = report.get("ok").and_then(Value::as_bool).unwrap_or(false);
    if parsed.output_json {
        print_json(&report);
    } else {
        if let Some(errors) = report.get("errors").and_then(Value::as_array) {
            for error in errors {
                if let Some(text) = error.as_str() {
                    eprintln!("error: {text}");
                }
            }
        }
        let mut has_nodes = false;
        if let Some(nodes) = report.get("nodes").and_then(Value::as_array) {
            has_nodes = !nodes.is_empty();
            for suite in nodes {
                let status = suite
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("failed");
                let mark = if status == "passed" { "PASS" } else { "FAIL" };
                let node = suite
                    .get("node")
                    .and_then(Value::as_str)
                    .unwrap_or("?");
                let duration = suite
                    .get("durationMs")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                println!("{mark} {node} ({duration:.1} ms)");
                if let Some(message) = suite
                    .get("message")
                    .and_then(Value::as_str)
                    .filter(|message| !message.is_empty())
                {
                    println!("  {message}");
                }
                if let Some(cases) = suite.get("cases").and_then(Value::as_array) {
                    for case in cases {
                        let case_status = case
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("failed");
                        let case_mark = if case_status == "passed" { "ok" } else { "fail" };
                        let name = case.get("name").and_then(Value::as_str).unwrap_or("?");
                        println!("  [{case_mark}] {name}");
                        if let Some(message) = case
                            .get("message")
                            .and_then(Value::as_str)
                            .filter(|message| !message.is_empty())
                        {
                            println!("    {message}");
                        }
                    }
                }
            }
        }
        let has_errors = report
            .get("errors")
            .and_then(Value::as_array)
            .map(|errors| !errors.is_empty())
            .unwrap_or(false);
        if !has_nodes && !has_errors {
            println!("No node tests found.");
        }
        println!("{}", if ok { "Tests passed." } else { "Tests failed." });
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn run_test_worker(args: &[String]) -> ExitCode {
    let mut root: Option<PathBuf> = None;
    let mut catalog: Option<PathBuf> = None;
    let mut tests: Option<PathBuf> = None;
    let mut node: Option<String> = None;
    let mut result_file: Option<PathBuf> = None;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let parse = |target: &mut Option<String>, name: &str, index: &mut usize| -> Result<(), String> {
            let value = parse_flag_value(args, index, name)?;
            *target = Some(value);
            Ok(())
        };
        let handled = match arg.as_str() {
            "--root" => {
                let mut value = None;
                if let Err(message) = parse(&mut value, "--root", &mut index) {
                    eprintln!("error: {message}");
                    return ExitCode::from(1);
                }
                root = value.map(PathBuf::from);
                true
            }
            "--catalog" => {
                let mut value = None;
                if let Err(message) = parse(&mut value, "--catalog", &mut index) {
                    eprintln!("error: {message}");
                    return ExitCode::from(1);
                }
                catalog = value.map(PathBuf::from);
                true
            }
            "--tests" => {
                let mut value = None;
                if let Err(message) = parse(&mut value, "--tests", &mut index) {
                    eprintln!("error: {message}");
                    return ExitCode::from(1);
                }
                tests = value.map(PathBuf::from);
                true
            }
            "--node" => {
                let mut value = None;
                if let Err(message) = parse(&mut value, "--node", &mut index) {
                    eprintln!("error: {message}");
                    return ExitCode::from(1);
                }
                node = value;
                true
            }
            "--result-file" => {
                let mut value = None;
                if let Err(message) = parse(&mut value, "--result-file", &mut index) {
                    eprintln!("error: {message}");
                    return ExitCode::from(1);
                }
                result_file = value.map(PathBuf::from);
                true
            }
            other if other.starts_with("--root=") => {
                root = Some(PathBuf::from(&other["--root=".len()..]));
                true
            }
            other if other.starts_with("--catalog=") => {
                catalog = Some(PathBuf::from(&other["--catalog=".len()..]));
                true
            }
            other if other.starts_with("--tests=") => {
                tests = Some(PathBuf::from(&other["--tests=".len()..]));
                true
            }
            other if other.starts_with("--node=") => {
                node = Some(other["--node=".len()..].to_string());
                true
            }
            other if other.starts_with("--result-file=") => {
                result_file = Some(PathBuf::from(&other["--result-file=".len()..]));
                true
            }
            _ => false,
        };
        if !handled {
            eprintln!("error: unrecognized argument: {arg}");
            return ExitCode::from(1);
        }
        index += 1;
    }
    let (Some(root), Some(catalog), Some(tests), Some(node), Some(result_file)) =
        (root, catalog, tests, node, result_file)
    else {
        eprintln!("error: root, catalog, tests, node, and result-file are required");
        return ExitCode::from(1);
    };
    let report =
        saber_runtime::node_tests::run_node_suite(&root, &catalog, &tests, &node);
    match serde_json::to_string_pretty(&report) {
        Ok(text) => {
            if let Err(error) = std::fs::write(&result_file, format!("{text}\n")) {
                eprintln!("error: cannot write result file: {error}");
                return ExitCode::from(1);
            }
        }
        Err(error) => {
            eprintln!("error: cannot serialize result: {error}");
            return ExitCode::from(1);
        }
    }
    if report.get("status").and_then(Value::as_str) == Some("passed") {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((command, rest)) = args.split_first() else {
        print_help();
        return ExitCode::from(2);
    };
    match command.as_str() {
        "check" => run_check(rest),
        "check-node" => run_check_node(rest),
        "--help" | "-h" | "help" => {
            print_help();
            ExitCode::SUCCESS
        }
        "run" => run_run(rest),
        "test" => run_test(rest),
        "__test-worker" => run_test_worker(rest),
        other => {
            eprintln!("error: unknown command: {other}");
            ExitCode::from(1)
        }
    }
}
