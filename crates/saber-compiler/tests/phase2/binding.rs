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

    // Job handle fan-out and resource boundary diagnostics.
    let await1 = json!({
        "id": "a1", "title": "await",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            pin("a1-in", "exec", "input", None),
            pin("a1-out0", "exec", "output", Some("0")),
            pin("a1-out1", "exec", "output", Some("1")),
            pin("a1-job", "data", "input", Some("job")),
            pin("a1-result", "data", "output", Some("result")),
            pin("a1-error", "data", "output", Some("error"))
        ],
        "config": null
    });
    let queue_add = json!({
        "id": "add", "title": "queue_add",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            pin("add-in", "exec", "input", None),
            pin("add-out0", "exec", "output", Some("0")),
            pin("add-out1", "exec", "output", Some("1")),
            pin("add-queue", "data", "input", Some("queue")),
            pin("add-callable", "data", "input", Some("callable")),
            pin("add-job", "data", "output", Some("job")),
            pin("add-error", "data", "output", Some("error"))
        ],
        "config": null
    });
    let await2 = await1.clone();
    let mut await2 = await2;
    await2["id"] = json!("a2");
    await2["pins"][0]["id"] = json!("a2-in");
    await2["pins"][1]["id"] = json!("a2-out0");
    await2["pins"][2]["id"] = json!("a2-out1");
    await2["pins"][3]["id"] = json!("a2-job");
    await2["pins"][4]["id"] = json!("a2-result");
    await2["pins"][5]["id"] = json!("a2-error");
    let spatial: saber_compiler::extract::SpatialGraph = serde_json::from_value(json!({
        "nodes": [start_node(), queue_add, await1, await2],
        "wires": [
            {"id": "w1", "source_pin_id": "add-job", "target_pin_id": "a1-job"},
            {"id": "w2", "source_pin_id": "add-job", "target_pin_id": "a2-job"}
        ]
    }))
    .unwrap();
    let result = bind_graph(
        &spatial, &catalog, None, None, None, None, None, false, None,
    );
    assert!(result
        .diagnostics
        .iter()
        .any(|d| d.code == "ownership-fanout"));

    // Resource handle can't cross a script node boundary.
    let mut catalog = indexmap::IndexMap::new();
    catalog.insert(
        "handle".to_string(),
        spec(
            "handle",
            vec![PinSpec::new("q", "queue")],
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
            r#type: "queue".to_string(),
            capacity: 64,
            kind: "queue".to_string(),
            on_full: "error".to_string(),
            language: None,
            declared_type: None,
            initial_value: None,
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
        .any(|d| d.code == "resource-boundary"));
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
    let await_node = json!({
        "id": "await1", "title": "await",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            pin("aw-in", "exec", "input", None),
            pin("aw-out0", "exec", "output", Some("0")),
            pin("aw-out1", "exec", "output", Some("1")),
            pin("aw-job", "data", "input", Some("job")),
            pin("aw-result", "data", "output", Some("result")),
            pin("aw-error", "data", "output", Some("error"))
        ],
        "config": null
    });
    let queue_add = json!({
        "id": "qadd", "title": "queue_add",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            pin("qa-in", "exec", "input", None),
            pin("qa-out0", "exec", "output", Some("0")),
            pin("qa-out1", "exec", "output", Some("1")),
            pin("qa-queue", "data", "input", Some("queue")),
            pin("qa-callable", "data", "input", Some("callable")),
            pin("qa-job", "data", "output", Some("job")),
            pin("qa-error", "data", "output", Some("error"))
        ],
        "config": null
    });
    let queue_pop = json!({
        "id": "qpop", "title": "queue_pop",
        "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
        "direction": "left-to-right", "direction_arrow_id": "dir",
        "pins": [
            pin("qp-in", "exec", "input", None),
            pin("qp-out0", "exec", "output", Some("0")),
            pin("qp-out1", "exec", "output", Some("1")),
            pin("qp-queue", "data", "input", Some("queue")),
            pin("qp-callable", "data", "output", Some("callable")),
            pin("qp-error", "data", "output", Some("error"))
        ],
        "config": null
    });
    let result = bind_graph(
        &spatial_from_nodes(vec![start_node(), await_node, queue_add, queue_pop]),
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
    for id in ["await1", "qadd", "qpop"] {
        let node = graph.nodes.iter().find(|node| node.id == id).unwrap();
        let error_pin = node
            .data_outputs
            .iter()
            .find(|binding| binding.name == "error")
            .unwrap();
        if id == "await1" {
            // `await` exposes its error data output like a normal output pin;
            // runtime classifies it by node/name, but its contract type is
            // still the structured `Error` prelude value.
            assert_eq!(error_pin.type_name, "Error", "{id}");
        } else {
            assert!(error_pin.is_error, "{id}");
            assert_eq!(error_pin.type_name, "Error", "{id}");
        }
    }
}
