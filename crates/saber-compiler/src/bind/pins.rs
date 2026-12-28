//! Exec/data pin binding, defaults, and catalog node binding.

use super::*;

pub(super) fn pins(node: &GraphNode, kind: PinKind, side: PinSide) -> Vec<&GraphPin> {
    node.pins
        .iter()
        .filter(|pin| pin.kind == kind && pin.side == side)
        .collect()
}

pub(super) fn bind_exec_side(
    node: &GraphNode,
    side: PinSide,
    spatial_pins: &[&GraphPin],
    expected_count: usize,
    diagnostics: &mut Vec<Diagnostic>,
    pin_infos: &mut HashMap<String, PinInfo>,
    error_last: bool,
) -> Vec<ExecPinBinding> {
    let side_name = side.as_str();
    let count_code = if side == PinSide::Input {
        "exec-input-count-mismatch"
    } else {
        "exec-output-count-mismatch"
    };
    if spatial_pins.len() != expected_count {
        diag(
            diagnostics,
            count_code,
            format!(
                "node '{}' ({}) has {} exec {} pin(s) but catalog expects {}",
                node.id,
                node.title,
                spatial_pins.len(),
                side_name,
                expected_count
            ),
            Some(&node.id),
        );
        return Vec::new();
    }
    if expected_count == 0 {
        return Vec::new();
    }
    if expected_count == 1 {
        let pin = spatial_pins[0];
        let binding = ExecPinBinding {
            pin_id: pin.id.clone(),
            ordinal: 0,
            is_error: error_last,
        };
        pin_infos.insert(
            pin.id.clone(),
            PinInfo {
                pin_id: pin.id.clone(),
                node_id: node.id.clone(),
                node_title: node.title.clone(),
                kind: PinKind::Exec,
                side,
                ordinal: 0,
                data_type: None,
                pin_name: None,
            },
        );
        return vec![binding];
    }
    let mut parsed: Vec<(u128, &GraphPin)> = Vec::new();
    let mut seen_values: HashMap<u128, String> = HashMap::new();
    let mut valid = true;
    for pin in spatial_pins {
        let Some(raw_label) = &pin.label else {
            diag(
                diagnostics,
                "exec-pin-missing-label",
                format!(
                    "exec {} pin '{}' on node '{}' ({}) needs a numeric ordering label",
                    side_name, pin.id, node.id, node.title
                ),
                Some(&pin.id),
            );
            valid = false;
            continue;
        };
        let label = raw_label.trim();
        if label.is_empty() || !label.chars().all(|ch| ch.is_ascii_digit()) {
            diag(
                diagnostics,
                "exec-pin-non-numeric-label",
                format!(
                    "exec {} pin '{}' on node '{}' ({}) has non-numeric label '{}'",
                    side_name, pin.id, node.id, node.title, raw_label
                ),
                Some(&pin.id),
            );
            valid = false;
            continue;
        }
        let value: u128 = match label.parse() {
            Ok(value) => value,
            Err(_) => {
                diag(
                    diagnostics,
                    "exec-pin-non-numeric-label",
                    format!(
                        "exec {} pin '{}' on node '{}' ({}) has non-numeric label '{}'",
                        side_name, pin.id, node.id, node.title, raw_label
                    ),
                    Some(&pin.id),
                );
                valid = false;
                continue;
            }
        };
        if let Some(previous) = seen_values.get(&value) {
            diag(
                diagnostics,
                "exec-pin-duplicate-label",
                format!(
                    "exec {} pin '{}' on node '{}' ({}) reuses ordering value {} from pin '{}'",
                    side_name, pin.id, node.id, node.title, value, previous
                ),
                Some(&pin.id),
            );
            valid = false;
            continue;
        }
        seen_values.insert(value, pin.id.clone());
        parsed.push((value, pin));
    }
    if !valid || parsed.len() != expected_count {
        return Vec::new();
    }
    parsed.sort_by_key(|(value, _)| *value);
    let mut bindings = Vec::with_capacity(parsed.len());
    for (ordinal, (_, pin)) in parsed.into_iter().enumerate() {
        let is_error = error_last && ordinal == expected_count - 1;
        bindings.push(ExecPinBinding {
            pin_id: pin.id.clone(),
            ordinal,
            is_error,
        });
        pin_infos.insert(
            pin.id.clone(),
            PinInfo {
                pin_id: pin.id.clone(),
                node_id: node.id.clone(),
                node_title: node.title.clone(),
                kind: PinKind::Exec,
                side,
                ordinal,
                data_type: None,
                pin_name: None,
            },
        );
    }
    bindings
}

pub(super) fn bind_default(
    node: &GraphNode,
    spec: &PinSpec,
    side: PinSide,
    definition: Option<&NodeSpec>,
    diagnostics: &mut Vec<Diagnostic>,
) -> (bool, Option<saber_wire::CanonicalValue>) {
    if !spec.has_default {
        return (false, None);
    }
    if side != PinSide::Input {
        diag(
            diagnostics,
            "data-default-not-allowed",
            format!(
                "data output '{}' of node '{}' ({}) cannot declare a default value; defaults are only allowed on inputs",
                spec.name, node.id, node.title
            ),
            Some(&node.id),
        );
        return (false, None);
    }
    let schema = TypeSystemIndex::shared();
    let registry = definition
        .map(|spec| spec.types.clone())
        .unwrap_or_default();
    let type_params: Vec<String> = definition
        .map(|spec| spec.type_params.clone())
        .unwrap_or_default();
    let type_context = registry.type_context_with_params(type_params.iter().cloned());
    let parsed = match saber_wire::TypeSpec::parse_in_context(
        spec.type_name.trim(),
        schema,
        &type_context,
    ) {
        Ok(parsed) => parsed,
        Err(exc) => {
            diag(
                diagnostics,
                "data-default-invalid",
                format!(
                    "default for input '{}' of node '{}' ({}) has invalid type '{}': {}",
                    spec.name, node.id, node.title, spec.type_name, exc.message
                ),
                Some(&node.id),
            );
            return (false, None);
        }
    };
    if parsed.is_resource() || parsed.contains_resource() {
        diag(
            diagnostics,
            "data-default-not-allowed",
            format!(
                "default for input '{}' of node '{}' ({}) is not allowed on resource-typed pins",
                spec.name, node.id, node.title
            ),
            Some(&node.id),
        );
        return (false, None);
    }
    let raw_default = spec
        .default
        .clone()
        .unwrap_or(saber_wire::CanonicalValue::Null);
    if crate::catalog::spec_contains_type_param(&parsed, &type_params) {
        // Generic defaults stay structurally unvalidated until monomorphization.
        return (true, Some(raw_default));
    }
    let result = if parsed.contains_nominal() {
        registry
            .coerce_value(
                &raw_default,
                &parsed,
                &format!("input '{}' default", spec.name),
            )
            .map_err(|exc| exc.message)
    } else {
        coerce_canonical_value(
            &raw_default,
            &parsed,
            &format!("input '{}' default", spec.name),
        )
        .map_err(|exc| exc.message)
    };
    match result {
        Ok(default) => (true, Some(default)),
        Err(message) => {
            diag(
                diagnostics,
                "data-default-invalid",
                format!(
                    "default for input '{}' of node '{}' ({}) is invalid: {}",
                    spec.name, node.id, node.title, message
                ),
                Some(&node.id),
            );
            (false, None)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn bind_data_side(
    node: &GraphNode,
    side: PinSide,
    spatial_pins: &[&GraphPin],
    specs: &[PinSpec],
    diagnostics: &mut Vec<Diagnostic>,
    pin_infos: &mut HashMap<String, PinInfo>,
    error_last: bool,
    accepted_labels: &[&str],
    definition: Option<&NodeSpec>,
) -> Vec<DataPinBinding> {
    let side_name = side.as_str();
    let count_code = if side == PinSide::Input {
        "data-input-count-mismatch"
    } else {
        "data-output-count-mismatch"
    };
    if spatial_pins.len() != specs.len() {
        diag(
            diagnostics,
            count_code,
            format!(
                "node '{}' ({}) has {} data {} pin(s) but catalog expects {}",
                node.id,
                node.title,
                spatial_pins.len(),
                side_name,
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
    if specs.len() == 1 {
        let spec = &specs[0];
        let pin = spatial_pins[0];
        if let Some(label) = &pin.label {
            if label != &spec.name && !accepted_labels.contains(&label.as_str()) {
                diag(
                    diagnostics,
                    "data-label-mismatch",
                    format!(
                        "data {} pin '{}' on node '{}' ({}) is labeled '{}' but catalog expects '{}'",
                        side_name, pin.id, node.id, node.title, label, spec.name
                    ),
                    Some(&pin.id),
                );
                return Vec::new();
            }
        }
        let (has_default, default) = bind_default(node, spec, side, definition, diagnostics);
        let binding = DataPinBinding {
            pin_id: pin.id.clone(),
            name: spec.name.clone(),
            ordinal: 0,
            type_name: spec.type_name.clone(),
            is_error: error_last,
            has_default,
            default,
            is_callable_ref: spec.type_name == "callable" && spec.name == "callable_ref",
            value_class: spec.value_class.clone(),
        };
        pin_infos.insert(
            pin.id.clone(),
            PinInfo {
                pin_id: pin.id.clone(),
                node_id: node.id.clone(),
                node_title: node.title.clone(),
                kind: PinKind::Data,
                side,
                ordinal: 0,
                data_type: Some(spec.type_name.clone()),
                pin_name: Some(spec.name.clone()),
            },
        );
        return vec![binding];
    }
    let expected_names = specs
        .iter()
        .map(|spec| format!("'{}'", spec.name))
        .collect::<Vec<_>>()
        .join(", ");
    let mut seen_labels: HashSet<String> = HashSet::new();
    let mut bindings_by_ordinal: BTreeMap<usize, DataPinBinding> = BTreeMap::new();
    for pin in spatial_pins {
        let Some(raw_label) = &pin.label else {
            diag(
                diagnostics,
                "data-pin-missing-label",
                format!(
                    "data {} pin '{}' on node '{}' ({}) needs a label; expected one of {}",
                    side_name, pin.id, node.id, node.title, expected_names
                ),
                Some(&pin.id),
            );
            continue;
        };
        let label = raw_label.trim().to_string();
        if seen_labels.contains(&label) {
            diag(
                diagnostics,
                "data-pin-duplicate-label",
                format!(
                    "data {} pin '{}' on node '{}' ({}) duplicates label '{}'",
                    side_name, pin.id, node.id, node.title, label
                ),
                Some(&pin.id),
            );
            continue;
        }
        let Some((ordinal, spec)) = spec_by_name.get(label.as_str()).copied() else {
            diag(
                diagnostics,
                "data-pin-unknown-label",
                format!(
                    "data {} pin '{}' on node '{}' ({}) is labeled '{}', which is not in the catalog's {}s: {}",
                    side_name, pin.id, node.id, node.title, label, side_name, expected_names
                ),
                Some(&pin.id),
            );
            continue;
        };
        seen_labels.insert(label);
        let (has_default, default) = bind_default(node, spec, side, definition, diagnostics);
        let is_error = error_last && ordinal == specs.len() - 1;
        let binding = DataPinBinding {
            pin_id: pin.id.clone(),
            name: spec.name.clone(),
            ordinal,
            type_name: spec.type_name.clone(),
            is_error,
            has_default,
            default,
            is_callable_ref: spec.type_name == "callable" && spec.name == "callable_ref",
            value_class: spec.value_class.clone(),
        };
        bindings_by_ordinal.insert(ordinal, binding);
        pin_infos.insert(
            pin.id.clone(),
            PinInfo {
                pin_id: pin.id.clone(),
                node_id: node.id.clone(),
                node_title: node.title.clone(),
                kind: PinKind::Data,
                side,
                ordinal,
                data_type: Some(spec.type_name.clone()),
                pin_name: Some(spec.name.clone()),
            },
        );
    }
    bindings_by_ordinal.into_values().collect()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn bind_standard_node(
    node: &GraphNode,
    name: &str,
    exec_spec: ExecSpec,
    input_specs: &[PinSpec],
    output_specs: &[PinSpec],
    error_spec: Option<&PinSpec>,
    definition: Option<NodeSpec>,
    diagnostics: &mut Vec<Diagnostic>,
    pin_infos: &mut HashMap<String, PinInfo>,
    subgraph: Option<Arc<BoundGraph>>,
) -> BoundNode {
    let error_exec_count = if error_spec.is_some() { 1 } else { 0 };
    let exec_inputs = bind_exec_side(
        node,
        PinSide::Input,
        &pins(node, PinKind::Exec, PinSide::Input),
        exec_spec.inputs,
        diagnostics,
        pin_infos,
        false,
    );
    let exec_outputs = bind_exec_side(
        node,
        PinSide::Output,
        &pins(node, PinKind::Exec, PinSide::Output),
        exec_spec.outputs + error_exec_count,
        diagnostics,
        pin_infos,
        error_spec.is_some(),
    );
    let (intrinsic, effects, invocation, type_params) = match definition.as_ref() {
        Some(spec) => (
            spec.intrinsic.clone(),
            spec.effects.clone(),
            spec.invocation,
            spec.type_params.clone(),
        ),
        None => (None, Vec::new(), Invocation::Stateless, Vec::new()),
    };
    let data_inputs = bind_data_side(
        node,
        PinSide::Input,
        &pins(node, PinKind::Data, PinSide::Input),
        input_specs,
        diagnostics,
        pin_infos,
        false,
        &[],
        definition.as_ref(),
    );
    let mut combined_output_specs = output_specs.to_vec();
    if let Some(error_spec) = error_spec {
        combined_output_specs.push(error_spec.clone());
    }
    let data_outputs = bind_data_side(
        node,
        PinSide::Output,
        &pins(node, PinKind::Data, PinSide::Output),
        &combined_output_specs,
        diagnostics,
        pin_infos,
        error_spec.is_some(),
        &[],
        definition.as_ref(),
    );
    BoundNode {
        id: node.id.clone(),
        name: name.to_string(),
        is_start: false,
        definition,
        direction: node.direction,
        exec_inputs,
        exec_outputs,
        data_inputs,
        data_outputs,
        subgraph,
        literal_value: None,
        event_name: None,
        event_mode: None,
        event_listeners: Vec::new(),
        signal_id: None,
        signal_key: None,
        signal_unresolved: false,
        variable_name: None,
        expose_reference: false,
        callable_frozen: true,
        intrinsic,
        effects,
        invocation,
        type_params,
        type_args: std::collections::BTreeMap::new(),
    }
}

pub(super) fn bind_catalog_node(
    node: &GraphNode,
    spec: &NodeSpec,
    diagnostics: &mut Vec<Diagnostic>,
    pin_infos: &mut HashMap<String, PinInfo>,
    subgraph: Option<Arc<BoundGraph>>,
    expose_reference: bool,
    callable_frozen: bool,
) -> BoundNode {
    let mut output_specs = spec.outputs.clone();
    if expose_reference {
        output_specs.push(PinSpec::new("callable_ref", "callable"));
    }
    let mut bound = bind_standard_node(
        node,
        &node.title,
        spec.exec,
        &spec.inputs,
        &output_specs,
        spec.error.as_ref(),
        Some(spec.clone()),
        diagnostics,
        pin_infos,
        subgraph,
    );
    bound.expose_reference = expose_reference;
    bound.callable_frozen = callable_frozen;
    bound
}

