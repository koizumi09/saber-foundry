//! Whole-graph binding entry point and wire validation.

use super::control::*;
use super::generics::{
    parse_wire_type, solve_and_specialize, wire_types_compatible_with_registries,
};
use super::literal::*;
use super::pins::*;
use super::signals::*;
use super::start::*;
use super::variables::*;
use super::*;
use crate::catalog::merge_nominal_registries;
use saber_wire::{format_type, NominalRegistry, TypeSpec};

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

fn legacy_error_output(_node: &BoundNode, binding: &DataPinBinding) -> bool {
    binding.is_error
}

#[allow(clippy::too_many_arguments)]
fn wire_compatibility(
    source_type: &TypeSpec,
    target_type: &TypeSpec,
    source_registry: &NominalRegistry,
    target_registry: &NominalRegistry,
    source_python: bool,
    target_python: bool,
    source_error: bool,
    target_error: bool,
) -> Result<(), String> {
    let source_dynamic = source_type.contains_dynamic();
    let target_dynamic = target_type.contains_dynamic();
    if source_dynamic || target_dynamic {
        if (!source_type.is_dynamic() || !target_type.is_dynamic())
            && (source_dynamic && !source_type.is_dynamic()
                || target_dynamic && !target_type.is_dynamic())
        {
            return Err(
                "the 'dynamic' pin type is only allowed at the top level of a pin".to_string(),
            );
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
            return Err("resource types cannot flow through the 'dynamic' pin type".to_string());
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
    if wire_types_compatible_with_registries(
        source_type,
        target_type,
        source_registry,
        target_registry,
    ) {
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
    bind_graph_with_catalog_types(
        graph,
        catalog,
        signature,
        subgraphs,
        variables,
        signals,
        local_signals,
        signals_loaded,
        source_path,
        graph_type_params,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn bind_graph_with_catalog_types(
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
    extra_catalog_types: Option<&NominalRegistry>,
) -> BindingResult {
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut pin_infos: HashMap<String, PinInfo> = HashMap::new();
    let mut bound_nodes: Vec<BoundNode> = Vec::new();
    let empty_variables: IndexMap<String, GraphVariable> = IndexMap::new();
    let empty_signals: IndexMap<String, SignalDef> = IndexMap::new();
    let variables = variables.unwrap_or(&empty_variables);
    let signals = signals.unwrap_or(&empty_signals);
    let mut catalog_registry = extra_catalog_types.cloned().unwrap_or_default();
    for spec in catalog.values() {
        merge_nominal_registries(&mut catalog_registry, &spec.types);
    }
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
            &catalog_registry,
            graph_type_params,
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
                match validate_interface_type_text(
                    &pin.type_name,
                    &catalog_registry,
                    graph_type_params,
                ) {
                    Ok(_) => {}
                    Err(InterfaceTypeError::Dynamic) => {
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
                    Err(InterfaceTypeError::Invalid(message)) => {
                        diag(
                            &mut diagnostics,
                            "data-pin-invalid-type",
                            format!(
                                "graph {side} signature pin '{}' uses invalid type '{}': {}",
                                pin.name, pin.type_name, message
                            ),
                            None,
                        );
                    }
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
                &catalog_registry,
                graph_type_params,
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
                        &catalog_registry,
                        graph_type_params,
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
            ADD_TO_QUEUE_TITLE => bound_nodes.push(simple(
                ADD_TO_QUEUE_TITLE,
                ExecSpec {
                    inputs: 1,
                    outputs: 1,
                },
                vec![
                    PinSpec::new("queue", "queue<Value>"),
                    PinSpec::new("item", "Value"),
                ],
                vec![],
                Some(PinSpec::new("error", "Error")),
                &mut diagnostics,
                &mut pin_infos,
            )),
            CLOSE_QUEUE_TITLE => bound_nodes.push(simple(
                CLOSE_QUEUE_TITLE,
                ExecSpec {
                    inputs: 1,
                    outputs: 1,
                },
                vec![PinSpec::new("queue", "queue<Value>")],
                vec![],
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
                bound_nodes.push(bind_catalog_node(
                    node,
                    spec,
                    &mut diagnostics,
                    &mut pin_infos,
                    subgraph,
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
            let target_binding_name = target_node
                .and_then(|node| {
                    node.data_inputs
                        .iter()
                        .find(|binding| binding.ordinal == target.ordinal)
                        .map(|binding| binding.name.as_str())
                })
                .unwrap_or("");
            let queue_builtin_pin = target_node
                .map(|node| {
                    (node.is_add_to_queue()
                        && (target_binding_name == "queue" || target_binding_name == "item"))
                        || (node.is_close_queue() && target_binding_name == "queue")
                })
                .unwrap_or(false);
            let compatibility: Result<(), String> = if queue_builtin_pin {
                Ok(())
            } else {
                let parse_for =
                    |node_id: &str, type_text: &str| -> Option<(TypeSpec, NominalRegistry)> {
                        let node = bound_by_id.get(node_id)?;
                        let registry = node
                            .definition
                            .as_ref()
                            .map(|definition| definition.types.clone())
                            .unwrap_or_else(|| catalog_registry.clone());
                        parse_wire_type(type_text, &registry, &node.type_params, graph_type_params)
                            .map(|parsed| (parsed, registry))
                    };
                match (
                    parse_for(&source.node_id, source_text),
                    parse_for(&target.node_id, target_text),
                ) {
                    (
                        Some((source_type, source_registry)),
                        Some((target_type, target_registry)),
                    ) => wire_compatibility(
                        &source_type,
                        &target_type,
                        &source_registry,
                        &target_registry,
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

    validate_resource_wires(&bound_nodes, &bound_wires, variables, &mut diagnostics);
    validate_queue_builtin_wires(
        &bound_nodes,
        &bound_wires,
        &mut diagnostics,
        &catalog_registry,
        graph_type_params,
    );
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

fn validate_queue_builtin_wires(
    nodes: &[BoundNode],
    wires: &[BoundWire],
    diagnostics: &mut Vec<Diagnostic>,
    catalog_registry: &NominalRegistry,
    graph_type_params: &[String],
) {
    let by_id: HashMap<&str, &BoundNode> =
        nodes.iter().map(|node| (node.id.as_str(), node)).collect();
    let mut incoming: HashMap<(String, usize), &BoundWire> = HashMap::new();
    for wire in wires {
        if wire.kind == PinKind::Data {
            incoming.insert((wire.target_node_id.clone(), wire.target_port), wire);
        }
    }
    let parse_pin_type =
        |node: &BoundNode, side: &str, ordinal: usize| -> Option<(TypeSpec, NominalRegistry)> {
            let registry = node
                .definition
                .as_ref()
                .map(|definition| definition.types.clone())
                .unwrap_or_else(|| catalog_registry.clone());
            let type_text = match side {
                "input" => node
                    .data_inputs
                    .iter()
                    .find(|binding| binding.ordinal == ordinal)?
                    .type_name
                    .as_str(),
                _ => node
                    .data_outputs
                    .iter()
                    .find(|binding| binding.ordinal == ordinal)?
                    .type_name
                    .as_str(),
            };
            parse_wire_type(type_text, &registry, &node.type_params, graph_type_params)
                .map(|parsed| (parsed, registry))
        };
    for node in nodes {
        if !(node.is_add_to_queue() || node.is_close_queue()) {
            continue;
        }
        let Some(queue_binding) = node.data_inputs.iter().find(|b| b.name == "queue") else {
            continue;
        };
        let Some(queue_wire) = incoming.get(&(node.id.clone(), queue_binding.ordinal)) else {
            continue;
        };
        let Some(queue_source) = by_id.get(queue_wire.source_node_id.as_str()).copied() else {
            continue;
        };
        let queue_type = parse_pin_type(queue_source, "output", queue_wire.source_port);
        let element_type = match queue_type
            .as_ref()
            .map(|(spec, registry)| (resolve_nominal_aliases(spec, registry), registry.clone()))
        {
            Some((TypeSpec::Queue(element), registry)) => Some((*element, registry)),
            Some((other, _)) => {
                let mut diagnostic = Diagnostic::error(
                    "queue-builtin-type",
                    format!(
                        "node '{}' ({}) queue input expects a queue<T> handle, got '{}'",
                        node.id,
                        node.name,
                        format_type(&other)
                    ),
                );
                diagnostic.element_id = Some(node.id.clone());
                diagnostics.push(diagnostic);
                None
            }
            None => None,
        };
        if !node.is_add_to_queue() {
            continue;
        }
        let Some((element_type, element_registry)) = element_type else {
            continue;
        };
        let Some(item_binding) = node.data_inputs.iter().find(|b| b.name == "item") else {
            continue;
        };
        let Some(item_wire) = incoming.get(&(node.id.clone(), item_binding.ordinal)) else {
            continue;
        };
        let Some(item_source) = by_id.get(item_wire.source_node_id.as_str()).copied() else {
            continue;
        };
        let Some((item_type, item_registry)) =
            parse_pin_type(item_source, "output", item_wire.source_port)
        else {
            continue;
        };
        let item_resolved = resolve_nominal_aliases(&item_type, &item_registry);
        if item_resolved.contains_resource() {
            let mut diagnostic = Diagnostic::error(
                "queue-item-type-mismatch",
                format!(
                    "add_to_queue node '{}' item input cannot receive resource type '{}'",
                    node.id,
                    format_type(&item_resolved)
                ),
            );
            diagnostic.element_id = Some(node.id.clone());
            diagnostics.push(diagnostic);
            continue;
        }
        let compatible = if element_type == TypeSpec::Value {
            // queue<Value> accepts dynamic canonical payloads of any non-resource type.
            !item_resolved.contains_resource()
        } else if element_type == TypeSpec::Dynamic {
            false
        } else {
            wire_types_compatible_with_registries(
                &item_type,
                &element_type,
                &item_registry,
                &element_registry,
            )
        };
        if !compatible {
            let mut diagnostic = Diagnostic::error(
                "queue-item-type-mismatch",
                format!(
                    "add_to_queue node '{}' item type '{}' is not compatible with queue element type '{}'",
                    node.id,
                    format_type(&item_type),
                    format_type(&element_type)
                ),
            );
            diagnostic.element_id = Some(node.id.clone());
            diagnostics.push(diagnostic);
        }
    }
}

// Re-exported for resolver/runtime parity.
