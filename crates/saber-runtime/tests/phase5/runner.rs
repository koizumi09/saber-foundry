use super::*;

#[test]
fn loads_validates_and_runs_basic_suites() {
    init_cache();
    let tmp = TempDir::new();
    write_basic_project(&tmp);

    let tests = load_tests_file(&tmp.path().join(".tests")).unwrap();
    assert_eq!(tests["add"].len(), 2);
    assert_eq!(tests["scaled"][0].name, "Case 1");
    assert_eq!(
        tests["fail_on_zero"][1]
            .error
            .as_ref()
            .unwrap()
            .message_contains
            .as_deref(),
        Some("zero not allowed")
    );

    let discovered = discover_suites(tmp.path());
    assert_eq!(discovered.errors, Vec::<String>::new());
    let names: Vec<&str> = discovered
        .suites
        .iter()
        .map(|suite| suite.node_name.as_str())
        .collect();
    assert_eq!(names, ["add", "fail_on_zero", "scaled"]);

    let report = run_test_suites(tmp.path(), Some(&[]), 30.0, None);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["errors"], json!([]));
    let nodes = report["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 3);
    for node in nodes {
        assert_eq!(node["status"], "passed", "{node}");
    }
    let scaled = nodes
        .iter()
        .find(|node| node["node"] == "scaled")
        .unwrap();
    assert_eq!(scaled["cases"][0]["actual"], json!({"result": 12}));
}

#[test]
fn failures_report_expected_actual_and_messages() {
    init_cache();
    let tmp = TempDir::new();
    write_basic_project(&tmp);
    let mut data: Value =
        serde_json::from_str(&fs::read_to_string(tmp.path().join(".tests")).unwrap()).unwrap();
    data["nodes"]["add"][0]["outputs"]["sum"] = json!(99);
    data["nodes"]["add"][1]["raises"] = json!({"type": "ValueError"});
    tmp.write_json(".tests", &data);

    let report = run_test_suites(tmp.path(), Some(&["add".to_string()]), 30.0, None);
    assert_eq!(report["ok"], false);
    assert_eq!(report["nodes"].as_array().unwrap().len(), 1);
    let suite = &report["nodes"][0];
    assert_eq!(suite["status"], "failed");
    let case = &suite["cases"][0];
    assert_eq!(case["status"], "failed");
    assert_eq!(case["expected"], json!({"sum": 99}));
    assert_eq!(case["actual"], json!({"sum": 5}));
    assert!(case["message"]
        .as_str()
        .unwrap()
        .contains("output mismatch"));
    let case2 = &suite["cases"][1];
    assert_eq!(case2["status"], "failed");
    assert!(case2["message"]
        .as_str()
        .unwrap()
        .contains("expected ValueError"));
}

#[test]
fn strict_equal_distinguishes_int_and_float_and_object_order() {
    init_cache();
    let tmp = TempDir::new();
    tmp.write(
        "code.py",
        "def f(value: any) -> any:\n    return value\n\n\
         def number() -> float:\n    return 1.0\n\n\
         def same(x: int, y: int) -> int:\n    return x + y\n",
    );
    tmp.write_json(
        ".saber",
        &json!({"nodes": {
            "f": {
                "language": "python", "languageVersion": "3.14", "script": "code.py",
                "exec": {"in": 0, "out": 0},
                "inputs": [{"name": "value", "type": "any"}],
                "outputs": [{"name": "result", "type": "any"}]
            },
            "number": {
                "language": "python", "languageVersion": "3.14", "script": "code.py",
                "exec": {"in": 0, "out": 0}, "inputs": [],
                "outputs": [{"name": "result", "type": "float"}]
            },
            "same": {
                "language": "python", "languageVersion": "3.14", "script": "code.py",
                "exec": {"in": 0, "out": 0},
                "inputs": [
                    {"name": "x", "type": "int"},
                    {"name": "y", "type": "int"}
                ],
                "outputs": [{"name": "result", "type": "int"}]
            }
        }}),
    );
    tmp.write_json(
        ".tests",
        &json!({"nodes": {
            "f": [{
                "name": "object order ignored",
                "inputs": {"value": {"b": 2, "a": 1}},
                "outputs": {"result": {"a": 1, "b": 2}}
            }],
            "number": [{
                "name": "int is not float",
                "inputs": {},
                "outputs": {"result": 1}
            }],
            "same": [{
                "name": "bool is not int",
                "inputs": {"x": true, "y": 1},
                "outputs": {"result": 2}
            }]
        }}),
    );
    let report = run_test_suites(tmp.path(), None, 30.0, None);
    assert_eq!(report["ok"], false);
    let nodes = report["nodes"].as_array().unwrap();
    let f = nodes.iter().find(|node| node["node"] == "f").unwrap();
    assert_eq!(f["status"], "passed", "{f}");
    let number = nodes.iter().find(|node| node["node"] == "number").unwrap();
    assert_eq!(number["status"], "failed");
    let same = nodes.iter().find(|node| node["node"] == "same").unwrap();
    assert_eq!(same["status"], "failed");
}

#[test]
fn graph_nodes_run_through_bound_inner_graphs() {
    init_cache();
    let tmp = TempDir::new();
    tmp.write_json("identity.excalidraw", &build_identity_excalidraw());
    tmp.write_json(
        ".saber",
        &json!({"nodes": {
            "identity": {
                "kind": "graph", "graph": "identity.excalidraw",
                "exec": {"in": 0, "out": 0},
                "inputs": [{"name": "value", "type": "any"}],
                "outputs": [{"name": "out", "type": "any"}]
            }
        }}),
    );
    tmp.write_json(
        ".tests",
        &json!({"nodes": {
            "identity": [{
                "name": "passes value through",
                "inputs": {"value": {"a": [1, 2]}},
                "outputs": {"out": {"a": [1, 2]}}
            }]
        }}),
    );
    let report = run_node_suite(
        tmp.path(),
        &tmp.path().join(".saber"),
        &tmp.path().join(".tests"),
        "identity",
    );
    assert_eq!(report["status"], "passed", "{report}");
    assert_eq!(report["cases"][0]["status"], "passed");
}

#[test]
fn run_node_suite_consumes_fragments_and_reports_unknown_nodes() {
    init_cache();
    let tmp = TempDir::new();
    tmp.write(
        "code.py",
        "def only(x: int) -> int:\n    return x + 1\n",
    );
    tmp.write_json(
        ".saber",
        &json!({"nodes": {}}),
    );
    tmp.write_json(
        "only.saber",
        &json!({"nodes": {
            "only": {
                "language": "python", "languageVersion": "3.14", "script": "code.py",
                "exec": {"in": 0, "out": 0},
                "inputs": [{"name": "x", "type": "int"}],
                "outputs": [{"name": "result", "type": "int"}]
            }
        }}),
    );
    tmp.write_json(
        ".tests",
        &json!({"nodes": {
            "only": [{"inputs": {"x": 1}, "outputs": {"result": 2}}],
            "missing": [{"inputs": {}, "outputs": {}}]
        }}),
    );
    let report = run_node_suite(
        tmp.path(),
        &tmp.path().join(".saber"),
        &tmp.path().join(".tests"),
        "only",
    );
    assert_eq!(report["status"], "passed", "{report}");
    assert!(!tmp.path().join("only.saber").exists());

    let report = run_node_suite(
        tmp.path(),
        &tmp.path().join(".saber"),
        &tmp.path().join(".tests"),
        "missing",
    );
    assert_eq!(report["status"], "failed");
    assert!(report["message"]
        .as_str()
        .unwrap()
        .contains("not defined in this catalog"));
}
