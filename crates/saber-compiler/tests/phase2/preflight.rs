use super::*;

#[test]
fn preflight_and_graph_loader_contract() {
    let reference = fixture("project/reference.excalidraw");
    let loaded = load_bound_graph(&reference, &fixture("project"), None, false).unwrap();
    let result = saber_compiler::preflight_bound_graph(&loaded.graph);
    assert!(result.ok, "{:?}", result.nodes);
    assert_eq!(result.nodes.len(), 3);
    assert_eq!(
        result
            .nodes
            .iter()
            .map(|n| n.node_name.as_str())
            .collect::<Vec<_>>(),
        ["source", "increment", "print"]
    );
    assert!(result
        .nodes
        .iter()
        .all(|n| n.artifact_kind.as_deref() == Some("python-code")));
    assert!(result
        .nodes
        .iter()
        .all(|n| n.cache_key.as_deref().unwrap_or("").starts_with("py:")));

    // Helper compile failures are reported and top-level code is not executed.
    let tmp = TempDir::new();
    tmp.write("good.py", "def good():\n    print('SIDE EFFECT RAN')\n");
    tmp.write(
        "bad.py",
        "import badhelper\ndef bad():\n    return badhelper.value()\n",
    );
    tmp.write("badhelper.py", "def value(:\n    pass\n");
    tmp.write_json(
        ".saber",
        &json!({"nodes": {
            "good": {"language":"python","languageVersion":"3.14","script":"good.py",
                     "exec":{"in":0,"out":0},"inputs":[],"outputs":[]},
            "bad": {"language":"python","languageVersion":"3.14","script":"bad.py",
                    "files":["badhelper.py"],"exec":{"in":0,"out":0},"inputs":[],"outputs":[]}
        }}),
    );
    let spec_bad = load_catalog_node(&tmp.path().join(".saber"), "bad").unwrap();
    let err = compile_script_node(&spec_bad).unwrap_err();
    assert!(err.message.contains("failed to compile Python helper file"));
    assert!(err.message.contains("badhelper"));
    assert!(!err.message.contains("SIDE EFFECT RAN"));

    // Rust compile failure is a structured NodeCompileError.
    let tmp = TempDir::new();
    tmp.write("bad.rs", "pub fn bad() -> i64 { let x: i64 = \"no\"; x }\n");
    tmp.write_json(
        ".saber",
        &json!({"nodes": {"bad": {
            "language":"rust","languageVersion":"1.99","script":"bad.rs",
            "exec":{"in":0,"out":0},"inputs":[],"outputs":[]
        }}}),
    );
    let old = std::env::var_os("SABER_RUST_CACHE");
    std::env::set_var("SABER_RUST_CACHE", tmp.path().join("rust-cache"));
    let spec_bad = load_catalog_node(&tmp.path().join(".saber"), "bad").unwrap();
    let err = compile_script_node(&spec_bad).unwrap_err();
    assert_eq!(err.error_type, "NodeCompileError");
    assert!(err.message.contains("failed to compile Rust script"));
    match old {
        Some(value) => std::env::set_var("SABER_RUST_CACHE", value),
        None => std::env::remove_var("SABER_RUST_CACHE"),
    }
}
