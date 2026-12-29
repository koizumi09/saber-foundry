use super::*;
use std::sync::Mutex;

static RUST_CACHE_ENV_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn preflight_and_graph_loader_contract() {
    let _rust_cache_guard = RUST_CACHE_ENV_LOCK
        .lock()
        .unwrap_or_else(|exc| exc.into_inner());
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

#[test]
fn rust_harness_plain_and_component_compile() {
    let _rust_cache_guard = RUST_CACHE_ENV_LOCK
        .lock()
        .unwrap_or_else(|exc| exc.into_inner());
    let tmp = TempDir::new();
    tmp.write("plain.rs", "pub fn plain(x: i64) -> i64 { x + 1 }\n");
    tmp.write(
        "app.rs",
        r#"pub fn app(ctx: &mut ComponentContext) -> i64 {
    if let Some(command) = ctx.recv() {
        let items: Vec<i64> = command.typed_queue("commands").unwrap_or_default();
        ctx.emit("clicked", items.len() as i64).unwrap();
    }
    0
}
"#,
    );
    tmp.write_json(
        ".saber",
        &json!({"nodes": {
            "plain": {
                "language":"rust","languageVersion":"1.99","script":"plain.rs",
                "exec":{"in":1,"out":1},
                "inputs":[{"name":"x","type":"int"}],
                "outputs":[{"name":"y","type":"int"}]
            },
            "app": {
                "language":"rust","languageVersion":"1.99","script":"app.rs",
                "exec":{"in":2,"out":2},
                "execIn":["start","wake"],
                "execOut":["end","clicked"],
                "inputs":[{"name":"commands","type":"queue<int>"}],
                "outputs":[
                    {"name":"closed","type":"int","emitsOn":"end"},
                    {"name":"button","type":"int","emitsOn":"clicked"}
                ]
            }
        }}),
    );
    let old = std::env::var_os("SABER_RUST_CACHE");
    std::env::set_var("SABER_RUST_CACHE", tmp.path().join("rust-cache"));
    let catalog_path = tmp.path().join(".saber");
    for node in ["plain", "app"] {
        let spec = load_catalog_node(&catalog_path, node).unwrap();
        let compiled = compile_script_node(&spec)
            .unwrap_or_else(|err| panic!("{node} failed to compile: {}", err.message));
        assert_eq!(compiled.artifact_kind, "rust-binary");
    }
    match old {
        Some(value) => std::env::set_var("SABER_RUST_CACHE", value),
        None => std::env::remove_var("SABER_RUST_CACHE"),
    }
}
