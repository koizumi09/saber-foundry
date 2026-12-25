//! Bind a spatial graph to catalog node specs and validate the result.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use indexmap::IndexMap;
use serde_json::Value;

use saber_schema::TypeSystemIndex;
use saber_wire::{coerce_canonical_value, parse_type};

use crate::catalog::{ExecSpec, NodeKind, NodeSpec, PinSpec};
use crate::extract::{Direction, GraphNode, GraphPin, PinKind, PinSide, SpatialGraph};
use crate::literal::{infer_literal_type, parse_literal_value};
use crate::signals::{legacy_signal_def, SignalDef};
use crate::util::py_repr_json;
use crate::variables::GraphVariable;
use crate::Diagnostic;

pub const START_TITLE: &str = "start";
pub const RETURN_TITLE: &str = "return";
pub const BRANCH_TITLE: &str = "branch";
pub const FORK_TITLE: &str = "fork";
pub const JOIN_TITLE: &str = "join";
pub const SEQUENCE_TITLE: &str = "sequence";
pub const EMIT_TITLE: &str = "emit";
pub const LISTEN_TITLE: &str = "listen";
pub const LITERAL_TITLE: &str = "literal";
pub const VAR_TITLE: &str = "var";
pub const VAR_SET_TITLE: &str = "var_set";
pub const QUEUE_ADD_TITLE: &str = "queue_add";
pub const QUEUE_POP_TITLE: &str = "queue_pop";
pub const QUEUE_CLOSE_TITLE: &str = "queue_close";
pub const QUEUE_WAIT_TITLE: &str = "queue_wait";
pub const ACTIVATION_TITLE: &str = "activation";
pub const CALLABLE_RUNNER_TITLE: &str = "callable_runner";
pub const AWAIT_TITLE: &str = "await";
pub const BREAK_TUPLE_TITLE: &str = "break_tuple";

pub const BUILTIN_NODE_TITLES: &[&str] = &[
    START_TITLE,
    RETURN_TITLE,
    BRANCH_TITLE,
    FORK_TITLE,
    JOIN_TITLE,
    SEQUENCE_TITLE,
    EMIT_TITLE,
    LISTEN_TITLE,
    LITERAL_TITLE,
    VAR_TITLE,
    VAR_SET_TITLE,
    QUEUE_ADD_TITLE,
    QUEUE_POP_TITLE,
    QUEUE_CLOSE_TITLE,
    QUEUE_WAIT_TITLE,
    ACTIVATION_TITLE,
    CALLABLE_RUNNER_TITLE,
    AWAIT_TITLE,
    BREAK_TUPLE_TITLE,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindError {
    pub message: String,
}

impl BindError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for BindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BindError {}

#[derive(Debug, Clone, PartialEq)]
pub struct ExecPinBinding {
    pub pin_id: String,
    pub ordinal: usize,
    pub is_error: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DataPinBinding {
    pub pin_id: String,
    pub name: String,
    pub ordinal: usize,
    pub type_name: String,
    pub is_error: bool,
    pub has_default: bool,
    pub default: Option<saber_wire::CanonicalValue>,
    pub is_callable_ref: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoundNode {
    pub id: String,
    pub name: String,
    pub is_start: bool,
    pub definition: Option<NodeSpec>,
    pub direction: Direction,
    pub exec_inputs: Vec<ExecPinBinding>,
    pub exec_outputs: Vec<ExecPinBinding>,
    pub data_inputs: Vec<DataPinBinding>,
    pub data_outputs: Vec<DataPinBinding>,
    pub subgraph: Option<Arc<BoundGraph>>,
    pub literal_value: Option<String>,
    pub event_name: Option<String>,
    pub event_mode: Option<String>,
    pub event_listeners: Vec<String>,
    pub signal_id: Option<String>,
    pub signal_key: Option<String>,
    pub signal_unresolved: bool,
    pub variable_name: Option<String>,
    pub expose_reference: bool,
    pub callable_frozen: bool,
}

impl BoundNode {
    fn is_builtin(&self, title: &str) -> bool {
        self.name == title && !self.is_start && self.definition.is_none()
    }

    pub fn is_branch(&self) -> bool {
        self.is_builtin(BRANCH_TITLE)
    }

    pub fn is_literal(&self) -> bool {
        self.is_builtin(LITERAL_TITLE)
    }

    pub fn is_return(&self) -> bool {
        self.name == RETURN_TITLE
            && !self.is_start
            && self.definition.is_none()
            && self.subgraph.is_none()
    }

    pub fn is_graph(&self) -> bool {
        self.definition
            .as_ref()
            .map(|definition| definition.kind == NodeKind::Graph)
            .unwrap_or(false)
    }

    pub fn is_fork(&self) -> bool {
        self.is_builtin(FORK_TITLE)
    }

    pub fn is_join(&self) -> bool {
        self.is_builtin(JOIN_TITLE)
    }

    pub fn is_sequence(&self) -> bool {
        self.is_builtin(SEQUENCE_TITLE)
    }

    pub fn is_emit(&self) -> bool {
        self.is_builtin(EMIT_TITLE)
    }

    pub fn is_listener(&self) -> bool {
        self.is_builtin(LISTEN_TITLE)
    }

    pub fn normal_exec_outputs(&self) -> Vec<ExecPinBinding> {
        self.exec_outputs
            .iter()
            .filter(|binding| !binding.is_error)
            .cloned()
            .collect()
    }

    pub fn error_exec_output(&self) -> Option<ExecPinBinding> {
        self.exec_outputs
            .iter()
            .find(|binding| binding.is_error)
            .cloned()
    }

    pub fn is_var(&self) -> bool {
        self.is_builtin(VAR_TITLE)
    }

    pub fn is_var_set(&self) -> bool {
        self.is_builtin(VAR_SET_TITLE)
    }

    pub fn is_queue_add(&self) -> bool {
        self.is_builtin(QUEUE_ADD_TITLE)
    }

    pub fn is_queue_pop(&self) -> bool {
        self.is_builtin(QUEUE_POP_TITLE)
    }

    pub fn is_queue_close(&self) -> bool {
        self.is_builtin(QUEUE_CLOSE_TITLE)
    }

    pub fn is_queue_wait(&self) -> bool {
        self.is_builtin(QUEUE_WAIT_TITLE)
    }

    pub fn is_activation(&self) -> bool {
        self.is_builtin(ACTIVATION_TITLE)
    }

    pub fn is_callable_runner(&self) -> bool {
        self.is_builtin(CALLABLE_RUNNER_TITLE)
    }

    pub fn is_await(&self) -> bool {
        self.is_builtin(AWAIT_TITLE)
    }

    pub fn is_break_tuple(&self) -> bool {
        self.is_builtin(BREAK_TUPLE_TITLE)
    }

    pub fn normal_data_outputs(&self) -> Vec<DataPinBinding> {
        self.data_outputs
            .iter()
            .filter(|binding| !binding.is_error && !binding.is_callable_ref)
            .cloned()
            .collect()
    }

    pub fn error_output(&self) -> Option<DataPinBinding> {
        self.data_outputs
            .iter()
            .find(|binding| binding.is_error)
            .cloned()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoundWire {
    pub id: String,
    pub kind: PinKind,
    pub source_node_id: String,
    pub source_pin_id: String,
    pub source_port: usize,
    pub target_node_id: String,
    pub target_pin_id: String,
    pub target_port: usize,
    pub data_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoundGraph {
    pub nodes: Vec<BoundNode>,
    pub wires: Vec<BoundWire>,
    pub variables: Vec<GraphVariable>,
    pub local_signals: Vec<SignalDef>,
}

impl BoundGraph {
    pub fn start_node(&self) -> Option<&BoundNode> {
        self.nodes.iter().find(|node| node.is_start)
    }

    pub fn require_start_node(&self) -> Result<&BoundNode, BindError> {
        self.start_node()
            .ok_or_else(|| BindError::new("validated graph has no start node"))
    }

    pub fn return_nodes(&self) -> Vec<&BoundNode> {
        self.nodes.iter().filter(|node| node.is_return()).collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphSignature {
    pub inputs: Vec<PinSpec>,
    pub outputs: Vec<PinSpec>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BindingResult {
    pub graph: Option<BoundGraph>,
    pub diagnostics: Vec<Diagnostic>,
}

impl BindingResult {
    pub fn ok(&self) -> bool {
        self.graph.is_some()
    }
}

#[derive(Debug, Clone)]
struct PinInfo {
    pin_id: String,
    node_id: String,
    node_title: String,
    kind: PinKind,
    #[allow(dead_code)]
    side: PinSide,
    ordinal: usize,
    data_type: Option<String>,
    pin_name: Option<String>,
}

fn diag(diagnostics: &mut Vec<Diagnostic>, code: &str, message: impl Into<String>, element_id: Option<&str>) {
    let mut diagnostic = Diagnostic::error(code, message);
    diagnostic.element_id = element_id.map(str::to_string);
    diagnostics.push(diagnostic);
}

fn warn(diagnostics: &mut Vec<Diagnostic>, code: &str, message: impl Into<String>, element_id: Option<&str>) {
    let mut diagnostic = Diagnostic::warning(code, message);
    diagnostic.element_id = element_id.map(str::to_string);
    diagnostics.push(diagnostic);
}

fn node_has_exec_pins(node: &BoundNode) -> bool {
    !node.exec_inputs.is_empty() || !node.exec_outputs.is_empty()
}

fn validate_resource_wires(
    nodes: &[BoundNode],
    wires: &[BoundWire],
    diagnostics: &mut Vec<Diagnostic>,
) {
    let by_id: HashMap<&str, &BoundNode> = nodes.iter().map(|node| (node.id.as_str(), node)).collect();
    let schema = TypeSystemIndex::shared();
    let mut job_outputs: Vec<((String, usize), Vec<&BoundWire>)> = Vec::new();
    for wire in wires {
        if wire.kind != PinKind::Data {
            continue;
        }
        let (Some(source), Some(target)) = (
            by_id.get(wire.source_node_id.as_str()),
            by_id.get(wire.target_node_id.as_str()),
        ) else {
            continue;
        };
        let Some(source_binding) = source
            .data_outputs
            .iter()
            .find(|binding| binding.ordinal == wire.source_port)
        else {
            continue;
        };
        let Some(target_binding) = target
            .data_inputs
            .iter()
            .find(|binding| binding.ordinal == wire.target_port)
        else {
            continue;
        };
        let source_type = source_binding.type_name.trim().to_string();
        let target_type = target_binding.type_name.trim().to_string();
        let source_resource = schema.is_resource(&source_type);
        let target_resource = schema.is_resource(&target_type);
        if source_resource || target_resource {
            if source_resource
                && !source_binding.is_callable_ref
                && source.definition.is_some()
                && !source.is_graph()
            {
                diag(
                    diagnostics,
                    "resource-boundary",
                    format!(
                        "wire '{}' passes resource handle type '{}' out of script node '{}' ({}); resource handles are not allowed on script boundaries",
                        wire.id, source_type, source.id, source.name
                    ),
                    Some(&wire.id),
                );
            }
            if target_resource && target.definition.is_some() && !target.is_graph() {
                diag(
                    diagnostics,
                    "resource-boundary",
                    format!(
                        "wire '{}' passes resource handle type '{}' into script node '{}' ({}); resource handles are not allowed on script boundaries",
                        wire.id, target_type, target.id, target.name
                    ),
                    Some(&wire.id),
                );
            }
        }
        if source_type == "job" {
            let key = (wire.source_node_id.clone(), wire.source_port);
            if let Some((_, consumers)) = job_outputs.iter_mut().find(|(k, _)| *k == key) {
                consumers.push(wire);
            } else {
                job_outputs.push((key, vec![wire]));
            }
            if !(target.is_await()
                || target.is_graph()
                || target.is_return()
                || target.is_start)
            {
                diag(
                    diagnostics,
                    "job-consumer-invalid",
                    format!(
                        "wire '{}' feeds job handle into node '{}' ({}); only 'await' may consume a job handle",
                        wire.id, target.id, target.name
                    ),
                    Some(&wire.id),
                );
            }
        }
    }
    for ((node_id, port), consumers) in job_outputs {
        if consumers.len() > 1 {
            diag(
                diagnostics,
                "job-multiple-consumers",
                format!(
                    "job handle output {port} of node '{node_id}' is awaited by {} consumers; a job may be awaited at most once",
                    consumers.len()
                ),
                Some(&consumers[0].source_pin_id),
            );
        }
    }
}

fn graph_warnings(graph: &BoundGraph) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let nodes: HashMap<&str, &BoundNode> = graph
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    if nodes.is_empty() {
        return diagnostics;
    }
    let start = graph.require_start_node().expect("validated graph start");
    let mut exec_from: HashMap<&str, Vec<&BoundWire>> = HashMap::new();
    let mut data_to: HashMap<&str, Vec<&BoundWire>> = HashMap::new();
    let mut incoming_exec: HashSet<(String, usize)> = HashSet::new();
    let mut incoming_data: HashSet<(String, usize)> = HashSet::new();
    for wire in &graph.wires {
        if wire.kind == PinKind::Exec {
            exec_from
                .entry(wire.source_node_id.as_str())
                .or_default()
                .push(wire);
            incoming_exec.insert((wire.target_node_id.clone(), wire.target_port));
        } else {
            data_to
                .entry(wire.target_node_id.as_str())
                .or_default()
                .push(wire);
            incoming_data.insert((wire.target_node_id.clone(), wire.target_port));
        }
    }
    let mut roots: Vec<&str> = vec![start.id.as_str()];
    for node in &graph.nodes {
        if node.is_listener() {
            roots.push(node.id.as_str());
        }
    }
    let mut reachable: HashSet<String> = roots.iter().map(|id| id.to_string()).collect();
    let mut queue: Vec<String> = roots.iter().map(|id| id.to_string()).collect();
    while let Some(node_id) = queue.pop() {
        if let Some(wires) = exec_from.get(node_id.as_str()) {
            for wire in wires {
                if reachable.insert(wire.target_node_id.clone()) {
                    queue.push(wire.target_node_id.clone());
                }
            }
        }
        if let Some(wires) = data_to.get(node_id.as_str()) {
            for wire in wires {
                let source = nodes[wire.source_node_id.as_str()];
                if !node_has_exec_pins(source) && reachable.insert(source.id.clone()) {
                    queue.push(source.id.clone());
                }
            }
        }
    }
    for node in &graph.nodes {
        if !reachable.contains(&node.id) {
            warn(
                &mut diagnostics,
                "orphaned-node",
                format!(
                    "node '{}' ({}) is not reachable from start",
                    node.id, node.name
                ),
                Some(&node.id),
            );
        }
    }
    for wire in &graph.wires {
        if !reachable.contains(&wire.source_node_id) || !reachable.contains(&wire.target_node_id) {
            warn(
                &mut diagnostics,
                "disconnected-wire",
                format!(
                    "wire '{}' connects to a node that is not reachable from start",
                    wire.id
                ),
                Some(&wire.id),
            );
        }
    }
    for node in &graph.nodes {
        if !reachable.contains(&node.id) {
            continue;
        }
        for binding in &node.exec_inputs {
            if !incoming_exec.contains(&(node.id.clone(), binding.ordinal)) {
                warn(
                    &mut diagnostics,
                    "unconnected-input",
                    format!(
                        "exec input pin '{}' of node '{}' ({}) has no incoming wire",
                        binding.pin_id, node.id, node.name
                    ),
                    Some(&binding.pin_id),
                );
            }
        }
        for binding in &node.data_inputs {
            if node.is_emit() && binding.name == "payload" {
                continue;
            }
            if !incoming_data.contains(&(node.id.clone(), binding.ordinal)) {
                warn(
                    &mut diagnostics,
                    "unconnected-input",
                    format!(
                        "data input '{}' pin '{}' of node '{}' ({}) has no incoming wire",
                        binding.name, binding.pin_id, node.id, node.name
                    ),
                    Some(&binding.pin_id),
                );
            }
        }
    }
    diagnostics
}

fn pins<'a>(node: &'a GraphNode, kind: PinKind, side: PinSide) -> Vec<&'a GraphPin> {
    node.pins
        .iter()
        .filter(|pin| pin.kind == kind && pin.side == side)
        .collect()
}

fn bind_exec_side(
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

fn bind_default(
    node: &GraphNode,
    spec: &PinSpec,
    side: PinSide,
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
    let parsed = match parse_type(spec.type_name.trim()) {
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
    match coerce_canonical_value(
        &raw_default,
        &parsed,
        &format!("input '{}' default", spec.name),
    ) {
        Ok(default) => (true, Some(default)),
        Err(exc) => {
            diag(
                diagnostics,
                "data-default-invalid",
                format!(
                    "default for input '{}' of node '{}' ({}) is invalid: {}",
                    spec.name, node.id, node.title, exc.message
                ),
                Some(&node.id),
            );
            (false, None)
        }
    }
}

fn bind_data_side(
    node: &GraphNode,
    side: PinSide,
    spatial_pins: &[&GraphPin],
    specs: &[PinSpec],
    diagnostics: &mut Vec<Diagnostic>,
    pin_infos: &mut HashMap<String, PinInfo>,
    error_last: bool,
    accepted_labels: &[&str],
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
        let (has_default, default) = bind_default(node, spec, side, diagnostics);
        let binding = DataPinBinding {
            pin_id: pin.id.clone(),
            name: spec.name.clone(),
            ordinal: 0,
            type_name: spec.type_name.clone(),
            is_error: error_last,
            has_default,
            default,
            is_callable_ref: spec.type_name == "callable" && spec.name == "callable_ref",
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
        let (has_default, default) = bind_default(node, spec, side, diagnostics);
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
fn bind_standard_node(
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
    let data_inputs = bind_data_side(
        node,
        PinSide::Input,
        &pins(node, PinKind::Data, PinSide::Input),
        input_specs,
        diagnostics,
        pin_infos,
        false,
        &[],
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
    }
}

fn bind_catalog_node(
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

fn parse_start_input_label(label: &str) -> (String, Option<String>) {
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

fn bind_return_data_inputs(
    node: &GraphNode,
    data_inputs: &[&GraphPin],
    specs: &[PinSpec],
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
            is_callable_ref: false,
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

fn bind_return_node(
    node: &GraphNode,
    signature: &GraphSignature,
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
        expose_reference: false,
        callable_frozen: true,
    }
}

fn bind_branch_node(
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

fn bind_fork_node(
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
        expose_reference: false,
        callable_frozen: true,
    }
}

fn bind_join_node(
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
        expose_reference: false,
        callable_frozen: true,
    }
}

fn bind_sequence_node(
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
        expose_reference: false,
        callable_frozen: true,
    }
}

fn infer_unresolved_signal_specs(node: &GraphNode, side: PinSide) -> Vec<PinSpec> {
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
        return vec![PinSpec::new(label, "any")];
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
        specs.push(PinSpec::new(label, "any"));
    }
    specs
}

#[allow(clippy::too_many_arguments)]
fn parse_event_config(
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
fn bind_emit_node(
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
fn bind_listen_node(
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

fn bind_literal_node(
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
    }
}

fn bind_start_data_outputs(
    node: &GraphNode,
    data_outputs: &[&GraphPin],
    specs: Option<&[PinSpec]>,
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
            let data_type = declared_type.unwrap_or_else(|| "any".to_string());
            bindings.push(DataPinBinding {
                pin_id: pin.id.clone(),
                name: name.clone(),
                ordinal,
                type_name: data_type.clone(),
                is_error: false,
                has_default: false,
                default: None,
                is_callable_ref: false,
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
            is_callable_ref: false,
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

fn bind_start_node(
    node: &GraphNode,
    signature: Option<&GraphSignature>,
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
        expose_reference: false,
        callable_frozen: true,
    }
}

fn derive_top_level_signature(
    start_nodes: &[&GraphNode],
    return_nodes: &[&GraphNode],
    diagnostics: &mut Vec<Diagnostic>,
) -> GraphSignature {
    let parse_pins = |node: &GraphNode, data_pins: &[&GraphPin], side: PinSide, diagnostics: &mut Vec<Diagnostic>| {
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
                declared_type.unwrap_or_else(|| "any".to_string()),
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

fn parse_config_object(node: &GraphNode, diagnostics: &mut Vec<Diagnostic>) -> serde_json::Map<String, Value> {
    let Some(config_text) = node.config.as_deref().filter(|text| !text.is_empty()) else {
        return serde_json::Map::new();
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
            return serde_json::Map::new();
        }
    };
    match parsed {
        Value::Object(map) => map,
        _ => {
            diag(
                diagnostics,
                "node-config-invalid",
                format!(
                    "node '{}' ({}) config must be a JSON object",
                    node.id, node.title
                ),
                Some(&node.id),
            );
            serde_json::Map::new()
        }
    }
}

fn bind_var_node(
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
    }
}

fn bind_var_set_node(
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
    } else if variable.map(|variable| variable.is_queue()).unwrap_or(false) {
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
        .unwrap_or_else(|| "any".to_string());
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
    }
}

fn bind_break_tuple_node(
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
        &[PinSpec::new("tuple", "any")],
        diagnostics,
        pin_infos,
        false,
        &[],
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
            type_name: "any".to_string(),
            is_error: false,
            has_default: false,
            default: None,
            is_callable_ref: false,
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
                data_type: Some("any".to_string()),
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
            BRANCH_TITLE => bound_nodes.push(bind_branch_node(node, &mut diagnostics, &mut pin_infos)),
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
                ExecSpec { inputs: 1, outputs: 1 },
                vec![PinSpec::new("queue", "queue"), PinSpec::new("callable", "callable")],
                vec![PinSpec::new("job", "job")],
                Some(PinSpec::new("error", "string")),
                &mut diagnostics,
                &mut pin_infos,
            )),
            QUEUE_POP_TITLE => bound_nodes.push(simple(
                QUEUE_POP_TITLE,
                ExecSpec { inputs: 1, outputs: 1 },
                vec![PinSpec::new("queue", "queue")],
                vec![PinSpec::new("callable", "callable")],
                Some(PinSpec::new("error", "string")),
                &mut diagnostics,
                &mut pin_infos,
            )),
            QUEUE_CLOSE_TITLE => bound_nodes.push(simple(
                QUEUE_CLOSE_TITLE,
                ExecSpec { inputs: 1, outputs: 1 },
                vec![PinSpec::new("queue", "queue")],
                vec![],
                None,
                &mut diagnostics,
                &mut pin_infos,
            )),
            QUEUE_WAIT_TITLE => bound_nodes.push(simple(
                QUEUE_WAIT_TITLE,
                ExecSpec { inputs: 1, outputs: 1 },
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
                ExecSpec { inputs: 1, outputs: 3 },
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
                ExecSpec { inputs: 1, outputs: 1 },
                vec![PinSpec::new("callable", "callable")],
                vec![],
                None,
                &mut diagnostics,
                &mut pin_infos,
            )),
            AWAIT_TITLE => bound_nodes.push(simple(
                AWAIT_TITLE,
                ExecSpec { inputs: 1, outputs: 2 },
                vec![PinSpec::new("job", "job")],
                vec![
                    PinSpec::new("result", "any"),
                    PinSpec::new("error", "string"),
                ],
                None,
                &mut diagnostics,
                &mut pin_infos,
            )),
            BREAK_TUPLE_TITLE => {
                bound_nodes.push(bind_break_tuple_node(node, &mut diagnostics, &mut pin_infos))
            }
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
                        .and_then(|map| {
                            map.get(&node.id)
                                .or_else(|| map.get(&node.title))
                        })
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
                let expose_reference = callable_config.get("expose_reference") == Some(&Value::Bool(true));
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
            if source.data_type != target.data_type {
                diag(
                    &mut diagnostics,
                    "data-type-mismatch",
                    format!(
                        "wire '{}' connects {}.{} (type {}) to {}.{} (type {})",
                        wire.id,
                        source.node_title,
                        source.pin_name.as_deref().unwrap_or("None"),
                        source.data_type.as_deref().unwrap_or("None"),
                        target.node_title,
                        target.pin_name.as_deref().unwrap_or("None"),
                        target.data_type.as_deref().unwrap_or("None")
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
    let existing_keys: HashSet<String> = base_local_signals
        .iter()
        .map(SignalDef::key)
        .collect();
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
        variables: variables.values().cloned().collect(),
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
pub fn sanitize_literal_text(text: &str) -> String {
    parse_literal_value(text)
}
