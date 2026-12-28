//! Whole-graph binding entry point and wire validation.

use super::control::*;
use super::generics::{
    merged_catalog_registry, parse_wire_type, solve_and_specialize, wire_types_compatible,
};
use super::literal::*;
use super::pins::*;
use super::signals::*;
use super::start::*;
use super::variables::*;
use super::*;
use saber_wire::{format_type, TypeSpec};

fn node_is_non_abstract_python_script(node: &BoundNode) -> bool {
    node.definition
        .as_ref()
        .map(|definition| {
            definition.kind == NodeKind::Script
                && definition.language.as_deref() == Some("python")
                && !definition.abstract_node
        })
        .unwrap_or(false)
}

fn legacy_error_output(node: &BoundNode, binding: &DataPinBinding) -> bool {
    binding.is_error || (node.is_await() && binding.name == "error")
}

fn wire_compatibility(
    source_type: &TypeSpec,
    target_type: &TypeSpec,
    source_python: bool,
    target_python: bool,
    source_error: bool,
    target_error: bool,
) -> Result<(), String> {
    let source_dynamic = source_type.contains_dynamic();
    let target_dynamic = target_type.contains_dynamic();
    if source_dynamic || target_dynamic {
        if !source_type.is_dynamic() || !target_type.is_dynamic() {
            if source_dynamic && !source_type.is_dynamic()
                || target_dynamic && !target_type.is_dynamic()
            {
                return Err(
                    "the 'dynamic' pin type is only allowed at the top level of a pin"
                        .to_string(),
                );
            }
        }
        if source_error || target_error {
            return Err(
                "error pins keep their structured Error routing and cannot use the 'dynamic' pin type"
                    .to_string(),
            );
        }
        if source_type.is_resource()
            || source_type.contains_resource()
            || target_type.is_resource()
            || target_type.contains_resource()
        {
            return Err(
                "resource types cannot flow through the 'dynamic' pin type".to_string(),
            );
        }
        if source_type.is_dynamic() && target_type.is_dynamic() {
            if source_python && target_python {
                return Ok(());
            }
            return Err(
                "the 'dynamic' pin type is only allowed on non-abstract Python script nodes"
                    .to_string(),
            );
        }
        if source_type.is_dynamic() {
            if !(source_python && target_python) {
                return Err(
                    "a dynamic output must be annotated with a concrete type before connecting to a non-Python-script target"
                        .to_string(),
                );
            }
            return Ok(());
        }
        // Concrete canonical data -> dynamic input.
        if !target_python {
            return Err(
                "the 'dynamic' pin type is only allowed on non-abstract Python script nodes"
                    .to_string(),
            );
        }
        return Ok(());
    }
    if wire_types_compatible(source_type, target_type) {
        Ok(())
    } else {
        Err(format!(
            "type '{}' is not compatible with type '{}'",
            format_type(source_type),
            format_type(target_type)
        ))
    }
}

#[allow(clippy::too_many_arguments)]
pub fn bind_graph(
    graph: &SpatialGraph,
    catalog: &IndexMap<String, NodeSpec>,
    signature: Option<GraphSignature>,
    subgraphs: Option<&HashMap<String, Arc<BoundGraph>>>,
    variables: Option<&IndexMap<String, GraphVariable>>,
    signals: Option<&IndexMap<String, SignalDef>>,
    local_signals: Option<&[SignalDef]>,
    signals_loaded: bool,
    source_path: Option<&Path>,
) -> BindingResult {
    bind_graph_with_type_params(
        graph,
        catalog,
        signature,
        subgraphs,
        variables,
        signals,
        local_signals,
        signals_loaded,
        source_path,
        &[],
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn bind_graph_with_type_params(
    graph: &SpatialGraph,
    catalog: &IndexMap<String, NodeSpec>,
    signature: Option<GraphSignature>,
    subgraphs: Option<&HashMap<String, Arc<BoundGraph>>>,
    variables: Option<&IndexMap<String, GraphVariable>>,
    signals: Option<&IndexMap<String, SignalDef>>,
    local_signals: Option<&[SignalDef]>,
    signals_loaded: bool,
    source_path: Option<&Path>,
    graph_type_params: &[String],
) -> BindingResult {
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut pin_infos: HashMap<String, PinInfo> = HashMap::new();
    let mut bound_nodes: Vec<BoundNode> = Vec::new();
    let empty_variables: IndexMap<String, GraphVariable> = IndexMap::new();
    let empty_signals: IndexMap<String, SignalDef> = IndexMap::new();
    let variables = variables.unwrap_or(&empty_variables);
    let signals = signals.unwrap_or(&empty_signals);
    let source_origin = source_path
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut implicit_signals: IndexMap<String, SignalDef> = IndexMap::new();

    let start_nodes: Vec<&GraphNode> = graph
        .nodes
        .iter()
        .filter(|node| node.title == START_TITLE)
        .collect();
    if start_nodes.is_empty() {
        diag(
            &mut diagnostics,
            "start-missing",
            "graph must contain exactly one built-in node titled 'start'",
            None,
        );
    } else if start_nodes.len() > 1 {
        diag(
            &mut diagnostics,
            "start-multiple",
            format!(
                "graph must contain exactly one built-in node titled 'start', found {}: {}",
                start_nodes.len(),
                start_nodes
                    .iter()
                    .map(|node| node.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            None,
        );
    }
    let return_nodes: Vec<&GraphNode> = graph
        .nodes
        .iter()
        .filter(|node| node.title == RETURN_TITLE)
        .collect();
    let mut signature = signature;
    if signature.is_none() && !return_nodes.is_empty() {
        signature = Some(derive_top_level_signature(
            &start_nodes,
            &return_nodes,
            &mut diagnostics,
        ));
    }
    if signature.is_some() && return_nodes.is_empty() {
        diag(
            &mut diagnostics,
            "return-missing",
            "graph with a signature must contain at least one built-in node titled 'return'",
            None,
        );
    }
    if let Some(signature) = &signature {
        for (side, pins) in [
            ("input", signature.inputs.as_slice()),
            ("output", signature.outputs.as_slice()),
        ] {
            for pin in pins {
                if is_dynamic_type_text(&pin.type_name) {
                    diag(
                        &mut diagnostics,
                        "dynamic-pin-not-allowed",
                        format!(
                            "graph {side} signature pin '{}' uses type '{}'; the 'dynamic' pin type is only allowed on non-abstract Python script node pins",
                            pin.name, pin.type_name
                        ),
                        None,
                    );
                }
            }
        }
    }

    for node in &graph.nodes {
        let title = node.title.as_str();
        if title == START_TITLE {
            bound_nodes.push(bind_start_node(
                node,
                signature.as_ref(),
                &mut diagnostics,
                &mut pin_infos,
            ));
            continue;
        }
        if title == RETURN_TITLE {
            match &signature {
                None => {
                    diag(
                        &mut diagnostics,
                        "return-not-allowed",
                        format!(
                            "node '{}' uses 'return', which is only valid inside a graph node",
                            node.id
                        ),
                        Some(&node.id),
                    );
                }
                Some(signature) => {
                    bound_nodes.push(bind_return_node(
                        node,
                        signature,
                        &mut diagnostics,
                        &mut pin_infos,
                    ));
                }
            }
            continue;
        }
        let simple = |name: &str,
                      exec_spec: ExecSpec,
                      inputs: Vec<PinSpec>,
                      outputs: Vec<PinSpec>,
                      error: Option<PinSpec>,
                      diagnostics: &mut Vec<Diagnostic>,
                      pin_infos: &mut HashMap<String, PinInfo>| {
            bind_standard_node(
                node,
                name,
                exec_spec,
                &inputs,
                &outputs,
                error.as_ref(),
                None,
                diagnostics,
                pin_infos,
                None,
            )
        };
        match title {
            BRANCH_TITLE => {
                bound_nodes.push(bind_branch_node(node, &mut diagnostics, &mut pin_infos))
            }
            FORK_TITLE => bound_nodes.push(bind_fork_node(node, &mut diagnostics, &mut pin_infos)),
            JOIN_TITLE => bound_nodes.push(bind_join_node(node, &mut diagnostics, &mut pin_infos)),
            SEQUENCE_TITLE => {
                bound_nodes.push(bind_sequence_node(node, &mut diagnostics, &mut pin_infos))
            }
            EMIT_TITLE => bound_nodes.push(bind_emit_node(
                node,
                &mut diagnostics,
                &mut pin_infos,
                signals,
                signals_loaded,
                &source_origin,
                &mut implicit_signals,
            )),
            LISTEN_TITLE => bound_nodes.push(bind_listen_node(
                node,
                &mut diagnostics,
                &mut pin_infos,
                signals,
                signals_loaded,
                &source_origin,
                &mut implicit_signals,
            )),
            LITERAL_TITLE => {
                bound_nodes.push(bind_literal_node(node, &mut diagnostics, &mut pin_infos))
            }
            VAR_TITLE => bound_nodes.push(bind_var_node(
                node,
                variables,
                &mut diagnostics,
                &mut pin_infos,
            )),
            VAR_SET_TITLE => bound_nodes.push(bind_var_set_node(
                node,
                variables,
                &mut diagnostics,
                &mut pin_infos,
            )),
            QUEUE_ADD_TITLE => bound_nodes.push(simple(
                QUEUE_ADD_TITLE,
                ExecSpec {
                    inputs: 1,
                    outputs: 1,
                },
                vec![
                    PinSpec::new("queue", "queue"),
                    PinSpec::new("callable", "callable"),
                ],
                vec![PinSpec::new("job", "job")],
                Some(PinSpec::new("error", "Error")),
                &mut diagnostics,
                &mut pin_infos,
            )),
            QUEUE_POP_TITLE => bound_nodes.push(simple(
                QUEUE_POP_TITLE,
                ExecSpec {
                    inputs: 1,
                    outputs: 1,
                },
                vec![PinSpec::new("queue", "queue")],
                vec![PinSpec::new("callable", "callable")],
                Some(PinSpec::new("error", "Error")),
                &mut diagnostics,
                &mut pin_infos,
            )),
            QUEUE_CLOSE_TITLE => bound_nodes.push(simple(
                QUEUE_CLOSE_TITLE,
                ExecSpec {
                    inputs: 1,
                    outputs: 1,
                },
                vec![PinSpec::new("queue", "queue")],
                vec![],
                None,
                &mut diagnostics,
                &mut pin_infos,
            )),
            QUEUE_WAIT_TITLE => bound_nodes.push(simple(
                QUEUE_WAIT_TITLE,
                ExecSpec {
                    inputs: 1,
                    outputs: 1,
                },
                vec![PinSpec::new("queue", "queue")],
                vec![
                    PinSpec::new("state", "string"),
                    PinSpec::new("length", "int"),
                    PinSpec::new("revision", "int"),
                ],
                None,
                &mut diagnostics,
                &mut pin_infos,
            )),
            ACTIVATION_TITLE => bound_nodes.push(simple(
                ACTIVATION_TITLE,
                ExecSpec {
                    inputs: 1,
                    outputs: 3,
                },
                vec![PinSpec::new("queue", "queue")],
                vec![
                    PinSpec::new("state", "string"),
                    PinSpec::new("length", "int"),
                    PinSpec::new("revision", "int"),
                ],
                None,
                &mut diagnostics,
                &mut pin_infos,
            )),
            CALLABLE_RUNNER_TITLE => bound_nodes.push(simple(
                CALLABLE_RUNNER_TITLE,
                ExecSpec {
                    inputs: 1,
                    outputs: 1,
                },
                vec![PinSpec::new("callable", "callable")],
                vec![],
                None,
                &mut diagnostics,
                &mut pin_infos,
            )),
            AWAIT_TITLE => bound_nodes.push(simple(
                AWAIT_TITLE,
                ExecSpec {
                    inputs: 1,
                    outputs: 2,
                },
                vec![PinSpec::new("job", "job")],
                vec![
                    PinSpec::new("result", "Value"),
                    PinSpec::new("error", "Error"),
                ],
                None,
                &mut diagnostics,
                &mut pin_infos,
            )),
            BREAK_TUPLE_TITLE => bound_nodes.push(bind_break_tuple_node(
                node,
                &mut diagnostics,
                &mut pin_infos,
            )),
            _ => {
                let Some(spec) = catalog.get(title) else {
                    diag(
                        &mut diagnostics,
                        "unknown-node",
                        format!(
                            "graph node '{}' references unknown catalog node '{}'",
                            node.id, node.title
                        ),
                        Some(&node.id),
                    );
                    continue;
                };
                let mut subgraph: Option<Arc<BoundGraph>> = None;
                if spec.is_graph() {
                    subgraph = subgraphs
                        .and_then(|map| map.get(&node.id).or_else(|| map.get(&node.title)))
                        .cloned();
                    if subgraph.is_none() {
                        diag(
                            &mut diagnostics,
                            "graph-node-unresolved",
                            format!(
                                "graph node '{}' used by node '{}' has not been resolved",
                                node.title, node.id
                            ),
                            Some(&node.id),
                        );
                    }
                }
                let callable_config = parse_config_object(node, &mut diagnostics);
                let expose_reference =
                    callable_config.get("expose_reference") == Some(&Value::Bool(true));
                let callable_frozen = callable_config.get("frozen") != Some(&Value::Bool(false));
                bound_nodes.push(bind_catalog_node(
                    node,
                    spec,
                    &mut diagnostics,
                    &mut pin_infos,
                    subgraph,
                    expose_reference,
                    callable_frozen,
                ));
            }
        }
    }

    let mut listeners_by_signal: HashMap<String, Vec<String>> = HashMap::new();
    for node in &bound_nodes {
        if node.is_listener() {
            if let Some(key) = &node.signal_key {
                listeners_by_signal
                    .entry(key.clone())
                    .or_default()
                    .push(node.id.clone());
            }
        }
    }
    if bound_nodes.iter().any(BoundNode::is_emit) {
        for node in &mut bound_nodes {
            if node.is_emit() {
                node.event_listeners = listeners_by_signal
                    .get(node.signal_key.as_deref().unwrap_or(""))
                    .cloned()
                    .unwrap_or_default();
            }
        }
    }

    let catalog_registry = merged_catalog_registry(catalog);
    let failed_generic_nodes = solve_and_specialize(
        &mut bound_nodes,
        graph,
        &mut pin_infos,
        graph_type_params,
        &catalog_registry,
        &mut diagnostics,
    );
    let bound_by_id: HashMap<&str, &BoundNode> = bound_nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();

    let mut bound_wires: Vec<BoundWire> = Vec::new();
    for wire in &graph.wires {
        let Some(source) = pin_infos.get(&wire.source_pin_id) else {
            continue;
        };
        let Some(target) = pin_infos.get(&wire.target_pin_id) else {
            continue;
        };
        let mut data_type: Option<String> = None;
        if source.kind == PinKind::Data {
            let source_text = source.data_type.as_deref().unwrap_or("");
            let target_text = target.data_type.as_deref().unwrap_or("");
            let source_node = bound_by_id.get(source.node_id.as_str()).copied();
            let target_node = bound_by_id.get(target.node_id.as_str()).copied();
            let source_python = source_node
                .map(node_is_non_abstract_python_script)
                .unwrap_or(false);
            let target_python = target_node
                .map(node_is_non_abstract_python_script)
                .unwrap_or(false);
            let source_error = source_node
                .and_then(|node| {
                    node.data_outputs
                        .iter()
                        .find(|binding| binding.ordinal == source.ordinal)
                        .map(|binding| legacy_error_output(node, binding))
                })
                .unwrap_or(false);
            let target_error = target_node
                .and_then(|node| {
                    node.data_inputs
                        .iter()
                        .find(|binding| binding.ordinal == target.ordinal)
                        .map(|binding| binding.is_error)
                })
                .unwrap_or(false);
            let compatibility: Result<(), String> =
                if source_text == target_text && !is_dynamic_type_text(source_text) {
                    Ok(())
                } else {
                    let parse_for = |node_id: &str, type_text: &str| -> Option<TypeSpec> {
                        let node = bound_by_id.get(node_id)?;
                        let registry = node
                            .definition
                            .as_ref()
                            .map(|definition| definition.types.clone())
                            .unwrap_or_else(|| catalog_registry.clone());
                        parse_wire_type(
                            type_text,
                            &registry,
                            &node.type_params,
                            graph_type_params,
                        )
                    };
                    match (
                        parse_for(&source.node_id, source_text),
                        parse_for(&target.node_id, target_text),
                    ) {
                        (Some(source_type), Some(target_type)) => wire_compatibility(
                            &source_type,
                            &target_type,
                            source_python,
                            target_python,
                            source_error,
                            target_error,
                        ),
                        _ => Err(format!(
                            "could not resolve wire types '{}' and '{}'",
                            source_text, target_text
                        )),
                    }
                };
            let compatible = compatibility.is_ok();
            if !compatible {
                if failed_generic_nodes.contains(&source.node_id)
                    || failed_generic_nodes.contains(&target.node_id)
                {
                    continue;
                }
                let reason = compatibility
                    .err()
                    .unwrap_or_else(|| "incompatible data types".to_string());
                diag(
                    &mut diagnostics,
                    "data-type-mismatch",
                    format!(
                        "wire '{}' connects {}.{} (type {}) to {}.{} (type {}): {}",
                        wire.id,
                        source.node_title,
                        source.pin_name.as_deref().unwrap_or("None"),
                        source.data_type.as_deref().unwrap_or("None"),
                        target.node_title,
                        target.pin_name.as_deref().unwrap_or("None"),
                        target.data_type.as_deref().unwrap_or("None"),
                        reason
                    ),
                    Some(&wire.id),
                );
                continue;
            }
            data_type = source.data_type.clone();
        }
        bound_wires.push(BoundWire {
            id: wire.id.clone(),
            kind: source.kind,
            source_node_id: source.node_id.clone(),
            source_pin_id: source.pin_id.clone(),
            source_port: source.ordinal,
            target_node_id: target.node_id.clone(),
            target_pin_id: target.pin_id.clone(),
            target_port: target.ordinal,
            data_type,
        });
    }

    validate_resource_wires(&bound_nodes, &bound_wires, &mut diagnostics);
    let graph_variables: Vec<GraphVariable> = variables.values().cloned().collect();
    super::ownership::validate_ownership(
        &bound_nodes,
        &bound_wires,
        &graph_variables,
        &mut diagnostics,
    );

    if diagnostics.iter().any(Diagnostic::is_error) {
        return BindingResult {
            graph: None,
            diagnostics,
        };
    }
    let base_local_signals: Vec<SignalDef> = match local_signals {
        Some(signals) => signals.to_vec(),
        None => signals.values().cloned().collect(),
    };
    let existing_keys: HashSet<String> = base_local_signals.iter().map(SignalDef::key).collect();
    let mut extra_local_signals: Vec<SignalDef> = Vec::new();
    for signal in implicit_signals.values() {
        if !existing_keys.contains(&signal.key()) {
            extra_local_signals.push(signal.clone());
        }
    }
    let mut local = base_local_signals;
    local.extend(extra_local_signals);
    let bound_graph = BoundGraph {
        nodes: bound_nodes,
        wires: bound_wires,
        variables: graph_variables,
        local_signals: local,
    };
    let warnings = graph_warnings(&bound_graph);
    diagnostics.extend(warnings);
    BindingResult {
        graph: Some(bound_graph),
        diagnostics,
    }
}

// Re-exported for resolver/runtime parity.
