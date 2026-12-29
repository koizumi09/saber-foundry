use super::*;

#[test]
fn signals_and_variables_sidecars() {
    let tmp = TempDir::new();
    let graph = tmp.write("flow.excalidraw", "{}");
    tmp.write_json(
        "flow.signals",
        &json!({
            "version": 1,
            "signals": [
                {"id": "sig-order", "name": "order_ready", "passthrough": true,
                 "outputs": [{"name": "order", "type": "int"}, {"name": "total", "type": "float"}]},
                {"id": "sig-ping", "name": "ping", "outputs": []},
                {"id": "sig-legacy", "name": "legacy"}
            ]
        }),
    );
    let (signals, diagnostics) = load_graph_signals(&graph);
    assert!(diagnostics.is_empty());
    assert_eq!(signals["sig-order"].outputs.len(), 2);
    assert!(signals["sig-order"].passthrough);
    assert!(signals["sig-ping"].outputs.is_empty());
    assert_eq!(signals["sig-legacy"].outputs[0].name, "payload");

    tmp.write("flow.signals", "{bad");
    let (signals, diagnostics) = load_graph_signals(&graph);
    assert!(signals.is_empty());
    assert!(diagnostics.iter().any(|d| d.code == "signals-invalid"));

    let tmp = TempDir::new();
    let graph = tmp.write("flow.excalidraw", "{}");
    tmp.write(
        "flow.vars",
        r#"{"version":1,"variables":[
            {"id":"v1","name":"count","type":"int","initializer":{"kind":"value","value":3}},
            {"id":"v2","name":"py","language":"python","initializer":{"kind":"value","value":{"a":1}}},
            {"id":"v3","name":"rs","language":"rust","type":"i32","initializer":{"kind":"value","value":7}},
            {"id":"v4","name":"jobs","type":"queue<Value>","language":"python","initializer":{"kind":"queue","capacity":8,"onFull":"error"}},
            {"id":"v5","name":"todos","type":"queue<i64>","language":"rust","initializer":{"kind":"queue","capacity":4}},
            {"id":"v6","name":"counts","type":"queue<int>","initializer":{"kind":"queue","capacity":2}}
        ]}"#,
    );
    let (variables, diagnostics) = load_graph_variables(&graph);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(variables["count"].r#type, "int");
    assert_eq!(variables["py"].r#type, "map<string, int>");
    assert_eq!(variables["rs"].declared_type.as_deref(), Some("i32"));
    assert_eq!(variables["rs"].r#type, "int");
    assert!(variables["jobs"].is_queue());
    assert_eq!(variables["jobs"].r#type, "queue<Value>");
    assert_eq!(variables["jobs"].capacity, 8);
    assert_eq!(variables["jobs"].queue_language(), Some("python"));
    assert_eq!(variables["jobs"].element_type.as_deref(), Some("Value"));
    assert_eq!(
        variables["jobs"].element_spec,
        Some(saber_wire::TypeSpec::Value)
    );
    assert_eq!(variables["todos"].r#type, "queue<int>");
    assert_eq!(variables["todos"].queue_language(), Some("rust"));
    assert_eq!(variables["todos"].element_type.as_deref(), Some("int"));
    assert_eq!(
        variables["todos"].element_spec,
        Some(saber_wire::TypeSpec::Int)
    );
    assert_eq!(variables["counts"].r#type, "queue<int>");
    assert_eq!(variables["counts"].queue_language(), None);
    assert_eq!(variables["counts"].element_type.as_deref(), Some("int"));

    assert_eq!(infer_python_type(&json!([1, 2])), "list<int>");
    assert_eq!(infer_python_type(&json!({"a": 1.5})), "map<string, float>");
    assert_eq!(parse_rust_variable_type("Vec<i32>").unwrap(), "list<int>");
    assert_eq!(
        parse_rust_variable_type("HashMap<String, f64>").unwrap(),
        "map<string, float>"
    );
    assert_eq!(parse_rust_variable_type("Vec<u8>").unwrap(), "bytes");
    assert!(parse_rust_variable_type("Option<i32>").is_err());

    tmp.write(
        "flow.vars",
        r#"{"version":1,"variables":[
            {"id":"v1","name":"rs","language":"rust","initializer":{"kind":"value","value":1}},
            {"id":"v2","name":"py","language":"python","type":"string","initializer":{"kind":"value","value":1}},
            {"id":"v3","name":"bad","type":"int","initializer":{"kind":"value","value":"nope"}},
            {"id":"v4","name":"lang","language":"ruby","initializer":{"kind":"value","value":1}}
        ]}"#,
    );
    let (variables, diagnostics) = load_graph_variables(&graph);
    assert!(variables.is_empty());
    let codes: std::collections::HashSet<_> = diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert!(codes.contains("vars-type"));
    assert!(codes.contains("vars-value"));
    assert!(codes.contains("vars-language"));
}

#[test]
fn dynamic_pin_type_is_rejected_in_vars_and_signals() {
    let tmp = TempDir::new();
    let graph = tmp.write("flow.excalidraw", "{}");
    tmp.write(
        "flow.vars",
        r#"{"version":1,"variables":[
            {"id":"v1","name":"dyn","type":"dynamic","initializer":{"kind":"value","value":1}}
        ]}"#,
    );
    let (variables, diagnostics) = load_graph_variables(&graph);
    assert!(variables.is_empty());
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code == "vars-type" && d.message.contains("dynamic")),
        "{diagnostics:?}"
    );

    tmp.write_json(
        "flow.signals",
        &json!({
            "version": 1,
            "signals": [
                {"id": "sig-dyn", "name": "dyn", "outputs": [{"name": "payload", "type": "dynamic"}]}
            ]
        }),
    );
    let (signals, diagnostics) = load_graph_signals(&graph);
    assert!(signals
        .get("sig-dyn")
        .map(|signal| signal.outputs.is_empty())
        .unwrap_or(true));
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code == "signals-output" && d.message.contains("dynamic")),
        "{diagnostics:?}"
    );
}

#[test]
fn queue_variables_explicit_type_language_and_errors() {
    let tmp = TempDir::new();
    let graph = tmp.write("flow.excalidraw", "{}");
    // Catalog nominal record resolution for language-neutral queue element types.
    let mut registry = saber_wire::NominalRegistry::new();
    registry
        .declare_record(
            "JobRequest",
            Vec::new(),
            [("id", saber_wire::TypeSpec::Int)],
        )
        .unwrap();
    tmp.write(
        "flow.vars",
        r#"{"version":1,"variables":[
            {"id":"v1","name":"jobs","type":"queue<JobRequest>","initializer":{"kind":"queue","capacity":16}},
            {"id":"v2","name":"rust_jobs","type":"queue<JobRequest>","language":"rust","initializer":{"kind":"queue"}}
        ]}"#,
    );
    let (variables, diagnostics) = load_graph_variables_with_types(&graph, &registry);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(variables["jobs"].r#type, "queue<JobRequest>");
    assert_eq!(
        variables["jobs"].element_type.as_deref(),
        Some("JobRequest")
    );
    assert_eq!(variables["jobs"].queue_language(), None);
    assert_eq!(variables["rust_jobs"].r#type, "queue<JobRequest>");
    assert_eq!(variables["rust_jobs"].queue_language(), Some("rust"));
    // Without the catalog registry the neutral nominal type cannot resolve.
    let (variables, diagnostics) = load_graph_variables(&graph);
    assert!(variables.is_empty());
    assert!(
        diagnostics.iter().any(|d| d.code == "vars-type"),
        "{diagnostics:?}"
    );

    tmp.write(
        "flow.vars",
        r#"{"version":1,"variables":[
            {"id":"v1","name":"old","type":"queue","initializer":{"kind":"queue"}},
            {"id":"v2","name":"py_typed","type":"queue<int>","language":"python","initializer":{"kind":"queue"}},
            {"id":"v3","name":"waiting","type":"queue<Value>","language":"python","initializer":{"kind":"queue","onFull":"wait"}},
            {"id":"v4","name":"old_job","type":"job","initializer":{"kind":"value"}},
            {"id":"v5","name":"old_callable","type":"callable","initializer":{"kind":"value"}}
        ]}"#,
    );
    let (variables, diagnostics) = load_graph_variables(&graph);
    assert_eq!(variables.len(), 1, "{variables:?}");
    assert!(variables.contains_key("waiting"));
    assert!(diagnostics
        .iter()
        .any(|d| d.code == "vars-type" && d.message.contains("queue<T>")));
    assert!(diagnostics
        .iter()
        .any(|d| d.code == "vars-type" && d.message.contains("queue<Value>")));
    assert!(diagnostics
        .iter()
        .any(|d| d.code == "vars-on-full" && d.message.contains("wait")));
    assert!(
        diagnostics
            .iter()
            .filter(|d| d.code == "vars-type"
                && (d.message.contains("job") || d.message.contains("callable")))
            .count()
            >= 2
    );
}
