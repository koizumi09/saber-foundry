//! Start node binding and top-level graph signature derivation.

use super::control::parse_start_input_label;
use super::pins::*;
use super::*;

pub(super) fn bind_start_data_outputs(
    node: &GraphNode,
    data_outputs: &[&GraphPin],
    specs: Option<&[PinSpec]>,
    registry: &NominalRegistry,
    graph_type_params: &[String],
    diagnostics: &mut Vec<Diagnostic>,
    pin_infos: &mut HashMap<String, PinInfo>,
) -> Vec<DataPinBinding> {
    let Some(specs) = specs else {
        let mut ordered: Vec<&GraphPin> = data_outputs.to_vec();
        ordered.sort_by(|a, b| {
            a.center
                .y
                .partial_cmp(&b.center.y)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| {
                    a.center
                        .x
                        .partial_cmp(&b.center.x)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        });
        let mut bindings = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for (ordinal, pin) in ordered.iter().enumerate() {
            let Some(raw_label) = &pin.label else {
                diag(
                    diagnostics,
                    "data-pin-missing-label",
                    format!(
                        "data output pin '{}' on node '{}' ({}) needs a label",
                        pin.id, node.id, node.title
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
                        "data output pin '{}' on node '{}' ({}) needs a label",
                        pin.id, node.id, node.title
                    ),
                    Some(&pin.id),
                );
                continue;
            }
            let (name, declared_type) = parse_start_input_label(raw_label);
            if name.is_empty() {
                diag(
                    diagnostics,
                    "data-pin-missing-label",
                    format!(
                        "data output pin '{}' on node '{}' ({}) needs a label",
                        pin.id, node.id, node.title
                    ),
                    Some(&pin.id),
                );
                continue;
            }
            if let Some(declared) = declared_type.as_deref() {
                match validate_interface_type_text(declared, registry, graph_type_params) {
                    Ok(_) => {}
                    Err(InterfaceTypeError::Dynamic) => {
                        diag(
                            diagnostics,
                            "dynamic-pin-not-allowed",
                            format!(
                                "data output pin '{}' on node '{}' ({}) declares type 'dynamic'; graph input signatures cannot use the 'dynamic' pin type",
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
                                "data output pin '{}' on node '{}' ({}) declares invalid type '{}': {}",
                                pin.id, node.id, node.title, declared, message
                            ),
                            Some(&pin.id),
                        );
                        continue;
                    }
                }
            }
            if !seen.insert(name.clone()) {
                diag(
                    diagnostics,
                    "data-pin-duplicate-label",
                    format!(
                        "data output pin '{}' on node '{}' ({}) duplicates label '{}'",
                        pin.id, node.id, node.title, name
                    ),
                    Some(&pin.id),
                );
                continue;
            }
            let data_type = declared_type.unwrap_or_else(|| "Value".to_string());
            bindings.push(DataPinBinding {
                pin_id: pin.id.clone(),
                name: name.clone(),
                ordinal,
                type_name: data_type.clone(),
                is_error: false,
                has_default: false,
                default: None,
                value_class: None,
                emits_on: None,
                output_group: 0,
            });
            pin_infos.insert(
                pin.id.clone(),
                PinInfo {
                    pin_id: pin.id.clone(),
                    node_id: node.id.clone(),
                    node_title: node.title.clone(),
                    kind: PinKind::Data,
                    side: PinSide::Output,
                    ordinal,
                    data_type: Some(data_type),
                    pin_name: Some(name),
                },
            );
        }
        return bindings;
    };

    if data_outputs.len() != specs.len() {
        diag(
            diagnostics,
            "data-output-count-mismatch",
            format!(
                "node '{}' ({}) has {} data output pin(s) but catalog expects {}",
                node.id,
                node.title,
                data_outputs.len(),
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
    for pin in data_outputs {
        let Some(raw_label) = &pin.label else {
            diag(
                diagnostics,
                "data-pin-missing-label",
                format!(
                    "data output pin '{}' on node '{}' ({}) needs a label; expected one of {}",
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
                    "data output pin '{}' on node '{}' ({}) needs a label; expected one of {}",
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
                            "data output pin '{}' on node '{}' ({}) declares type 'dynamic'; graph input signatures cannot use the 'dynamic' pin type",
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
                            "data output pin '{}' on node '{}' ({}) declares invalid type '{}': {}",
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
                    "data output pin '{}' on node '{}' ({}) duplicates label '{}'",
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
                        "data output pin '{}' on node '{}' ({}) is labeled '{}' but catalog expects '{}'",
                        pin.id, node.id, node.title, name, specs[0].name
                    ),
                    Some(&pin.id),
                );
            } else {
                diag(
                    diagnostics,
                    "data-pin-unknown-label",
                    format!(
                        "data output pin '{}' on node '{}' ({}) is labeled '{}', which is not in the catalog's inputs: {}",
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
                    "start-input-type-mismatch",
                    format!(
                        "data output pin '{}' on node '{}' ({}) declares type '{}' for input '{}' but the graph signature expects '{}'",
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
                side: PinSide::Output,
                ordinal,
                data_type: Some(spec.type_name.clone()),
                pin_name: Some(spec.name.clone()),
            },
        );
    }
    bindings_by_ordinal.into_values().collect()
}

pub(super) fn bind_start_node(
    node: &GraphNode,
    signature: Option<&GraphSignature>,
    registry: &NominalRegistry,
    graph_type_params: &[String],
    diagnostics: &mut Vec<Diagnostic>,
    pin_infos: &mut HashMap<String, PinInfo>,
) -> BoundNode {
    let exec_inputs = pins(node, PinKind::Exec, PinSide::Input);
    let exec_outputs = pins(node, PinKind::Exec, PinSide::Output);
    let data_inputs = pins(node, PinKind::Data, PinSide::Input);
    let data_outputs = pins(node, PinKind::Data, PinSide::Output);
    if !exec_inputs.is_empty() {
        diag(
            diagnostics,
            "start-exec-inputs-not-allowed",
            format!(
                "built-in start node '{}' must not have exec input pins",
                node.id
            ),
            Some(&node.id),
        );
    }
    if exec_outputs.len() != 1 {
        diag(
            diagnostics,
            "start-exec-output-count-mismatch",
            format!(
                "built-in start node '{}' must have exactly 1 exec output pin, found {}",
                node.id,
                exec_outputs.len()
            ),
            Some(&node.id),
        );
    }
    if !data_inputs.is_empty() {
        diag(
            diagnostics,
            "start-data-inputs-not-allowed",
            format!(
                "built-in start node '{}' must not have data input pins",
                node.id
            ),
            Some(&node.id),
        );
    }
    let bound_data_outputs = bind_start_data_outputs(
        node,
        &data_outputs,
        signature.map(|signature| signature.inputs.as_slice()),
        registry,
        graph_type_params,
        diagnostics,
        pin_infos,
    );
    let bound_exec_outputs = if exec_outputs.len() == 1 {
        let pin = exec_outputs[0];
        pin_infos.insert(
            pin.id.clone(),
            PinInfo {
                pin_id: pin.id.clone(),
                node_id: node.id.clone(),
                node_title: node.title.clone(),
                kind: PinKind::Exec,
                side: PinSide::Output,
                ordinal: 0,
                data_type: None,
                pin_name: None,
            },
        );
        vec![ExecPinBinding {
            pin_id: pin.id.clone(),
            ordinal: 0,
            is_error: false,
        }]
    } else {
        Vec::new()
    };
    BoundNode {
        id: node.id.clone(),
        name: START_TITLE.to_string(),
        is_start: true,
        definition: None,
        direction: node.direction,
        exec_inputs: Vec::new(),
        exec_outputs: bound_exec_outputs,
        data_inputs: Vec::new(),
        data_outputs: bound_data_outputs,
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

pub(super) fn derive_top_level_signature(
    start_nodes: &[&GraphNode],
    return_nodes: &[&GraphNode],
    registry: &NominalRegistry,
    graph_type_params: &[String],
    diagnostics: &mut Vec<Diagnostic>,
) -> GraphSignature {
    let parse_pins = |node: &GraphNode,
                      data_pins: &[&GraphPin],
                      side: PinSide,
                      diagnostics: &mut Vec<Diagnostic>| {
        let mut ordered = data_pins.to_vec();
        ordered.sort_by(|a, b| {
            a.center
                .y
                .partial_cmp(&b.center.y)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| {
                    a.center
                        .x
                        .partial_cmp(&b.center.x)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        });
        let mut specs = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let side_name = side.as_str();
        for pin in ordered {
            let Some(raw_label) = &pin.label else {
                diag(
                    diagnostics,
                    "data-pin-missing-label",
                    format!(
                        "data {side_name} pin '{}' on node '{}' ({}) needs a label",
                        pin.id, node.id, node.title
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
                        "data {side_name} pin '{}' on node '{}' ({}) needs a label",
                        pin.id, node.id, node.title
                    ),
                    Some(&pin.id),
                );
                continue;
            }
            let (name, declared_type) = parse_start_input_label(raw_label);
            if name.is_empty() {
                diag(
                    diagnostics,
                    "data-pin-missing-label",
                    format!(
                        "data {side_name} pin '{}' on node '{}' ({}) needs a label",
                        pin.id, node.id, node.title
                    ),
                    Some(&pin.id),
                );
                continue;
            }
            if let Some(declared) = declared_type.as_deref() {
                match validate_interface_type_text(declared, registry, graph_type_params) {
                    Ok(_) => {}
                    Err(InterfaceTypeError::Dynamic) => {
                        diag(
                            diagnostics,
                            "dynamic-pin-not-allowed",
                            format!(
                                "data {side_name} pin '{}' on node '{}' ({}) declares type 'dynamic'; graph signatures cannot use the 'dynamic' pin type",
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
                                "data {side_name} pin '{}' on node '{}' ({}) declares invalid type '{}': {}",
                                pin.id, node.id, node.title, declared, message
                            ),
                            Some(&pin.id),
                        );
                        continue;
                    }
                }
            }
            if !seen.insert(name.clone()) {
                diag(
                    diagnostics,
                    "data-pin-duplicate-label",
                    format!(
                        "data {side_name} pin '{}' on node '{}' ({}) duplicates label '{}'",
                        pin.id, node.id, node.title, name
                    ),
                    Some(&pin.id),
                );
                continue;
            }
            specs.push(PinSpec::new(
                name,
                declared_type.unwrap_or_else(|| "Value".to_string()),
            ));
        }
        specs
    };
    let inputs = if start_nodes.len() == 1 {
        let start = start_nodes[0];
        let start_pins = pins(start, PinKind::Data, PinSide::Output);
        parse_pins(start, &start_pins, PinSide::Output, diagnostics)
    } else {
        Vec::new()
    };
    let outputs = if let Some(first) = return_nodes.first() {
        let return_pins = pins(first, PinKind::Data, PinSide::Input);
        parse_pins(first, &return_pins, PinSide::Input, diagnostics)
    } else {
        Vec::new()
    };
    GraphSignature { inputs, outputs }
}
