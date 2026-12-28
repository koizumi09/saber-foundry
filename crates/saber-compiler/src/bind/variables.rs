//! Graph variable and tuple-unpacking built-in node binding.

use super::pins::*;
use super::*;

pub(super) fn bind_var_node(
    node: &GraphNode,
    variables: &IndexMap<String, GraphVariable>,
    diagnostics: &mut Vec<Diagnostic>,
    pin_infos: &mut HashMap<String, PinInfo>,
) -> BoundNode {
    let config = parse_config_object(node, diagnostics);
    let var_name = config
        .get("variable")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let variable = variables.get(&var_name);
    if var_name.is_empty() {
        diag(
            diagnostics,
            "var-name-missing",
            format!("var node '{}' needs a variable name", node.id),
            Some(&node.id),
        );
    } else if variable.is_none() {
        diag(
            diagnostics,
            "var-unknown",
            format!(
                "var node '{}' references unknown graph variable '{}'",
                node.id, var_name
            ),
            Some(&node.id),
        );
    }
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
    let var_type = variable
        .map(|variable| variable.r#type.clone())
        .unwrap_or_else(|| "queue".to_string());
    let pin_name = if var_name.is_empty() {
        "value".to_string()
    } else {
        var_name.clone()
    };
    let data_outputs = bind_data_side(
        node,
        PinSide::Output,
        &pins(node, PinKind::Data, PinSide::Output),
        &[PinSpec::new(&pin_name, &var_type)],
        diagnostics,
        pin_infos,
        false,
        &["value"],
        None,
    );
    BoundNode {
        id: node.id.clone(),
        name: VAR_TITLE.to_string(),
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
        variable_name: if var_name.is_empty() {
            None
        } else {
            Some(var_name)
        },
        expose_reference: false,
        callable_frozen: true,
        intrinsic: None,
        effects: Vec::new(),
        invocation: Invocation::Stateless,
        type_params: Vec::new(),
        type_args: std::collections::BTreeMap::new(),
    }
}

pub(super) fn bind_var_set_node(
    node: &GraphNode,
    variables: &IndexMap<String, GraphVariable>,
    diagnostics: &mut Vec<Diagnostic>,
    pin_infos: &mut HashMap<String, PinInfo>,
) -> BoundNode {
    let config = parse_config_object(node, diagnostics);
    let var_name = config
        .get("variable")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let variable = variables.get(&var_name);
    if var_name.is_empty() {
        diag(
            diagnostics,
            "var-name-missing",
            format!("var_set node '{}' needs a variable name", node.id),
            Some(&node.id),
        );
    } else if variable.is_none() {
        diag(
            diagnostics,
            "var-unknown",
            format!(
                "var_set node '{}' references unknown graph variable '{}'",
                node.id, var_name
            ),
            Some(&node.id),
        );
    } else if variable
        .map(|variable| variable.is_queue())
        .unwrap_or(false)
    {
        diag(
            diagnostics,
            "var-type",
            format!(
                "var_set node '{}' cannot set queue variable '{}'; use queue nodes instead",
                node.id, var_name
            ),
            Some(&node.id),
        );
    }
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
        1,
        diagnostics,
        pin_infos,
        false,
    );
    let var_type = variable
        .map(|variable| variable.r#type.clone())
        .unwrap_or_else(|| "Value".to_string());
    let pin_name = if var_name.is_empty() {
        "value".to_string()
    } else {
        var_name.clone()
    };
    let data_inputs = bind_data_side(
        node,
        PinSide::Input,
        &pins(node, PinKind::Data, PinSide::Input),
        &[PinSpec::new(&pin_name, &var_type)],
        diagnostics,
        pin_infos,
        false,
        &["value"],
        None,
    );
    let raw_data_outputs = pins(node, PinKind::Data, PinSide::Output);
    let data_outputs = if !raw_data_outputs.is_empty() {
        bind_data_side(
            node,
            PinSide::Output,
            &raw_data_outputs,
            &[PinSpec::new(&pin_name, &var_type)],
            diagnostics,
            pin_infos,
            false,
            &["value"],
            None,
        )
    } else {
        Vec::new()
    };
    BoundNode {
        id: node.id.clone(),
        name: VAR_SET_TITLE.to_string(),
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
        variable_name: if var_name.is_empty() {
            None
        } else {
            Some(var_name)
        },
        expose_reference: false,
        callable_frozen: true,
        intrinsic: None,
        effects: Vec::new(),
        invocation: Invocation::Stateless,
        type_params: Vec::new(),
        type_args: std::collections::BTreeMap::new(),
    }
}

pub(super) fn bind_break_tuple_node(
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
        &[PinSpec::new("tuple", "Value")],
        diagnostics,
        pin_infos,
        false,
        &[],
        None,
    );
    let output_pins = pins(node, PinKind::Data, PinSide::Output);
    if output_pins.is_empty() {
        diag(
            diagnostics,
            "data-output-count-mismatch",
            format!(
                "node '{}' (break_tuple) needs at least 1 data output pin",
                node.id
            ),
            Some(&node.id),
        );
    }
    let mut bindings = Vec::new();
    let mut seen = HashSet::new();
    for (ordinal, pin) in output_pins.iter().enumerate() {
        let label = pin
            .label
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("item{ordinal}"));
        if !seen.insert(label.clone()) {
            diag(
                diagnostics,
                "data-pin-duplicate-label",
                format!(
                    "break_tuple node '{}' duplicates output label '{}'",
                    node.id, label
                ),
                Some(&pin.id),
            );
            continue;
        }
        bindings.push(DataPinBinding {
            pin_id: pin.id.clone(),
            name: label.clone(),
            ordinal,
            type_name: "Value".to_string(),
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
                ordinal,
                data_type: Some("Value".to_string()),
                pin_name: Some(label),
            },
        );
    }
    BoundNode {
        id: node.id.clone(),
        name: BREAK_TUPLE_TITLE.to_string(),
        is_start: false,
        definition: None,
        direction: node.direction,
        exec_inputs,
        exec_outputs,
        data_inputs,
        data_outputs: bindings,
        subgraph: None,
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
        intrinsic: None,
        effects: Vec::new(),
        invocation: Invocation::Stateless,
        type_params: Vec::new(),
        type_args: std::collections::BTreeMap::new(),
    }
}
