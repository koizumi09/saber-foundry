use super::*;

#[test]
fn test_command_json_human_and_filters() {
    let tmp = TempDir::new();
    write_node_test_project(&tmp);
    let py_cache = "/tmp/opencode/saber-cli-phase5-cache/python";
    let root = tmp.path().to_str().unwrap();
    let (code, stdout, stderr) = run_saber_env(
        &["test", "--root", root, "--json"],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 0, "{stderr}{stdout}");
    assert_eq!(stderr, "");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["ok"], true);
    assert_eq!(report["errors"], json!([]));
    let nodes = report["nodes"].as_array().unwrap();
    let names: Vec<&str> = nodes
        .iter()
        .map(|suite| suite["node"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["add", "fail_on_zero", "identity", "slow"]);
    for suite in nodes {
        assert_eq!(suite["status"], "passed", "{suite}");
        let expected_cases = if suite["node"] == "add" || suite["node"] == "fail_on_zero" {
            2
        } else {
            1
        };
        assert_eq!(suite["cases"].as_array().unwrap().len(), expected_cases);
        assert!(suite["stdout"].is_string());
        assert!(suite["stderr"].is_string());
    }

    let (code, stdout, stderr) = run_saber_env(
        &[
            "test", "--root", root, "--node", "add", "--node", "identity", "--json",
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 0, "{stderr}{stdout}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    let names: Vec<&str> = report["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|suite| suite["node"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["add", "identity"]);

    let (code, stdout, stderr) = run_saber_env(
        &[
            "test",
            "--root",
            root,
            "--node",
            "add",
            "--node",
            "fail_on_zero",
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 0, "{stderr}{stdout}");
    assert!(stdout.contains("PASS add"));
    assert!(stdout.contains("PASS fail_on_zero"));
    assert!(stdout.contains("Tests passed."));

    let (code, _, stderr) = run_saber_env(
        &["test", "--root", root, "--node", "missing", "--json"],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 1);
    assert_eq!(stderr, "");
}

#[test]
fn test_command_failure_diff_and_discovery_errors() {
    let tmp = TempDir::new();
    write_node_test_project(&tmp);
    let py_cache = "/tmp/opencode/saber-cli-phase5-cache/python";
    let tests_path = tmp.path().join(".tests");
    let mut data: Value = serde_json::from_str(&fs::read_to_string(&tests_path).unwrap()).unwrap();
    data["nodes"]["add"][0]["outputs"]["sum"] = json!(99);
    tmp.write_json(".tests", &data);
    let root = tmp.path().to_str().unwrap();
    let (code, stdout, stderr) = run_saber_env(
        &["test", "--root", root, "--node", "add", "--json"],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 1, "{stderr}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["ok"], false);
    let suite = &report["nodes"][0];
    assert_eq!(suite["status"], "failed");
    let case = &suite["cases"][0];
    assert_eq!(case["status"], "failed");
    assert_eq!(case["expected"], json!({"sum": 99}));
    assert_eq!(case["actual"], json!({"sum": 5}));
    assert!(case["message"].as_str().unwrap().contains("mismatch"));

    let (code, stdout, stderr) = run_saber_env(
        &[
            "test",
            "--root",
            root,
            "--node",
            "add",
            "--node",
            "fail_on_zero",
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 1, "{stderr}{stdout}");
    assert!(stdout.contains("FAIL add"));
    assert!(stdout.contains("Tests failed."));

    // Malformed test pins become discovery errors in JSON.
    let mut data: Value = serde_json::from_str(&fs::read_to_string(&tests_path).unwrap()).unwrap();
    data["nodes"]["add"][0]["inputs"]["z"] = json!(1);
    tmp.write_json(".tests", &data);
    let (code, stdout, _) = run_saber_env(
        &["test", "--root", root, "--json"],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 1);
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert!(report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .any(|error| error.as_str().unwrap().contains("unknown input")));

    // Invalid timeout is a usage error.
    let (code, _, stderr) = run_saber_env(
        &["test", "--root", root, "--timeout", "0"],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 1);
    assert!(stderr.contains("--timeout must be positive"), "{stderr}");

    // Empty project reports no tests and succeeds in human mode.
    let empty = TempDir::new();
    let (code, stdout, _) = run_saber_env(
        &["test", "--root", empty.path().to_str().unwrap()],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 0);
    assert!(stdout.contains("No node tests found."));
    assert!(stdout.contains("Tests passed."));
}

#[test]
fn test_command_enforces_per_suite_timeout_in_isolation() {
    let tmp = TempDir::new();
    write_node_test_project(&tmp);
    let py_cache = "/tmp/opencode/saber-cli-phase5-cache/python";
    let root = tmp.path().to_str().unwrap();
    let (code, stdout, stderr) = run_saber_env(
        &[
            "test",
            "--root",
            root,
            "--node",
            "slow",
            "--timeout",
            "0.2",
            "--json",
        ],
        &[("SABER_PYTHON_CACHE", py_cache)],
    );
    assert_eq!(code, 1, "{stderr}{stdout}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["ok"], false);
    let suite = &report["nodes"][0];
    assert_eq!(suite["status"], "failed");
    assert_eq!(suite["cases"], json!([]));
    assert_eq!(suite["message"], "test suite timed out after 0.2s");
    assert!(suite["stdout"].is_string());
    assert!(suite["stderr"].is_string());
}
