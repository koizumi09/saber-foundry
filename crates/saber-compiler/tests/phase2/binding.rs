use super::*;

#[test]
fn binding_diagnostics_and_builtin_contracts() {
    let catalog: indexmap::IndexMap<String, NodeSpec> = indexmap::IndexMap::new();
    let graph = spatial_from_nodes(vec![start_node()]);
    let result = bind_graph(&graph, &catalog, None, None, None, None, None, false, None);
    assert!(result.ok(), "{:?}", result.diagnostics);

    // Start constraints.
    let bad_start = json!({
        "id": "start", "title": "start",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            pin("start-in", "exec", "input", None),
            pin("start-out-a", "exec", "output", None),
            pin("start-out-b", "exec", "output", None),
            pin("start-data-in", "data", "input", None),
            pin("start-data-out", "data", "output", None)
        ],
        "config": null
    });
    let result = bind_graph(
        &spatial_from_nodes(vec![bad_start]),
        &catalog,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    );
    let got: Vec<&str> = result.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert_eq!(
        got,
        [
            "start-exec-inputs-not-allowed",
            "start-exec-output-count-mismatch",
            "start-data-inputs-not-allowed",
            "data-pin-missing-label"
        ]
    );

    // Literal type inference and branch binding.
    let literal_pin = pin("lit-out", "data", "output", Some("15"));
    let mut literal = node_graph("literal", vec![literal_pin]);
    literal["id"] = json!("lit");
    let branch = json!({
        "id": "branch", "title": "branch",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            pin("branch-in", "exec", "input", None),
            pin("branch-false", "exec", "output", Some("2")),
            pin("branch-true", "exec", "output", Some("1")),
            pin("branch-condition", "data", "input", Some("condition"))
        ],
        "config": null
    });
    let result = bind_graph(
        &spatial_from_nodes(vec![start_node(), literal, branch]),
        &catalog,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(result.ok(), "{:?}", result.diagnostics);
    let graph = result.graph.unwrap();
    let bound_literal = graph.nodes.iter().find(|n| n.id == "lit").unwrap();
    assert!(bound_literal.is_literal());
    assert_eq!(bound_literal.data_outputs[0].type_name, "int");
    let bound_branch = graph.nodes.iter().find(|n| n.id == "branch").unwrap();
    assert!(bound_branch.is_branch());
    assert_eq!(bound_branch.exec_outputs[0].pin_id, "branch-true");
    assert_eq!(bound_branch.exec_outputs[1].pin_id, "branch-false");

    // Exec label diagnostics.
    let target = node_graph(
        "n",
        vec![
            pin("n-out-none", "exec", "output", None),
            pin("n-out-text", "exec", "output", Some("x")),
            pin("n-out-1a", "exec", "output", Some("1")),
            pin("n-out-1b", "exec", "output", Some("1")),
        ],
    );
    let mut catalog = indexmap::IndexMap::new();
    catalog.insert("n".to_string(), spec("n", vec![], vec![], 0, 4, None));
    let result = bind_graph(
        &spatial_from_nodes(vec![start_node(), target]),
        &catalog,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    );
    let got: Vec<&str> = result.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert_eq!(
        got,
        [
            "exec-pin-missing-label",
            "exec-pin-non-numeric-label",
            "exec-pin-duplicate-label"
        ]
    );

    // Error pins.
    let foo = node_graph(
        "foo",
        vec![
            pin("foo-exec-in", "exec", "input", None),
            pin("foo-exec-out", "exec", "output", Some("1")),
            pin("foo-exec-error", "exec", "output", Some("2")),
            pin("foo-out-error", "data", "output", Some("error")),
        ],
    );
    let mut catalog = indexmap::IndexMap::new();
    catalog.insert(
        "foo".to_string(),
        spec(
            "foo",
            vec![],
            vec![],
            1,
            1,
            Some(PinSpec::new("error", "Error")),
        ),
    );
    let result = bind_graph(
        &spatial_from_nodes(vec![start_node(), foo]),
        &catalog,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(result.ok(), "{:?}", result.diagnostics);
    let graph = result.graph.unwrap();
    let bound = graph.nodes.iter().find(|n| n.id == "node-foo").unwrap();
    assert_eq!(bound.exec_outputs.len(), 2);
    assert!(!bound.exec_outputs[0].is_error);
    assert!(bound.exec_outputs[1].is_error);
    assert_eq!(bound.normal_exec_outputs().len(), 1);
    assert!(bound.data_outputs[0].is_error);
}

#[test]
fn binding_signals_variables_and_resources() {
    // Value variable var / var_set.
    let mut variables = indexmap::IndexMap::new();
    variables.insert(
        "count".to_string(),
        GraphVariable {
            id: "v1".to_string(),
            name: "count".to_string(),
            r#type: "int".to_string(),
            capacity: 64,
            kind: "value".to_string(),
            on_full: "error".to_string(),
            language: None,
            declared_type: None,
            initial_value: Some(saber_wire::CanonicalValue::Int(0)),
            element_type: None,
            element_spec: None,
        },
    );
    let var = json!({
        "id": "var", "title": "var",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [{
            "id": "var-value", "node_id": "var", "kind": "data", "side": "output",
            "center": {"x": 0.0, "y": 0.0}, "label": "count", "label_id": null
        }],
        "config": "{\"variable\":\"count\"}"
    });
    let var_set = json!({
        "id": "set", "title": "var_set",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            pin("set-in", "exec", "input", None),
            pin("set-out", "exec", "output", None),
            pin("set-value", "data", "input", Some("count")),
            pin("set-updated", "data", "output", Some("count"))
        ],
        "config": "{\"variable\":\"count\"}"
    });
    let catalog = indexmap::IndexMap::new();
    let result = bind_graph(
        &spatial_from_nodes(vec![start_node(), var, var_set]),
        &catalog,
        None,
        None,
        Some(&variables),
        None,
        None,
        false,
        None,
    );
    assert!(result.ok(), "{:?}", result.diagnostics);
    let graph = result.graph.unwrap();
    let bound_var = graph.nodes.iter().find(|n| n.id == "var").unwrap();
    assert!(bound_var.is_var());
    assert_eq!(bound_var.data_outputs[0].name, "count");
    let bound_set = graph.nodes.iter().find(|n| n.id == "set").unwrap();
    assert_eq!(bound_set.data_inputs[0].type_name, "int");
    assert_eq!(bound_set.data_outputs[0].type_name, "int");

    // add_to_queue accepts queue<T> handles and validates item types against
    // the queue element type where resolvable.
    let mut variables = indexmap::IndexMap::new();
    variables.insert(
        "jobs".to_string(),
        GraphVariable {
            id: "v-jobs".to_string(),
            name: "jobs".to_string(),
            r#type: "queue<int>".to_string(),
            capacity: 64,
            kind: "queue".to_string(),
            on_full: "error".to_string(),
            language: None,
            declared_type: None,
            initial_value: None,
            element_type: Some("int".to_string()),
            element_spec: Some(saber_wire::TypeSpec::Int),
        },
    );
    variables.insert(
        "count".to_string(),
        GraphVariable {
            id: "v-count".to_string(),
            name: "count".to_string(),
            r#type: "int".to_string(),
            capacity: 64,
            kind: "value".to_string(),
            on_full: "error".to_string(),
            language: None,
            declared_type: None,
            initial_value: Some(saber_wire::CanonicalValue::Int(0)),
            element_type: None,
            element_spec: None,
        },
    );
    variables.insert(
        "name".to_string(),
        GraphVariable {
            id: "v-name".to_string(),
            name: "name".to_string(),
            r#type: "string".to_string(),
            capacity: 64,
            kind: "value".to_string(),
            on_full: "error".to_string(),
            language: None,
            declared_type: None,
            initial_value: Some(saber_wire::CanonicalValue::String(String::new())),
            element_type: None,
            element_spec: None,
        },
    );
    let var_jobs = json!({
        "id": "var-jobs", "title": "var",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [{
            "id": "var-jobs-out", "node_id": "var-jobs", "kind": "data", "side": "output",
            "center": {"x": 0.0, "y": 0.0}, "label": "jobs", "label_id": null
        }],
        "config": "{\"variable\":\"jobs\"}"
    });
    let var_count = json!({
        "id": "var-count", "title": "var",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [{
            "id": "var-count-out", "node_id": "var-count", "kind": "data", "side": "output",
            "center": {"x": 0.0, "y": 0.0}, "label": "count", "label_id": null
        }],
        "config": "{\"variable\":\"count\"}"
    });
    let var_name = json!({
        "id": "var-name", "title": "var",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [{
            "id": "var-name-out", "node_id": "var-name", "kind": "data", "side": "output",
            "center": {"x": 0.0, "y": 0.0}, "label": "name", "label_id": null
        }],
        "config": "{\"variable\":\"name\"}"
    });
    let add_to_queue = json!({
        "id": "add", "title": "add_to_queue",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            pin("add-in", "exec", "input", None),
            pin("add-out0", "exec", "output", Some("0")),
            pin("add-out1", "exec", "output", Some("1")),
            pin("add-queue", "data", "input", Some("queue")),
            pin("add-item", "data", "input", Some("item")),
            pin("add-error", "data", "output", Some("error"))
        ],
        "config": null
    });
    let spatial: saber_compiler::extract::SpatialGraph = serde_json::from_value(json!({
        "nodes": [start_node(), var_jobs, var_count, add_to_queue],
        "wires": [
            {"id": "wq", "source_pin_id": "var-jobs-out", "target_pin_id": "add-queue"},
            {"id": "wi", "source_pin_id": "var-count-out", "target_pin_id": "add-item"}
        ]
    }))
    .unwrap();
    let result = bind_graph(
        &spatial,
        &catalog,
        None,
        None,
        Some(&variables),
        None,
        None,
        false,
        None,
    );
    assert!(result.ok(), "{:?}", result.diagnostics);
    let graph = result.graph.unwrap();
    let bound_add = graph.nodes.iter().find(|n| n.id == "add").unwrap();
    assert!(bound_add.is_add_to_queue());
    let error_pin = bound_add
        .data_outputs
        .iter()
        .find(|binding| binding.name == "error")
        .unwrap();
    assert!(error_pin.is_error);
    assert_eq!(error_pin.type_name, "Error");

    // Item type must match the resolved queue element type.
    let bad_item_spatial: saber_compiler::extract::SpatialGraph = serde_json::from_value(json!({
        "nodes": [start_node(), var_jobs, var_name, add_to_queue],
        "wires": [
            {"id": "wq", "source_pin_id": "var-jobs-out", "target_pin_id": "add-queue"},
            {"id": "wi", "source_pin_id": "var-name-out", "target_pin_id": "add-item"}
        ]
    }))
    .unwrap();
    let bad = bind_graph(
        &bad_item_spatial,
        &catalog,
        None,
        None,
        Some(&variables),
        None,
        None,
        false,
        None,
    );
    assert!(bad
        .diagnostics
        .iter()
        .any(|d| d.code == "queue-item-type-mismatch"));

    // Resource handle can't cross a script node boundary.
    let mut catalog = indexmap::IndexMap::new();
    catalog.insert(
        "handle".to_string(),
        spec(
            "handle",
            vec![PinSpec::new("q", "queue<Value>")],
            vec![],
            1,
            1,
            None,
        ),
    );
    let handle = node_graph(
        "handle",
        vec![
            pin("handle-in", "exec", "input", None),
            pin("handle-out", "exec", "output", None),
            pin("handle-q", "data", "input", Some("q")),
        ],
    );
    let var = json!({
        "id": "var", "title": "var",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [{
            "id": "var-value", "node_id": "var", "kind": "data", "side": "output",
            "center": {"x": 0.0, "y": 0.0}, "label": "value", "label_id": null
        }],
        "config": "{\"variable\":\"jobs\"}"
    });
    let mut variables = indexmap::IndexMap::new();
    variables.insert(
        "jobs".to_string(),
        GraphVariable {
            id: "v-jobs".to_string(),
            name: "jobs".to_string(),
            r#type: "queue<Value>".to_string(),
            capacity: 64,
            kind: "queue".to_string(),
            on_full: "error".to_string(),
            language: None,
            declared_type: None,
            initial_value: None,
            element_type: Some("Value".to_string()),
            element_spec: Some(saber_wire::TypeSpec::Value),
        },
    );
    let spatial: saber_compiler::extract::SpatialGraph = serde_json::from_value(json!({
        "nodes": [start_node(), var, handle],
        "wires": [{"id": "wq", "source_pin_id": "var-value", "target_pin_id": "handle-q"}]
    }))
    .unwrap();
    let result = bind_graph(
        &spatial,
        &catalog,
        None,
        None,
        Some(&variables),
        None,
        None,
        false,
        None,
    );
    assert!(result
        .diagnostics
        .iter()
        .any(|d| d.code == "queue-language-neutral"));
}

#[test]
fn validation_warnings_orphaned_and_unconnected() {
    let scene = parse_scene(&reference_raw()).unwrap();
    let spatial = extract_graph(&scene).graph.unwrap();
    let catalog = load_workspace(&fixture("project")).unwrap();
    let without_start_wire = saber_compiler::extract::SpatialGraph {
        nodes: spatial.nodes.clone(),
        wires: spatial
            .wires
            .iter()
            .filter(|wire| wire.id != "wire-start-increment")
            .cloned()
            .collect(),
    };
    let result = bind_graph(
        &without_start_wire,
        &catalog,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(result.ok(), "{:?}", result.diagnostics);
    let got: Vec<&str> = result.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert_eq!(
        got,
        [
            "orphaned-node",
            "orphaned-node",
            "orphaned-node",
            "disconnected-wire",
            "disconnected-wire",
            "disconnected-wire"
        ]
    );
    assert!(result.diagnostics.iter().all(|d| d.severity == "warning"));

    let without_data_wire = saber_compiler::extract::SpatialGraph {
        nodes: spatial.nodes.clone(),
        wires: spatial
            .wires
            .iter()
            .filter(|wire| wire.id != "wire-source-x")
            .cloned()
            .collect(),
    };
    let result = bind_graph(
        &without_data_wire,
        &catalog,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    );
    let got: Vec<&str> = result.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert_eq!(got, ["orphaned-node", "unconnected-input"]);
}

#[test]
fn builtin_error_pins_use_structured_error_type() {
    let catalog: indexmap::IndexMap<String, NodeSpec> = indexmap::IndexMap::new();
    let add = json!({
        "id": "add", "title": "add_to_queue",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            pin("qa-in", "exec", "input", None),
            pin("qa-out0", "exec", "output", Some("0")),
            pin("qa-out1", "exec", "output", Some("1")),
            pin("qa-queue", "data", "input", Some("queue")),
            pin("qa-item", "data", "input", Some("item")),
            pin("qa-error", "data", "output", Some("error"))
        ],
        "config": null
    });
    let close = json!({
        "id": "close", "title": "close_queue",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            pin("cq-in", "exec", "input", None),
            pin("cq-out", "exec", "output", Some("0")),
            pin("cq-queue", "data", "input", Some("queue"))
        ],
        "config": null
    });
    let result = bind_graph(
        &spatial_from_nodes(vec![start_node(), add, close]),
        &catalog,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(result.ok(), "{:?}", result.diagnostics);
    let graph = result.graph.unwrap();
    let add = graph.nodes.iter().find(|node| node.id == "add").unwrap();
    assert!(add.is_add_to_queue());
    let error_pin = add
        .data_outputs
        .iter()
        .find(|binding| binding.name == "error")
        .unwrap();
    assert!(error_pin.is_error);
    assert_eq!(error_pin.type_name, "Error");
    assert_eq!(add.exec_outputs.len(), 2);
    assert!(add.exec_outputs[1].is_error);
    let close = graph.nodes.iter().find(|node| node.id == "close").unwrap();
    assert!(close.is_close_queue());
    assert_eq!(close.exec_inputs.len(), 1);
    assert_eq!(close.exec_outputs.len(), 1);
}

#[test]
fn queue_script_language_match_and_single_consumer_enforced() {
    let mut catalog = indexmap::IndexMap::new();
    let py = spec(
        "py_handle",
        vec![PinSpec::new("q", "queue<Value>")],
        vec![],
        1,
        1,
        None,
    );
    let mut rust = spec(
        "rs_handle",
        vec![PinSpec::new("q", "queue<Value>")],
        vec![],
        1,
        1,
        None,
    );
    rust.language = Some("rust".to_string());
    let py2 = spec(
        "py_handle2",
        vec![PinSpec::new("q", "queue<Value>")],
        vec![],
        1,
        1,
        None,
    );
    catalog.insert("py_handle".to_string(), py);
    catalog.insert("rs_handle".to_string(), rust);
    catalog.insert("py_handle2".to_string(), py2);

    let mut variables = indexmap::IndexMap::new();
    variables.insert(
        "jobs".to_string(),
        GraphVariable {
            id: "v-jobs".to_string(),
            name: "jobs".to_string(),
            r#type: "queue<Value>".to_string(),
            capacity: 64,
            kind: "queue".to_string(),
            on_full: "error".to_string(),
            language: Some("python".to_string()),
            declared_type: None,
            initial_value: None,
            element_type: Some("Value".to_string()),
            element_spec: Some(saber_wire::TypeSpec::Value),
        },
    );
    let var = json!({
        "id": "var", "title": "var",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [pin("var-q", "data", "output", Some("jobs"))],
        "config": "{\"variable\":\"jobs\"}"
    });
    let py_handle = node_graph(
        "py_handle",
        vec![
            pin("py-in", "exec", "input", None),
            pin("py-out", "exec", "output", None),
            pin("py-q", "data", "input", Some("q")),
        ],
    );
    let rs_handle = node_graph(
        "rs_handle",
        vec![
            pin("rs-in", "exec", "input", None),
            pin("rs-out", "exec", "output", None),
            pin("rs-q", "data", "input", Some("q")),
        ],
    );
    let py_handle2 = node_graph(
        "py_handle2",
        vec![
            pin("py2-in", "exec", "input", None),
            pin("py2-out", "exec", "output", None),
            pin("py2-q", "data", "input", Some("q")),
        ],
    );

    // Matching language succeeds.
    let ok_spatial: saber_compiler::extract::SpatialGraph = serde_json::from_value(json!({
        "nodes": [start_node(), var, py_handle],
        "wires": [{"id": "wq", "source_pin_id": "var-q", "target_pin_id": "py-q"}]
    }))
    .unwrap();
    let ok = bind_graph(
        &ok_spatial,
        &catalog,
        None,
        None,
        Some(&variables),
        None,
        None,
        false,
        None,
    );
    assert!(ok.ok(), "{:?}", ok.diagnostics);

    // Wrong script language is rejected.
    let mismatch: saber_compiler::extract::SpatialGraph = serde_json::from_value(json!({
        "nodes": [start_node(), var, rs_handle],
        "wires": [{"id": "wq", "source_pin_id": "var-q", "target_pin_id": "rs-q"}]
    }))
    .unwrap();
    let bad = bind_graph(
        &mismatch,
        &catalog,
        None,
        None,
        Some(&variables),
        None,
        None,
        false,
        None,
    );
    assert!(!bad.ok());
    assert!(bad
        .diagnostics
        .iter()
        .any(|d| d.code == "queue-language-mismatch"));

    // Passing the same queue to two draining script components is rejected.
    let multi: saber_compiler::extract::SpatialGraph = serde_json::from_value(json!({
        "nodes": [start_node(), var, py_handle, py_handle2],
        "wires": [
            {"id": "wq1", "source_pin_id": "var-q", "target_pin_id": "py-q"},
            {"id": "wq2", "source_pin_id": "var-q", "target_pin_id": "py2-q"}
        ]
    }))
    .unwrap();
    let bad = bind_graph(
        &multi,
        &catalog,
        None,
        None,
        Some(&variables),
        None,
        None,
        false,
        None,
    );
    assert!(!bad.ok());
    assert!(bad
        .diagnostics
        .iter()
        .any(|d| d.code == "queue-multiple-consumers"));
}

#[test]
fn graph_interface_types_are_schema_validated() {
    let empty_catalog: indexmap::IndexMap<String, NodeSpec> = indexmap::IndexMap::new();
    for bad_type in ["job", "callable", "Unknown", "list<dynamic>", "int>"] {
        let start = json!({
            "id": "start", "title": "start",
            "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
            "direction": "left-to-right", "direction_arrow_id": "dir",
            "pins": [
                pin("start-exec", "exec", "output", None),
                pin("start-data", "data", "output", Some(&format!("x: {bad_type}")))
            ],
            "config": null
        });
        let ret = json!({
            "id": "ret", "title": "return",
            "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
            "direction": "left-to-right", "direction_arrow_id": "dir",
            "pins": [
                pin("ret-exec", "exec", "input", None),
                pin("ret-data", "data", "input", Some(&format!("y: {bad_type}")))
            ],
            "config": null
        });
        let spatial: saber_compiler::extract::SpatialGraph = serde_json::from_value(json!({
            "nodes": [start, ret],
            "wires": [
                {"id": "w-exec", "source_pin_id": "start-exec", "target_pin_id": "ret-exec"},
                {"id": "w-data", "source_pin_id": "start-data", "target_pin_id": "ret-data"}
            ]
        }))
        .unwrap();
        let result = bind_graph(
            &spatial,
            &empty_catalog,
            None,
            None,
            None,
            None,
            None,
            false,
            None,
        );
        assert!(!result.ok(), "accepted invalid interface type {bad_type:?}");
        assert!(
            result
                .diagnostics
                .iter()
                .any(|d| d.code == "data-pin-invalid-type"),
            "missing invalid-type diagnostic for {bad_type:?}: {:?}",
            result.diagnostics
        );
    }

    // Catalog nominal interface types are accepted when declared by the catalog.
    let tmp = TempDir::new();
    tmp.write("lib.py", "def dummy(x):\n    return x\n");
    let path = tmp.write_json(
        ".saber",
        &json!({
            "version": 1,
            "types": {
                "Point": {
                    "kind": "record",
                    "fields": [{"name": "x", "type": "int"}]
                }
            },
            "nodes": {
                "dummy": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 0, "out": 0},
                    "inputs": [{"name": "x", "type": "Point"}],
                    "outputs": [{"name": "y", "type": "Point"}]
                }
            }
        }),
    );
    let catalog = load_catalog(&path).unwrap();
    let start = json!({
        "id": "start", "title": "start",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            pin("start-exec", "exec", "output", None),
            pin("start-data", "data", "output", Some("p: Point"))
        ],
        "config": null
    });
    let ret = json!({
        "id": "ret", "title": "return",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            pin("ret-exec", "exec", "input", None),
            pin("ret-data", "data", "input", Some("q: Point"))
        ],
        "config": null
    });
    let spatial: saber_compiler::extract::SpatialGraph = serde_json::from_value(json!({
        "nodes": [start, ret],
        "wires": [
            {"id": "w-exec", "source_pin_id": "start-exec", "target_pin_id": "ret-exec"},
            {"id": "w-data", "source_pin_id": "start-data", "target_pin_id": "ret-data"}
        ]
    }))
    .unwrap();
    let result = bind_graph(
        &spatial,
        &catalog.nodes,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(result.ok(), "{:?}", result.diagnostics);
}
