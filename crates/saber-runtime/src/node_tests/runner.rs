//! Running `.tests` suites in isolated worker processes.

use super::*;

struct SetupFailure {
    message: String,
}

struct InvocationFailure {
    message: String,
    exception_type: Option<String>,
}

enum InvokeError {
    Setup(String),
    Invocation(InvocationFailure),
}

fn invoke_script(
    spec: &NodeSpec,
    pool: &mut WorkerPool,
    inputs: &[CanonicalValue],
) -> Result<Vec<CanonicalValue>, InvokeError> {
    match pool.invoke_script_node(spec, inputs, &Default::default()) {
        Ok(outputs) => Ok(outputs),
        Err(error) => Err(map_node_error(error)),
    }
}

fn map_node_error(error: NodeRuntimeError) -> InvokeError {
    match error.kind {
        NodeErrorKind::Compile | NodeErrorKind::Setup => InvokeError::Setup(error.message),
        NodeErrorKind::Payload => InvokeError::Invocation(InvocationFailure {
            message: format!("{}: {}", error.error_type, error.message),
            exception_type: Some(error.error_type),
        }),
        NodeErrorKind::Invocation => {
            let detail = error
                .original_message
                .clone()
                .unwrap_or_else(|| error.message.clone());
            InvokeError::Invocation(InvocationFailure {
                message: format!("{}: {}", error.error_type, detail),
                exception_type: Some(error.error_type),
            })
        }
        NodeErrorKind::Protocol | NodeErrorKind::Timeout | NodeErrorKind::Cancelled => {
            let detail = error
                .original_message
                .clone()
                .unwrap_or_else(|| error.message.clone());
            InvokeError::Invocation(InvocationFailure {
                message: format!("{}: {}", error.error_type, detail),
                exception_type: Some(error.error_type),
            })
        }
    }
}

fn build_inner_graph(
    spec: &NodeSpec,
    root: &Path,
) -> Result<saber_compiler::BoundGraph, SetupFailure> {
    let Some(graph_path) = &spec.graph else {
        return Err(SetupFailure {
            message: format!("graph node '{}' has no graph path", spec.name),
        });
    };
    let signature = GraphSignature {
        inputs: spec.inputs.clone(),
        outputs: spec.outputs.clone(),
    };
    match load_bound_graph(graph_path, root, Some(signature), false) {
        Ok(loaded) => Ok(loaded.graph),
        Err(exc) => {
            let details = exc
                .errors()
                .iter()
                .map(|diagnostic| format!("{}: {}", diagnostic.code, diagnostic.message))
                .collect::<Vec<_>>()
                .join("; ");
            Err(SetupFailure {
                message: format!(
                    "graph node '{}': {}",
                    spec.name,
                    if details.is_empty() {
                        exc.message
                    } else {
                        details
                    }
                ),
            })
        }
    }
}

fn invoke_node(
    spec: &NodeSpec,
    root: &Path,
    pool: &mut WorkerPool,
    inputs: &[CanonicalValue],
) -> Result<Vec<JsonValue>, InvokeError> {
    if spec.is_graph() {
        let inner =
            build_inner_graph(spec, root).map_err(|failure| InvokeError::Setup(failure.message))?;
        let result = run_graph(&inner, inputs, RunOptions::new()).map_err(|exc| {
            InvokeError::Invocation(InvocationFailure {
                message: exc.message.clone(),
                exception_type: Some(
                    exc.original_type
                        .clone()
                        .unwrap_or_else(|| "ExecutionError".to_string()),
                ),
            })
        })?;
        if result.outputs.len() != spec.outputs.len() {
            return Err(InvokeError::Invocation(InvocationFailure {
                message: format!(
                    "graph returned {} value(s) but catalog declares {} outputs",
                    result.outputs.len(),
                    spec.outputs.len()
                ),
                exception_type: None,
            }));
        }
        return Ok(result.outputs);
    }
    let outputs = invoke_script(spec, pool, inputs)?;
    Ok(outputs.iter().map(canonical_to_json).collect())
}

fn strict_equal(actual: &JsonValue, expected: &JsonValue) -> bool {
    match (actual, expected) {
        (JsonValue::Null, JsonValue::Null) => true,
        (JsonValue::Bool(a), JsonValue::Bool(b)) => a == b,
        (JsonValue::Number(a), JsonValue::Number(b)) => {
            let a_float = a.is_f64();
            let b_float = b.is_f64();
            if a_float != b_float {
                return false;
            }
            if a_float {
                match (a.as_f64(), b.as_f64()) {
                    (Some(a), Some(b)) => a == b || (a.is_nan() && b.is_nan()),
                    _ => false,
                }
            } else {
                match (a.as_i64(), b.as_i64()) {
                    (Some(a), Some(b)) => a == b,
                    _ => match (a.as_u64(), b.as_u64()) {
                        (Some(a), Some(b)) => a == b,
                        _ => false,
                    },
                }
            }
        }
        (JsonValue::String(a), JsonValue::String(b)) => a == b,
        (JsonValue::Array(a), JsonValue::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| strict_equal(a, b))
        }
        (JsonValue::Object(a), JsonValue::Object(b)) => {
            a.len() == b.len()
                && a.iter().all(|(key, value)| {
                    b.get(key)
                        .map(|other| strict_equal(value, other))
                        .unwrap_or(false)
                })
        }
        _ => false,
    }
}

fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

fn type_contains_type_param(spec: &saber_wire::TypeSpec, params: &[String]) -> bool {
    match spec {
        saber_wire::TypeSpec::Nominal { name, args } => {
            (args.is_empty() && params.iter().any(|param| param == name))
                || args.iter().any(|arg| type_contains_type_param(arg, params))
        }
        saber_wire::TypeSpec::List(item) | saber_wire::TypeSpec::Map(item) => {
            type_contains_type_param(item, params)
        }
        _ => false,
    }
}

fn coercion_failure(
    node_spec: &NodeSpec,
    pin: &PinSpec,
    value: &JsonValue,
) -> Result<CanonicalValue, InvokeError> {
    let path = format!("input '{}'", pin.name);
    let schema = saber_schema::TypeSystemIndex::shared();
    let parsed = saber_wire::TypeSpec::parse_in_context(
        pin.type_name.trim(),
        schema,
        &node_spec.type_context(),
    )
    .or_else(|_| parse_type(pin.type_name.trim()))
    .map_err(|exc| {
        InvokeError::Setup(format!(
            "node has an unsupported pin type for '{}': {}",
            pin.name, exc
        ))
    })?;
    let decode = |ty: &saber_wire::TypeSpec| {
        coerce_json_value(value, ty, &path).map_err(|exc| {
            InvokeError::Invocation(InvocationFailure {
                message: format!("{}: {}", exc.exception_type, exc.message),
                exception_type: Some(exc.exception_type),
            })
        })
    };
    if type_contains_type_param(&parsed, &node_spec.type_params) {
        // Generic pins are only concrete after monomorphization; decode the
        // JSON shape as the dynamic Value boundary for the in-process runner.
        return decode(&saber_wire::TypeSpec::Value);
    }
    if parsed.contains_nominal() {
        let raw = decode(&saber_wire::TypeSpec::Value)?;
        return node_spec
            .types
            .coerce_value(&raw, &parsed, &path)
            .map_err(|exc| {
                InvokeError::Invocation(InvocationFailure {
                    message: format!("TypeError: {}", exc.message),
                    exception_type: Some("TypeError".to_string()),
                })
            });
    }
    decode(&parsed)
}

fn resolve_inputs(spec: &NodeSpec, case: &TestCase) -> Result<Vec<CanonicalValue>, InvokeError> {
    let mut inputs = Vec::with_capacity(spec.inputs.len());
    for pin in &spec.inputs {
        if let Some(value) = case.inputs.get(&pin.name) {
            inputs.push(coercion_failure(spec, pin, value)?);
        } else if let Some(default) = &pin.default {
            inputs.push(default.clone());
        } else {
            return Err(InvokeError::Setup(format!(
                "node '{}' input '{}' has no value or default",
                spec.name, pin.name
            )));
        }
    }
    Ok(inputs)
}

fn outputs_object(spec: &NodeSpec, outputs: &[JsonValue]) -> JsonValue {
    let mut object = Map::new();
    for (pin, value) in spec.outputs.iter().zip(outputs.iter()) {
        object.insert(pin.name.clone(), value.clone());
    }
    JsonValue::Object(object)
}

fn run_case(root: &Path, spec: &NodeSpec, pool: &mut WorkerPool, case: &TestCase) -> JsonValue {
    let started = Instant::now();
    let expected_outputs = case
        .outputs
        .as_ref()
        .map(|outputs| JsonValue::Object(outputs.clone()));
    let mut result = Map::new();
    result.insert("name".to_string(), JsonValue::String(case.name.clone()));
    result.insert(
        "status".to_string(),
        JsonValue::String("failed".to_string()),
    );
    result.insert(
        "expected".to_string(),
        expected_outputs.clone().unwrap_or(JsonValue::Null),
    );
    result.insert("actual".to_string(), JsonValue::Null);
    result.insert("message".to_string(), JsonValue::Null);

    let outcome = (|| -> Result<(), InvokeError> {
        let mut invoke = || -> Result<Vec<JsonValue>, InvokeError> {
            let inputs = resolve_inputs(spec, case)?;
            invoke_node(spec, root, pool, &inputs)
        };
        if let Some(expected) = &expected_outputs {
            let outputs = invoke()?;
            let actual = outputs_object(spec, &outputs);
            result.insert("actual".to_string(), actual.clone());
            if strict_equal(&actual, expected) {
                result.insert(
                    "status".to_string(),
                    JsonValue::String("passed".to_string()),
                );
                result.insert("message".to_string(), JsonValue::Null);
            } else {
                result.insert(
                    "message".to_string(),
                    JsonValue::String(format!(
                        "output mismatch: expected {}, got {}",
                        saber_wire::repr::py_repr_json(expected),
                        saber_wire::repr::py_repr_json(&actual)
                    )),
                );
            }
            return Ok(());
        }

        let expectation = case.raises.clone().unwrap_or(RaiseExpectation {
            type_name: None,
            message_contains: None,
        });
        match invoke() {
            Err(InvokeError::Invocation(failure)) => {
                let actual_type = failure.exception_type.clone();
                let message = failure.message.clone();
                if case.raises.is_some() {
                    if let Some(expected_type) = &expectation.type_name {
                        if actual_type.as_deref() != Some(expected_type.as_str()) {
                            result.insert(
                                "message".to_string(),
                                JsonValue::String(format!(
                                    "expected {}, got {}: {}",
                                    expected_type,
                                    actual_type.as_deref().unwrap_or("error"),
                                    message
                                )),
                            );
                            return Ok(());
                        }
                    }
                    if let Some(needle) = &expectation.message_contains {
                        if !message.contains(needle) {
                            result.insert(
                                "message".to_string(),
                                JsonValue::String(format!(
                                    "expected error message containing {}, got {}",
                                    saber_wire::repr::py_repr_string(needle),
                                    saber_wire::repr::py_repr_string(&message)
                                )),
                            );
                            return Ok(());
                        }
                    }
                    result.insert(
                        "status".to_string(),
                        JsonValue::String("passed".to_string()),
                    );
                    result.insert("actual".to_string(), JsonValue::Null);
                    result.insert("message".to_string(), JsonValue::Null);
                } else {
                    let needle = case
                        .error
                        .as_ref()
                        .and_then(|expectation| expectation.message_contains.clone());
                    if let Some(needle) = needle {
                        if !needle.is_empty() && !message.contains(&needle) {
                            result.insert(
                                "message".to_string(),
                                JsonValue::String(format!(
                                    "expected error-pin message containing {}, got {}",
                                    saber_wire::repr::py_repr_string(&needle),
                                    saber_wire::repr::py_repr_string(&message)
                                )),
                            );
                            return Ok(());
                        }
                    }
                    result.insert(
                        "status".to_string(),
                        JsonValue::String("passed".to_string()),
                    );
                    result.insert("actual".to_string(), JsonValue::Null);
                    result.insert("message".to_string(), JsonValue::Null);
                }
                Ok(())
            }
            Err(InvokeError::Setup(message)) => Err(InvokeError::Setup(message)),
            Ok(outputs) => {
                let actual = outputs_object(spec, &outputs);
                result.insert("actual".to_string(), actual.clone());
                let message = if case.raises.is_some() {
                    format!(
                        "expected {}, got result {}",
                        expectation.type_name.as_deref().unwrap_or("an exception"),
                        saber_wire::repr::py_repr_json(&actual)
                    )
                } else {
                    format!(
                        "expected error-pin failure, got result {}",
                        saber_wire::repr::py_repr_json(&actual)
                    )
                };
                result.insert("message".to_string(), JsonValue::String(message));
                Ok(())
            }
        }
    })();

    match outcome {
        Ok(()) => {}
        Err(InvokeError::Setup(message)) => {
            result.insert("message".to_string(), JsonValue::String(message));
            result.insert("setupError".to_string(), JsonValue::Bool(true));
        }
        Err(InvokeError::Invocation(failure)) => {
            result.insert("message".to_string(), JsonValue::String(failure.message));
        }
    }
    result.insert(
        "durationMs".to_string(),
        JsonValue::from(round3(started.elapsed().as_secs_f64() * 1000.0)),
    );
    JsonValue::Object(result)
}

fn base_suite_report(
    catalog_path: &Path,
    tests_path: &Path,
    node_name: &str,
) -> Map<String, JsonValue> {
    let mut report = Map::new();
    report.insert("node".to_string(), JsonValue::String(node_name.to_string()));
    report.insert(
        "catalog".to_string(),
        JsonValue::String(catalog_path.display().to_string()),
    );
    report.insert(
        "testsFile".to_string(),
        JsonValue::String(tests_path.display().to_string()),
    );
    report.insert(
        "status".to_string(),
        JsonValue::String("failed".to_string()),
    );
    report.insert("cases".to_string(), JsonValue::Array(Vec::new()));
    report.insert("message".to_string(), JsonValue::Null);
    report.insert("durationMs".to_string(), JsonValue::from(0.0));
    report
}

fn set_suite_error(report: &mut Map<String, JsonValue>, message: String) {
    report.insert("message".to_string(), JsonValue::String(message));
}

/// Run one node's test suite in the current process and return its report.
pub fn run_node_suite(
    root: &Path,
    catalog_path: &Path,
    tests_path: &Path,
    node_name: &str,
) -> JsonValue {
    let started = Instant::now();
    let mut report = base_suite_report(catalog_path, tests_path, node_name);
    let outcome: Result<(), String> = (|| {
        consume_catalog_fragments(root).map_err(|exc: CatalogError| exc.to_string())?;
        let catalog = load_catalog(catalog_path).map_err(|exc| exc.to_string())?;
        let Some(spec) = catalog.nodes.get(node_name) else {
            return Err(TestsError::new(format!(
                "{}: node '{}' is not defined in this catalog",
                catalog_path.display(),
                node_name
            ))
            .to_string());
        };
        let tests_by_node = load_tests_file(tests_path).map_err(|exc| exc.to_string())?;
        let Some(cases) = tests_by_node.get(node_name) else {
            return Err(TestsError::new(format!(
                "{}: no tests for node '{}'",
                tests_path.display(),
                node_name
            ))
            .to_string());
        };
        for case in cases {
            validate_case_pins(case, spec, tests_path, node_name).map_err(|exc| exc.to_string())?;
        }
        let mut pool = WorkerPool::new();
        let mut case_reports = Vec::with_capacity(cases.len());
        for case in cases {
            case_reports.push(run_case(root, spec, &mut pool, case));
        }
        let all_passed = case_reports.iter().all(|case| {
            case.get("status")
                .and_then(JsonValue::as_str)
                .map(|status| status == "passed")
                .unwrap_or(false)
        });
        report.insert("cases".to_string(), JsonValue::Array(case_reports));
        report.insert(
            "status".to_string(),
            JsonValue::String(if all_passed { "passed" } else { "failed" }.to_string()),
        );
        Ok(())
    })();
    if let Err(message) = outcome {
        set_suite_error(&mut report, message);
    }
    report.insert(
        "durationMs".to_string(),
        JsonValue::from(round3(started.elapsed().as_secs_f64() * 1000.0)),
    );
    JsonValue::Object(report)
}

fn timeout_label(seconds: f64) -> String {
    if seconds.fract() == 0.0 {
        format!("{}", seconds as i64)
    } else {
        format!("{seconds}")
    }
}

fn attach_output(report: &mut Map<String, JsonValue>, stdout: String, stderr: String) {
    report
        .entry("stdout".to_string())
        .or_insert(JsonValue::String(stdout));
    report
        .entry("stderr".to_string())
        .or_insert(JsonValue::String(stderr));
}

/// Run a suite in a fresh worker process with a timeout.
///
/// `worker_exe` is expected to accept the internal `__test-worker` arguments
/// used by the `saber` CLI. When `None`, the suite runs in-process.
pub fn run_suite_isolated(
    descriptor: &SuiteDescriptor,
    timeout_seconds: f64,
    worker_exe: Option<&Path>,
) -> JsonValue {
    let Some(worker_exe) = worker_exe else {
        return run_node_suite(
            &descriptor.root,
            &descriptor.catalog_path,
            &descriptor.tests_path,
            &descriptor.node_name,
        );
    };
    let unique = format!(
        "saber-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    );
    let tmp = std::env::temp_dir().join(unique);
    let _ = fs::create_dir_all(&tmp);
    let result_path = tmp.join("result.json");
    let started = Instant::now();

    let mut command = std::process::Command::new(worker_exe);
    command
        .arg("__test-worker")
        .arg("--root")
        .arg(&descriptor.root)
        .arg("--catalog")
        .arg(&descriptor.catalog_path)
        .arg("--tests")
        .arg(&descriptor.tests_path)
        .arg("--node")
        .arg(&descriptor.node_name)
        .arg("--result-file")
        .arg(&result_path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        extern "C" {
            fn setpgid(pid: i32, pgid: i32) -> i32;
        }
        unsafe {
            command.pre_exec(|| {
                setpgid(0, 0);
                Ok(())
            });
        }
    }

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(exc) => {
            let _ = fs::remove_dir_all(&tmp);
            let mut report = base_suite_report(
                &descriptor.catalog_path,
                &descriptor.tests_path,
                &descriptor.node_name,
            );
            set_suite_error(&mut report, format!("failed to start test worker: {exc}"));
            report.insert(
                "durationMs".to_string(),
                JsonValue::from(round3(started.elapsed().as_secs_f64() * 1000.0)),
            );
            report.insert("stdout".to_string(), JsonValue::String(String::new()));
            report.insert("stderr".to_string(), JsonValue::String(String::new()));
            return JsonValue::Object(report);
        }
    };

    let stdout_handle = child.stdout.take().map(|mut stream| {
        std::thread::spawn(move || {
            use std::io::Read;
            let mut bytes = Vec::new();
            let _ = stream.read_to_end(&mut bytes);
            bytes
        })
    });
    let stderr_handle = child.stderr.take().map(|mut stream| {
        std::thread::spawn(move || {
            use std::io::Read;
            let mut bytes = Vec::new();
            let _ = stream.read_to_end(&mut bytes);
            bytes
        })
    });

    let deadline = started + std::time::Duration::from_secs_f64(timeout_seconds.max(0.0));
    let mut timed_out = false;
    let mut exit_code: Option<i32> = None;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_code = status.code();
                break;
            }
            Ok(None) => {}
            Err(_) => break,
        }
        if Instant::now() >= deadline {
            timed_out = true;
            #[cfg(unix)]
            {
                extern "C" {
                    fn kill(pid: i32, sig: i32) -> i32;
                }
                let pid = child.id() as i32;
                unsafe {
                    if pid > 0 {
                        kill(-pid, 9);
                    }
                }
            }
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let stdout = stdout_handle
        .and_then(|handle| handle.join().ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).to_string())
        .unwrap_or_default();
    let stderr = stderr_handle
        .and_then(|handle| handle.join().ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).to_string())
        .unwrap_or_default();

    if timed_out {
        let _ = fs::remove_dir_all(&tmp);
        let mut report = base_suite_report(
            &descriptor.catalog_path,
            &descriptor.tests_path,
            &descriptor.node_name,
        );
        set_suite_error(
            &mut report,
            format!(
                "test suite timed out after {}s",
                timeout_label(timeout_seconds)
            ),
        );
        report.insert(
            "durationMs".to_string(),
            JsonValue::from(round3(started.elapsed().as_secs_f64() * 1000.0)),
        );
        report.insert("stdout".to_string(), JsonValue::String(stdout));
        report.insert("stderr".to_string(), JsonValue::String(stderr));
        return JsonValue::Object(report);
    }

    let mut final_report: Option<Map<String, JsonValue>> = None;
    let mut parse_error = None;
    if result_path.is_file() {
        match fs::read_to_string(&result_path) {
            Ok(text) => match serde_json::from_str::<JsonValue>(&text) {
                Ok(JsonValue::Object(object)) => final_report = Some(object),
                Ok(_) => {
                    parse_error = Some("tests worker result must be a JSON object".to_string())
                }
                Err(exc) => parse_error = Some(exc.to_string()),
            },
            Err(exc) => parse_error = Some(exc.to_string()),
        }
    }
    let _ = fs::remove_dir_all(&tmp);
    if let Some(mut report) = final_report {
        attach_output(&mut report, stdout, stderr);
        return JsonValue::Object(report);
    }
    let message = if let Some(parse_error) = parse_error {
        format!("invalid test worker result: {parse_error}")
    } else {
        format!(
            "test worker exited with code {} without a result",
            exit_code.unwrap_or(-1)
        )
    };
    let mut report = base_suite_report(
        &descriptor.catalog_path,
        &descriptor.tests_path,
        &descriptor.node_name,
    );
    set_suite_error(&mut report, message);
    report.insert(
        "durationMs".to_string(),
        JsonValue::from(round3(started.elapsed().as_secs_f64() * 1000.0)),
    );
    report.insert("stdout".to_string(), JsonValue::String(stdout));
    report.insert("stderr".to_string(), JsonValue::String(stderr));
    JsonValue::Object(report)
}

/// Discover and run nodewise test suites under `root`.
pub fn run_test_suites(
    root: &Path,
    node_names: Option<&[String]>,
    timeout_seconds: f64,
    worker_exe: Option<&Path>,
) -> JsonValue {
    let root = resolve_path(root);
    let discovered = discover_suites(&root);
    let mut errors = discovered.errors;
    let mut suites = discovered.suites;
    if let Some(node_names) = node_names {
        if !node_names.is_empty() {
            let requested: HashSet<String> = node_names.iter().cloned().collect();
            let selected: Vec<SuiteDescriptor> = suites
                .into_iter()
                .filter(|suite| requested.contains(&suite.node_name))
                .collect();
            let found: HashSet<String> = selected
                .iter()
                .map(|suite| suite.node_name.clone())
                .collect();
            let mut missing: Vec<String> = requested
                .iter()
                .filter(|name| !found.contains(*name))
                .cloned()
                .collect();
            missing.sort();
            for name in missing {
                if !errors.iter().any(|error| error.contains(&name)) {
                    errors.push(format!("no tests found for node '{name}'"));
                }
            }
            suites = selected;
        }
    }
    let results: Vec<JsonValue> = suites
        .iter()
        .map(|suite| run_suite_isolated(suite, timeout_seconds, worker_exe))
        .collect();
    let ok = errors.is_empty()
        && results.iter().all(|result| {
            result
                .get("status")
                .and_then(JsonValue::as_str)
                .map(|status| status == "passed")
                .unwrap_or(false)
        });
    json!({
        "ok": ok,
        "root": root.display().to_string(),
        "nodes": results,
        "errors": errors,
    })
}
