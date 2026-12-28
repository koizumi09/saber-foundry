//! Bind a spatial graph to catalog node specs and validate the result.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use indexmap::IndexMap;
use serde_json::Value;

use saber_schema::TypeSystemIndex;
use saber_wire::coerce_canonical_value;

use crate::catalog::{ExecSpec, Invocation, NodeKind, NodeSpec, PinSpec};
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
    pub value_class: Option<String>,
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
    /// Canonical intrinsic ID for primitive nodes.
    pub intrinsic: Option<String>,
    /// Declared stable effect labels for this node contract.
    pub effects: Vec<String>,
    /// Invocation mode (`stateless` by default, or `persistent`).
    pub invocation: Invocation,
    /// Node-level generic type parameters declared by the catalog entry.
    pub type_params: Vec<String>,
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

    pub fn is_primitive(&self) -> bool {
        self.definition
            .as_ref()
            .map(|definition| definition.kind == NodeKind::Primitive)
            .unwrap_or(false)
    }

    pub fn is_abstract(&self) -> bool {
        self.definition
            .as_ref()
            .map(|definition| definition.abstract_node)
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


pub(super) fn parse_config_object(node: &GraphNode, diagnostics: &mut Vec<Diagnostic>) -> serde_json::Map<String, Value> {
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


pub fn sanitize_literal_text(text: &str) -> String {
    parse_literal_value(text)
}

mod control;
mod graph;
mod literal;
mod pins;
mod signals;
mod start;
mod variables;

pub use graph::bind_graph;
