use super::*;

#[test]
fn emit_dispatches_listener_activation() {
    init_test_cache();
    let tmp = TempDir::new();
    let add_one = python_spec(
        tmp.path(),
        "add_one",
        "def add_one(value):\n    return value + 1\n",
        vec![PinSpec::new("value", "int")],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let signal = SignalDef {
        id: "sig-ping".to_string(),
        name: "ping".to_string(),
        outputs: vec![SignalOutput {
            name: "value".to_string(),
            r#type: "int".to_string(),
        }],
        passthrough: false,
        origin: "test".to_string(),
    };
    let key = signal.key();
    let start = bnode(
        "start",
        "start",
        None,
        vec![],
        vec![exec_binding("s-exec", 0, false)],
        vec![],
        vec![],
        true,
    );
    let mut literal = bnode(
        "lit",
        "literal",
        None,
        vec![],
        vec![],
        vec![],
        vec![data_binding("lit-out", "value", 0, "int")],
        false,
    );
    literal.literal_value = Some("7".to_string());
    let mut emit = bnode(
        "emit",
        "emit",
        None,
        vec![exec_binding("e-in", 0, false)],
        vec![exec_binding("e-out", 0, false)],
        vec![data_binding("e-val", "value", 0, "int")],
        vec![],
        false,
    );
    emit.signal_key = Some(key.clone());
    emit.signal_id = Some("sig-ping".to_string());
    emit.event_name = Some("ping".to_string());
    emit.event_mode = Some("sequence".to_string());
    let mut listen = bnode(
        "listen",
        "listen",
        None,
        vec![],
        vec![exec_binding("l-out", 0, false)],
        vec![],
        vec![data_binding("l-val", "value", 0, "int")],
        false,
    );
    listen.id = "listen".to_string();
    listen.signal_key = Some(key.clone());
    listen.signal_id = Some("sig-ping".to_string());
    listen.event_name = Some("ping".to_string());
    let observe = bnode(
        "observe",
        "add_one",
        Some(add_one),
        vec![exec_binding("o-in", 0, false)],
        vec![exec_binding("o-out", 0, false)],
        vec![data_binding("o-val", "value", 0, "int")],
        vec![data_binding("o-result", "result", 0, "int")],
        false,
    );
    let graph = BoundGraph {
        nodes: vec![start, literal, emit, listen, observe],
        wires: vec![
            bwire("w-se", PinKind::Exec, "start", 0, "emit", 0),
            bwire("w-le", PinKind::Data, "lit", 0, "emit", 0),
            bwire("w-listener", PinKind::Exec, "listen", 0, "observe", 0),
            bwire("w-lv", PinKind::Data, "listen", 0, "observe", 0),
        ],
        variables: Vec::new(),
        local_signals: vec![signal],
    };
    let result = run_graph(&graph, &[], RunOptions::new()).unwrap();
    let names: Vec<&str> = result
        .records
        .iter()
        .map(|record| record.node_name.as_str())
        .collect();
    assert!(names.contains(&"emit"), "{names:?}");
    assert!(names.contains(&"listen"), "{names:?}");
    assert!(names.contains(&"add_one"), "{names:?}");
    let observe_record = result
        .records
        .iter()
        .find(|record| record.node_name == "add_one")
        .unwrap();
    assert_eq!(observe_record.inputs, vec![serde_json::json!(7)]);
    assert_eq!(observe_record.outputs, vec![serde_json::json!(8)]);
}
