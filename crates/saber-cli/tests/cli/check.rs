use super::*;

#[test]
fn check_reference_graph_json_and_human_output() {
    let reference = repo_fixture("project/reference.excalidraw");
    let (code, stdout, stderr) = run_saber(&["check", reference.to_str().unwrap(), "--json"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stderr, "");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["exitCode"], 0);
    assert_eq!(payload["compiled"], 3);
    assert_eq!(payload["failed"], 0);
    let names: Vec<&str> = payload["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["nodeName"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["source", "increment", "print"]);
    assert!(payload["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .all(|node| node["artifactKind"] == "python-code" && node["status"] == "ok"));

    let (code, stdout, stderr) = run_saber(&["check", reference.to_str().unwrap()]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("Check passed"));
    assert!(stdout.contains("3 node(s) compiled"));

    let missing = std::env::temp_dir().join("saber-cli-missing-excalidraw");
    let (code, stdout, stderr) = run_saber(&["check", missing.to_str().unwrap(), "--json"]);
    assert_eq!(code, 1);
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], false);
    assert_eq!(payload["error"]["phase"], "load");
    assert_eq!(payload["graph"], missing.to_str().unwrap());
    let _ = stderr;
}

#[test]
fn check_node_compiles_single_node_and_reports_helper_errors() {
    let tmp = TempDir::new();
    tmp.write("ok.py", "def ok() -> int:\n    return 1\n");
    tmp.write("helper.py", "def broken(:\n    pass\n");
    tmp.write(
        "uses.py",
        "import helper\ndef uses() -> int:\n    return 1\n",
    );
    tmp.write_json(
        ".saber",
        &json!({"nodes": {
            "ok": {"language":"python","languageVersion":"3.14","script":"ok.py",
                   "exec":{"in":0,"out":0},"inputs":[],"outputs":[{"name":"result","type":"int"}]},
            "uses": {"language":"python","languageVersion":"3.14","script":"uses.py",
                     "files":["helper.py"],"exec":{"in":0,"out":0},"inputs":[],
                     "outputs":[{"name":"result","type":"int"}]},
            "ignoredInvalidSibling": {"language":"ruby","languageVersion":"3.4","script":"ok.py",
                     "exec":{"in":0,"out":0},"inputs":[],"outputs":[]}
        }}),
    );
    let catalog = tmp.path().join(".saber");
    let (code, stdout, stderr) = run_saber(&[
        "check-node",
        catalog.to_str().unwrap(),
        "--node",
        "ok",
        "--json",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["status"], "ok");
    assert_eq!(payload["artifactKind"], "python-code");
    assert!(payload["cacheKey"].as_str().unwrap().starts_with("py:"));

    let (code, stdout, _) = run_saber(&[
        "check-node",
        catalog.to_str().unwrap(),
        "--node",
        "uses",
        "--json",
    ]);
    assert_eq!(code, 1);
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], false);
    assert_eq!(payload["status"], "error");
    assert!(payload["message"]
        .as_str()
        .unwrap()
        .contains("failed to compile Python helper file"));

    let (code, stdout, stderr) =
        run_saber(&["check-node", catalog.to_str().unwrap(), "--node", "ok"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("Node check passed"));
}

#[test]
fn check_recurses_into_graph_node_subgraphs_and_consumes_fragments() {
    let tmp = TempDir::new();
    tmp.write(
        "broken.py",
        "import brokenhelper\ndef broken():\n    return brokenhelper.run()\n",
    );
    tmp.write("brokenhelper.py", "def run(:\n    pass\n");
    tmp.write_json(
        ".saber",
        &json!({"nodes": {
            "broken": {"language":"python","languageVersion":"3.14","script":"broken.py",
                       "files":["brokenhelper.py"],"exec":{"in":1,"out":1},"inputs":[],"outputs":[]},
            "wrapper": {"kind":"graph","graph":"inner.excalidraw","exec":{"in":1,"out":1},
                        "inputs":[],"outputs":[]}
        }}),
    );
    tmp.write_json(
        "inner.excalidraw",
        &build_excalidraw(
            vec![
                BNode {
                    id: "start",
                    title: "start",
                    x: 0.0,
                    pins: vec![("is-exec", "diamond", "output", None)],
                },
                BNode {
                    id: "broken",
                    title: "broken",
                    x: 300.0,
                    pins: vec![
                        ("i-exec", "diamond", "input", None),
                        ("i-out", "diamond", "output", None),
                    ],
                },
                BNode {
                    id: "ret",
                    title: "return",
                    x: 600.0,
                    pins: vec![("r-exec", "diamond", "input", None)],
                },
            ],
            vec![("is-exec", "i-exec"), ("i-out", "r-exec")],
        ),
    );
    let outer = tmp.write_json(
        "outer.excalidraw",
        &build_excalidraw(
            vec![
                BNode {
                    id: "start",
                    title: "start",
                    x: 0.0,
                    pins: vec![("os-exec", "diamond", "output", None)],
                },
                BNode {
                    id: "wrapper",
                    title: "wrapper",
                    x: 300.0,
                    pins: vec![
                        ("ow-in", "diamond", "input", None),
                        ("ow-out", "diamond", "output", None),
                    ],
                },
            ],
            vec![("os-exec", "ow-in")],
        ),
    );
    let (code, stdout, stderr) = run_saber(&[
        "check",
        outer.to_str().unwrap(),
        "--root",
        tmp.path().to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 1, "{stderr}{stdout}");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], false);
    assert_eq!(payload["failed"], 1);
    assert_eq!(payload["error"]["nodeName"], "broken");

    // Fragment consumption via check.
    let tmp = TempDir::new();
    tmp.write(
        "add.py",
        "def add():\n    return 1\n\ndef existing():\n    return 2\n",
    );
    tmp.write_json(
        ".saber",
        &json!({"nodes": {"existing": {
            "language":"python","languageVersion":"3.14","script":"add.py",
            "exec":{"in":0,"out":0},"inputs":[],"outputs":[]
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
                    id: "add",
                    title: "add",
                    x: 300.0,
                    pins: vec![
                        ("a-in", "diamond", "input", None),
                        ("a-out", "diamond", "output", None),
                    ],
                },
            ],
            vec![("s-exec", "a-in")],
        ),
    );
    tmp.write_json(
        "add.saber",
        &json!({"nodes": {"add": {
            "language":"python","languageVersion":"3.14","script":"add.py",
            "exec":{"in":1,"out":1},"inputs":[],"outputs":[]
        }}}),
    );
    let (code, stdout, stderr) = run_saber(&[
        "check",
        graph.to_str().unwrap(),
        "--root",
        tmp.path().to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 0, "{stderr}{stdout}");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], true);
    assert!(!tmp.path().join("add.saber").exists());
    let catalog: Value =
        serde_json::from_str(&fs::read_to_string(tmp.path().join(".saber")).unwrap()).unwrap();
    assert!(catalog["nodes"].get("add").is_some());
}

#[test]
fn check_reports_rust_compile_failure() {
    let tmp = TempDir::new();
    tmp.write("bad.rs", "pub fn bad() -> i64 { let x: i64 = \"no\"; x }\n");
    tmp.write_json(
        ".saber",
        &json!({"nodes": {"bad": {
            "language":"rust","languageVersion":"1.99","script":"bad.rs",
            "exec":{"in":1,"out":1},"inputs":[],"outputs":[]
        }}}),
    );
    let graph = tmp.write_json(
        "rust_flow.excalidraw",
        &build_excalidraw(
            vec![
                BNode {
                    id: "start",
                    title: "start",
                    x: 0.0,
                    pins: vec![("s-exec", "diamond", "output", None)],
                },
                BNode {
                    id: "bad",
                    title: "bad",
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
    let cache = tmp.path().join("rust-cache");
    let output = Command::new(env!("CARGO_BIN_EXE_saber"))
        .args([
            "check",
            graph.to_str().unwrap(),
            "--root",
            tmp.path().to_str().unwrap(),
            "--json",
        ])
        .env("SABER_RUST_CACHE", &cache)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["ok"], false);
    assert_eq!(payload["failed"], 1);
    assert_eq!(payload["nodes"][0]["language"], "rust");
    assert!(payload["error"]["message"]
        .as_str()
        .unwrap()
        .contains("failed to compile Rust script"));
}
