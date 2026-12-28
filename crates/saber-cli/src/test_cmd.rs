//! `saber test` and internal test-worker command implementations.

use std::path::PathBuf;
use std::process::ExitCode;

use serde_json::Value;

use crate::common::*;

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
            "--root" => root = PathBuf::from(parse_flag_value(args, &mut index, "--root")?),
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

pub(crate) fn run_test(args: &[String]) -> ExitCode {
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
                let node = suite.get("node").and_then(Value::as_str).unwrap_or("?");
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
                        let case_mark = if case_status == "passed" {
                            "ok"
                        } else {
                            "fail"
                        };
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

pub(crate) fn run_test_worker(args: &[String]) -> ExitCode {
    let mut root: Option<PathBuf> = None;
    let mut catalog: Option<PathBuf> = None;
    let mut tests: Option<PathBuf> = None;
    let mut node: Option<String> = None;
    let mut result_file: Option<PathBuf> = None;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let parse =
            |target: &mut Option<String>, name: &str, index: &mut usize| -> Result<(), String> {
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
    let report = saber_runtime::node_tests::run_node_suite(&root, &catalog, &tests, &node);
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
