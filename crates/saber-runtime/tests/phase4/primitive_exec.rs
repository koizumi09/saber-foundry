use super::*;

use std::collections::BTreeMap;

use saber_compiler::catalog::{Invocation, NominalRegistry};
use saber_runtime::{ErrorCategory, ExecutionError, RunResult, StructuredError};
use saber_schema::IntrinsicsIndex;

fn primitive_spec(intrinsic: &str) -> NodeSpec {
    let index = IntrinsicsIndex::shared();
    let spec = index
        .get(intrinsic)
        .unwrap_or_else(|| panic!("unknown intrinsic {intrinsic}"));
    NodeSpec {
        name: intrinsic.to_string(),
        language: None,
        language_version: None,
        script: None,
        exec: ExecSpec {
            inputs: spec.exec.inputs,
            outputs: spec.exec.outputs,
        },
        inputs: spec
            .inputs
            .iter()
            .map(|pin| PinSpec::new(pin.name.clone(), pin.type_name.clone()))
            .collect(),
        outputs: spec
            .outputs
            .iter()
            .map(|pin| PinSpec::new(pin.name.clone(), pin.type_name.clone()))
            .collect(),
        error: None,
        kind: NodeKind::Primitive,
        graph: None,
        files: Vec::new(),
        catalog_dir: None,
        abstract_node: false,
        comment: None,
        intrinsic: Some(intrinsic.to_string()),
        type_params: spec.type_params.clone(),
        effects: spec.effects.clone(),
        invocation: Invocation::Stateless,
        type_constraints: spec.type_constraints.clone(),
        types: NominalRegistry::new(),
    }
}

fn primitive_node(
    id: &str,
    spec: &NodeSpec,
    input_type_overrides: &[&str],
    output_type_overrides: &[&str],
) -> BoundNode {
    let data_inputs = spec
        .inputs
        .iter()
        .enumerate()
        .map(|(index, pin)| {
            let type_name = input_type_overrides
                .get(index)
                .copied()
                .unwrap_or(pin.type_name.as_str());
            data_binding(
                &format!("{id}-{}-in", pin.name),
                &pin.name,
                index,
                type_name,
            )
        })
        .collect();
    let data_outputs = spec
        .outputs
        .iter()
        .enumerate()
        .map(|(index, pin)| {
            let type_name = output_type_overrides
                .get(index)
                .copied()
                .unwrap_or(pin.type_name.as_str());
            data_binding(
                &format!("{id}-{}-out", pin.name),
                &pin.name,
                index,
                type_name,
            )
        })
        .collect();
    let mut node = bnode(
        id,
        &spec.name,
        Some(spec.clone()),
        Vec::new(),
        Vec::new(),
        data_inputs,
        data_outputs,
        false,
    );
    node.intrinsic = spec.intrinsic.clone();
    node
}

fn start_with_data_outputs(names: &[String]) -> BoundNode {
    let data_outputs = names
        .iter()
        .enumerate()
        .map(|(index, name)| {
            data_binding(&format!("start-{name}"), name, index, "Value")
        })
        .collect();
    bnode(
        "start",
        "start",
        None,
        Vec::new(),
        vec![exec_binding("start-exec", 0, false)],
        Vec::new(),
        data_outputs,
        true,
    )
}

fn return_node(id: &str, exec_pin: &str, data_name: &str, data_type: &str) -> BoundNode {
    bnode(
        id,
        "return",
        None,
        vec![exec_binding(exec_pin, 0, false)],
        Vec::new(),
        vec![data_binding(
            &format!("{id}-{data_name}"),
            data_name,
            0,
            data_type,
        )],
        Vec::new(),
        false,
    )
}

fn data_binding_with_error(
    pin_id: &str,
    name: &str,
    ordinal: usize,
    type_name: &str,
    is_error: bool,
) -> DataPinBinding {
    DataPinBinding {
        pin_id: pin_id.to_string(),
        name: name.to_string(),
        ordinal,
        type_name: type_name.to_string(),
        is_error,
        has_default: false,
        default: None,
        is_callable_ref: false,
        value_class: None,
    }
}

fn error_routing_consumer(id: &str, value_type: &str) -> BoundNode {
    bnode(
        id,
        "consumer",
        None,
        vec![exec_binding(&format!("{id}-in"), 0, false)],
        vec![
            exec_binding(&format!("{id}-out"), 0, false),
            exec_binding(&format!("{id}-err"), 1, true),
        ],
        vec![data_binding(
            &format!("{id}-value"),
            "value",
            0,
            value_type,
        )],
        vec![
            data_binding(&format!("{id}-result"), "result", 0, "Value"),
            data_binding_with_error(&format!("{id}-error"), "error", 1, "Error", true),
        ],
        false,
    )
}

fn run_single_primitive(
    intrinsic: &str,
    input_values: &[CanonicalValue],
    input_type_overrides: &[&str],
    output_type_overrides: &[&str],
) -> Result<RunResult, ExecutionError> {
    let spec = primitive_spec(intrinsic);
    assert_eq!(
        spec.inputs.len(),
        input_values.len(),
        "input count for {intrinsic}"
    );
    let prim = primitive_node("prim", &spec, input_type_overrides, output_type_overrides);
    let input_names: Vec<String> = spec.inputs.iter().map(|pin| pin.name.clone()).collect();
    let start = start_with_data_outputs(&input_names);
    let ret = return_node(
        "ret",
        "ret-in",
        &spec.outputs[0].name,
        "Value",
    );
    let mut wires = vec![bwire("w-sr", PinKind::Exec, "start", 0, "ret", 0)];
    for index in 0..spec.inputs.len() {
        wires.push(bwire(
            &format!("w-in-{index}"),
            PinKind::Data,
            "start",
            index,
            "prim",
            index,
        ));
    }
    wires.push(bwire("w-out", PinKind::Data, "prim", 0, "ret", 0));
    let graph = input_graph(vec![start, prim, ret], wires);
    run_graph(&graph, input_values, RunOptions::new())
}

fn run_single_ok(
    intrinsic: &str,
    input_values: &[CanonicalValue],
) -> serde_json::Value {
    let result = run_single_primitive(intrinsic, input_values, &[], &[])
        .unwrap_or_else(|error| panic!("{intrinsic} failed: {error}"));
    result.outputs[0].clone()
}

fn expect_structured(result: Result<RunResult, ExecutionError>) -> StructuredError {
    let error = result.expect_err("expected structured failure");
    error.structured_error()
}

fn map(entries: &[(&str, CanonicalValue)]) -> CanonicalValue {
    CanonicalValue::Map(
        entries
            .iter()
            .map(|(key, value)| (key.to_string(), value.clone()))
            .collect::<BTreeMap<_, _>>(),
    )
}

fn int(value: i64) -> CanonicalValue {
    CanonicalValue::Int(value)
}

fn string(value: &str) -> CanonicalValue {
    CanonicalValue::String(value.to_string())
}

#[test]
fn monomorphic_primitives_execute_in_process_with_normal_records() {
    let cases: Vec<(&str, Vec<CanonicalValue>, serde_json::Value)> = vec![
        ("int.add", vec![int(5), int(7)], serde_json::json!(12)),
        ("int.mul", vec![int(-4), int(7)], serde_json::json!(-28)),
        (
            "string.concat",
            vec![string("saber"), string("foundry")],
            serde_json::json!("saberfoundry"),
        ),
        (
            // Multi-byte Unicode scalar indexing: h, é, 🌍.
            "string.slice",
            vec![string("hé🌍"), int(1), int(2)],
            serde_json::json!("é"),
        ),
        (
            "bytes.push",
            vec![CanonicalValue::Bytes(b"hi".to_vec()), int(b'!' as i64)],
            serde_json::json!("hi!"),
        ),
        (
            "bool.not",
            vec![CanonicalValue::Bool(true)],
            serde_json::json!(false),
        ),
        (
            "float.add",
            vec![CanonicalValue::Float(1.5), CanonicalValue::Float(2.25)],
            serde_json::json!(3.75),
        ),
    ];
    for (intrinsic, inputs, expected) in cases {
        let result = run_single_primitive(intrinsic, &inputs, &[], &[])
            .unwrap_or_else(|error| panic!("{intrinsic} failed: {error}"));
        assert_eq!(result.outputs, vec![expected], "{intrinsic}");
        let record = result
            .records
            .iter()
            .find(|record| record.node_id == "prim")
            .unwrap_or_else(|| panic!("{intrinsic} produced no primitive record"));
        assert!(record.error.is_none(), "{intrinsic} record error");
        assert_eq!(record.outputs.len(), 1, "{intrinsic} record outputs");
    }
}

#[test]
fn primitive_failure_without_error_pin_fails_activation_with_structured_error() {
    for (intrinsic, inputs, code, category) in [
        (
            "int.div",
            vec![int(1), int(0)],
            "int.div_zero",
            ErrorCategory::Invocation,
        ),
        (
            "int.add",
            vec![int(i64::MAX), int(1)],
            "int.overflow",
            ErrorCategory::Invocation,
        ),
        (
            "string.slice",
            vec![string("abc"), int(0), int(5)],
            "bounds",
            ErrorCategory::Invocation,
        ),
        (
            "string.slice",
            vec![string("abc"), int(-1), int(2)],
            "bounds",
            ErrorCategory::Invocation,
        ),
        (
            "string.slice",
            vec![string("abc"), int(2), int(1)],
            "bounds",
            ErrorCategory::Invocation,
        ),
        (
            "map.get",
            vec![map(&[("a", int(1))]), string("missing")],
            "map.missing_key",
            ErrorCategory::Invocation,
        ),
    ] {
        let structured = expect_structured(run_single_primitive(intrinsic, &inputs, &[], &[]));
        assert_eq!(structured.category, category, "{intrinsic} category");
        assert_eq!(structured.code, code, "{intrinsic} code");
        let blame = structured.blame.expect("operation blame");
        assert_eq!(blame.side, "operation", "{intrinsic} blame side");
        assert_eq!(blame.node, intrinsic, "{intrinsic} blame node");
    }
}

#[test]
fn int_div_zero_routes_to_error_pin_and_suppresses_normal_exec_output() {
    let spec = primitive_spec("int.div");
    let prim = primitive_node("prim", &spec, &[], &[]);
    let input_names: Vec<String> = spec.inputs.iter().map(|pin| pin.name.clone()).collect();
    let start = start_with_data_outputs(&input_names);
    let consumer = error_routing_consumer("consumer", "int");
    let ret_normal = return_node("ret-normal", "rn-in", "normal", "Value");
    let ret_error = return_node("ret-error", "re-in", "error", "Value");
    let graph = input_graph(
        vec![start, prim, consumer, ret_normal, ret_error],
        vec![
            bwire("w-sc", PinKind::Exec, "start", 0, "consumer", 0),
            bwire("w-sx", PinKind::Data, "start", 0, "prim", 0),
            bwire("w-sy", PinKind::Data, "start", 1, "prim", 1),
            bwire("w-pc", PinKind::Data, "prim", 0, "consumer", 0),
            bwire("w-cn", PinKind::Exec, "consumer", 0, "ret-normal", 0),
            bwire("w-ce", PinKind::Exec, "consumer", 1, "ret-error", 0),
            bwire("w-normal-data", PinKind::Data, "start", 0, "ret-normal", 0),
            bwire("w-error-data", PinKind::Data, "consumer", 1, "ret-error", 0),
        ],
    );
    let result = run_graph(&graph, &[int(1), int(0)], RunOptions::new()).unwrap();
    assert_eq!(result.output_names, vec!["error".to_string()]);
    let output = &result.outputs[0];
    assert_eq!(output["category"], "invocation");
    assert_eq!(output["code"], "int.div_zero");
    assert!(output["message"].as_str().unwrap().contains("division by zero"));
    assert_eq!(output["blame"]["side"], "operation");
    assert_eq!(output["blame"]["node"], "int.div");
    assert!(result
        .records
        .iter()
        .all(|record| record.node_id != "ret-normal"));
}

#[test]
fn generic_inference_covers_list_map_equal_value_and_less() {
    // list.get / list.push with element type inferred from runtime values.
    assert_eq!(
        run_single_ok(
            "list.get",
            &[
                CanonicalValue::List(vec![int(10), int(20)]),
                int(1),
            ],
        ),
        serde_json::json!(20)
    );
    assert_eq!(
        run_single_ok(
            "list.push",
            &[
                CanonicalValue::List(vec![int(1), int(2)]),
                int(3),
            ],
        ),
        serde_json::json!([1, 2, 3])
    );

    // map.has / map.keys.
    let entries = map(&[("b", int(2)), ("a", int(1))]);
    assert_eq!(
        run_single_ok("map.has", &[entries.clone(), string("a")]),
        serde_json::json!(true)
    );
    assert_eq!(
        run_single_ok("map.has", &[entries.clone(), string("missing")]),
        serde_json::json!(false)
    );
    assert_eq!(
        run_single_ok("map.keys", &[entries]),
        serde_json::json!(["a", "b"])
    );

    // equal<Value> is deep/strict (bool never equals int); equal<int> compares ints.
    assert_eq!(
        run_single_primitive(
            "equal",
            &[int(1), CanonicalValue::Bool(true)],
            &["Value", "Value"],
            &[],
        )
        .unwrap()
        .outputs[0],
        serde_json::json!(false)
    );
    assert_eq!(
        run_single_primitive(
            "equal",
            &[int(1), int(1)],
            &["int", "int"],
            &[],
        )
        .unwrap()
        .outputs[0],
        serde_json::json!(true)
    );

    // value.of<T>, value.tag, value.as<int>.
    assert_eq!(
        run_single_ok("value.of", &[int(7)]),
        serde_json::json!(7)
    );
    assert_eq!(
        run_single_ok("value.tag", &[string("x")]),
        serde_json::json!("string")
    );
    assert_eq!(
        run_single_ok(
            "value.tag",
            &[CanonicalValue::List(vec![int(1)])]
        ),
        serde_json::json!("list")
    );
    assert_eq!(
        run_single_primitive("value.as", &[int(41)], &[], &["int"])
            .unwrap()
            .outputs[0],
        serde_json::json!(41)
    );
    // Without a concrete pin target, value.as derives an unambiguous scalar
    // target from the Value tag.
    assert_eq!(
        run_single_primitive("value.as", &[string("hello")], &[], &[])
            .unwrap()
            .outputs[0],
        serde_json::json!("hello")
    );

    // less<T> only supports int, float, string, bytes.
    let less_bool = expect_structured(run_single_primitive(
        "less",
        &[CanonicalValue::Bool(false), CanonicalValue::Bool(true)],
        &["bool", "bool"],
        &[],
    ));
    assert_eq!(less_bool.category, ErrorCategory::Invocation);
    assert_eq!(less_bool.code, "type.mismatch");
    assert_eq!(less_bool.blame.as_ref().unwrap().node, "less");
}

#[test]
fn value_as_cast_failure_and_null_ambiguity_are_structured() {
    let cast_error = expect_structured(run_single_primitive(
        "value.as",
        &[string("not an int")],
        &[],
        &["int"],
    ));
    assert_eq!(cast_error.category, ErrorCategory::Invocation);
    assert_eq!(cast_error.code, "value.cast");
    assert_eq!(cast_error.blame.as_ref().unwrap().side, "operation");
    assert_eq!(cast_error.blame.as_ref().unwrap().node, "value.as");
    let details = cast_error.details.expect("cast details");
    assert_eq!(details["expected"], "int");
    assert_eq!(details["actual"], "string");

    let null_error = expect_structured(run_single_primitive(
        "value.as",
        &[CanonicalValue::Null],
        &[],
        &[],
    ));
    assert_eq!(null_error.category, ErrorCategory::Invocation);
    assert_eq!(null_error.code, "intrinsic.type_args");
    assert_eq!(null_error.blame.as_ref().unwrap().node, "value.as");
}

#[test]
fn logical_canonical_boundary_widens_int_to_float_and_rejects_bad_types() {
    let result = run_single_primitive("float.add", &[int(2), int(3)], &[], &[]).unwrap();
    assert_eq!(result.outputs[0], serde_json::json!(5.0));
    let prim_record = result
        .records
        .iter()
        .find(|record| record.node_id == "prim")
        .unwrap();
    // Boundary coercion widened the int inputs before the provider saw them.
    assert_eq!(prim_record.inputs, vec![serde_json::json!(2.0), serde_json::json!(3.0)]);

    let invalid = expect_structured(run_single_primitive(
        "int.add",
        &[CanonicalValue::Bool(true), int(1)],
        &[],
        &[],
    ));
    assert_eq!(invalid.category, ErrorCategory::Boundary);
    assert_eq!(invalid.code, "type.mismatch");
    let blame = invalid.blame.expect("boundary blame");
    assert_eq!(blame.side, "target");
    assert_eq!(blame.node, "prim");
    assert_eq!(blame.pin.as_deref(), Some("x"));
    let details = invalid.details.expect("boundary details");
    assert_eq!(details["expected"], "int");
    assert_eq!(details["actual"], "bool");

    // equal<int> rejects a bool input rather than silently returning false.
    let equal_invalid = expect_structured(run_single_primitive(
        "equal",
        &[CanonicalValue::Bool(true), int(1)],
        &["int", "int"],
        &[],
    ));
    assert_eq!(equal_invalid.category, ErrorCategory::Boundary);
    assert_eq!(equal_invalid.code, "type.mismatch");
    assert_eq!(equal_invalid.blame.as_ref().unwrap().pin.as_deref(), Some("left"));
}

#[test]
fn provider_outputs_are_validated_against_declared_output_pins() {
    let mut spec = primitive_spec("int.add");
    spec.outputs[0].type_name = "string".to_string();
    let prim = primitive_node("prim", &spec, &[], &["string"]);
    let start = start_with_data_outputs(&["x".to_string(), "y".to_string()]);
    let ret = return_node("ret", "ret-in", "sum", "Value");
    let graph = input_graph(
        vec![start, prim, ret],
        vec![
            bwire("w-sr", PinKind::Exec, "start", 0, "ret", 0),
            bwire("w-x", PinKind::Data, "start", 0, "prim", 0),
            bwire("w-y", PinKind::Data, "start", 1, "prim", 1),
            bwire("w-out", PinKind::Data, "prim", 0, "ret", 0),
        ],
    );
    let structured = expect_structured(run_graph(&graph, &[int(1), int(2)], RunOptions::new()));
    assert_eq!(structured.category, ErrorCategory::Boundary);
    assert_eq!(structured.code, "output.type_mismatch");
    let blame = structured.blame.expect("output blame");
    assert_eq!(blame.side, "source");
    assert_eq!(blame.node, "prim");
    assert_eq!(blame.pin.as_deref(), Some("sum"));
}

#[test]
fn first_failing_pure_input_in_pin_order_wins_and_second_primitive_is_not_evaluated() {
    let div_spec = primitive_spec("int.div");
    let add_spec = primitive_spec("int.add");
    let first = primitive_node("first", &div_spec, &[], &[]);
    let second = primitive_node("second", &add_spec, &[], &[]);
    let start = start_with_data_outputs(&[
        "x".to_string(),
        "y".to_string(),
        "a".to_string(),
        "b".to_string(),
    ]);
    // Deliberately store consumer bindings out of ordinal order to confirm the
    // runtime resolves pin order deterministically.
    let consumer = bnode(
        "consumer",
        "consumer",
        None,
        vec![exec_binding("c-in", 0, false)],
        vec![
            exec_binding("c-out", 0, false),
            exec_binding("c-err", 1, true),
        ],
        vec![
            data_binding("c-b", "b", 1, "int"),
            data_binding("c-a", "a", 0, "int"),
        ],
        vec![
            data_binding("c-result", "result", 0, "Value"),
            data_binding_with_error("c-error", "error", 1, "Error", true),
        ],
        false,
    );
    let ret_normal = return_node("ret-normal", "rn-in", "normal", "Value");
    let ret_error = return_node("ret-error", "re-in", "error", "Value");
    let graph = input_graph(
        vec![start, first, second, consumer, ret_normal, ret_error],
        vec![
            bwire("w-sc", PinKind::Exec, "start", 0, "consumer", 0),
            bwire("w-fx", PinKind::Data, "start", 0, "first", 0),
            bwire("w-fy", PinKind::Data, "start", 1, "first", 1),
            bwire("w-sx", PinKind::Data, "start", 2, "second", 0),
            bwire("w-sy", PinKind::Data, "start", 3, "second", 1),
            bwire("w-fc", PinKind::Data, "first", 0, "consumer", 0),
            bwire("w-sc2", PinKind::Data, "second", 0, "consumer", 1),
            bwire("w-cn", PinKind::Exec, "consumer", 0, "ret-normal", 0),
            bwire("w-ce", PinKind::Exec, "consumer", 1, "ret-error", 0),
            bwire("w-normal-data", PinKind::Data, "start", 0, "ret-normal", 0),
            bwire("w-error-data", PinKind::Data, "consumer", 1, "ret-error", 0),
        ],
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let callback = Arc::new(move |event: &ExecutionTraceEvent| {
        sink.lock().unwrap().push(event.clone());
    });
    let result = run_graph(
        &graph,
        &[int(1), int(0), int(i64::MAX), int(1)],
        RunOptions::new().with_trace(callback),
    )
    .unwrap();
    assert_eq!(result.outputs[0]["code"], "int.div_zero");
    assert_eq!(result.outputs[0]["blame"]["node"], "int.div");
    assert!(result
        .records
        .iter()
        .all(|record| record.node_id != "second"));
    let events = events.lock().unwrap();
    assert!(events
        .iter()
        .all(|event| event.node_id.as_deref() != Some("second")));
    assert!(events
        .iter()
        .all(|event| event.node_id.as_deref() != Some("ret-normal")));
}

#[test]
fn failing_primitive_short_circuits_downstream_pure_primitive() {
    let div_spec = primitive_spec("int.div");
    let add_spec = primitive_spec("int.add");
    let failing = primitive_node("failing", &div_spec, &[], &[]);
    let downstream = primitive_node("downstream", &add_spec, &[], &[]);
    let start = start_with_data_outputs(&[
        "x".to_string(),
        "y".to_string(),
        "z".to_string(),
    ]);
    let ret = return_node("ret", "ret-in", "sum", "Value");
    let graph = input_graph(
        vec![start, failing, downstream, ret],
        vec![
            bwire("w-sr", PinKind::Exec, "start", 0, "ret", 0),
            bwire("w-fx", PinKind::Data, "start", 0, "failing", 0),
            bwire("w-fy", PinKind::Data, "start", 1, "failing", 1),
            bwire("w-fd", PinKind::Data, "failing", 0, "downstream", 0),
            bwire("w-zd", PinKind::Data, "start", 2, "downstream", 1),
            bwire("w-out", PinKind::Data, "downstream", 0, "ret", 0),
        ],
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let callback = Arc::new(move |event: &ExecutionTraceEvent| {
        sink.lock().unwrap().push(event.clone());
    });
    let error = run_graph(
        &graph,
        &[int(10), int(0), int(5)],
        RunOptions::new().with_trace(callback),
    )
    .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Invocation);
    assert_eq!(structured.code, "int.div_zero");
    assert_eq!(structured.blame.as_ref().unwrap().node, "int.div");
    assert!(error
        .records
        .iter()
        .all(|record| record.node_id != "downstream"));
    let events = events.lock().unwrap();
    assert!(events
        .iter()
        .all(|event| event.node_id.as_deref() != Some("downstream")));
}
