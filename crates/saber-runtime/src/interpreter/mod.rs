//! Single-owner explicit-token scheduler and graph interpreter.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use saber_compiler::{
    bind::{BoundGraph, BoundNode, BoundWire, DataPinBinding},
    extract::PinKind,
    variables::default_value_for_type,
    Invocation, NodeSpec,
};
use saber_wire::{
    coerce_canonical_value, format_type, parse_type, CanonicalValue, NodePayloadSchema,
    SemanticError,
};

use crate::error::{ErrorBlame, ErrorCategory, NodeErrorKind, NodeRuntimeError, StructuredError};
use crate::invoke::{prepare_template, PreparedTemplate};
use crate::literal::parse_literal_value;
use crate::pool::{InvocationOptions, WorkerPool};
use crate::session::{SessionCommand, SessionEvent};
use crate::trace::{
    details_from, runtime_value_to_json, ExecutionRecord, RuntimeWarning, TraceCallback,
    TraceSession,
};
use crate::value::{QueueRef, RuntimeValue, Scope, ScopeKey, ScopeNode};

mod execution;
mod flow;
mod lifecycle;
mod queues;
mod runtime;
mod sessions;
mod signals;
mod values;

type PreparedTemplateCache = Arc<Mutex<HashMap<(u64, String), Arc<PreparedTemplate>>>>;

#[derive(Clone, Default)]
pub struct RunOptions {
    pub max_steps: Option<u64>,
    pub timeout: Option<Duration>,
    pub cancel: Option<Arc<AtomicBool>>,
    pub trace: Option<TraceCallback>,
}

impl RunOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_max_steps(mut self, max_steps: u64) -> Self {
        self.max_steps = Some(max_steps);
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    pub fn with_cancel(mut self, cancel: Arc<AtomicBool>) -> Self {
        self.cancel = Some(cancel);
        self
    }

    pub fn with_trace(mut self, trace: TraceCallback) -> Self {
        self.trace = Some(trace);
        self
    }
}

#[derive(Debug, Clone)]
pub struct RunResult {
    pub output_names: Vec<String>,
    pub outputs: Vec<serde_json::Value>,
    pub records: Vec<ExecutionRecord>,
    pub warnings: Vec<RuntimeWarning>,
    /// Wall-clock execution time of the graph in milliseconds.
    pub duration_ms: f64,
}

#[derive(Debug, Clone)]
pub struct ExecutionError {
    pub message: String,
    pub node_id: Option<String>,
    pub node_name: Option<String>,
    pub original_type: Option<String>,
    pub traceback: Option<String>,
    pub records: Vec<ExecutionRecord>,
    pub warnings: Vec<RuntimeWarning>,
    /// Wall-clock execution time before the failure, in milliseconds.
    pub duration_ms: f64,
    /// Structured frozen error record (additive alongside legacy fields).
    pub structured: Option<StructuredError>,
}

impl ExecutionError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            node_id: None,
            node_name: None,
            original_type: None,
            traceback: None,
            records: Vec::new(),
            warnings: Vec::new(),
            duration_ms: 0.0,
            structured: None,
        }
    }

    pub fn from_structured(error: StructuredError) -> Self {
        Self {
            message: error.message.clone(),
            node_id: error.blame.as_ref().map(|blame| blame.node.clone()),
            node_name: None,
            original_type: None,
            traceback: error.stack.clone(),
            records: Vec::new(),
            warnings: Vec::new(),
            duration_ms: 0.0,
            structured: Some(error),
        }
    }

    /// Return the structured error record, synthesizing one from legacy fields
    /// for internal/legacy errors that did not carry one.
    pub fn structured_error(&self) -> StructuredError {
        if let Some(structured) = &self.structured {
            return structured.clone();
        }
        let category = match self.original_type.as_deref() {
            Some("NodeCompileError") => ErrorCategory::Compile,
            Some("NodeSetupError") => ErrorCategory::Setup,
            Some("WorkerProtocolError") | Some("ProtocolError") => ErrorCategory::Protocol,
            Some("TimeoutError") => ErrorCategory::Timeout,
            Some("CancelledError") => ErrorCategory::Cancelled,
            _ => ErrorCategory::Invocation,
        };
        let code = match category {
            ErrorCategory::Compile => "node.compile",
            ErrorCategory::Setup => "worker.setup",
            ErrorCategory::Protocol => "protocol.error",
            ErrorCategory::Timeout => "timeout",
            ErrorCategory::Cancelled => "cancelled",
            ErrorCategory::Boundary => "type.mismatch",
            ErrorCategory::Invocation => "graph.error",
        };
        let mut structured = StructuredError::new(category, code, self.message.clone());
        if let Some(node_id) = self.node_id.clone().or_else(|| self.node_name.clone()) {
            structured.blame = Some(ErrorBlame::new("node", node_id));
        }
        if let Some(traceback) = &self.traceback {
            if !traceback.is_empty() {
                structured.stack = Some(traceback.clone());
            }
        }
        structured
    }

    fn with_node(mut self, node_id: Option<String>, node_name: Option<String>) -> Self {
        self.node_id = node_id;
        self.node_name = node_name;
        self
    }
}

impl std::fmt::Display for ExecutionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ExecutionError {}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TokenContext {
    region_id: Option<u64>,
}

#[derive(Clone)]
struct NodeRun {
    node_id: String,
    node_name: String,
    token_ctx: TokenContext,
    pure: bool,
    /// Data inputs sorted by ordinal.
    input_bindings: Vec<DataPinBinding>,
    input_values: Vec<Option<RuntimeValue>>,
    next_input: usize,
    invocation: u64,
    started: Instant,
    recorded: bool,
    abstract_node: bool,
}

#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
enum Frame {
    Token {
        node_id: String,
        input_port: usize,
        ctx: TokenContext,
    },
    NodeInputs {
        run: NodeRun,
    },
    /// Pure-node input resolution that does not emit a trace/run until all
    /// inputs succeed; failures propagate through the pure memo without
    /// evaluating downstream pure nodes.
    PureInputs {
        node_id: String,
        token_ctx: TokenContext,
        input_bindings: Vec<DataPinBinding>,
        input_values: Vec<Option<RuntimeValue>>,
        next_input: usize,
    },
    GraphWait {
        run: NodeRun,
        child_id: u64,
        inputs: Vec<RuntimeValue>,
        kind: GraphWaitKind,
    },
    ScriptWait {
        run: NodeRun,
        invocation_id: u64,
        inputs: Vec<RuntimeValue>,
        kind: ScriptWaitKind,
    },
    CallableSnapshot {
        run: NodeRun,
        callable: CallableRefValue,
        target_node: BoundNode,
        input_bindings: Vec<DataPinBinding>,
        input_values: Vec<Option<RuntimeValue>>,
        next_input: usize,
        inputs: Vec<RuntimeValue>,
    },
    QueueWait {
        run: NodeRun,
        queue_ref: QueueRef,
    },
    QueueAddWait {
        run: NodeRun,
        queue_ref: QueueRef,
        queued_id: u64,
        job_id: u64,
        suspended: bool,
    },
    AwaitWait {
        run: NodeRun,
        job_id: u64,
        suspended: bool,
    },
    EmitWait {
        run: NodeRun,
        ctx: TokenContext,
        mode: String,
        snapshots: Vec<Vec<RuntimeValue>>,
        targets: Vec<ListenerTarget>,
        next_index: usize,
        pending: Vec<(usize, u64)>,
        outcomes: BTreeMap<usize, Result<Vec<ExecutionRecord>, ExecutionError>>,
        suspended: bool,
    },
    SequenceNext {
        node_id: String,
        ctx: TokenContext,
        wires: Vec<(usize, BoundWire)>,
        next_index: usize,
    },
}

#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
enum GraphWaitKind {
    GraphNode,
    CallableTarget {
        target_id: String,
        target_name: String,
        target_activation_id: u64,
        job_id: u64,
        target_inputs: Vec<RuntimeValue>,
        invocation: u64,
        started: Instant,
        callable_runner_run: NodeRun,
    },
}

#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
enum ScriptWaitKind {
    ScriptNode,
    CallableTarget {
        target_id: String,
        target_name: String,
        target_activation_id: u64,
        job_id: u64,
        target_inputs: Vec<RuntimeValue>,
        invocation: u64,
        started: Instant,
        callable_runner_run: NodeRun,
    },
}

#[derive(Debug, Clone)]
struct CallableRefValue {
    activation_id: u64,
    target_id: String,
}

#[derive(Debug, Clone)]
enum WaitKind {
    Invocation(u64),
    Child(u64),
    AnyChild,
    Region(u64),
    Job(u64),
    QueueWait(QueueRef),
    QueueAdd(QueueRef),
    Emit,
}

struct Task {
    id: u64,
    activation_id: u64,
    instance_path: String,
    scope: Scope,
    token_ctx: TokenContext,
    branch_index: Option<usize>,
    stack: Vec<Frame>,
    pure_stack: Vec<String>,
    waiting: Option<WaitKind>,
    done: bool,
    branch_joined: bool,
    branch_fork_node_id: Option<String>,
    branch_fork_node_name: Option<String>,
    branch_target_node: Option<String>,
}

#[derive(Clone, Debug)]
struct QueueState {
    capacity: usize,
    on_full: String,
    items: VecDeque<u64>,
    closed: bool,
    revision: u64,
}

impl QueueState {
    fn state(&self) -> &'static str {
        if self.closed {
            "closed"
        } else if self.items.is_empty() {
            "empty"
        } else if self.items.len() >= self.capacity {
            "full"
        } else {
            "partial"
        }
    }
}

#[derive(Clone, Debug)]
enum Variable {
    Value {
        type_name: String,
        value: CanonicalValue,
    },
    Queue(QueueState),
}

#[derive(Clone, Debug)]
struct RegionArrival {
    branch_index: usize,
    scope: Scope,
}

struct ForkRegion {
    id: u64,
    fork_node_id: String,
    fork_node_name: String,
    parent_task_id: u64,
    parent_context: TokenContext,
    base_scope: Scope,
    expected_branches: usize,
    branch_tasks: Vec<u64>,
    branches_remaining: usize,
    arrivals: BTreeMap<String, BTreeMap<usize, RegionArrival>>,
    variable_writers: HashMap<String, BTreeSet<usize>>,
    warned_variables: BTreeSet<String>,
}

impl ForkRegion {
    fn region_string(&self, instance_path: &str) -> String {
        format!("{instance_path}:fork:{}:{}", self.fork_node_id, self.id)
    }
}

#[derive(Clone)]
enum ActivationStatus {
    Active,
    Returned {
        names: Vec<String>,
        values: Vec<RuntimeValue>,
    },
    Failed(Box<ExecutionError>),
    Cancelled,
}

struct Activation {
    parent_id: Option<u64>,
    graph: Arc<BoundGraph>,
    instance_path: String,
    entrypoint: String,
    register_signals: bool,
    start_node_id: Option<String>,
    return_node_ids: Vec<String>,
    scope: Scope,
    variables: BTreeMap<String, Variable>,
    records: Vec<ExecutionRecord>,
    node_invocations: HashMap<String, u64>,
    child_counter: u64,
    regions: HashMap<u64, ForkRegion>,
    regions_by_task: HashMap<u64, u64>,
    registrations: Vec<(String, String)>,
    data_input_wires: HashMap<(String, usize), BoundWire>,
    exec_output_wires: HashMap<(String, usize), BoundWire>,
    node_index: HashMap<String, usize>,
    status: ActivationStatus,
    listener_mode: bool,
}

#[derive(Clone)]
struct QueuedCallable {
    target_id: String,
    inputs: Vec<RuntimeValue>,
    job_id: u64,
    activation_id: u64,
}

#[derive(Clone)]
struct JobState {
    done: bool,
    value: Option<CanonicalValue>,
    error: Option<StructuredError>,
    consumed: bool,
}

#[derive(Clone)]
struct ListenerTarget {
    owner_activation_id: u64,
    listener_id: String,
    instance_path: String,
}

#[derive(Default)]
struct SignalChannel {
    listeners: Vec<ListenerTarget>,
}

pub(crate) struct InvocationCompletion {
    pub(crate) invocation_id: u64,
    pub(crate) result: Result<Vec<CanonicalValue>, NodeRuntimeError>,
}

pub(crate) enum SchedulerEvent {
    Invocation(InvocationCompletion),
    Session(SessionEvent),
}

struct InFlightInvocation {
    task_id: u64,
    cancel: Arc<AtomicBool>,
}

struct PersistentSession {
    session_id: u64,
    schema: NodePayloadSchema,
    node_name: String,
    language: String,
    rust_backend: bool,
    owner_invocation_id: u64,
    command_tx: Sender<SessionCommand>,
    cancel: Arc<AtomicBool>,
    manager: Option<JoinHandle<()>>,
    /// Trigger invocation id -> owning task id, including the owner trigger.
    pending: BTreeMap<u64, u64>,
}

enum SessionEntry {
    Live(Box<PersistentSession>),
    Closed,
}

#[derive(Clone)]
enum Resolution {
    Ready(RuntimeValue),
    NeedPure(String),
    Failed(Box<StructuredError>),
}

type ScopeMemoKey = (String, u64);

#[derive(Clone, Debug, Default)]
struct PureMemoEntry {
    outputs: Vec<Option<RuntimeValue>>,
    error: Option<StructuredError>,
}

type ScopeMemo = HashMap<ScopeMemoKey, PureMemoEntry>;

struct Scheduler {
    tasks: HashMap<u64, Task>,
    ready: VecDeque<u64>,
    activations: HashMap<u64, Activation>,
    root_activation: u64,
    next_task_id: u64,
    next_activation_id: u64,
    next_scope_id: u64,
    next_region_id: u64,
    next_job_id: u64,
    next_queued_callable_id: u64,
    next_invocation_id: u64,
    scope_memos: HashMap<u64, ScopeMemo>,
    variable_epoch: u64,
    jobs: HashMap<u64, JobState>,
    queued_callables: HashMap<u64, QueuedCallable>,
    signals: HashMap<String, SignalChannel>,
    trace: TraceSession,
    warnings: Vec<RuntimeWarning>,
    steps: u64,
    max_steps: Option<u64>,
    timeout: Option<f64>,
    deadline: Option<Instant>,
    external_cancel: Option<Arc<AtomicBool>>,
    invocations: HashMap<u64, InFlightInvocation>,
    invocation_results: HashMap<u64, Result<Vec<CanonicalValue>, NodeRuntimeError>>,
    invocation_tx: Sender<SchedulerEvent>,
    invocation_rx: Receiver<SchedulerEvent>,
    sessions: HashMap<(u64, String), SessionEntry>,
    next_session_id: u64,
    shared_pool: Arc<Mutex<WorkerPool>>,
    prepared_templates: PreparedTemplateCache,
    root_graph: Option<Arc<BoundGraph>>,
    root_inputs: Option<Vec<CanonicalValue>>,
    last_committed_scope: Option<Scope>,
    pending_queue_targets: HashMap<u64, QueueRef>,
}

struct ActivationSeed {
    graph: Arc<BoundGraph>,
    parent_id: Option<u64>,
    instance_path: String,
    entrypoint: String,
    register_signals: bool,
    listener_mode: bool,
    inputs: Vec<RuntimeValue>,
    listener: Option<(String, Vec<RuntimeValue>)>,
}

impl RunResult {
    pub fn output_object(&self) -> serde_json::Value {
        let mut map = serde_json::Map::new();
        for (name, value) in self.output_names.iter().zip(self.outputs.iter()) {
            map.insert(name.clone(), value.clone());
        }
        serde_json::Value::Object(map)
    }
}

fn unavailable_output_error(source: &BoundNode, port: usize) -> ExecutionError {
    let name = source
        .data_outputs
        .get(port)
        .map(|binding| binding.name.clone())
        .unwrap_or_else(|| port.to_string());
    let message = format!(
        "data output '{}' of node '{}' ({}) is unavailable",
        name, source.id, source.name
    );
    let structured = StructuredError::boundary("output.unavailable", message.clone())
        .with_blame(ErrorBlame::new("source", source.id.clone()).with_pin(name));
    ExecutionError::from_structured(structured)
        .with_node(Some(source.id.clone()), Some(source.name.clone()))
}

fn node_runtime_message(error: &NodeRuntimeError) -> String {
    error.message.clone()
}

/// Build the structured error and legacy type label for a worker failure.
fn node_error_parts(error: &NodeRuntimeError, node: &BoundNode) -> (StructuredError, String, bool) {
    let original_type = if error.error_type.is_empty() {
        match error.kind {
            NodeErrorKind::Compile => "NodeCompileError".to_string(),
            NodeErrorKind::Setup => "NodeSetupError".to_string(),
            NodeErrorKind::Protocol => "WorkerProtocolError".to_string(),
            NodeErrorKind::Timeout => "TimeoutError".to_string(),
            NodeErrorKind::Cancelled => "CancelledError".to_string(),
            _ => "NodeError".to_string(),
        }
    } else {
        error.error_type.clone()
    };
    let side = if error.kind == NodeErrorKind::Payload {
        "source"
    } else {
        "worker"
    };
    let structured = error.to_structured_error(Some(&node.id), Some(&node.name), side);
    let route = matches!(
        error.kind,
        NodeErrorKind::Invocation
            | NodeErrorKind::Payload
            | NodeErrorKind::Setup
            | NodeErrorKind::Protocol
    );
    (structured, original_type, route)
}

/// Convert a `saber_wire::SemanticError` (e.g. from a future in-process floor
/// primitive) into the runtime structured error channel.
pub fn structured_error_from_semantic(error: &SemanticError) -> StructuredError {
    StructuredError::from_semantic(error)
}

fn legacy_type_for_structured(error: &StructuredError) -> String {
    match error.category {
        ErrorCategory::Compile => "NodeCompileError".to_string(),
        ErrorCategory::Setup => "NodeSetupError".to_string(),
        ErrorCategory::Protocol => "WorkerProtocolError".to_string(),
        ErrorCategory::Timeout => "TimeoutError".to_string(),
        ErrorCategory::Cancelled => "CancelledError".to_string(),
        ErrorCategory::Boundary => {
            if error.code == "input.missing" {
                "NodeInputError".to_string()
            } else {
                "TypeError".to_string()
            }
        }
        ErrorCategory::Invocation => "NodeError".to_string(),
    }
}

fn same_wait(a: &WaitKind, b: &WaitKind) -> bool {
    match (a, b) {
        (WaitKind::Job(x), WaitKind::Job(y)) => x == y,
        (WaitKind::QueueWait(x), WaitKind::QueueWait(y)) => x == y,
        (WaitKind::QueueAdd(x), WaitKind::QueueAdd(y)) => x == y,
        (WaitKind::Invocation(x), WaitKind::Invocation(y)) => x == y,
        (WaitKind::Child(x), WaitKind::Child(y)) => x == y,
        (WaitKind::Region(x), WaitKind::Region(y)) => x == y,
        (WaitKind::AnyChild, WaitKind::AnyChild) => true,
        (WaitKind::Emit, WaitKind::Emit) => true,
        _ => false,
    }
}

/// Run a bound graph with the single-owner scheduler.
pub fn run_graph(
    graph: &BoundGraph,
    inputs: &[CanonicalValue],
    options: RunOptions,
) -> Result<RunResult, ExecutionError> {
    let mut scheduler = Scheduler::new(&options);
    scheduler.set_root_inputs(Arc::new(graph.clone()), inputs.to_vec());
    let started = Instant::now();
    let outcome = scheduler.execute();
    let duration_ms = crate::trace::round3(started.elapsed().as_secs_f64() * 1000.0);
    match outcome {
        Ok(mut result) => {
            result.duration_ms = duration_ms;
            Ok(result)
        }
        Err(mut error) => {
            error.duration_ms = duration_ms;
            Err(error)
        }
    }
}
