use super::*;

#[test]
fn builtins_json_lists_full_catalog_in_schema_order() {
    let (code, stdout, stderr) = run_saber(&["builtins", "--json"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stderr, "");
    let payload: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(payload["version"], 1);
    let nodes = payload["nodes"].as_object().unwrap();
    assert_eq!(nodes.len(), 40);
    let ids: Vec<&str> = nodes.keys().map(String::as_str).collect();
    assert_eq!(ids[0], "bool.not");
    assert_eq!(ids[1], "bool.and");
    assert_eq!(ids[2], "bool.or");
    assert_eq!(ids[3], "int.add");
    assert_eq!(ids[39], "less");

    assert_eq!(
        nodes["int.add"],
        json!({
            "kind": "primitive",
            "intrinsic": "int.add",
            "exec": {"in": 0, "out": 0},
            "inputs": [{"name": "x", "type": "int"}, {"name": "y", "type": "int"}],
            "outputs": [{"name": "sum", "type": "int"}],
            "typeParams": [],
            "typeConstraints": {},
            "partial": true,
            "effects": [],
            "abstract": false
        })
    );
    assert_eq!(
        nodes["list.get"],
        json!({
            "kind": "primitive",
            "intrinsic": "list.get",
            "exec": {"in": 0, "out": 0},
            "inputs": [
                {"name": "list", "type": "list<T>"},
                {"name": "index", "type": "int"}
            ],
            "outputs": [{"name": "value", "type": "T"}],
            "typeParams": ["T"],
            "typeConstraints": {},
            "partial": true,
            "effects": [],
            "abstract": false
        })
    );
    assert_eq!(nodes["less"]["typeParams"], json!(["T"]));
    assert_eq!(
        nodes["less"]["typeConstraints"],
        json!({"T": ["int", "float", "string", "bytes"]})
    );
    assert_eq!(nodes["float.to_int"]["partial"], true);
    assert_eq!(nodes["int.to_float"]["partial"], false);
    for removed in ["list.concat", "string.at", "bytes.from_list"] {
        assert!(nodes.get(removed).is_none(), "{removed} must be absent");
    }
}

#[test]
fn builtins_human_listing_prints_all_entries() {
    let (code, stdout, stderr) = run_saber(&["builtins"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stderr, "");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 41, "{stdout}");
    assert!(lines[0].contains("40"));
    assert!(stdout.contains("int.add(x: int, y: int) -> (sum: int) [partial]"));
    assert!(stdout.contains("value.tag(value: Value) -> (tag: string)"));
    for removed in ["list.concat", "string.at", "bytes.from_list"] {
        assert!(!stdout.contains(removed), "{removed} must be absent");
    }
    let (code, stdout, _) = run_saber(&["--help"]);
    assert_eq!(code, 0);
    assert!(stdout.contains("builtins"));
}
