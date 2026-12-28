//! `saber run` command implementation and run failure/JSON reporting.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use saber_compiler::{load_bound_graph, preflight_bound_graph, Diagnostic};
use saber_runtime::{parse_literal_value, run_graph, ExecutionError, RunOptions, RunResult};

use crate::common::*;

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
                max_steps =
                    Some(value.parse::<u64>().map_err(|_| {
                        format!("argument --max-steps: invalid int value: '{value}'")
                    })?);
            }
            "--timeout" => {
                let value = parse_flag_value(args, &mut index, "--timeout")?;
                timeout =
                    Some(value.parse::<f64>().map_err(|_| {
                        format!("argument --timeout: invalid float value: '{value}'")
                    })?);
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
                max_steps =
                    Some(value.parse::<u64>().map_err(|_| {
                        format!("argument --max-steps: invalid int value: '{value}'")
                    })?);
            }
            other if other.starts_with("--timeout=") => {
                let value = &other["--timeout=".len()..];
                timeout =
                    Some(value.parse::<f64>().map_err(|_| {
                        format!("argument --timeout: invalid float value: '{value}'")
                    })?);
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

fn parse_run_inputs(
    raw_inputs: &[String],
) -> Result<Vec<(String, saber_wire::CanonicalValue)>, String> {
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
    let names: Vec<String> = bindings
        .iter()
        .map(|binding| binding.name.clone())
        .collect();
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

#[allow(clippy::too_many_arguments)]
fn emit_run_failure_json(
    phase: &str,
    message: &str,
    exit_code: i32,
    node_id: Option<&str>,
    node_name: Option<&str>,
    error_type: Option<&str>,
    traceback: Option<&str>,
    structured: Option<&saber_runtime::StructuredError>,
    diagnostics: &[Diagnostic],
    stdout: &str,
    stderr: &str,
    records: &[saber_runtime::ExecutionRecord],
    warnings: &[saber_runtime::RuntimeWarning],
    duration_ms: Option<f64>,
) -> ExitCode {
    let structured_json = structured
        .map(|error| error.to_json())
        .unwrap_or(Value::Null);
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
            "category": structured_json.get("category").cloned().unwrap_or(Value::Null),
            "code": structured_json.get("code").cloned().unwrap_or(Value::Null),
            "blame": structured_json.get("blame").cloned().unwrap_or(Value::Null),
            "details": structured_json.get("details").cloned().unwrap_or(Value::Null),
        },
        "records": records.iter().map(record_json).collect::<Vec<_>>(),
        "warnings": warnings.iter().map(runtime_warning_json).collect::<Vec<_>>(),
        "durationMs": duration_ms,
    });
    print_json(&payload);
    ExitCode::from(exit_code as u8)
}

pub(crate) fn run_run(args: &[String]) -> ExitCode {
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
                    "input",
                    &message,
                    1,
                    None,
                    None,
                    None,
                    None,
                    None,
                    &[],
                    "",
                    "",
                    &[],
                    &[],
                    None,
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
                    None,
                    &diagnostics,
                    "",
                    "",
                    &[],
                    &[],
                    None,
                );
            }
            let errors: Vec<&Diagnostic> = diagnostics.iter().filter(|d| d.is_error()).collect();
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
                    "input",
                    &message,
                    1,
                    None,
                    None,
                    None,
                    None,
                    None,
                    &diagnostics,
                    "",
                    "",
                    &[],
                    &[],
                    None,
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
            let message = format!("preflight compilation failed: {}", result.error_summary());
            if parsed.output_json {
                return emit_run_failure_json(
                    "compile",
                    &message,
                    1,
                    Some(&first.node_id),
                    Some(&first.node_name),
                    first.error_type.as_deref(),
                    None,
                    None,
                    &diagnostics,
                    "",
                    "",
                    &[],
                    &[],
                    None,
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
                    "input",
                    message,
                    1,
                    None,
                    None,
                    None,
                    None,
                    None,
                    &diagnostics,
                    "",
                    "",
                    &[],
                    &[],
                    None,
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
    let outcome: Result<RunResult, ExecutionError> = run_graph(&loaded.graph, &ordered, options);
    let (captured_stdout, captured_stderr) = if parsed.output_json {
        saber_runtime::output::disable_capture()
    } else {
        (String::new(), String::new())
    };
    match outcome {
        Ok(result) => {
            for warning in &result.warnings {
                eprintln!("warning: {}: {}", warning.code, warning.message);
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
                    "durationMs": result.duration_ms,
                });
                print_json(&payload);
            } else {
                if !result.output_names.is_empty() {
                    print_json(&result.output_object());
                }
                if !parsed.trace_jsonl {
                    eprintln!("Execution time: {:.3} ms", result.duration_ms);
                }
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            let compile_phase = error.original_type.as_deref() == Some("NodeCompileError");
            let phase = if compile_phase { "compile" } else { "runtime" };
            let exit_code = if compile_phase { 1 } else { 2 };
            if parsed.output_json {
                let structured = error.structured_error();
                emit_run_failure_json(
                    phase,
                    &error.message,
                    exit_code,
                    error.node_id.as_deref(),
                    error.node_name.as_deref(),
                    error.original_type.as_deref(),
                    error.traceback.as_deref(),
                    Some(&structured),
                    &diagnostics,
                    &captured_stdout,
                    &captured_stderr,
                    &error.records,
                    &error.warnings,
                    Some(error.duration_ms),
                )
            } else {
                eprintln!("error: {}", error.message);
                if let Some(traceback) = &error.traceback {
                    eprint!("{traceback}");
                    if !traceback.ends_with('\n') {
                        eprintln!();
                    }
                }
                if !parsed.trace_jsonl {
                    eprintln!("Execution time: {:.3} ms", error.duration_ms);
                }
                ExitCode::from(exit_code as u8)
            }
        }
    }
}
