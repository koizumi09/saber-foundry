//! Signal portal node binding and event config parsing.

use super::*;
use super::pins::*;

pub(super) fn infer_unresolved_signal_specs(node: &GraphNode, side: PinSide) -> Vec<PinSpec> {
    let data_pins = pins(node, PinKind::Data, side);
    if data_pins.is_empty() {
        return Vec::new();
    }
    if data_pins.len() == 1 {
        let label = data_pins[0]
            .label
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .unwrap_or("payload");
        return vec![PinSpec::new(label, "Value")];
    }
    let mut specs = Vec::new();
    for (index, pin) in data_pins.iter().enumerate() {
        let label = pin
            .label
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("value{index}"));
        specs.push(PinSpec::new(label, "Value"));
    }
    specs
}

#[allow(clippy::too_many_arguments)]
pub(super) fn parse_event_config(
    node: &GraphNode,
    diagnostics: &mut Vec<Diagnostic>,
    signals: &IndexMap<String, SignalDef>,
    signals_loaded: bool,
    source_path: &str,
    implicit_signals: &mut IndexMap<String, SignalDef>,
) -> (Option<SignalDef>, String, Option<String>, Option<String>) {
    let Some(config_text) = node.config.as_deref().filter(|text| !text.is_empty()) else {
        diag(
            diagnostics,
            "event-name-missing",
            format!(
                "built-in event node '{}' ({}) needs a signal reference",
                node.id, node.title
            ),
            Some(&node.id),
        );
        return (None, "sequence".to_string(), None, None);
    };
    let parsed: Value = match serde_json::from_str(config_text) {
        Ok(value) => value,
        Err(exc) => {
            diag(
                diagnostics,
                "node-config-invalid",
                format!(
                    "node '{}' ({}) has invalid Saber config JSON: {exc}",
                    node.id, node.title
                ),
                Some(&node.id),
            );
            return (None, "sequence".to_string(), None, None);
        }
    };
    let Some(parsed_obj) = parsed.as_object() else {
        diag(
            diagnostics,
            "node-config-invalid",
            format!(
                "node '{}' ({}) config must be a JSON object",
                node.id, node.title
            ),
            Some(&node.id),
        );
        return (None, "sequence".to_string(), None, None);
    };
    let raw_signal = parsed_obj.get("signal");
    let raw_event = parsed_obj.get("event");
    let signal_ref = raw_signal
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let event_ref = raw_event
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let ref_key = if !signal_ref.is_empty() {
        Some("signal")
    } else if !event_ref.is_empty() {
        Some("event")
    } else {
        None
    };
    let reference = if !signal_ref.is_empty() {
        signal_ref
    } else {
        event_ref
    };
    let raw_mode = parsed_obj
        .get("mode")
        .cloned()
        .unwrap_or(Value::String("sequence".to_string()));
    let mode = match raw_mode.as_str() {
        Some("sequence") => "sequence".to_string(),
        Some("parallel") => "parallel".to_string(),
        _ => {
            diag(
                diagnostics,
                "event-mode-invalid",
                format!(
                    "built-in emit node '{}' has invalid event mode {}; expected 'sequence' or 'parallel'",
                    node.id,
                    py_repr_json(&raw_mode)
                ),
                Some(&node.id),
            );
            "sequence".to_string()
        }
    };
    let Some(ref_key) = ref_key else {
        diag(
            diagnostics,
            "event-name-missing",
            format!(
                "built-in event node '{}' ({}) needs a non-empty signal id or legacy event name",
                node.id, node.title
            ),
            Some(&node.id),
        );
        return (None, mode, None, None);
    };
    let signal_def = if ref_key == "signal" {
        signals.get(reference).cloned()
    } else {
        let by_name = signals
            .values()
            .find(|signal| signal.name == reference)
            .cloned();
        if by_name.is_some() {
            by_name
        } else if !signals_loaded {
            if let Some(existing) = implicit_signals.get(reference).cloned() {
                Some(existing)
            } else {
                let signal = legacy_signal_def(reference, source_path, None);
                implicit_signals.insert(reference.to_string(), signal.clone());
                Some(signal)
            }
        } else {
            None
        }
    };
    let Some(signal_def) = signal_def else {
        warn(
            diagnostics,
            "signal-unresolved",
            format!(
                "built-in event node '{}' ({}) references unresolved signal '{}'; listener stays inactive and firing fails only if reached",
                node.id, node.title, reference
            ),
            Some(&node.id),
        );
        return (
            None,
            mode,
            Some(reference.to_string()),
            if ref_key == "signal" {
                Some(reference.to_string())
            } else {
                None
            },
        );
    };
    (
        Some(signal_def.clone()),
        mode,
        Some(signal_def.name.clone()),
        Some(signal_def.id.clone()),
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn bind_emit_node(
    node: &GraphNode,
    diagnostics: &mut Vec<Diagnostic>,
    pin_infos: &mut HashMap<String, PinInfo>,
    signals: &IndexMap<String, SignalDef>,
    signals_loaded: bool,
    source_path: &str,
    implicit_signals: &mut IndexMap<String, SignalDef>,
) -> BoundNode {
    let (signal_def, event_mode, display_name, signal_id) = parse_event_config(
        node,
        diagnostics,
        signals,
        signals_loaded,
        source_path,
        implicit_signals,
    );
    let (input_specs, signal_key) = if let Some(signal_def) = &signal_def {
        (
            signal_def
                .outputs
                .iter()
                .map(|output| PinSpec::new(&output.name, &output.r#type))
                .collect(),
            Some(signal_def.key()),
        )
    } else {
        (
            infer_unresolved_signal_specs(node, PinSide::Input),
            None,
        )
    };
    let mut bound = bind_standard_node(
        node,
        EMIT_TITLE,
        ExecSpec {
            inputs: 1,
            outputs: 1,
        },
        &input_specs,
        &[],
        None,
        None,
        diagnostics,
        pin_infos,
        None,
    );
    bound.event_name = display_name;
    bound.event_mode = Some(event_mode);
    bound.signal_id = signal_id;
    bound.signal_key = signal_key;
    bound.signal_unresolved = signal_def.is_none();
    bound
}

#[allow(clippy::too_many_arguments)]
pub(super) fn bind_listen_node(
    node: &GraphNode,
    diagnostics: &mut Vec<Diagnostic>,
    pin_infos: &mut HashMap<String, PinInfo>,
    signals: &IndexMap<String, SignalDef>,
    signals_loaded: bool,
    source_path: &str,
    implicit_signals: &mut IndexMap<String, SignalDef>,
) -> BoundNode {
    let (signal_def, _mode, display_name, signal_id) = parse_event_config(
        node,
        diagnostics,
        signals,
        signals_loaded,
        source_path,
        implicit_signals,
    );
    let (output_specs, signal_key) = if let Some(signal_def) = &signal_def {
        (
            signal_def
                .outputs
                .iter()
                .map(|output| PinSpec::new(&output.name, &output.r#type))
                .collect(),
            Some(signal_def.key()),
        )
    } else {
        (
            infer_unresolved_signal_specs(node, PinSide::Output),
            None,
        )
    };
    let mut bound = bind_standard_node(
        node,
        LISTEN_TITLE,
        ExecSpec {
            inputs: 0,
            outputs: 1,
        },
        &[],
        &output_specs,
        None,
        None,
        diagnostics,
        pin_infos,
        None,
    );
    bound.event_name = display_name;
    bound.signal_id = signal_id;
    bound.signal_key = signal_key;
    bound
}

