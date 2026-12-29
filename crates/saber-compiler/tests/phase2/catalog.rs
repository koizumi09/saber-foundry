use super::*;

#[test]
fn catalog_and_fragments_contract() {
    let catalog = load_catalog(&fixture("project/.saber")).unwrap();
    assert_eq!(
        catalog.nodes.keys().cloned().collect::<Vec<_>>(),
        ["source", "increment", "print", "is_positive", "is_negative"]
    );
    let increment = &catalog.nodes["increment"];
    assert_eq!(
        increment.exec,
        ExecSpec {
            inputs: 1,
            outputs: 1
        }
    );
    assert_eq!(increment.inputs[0].name, "x");
    assert_eq!(increment.outputs[0].type_name, "int");
    assert_eq!(load_workspace(&fixture("project")).unwrap().len(), 5);

    let tmp = TempDir::new();
    tmp.write(
        "lib.py",
        "def add(a, b):\n    return a + b\n\ndef sub():\n    pass\n",
    );
    let catalog_path = tmp.write_json(
        ".saber",
        &json!({
            "nodes": {
                "add": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 0, "out": 0}, "inputs": [], "outputs": []
                },
                "sub": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 0, "out": 0}, "inputs": [], "outputs": []
                }
            }
        }),
    );
    let loaded = load_catalog(&catalog_path).unwrap();
    assert_eq!(loaded.nodes.len(), 2);
    assert!(load_catalog_node(&catalog_path, "add").is_ok());
    assert!(load_catalog_node(&catalog_path, "missing").is_err());

    let tmp = TempDir::new();
    tmp.write("lib.py", "def add():\n    pass\n");
    let path = tmp.write_json(
        ".saber",
        &json!({"nodes": {"add": {
            "language": "python", "languageVersion": "3.14", "script": "lib.py",
            "exec": {"in": 0, "out": 0}, "inputs": [], "outputs": [], "typo": true
        }}}),
    );
    assert!(load_catalog(&path)
        .unwrap_err()
        .message
        .contains("unknown field"));
    let path = tmp.write_json(
        ".saber",
        &json!({"nodes": {"foo": {
            "language": "python", "languageVersion": "3.14", "script": "lib.py",
            "exec": {"in": 1, "out": 1},
            "inputs": [], "outputs": [{"name": "error", "type": "Error"}],
            "error": {"name": "error", "type": "Error"}
        }}}),
    );
    tmp.write("lib.py", "def foo():\n    pass\n");
    assert!(load_catalog(&path)
        .unwrap_err()
        .message
        .contains("conflicts with an output pin name"));
    let path = tmp.write_json(
        ".saber",
        &json!({"nodes": {"start": {
            "language": "python", "languageVersion": "3.14", "script": "lib.py",
            "exec": {"in": 0, "out": 0}, "inputs": [], "outputs": []
        }}}),
    );
    assert!(load_catalog(&path)
        .unwrap_err()
        .message
        .contains("reserved for a built-in node"));

    // Fragments: consume and idempotent cleanup.
    let tmp = TempDir::new();
    tmp.write(
        "add.py",
        "def add(x, y):\n    return x + y\n\ndef existing():\n    return 1\n",
    );
    let existing = json!({
        "language": "python", "languageVersion": "3.14", "script": "add.py",
        "exec": {"in": 0, "out": 0}, "inputs": [], "outputs": []
    });
    tmp.write_json(".saber", &json!({"nodes": {"existing": existing}}));
    tmp.write_json(
        "add.saber",
        &json!({"nodes": {"add": {
            "language": "python", "languageVersion": "3.14", "script": "add.py",
            "exec": {"in": 1, "out": 1},
            "inputs": [{"name": "x", "type": "int"}, {"name": "y", "type": "int"}],
            "outputs": [{"name": "sum", "type": "int"}]
        }}}),
    );
    let consumed = consume_catalog_fragments(tmp.path()).unwrap();
    assert_eq!(consumed.len(), 1);
    assert!(!tmp.path().join("add.saber").exists());
    let merged: Value =
        serde_json::from_str(&fs::read_to_string(tmp.path().join(".saber")).unwrap()).unwrap();
    assert!(merged["nodes"].get("add").is_some());
    // Recreate an already-merged identical fragment -> cleaned up idempotently.
    let existing_add = merged["nodes"]["add"].clone();
    tmp.write_json("add.saber", &json!({"nodes": {"add": existing_add}}));
    let consumed = consume_catalog_fragments(tmp.path()).unwrap();
    assert_eq!(consumed.len(), 1);
    assert!(!tmp.path().join("add.saber").exists());

    // Invalid fragment must not modify catalog or remove any fragment.
    let tmp = TempDir::new();
    tmp.write("add.py", "def add():\n    pass\n");
    let original = serde_json::to_string_pretty(&json!({"nodes": {}})).unwrap() + "\n";
    tmp.write(".saber", &original);
    tmp.write("bad.saber", "{bad");
    let other = json!({"nodes": {"other": {
        "language": "python", "languageVersion": "3.14", "script": "add.py",
        "exec": {"in": 0, "out": 0}, "inputs": [], "outputs": []
    }}});
    tmp.write_json("other.saber", &other);
    assert!(consume_catalog_fragments(tmp.path()).is_err());
    assert_eq!(
        fs::read_to_string(tmp.path().join(".saber")).unwrap(),
        original
    );
    assert!(tmp.path().join("bad.saber").exists());
    assert!(tmp.path().join("other.saber").exists());

    assert!(discover_catalogs(tmp.path())
        .unwrap()
        .contains(&tmp.path().join(".saber")));
    assert_eq!(discover_fragments(tmp.path()).unwrap().len(), 2);
}

#[test]
fn abstract_metadata_and_output_mocks_are_parsed() {
    let tmp = TempDir::new();
    tmp.write("stub.py", "def placeholder(x):\n    return 42\n");
    let path = tmp.write_json(
        ".saber",
        &json!({
            "nodes": {
                "placeholder": {
                    "language": "python", "languageVersion": "3.14", "script": "stub.py",
                    "abstract": true,
                    "comment": "  TODO implement  ",
                    "exec": {"in": 1, "out": 1},
                    "inputs": [{"name": "x", "type": "int"}],
                    "outputs": [{"name": "result", "type": "int", "mock": 42}]
                }
            }
        }),
    );
    let catalog = load_catalog(&path).unwrap();
    let spec = &catalog.nodes["placeholder"];
    assert!(spec.abstract_node);
    assert_eq!(spec.comment.as_deref(), Some("TODO implement"));
    assert!(spec.outputs[0].has_mock);
    assert_eq!(
        spec.outputs[0].mock,
        Some(saber_wire::CanonicalValue::Int(42))
    );

    let bad_path = tmp.write_json(
        ".saber",
        &json!({
            "nodes": {
                "bad": {
                    "language": "python", "languageVersion": "3.14", "script": "stub.py",
                    "exec": {"in": 1, "out": 1},
                    "inputs": [{"name": "x", "type": "int"}],
                    "outputs": [{"name": "result", "type": "int", "mock": 42}]
                }
            }
        }),
    );
    assert!(load_catalog(&bad_path)
        .unwrap_err()
        .message
        .contains("mocks are only allowed on abstract nodes"));

    let wrong_type = tmp.write_json(
        ".saber",
        &json!({
            "nodes": {
                "placeholder": {
                    "language": "python", "languageVersion": "3.14", "script": "stub.py",
                    "abstract": true,
                    "exec": {"in": 1, "out": 1},
                    "inputs": [{"name": "x", "type": "int"}],
                    "outputs": [{"name": "result", "type": "int", "mock": "nope"}]
                }
            }
        }),
    );
    assert!(load_catalog(&wrong_type)
        .unwrap_err()
        .message
        .contains("mock"));
}

#[test]
fn rust_catalog_contract_and_lazy_index() {
    let tmp = TempDir::new();
    tmp.write("bad.rs", "pub fn bad() -> i64 { 1 }\n");
    let node = json!({
        "language": "rust", "languageVersion": "1.99", "script": "bad.rs",
        "exec": {"in": 0, "out": 0}, "inputs": [], "outputs": []
    });
    let mut bad_type = node.clone();
    bad_type["inputs"] = json!([{"name": "x", "type": "wat"}]);
    tmp.write_json(
        ".saber",
        &json!({"nodes": {"bad": node, "badType": bad_type}}),
    );
    assert!(load_catalog_node(&tmp.path().join(".saber"), "bad").is_ok());
    assert!(load_catalog_node(&tmp.path().join(".saber"), "badType").is_err());

    let mut index = CatalogIndex::new(tmp.path()).unwrap();
    assert!(index.resolve("bad").unwrap().is_some());
    assert!(index.resolve("missing").unwrap().is_none());
    assert!(index.resolve("badType").is_err());
}

#[test]
fn fragment_validation_uses_directory_catalog_nominal_types() {
    let tmp = TempDir::new();
    tmp.write("lib.py", "def make_point():\n    return {'x': 1, 'y': 2}\n");
    tmp.write_json(
        ".saber",
        &json!({
            "version": 1,
            "types": {
                "Point": {
                    "kind": "record",
                    "fields": [
                        {"name": "x", "type": "int"},
                        {"name": "y", "type": "int"}
                    ]
                }
            },
            "nodes": {}
        }),
    );
    tmp.write_json(
        "make_point.saber",
        &json!({
            "version": 1,
            "nodes": {
                "make_point": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 0, "out": 0},
                    "inputs": [],
                    "outputs": [{"name": "point", "type": "Point"}]
                }
            }
        }),
    );
    let consumed = consume_catalog_fragments(tmp.path()).unwrap();
    assert_eq!(consumed.len(), 1);
    let catalog = load_catalog(&tmp.path().join(".saber")).unwrap();
    assert!(catalog.nodes.contains_key("make_point"));
    assert_eq!(catalog.nodes["make_point"].outputs[0].type_name, "Point");
}

#[test]
fn catalog_index_enforces_strict_duplicate_key_and_document_validation() {
    let tmp = TempDir::new();
    tmp.write("lib.py", "def a():\n    return 1\n");
    let node = r#"{
        "language": "python", "languageVersion": "3.14", "script": "lib.py",
        "exec": {"in": 0, "out": 0}, "inputs": [], "outputs": []
    }"#;
    tmp.write(
        ".saber",
        &format!(r#"{{"version": 1, "nodes": {{"a": {node}, "a": {node}}}}}"#),
    );
    let duplicate_error = load_catalog(&tmp.path().join(".saber")).unwrap_err();
    assert!(duplicate_error.message.contains("duplicate key"));
    let index_error = match CatalogIndex::new(tmp.path()) {
        Ok(_) => panic!("CatalogIndex accepted duplicate keys"),
        Err(exc) => exc,
    };
    assert!(index_error.message.contains("duplicate key"));

    tmp.write(".saber", r#"{"version": 1, "nodes": {}, "unknown": true}"#);
    assert!(CatalogIndex::new(tmp.path()).is_err());

    tmp.write(".saber", "{bad");
    assert!(CatalogIndex::new(tmp.path()).is_err());
}
