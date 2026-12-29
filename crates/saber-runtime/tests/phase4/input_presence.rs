use super::*;

use saber_runtime::ErrorCategory;

fn input_binding(
    pin_id: &str,
    name: &str,
    ordinal: usize,
    type_name: &str,
    default: Option<CanonicalValue>,
) -> DataPinBinding {
    DataPinBinding {
        pin_id: pin_id.to_string(),
        name: name.to_string(),
        ordinal,
        type_name: type_name.to_string(),
        is_error: false,
        has_default: default.is_some(),
        default,
        value_class: None,
        emits_on: None,
        output_group: 0,
    }
}

fn literal_node(id: &str, text: &str, output_type: &str) -> BoundNode {
    let mut node = bnode(
        id,
        "literal",
        None,
        vec![],
        vec![],
        vec![],
        vec![data_binding(
            &format!("{id}-value"),
            "value",
            0,
            output_type,
        )],
        false,
    );
    node.literal_value = Some(text.to_string());
    node
}

fn exec_script_graph(node: BoundNode, data_wire: Option<BoundWire>) -> BoundGraph {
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
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("r-in", 0, false)],
        vec![],
        vec![data_binding("r-result", "result", 0, "Value")],
        vec![],
        false,
    );
    let mut nodes = vec![start, node];
    if let Some(wire) = &data_wire {
        nodes.push(literal_node("literal", "None", "Value"));
        let _ = wire;
    }
    nodes.push(ret);
    let mut wires = vec![
        bwire("w-sn", PinKind::Exec, "start", 0, &nodes[1].id, 0),
        bwire(
            "w-nr",
            PinKind::Exec,
            nodes[1].id.clone().as_str(),
            0,
            "ret",
            0,
        ),
        bwire(
            "w-nd",
            PinKind::Data,
            nodes[1].id.clone().as_str(),
            0,
            "ret",
            0,
        ),
    ];
    if let Some(wire) = data_wire {
        wires.push(wire);
    }
    input_graph(nodes, wires)
}

#[test]
fn omitted_input_uses_declared_default() {
    init_test_cache();
    let tmp = TempDir::new();
    let spec = python_spec(
        tmp.path(),
        "use_default",
        "def use_default(x):\n    return x\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let node = bnode(
        "node",
        "use_default",
        Some(spec),
        vec![exec_binding("n-in", 0, false)],
        vec![exec_binding("n-out", 0, false)],
        vec![input_binding(
            "n-x",
            "x",
            0,
            "int",
            Some(CanonicalValue::Int(7)),
        )],
        vec![data_binding("n-result", "result", 0, "int")],
        false,
    );
    let graph = exec_script_graph(node, None);
    let first = run_graph(&graph, &[], RunOptions::new()).unwrap();
    assert_eq!(first.outputs, vec![serde_json::json!(7)]);
    assert_eq!(first.records[0].inputs, vec![serde_json::json!(7)]);
    // Defaults are freshly materialized per invocation/run.
    let second = run_graph(&graph, &[], RunOptions::new()).unwrap();
    assert_eq!(second.outputs, vec![serde_json::json!(7)]);
}

#[test]
fn explicit_null_on_value_is_accepted_and_not_replaced_by_default() {
    init_test_cache();
    let tmp = TempDir::new();
    let spec = python_spec(
        tmp.path(),
        "check_null",
        "def check_null(x):\n    return x is None\n",
        vec![PinSpec::new("x", "Value")],
        vec![PinSpec::new("result", "bool")],
        1,
        1,
    );
    let node = bnode(
        "node",
        "check_null",
        Some(spec),
        vec![exec_binding("n-in", 0, false)],
        vec![exec_binding("n-out", 0, false)],
        vec![input_binding(
            "n-x",
            "x",
            0,
            "Value",
            Some(CanonicalValue::String("fallback".to_string())),
        )],
        vec![data_binding("n-result", "result", 0, "bool")],
        false,
    );
    let graph = exec_script_graph(
        node,
        Some(bwire("w-lit", PinKind::Data, "literal", 0, "node", 0)),
    );
    let result = run_graph(&graph, &[], RunOptions::new()).unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(true)]);
}

#[test]
fn explicit_null_in_value_container_is_accepted() {
    init_test_cache();
    let tmp = TempDir::new();
    let spec = python_spec(
        tmp.path(),
        "check_items",
        "def check_items(items):\n    return items[0] is None\n",
        vec![PinSpec::new("items", "list<Value>")],
        vec![PinSpec::new("result", "bool")],
        1,
        1,
    );
    let node = bnode(
        "node",
        "check_items",
        Some(spec),
        vec![exec_binding("n-in", 0, false)],
        vec![exec_binding("n-out", 0, false)],
        vec![input_binding("n-items", "items", 0, "list<Value>", None)],
        vec![data_binding("n-result", "result", 0, "bool")],
        false,
    );
    let mut literal = literal_node("literal", "[None]", "Value");
    literal.data_outputs[0].name = "value".to_string();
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
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("r-in", 0, false)],
        vec![],
        vec![data_binding("r-result", "result", 0, "Value")],
        vec![],
        false,
    );
    let graph = input_graph(
        vec![start, literal, node, ret],
        vec![
            bwire("w-sn", PinKind::Exec, "start", 0, "node", 0),
            bwire("w-ln", PinKind::Data, "literal", 0, "node", 0),
            bwire("w-nr", PinKind::Exec, "node", 0, "ret", 0),
            bwire("w-nd", PinKind::Data, "node", 0, "ret", 0),
        ],
    );
    let result = run_graph(&graph, &[], RunOptions::new()).unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(true)]);
}

#[test]
fn explicit_null_on_int_pin_fails_boundary_type_mismatch_blaming_target_pin() {
    init_test_cache();
    let tmp = TempDir::new();
    let spec = python_spec(
        tmp.path(),
        "use_int",
        "def use_int(x):\n    return x\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let node = bnode(
        "node",
        "use_int",
        Some(spec),
        vec![exec_binding("n-in", 0, false)],
        vec![exec_binding("n-out", 0, false)],
        vec![input_binding(
            "n-x",
            "x",
            0,
            "int",
            Some(CanonicalValue::Int(7)),
        )],
        vec![data_binding("n-result", "result", 0, "int")],
        false,
    );
    let graph = exec_script_graph(
        node,
        Some(bwire("w-lit", PinKind::Data, "literal", 0, "node", 0)),
    );
    let error = run_graph(&graph, &[], RunOptions::new()).unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Boundary);
    assert_eq!(structured.code, "type.mismatch");
    let blame = structured.blame.clone().unwrap();
    assert_eq!(blame.side, "target");
    assert_eq!(blame.node, "node");
    assert_eq!(blame.pin.as_deref(), Some("x"));
    assert!(
        structured.message.contains("expects int"),
        "{}",
        structured.message
    );
    assert!(
        structured.message.contains("NoneType"),
        "{}",
        structured.message
    );
}

#[test]
fn missing_required_input_fails_with_boundary_input_missing() {
    init_test_cache();
    let tmp = TempDir::new();
    let spec = python_spec(
        tmp.path(),
        "use_required",
        "def use_required(x):\n    return x\n",
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let node = bnode(
        "node",
        "use_required",
        Some(spec),
        vec![exec_binding("n-in", 0, false)],
        vec![exec_binding("n-out", 0, false)],
        vec![input_binding("n-x", "x", 0, "int", None)],
        vec![data_binding("n-result", "result", 0, "int")],
        false,
    );
    let graph = exec_script_graph(node, None);
    let error = run_graph(&graph, &[], RunOptions::new()).unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Boundary);
    assert_eq!(structured.code, "input.missing");
    let blame = structured.blame.clone().unwrap();
    assert_eq!(blame.side, "target");
    assert_eq!(blame.node, "node");
    assert_eq!(blame.pin.as_deref(), Some("x"));
    assert!(
        structured.message.contains("not connected"),
        "{}",
        structured.message
    );
}
