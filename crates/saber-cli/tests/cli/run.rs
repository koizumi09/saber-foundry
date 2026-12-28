use super::*;

#[test]
fn run_reference_graph_json_human_and_trace_jsonl() {
    let reference = repo_fixture("project/reference.excalidraw");
    let py_cache = "/tmp/opencode/saber-cli-fixture-cache/python";
    let (code, stdout, stderr) = run_saber_env(
        &[
            "run",
            reference.to_str().unwrap(),
            "--root",
            repo_fixture("project").to_str().unwrap(),
            "--json",
            "--trace-jsonl",
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 0, "{stderr}{stdout}");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["exitCode"], 0);
    assert_eq!(payload["outputs"], json!({}));
    assert_eq!(payload["stdout"], "42\n");
    assert_eq!(payload["stderr"], "");
    assert_eq!(payload["error"], Value::Null);
    assert_eq!(payload["warnings"], json!([]));
    assert!(payload["durationMs"]
        .as_f64()
        .is_some_and(|value| value >= 0.0));
    let names: Vec<&str> = payload["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| record["nodeName"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["source", "increment", "print"]);
    let trace: Vec<Value> = stderr
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(trace.first().unwrap()["kind"], "run_started");
    assert_eq!(trace.last().unwrap()["kind"], "run_finished");
    let kinds: Vec<&str> = trace
        .iter()
        .map(|event| event["kind"].as_str().unwrap())
        .collect();
    for expected in [
        "edge_fired",
        "node_started",
        "data_delivered",
        "node_finished",
    ] {
        assert!(
            kinds.contains(&expected),
            "{expected} missing from {kinds:?}"
        );
    }
}

#[test]
fn run_variables_and_signals_fixtures() {
    let py_cache = "/tmp/opencode/saber-cli-fixture-cache/python";
    let variables = repo_fixture("variables/flow.excalidraw");
    let (code, stdout, stderr) = run_saber_env(
        &[
            "run",
            variables.to_str().unwrap(),
            "--root",
            repo_fixture("variables").to_str().unwrap(),
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        serde_json::from_str::<Value>(&stdout).unwrap(),
        json!({"result": 41})
    );
    assert!(
        stderr.starts_with("Execution time: ") && stderr.trim_end().ends_with(" ms"),
        "{stderr}"
    );

    let signals = repo_fixture("signals/flow.excalidraw");
    let (code, stdout, stderr) = run_saber_env(
        &[
            "run",
            signals.to_str().unwrap(),
            "--root",
            repo_fixture("signals").to_str().unwrap(),
            "--input",
            "x=7",
            "--json",
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 0, "{stderr}{stdout}");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], true);
    let names: Vec<&str> = payload["records"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| record["nodeName"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"emit"));
    assert!(names.contains(&"listen"));
    assert!(names.contains(&"observe"));
}

#[test]
fn run_reports_input_runtime_and_preflight_errors() {
    let py_cache = "/tmp/opencode/saber-cli-fixture-cache/python";
    let variables = repo_fixture("variables/flow.excalidraw");
    let root = repo_fixture("variables");
    let (code, stdout, stderr) = run_saber_env(
        &[
            "run",
            variables.to_str().unwrap(),
            "--root",
            root.to_str().unwrap(),
            "--input",
            "unknown=1",
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert!(stderr.contains("unknown graph input"), "{stderr}");

    let tmp = TempDir::new();
    tmp.write("code.py", "def boom():\n    raise ValueError('kaput')\n");
    tmp.write_json(
        ".saber",
        &json!({"nodes": {"boom": {
            "language": "python", "languageVersion": "3.14", "script": "code.py",
            "exec": {"in": 1, "out": 1}, "inputs": [], "outputs": []
        }}}),
    );
    let graph = tmp.write_json(
        "flow.excalidraw",
        &build_excalidraw(
            vec![
                BNode {
                    id: "start",
                    title: "start",
                    x: 0.0,
                    pins: vec![("s-exec", "diamond", "output", None)],
                },
                BNode {
                    id: "boom",
                    title: "boom",
                    x: 300.0,
                    pins: vec![
                        ("b-in", "diamond", "input", None),
                        ("b-out", "diamond", "output", None),
                    ],
                },
            ],
            vec![("s-exec", "b-in")],
        ),
    );
    let (code, stdout, stderr) = run_saber_env(
        &[
            "run",
            graph.to_str().unwrap(),
            "--root",
            tmp.path().to_str().unwrap(),
            "--json",
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 2, "{stderr}{stdout}");
    assert_eq!(stderr, "");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], false);
    assert_eq!(payload["phase"], "runtime");
    assert_eq!(payload["error"]["nodeName"], "boom");
    assert_eq!(payload["error"]["type"], "ValueError");
    assert!(payload["error"]["traceback"]
        .as_str()
        .unwrap()
        .contains("kaput"));
    assert_eq!(payload["error"]["category"], "invocation");
    assert_eq!(payload["error"]["code"], "node.exception");
    assert_eq!(payload["error"]["blame"]["side"], "worker");
    assert_eq!(payload["error"]["blame"]["node"], "boom");
    assert!(payload["durationMs"]
        .as_f64()
        .is_some_and(|value| value >= 0.0));

    // Syntax error compiles during preflight and exits 1.
    tmp.write("bad.py", "def broken(:\n    pass\n");
    tmp.write_json(
        ".saber",
        &json!({"nodes": {"broken": {
            "language": "python", "languageVersion": "3.14", "script": "bad.py",
            "exec": {"in": 1, "out": 1}, "inputs": [], "outputs": []
        }}}),
    );
    tmp.write_json(
        "bad.excalidraw",
        &build_excalidraw(
            vec![
                BNode {
                    id: "start",
                    title: "start",
                    x: 0.0,
                    pins: vec![("s-exec", "diamond", "output", None)],
                },
                BNode {
                    id: "broken",
                    title: "broken",
                    x: 300.0,
                    pins: vec![
                        ("b-in", "diamond", "input", None),
                        ("b-out", "diamond", "output", None),
                    ],
                },
            ],
            vec![("s-exec", "b-in")],
        ),
    );
    let (code, stdout, stderr) = run_saber_env(
        &[
            "run",
            tmp.path().join("bad.excalidraw").to_str().unwrap(),
            "--root",
            tmp.path().to_str().unwrap(),
            "--preflight",
            "--json",
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 1, "{stderr}{stdout}");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], false);
    assert_eq!(payload["phase"], "compile");
    assert!(
        payload["message"]
            .as_str()
            .unwrap_or("")
            .contains("Python syntax error"),
        "{}",
        payload
    );
}

#[test]
fn run_rust_node_through_runtime() {
    let tmp = TempDir::new();
    tmp.write("lib.rs", "pub fn add(x: i64, y: i64) -> i64 { x + y }\n");
    tmp.write_json(
        ".saber",
        &json!({"nodes": {"add": {
            "language": "rust", "languageVersion": "1.99", "script": "lib.rs",
            "exec": {"in": 0, "out": 0},
            "inputs": [{"name": "x", "type": "int"}, {"name": "y", "type": "int"}],
            "outputs": [{"name": "sum", "type": "int"}]
        }}}),
    );
    let graph = tmp.write_json(
        "flow.excalidraw",
        &build_excalidraw(
            vec![
                BNode {
                    id: "start",
                    title: "start",
                    x: 0.0,
                    pins: vec![
                        ("s-exec", "diamond", "output", None),
                        ("s-x", "ellipse", "output", Some("x: int")),
                        ("s-y", "ellipse", "output", Some("y: int")),
                    ],
                },
                BNode {
                    id: "add",
                    title: "add",
                    x: 300.0,
                    pins: vec![
                        ("a-x", "ellipse", "input", Some("x")),
                        ("a-y", "ellipse", "input", Some("y")),
                        ("a-sum", "ellipse", "output", Some("sum")),
                    ],
                },
                BNode {
                    id: "ret",
                    title: "return",
                    x: 600.0,
                    pins: vec![
                        ("r-exec", "diamond", "input", None),
                        ("r-sum", "ellipse", "input", Some("sum: int")),
                    ],
                },
            ],
            vec![
                ("s-exec", "r-exec"),
                ("s-x", "a-x"),
                ("s-y", "a-y"),
                ("a-sum", "r-sum"),
            ],
        ),
    );
    let rust_cache = tmp.path().join("rust-cache");
    let (code, stdout, stderr) = run_saber_env(
        &[
            "run",
            graph.to_str().unwrap(),
            "--root",
            tmp.path().to_str().unwrap(),
            "--input",
            "x=2",
            "--input",
            "y=3",
            "--json",
        ],
        &[("SABER_RUST_CACHE", rust_cache.to_str().unwrap())],
    );
    assert_eq!(code, 0, "{stderr}{stdout}");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["outputs"], json!({"sum": 5}));
    assert_eq!(payload["records"][0]["nodeName"], "add");
}
