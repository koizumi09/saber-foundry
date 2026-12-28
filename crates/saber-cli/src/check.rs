//! `saber check` and `saber check-node` command implementations.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{json, Value};

use saber_compiler::{
    compile_script_node, load_bound_graph, load_catalog_node, preflight_bound_graph,
    Diagnostic, GraphLoadError, NodeKind,
};

use crate::common::*;

pub(crate) fn run_check(args: &[String]) -> ExitCode {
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
    graph_path: &Path,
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

pub(crate) fn run_check_node(args: &[String]) -> ExitCode {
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
    if spec.kind == NodeKind::Primitive {
        if output_json {
            let payload = json!({
                "ok": true,
                "exitCode": 0,
                "catalog": catalog_path.display().to_string(),
                "nodeName": node_name,
                "language": Value::Null,
                "status": "ok",
                "artifactKind": "primitive",
                "cacheKey": Value::Null,
                "message": Value::Null,
                "errorType": Value::Null,
            });
            print_json(&payload);
        } else {
            println!("Node check passed: {} (primitive, primitive)", node_name);
        }
        return ExitCode::SUCCESS;
    }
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
    catalog_path: &Path,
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


