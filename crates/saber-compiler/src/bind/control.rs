//! Control-flow built-in node binding (return, branch, fork, join, sequence).

use super::pins::*;
use super::*;

pub(super) fn parse_start_input_label(label: &str) -> (String, Option<String>) {
    let trimmed = label.trim();
    if let Some((name, declared_type)) = trimmed.split_once(':') {
        let name = name.trim();
        let declared_type = declared_type.trim();
        if !name.is_empty() && !declared_type.is_empty() {
            return (name.to_string(), Some(declared_type.to_string()));
        }
    }
    (trimmed.to_string(), None)
}

pub(super) fn bind_return_data_inputs(
    node: &GraphNode,
    data_inputs: &[&GraphPin],
    specs: &[PinSpec],
    registry: &NominalRegistry,
    graph_type_params: &[String],
    diagnostics: &mut Vec<Diagnostic>,
    pin_infos: &mut HashMap<String, PinInfo>,
) -> Vec<DataPinBinding> {
    if data_inputs.len() != specs.len() {
        diag(
            diagnostics,
            "data-input-count-mismatch",
            format!(
                "node '{}' ({}) has {} data input pin(s) but catalog expects {}",
                node.id,
                node.title,
                data_inputs.len(),
                specs.len()
            ),
            Some(&node.id),
        );
        return Vec::new();
    }
    if specs.is_empty() {
        return Vec::new();
    }
    let spec_by_name: HashMap<&str, (usize, &PinSpec)> = specs
        .iter()
        .enumerate()
        .map(|(ordinal, spec)| (spec.name.as_str(), (ordinal, spec)))
        .collect();
    let expected_names = specs
        .iter()
        .map(|spec| format!("'{}'", spec.name))
        .collect::<Vec<_>>()
        .join(", ");
    let mut seen_labels: HashSet<String> = HashSet::new();
    let mut bindings_by_ordinal: BTreeMap<usize, DataPinBinding> = BTreeMap::new();
    for pin in data_inputs {
        let Some(raw_label) = &pin.label else {
            diag(
                diagnostics,
                "data-pin-missing-label",
                format!(
                    "data input pin '{}' on node '{}' ({}) needs a label; expected one of {}",
                    pin.id, node.id, node.title, expected_names
                ),
                Some(&pin.id),
            );
            continue;
        };
        if raw_label.trim().is_empty() {
            diag(
                diagnostics,
                "data-pin-missing-label",
                format!(
                    "data input pin '{}' on node '{}' ({}) needs a label; expected one of {}",
                    pin.id, node.id, node.title, expected_names
                ),
                Some(&pin.id),
            );
            continue;
        }
        let (name, declared_type) = parse_start_input_label(raw_label);
        if let Some(declared) = declared_type.as_deref() {
            match validate_interface_type_text(declared, registry, graph_type_params) {
                Ok(_) => {}
                Err(InterfaceTypeError::Dynamic) => {
                    diag(
                        diagnostics,
                        "dynamic-pin-not-allowed",
                        format!(
                            "data input pin '{}' on node '{}' ({}) declares type 'dynamic'; graph output signatures cannot use the 'dynamic' pin type",
                            pin.id, node.id, node.title
                        ),
                        Some(&pin.id),
                    );
                    continue;
                }
                Err(InterfaceTypeError::Invalid(message)) => {
                    diag(
                        diagnostics,
                        "data-pin-invalid-type",
                        format!(
                            "data input pin '{}' on node '{}' ({}) declares invalid type '{}': {}",
                            pin.id, node.id, node.title, declared, message
                        ),
                        Some(&pin.id),
                    );
                    continue;
                }
            }
        }
        if seen_labels.contains(&name) {
            diag(
                diagnostics,
                "data-pin-duplicate-label",
                format!(
                    "data input pin '{}' on node '{}' ({}) duplicates label '{}'",
                    pin.id, node.id, node.title, name
                ),
                Some(&pin.id),
            );
            continue;
        }
        let Some((ordinal, spec)) = spec_by_name.get(name.as_str()).copied() else {
            if specs.len() == 1 {
                diag(
                    diagnostics,
                    "data-label-mismatch",
                    format!(
                        "data input pin '{}' on node '{}' ({}) is labeled '{}' but catalog expects '{}'",
                        pin.id, node.id, node.title, name, specs[0].name
                    ),
                    Some(&pin.id),
                );
            } else {
                diag(
                    diagnostics,
                    "data-pin-unknown-label",
                    format!(
                        "data input pin '{}' on node '{}' ({}) is labeled '{}', which is not in the catalog's outputs: {}",
                        pin.id, node.id, node.title, name, expected_names
                    ),
                    Some(&pin.id),
                );
            }
            continue;
        };
        if let Some(declared) = &declared_type {
            if declared != &spec.type_name {
                diag(
                    diagnostics,
                    "return-output-type-mismatch",
                    format!(
                        "data input pin '{}' on node '{}' ({}) declares type '{}' for output '{}' but the graph signature expects '{}'",
                        pin.id, node.id, node.title, declared, spec.name, spec.type_name
                    ),
                    Some(&pin.id),
                );
                continue;
            }
        }
        seen_labels.insert(name);
        let binding = DataPinBinding {
            pin_id: pin.id.clone(),
            name: spec.name.clone(),
            ordinal,
            type_name: spec.type_name.clone(),
            is_error: false,
            has_default: false,
            default: None,
            value_class: spec.value_class.clone(),
            emits_on: spec.emits_on.clone(),
            output_group: spec.output_group(),
        };
        bindings_by_ordinal.insert(ordinal, binding);
        pin_infos.insert(
            pin.id.clone(),
            PinInfo {
                pin_id: pin.id.clone(),
                node_id: node.id.clone(),
                node_title: node.title.clone(),
                kind: PinKind::Data,
                side: PinSide::Input,
                ordinal,
                data_type: Some(spec.type_name.clone()),
                pin_name: Some(spec.name.clone()),
            },
        );
    }
    bindings_by_ordinal.into_values().collect()
}

pub(super) fn bind_return_node(
    node: &GraphNode,
    signature: &GraphSignature,
    registry: &NominalRegistry,
    graph_type_params: &[String],
    diagnostics: &mut Vec<Diagnostic>,
    pin_infos: &mut HashMap<String, PinInfo>,
) -> BoundNode {
    let exec_inputs = bind_exec_side(
        node,
        PinSide::Input,
        &pins(node, PinKind::Exec, PinSide::Input),
        1,
        diagnostics,
        pin_infos,
        false,
    );
    let exec_outputs = bind_exec_side(
        node,
        PinSide::Output,
        &pins(node, PinKind::Exec, PinSide::Output),
        0,
        diagnostics,
        pin_infos,
        false,
    );
    let data_inputs = bind_return_data_inputs(
        node,
        &pins(node, PinKind::Data, PinSide::Input),
        &signature.outputs,
        registry,
        graph_type_params,
        diagnostics,
        pin_infos,
    );
    let data_outputs = bind_data_side(
        node,
        PinSide::Output,
        &pins(node, PinKind::Data, PinSide::Output),
        &[],
        diagnostics,
        pin_infos,
        false,
        &[],
        None,
    );
    BoundNode {
        id: node.id.clone(),
        name: RETURN_TITLE.to_string(),
        is_start: false,
        definition: None,
        direction: node.direction,
        exec_inputs,
        exec_outputs,
        data_inputs,
        data_outputs,
        subgraph: None,
        literal_value: None,
        event_name: None,
        event_mode: None,
        event_listeners: Vec::new(),
        signal_id: None,
        signal_key: None,
        signal_unresolved: false,
        variable_name: None,
        intrinsic: None,
        effects: Vec::new(),
        type_params: Vec::new(),
        type_args: std::collections::BTreeMap::new(),
    }
}

pub(super) fn bind_branch_node(
    node: &GraphNode,
    diagnostics: &mut Vec<Diagnostic>,
    pin_infos: &mut HashMap<String, PinInfo>,
) -> BoundNode {
    bind_standard_node(
        node,
        BRANCH_TITLE,
        ExecSpec {
            inputs: 1,
            outputs: 2,
        },
        &[PinSpec::new("condition", "bool")],
        &[],
        None,
        None,
        diagnostics,
        pin_infos,
        None,
    )
}

pub(super) fn bind_fork_node(
    node: &GraphNode,
    diagnostics: &mut Vec<Diagnostic>,
    pin_infos: &mut HashMap<String, PinInfo>,
) -> BoundNode {
    let exec_inputs = bind_exec_side(
        node,
        PinSide::Input,
        &pins(node, PinKind::Exec, PinSide::Input),
        1,
        diagnostics,
        pin_infos,
        false,
    );
    let output_pins = pins(node, PinKind::Exec, PinSide::Output);
    let exec_outputs = if output_pins.len() < 2 {
        diag(
            diagnostics,
            "exec-output-count-mismatch",
            format!(
                "node '{}' ({}) must have at least 2 exec output pins, found {}",
                node.id,
                node.title,
                output_pins.len()
            ),
            Some(&node.id),
        );
        Vec::new()
    } else {
        bind_exec_side(
            node,
            PinSide::Output,
            &output_pins,
            output_pins.len(),
            diagnostics,
            pin_infos,
            false,
        )
    };
    let data_inputs = bind_data_side(
        node,
        PinSide::Input,
        &pins(node, PinKind::Data, PinSide::Input),
        &[],
        diagnostics,
        pin_infos,
        false,
        &[],
        None,
    );
    let data_outputs = bind_data_side(
        node,
        PinSide::Output,
        &pins(node, PinKind::Data, PinSide::Output),
        &[],
        diagnostics,
        pin_infos,
        false,
        &[],
        None,
    );
    BoundNode {
        id: node.id.clone(),
        name: FORK_TITLE.to_string(),
        is_start: false,
        definition: None,
        direction: node.direction,
        exec_inputs,
        exec_outputs,
        data_inputs,
        data_outputs,
        subgraph: None,
        literal_value: None,
        event_name: None,
        event_mode: None,
        event_listeners: Vec::new(),
        signal_id: None,
        signal_key: None,
        signal_unresolved: false,
        variable_name: None,
        intrinsic: None,
        effects: Vec::new(),
        type_params: Vec::new(),
        type_args: std::collections::BTreeMap::new(),
    }
}

pub(super) fn bind_join_node(
    node: &GraphNode,
    diagnostics: &mut Vec<Diagnostic>,
    pin_infos: &mut HashMap<String, PinInfo>,
) -> BoundNode {
    let input_pins = pins(node, PinKind::Exec, PinSide::Input);
    let exec_inputs = if input_pins.len() < 2 {
        diag(
            diagnostics,
            "exec-input-count-mismatch",
            format!(
                "node '{}' ({}) must have at least 2 exec input pins, found {}",
                node.id,
                node.title,
                input_pins.len()
            ),
            Some(&node.id),
        );
        Vec::new()
    } else {
        bind_exec_side(
            node,
            PinSide::Input,
            &input_pins,
            input_pins.len(),
            diagnostics,
            pin_infos,
            false,
        )
    };
    let exec_outputs = bind_exec_side(
        node,
        PinSide::Output,
        &pins(node, PinKind::Exec, PinSide::Output),
        1,
        diagnostics,
        pin_infos,
        false,
    );
    let data_inputs = bind_data_side(
        node,
        PinSide::Input,
        &pins(node, PinKind::Data, PinSide::Input),
        &[],
        diagnostics,
        pin_infos,
        false,
        &[],
        None,
    );
    let data_outputs = bind_data_side(
        node,
        PinSide::Output,
        &pins(node, PinKind::Data, PinSide::Output),
        &[],
        diagnostics,
        pin_infos,
        false,
        &[],
        None,
    );
    BoundNode {
        id: node.id.clone(),
        name: JOIN_TITLE.to_string(),
        is_start: false,
        definition: None,
        direction: node.direction,
        exec_inputs,
        exec_outputs,
        data_inputs,
        data_outputs,
        subgraph: None,
        literal_value: None,
        event_name: None,
        event_mode: None,
        event_listeners: Vec::new(),
        signal_id: None,
        signal_key: None,
        signal_unresolved: false,
        variable_name: None,
        intrinsic: None,
        effects: Vec::new(),
        type_params: Vec::new(),
        type_args: std::collections::BTreeMap::new(),
    }
}

pub(super) fn bind_sequence_node(
    node: &GraphNode,
    diagnostics: &mut Vec<Diagnostic>,
    pin_infos: &mut HashMap<String, PinInfo>,
) -> BoundNode {
    let exec_inputs = bind_exec_side(
        node,
        PinSide::Input,
        &pins(node, PinKind::Exec, PinSide::Input),
        1,
        diagnostics,
        pin_infos,
        false,
    );
    let output_pins = pins(node, PinKind::Exec, PinSide::Output);
    let exec_outputs = if output_pins.len() < 2 {
        diag(
            diagnostics,
            "exec-output-count-mismatch",
            format!(
                "node '{}' ({}) must have at least 2 exec output pins, found {}",
                node.id,
                node.title,
                output_pins.len()
            ),
            Some(&node.id),
        );
        Vec::new()
    } else {
        bind_exec_side(
            node,
            PinSide::Output,
            &output_pins,
            output_pins.len(),
            diagnostics,
            pin_infos,
            false,
        )
    };
    let data_inputs = bind_data_side(
        node,
        PinSide::Input,
        &pins(node, PinKind::Data, PinSide::Input),
        &[],
        diagnostics,
        pin_infos,
        false,
        &[],
        None,
    );
    let data_outputs = bind_data_side(
        node,
        PinSide::Output,
        &pins(node, PinKind::Data, PinSide::Output),
        &[],
        diagnostics,
        pin_infos,
        false,
        &[],
        None,
    );
    BoundNode {
        id: node.id.clone(),
        name: SEQUENCE_TITLE.to_string(),
        is_start: false,
        definition: None,
        direction: node.direction,
        exec_inputs,
        exec_outputs,
        data_inputs,
        data_outputs,
        subgraph: None,
        literal_value: None,
        event_name: None,
        event_mode: None,
        event_listeners: Vec::new(),
        signal_id: None,
        signal_key: None,
        signal_unresolved: false,
        variable_name: None,
        intrinsic: None,
        effects: Vec::new(),
        type_params: Vec::new(),
        type_args: std::collections::BTreeMap::new(),
    }
}
