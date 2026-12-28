use super::*;

#[test]
fn reference_scene_extract_bind_and_validate() {
    let raw = reference_raw();
    let scene = parse_scene(&raw).unwrap();
    let shapes = scene
        .elements
        .iter()
        .filter(|element| matches!(element, SceneElement::Shape(_)))
        .count();
    let arrows = scene
        .elements
        .iter()
        .filter(|element| matches!(element, SceneElement::Arrow(_)))
        .count();
    let texts = scene
        .elements
        .iter()
        .filter(|element| matches!(element, SceneElement::Text(_)))
        .count();
    assert_eq!((shapes, arrows, texts), (13, 8, 8));

    let extraction = extract_graph(&scene);
    assert!(extraction.ok(), "{:?}", extraction.diagnostics);
    assert!(extraction.diagnostics.is_empty());
    let spatial = extraction.graph.unwrap();
    assert_eq!(
        spatial
            .nodes
            .iter()
            .map(|n| n.title.as_str())
            .collect::<Vec<_>>(),
        ["start", "source", "increment", "print"]
    );
    assert!(spatial
        .nodes
        .iter()
        .all(|node| node.direction == Direction::LeftToRight));
    let pins: HashMap<&str, _> = spatial
        .nodes
        .iter()
        .flat_map(|node| node.pins.iter())
        .map(|pin| (pin.id.as_str(), pin))
        .collect();
    assert_eq!(pins["pin-start-exec-out"].kind, PinKind::Exec);
    assert_eq!(pins["pin-start-exec-out"].side, PinSide::Output);
    assert_eq!(pins["pin-source-value"].label.as_deref(), Some("value"));
    assert_eq!(
        pins["pin-source-value"].label_id.as_deref(),
        Some("label-source-value")
    );
    assert_eq!(pins["pin-increment-exec-in"].label, None);
    assert_eq!(spatial.wires.len(), 4);

    let catalog = load_workspace(&fixture("project")).unwrap();
    let binding = bind_graph(
        &spatial, &catalog, None, None, None, None, None, false, None,
    );
    assert!(binding.ok(), "{:?}", binding.diagnostics);
    assert!(binding.diagnostics.is_empty());
    let graph = binding.graph.unwrap();
    assert_eq!(
        graph
            .nodes
            .iter()
            .map(|n| n.id.as_str())
            .collect::<Vec<_>>(),
        ["node-start", "node-source", "node-increment", "node-print"]
    );
    let start = graph.start_node().unwrap();
    assert_eq!(start.exec_outputs.len(), 1);
    assert_eq!(start.exec_outputs[0].pin_id, "pin-start-exec-out");
    let increment = graph
        .nodes
        .iter()
        .find(|node| node.id == "node-increment")
        .unwrap();
    assert_eq!(increment.name, "increment");
    assert_eq!(increment.data_inputs[0].name, "x");
    assert_eq!(increment.data_inputs[0].type_name, "int");
    let wire = graph
        .wires
        .iter()
        .find(|wire| wire.id == "wire-source-x")
        .unwrap();
    assert_eq!(wire.kind, PinKind::Data);
    assert_eq!(wire.source_port, 0);
    assert_eq!(wire.target_port, 0);
    assert_eq!(wire.data_type.as_deref(), Some("int"));
}

#[test]
fn extraction_diagnostics_match_contract() {
    let mut raw = reference_raw();
    raw_element_mut(&mut raw, "node-start")["boundElements"] = json!([]);
    let result = extract_raw(&raw);
    assert!(!result.ok());
    assert_eq!(codes(&result), ["node-title-missing"]);
    assert_eq!(
        result.diagnostics[0].element_id.as_deref(),
        Some("node-start")
    );

    let mut raw = reference_raw();
    raw_element_mut(&mut raw, "text-start")["containerId"] = json!("node-print");
    assert!(codes(&extract_raw(&raw)).contains(&"node-title-binding-mismatch"));

    let mut raw = reference_raw();
    let pin = raw_element_mut(&mut raw, "pin-print-value");
    pin["x"] = json!(2000);
    pin["y"] = json!(2000);
    assert!(codes(&extract_raw(&raw)).contains(&"pin-outside-node"));

    let mut raw = reference_raw();
    raw_element_mut(&mut raw, "wire-start-increment")["endBinding"] = Value::Null;
    let result = extract_raw(&raw);
    assert_eq!(codes(&result), ["dangling-wire"]);
    assert!(result.ok());
    assert_eq!(result.diagnostics[0].severity, "warning");

    let mut raw = reference_raw();
    raw_element_mut(&mut raw, "wire-start-increment")["startBinding"]["elementId"] =
        json!("node-start");
    let result = extract_raw(&raw);
    assert_eq!(codes(&result), ["dangling-wire"]);
    assert!(result.ok());
    assert!(result.diagnostics[0].message.contains("rectangle"));
    assert!(result.diagnostics[0].message.contains("not a pin"));
}

#[test]
fn extraction_wire_and_label_rules() {
    let mut raw = reference_raw();
    raw["elements"].as_array_mut().unwrap().push(json!({
        "id": "stray-arrow", "type": "arrow", "x": 2000, "y": 2000, "angle": 0,
        "points": [[0, 0], [40, 0]],
        "startBinding": null, "endBinding": null
    }));
    let result = extract_raw(&raw);
    assert_eq!(codes(&result), ["dangling-wire"]);
    assert_eq!(
        result.diagnostics[0].element_id.as_deref(),
        Some("stray-arrow")
    );

    // Wire direction and kind validation.
    let mut raw = reference_raw();
    raw_element_mut(&mut raw, "wire-start-increment")["startBinding"]["elementId"] =
        json!("pin-increment-exec-in");
    raw_element_mut(&mut raw, "wire-start-increment")["endBinding"]["elementId"] =
        json!("pin-increment-exec-in");
    assert!(codes(&extract_raw(&raw)).contains(&"wire-source-not-output"));
}
