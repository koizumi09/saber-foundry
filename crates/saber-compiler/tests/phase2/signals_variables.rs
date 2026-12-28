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
            {"id":"v4","name":"jobs","type":"queue","initializer":{"kind":"queue","capacity":8}}
        ]}"#,
    );
    let (variables, diagnostics) = load_graph_variables(&graph);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(variables["count"].r#type, "int");
    assert_eq!(variables["py"].r#type, "map<string, int>");
    assert_eq!(variables["rs"].declared_type.as_deref(), Some("i32"));
    assert_eq!(variables["rs"].r#type, "int");
    assert!(variables["jobs"].is_queue());
    assert_eq!(variables["jobs"].capacity, 8);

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
    assert!(
        signals
            .get("sig-dyn")
            .map(|signal| signal.outputs.is_empty())
            .unwrap_or(true)
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d.code == "signals-output" && d.message.contains("dynamic")),
        "{diagnostics:?}"
    );
}
