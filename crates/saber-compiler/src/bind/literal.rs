//! Built-in literal node binding and value type inference.

use super::*;
use super::pins::*;

pub(super) fn bind_literal_node(
    node: &GraphNode,
    diagnostics: &mut Vec<Diagnostic>,
    pin_infos: &mut HashMap<String, PinInfo>,
) -> BoundNode {
    let exec_inputs = bind_exec_side(
        node,
        PinSide::Input,
        &pins(node, PinKind::Exec, PinSide::Input),
        0,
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
    let output_pins = pins(node, PinKind::Data, PinSide::Output);
    let mut data_outputs = Vec::new();
    let mut literal_value = None;
    let mut literal_type = "string".to_string();
    if output_pins.len() != 1 {
        diag(
            diagnostics,
            "data-output-count-mismatch",
            format!(
                "node '{}' ({}) has {} data output pin(s) but catalog expects 1",
                node.id,
                node.title,
                output_pins.len()
            ),
            Some(&node.id),
        );
    } else {
        let pin = output_pins[0];
        match &pin.label {
            Some(label) if !label.trim().is_empty() => {
                literal_value = Some(label.clone());
                literal_type = infer_literal_type(label);
            }
            _ => {
                diag(
                    diagnostics,
                    "literal-value-missing",
                    format!(
                        "built-in literal node '{}' needs a text value inside its rectangle",
                        node.id
                    ),
                    Some(&pin.id),
                );
            }
        }
        data_outputs.push(DataPinBinding {
            pin_id: pin.id.clone(),
            name: "value".to_string(),
            ordinal: 0,
            type_name: literal_type.clone(),
            is_error: false,
            has_default: false,
            default: None,
            is_callable_ref: false,
                value_class: None,
        });
        pin_infos.insert(
            pin.id.clone(),
            PinInfo {
                pin_id: pin.id.clone(),
                node_id: node.id.clone(),
                node_title: node.title.clone(),
                kind: PinKind::Data,
                side: PinSide::Output,
                ordinal: 0,
                data_type: Some(literal_type),
                pin_name: Some("value".to_string()),
            },
        );
    }
    BoundNode {
        id: node.id.clone(),
        name: LITERAL_TITLE.to_string(),
        is_start: false,
        definition: None,
        direction: node.direction,
        exec_inputs,
        exec_outputs,
        data_inputs,
        data_outputs,
        subgraph: None,
        literal_value,
        event_name: None,
        event_mode: None,
        event_listeners: Vec::new(),
        signal_id: None,
        signal_key: None,
        signal_unresolved: false,
        variable_name: None,
        expose_reference: false,
        callable_frozen: true,
        intrinsic: None,
        effects: Vec::new(),
        invocation: Invocation::Stateless,
        type_params: Vec::new(),
        type_args: std::collections::BTreeMap::new(),
    }
}

