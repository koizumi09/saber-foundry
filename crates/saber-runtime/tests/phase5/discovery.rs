use super::*;

#[test]
fn discovery_reports_malformed_files_pins_and_filters() {
    init_cache();
    let tmp = TempDir::new();
    write_basic_project(&tmp);
    let path = tmp.path().join(".tests");
    let mut data: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    data["nodes"]["add"][0]["inputs"]["z"] = json!(1);
    tmp.write_json(".tests", &data);
    let report = run_test_suites(tmp.path(), None, 30.0, None);
    assert_eq!(report["ok"], false);
    assert!(report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .any(|error| error.as_str().unwrap().contains("unknown input")));
    // The invalid node is omitted, while valid sibling nodes still run.
    let nodes = report["nodes"].as_array().unwrap();
    assert!(!nodes.iter().any(|node| node["node"] == "add"));
    assert!(nodes.iter().any(|node| node["node"] == "scaled"));

    // Error expectations require an error output on the node.
    write_basic_project(&tmp);
    let mut data: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    data["nodes"]["add"][0]
        .as_object_mut()
        .unwrap()
        .remove("outputs");
    data["nodes"]["add"][0]["error"] = json!({"messageContains": "x"});
    tmp.write_json(".tests", &data);
    let report = run_test_suites(tmp.path(), None, 30.0, None);
    assert!(report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .any(|error| error.as_str().unwrap().contains("no error output")));

    // Unknown requested node filter produces an error.
    write_basic_project(&tmp);
    let report = run_test_suites(tmp.path(), Some(&["missing".to_string()]), 30.0, None);
    assert_eq!(report["ok"], false);
    assert_eq!(report["nodes"], json!([]));
    assert!(report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .any(|error| error
            .as_str()
            .unwrap()
            .contains("no tests found for node 'missing'")));

    // Malformed JSON and unknown fields are reported.
    tmp.write(".tests", "{\"nodes\":");
    let report = run_test_suites(tmp.path(), None, 30.0, None);
    assert!(report["errors"][0]
        .as_str()
        .unwrap()
        .contains("invalid JSON"));
    tmp.write_json(".tests", &json!({"nodes": {}, "extra": 1}));
    let report = run_test_suites(tmp.path(), None, 30.0, None);
    assert!(report["errors"][0]
        .as_str()
        .unwrap()
        .contains("unknown field"));

    // Empty node list is skipped, and no tests is success.
    tmp.write_json(".tests", &json!({"nodes": {"add": []}}));
    let report = run_test_suites(tmp.path(), None, 30.0, None);
    assert_eq!(report["ok"], true);
    assert_eq!(report["nodes"], json!([]));
}
