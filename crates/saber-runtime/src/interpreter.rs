//! Single-owner explicit-token scheduler and graph interpreter.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use saber_compiler::{
    bind::{BoundGraph, BoundNode, BoundWire, DataPinBinding},
    extract::PinKind,
    variables::default_value_for_type,
    NodeSpec,
};
use saber_wire::{coerce_canonical_value, parse_type, CanonicalValue};

use crate::error::{NodeErrorKind, NodeRuntimeError};
use crate::invoke::prepare_invocation;
use crate::literal::parse_literal_value;
use crate::pool::{InvocationOptions, WorkerPool};
use crate::trace::{
    details_from, runtime_value_to_json, ExecutionRecord, RuntimeWarning, TraceCallback,
    TraceSession,
};
use crate::value::{QueueRef, RuntimeValue, Scope, ScopeKey, ScopeNode};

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
}

impl ExecutionError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            node_id: None,
            node_name: None,
            original_type: None,
            traceback: None,
            records: Vec::new(),
            warnings: Vec::new(),
        }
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
}

#[derive(Clone)]
enum Frame {
    Token {
        node_id: String,
        input_port: usize,
        ctx: TokenContext,
    },
    NodeInputs {
        run: NodeRun,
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
        target_instance_path: String,
    },
}

#[derive(Clone)]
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
        target_instance_path: String,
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
    Failed(ExecutionError),
    Cancelled,
}

struct Activation {
    id: u64,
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
    error: Option<String>,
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

struct InvocationCompletion {
    invocation_id: u64,
    result: Result<Vec<CanonicalValue>, NodeRuntimeError>,
}

struct InFlightInvocation {
    task_id: u64,
    activation_id: u64,
    node_id: String,
    node_name: String,
    cancel: Arc<AtomicBool>,
}

#[derive(Clone)]
enum Resolution {
    Ready(RuntimeValue),
    NeedPure(String),
}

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
    scope_memos: HashMap<u64, HashMap<(String, u64), Vec<Option<RuntimeValue>>>>,
    variable_epoch: u64,
    jobs: HashMap<u64, JobState>,
    queued_callables: HashMap<u64, QueuedCallable>,
    signals: HashMap<String, SignalChannel>,
    trace: TraceSession,
    warnings: Vec<RuntimeWarning>,
    steps: u64,
    max_steps: Option<u64>,
    timeout: Option<f64>,
    started: Instant,
    deadline: Option<Instant>,
    external_cancel: Option<Arc<AtomicBool>>,
    invocations: HashMap<u64, InFlightInvocation>,
    invocation_results: HashMap<u64, Result<Vec<CanonicalValue>, NodeRuntimeError>>,
    invocation_tx: Sender<InvocationCompletion>,
    invocation_rx: Receiver<InvocationCompletion>,
    shared_pool: Arc<Mutex<WorkerPool>>,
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

impl Scheduler {
    fn new(options: &RunOptions) -> Self {
        let (invocation_tx, invocation_rx) = mpsc::channel();
        let max_steps = options.max_steps;
        let timeout_seconds = options.timeout.map(|value| value.as_secs_f64());
        let deadline = options.timeout.map(|value| Instant::now() + value);
        Self {
            tasks: HashMap::new(),
            ready: VecDeque::new(),
            activations: HashMap::new(),
            root_activation: 0,
            next_task_id: 0,
            next_activation_id: 0,
            next_scope_id: 0,
            next_region_id: 0,
            next_job_id: 0,
            next_queued_callable_id: 0,
            next_invocation_id: 0,
            scope_memos: HashMap::new(),
            variable_epoch: 0,
            jobs: HashMap::new(),
            queued_callables: HashMap::new(),
            signals: HashMap::new(),
            trace: TraceSession::new(options.trace.clone()),
            warnings: Vec::new(),
            steps: 0,
            max_steps,
            timeout: timeout_seconds,
            started: Instant::now(),
            deadline,
            external_cancel: options.cancel.clone(),
            invocations: HashMap::new(),
            invocation_results: HashMap::new(),
            invocation_tx,
            invocation_rx,
            shared_pool: Arc::new(Mutex::new(WorkerPool::new())),
            root_graph: None,
            root_inputs: None,
            last_committed_scope: None,
            pending_queue_targets: HashMap::new(),
        }
    }

    fn alloc_scope(&mut self, parent: Option<Scope>, overlay: BTreeMap<ScopeKey, RuntimeValue>) -> Scope {
        self.next_scope_id += 1;
        Arc::new(ScopeNode {
            id: self.next_scope_id,
            parent,
            overlay,
        })
    }

    fn alloc_child_scope(&mut self, parent: &Scope) -> Scope {
        self.alloc_scope(Some(parent.clone()), BTreeMap::new())
    }

    fn write_scope(&mut self, parent: &Scope, overlay: BTreeMap<ScopeKey, RuntimeValue>) -> Scope {
        self.alloc_scope(Some(parent.clone()), overlay)
    }

    fn next_task_id(&mut self) -> u64 {
        self.next_task_id += 1;
        self.next_task_id
    }

    fn next_activation_id(&mut self) -> u64 {
        self.next_activation_id += 1;
        self.next_activation_id
    }

    fn next_region_id(&mut self) -> u64 {
        self.next_region_id += 1;
        self.next_region_id
    }

    fn next_job_id(&mut self) -> u64 {
        self.next_job_id += 1;
        self.next_job_id
    }

    fn next_queued_callable_id(&mut self) -> u64 {
        self.next_queued_callable_id += 1;
        self.next_queued_callable_id
    }

    fn next_invocation_id(&mut self) -> u64 {
        self.next_invocation_id += 1;
        self.next_invocation_id
    }

    fn timeout_label(&self) -> String {
        let Some(value) = self.timeout else {
            return String::new();
        };
        if value.fract() == 0.0 {
            format!("{}", value as i64)
        } else {
            format!("{value}")
        }
    }

    fn check_active(&self) -> Result<(), ExecutionError> {
        if self
            .external_cancel
            .as_ref()
            .map(|flag| flag.load(Ordering::SeqCst))
            .unwrap_or(false)
        {
            return Err(ExecutionError::new("graph execution cancelled"));
        }
        if let Some(deadline) = self.deadline {
            if Instant::now() > deadline {
                return Err(ExecutionError::new(format!(
                    "graph execution timed out after {}s",
                    self.timeout_label()
                )));
            }
        }
        Ok(())
    }

    fn step_active(&mut self) -> Result<(), ExecutionError> {
        self.check_active()?;
        self.steps += 1;
        if let Some(max_steps) = self.max_steps {
            if self.steps > max_steps {
                return Err(ExecutionError::new(format!(
                    "step limit exceeded: graph executed more than {max_steps} step(s)"
                )));
            }
        }
        Ok(())
    }

    fn emit_trace(
        &mut self,
        kind: &str,
        context: &str,
        node_id: Option<&str>,
        node_name: Option<&str>,
        duration_ms: Option<f64>,
        inputs: &[RuntimeValue],
        outputs: &[RuntimeValue],
        error: Option<String>,
        details: serde_json::Map<String, serde_json::Value>,
    ) {
        let input_json = inputs.iter().map(runtime_value_to_json).collect();
        let output_json = outputs.iter().map(runtime_value_to_json).collect();
        self.trace.emit(
            kind,
            context,
            node_id,
            node_name,
            duration_ms,
            input_json,
            output_json,
            error,
            details,
        );
    }

    fn emit_trace_no_values(
        &mut self,
        kind: &str,
        context: &str,
        node_id: Option<&str>,
        node_name: Option<&str>,
        details: serde_json::Map<String, serde_json::Value>,
    ) {
        self.emit_trace(
            kind,
            context,
            node_id,
            node_name,
            None,
            &[],
            &[],
            None,
            details,
        );
    }

    fn activation_ref(&self, activation_id: u64) -> Result<&Activation, ExecutionError> {
        self.activations
            .get(&activation_id)
            .ok_or_else(|| ExecutionError::new("internal error: missing activation"))
    }

    fn activation_mut(&mut self, activation_id: u64) -> Result<&mut Activation, ExecutionError> {
        self.activations
            .get_mut(&activation_id)
            .ok_or_else(|| ExecutionError::new("internal error: missing activation"))
    }

    fn activation_node(
        &self,
        activation_id: u64,
        node_id: &str,
    ) -> Result<BoundNode, ExecutionError> {
        let activation = self.activation_ref(activation_id)?;
        let Some(index) = activation.node_index.get(node_id).copied() else {
            let _ = node_id;
            return Err(ExecutionError::new(format!(
                "execution reached unknown node '{node_id}'"
            )));
        };
        Ok(activation.graph.nodes[index].clone())
    }

    fn activation_is_active(&self, activation_id: u64) -> bool {
        self.activations
            .get(&activation_id)
            .map(|activation| matches!(activation.status, ActivationStatus::Active))
            .unwrap_or(false)
    }

    fn create_activation(&mut self, seed: ActivationSeed) -> Result<u64, ExecutionError> {
        let activation_id = self.next_activation_id();
        let graph = seed.graph;
        let root_scope = self.alloc_scope(None, BTreeMap::new());
        let mut node_index = HashMap::new();
        let mut start_node_id = None;
        let mut return_node_ids = Vec::new();
        for (index, node) in graph.nodes.iter().enumerate() {
            node_index.insert(node.id.clone(), index);
            if node.is_start {
                start_node_id = Some(node.id.clone());
            }
            if node.is_return() {
                return_node_ids.push(node.id.clone());
            }
        }
        let mut data_input_wires = HashMap::new();
        let mut exec_output_wires = HashMap::new();
        for wire in &graph.wires {
            let Some(source_index) = node_index.get(&wire.source_node_id).copied() else {
                return Err(ExecutionError::new(format!(
                    "wire '{}' references an unknown node",
                    wire.id
                )));
            };
            let Some(target_index) = node_index.get(&wire.target_node_id).copied() else {
                return Err(ExecutionError::new(format!(
                    "wire '{}' references an unknown node",
                    wire.id
                )));
            };
            let source = &graph.nodes[source_index];
            let target = &graph.nodes[target_index];
            match wire.kind {
                PinKind::Data => {
                    if wire.source_port >= source.data_outputs.len() {
                        return Err(ExecutionError::new(format!(
                            "wire '{}' references missing data output port {} on node '{}'",
                            wire.id, wire.source_port, source.id
                        )));
                    }
                    if wire.target_port >= target.data_inputs.len() {
                        return Err(ExecutionError::new(format!(
                            "wire '{}' references missing data input port {} on node '{}'",
                            wire.id, wire.target_port, target.id
                        )));
                    }
                    let key = (target.id.clone(), wire.target_port);
                    if data_input_wires.contains_key(&key) {
                        return Err(ExecutionError::new(format!(
                            "data input port {} on node '{}' is connected by multiple wires",
                            wire.target_port, target.id
                        )));
                    }
                    data_input_wires.insert(key, wire.clone());
                }
                PinKind::Exec => {
                    if wire.source_port >= source.exec_outputs.len() {
                        return Err(ExecutionError::new(format!(
                            "wire '{}' references missing exec output port {} on node '{}'",
                            wire.id, wire.source_port, source.id
                        )));
                    }
                    if wire.target_port >= target.exec_inputs.len() {
                        return Err(ExecutionError::new(format!(
                            "wire '{}' references missing exec input port {} on node '{}'",
                            wire.id, wire.target_port, target.id
                        )));
                    }
                    let key = (source.id.clone(), wire.source_port);
                    if exec_output_wires.contains_key(&key) {
                        return Err(ExecutionError::new(format!(
                            "exec output port {} on node '{}' is connected by multiple wires",
                            wire.source_port, source.id
                        )));
                    }
                    exec_output_wires.insert(key, wire.clone());
                }
            }
        }
        let mut variables = BTreeMap::new();
        for variable in &graph.variables {
            if variable.is_queue() {
                variables.insert(
                    variable.name.clone(),
                    Variable::Queue(QueueState {
                        capacity: variable.capacity.max(1) as usize,
                        on_full: variable.on_full.clone(),
                        items: VecDeque::new(),
                        closed: false,
                        revision: 0,
                    }),
                );
            } else {
                let initial = variable.initial_value.clone().unwrap_or_else(|| {
                    default_value_for_type(&variable.r#type)
                        .unwrap_or(CanonicalValue::Null)
                });
                variables.insert(
                    variable.name.clone(),
                    Variable::Value {
                        type_name: variable.r#type.clone(),
                        value: initial,
                    },
                );
            }
        }
        let activation = Activation {
            id: activation_id,
            parent_id: seed.parent_id,
            graph,
            instance_path: seed.instance_path,
            entrypoint: seed.entrypoint,
            register_signals: seed.register_signals,
            start_node_id,
            return_node_ids,
            scope: root_scope,
            variables,
            records: Vec::new(),
            node_invocations: HashMap::new(),
            child_counter: 0,
            regions: HashMap::new(),
            regions_by_task: HashMap::new(),
            registrations: Vec::new(),
            data_input_wires,
            exec_output_wires,
            node_index,
            status: ActivationStatus::Active,
            listener_mode: seed.listener_mode,
        };
        self.activations.insert(activation_id, activation);
        self.enter_signals(activation_id)?;

        if let Some((listener_id, values)) = seed.listener {
            let listener = self.activation_node(activation_id, &listener_id)?;
            if values.len() != listener.data_outputs.len() {
                return Err(ExecutionError::new(format!(
                    "signal listener node '{listener_id}' expects {} value(s) but got {}",
                    listener.data_outputs.len(),
                    values.len()
                )));
            }
            let mut overlay = BTreeMap::new();
            for (index, value) in values.iter().cloned().enumerate() {
                overlay.insert((listener_id.clone(), index), value);
            }
            let old_scope = self.activation_ref(activation_id)?.scope.clone();
            let scope = self.alloc_scope(Some(old_scope), overlay);
            self.activation_mut(activation_id)?.scope = scope.clone();
            self.record_plain(
                activation_id,
                &listener.id,
                &listener.name,
                &values,
                &values,
                None,
            )?;
            let task_id = self.next_task_id();
            let instance_path = self
                .activation_ref(activation_id)?
                .instance_path
                .clone();
            let wires = self.ordered_exec_wires(activation_id, &listener.id, false)?;
            let mut stack = Vec::new();
            for (_port, wire) in wires.into_iter().rev() {
                self.emit_edge_fired(
                    activation_id,
                    &listener.id,
                    &listener.name,
                    &wire,
                    &TokenContext { region_id: None },
                )?;
                stack.push(Frame::Token {
                    node_id: wire.target_node_id.clone(),
                    input_port: wire.target_port,
                    ctx: TokenContext { region_id: None },
                });
            }
            let scope = self.activation_ref(activation_id)?.scope.clone();
            let task = Task {
                id: task_id,
                activation_id,
                instance_path,
                scope,
                token_ctx: TokenContext { region_id: None },
                branch_index: None,
                stack,
                pure_stack: Vec::new(),
                waiting: None,
                done: false,
                branch_joined: false,
                branch_fork_node_id: None,
                branch_fork_node_name: None,
                branch_target_node: None,
            };
            self.tasks.insert(task_id, task);
            self.ready.push_back(task_id);
            return Ok(activation_id);
        }

        // Seed start outputs for a normal activation.
        let activation = self.activation_ref(activation_id)?;
        let start_id = activation.start_node_id.clone().ok_or_else(|| {
            ExecutionError::new("validated graph has no start node")
        })?;
        let start = self.activation_node(activation_id, &start_id)?;
        let mut bindings = start.data_outputs.clone();
        bindings.sort_by_key(|binding| binding.ordinal);
        if seed.inputs.len() != bindings.len() {
            return Err(ExecutionError::new(format!(
                "graph expects {} input(s) but got {}",
                bindings.len(),
                seed.inputs.len()
            )));
        }
        let mut overlay = BTreeMap::new();
        for (value, binding) in seed.inputs.iter().cloned().zip(bindings.iter()) {
            let coerced = self.coerce_boundary_value(
                activation_id,
                &start.id,
                &start.name,
                value,
                &binding.type_name,
                &format!("graph input '{}'", binding.name),
            )?;
            if binding.ordinal >= start.data_outputs.len() {
                return Err(ExecutionError::new(format!(
                    "start data output pin '{}' has invalid port ordinal {}",
                    binding.pin_id, binding.ordinal
                )));
            }
            overlay.insert((start.id.clone(), binding.ordinal), coerced);
        }
        let scope = self.alloc_scope(Some(activation.scope.clone()), overlay);
        self.activation_mut(activation_id)?.scope = scope;
        let wires = self.ordered_exec_wires(activation_id, &start.id, false)?;
        let task_id = self.next_task_id();
        let instance_path = self.activation_ref(activation_id)?.instance_path.clone();
        let mut stack = Vec::new();
        for (_port, wire) in wires.into_iter().rev() {
            self.emit_edge_fired(
                activation_id,
                &start.id,
                &start.name,
                &wire,
                &TokenContext { region_id: None },
            )?;
            stack.push(Frame::Token {
                node_id: wire.target_node_id.clone(),
                input_port: wire.target_port,
                ctx: TokenContext { region_id: None },
            });
        }
        let scope = self.activation_ref(activation_id)?.scope.clone();
        let task = Task {
            id: task_id,
            activation_id,
            instance_path,
            scope,
            token_ctx: TokenContext { region_id: None },
            branch_index: None,
            stack,
            pure_stack: Vec::new(),
            waiting: None,
            done: false,
            branch_joined: false,
            branch_fork_node_id: None,
            branch_fork_node_name: None,
            branch_target_node: None,
        };
        self.tasks.insert(task_id, task);
        self.ready.push_back(task_id);
        Ok(activation_id)
    }

    fn ordered_exec_wires(
        &self,
        activation_id: u64,
        node_id: &str,
        normal_only: bool,
    ) -> Result<Vec<(usize, BoundWire)>, ExecutionError> {
        let activation = self.activation_ref(activation_id)?;
        let Some(index) = activation.node_index.get(node_id).copied() else {
            return Ok(Vec::new());
        };
        let node = &activation.graph.nodes[index];
        let mut ports: Vec<usize> = node
            .exec_outputs
            .iter()
            .filter(|binding| !normal_only || !binding.is_error)
            .map(|binding| binding.ordinal)
            .collect();
        ports.sort_unstable();
        let mut wires = Vec::new();
        for port in ports {
            if let Some(wire) = activation
                .exec_output_wires
                .get(&(node_id.to_string(), port))
            {
                wires.push((port, wire.clone()));
            }
        }
        Ok(wires)
    }

    fn ordered_normal_exec_ports(&self, activation_id: u64, node_id: &str) -> Result<Vec<usize>, ExecutionError> {
        let activation = self.activation_ref(activation_id)?;
        let Some(index) = activation.node_index.get(node_id).copied() else {
            return Ok(Vec::new());
        };
        let node = &activation.graph.nodes[index];
        let mut ports: Vec<usize> = node
            .exec_outputs
            .iter()
            .filter(|binding| !binding.is_error)
            .map(|binding| binding.ordinal)
            .collect();
        ports.sort_unstable();
        Ok(ports)
    }

    fn error_exec_port(&self, activation_id: u64, node_id: &str) -> Result<usize, ExecutionError> {
        let activation = self.activation_ref(activation_id)?;
        let Some(index) = activation.node_index.get(node_id).copied() else {
            return Ok(1);
        };
        let node = &activation.graph.nodes[index];
        if let Some(binding) = node.exec_outputs.iter().find(|binding| binding.is_error) {
            return Ok(binding.ordinal);
        }
        let mut ordinals: Vec<usize> = node.exec_outputs.iter().map(|binding| binding.ordinal).collect();
        ordinals.sort_unstable();
        if ordinals.contains(&1) {
            Ok(1)
        } else {
            Ok(ordinals.last().copied().unwrap_or(1))
        }
    }

    fn emit_edge_fired(
        &mut self,
        activation_id: u64,
        source_node_id: &str,
        source_node_name: &str,
        wire: &BoundWire,
        token_context: &TokenContext,
    ) -> Result<(), ExecutionError> {
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let region_json = token_context
            .region_id
            .map(|id| {
                let instance_path = context.clone();
                let region_string = self
                    .activations
                    .get(&activation_id)
                    .and_then(|activation| activation.regions.get(&id))
                    .map(|region| region.region_string(&instance_path))
                    .unwrap_or_else(|| format!("{context}:region:{id}"));
                serde_json::Value::String(region_string)
            })
            .unwrap_or(serde_json::Value::Null);
        let details = details_from(vec![
            ("wireId", serde_json::Value::String(wire.id.clone())),
            (
                "sourceNodeId",
                serde_json::Value::String(wire.source_node_id.clone()),
            ),
            ("sourcePort", serde_json::Value::from(wire.source_port)),
            (
                "targetNodeId",
                serde_json::Value::String(wire.target_node_id.clone()),
            ),
            ("targetPort", serde_json::Value::from(wire.target_port)),
            ("regionId", region_json),
        ]);
        self.trace.emit(
            "edge_fired",
            &context,
            Some(source_node_id),
            Some(source_node_name),
            None,
            Vec::new(),
            Vec::new(),
            None,
            details,
        );
        Ok(())
    }

    fn coerce_boundary_value(
        &self,
        activation_id: u64,
        node_id: &str,
        node_name: &str,
        value: RuntimeValue,
        type_name: &str,
        path: &str,
    ) -> Result<RuntimeValue, ExecutionError> {
        let trimmed = type_name.trim();
        let effective = if trimmed.is_empty() { "any" } else { trimmed };
        let spec = parse_type(effective).map_err(|exc| {
            ExecutionError::new(format!(
                "{path} has invalid canonical type '{type_name}': {}",
                exc.message
            ))
            .with_node(Some(node_id.to_string()), Some(node_name.to_string()))
        })?;
        if spec.is_resource() || spec.contains_resource() {
            return Ok(value);
        }
        let canonical = match value {
            RuntimeValue::Canonical(canonical) => canonical,
            other => {
                return Err(ExecutionError::new(format!(
                    "{path} expects {}, got {}",
                    effective,
                    other.describe()
                ))
                .with_node(Some(node_id.to_string()), Some(node_name.to_string())));
            }
        };
        let coerced = coerce_canonical_value(&canonical, &spec, path).map_err(|exc| {
            let mut error = ExecutionError::new(exc.message);
            error.node_id = Some(node_id.to_string());
            error.node_name = Some(node_name.to_string());
            error.original_type = Some(exc.exception_type);
            error
        })?;
        let _ = activation_id;
        Ok(RuntimeValue::Canonical(coerced))
    }

    fn default_for_binding(
        &self,
        activation_id: u64,
        node: &BoundNode,
        binding: &DataPinBinding,
    ) -> Result<RuntimeValue, ExecutionError> {
        let trimmed = binding.type_name.trim();
        let effective = if trimmed.is_empty() { "any" } else { trimmed };
        let parsed = parse_type(effective).map_err(|exc| {
            ExecutionError::new(format!(
                "input '{}' of node '{}' ({}) has invalid canonical type '{}': {}",
                binding.name, node.id, node.name, binding.type_name, exc.message
            ))
            .with_node(Some(node.id.clone()), Some(node.name.clone()))
        })?;
        if parsed.is_resource() || parsed.contains_resource() {
            return Err(ExecutionError::new(format!(
                "default for input '{}' of node '{}' ({}) is not allowed on resource-typed pins",
                binding.name, node.id, node.name
            ))
            .with_node(Some(node.id.clone()), Some(node.name.clone())));
        }
        let raw = binding.default.clone().unwrap_or(CanonicalValue::Null);
        self.coerce_boundary_value(
            activation_id,
            &node.id,
            &node.name,
            RuntimeValue::Canonical(raw),
            &binding.type_name,
            &format!("default for input '{}' of node '{}'", binding.name, node.id),
        )
    }

    fn resolve_input_step(
        &mut self,
        activation_id: u64,
        task_scope: &Scope,
        node: &BoundNode,
        binding: &DataPinBinding,
    ) -> Result<Resolution, ExecutionError> {
        let activation = self.activation_ref(activation_id)?;
        let wire = activation
            .data_input_wires
            .get(&(node.id.clone(), binding.ordinal))
            .cloned();
        let Some(wire) = wire else {
            if binding.has_default {
                return Ok(Resolution::Ready(self.default_for_binding(
                    activation_id,
                    node,
                    binding,
                )?));
            }
            return Err(ExecutionError::new(format!(
                "data input '{}' of node '{}' ({}) is not connected",
                binding.name, node.id, node.name
            ))
            .with_node(Some(node.id.clone()), Some(node.name.clone())));
        };
        let resolution = self.resolve_source_output(
            activation_id,
            task_scope,
            &wire.source_node_id,
            wire.source_port,
        )?;
        let Resolution::Ready(value) = resolution else {
            return Ok(resolution);
        };
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let details = details_from(vec![
            ("wireId", serde_json::Value::String(wire.id.clone())),
            (
                "sourceNodeId",
                serde_json::Value::String(wire.source_node_id.clone()),
            ),
            ("sourcePort", serde_json::Value::from(wire.source_port)),
            (
                "targetNodeId",
                serde_json::Value::String(node.id.clone()),
            ),
            ("targetPort", serde_json::Value::from(binding.ordinal)),
        ]);
        self.emit_trace(
            "data_delivered",
            &context,
            Some(&node.id),
            Some(&node.name),
            None,
            &[value.clone()],
            &[],
            None,
            details,
        );
        Ok(Resolution::Ready(value))
    }

    fn resolve_source_output(
        &mut self,
        activation_id: u64,
        scope: &Scope,
        source_id: &str,
        port: usize,
    ) -> Result<Resolution, ExecutionError> {
        let source = self.activation_node(activation_id, source_id)?;
        if port >= source.data_outputs.len() {
            return Err(ExecutionError::new(format!(
                "node '{}' ({}) has no data output port {}",
                source.id, source.name, port
            )));
        }
        let output_binding = &source.data_outputs[port];
        if output_binding.is_callable_ref {
            return Ok(Resolution::Ready(RuntimeValue::CallableRef {
                activation_id,
                target_id: source.id.clone(),
            }));
        }
        let is_pure_builtin = source.is_literal() || source.is_var() || source.is_break_tuple();
        let is_pure_definition = source
            .definition
            .as_ref()
            .map(|_| source.exec_inputs.is_empty() && source.exec_outputs.is_empty())
            .unwrap_or(false);
        if is_pure_builtin || is_pure_definition {
            if let Some(memo) = self.scope_memos.get(&scope.id) {
                if let Some(outputs) = memo.get(&(source.id.clone(), self.variable_epoch)) {
                    if let Some(Some(value)) = outputs.get(port) {
                        return Ok(Resolution::Ready(value.clone()));
                    }
                    return Err(unavailable_output_error(&source, port));
                }
            }
            return Ok(Resolution::NeedPure(source.id));
        }
        if let Some(value) = scope.lookup(&(source.id.clone(), port)) {
            return Ok(Resolution::Ready(value.clone()));
        }
        if source.is_start {
            return Err(ExecutionError::new(format!(
                "graph input output on start node '{}' was not seeded",
                source.id
            )));
        }
        if source.definition.is_some() {
            if !source.exec_inputs.is_empty() || !source.exec_outputs.is_empty() {
                return Err(ExecutionError::new(format!(
                    "data output '{}' of node '{}' ({}) was requested before the node was triggered",
                    source.data_outputs[port].name, source.id, source.name
                ))
                .with_node(Some(source.id.clone()), Some(source.name.clone())));
            }
            return Ok(Resolution::NeedPure(source.id));
        }
        Err(ExecutionError::new(format!(
            "data output '{}' of node '{}' ({}) was requested before it was produced",
            source.data_outputs[port].name, source.id, source.name
        ))
        .with_node(Some(source.id.clone()), Some(source.name.clone())))
    }

    fn lookup_scope_output(
        &self,
        activation_id: u64,
        scope: &Scope,
        source_id: &str,
        port: usize,
    ) -> Result<RuntimeValue, ExecutionError> {
        let source = self.activation_node(activation_id, source_id)?;
        let Some(value) = scope.lookup(&(source_id.to_string(), port)) else {
            return Err(unavailable_output_error(&source, port));
        };
        Ok(value.clone())
    }

    fn store_outputs_cache(
        &self,
        activation_id: u64,
        node: &BoundNode,
        normal_outputs: Option<&[RuntimeValue]>,
        error_value: Option<RuntimeValue>,
    ) -> Result<Vec<Option<RuntimeValue>>, ExecutionError> {
        let mut cache: Vec<Option<RuntimeValue>> = vec![None; node.data_outputs.len()];
        let mut normal_bindings: Vec<DataPinBinding> = node.normal_data_outputs();
        normal_bindings.sort_by_key(|binding| binding.ordinal);
        if let Some(normal_outputs) = normal_outputs {
            if normal_outputs.len() != normal_bindings.len() {
                return Err(ExecutionError::new(format!(
                    "node '{}' ({}) produced {} normal output(s) but has {} normal output pin(s)",
                    node.id,
                    node.name,
                    normal_outputs.len(),
                    normal_bindings.len()
                ))
                .with_node(Some(node.id.clone()), Some(node.name.clone())));
            }
            for (binding, value) in normal_bindings.iter().zip(normal_outputs.iter()) {
                if binding.ordinal >= cache.len() {
                    return Err(ExecutionError::new(format!(
                        "data output pin '{}' on node '{}' has invalid port ordinal {}",
                        binding.pin_id, node.id, binding.ordinal
                    ))
                    .with_node(Some(node.id.clone()), Some(node.name.clone())));
                }
                cache[binding.ordinal] = Some(value.clone());
            }
        }
        if let Some(error_binding) = node.error_output() {
            if error_binding.ordinal >= cache.len() {
                return Err(ExecutionError::new(format!(
                    "error output pin '{}' on node '{}' has invalid port ordinal {}",
                    error_binding.pin_id, node.id, error_binding.ordinal
                ))
                .with_node(Some(node.id.clone()), Some(node.name.clone())));
            }
            cache[error_binding.ordinal] = error_value;
        }
        let _ = activation_id;
        Ok(cache)
    }

    fn commit_outputs(
        &mut self,
        activation_id: u64,
        task_id: u64,
        node: &BoundNode,
        cache: Vec<Option<RuntimeValue>>,
        pure: bool,
        scope: &Scope,
    ) -> Result<(), ExecutionError> {
        if pure {
            let entry = self
                .scope_memos
                .entry(scope.id)
                .or_default()
                .entry((node.id.clone(), self.variable_epoch))
                .or_default();
            *entry = cache;
            return Ok(());
        }
        let mut overlay = BTreeMap::new();
        for (index, value) in cache.into_iter().enumerate() {
            if let Some(value) = value {
                overlay.insert((node.id.clone(), index), value);
            }
        }
        let new_scope = self.write_scope(scope, overlay);
        if let Some(task) = self.tasks.get_mut(&task_id) {
            task.scope = new_scope.clone();
        }
        let activation = self.activation_mut(activation_id)?;
        // Active tasks that are not the current one (e.g. sibling fork
        // branches) keep their isolated scopes. Only the executing task's
        // scope advances; we store the scope in the local task owned by the
        // caller through the return path in step_task.
        let _ = activation;
        // The caller's local Task is updated via `pending_scope` handoff.
        self.last_committed_scope = Some(new_scope);
        Ok(())
    }

    fn record_for_run(
        &mut self,
        run: &mut NodeRun,
        activation_id: u64,
        inputs: &[RuntimeValue],
        outputs: &[RuntimeValue],
        error: Option<String>,
    ) -> Result<ExecutionRecord, ExecutionError> {
        let duration_ms = run.started.elapsed().as_secs_f64() * 1000.0;
        run.recorded = true;
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let sequence = self.trace.next_record_sequence();
        let record = ExecutionRecord {
            sequence,
            node_id: run.node_id.clone(),
            node_name: run.node_name.clone(),
            context: context.clone(),
            duration_ms,
            inputs: inputs.iter().map(runtime_value_to_json).collect(),
            outputs: outputs.iter().map(runtime_value_to_json).collect(),
            error: error.clone(),
        };
        self.activation_mut(activation_id)?.records.push(record.clone());
        let details = details_from(vec![(
            "invocation",
            serde_json::Value::from(run.invocation),
        )]);
        let kind = if error.is_some() {
            "node_failed"
        } else {
            "node_finished"
        };
        self.emit_trace(
            kind,
            &context,
            Some(&run.node_id),
            Some(&run.node_name),
            Some(duration_ms),
            inputs,
            outputs,
            error,
            details,
        );
        Ok(record)
    }

    fn record_plain(
        &mut self,
        activation_id: u64,
        node_id: &str,
        node_name: &str,
        inputs: &[RuntimeValue],
        outputs: &[RuntimeValue],
        error: Option<String>,
    ) -> Result<(), ExecutionError> {
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let invocation = {
            let activation = self.activation_mut(activation_id)?;
            let count = activation
                .node_invocations
                .get(node_id)
                .copied()
                .unwrap_or(0)
                + 1;
            activation.node_invocations.insert(node_id.to_string(), count);
            count
        };
        let details = details_from(vec![(
            "invocation",
            serde_json::Value::from(invocation),
        )]);
        self.emit_trace(
            "node_started",
            &context,
            Some(node_id),
            Some(node_name),
            None,
            &[],
            &[],
            None,
            details.clone(),
        );
        let sequence = self.trace.next_record_sequence();
        let record = ExecutionRecord {
            sequence,
            node_id: node_id.to_string(),
            node_name: node_name.to_string(),
            context: context.clone(),
            duration_ms: 0.0,
            inputs: inputs.iter().map(runtime_value_to_json).collect(),
            outputs: outputs.iter().map(runtime_value_to_json).collect(),
            error: error.clone(),
        };
        self.activation_mut(activation_id)?.records.push(record);
        let kind = if error.is_some() {
            "node_failed"
        } else {
            "node_finished"
        };
        self.emit_trace(
            kind,
            &context,
            Some(node_id),
            Some(node_name),
            Some(0.0),
            inputs,
            outputs,
            error,
            details,
        );
        Ok(())
    }

    fn start_node_run(
        &mut self,
        activation_id: u64,
        node: &BoundNode,
        token_ctx: TokenContext,
        pure: bool,
    ) -> Result<NodeRun, ExecutionError> {
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let invocation = {
            let activation = self.activation_mut(activation_id)?;
            let count = activation
                .node_invocations
                .get(&node.id)
                .copied()
                .unwrap_or(0)
                + 1;
            activation.node_invocations.insert(node.id.clone(), count);
            count
        };
        let details = details_from(vec![(
            "invocation",
            serde_json::Value::from(invocation),
        )]);
        if invocation > 1 {
            self.emit_trace(
                "loop_iteration",
                &context,
                Some(&node.id),
                Some(&node.name),
                None,
                &[],
                &[],
                None,
                details.clone(),
            );
        }
        self.emit_trace(
            "node_started",
            &context,
            Some(&node.id),
            Some(&node.name),
            None,
            &[],
            &[],
            None,
            details,
        );
        let mut input_bindings = node.data_inputs.clone();
        input_bindings.sort_by_key(|binding| binding.ordinal);
        Ok(NodeRun {
            node_id: node.id.clone(),
            node_name: node.name.clone(),
            token_ctx,
            pure,
            input_bindings,
            input_values: vec![None; node.data_inputs.len().max(1)],
            next_input: 0,
            invocation,
            started: Instant::now(),
            recorded: false,
        })
    }

    fn trace_node_failure(
        &mut self,
        run: &mut NodeRun,
        activation_id: u64,
        error: &str,
    ) -> Result<(), ExecutionError> {
        if run.recorded {
            return Ok(());
        }
        run.recorded = true;
        let duration_ms = run.started.elapsed().as_secs_f64() * 1000.0;
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let details = details_from(vec![(
            "invocation",
            serde_json::Value::from(run.invocation),
        )]);
        self.emit_trace(
            "node_failed",
            &context,
            Some(&run.node_id),
            Some(&run.node_name),
            Some(duration_ms),
            &[],
            &[],
            Some(error.to_string()),
            details,
        );
        Ok(())
    }

    fn finish_node_no_record(
        &mut self,
        run: &mut NodeRun,
        activation_id: u64,
        outputs: &[RuntimeValue],
    ) -> Result<(), ExecutionError> {
        if run.recorded {
            return Ok(());
        }
        run.recorded = true;
        let duration_ms = run.started.elapsed().as_secs_f64() * 1000.0;
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let details = details_from(vec![(
            "invocation",
            serde_json::Value::from(run.invocation),
        )]);
        self.emit_trace(
            "node_finished",
            &context,
            Some(&run.node_id),
            Some(&run.node_name),
            Some(duration_ms),
            &[],
            outputs,
            None,
            details,
        );
        Ok(())
    }

    fn emit_tokens(
        &mut self,
        task: &mut Task,
        node_id: &str,
        node_name: &str,
        ports: &[usize],
        ctx: &TokenContext,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let mut tokens = Vec::new();
        for port in ports {
            let wire = self
                .activation_ref(activation_id)?
                .exec_output_wires
                .get(&(node_id.to_string(), *port))
                .cloned();
            if let Some(wire) = wire {
                self.emit_edge_fired(activation_id, node_id, node_name, &wire, ctx)?;
                tokens.push(Frame::Token {
                    node_id: wire.target_node_id.clone(),
                    input_port: wire.target_port,
                    ctx: ctx.clone(),
                });
            }
        }
        for token in tokens.into_iter().rev() {
            task.stack.push(token);
        }
        Ok(())
    }

    fn finish_task_flow(&mut self, task: Task) -> Result<(), ExecutionError> {
        // Natural end of a control-flow strand.
        if let Some(branch_index) = task.branch_index {
            let activation_id = task.activation_id;
            let context = self.activation_ref(activation_id)?.instance_path.clone();
            if let (Some(fork_id), Some(fork_name)) = (
                task.branch_fork_node_id.clone(),
                task.branch_fork_node_name.clone(),
            ) {
                let region_string = task
                    .token_ctx
                    .region_id
                    .map(|rid| format!("{context}:fork:{fork_id}:{rid}"))
                    .unwrap_or_default();
                let details = details_from(vec![
                    ("regionId", serde_json::Value::String(region_string)),
                    ("branchIndex", serde_json::Value::from(branch_index)),
                    (
                        "targetNodeId",
                        task.branch_target_node
                            .clone()
                            .map(serde_json::Value::String)
                            .unwrap_or(serde_json::Value::Null),
                    ),
                    ("error", serde_json::Value::Null),
                ]);
                self.trace.emit(
                    "fork_branch_finished",
                    &context,
                    Some(&fork_id),
                    Some(&fork_name),
                    None,
                    Vec::new(),
                    Vec::new(),
                    None,
                    details,
                );
            }
            if task.branch_joined {
                return Ok(());
            }
            if let Some(region_id) = task.token_ctx.region_id {
                let mut remaining = None;
                if let Some(region) = self
                    .activations
                    .get_mut(&activation_id)
                    .and_then(|activation| activation.regions.get_mut(&region_id))
                {
                    region.branches_remaining = region.branches_remaining.saturating_sub(1);
                    remaining = Some(region.branches_remaining);
                }
                if remaining == Some(0) {
                    return self.finalize_region(activation_id, region_id);
                }
            }
            return Ok(());
        }
        // Root / listener / graph activation flow finished.
        let activation_id = task.activation_id;
        let activation = self.activation_ref(activation_id)?;
        if activation.listener_mode {
            self.complete_activation(
                activation_id,
                ActivationStatus::Returned {
                    names: Vec::new(),
                    values: Vec::new(),
                },
            )?;
            return Ok(());
        }
        if !activation.return_node_ids.is_empty() {
            return self.fail_activation(
                activation_id,
                ExecutionError::new("graph finished without reaching a return node"),
            );
        }
        self.complete_activation(
            activation_id,
            ActivationStatus::Returned {
                names: Vec::new(),
                values: Vec::new(),
            },
        )
    }

    fn fail_activation(
        &mut self,
        activation_id: u64,
        mut error: ExecutionError,
    ) -> Result<(), ExecutionError> {
        if let Some(activation) = self.activations.get_mut(&activation_id) {
            if !matches!(activation.status, ActivationStatus::Active) {
                return Ok(());
            }
            if error.records.is_empty() {
                error.records = activation.records.clone();
            }
            activation.status = ActivationStatus::Failed(error.clone());
        } else {
            return Ok(());
        }
        self.cancel_activation_tree(activation_id);
        self.deliver_activation_outcome(activation_id);
        Ok(())
    }

    fn complete_activation(
        &mut self,
        activation_id: u64,
        status: ActivationStatus,
    ) -> Result<(), ExecutionError> {
        let parent_id = {
            let activation = self.activation_mut(activation_id)?;
            if !matches!(activation.status, ActivationStatus::Active) {
                return Ok(());
            }
            activation.status = status;
            activation.parent_id
        };
        self.exit_signals(activation_id);
        // Cancel remaining task strands in this activation, but keep the
        // activation record available for the parent waiter.
        self.cancel_activation_tasks(activation_id);
        let _ = parent_id;
        self.deliver_activation_outcome(activation_id);
        Ok(())
    }

    fn cancel_activation_tree(&mut self, activation_id: u64) {
        self.exit_signals(activation_id);
        self.cancel_activation_tasks(activation_id);
        let children: Vec<u64> = self
            .activations
            .iter()
            .filter(|(_, activation)| activation.parent_id == Some(activation_id))
            .map(|(id, _)| *id)
            .collect();
        for child in children {
            if let Some(activation) = self.activations.get_mut(&child) {
                if matches!(activation.status, ActivationStatus::Active) {
                    activation.status = ActivationStatus::Cancelled;
                }
            }
            self.cancel_activation_tree(child);
        }
    }

    fn cancel_activation_tasks(&mut self, activation_id: u64) {
        let task_ids: Vec<u64> = self
            .tasks
            .values()
            .filter(|task| task.activation_id == activation_id)
            .map(|task| task.id)
            .collect();
        for task_id in task_ids {
            self.tasks.remove(&task_id);
        }
        self.ready.retain(|task_id| self.tasks.contains_key(task_id));
    }

    fn deliver_activation_outcome(&mut self, activation_id: u64) {
        let waiter_ids: Vec<u64> = self
            .tasks
            .values()
            .filter(|task| matches!(task.waiting, Some(WaitKind::Child(id)) if id == activation_id)
                || matches!(task.waiting, Some(WaitKind::AnyChild)))
            .map(|task| task.id)
            .collect();
        for task_id in waiter_ids {
            if let Some(task) = self.tasks.get_mut(&task_id) {
                let should_wake = match task.waiting {
                    Some(WaitKind::Child(id)) if id == activation_id => true,
                    Some(WaitKind::AnyChild) => true,
                    _ => false,
                };
                if should_wake {
                    task.waiting = None;
                    self.ready.push_back(task_id);
                }
            }
        }
    }

    fn enter_signals(&mut self, activation_id: u64) -> Result<(), ExecutionError> {
        let (local_signals, register, listeners, instance_path) = {
            let activation = self.activation_ref(activation_id)?;
            (
                activation.graph.local_signals.clone(),
                activation.register_signals,
                activation.graph.nodes.clone(),
                activation.instance_path.clone(),
            )
        };
        for signal in &local_signals {
            let key = signal.key();
            self.signals.entry(key).or_default();
        }
        if !register {
            return Ok(());
        }
        for node in listeners {
            if node.is_listener() && node.signal_key.is_some() && !node.signal_unresolved {
                let key = node.signal_key.clone().unwrap();
                let Some(channel) = self.signals.get_mut(&key) else {
                    continue;
                };
                let slot = format!("{instance_path}\u{0}{}", node.id);
                let already = channel
                    .listeners
                    .iter()
                    .any(|target| target.owner_activation_id == activation_id && target.listener_id == node.id);
                if !already {
                    channel.listeners.push(ListenerTarget {
                        owner_activation_id: activation_id,
                        listener_id: node.id.clone(),
                        instance_path: instance_path.clone(),
                    });
                    self.activation_mut(activation_id)?
                        .registrations
                        .push((key, slot));
                }
            }
        }
        Ok(())
    }

    fn exit_signals(&mut self, activation_id: u64) {
        let registrations = match self.activations.get_mut(&activation_id) {
            Some(activation) => std::mem::take(&mut activation.registrations),
            None => return,
        };
        for (key, _slot) in registrations {
            if let Some(channel) = self.signals.get_mut(&key) {
                channel.listeners.retain(|target| {
                    !(target.owner_activation_id == activation_id)
                });
            }
        }
    }

    fn signal_channel_snapshot(&self, key: &str) -> Vec<ListenerTarget> {
        self.signals
            .get(key)
            .map(|channel| channel.listeners.clone())
            .unwrap_or_default()
    }

    fn wake_invocations(&mut self) {
        // Kept for symmetry; invocation completions wake their task directly.
    }

    fn wake_jobs(&mut self, job_id: u64) {
        let waiter_ids: Vec<u64> = self
            .tasks
            .values()
            .filter(|task| matches!(task.waiting, Some(WaitKind::Job(id)) if id == job_id))
            .map(|task| task.id)
            .collect();
        for task_id in waiter_ids {
            if let Some(task) = self.tasks.get_mut(&task_id) {
                if matches!(task.waiting, Some(WaitKind::Job(id)) if id == job_id) {
                    task.waiting = None;
                    self.ready.push_back(task_id);
                }
            }
        }
    }

    fn wake_queue(&mut self, queue_ref: &QueueRef) {
        let waiter_ids: Vec<u64> = self
            .tasks
            .values()
            .filter(|task| {
                matches!(
                    &task.waiting,
                    Some(WaitKind::QueueWait(target)) | Some(WaitKind::QueueAdd(target))
                        if *target == *queue_ref
                )
            })
            .map(|task| task.id)
            .collect();
        for task_id in waiter_ids {
            if let Some(task) = self.tasks.get_mut(&task_id) {
                let matches = match &task.waiting {
                    Some(WaitKind::QueueWait(target)) | Some(WaitKind::QueueAdd(target)) => {
                        *target == *queue_ref
                    }
                    _ => false,
                };
                if matches {
                    task.waiting = None;
                    self.ready.push_back(task_id);
                }
            }
        }
    }

    fn wake_all_ready_waiters(&mut self) {
        let mut wake_jobs = Vec::new();
        let mut wake_queues: Vec<(u64, WaitKind)> = Vec::new();
        for task in self.tasks.values() {
            match &task.waiting {
                Some(WaitKind::Job(id)) => {
                    if self.jobs.get(id).map(|job| job.done).unwrap_or(false) {
                        wake_jobs.push(task.id);
                    }
                }
                Some(WaitKind::QueueWait(queue_ref)) | Some(WaitKind::QueueAdd(queue_ref)) => {
                    let ready = self
                        .activations
                        .get(&queue_ref.activation_id)
                        .and_then(|activation| activation.variables.get(&queue_ref.name))
                        .map(|variable| match variable {
                            Variable::Queue(queue) => match &task.waiting {
                                Some(WaitKind::QueueWait(_)) => {
                                    !queue.items.is_empty() || queue.closed
                                }
                                Some(WaitKind::QueueAdd(_)) => {
                                    queue.closed
                                        || (queue.items.len() < queue.capacity
                                            && queue.on_full != "wait")
                                        || (queue.items.len() < queue.capacity)
                                }
                                _ => false,
                            },
                            _ => false,
                        })
                        .unwrap_or(false);
                    if ready {
                        wake_queues.push((task.id, task.waiting.clone().unwrap()));
                    }
                }
                _ => {}
            }
        }
        for task_id in wake_jobs {
            if let Some(task) = self.tasks.get_mut(&task_id) {
                task.waiting = None;
            }
            self.ready.push_back(task_id);
        }
        for (task_id, wait) in wake_queues {
            if let Some(task) = self.tasks.get_mut(&task_id) {
                if task.waiting.as_ref().map(|w| same_wait(w, &wait)).unwrap_or(false) {
                    task.waiting = None;
                }
            }
            self.ready.push_back(task_id);
        }
    }

    fn queue_snapshot(
        &self,
        queue_ref: &QueueRef,
    ) -> Result<(String, usize, u64, bool, usize, String), ExecutionError> {
        let activation = self.activation_ref(queue_ref.activation_id)?;
        let Some(variable) = activation.variables.get(&queue_ref.name) else {
            return Err(ExecutionError::new(format!(
                "graph variable '{}' is not available",
                queue_ref.name
            )));
        };
        match variable {
            Variable::Queue(queue) => Ok((
                queue.state().to_string(),
                queue.items.len(),
                queue.revision,
                queue.closed,
                queue.capacity,
                queue.on_full.clone(),
            )),
            _ => Err(ExecutionError::new(format!(
                "graph variable '{}' is not a queue",
                queue_ref.name
            ))),
        }
    }

    fn queue_details(
        &self,
        queue_ref: &QueueRef,
        action: &str,
        error: Option<&str>,
    ) -> Result<serde_json::Map<String, serde_json::Value>, ExecutionError> {
        let (state, length, revision, closed, capacity, on_full) = self.queue_snapshot(queue_ref)?;
        Ok(details_from(vec![
            (
                "queueName",
                serde_json::Value::String(queue_ref.name.clone()),
            ),
            ("action", serde_json::Value::String(action.to_string())),
            ("state", serde_json::Value::String(state)),
            ("length", serde_json::Value::from(length)),
            ("revision", serde_json::Value::from(revision)),
            ("capacity", serde_json::Value::from(capacity)),
            ("onFull", serde_json::Value::String(on_full)),
            ("closed", serde_json::Value::Bool(closed)),
            (
                "error",
                error
                    .map(|text| serde_json::Value::String(text.to_string()))
                    .unwrap_or(serde_json::Value::Null),
            ),
        ]))
    }

    fn resolve_value_for_named_input(
        &mut self,
        task: &Task,
        run: &mut NodeRun,
        name: &str,
    ) -> Result<Resolution, ExecutionError> {
        let node = self.activation_node(task.activation_id, &run.node_id)?;
        let Some(binding) = node.data_inputs.iter().find(|binding| binding.name == name).cloned()
        else {
            return Err(ExecutionError::new(format!(
                "node '{}' ({}) is missing required input '{}'",
                node.id, node.name, name
            ))
            .with_node(Some(node.id), Some(node.name)));
        };
        let value = run
            .input_values
            .get(binding.ordinal)
            .and_then(|value| value.clone());
        if let Some(value) = value {
            return Ok(Resolution::Ready(value));
        }
        self.resolve_input_step(task.activation_id, &task.scope, &node, &binding)
    }

    fn read_var_value(&self, activation_id: u64, name: &str) -> Result<RuntimeValue, ExecutionError> {
        let activation = self.activation_ref(activation_id)?;
        let Some(variable) = activation.variables.get(name) else {
            return Err(ExecutionError::new(format!(
                "graph variable '{}' is not available",
                name
            )));
        };
        match variable {
            Variable::Value { value, .. } => Ok(RuntimeValue::Canonical(value.clone())),
            Variable::Queue(_) => Ok(RuntimeValue::Queue(QueueRef {
                activation_id,
                name: name.to_string(),
            })),
        }
    }

    fn set_var_value(
        &mut self,
        activation_id: u64,
        task_id: u64,
        region_id: Option<u64>,
        branch_index: Option<usize>,
        name: &str,
        value: RuntimeValue,
    ) -> Result<RuntimeValue, ExecutionError> {
        let canonical = match value {
            RuntimeValue::Canonical(value) => value,
            other => {
                return Err(ExecutionError::new(format!(
                    "expected a canonical value for variable '{name}', got {}",
                    other.describe()
                )));
            }
        };
        let activation = self.activation_mut(activation_id)?;
        let Some(variable) = activation.variables.get_mut(name) else {
            return Err(ExecutionError::new(format!(
                "graph variable '{}' is not available",
                name
            )));
        };
        match variable {
            Variable::Value { type_name, value } => {
                let spec = parse_type(if type_name.trim().is_empty() {
                    "any"
                } else {
                    type_name.trim()
                })
                .map_err(|exc| ExecutionError::new(exc.message))?;
                let coerced = coerce_canonical_value(&canonical, &spec, "value")
                    .map_err(|exc| ExecutionError::new(format!("{exc}")))?;
                *value = coerced.clone();
                self.variable_epoch += 1;
                // Track cross-branch writes for variable_conflict warnings.
                if let Some(region_id) = region_id {
                    let instance_path = self
                        .activations
                        .get(&activation_id)
                        .map(|activation| activation.instance_path.clone())
                        .unwrap_or_default();
                    let region_info = self
                        .activations
                        .get_mut(&activation_id)
                        .and_then(|activation| activation.regions.get_mut(&region_id))
                        .map(|region| {
                            let writers = region
                                .variable_writers
                                .entry(name.to_string())
                                .or_default();
                            writers.insert(branch_index.unwrap_or(0));
                            let count = writers.len();
                            let branches: Vec<usize> = writers.iter().copied().collect();
                            let should_warn = count > 1
                                && !region.warned_variables.contains(name);
                            if should_warn {
                                region.warned_variables.insert(name.to_string());
                            }
                            (
                                region.id,
                                region.fork_node_id.clone(),
                                should_warn,
                                branches,
                            )
                        });
                    let _ = task_id;
                    if let Some((region_number, fork_id, should_warn, branches)) = region_info {
                        if should_warn {
                            let region_string =
                                format!("{instance_path}:fork:{fork_id}:{region_number}");
                            let branch_string = branches
                                .iter()
                                .map(|index| format!("branch {index}"))
                                .collect::<Vec<_>>()
                                .join(", ");
                            let message = format!(
                                "graph variable '{name}' was written by multiple fork branches ({branch_string}) in region '{region_string}'"
                            );
                            let details = details_from(vec![
                                (
                                    "warning",
                                    serde_json::Value::String("variable_conflict".to_string()),
                                ),
                                (
                                    "variableName",
                                    serde_json::Value::String(name.to_string()),
                                ),
                                (
                                    "regionId",
                                    serde_json::Value::String(region_string.clone()),
                                ),
                                (
                                    "branches",
                                    serde_json::Value::Array(
                                        branches
                                            .iter()
                                            .map(|index| serde_json::Value::from(*index))
                                            .collect(),
                                    ),
                                ),
                                ("message", serde_json::Value::String(message.clone())),
                            ]);
                            let warning = RuntimeWarning {
                                code: "variable_conflict".to_string(),
                                message: message.clone(),
                                details: details.clone(),
                            };
                            self.warnings.push(warning);
                            self.emit_trace(
                                "warning",
                                &instance_path,
                                None,
                                None,
                                None,
                                &[],
                                &[],
                                None,
                                details,
                            );
                        }
                    }
                }
                Ok(RuntimeValue::Canonical(coerced))
            }
            Variable::Queue(_) => Err(ExecutionError::new(format!(
                "var_set cannot set queue variable '{name}'; use queue nodes instead"
            ))),
        }
    }

    fn submit_invocation(
        &mut self,
        spec: NodeSpec,
        inputs: Vec<RuntimeValue>,
        task_id: u64,
        activation_id: u64,
        node_id: &str,
        node_name: &str,
        deadline: Option<Instant>,
    ) -> Result<u64, ExecutionError> {
        let canonical_inputs: Vec<CanonicalValue> = inputs
            .iter()
            .map(|value| match value {
                RuntimeValue::Canonical(value) => Ok(value.clone()),
                other => Err(ExecutionError::new(format!(
                    "node '{}' ({}) cannot receive resource value {}",
                    node_id,
                    node_name,
                    other.describe()
                ))
                .with_node(Some(node_id.to_string()), Some(node_name.to_string()))),
            })
            .collect::<Result<_, _>>()?;
        let invocation_id = self.next_invocation_id();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let options = InvocationOptions::default()
            .with_timeout_ms(
                deadline
                    .map(|deadline| {
                        deadline
                            .saturating_duration_since(Instant::now())
                            .as_millis()
                            .min(u64::MAX as u128) as u64
                    })
                    .unwrap_or(0),
            );
        let mut options = options;
        options.deadline = deadline;
        options.cancel = Some(cancel_flag.clone());
        self.invocations.insert(
            invocation_id,
            InFlightInvocation {
                task_id,
                activation_id,
                node_id: node_id.to_string(),
                node_name: node_name.to_string(),
                cancel: cancel_flag.clone(),
            },
        );
        let pool = self.shared_pool.clone();
        let sender = self.invocation_tx.clone();
        std::thread::spawn(move || {
            let result = prepare_invocation(&spec, &canonical_inputs, &options)
                .and_then(|prepared| prepared.execute_shared(&pool, cancel_flag));
            let _ = sender.send(InvocationCompletion {
                invocation_id,
                result,
            });
        });
        Ok(invocation_id)
    }

    fn dispatch_child(
        &mut self,
        parent_activation: u64,
        parent_task_id: u64,
        child_graph: Arc<BoundGraph>,
        child_instance_path: String,
        entrypoint: String,
        inputs: Vec<RuntimeValue>,
    ) -> Result<u64, ExecutionError> {
        let _ = parent_task_id;
        let child_id = self.create_activation(ActivationSeed {
            graph: child_graph,
            parent_id: Some(parent_activation),
            instance_path: child_instance_path,
            entrypoint,
            register_signals: true,
            listener_mode: false,
            inputs,
            listener: None,
        })?;
        Ok(child_id)
    }

    fn handle_invocation_completion(&mut self, completion: InvocationCompletion) {
        let Some(info) = self.invocations.remove(&completion.invocation_id) else {
            return;
        };
        self.invocation_results
            .insert(completion.invocation_id, completion.result);
        if let Some(task) = self.tasks.get_mut(&info.task_id) {
            if matches!(
                task.waiting,
                Some(WaitKind::Invocation(id)) if id == completion.invocation_id
            ) {
                task.waiting = None;
                self.ready.push_back(info.task_id);
            }
        }
    }

    fn fail_global(
        &mut self,
        error: ExecutionError,
        cancel_workers: bool,
    ) -> Result<(), ExecutionError> {
        if cancel_workers {
            for info in self.invocations.values() {
                info.cancel.store(true, Ordering::SeqCst);
            }
        }
        if let Some(root) = self.activations.get(&self.root_activation) {
            if !matches!(root.status, ActivationStatus::Active) {
                return Ok(());
            }
        }
        let root = self.root_activation;
        if self.activations.contains_key(&root) {
            self.fail_activation(root, error)
        } else {
            Err(error)
        }
    }

    fn root_is_terminal(&self) -> bool {
        self.activations
            .get(&self.root_activation)
            .map(|activation| !matches!(activation.status, ActivationStatus::Active))
            .unwrap_or(false)
    }

    fn drain_invocations(&mut self, deadline: Option<Instant>) {
        while !self.invocations.is_empty() {
            let wait = if let Some(deadline) = deadline {
                let remaining = deadline.saturating_duration_since(Instant::now());
                remaining
            } else {
                Duration::from_millis(50)
            };
            if wait.is_zero() {
                // Deadline passed: hard-kill everything and wait briefly.
                for info in self.invocations.values() {
                    info.cancel.store(true, Ordering::SeqCst);
                }
                match self.invocation_rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(completion) => {
                        if self.invocations.remove(&completion.invocation_id).is_some() {
                            // discard result
                        }
                    }
                    Err(_) => continue,
                }
                continue;
            }
            match self.invocation_rx.recv_timeout(wait.min(Duration::from_millis(100))) {
                Ok(completion) => {
                    self.invocations.remove(&completion.invocation_id);
                }
                Err(RecvTimeoutError::Timeout) => {
                    if let Some(deadline) = deadline {
                        if Instant::now() >= deadline {
                            for info in self.invocations.values() {
                                info.cancel.store(true, Ordering::SeqCst);
                            }
                        }
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    fn deliver_child_and_continue(&mut self, task: &mut Task) -> bool {
        // Returns true if the task was suspended/reinserted.
        if self.tasks.insert(task.id, clone_task_placeholder(task)).is_some() {
            // placeholder never used
        }
        false
    }

    fn suspend_task(&mut self, task: Task, wait: WaitKind) {
        let mut task = task;
        task.waiting = Some(wait);
        self.tasks.insert(task.id, task);
    }

    fn execute(mut self) -> Result<RunResult, ExecutionError> {
        let graph = self
            .root_graph
            .take()
            .ok_or_else(|| ExecutionError::new("internal error: missing root graph"))?;
        let inputs = self
            .root_inputs
            .take()
            .unwrap_or_default()
            .into_iter()
            .map(RuntimeValue::Canonical)
            .collect();
        let trace_context = "root".to_string();
        self.emit_trace_no_values("run_started", &trace_context, None, None, Default::default());
        let root_id = self.create_activation(ActivationSeed {
            graph,
            parent_id: None,
            instance_path: "root".to_string(),
            entrypoint: "start".to_string(),
            register_signals: true,
            listener_mode: false,
            inputs,
            listener: None,
        });
        let root_id = match root_id {
            Ok(id) => id,
            Err(error) => {
                self.emit_trace(
                    "run_failed",
                    &trace_context,
                    None,
                    None,
                    Some(self.trace.elapsed_ms()),
                    &[],
                    &[],
                    Some(error.message.clone()),
                    Default::default(),
                );
                return Err(error);
            }
        };
        self.root_activation = root_id;
        let result = self.run_loop();
        match &result {
            Ok(run_result) => {
                self.trace.emit(
                    "run_finished",
                    &trace_context,
                    None,
                    None,
                    Some(self.trace.elapsed_ms()),
                    Vec::new(),
                    run_result.outputs.clone(),
                    None,
                    Default::default(),
                );
                let mut run_result = run_result.clone();
                run_result.warnings = self.warnings.clone();
                Ok(run_result)
            }
            Err(error) => {
                self.emit_trace(
                    "run_failed",
                    &trace_context,
                    None,
                    None,
                    Some(self.trace.elapsed_ms()),
                    &[],
                    &[],
                    Some(error.message.clone()),
                    Default::default(),
                );
                let mut error = error.clone();
                error.warnings = self.warnings.clone();
                Err(error)
            }
        }
    }

    fn run_loop(&mut self) -> Result<RunResult, ExecutionError> {
        loop {
            if let Err(error) = self.check_active() {
                let deadline_hit = error.message.contains("timed out") || error.message.contains("cancelled");
                self.fail_global(error.clone(), deadline_hit)?;
            }
            if self.root_is_terminal() {
                if self.invocations.is_empty() {
                    return self.root_result();
                }
                // Settle in-flight calls, discarding results.
                match self.invocation_rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(completion) => {
                        self.invocations.remove(&completion.invocation_id);
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        if let Some(deadline) = self.deadline {
                            if Instant::now() >= deadline {
                                for info in self.invocations.values() {
                                    info.cancel.store(true, Ordering::SeqCst);
                                }
                            }
                        }
                        if self
                            .external_cancel
                            .as_ref()
                            .map(|flag| flag.load(Ordering::SeqCst))
                            .unwrap_or(false)
                        {
                            for info in self.invocations.values() {
                                info.cancel.store(true, Ordering::SeqCst);
                            }
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(ExecutionError::new(
                            "worker completion channel disconnected",
                        ));
                    }
                }
                continue;
            }
            let mut made_progress = false;
            while let Some(task_id) = self.ready.pop_front() {
                if self.root_is_terminal() {
                    break;
                }
                if let Err(error) = self.check_active() {
                    self.fail_global(error, true)?;
                    break;
                }
                let Some(mut task) = self.tasks.remove(&task_id) else {
                    continue;
                };
                if task.waiting.is_some() {
                    self.tasks.insert(task_id, task);
                    continue;
                }
                if !self.activation_is_active(task.activation_id) {
                    continue;
                }
                made_progress = true;
                self.step_task(&mut task);
                if self.root_is_terminal() {
                    break;
                }
            }
            if self.root_is_terminal() {
                continue;
            }
            if !self.ready.is_empty() {
                continue;
            }
            self.wake_all_ready_waiters();
            if !self.ready.is_empty() {
                continue;
            }
            if !self.invocations.is_empty() {
                let wait = match self.deadline {
                    Some(deadline) => deadline
                        .saturating_duration_since(Instant::now())
                        .max(Duration::from_millis(1)),
                    None => Duration::from_millis(50),
                };
                match self.invocation_rx.recv_timeout(wait.min(Duration::from_millis(50))) {
                    Ok(completion) => self.handle_invocation_completion(completion),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(ExecutionError::new(
                            "worker completion channel disconnected",
                        ));
                    }
                }
                if let Err(error) = self.check_active() {
                    self.fail_global(error, true)?;
                }
                continue;
            }
            // No runnable tasks and no in-flight invocations. First drain any
            // already-sent completion events.
            let mut handled_event = false;
            while let Ok(completion) = self.invocation_rx.try_recv() {
                self.handle_invocation_completion(completion);
                handled_event = true;
            }
            if handled_event {
                continue;
            }
            self.wake_all_ready_waiters();
            if !self.ready.is_empty() {
                continue;
            }
            // Check whether any active activation still has live tasks.
            let has_waiting = self
                .tasks
                .values()
                .any(|task| self.activation_is_active(task.activation_id));
            if has_waiting {
                return Err(self.deadlock_error());
            }
            // Finalize root if it somehow has no tasks left.
            if self.activation_is_active(self.root_activation) {
                self.finish_root_idle()?;
                continue;
            }
            if !made_progress {
                return Err(self.deadlock_error());
            }
        }
    }

    fn deadlock_error(&self) -> ExecutionError {
        let mut parts = Vec::new();
        for task in self.tasks.values() {
            if !self.activation_is_active(task.activation_id) {
                continue;
            }
            let reason = match &task.waiting {
                Some(WaitKind::Invocation(id)) => format!("invocation {id}"),
                Some(WaitKind::Child(id)) => format!("child activation {id}"),
                Some(WaitKind::AnyChild) => "listener activation".to_string(),
                Some(WaitKind::Region(id)) => format!("fork region {id}"),
                Some(WaitKind::Job(id)) => format!("job {id}"),
                Some(WaitKind::QueueWait(queue)) => format!("queue '{}'", queue.name),
                Some(WaitKind::QueueAdd(queue)) => format!("queue_add '{}'", queue.name),
                Some(WaitKind::Emit) => "signal listeners".to_string(),
                None => "runnable".to_string(),
            };
            parts.push(format!(
                "task {} in '{}' waiting on {reason}",
                task.id, task.instance_path
            ));
        }
        parts.sort();
        ExecutionError::new(format!(
            "graph execution deadlocked; suspended tasks: {}",
            parts.join("; ")
        ))
    }

    fn finish_root_idle(&mut self) -> Result<(), ExecutionError> {
        let root = self.root_activation;
        let activation = self.activation_ref(root)?;
        if activation.listener_mode || activation.return_node_ids.is_empty() {
            self.complete_activation(
                root,
                ActivationStatus::Returned {
                    names: Vec::new(),
                    values: Vec::new(),
                },
            )
        } else {
            self.fail_activation(
                root,
                ExecutionError::new("graph finished without reaching a return node"),
            )
        }
    }

    fn root_result(&mut self) -> Result<RunResult, ExecutionError> {
        let activation = self.activation_ref(self.root_activation)?;
        match &activation.status {
            ActivationStatus::Returned { names, values } => Ok(RunResult {
                output_names: names.clone(),
                outputs: values.iter().map(runtime_value_to_json).collect(),
                records: activation.records.clone(),
                warnings: self.warnings.clone(),
            }),
            ActivationStatus::Failed(error) => Err(error.clone()),
            ActivationStatus::Cancelled => Err(ExecutionError::new("graph execution cancelled")),
            ActivationStatus::Active => Err(ExecutionError::new("graph execution still active")),
        }
    }

    fn finalize_region(
        &mut self,
        activation_id: u64,
        region_id: u64,
    ) -> Result<(), ExecutionError> {
        let Some(region) = self
            .activations
            .get_mut(&activation_id)
            .and_then(|activation| activation.regions.remove(&region_id))
        else {
            return Ok(());
        };
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let region_string = region.region_string(&context);
        let Some(join_id) = region.arrivals.keys().next().cloned() else {
            return self.fail_activation(
                activation_id,
                ExecutionError::new(format!(
                    "fork node '{}' ({}) has parallel branches that did not all reach a matching join",
                    region.fork_node_id, region.fork_node_name
                ))
                .with_node(
                    Some(region.fork_node_id.clone()),
                    Some(region.fork_node_name.clone()),
                ),
            );
        };
        let _ = join_id;
        // Validate join port completeness before merging.
        let mut merges: Vec<(String, Vec<(String, usize, usize, Scope)>)> = Vec::new();
        for (join_id, ports) in &region.arrivals {
            let join_node = match self.activation_node(activation_id, join_id) {
                Ok(node) => node,
                Err(_) => {
                    return self.fail_activation(
                        activation_id,
                        ExecutionError::new(format!(
                            "fork node '{}' reached non-join node '{}'",
                            region.fork_node_id, join_id
                        )),
                    )
                }
            };
            if !join_node.is_join() {
                return self.fail_activation(
                    activation_id,
                    ExecutionError::new(format!(
                        "fork node '{}' reached non-join node '{}'",
                        region.fork_node_id, join_id
                    )),
                );
            }
            let expected = join_node.exec_inputs.len();
            if ports.len() != expected {
                return self.fail_activation(
                    activation_id,
                    ExecutionError::new(format!(
                        "join node '{}' ({}) received {} of {} branch tokens and could not continue",
                        join_id,
                        join_node.name,
                        ports.len(),
                        expected
                    ))
                    .with_node(Some(join_id.clone()), Some(join_node.name.clone())),
                );
            }
            for arrival in ports.values() {
                merges.push((
                    format!("{}:{}", join_id, arrival.branch_index),
                    vec![(
                        join_id.clone(),
                        arrival.branch_index,
                        region.expected_branches,
                        arrival.scope.clone(),
                    )],
                ));
            }
        }
        // Merge branch write sets relative to the pre-fork scope.
        let mut merged: BTreeMap<ScopeKey, (RuntimeValue, usize)> = BTreeMap::new();
        for (_, entries) in &merges {
            for (_, branch_index, _, scope) in entries {
                let delta = scope.delta_since(region.base_scope.id);
                for (key, value) in delta {
                    if let Some((existing, existing_branch)) = merged.get(&key) {
                        if *existing != value {
                            return self.fail_activation(
                                activation_id,
                                ExecutionError::new(format!(
                                    "join scope conflict on key '{}:{}' between branch {} and branch {}",
                                    key.0, key.1, existing_branch, branch_index
                                ))
                                .with_node(
                                    Some(region.fork_node_id.clone()),
                                    Some(region.fork_node_name.clone()),
                                ),
                            );
                        }
                    } else {
                        merged.insert(key, (value, *branch_index));
                    }
                }
            }
        }
        let overlay: BTreeMap<ScopeKey, RuntimeValue> = merged
            .into_iter()
            .map(|(key, (value, _))| (key, value))
            .collect();
        let merged_scope = self.write_scope(&region.base_scope, overlay);

        // Record and emit continuations for each complete join in deterministic
        // key order.
        let join_ids: Vec<String> = region.arrivals.keys().cloned().collect();
        let mut parent_frames = Vec::new();
        for join_id in &join_ids {
            let join_node = self.activation_node(activation_id, join_id)?;
            let expected = join_node.exec_inputs.len();
            let received = region
                .arrivals
                .get(join_id)
                .map(|ports| ports.len())
                .unwrap_or(0);
            self.record_plain(
                activation_id,
                &join_node.id,
                &join_node.name,
                &[],
                &[],
                None,
            )?;
            let details = details_from(vec![
                (
                    "regionId",
                    serde_json::Value::String(region_string.clone()),
                ),
                ("expectedInputs", serde_json::Value::from(expected)),
                ("receivedInputs", serde_json::Value::from(received)),
            ]);
            self.trace.emit(
                "join_completed",
                &context,
                Some(&join_node.id),
                Some(&join_node.name),
                None,
                Vec::new(),
                Vec::new(),
                None,
                details,
            );
            let join_ctx = TokenContext {
                region_id: Some(region.id),
            };
            let mut wires = self.ordered_exec_wires(activation_id, &join_node.id, false)?;
            wires.reverse();
            for (_port, wire) in wires {
                self.emit_edge_fired(
                    activation_id,
                    &join_node.id,
                    &join_node.name,
                    &wire,
                    &join_ctx,
                )?;
                parent_frames.push(Frame::Token {
                    node_id: wire.target_node_id.clone(),
                    input_port: wire.target_port,
                    ctx: region.parent_context.clone(),
                });
            }
        }
        let details = details_from(vec![
            (
                "regionId",
                serde_json::Value::String(region_string.clone()),
            ),
            (
                "branches",
                serde_json::Value::from(region.expected_branches),
            ),
            ("joins", serde_json::Value::from(join_ids.len())),
        ]);
        self.trace.emit(
            "fork_finished",
            &context,
            Some(&region.fork_node_id),
            Some(&region.fork_node_name),
            None,
            Vec::new(),
            Vec::new(),
            None,
            details,
        );
        // Wake parent task with merged scope and join continuations.
        let parent_task_id = region.parent_task_id;
        if let Some(mut parent_task) = self.tasks.remove(&parent_task_id) {
            parent_task.scope = merged_scope;
            parent_task.waiting = None;
            for frame in parent_frames.into_iter().rev() {
                parent_task.stack.push(frame);
            }
            let id = parent_task.id;
            self.tasks.insert(id, parent_task);
            self.ready.push_back(id);
        }
        Ok(())
    }

    fn step_task(&mut self, task: &mut Task) {
        loop {
            let Some(frame) = task.stack.pop() else {
                let task_owned = self.tasks.remove(&task.id).unwrap_or_else(|| Task {
                    id: task.id,
                    activation_id: task.activation_id,
                    instance_path: task.instance_path.clone(),
                    scope: task.scope.clone(),
                    token_ctx: task.token_ctx.clone(),
                    branch_index: task.branch_index,
                    stack: Vec::new(),
                    pure_stack: task.pure_stack.clone(),
                    waiting: None,
                    done: true,
                    branch_joined: false,
                    branch_fork_node_id: None,
                    branch_fork_node_name: None,
                    branch_target_node: None,
                });
                let _ = task_owned;
                let owned = std::mem::replace(
                    task,
                    Task {
                        id: 0,
                        activation_id: 0,
                        instance_path: String::new(),
                        scope: Arc::new(ScopeNode {
                            id: 0,
                            parent: None,
                            overlay: BTreeMap::new(),
                        }),
                        token_ctx: TokenContext { region_id: None },
                        branch_index: None,
                        stack: Vec::new(),
                        pure_stack: Vec::new(),
                        waiting: Some(WaitKind::Emit),
                        done: true,
                        branch_joined: false,
                        branch_fork_node_id: None,
                        branch_fork_node_name: None,
                        branch_target_node: None,
                    },
                );
                if let Err(error) = self.finish_task_flow(owned) {
                    let _ = self.fail_global(error, false);
                }
                return;
            };
            if let Err(error) = self.handle_frame(task, frame) {
                if !self.root_is_terminal() {
                    let activation_id = task.activation_id;
                    let _ = self.fail_activation(activation_id, error);
                }
                return;
            }
            if task.done || !self.activation_is_active(task.activation_id) {
                return;
            }
            if task.waiting.is_some() {
                let id = task.id;
                let waiting_task = std::mem::replace(
                    task,
                    Task {
                        id: 0,
                        activation_id: 0,
                        instance_path: String::new(),
                        scope: Arc::new(ScopeNode {
                            id: 0,
                            parent: None,
                            overlay: BTreeMap::new(),
                        }),
                        token_ctx: TokenContext { region_id: None },
                        branch_index: None,
                        stack: Vec::new(),
                        pure_stack: Vec::new(),
                        waiting: Some(WaitKind::Emit),
                        done: true,
                        branch_joined: false,
                        branch_fork_node_id: None,
                        branch_fork_node_name: None,
                        branch_target_node: None,
                    },
                );
                self.tasks.insert(id, waiting_task);
                return;
            }
            if task.stack.is_empty() {
                // Loop to finish flow cleanly.
                continue;
            }
        }
    }

    fn handle_frame(&mut self, task: &mut Task, frame: Frame) -> Result<(), ExecutionError> {
        match frame {
            Frame::Token {
                node_id,
                input_port,
                ctx,
            } => self.handle_token(task, node_id, input_port, ctx),
            Frame::NodeInputs { mut run } => self.handle_node_inputs(task, &mut run),
            Frame::GraphWait {
                run,
                child_id,
                inputs,
                kind,
            } => self.handle_graph_wait(task, run, child_id, inputs, kind),
            Frame::ScriptWait {
                run,
                invocation_id,
                inputs,
                kind,
            } => self.handle_script_wait(task, run, invocation_id, inputs, kind),
            Frame::CallableSnapshot {
                run,
                callable,
                target_node,
                input_bindings,
                input_values,
                next_input,
                inputs,
            } => self.handle_callable_snapshot(
                task,
                run,
                callable,
                target_node,
                input_bindings,
                input_values,
                next_input,
                inputs,
            ),
            Frame::QueueWait { run, queue_ref } => self.handle_queue_wait(task, run, queue_ref),
            Frame::QueueAddWait {
                run,
                queue_ref,
                queued_id,
                job_id,
                suspended,
            } => self.handle_queue_add_wait(task, run, queue_ref, queued_id, job_id, suspended),
            Frame::AwaitWait {
                run,
                job_id,
                suspended,
            } => self.handle_await_wait(task, run, job_id, suspended),
            Frame::EmitWait {
                run,
                ctx,
                mode,
                snapshots,
                targets,
                next_index,
                pending,
                outcomes,
                suspended,
            } => self.handle_emit_wait(
                task, run, ctx, mode, snapshots, targets, next_index, pending, outcomes, suspended,
            ),
            Frame::SequenceNext {
                node_id,
                ctx,
                wires,
                next_index,
            } => self.handle_sequence_next(task, node_id, ctx, wires, next_index),
        }
    }

    fn handle_token(
        &mut self,
        task: &mut Task,
        node_id: String,
        input_port: usize,
        ctx: TokenContext,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let node = self.activation_node(activation_id, &node_id)?;
        if node.is_join() {
            let Some(region_id) = ctx.region_id else {
                return Err(ExecutionError::new(format!(
                    "join node '{}' ({}) was triggered outside a fork",
                    node.id, node.name
                ))
                .with_node(Some(node.id), Some(node.name)));
            };
            let branch_index = task.branch_index.unwrap_or(0);
            let arrival_scope = task.scope.clone();
            let context = self.activation_ref(activation_id)?.instance_path.clone();
            let region_info = {
                let activation = self.activation_mut(activation_id)?;
                let Some(region) = activation.regions.get_mut(&region_id) else {
                    return Err(ExecutionError::new(format!(
                        "join node '{}' ({}) was triggered outside a fork",
                        node.id, node.name
                    ))
                    .with_node(Some(node.id.clone()), Some(node.name.clone())));
                };
                let ports = region.arrivals.entry(node.id.clone()).or_default();
                if ports.contains_key(&input_port) {
                    return Err(ExecutionError::new(format!(
                        "join node '{}' received more than one token on exec input port {}",
                        node.id, input_port
                    )));
                }
                ports.insert(
                    input_port,
                    RegionArrival {
                        branch_index,
                        scope: arrival_scope,
                    },
                );
                region.branches_remaining = region.branches_remaining.saturating_sub(1);
                let remaining = region.branches_remaining;
                (region.id, region.region_string(&context), remaining)
            };
            let details = details_from(vec![
                (
                    "regionId",
                    serde_json::Value::String(region_info.1.clone()),
                ),
                ("inputPort", serde_json::Value::from(input_port)),
            ]);
            self.trace.emit(
                "join_arrived",
                &context,
                Some(&node.id),
                Some(&node.name),
                None,
                Vec::new(),
                Vec::new(),
                None,
                details,
            );
            task.branch_joined = true;
            // This branch strand ends at the join.
            if region_info.2 == 0 {
                return self.finalize_region(activation_id, region_id);
            }
            return Ok(());
        }
        self.step_active()?;
        let run = self.start_node_run(activation_id, &node, ctx, false)?;
        task.stack.push(Frame::NodeInputs { run });
        Ok(())
    }

    fn handle_node_inputs(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        while run.next_input < run.input_bindings.len() {
            let binding = run.input_bindings[run.next_input].clone();
            let node = self.activation_node(activation_id, &run.node_id)?;
            let resolution =
                self.resolve_input_step(activation_id, &task.scope, &node, &binding)?;
            let value = match resolution {
                Resolution::Ready(value) => value,
                Resolution::NeedPure(source_id) => {
                    self.start_pure_evaluation(task, run, &source_id, binding.ordinal)?;
                    return Ok(());
                }
            };
            if binding.ordinal >= run.input_values.len() {
                run.input_values.resize(binding.ordinal + 1, None);
            }
            run.input_values[binding.ordinal] = Some(value);
            run.next_input += 1;
        }
        // All inputs resolved.
        let inputs: Vec<RuntimeValue> = {
            let node = self.activation_node(activation_id, &run.node_id)?;
            let mut bindings = node.data_inputs.clone();
            bindings.sort_by_key(|binding| binding.ordinal);
            let mut values = Vec::with_capacity(bindings.len());
            for binding in bindings {
                let value = run
                    .input_values
                    .get(binding.ordinal)
                    .and_then(|value| value.clone())
                    .ok_or_else(|| {
                        ExecutionError::new(format!(
                            "input '{}' of node '{}' is unavailable",
                            binding.name, run.node_id
                        ))
                    })?;
                values.push(value);
            }
            values
        };
        self.finish_node_with_inputs(task, run, inputs)
    }

    fn start_pure_evaluation(
        &mut self,
        task: &mut Task,
        outer_run: &mut NodeRun,
        source_id: &str,
        binding_ordinal: usize,
    ) -> Result<(), ExecutionError> {
        if let Some(index) = task.pure_stack.iter().position(|id| id == source_id) {
            let chain: Vec<String> = task.pure_stack[index..]
                .iter()
                .cloned()
                .chain(std::iter::once(source_id.to_string()))
                .collect();
            let mut rendered = Vec::new();
            for id in chain {
                let node = self.activation_node(task.activation_id, &id)?;
                rendered.push(format!("{}({})", node.name, id));
            }
            return Err(ExecutionError::new(format!(
                "pure data cycle detected: {}",
                rendered.join(" -> ")
            )));
        }
        let activation_id = task.activation_id;
        let source = self.activation_node(activation_id, source_id)?;
        task.pure_stack.push(source_id.to_string());
        let pure_run = self.start_node_run(
            activation_id,
            &source,
            outer_run.token_ctx.clone(),
            true,
        )?;
        // Push the outer frame back first so the pure frame executes first.
        task.stack.push(Frame::NodeInputs {
            run: std::mem::replace(
                outer_run,
                NodeRun {
                    node_id: String::new(),
                    node_name: String::new(),
                    token_ctx: TokenContext { region_id: None },
                    pure: false,
                    input_bindings: Vec::new(),
                    input_values: Vec::new(),
                    next_input: 0,
                    invocation: 0,
                    started: Instant::now(),
                    recorded: false,
                },
            ),
        });
        task.stack.push(Frame::NodeInputs { run: pure_run });
        let _ = binding_ordinal;
        Ok(())
    }

    fn finish_node_with_inputs(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let node = self.activation_node(activation_id, &run.node_id)?;
        let input_values_for_record = inputs.clone();
        if node.is_start {
            return Err(ExecutionError::new(format!(
                "start node '{}' cannot be triggered as an ordinary node",
                node.id
            )));
        }
        if node.is_return() {
            if !self
                .activation_ref(activation_id)?
                .regions
                .is_empty()
            {
                return Err(ExecutionError::new(format!(
                    "return node '{}' ({}) cannot return while a fork region is still active",
                    node.id, node.name
                ))
                .with_node(Some(node.id.clone()), Some(node.name.clone())));
            }
            let mut bindings = node.data_inputs.clone();
            bindings.sort_by_key(|binding| binding.ordinal);
            let names: Vec<String> = bindings.iter().map(|binding| binding.name.clone()).collect();
            let values = inputs.clone();
            self.finish_node_no_record(run, activation_id, &values)?;
            self.complete_activation(
                activation_id,
                ActivationStatus::Returned { names, values },
            )?;
            return Ok(());
        }
        if node.is_branch() {
            let condition = inputs.into_iter().next().ok_or_else(|| {
                ExecutionError::new(format!(
                    "branch node '{}' needs condition input",
                    node.id
                ))
            })?;
            let RuntimeValue::Canonical(CanonicalValue::Bool(condition)) = condition else {
                return Err(ExecutionError::new(format!(
                    "branch node '{}' condition must be bool, got {}",
                    node.id,
                    condition.describe()
                ))
                .with_node(Some(node.id.clone()), Some(node.name.clone())));
            };
            self.record_for_run(
                run,
                activation_id,
                &input_values_for_record,
                &[],
                None,
            )?;
            let port = if condition { 0 } else { 1 };
            self.emit_tokens(task, &node.id, &node.name, &[port], &run.token_ctx)?;
            return Ok(());
        }
        if node.is_sequence() {
            self.record_for_run(run, activation_id, &[], &[], None)?;
            let wires = self.ordered_exec_wires(activation_id, &node.id, false)?;
            task.stack.push(Frame::SequenceNext {
                node_id: node.id.clone(),
                ctx: run.token_ctx.clone(),
                wires,
                next_index: 0,
            });
            return Ok(());
        }
        if node.is_fork() {
            return self.execute_fork(task, run, &node);
        }
        if node.is_emit() {
            return self.execute_emit_start(task, run, &node, inputs);
        }
        if node.is_var_set() {
            return self.execute_var_set(task, run, &node, inputs);
        }
        if node.is_queue_add() {
            return self.execute_queue_add_start(task, run, &node, inputs);
        }
        if node.is_queue_pop() {
            return self.execute_queue_pop(task, run, &node, inputs);
        }
        if node.is_queue_close() {
            return self.execute_queue_close(task, run, &node, inputs);
        }
        if node.is_queue_wait() {
            return self.execute_queue_wait_start(task, run, &node, inputs);
        }
        if node.is_activation() {
            return self.execute_activation_builtin(task, run, &node, inputs);
        }
        if node.is_callable_runner() {
            return self.execute_callable_runner(task, run, &node, inputs);
        }
        if node.is_await() {
            return self.execute_await_start(task, run, &node, inputs);
        }
        if node.is_literal() || node.is_var() || node.is_break_tuple() {
            return self.execute_pure_builtin(task, run, &node, inputs);
        }
        if node.is_listener() {
            return Err(ExecutionError::new(format!(
                "listener node '{}' ({}) can only run from a signal dispatch",
                node.id, node.name
            ))
            .with_node(Some(node.id.clone()), Some(node.name.clone())));
        }
        if let Some(definition) = node.definition.clone() {
            if node.is_graph() {
                let Some(subgraph) = node.subgraph.clone() else {
                    return Err(ExecutionError::new(format!(
                        "graph node '{}' ({}) has no resolved inner graph",
                        node.id, node.name
                    ))
                    .with_node(Some(node.id.clone()), Some(node.name.clone())));
                };
                let mut bindings = node.data_inputs.clone();
                bindings.sort_by_key(|binding| binding.ordinal);
                let mut child_inputs = Vec::new();
                for (value, binding) in inputs.iter().cloned().zip(bindings.iter()) {
                    child_inputs.push(self.coerce_boundary_value(
                        activation_id,
                        &node.id,
                        &node.name,
                        value,
                        &binding.type_name,
                        &format!("input '{}' of graph node '{}'", binding.name, node.id),
                    )?);
                }
                let child_counter = {
                    let activation = self.activation_mut(activation_id)?;
                    activation.child_counter += 1;
                    activation.child_counter
                };
                let instance_path = self.activation_ref(activation_id)?.instance_path.clone();
                let child_path = format!("{instance_path}/{}:{}", node.id, child_counter);
                let entrypoint = self.activation_ref(activation_id)?.entrypoint.clone();
                let child_id = self.create_activation(ActivationSeed {
                    graph: subgraph,
                    parent_id: Some(activation_id),
                    instance_path: child_path,
                    entrypoint,
                    register_signals: true,
                    listener_mode: false,
                    inputs: child_inputs,
                    listener: None,
                })?;
                task.stack.push(Frame::GraphWait {
                    run: run.clone(),
                    child_id,
                    inputs: inputs.clone(),
                    kind: GraphWaitKind::GraphNode,
                });
                task.waiting = Some(WaitKind::Child(child_id));
                return Ok(());
            }
            // Script node invocation.
            if run.pure {
                // Keep cycle stack alive while the invocation settles.
            }
            let deadline = self.deadline;
            let invocation_id = self.submit_invocation(
                definition,
                inputs.clone(),
                task.id,
                activation_id,
                &node.id,
                &node.name,
                deadline,
            )?;
            task.stack.push(Frame::ScriptWait {
                run: run.clone(),
                invocation_id,
                inputs,
                kind: ScriptWaitKind::ScriptNode,
            });
            task.waiting = Some(WaitKind::Invocation(invocation_id));
            Ok(())
        } else {
            Err(ExecutionError::new(format!(
                "node '{}' ({}) is not supported by the stateless interpreter yet",
                node.id, node.name
            ))
            .with_node(Some(node.id.clone()), Some(node.name.clone())))
        }
    }

    fn execute_pure_builtin(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        self.step_active()?;
        if node.is_literal() {
            let value = parse_literal_value(node.literal_value.as_deref().unwrap_or(""));
            let value = RuntimeValue::Canonical(value);
            let cache = self.store_outputs_cache(activation_id, node, Some(&[value.clone()]), None)?;
            self.record_for_run(run, activation_id, &[], &[value], None)?;
            self.pop_pure_stack(task, run);
            self.commit_outputs_pure(activation_id, task, node, cache, run.pure, &task.scope.clone())?;
            let scope = self.last_committed_scope.take();
            if !run.pure {
                if let Some(scope) = scope {
                    task.scope = scope;
                }
                let ports = self.ordered_normal_exec_ports(activation_id, &node.id)?;
                self.emit_tokens(task, &node.id, &node.name, &ports, &run.token_ctx)?;
            }
            return Ok(());
        }
        if node.is_var() {
            let name = node.variable_name.clone().unwrap_or_default();
            let value = self.read_var_value(activation_id, &name)?;
            let is_queue = matches!(value, RuntimeValue::Queue(_));
            let context = self.activation_ref(activation_id)?.instance_path.clone();
            let details = details_from(vec![
                ("variableName", serde_json::Value::String(name.clone())),
                ("isQueue", serde_json::Value::Bool(is_queue)),
            ]);
            self.emit_trace(
                "variable_read",
                &context,
                Some(&node.id),
                Some(&node.name),
                None,
                &[],
                &[value.clone()],
                None,
                details,
            );
            let cache = self.store_outputs_cache(activation_id, node, Some(&[value.clone()]), None)?;
            self.record_for_run(run, activation_id, &[], &[value], None)?;
            self.pop_pure_stack(task, run);
            self.commit_outputs_pure(activation_id, task, node, cache, run.pure, &task.scope.clone())?;
            let scope = self.last_committed_scope.take();
            if !run.pure {
                if let Some(scope) = scope {
                    task.scope = scope;
                }
                let ports = self.ordered_normal_exec_ports(activation_id, &node.id)?;
                self.emit_tokens(task, &node.id, &node.name, &ports, &run.token_ctx)?;
            }
            return Ok(());
        }
        if node.is_break_tuple() {
            let value = inputs.into_iter().next().ok_or_else(|| {
                ExecutionError::new(format!(
                    "break_tuple node '{}' needs a 'tuple' input",
                    node.id
                ))
            })?;
            let RuntimeValue::Canonical(CanonicalValue::List(items)) = value else {
                return Err(ExecutionError::new(format!(
                    "break_tuple node '{}' expected a tuple/list, got {}",
                    node.id,
                    value.describe()
                ))
                .with_node(Some(node.id.clone()), Some(node.name.clone())));
            };
            let expected = node.normal_data_outputs().len();
            if items.len() < expected {
                return Err(ExecutionError::new(format!(
                    "break_tuple node '{}' expected at least {} values, got {}",
                    node.id,
                    expected,
                    items.len()
                ))
                .with_node(Some(node.id.clone()), Some(node.name.clone())));
            }
            let outputs: Vec<RuntimeValue> = items
                .into_iter()
                .take(expected)
                .map(RuntimeValue::Canonical)
                .collect();
            let cache = self.store_outputs_cache(activation_id, node, Some(&outputs), None)?;
            let input_value = RuntimeValue::Canonical(CanonicalValue::List(
                outputs
                    .iter()
                    .filter_map(|value| value.as_canonical().cloned())
                    .collect(),
            ));
            self.record_for_run(run, activation_id, &[input_value], &outputs, None)?;
            self.pop_pure_stack(task, run);
            self.commit_outputs_pure(activation_id, task, node, cache, run.pure, &task.scope.clone())?;
            let scope = self.last_committed_scope.take();
            if !run.pure {
                if let Some(scope) = scope {
                    task.scope = scope;
                }
                let ports = self.ordered_normal_exec_ports(activation_id, &node.id)?;
                self.emit_tokens(task, &node.id, &node.name, &ports, &run.token_ctx)?;
            }
            return Ok(());
        }
        Err(ExecutionError::new(format!(
            "node '{}' ({}) is not a pure builtin",
            node.id, node.name
        )))
    }

    fn commit_outputs_pure(
        &mut self,
        activation_id: u64,
        task: &mut Task,
        node: &BoundNode,
        cache: Vec<Option<RuntimeValue>>,
        pure: bool,
        scope: &Scope,
    ) -> Result<(), ExecutionError> {
        if pure {
            let entry = self
                .scope_memos
                .entry(scope.id)
                .or_default()
                .entry((node.id.clone(), self.variable_epoch))
                .or_default();
            *entry = cache;
            return Ok(());
        }
        let mut overlay = BTreeMap::new();
        for (index, value) in cache.into_iter().enumerate() {
            if let Some(value) = value {
                overlay.insert((node.id.clone(), index), value);
            }
        }
        let new_scope = self.write_scope(scope, overlay);
        task.scope = new_scope.clone();
        self.last_committed_scope = Some(new_scope);
        let _ = activation_id;
        Ok(())
    }

    fn pop_pure_stack(&self, task: &mut Task, run: &NodeRun) {
        if run.pure {
            if let Some(last) = task.pure_stack.last() {
                if last == &run.node_id {
                    task.pure_stack.pop();
                } else if let Some(index) = task.pure_stack.iter().position(|id| id == &run.node_id) {
                    task.pure_stack.remove(index);
                }
            }
        }
    }

    fn route_or_fail_node_error(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: &[RuntimeValue],
        message: String,
        original_type: String,
        traceback: Option<String>,
        allow_route: bool,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        if allow_route && node.error_output().is_some() && node.error_exec_output().is_some() {
            let error_value = RuntimeValue::Canonical(CanonicalValue::String(message.clone()));
            let cache = self.store_outputs_cache(activation_id, node, None, Some(error_value))?;
            self.record_for_run(run, activation_id, inputs, &[], Some(message))?;
            self.commit_outputs_pure(activation_id, task, node, cache, run.pure, &task.scope.clone())?;
            let scope = self.last_committed_scope.take();
            if !run.pure {
                if let Some(scope) = scope {
                    task.scope = scope;
                }
                let port = self.error_exec_port(activation_id, &node.id)?;
                self.emit_tokens(task, &node.id, &node.name, &[port], &run.token_ctx)?;
            } else {
                self.pop_pure_stack(task, run);
            }
            return Ok(());
        }
        self.trace_node_failure(run, activation_id, &message)?;
        self.pop_pure_stack(task, run);
        let mut error = ExecutionError::new(message.clone());
        error.node_id = Some(node.id.clone());
        error.node_name = Some(node.name.clone());
        error.original_type = Some(original_type.clone());
        error.traceback = traceback;
        let mut fail_error = error.clone();
        if run.pure {
            // Propagate to the activation as a normal node failure.
        }
        if matches!(original_type.as_str(), "NodeCompileError" | "NodeSetupError") {
            fail_error.message = message;
        } else if message.starts_with(&format!("node '{}' (", node.id)) {
            fail_error.message = message;
        } else {
            fail_error.message = format!(
                "node '{}' ({}) failed: {}",
                node.id, node.name, message
            );
        }
        self.fail_activation(activation_id, fail_error)
    }

    fn finish_script_success(
        &mut self,
        task: &mut Task,
        mut run: NodeRun,
        node: &BoundNode,
        inputs: Vec<RuntimeValue>,
        outputs: Vec<CanonicalValue>,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let output_values: Vec<RuntimeValue> = outputs
            .into_iter()
            .map(RuntimeValue::Canonical)
            .collect();
        self.check_active()?;
        let cache = self.store_outputs_cache(activation_id, node, Some(&output_values), None)?;
        if run.pure {
            self.record_for_run(&mut run, activation_id, &inputs, &output_values, None)?;
            self.pop_pure_stack(task, &run);
            let scope = task.scope.clone();
            self.commit_outputs_pure(activation_id, task, node, cache, true, &scope)?;
            return Ok(());
        }
        self.record_for_run(&mut run, activation_id, &inputs, &output_values, None)?;
        self.commit_outputs_pure(activation_id, task, node, cache, false, &task.scope.clone())?;
        let scope = self.last_committed_scope.take();
        if let Some(scope) = scope {
            task.scope = scope;
        }
        let ports = self.ordered_normal_exec_ports(activation_id, &node.id)?;
        self.emit_tokens(task, &node.id, &node.name, &ports, &run.token_ctx)?;
        Ok(())
    }

    fn handle_script_wait(
        &mut self,
        task: &mut Task,
        mut run: NodeRun,
        invocation_id: u64,
        inputs: Vec<RuntimeValue>,
        kind: ScriptWaitKind,
    ) -> Result<(), ExecutionError> {
        let Some(result) = self.invocation_results.remove(&invocation_id) else {
            task.stack.push(Frame::ScriptWait {
                run,
                invocation_id,
                inputs,
                kind,
            });
            task.waiting = Some(WaitKind::Invocation(invocation_id));
            return Ok(());
        };
        let activation_id = task.activation_id;
        let node = self.activation_node(activation_id, &run.node_id)?;
        match kind {
            ScriptWaitKind::CallableTarget {
                target_id,
                target_name,
                target_activation_id,
                job_id,
                target_inputs,
                invocation: target_invocation,
                started,
                mut callable_runner_run,
                target_instance_path: _,
            } => {
                let result = match result {
                    Ok(outputs) => {
                        let output_values: Vec<RuntimeValue> =
                            outputs.iter().cloned().map(RuntimeValue::Canonical).collect();
                        let duration = started.elapsed().as_secs_f64() * 1000.0;
                        let record = self.record_plain_returning(
                            target_activation_id,
                            &target_id,
                            &target_name,
                            &target_inputs,
                            &output_values,
                            None,
                            target_invocation,
                            duration,
                        )?;
                        let _ = record;
                        let value = CanonicalValue::List(outputs.clone());
                        if let Some(job) = self.jobs.get_mut(&job_id) {
                            if !job.done {
                                job.done = true;
                                job.value = Some(value);
                            }
                        }
                        self.wake_jobs(job_id);
                        Ok(output_values)
                    }
                    Err(error) => {
                        let message = node_runtime_message(&error);
                        self.trace_node_failure_plain(
                            target_activation_id,
                            &target_id,
                            &target_name,
                            &message,
                            target_invocation,
                            started.elapsed().as_secs_f64() * 1000.0,
                        )?;
                        if let Some(job) = self.jobs.get_mut(&job_id) {
                            if !job.done {
                                job.done = true;
                                job.error = Some(message.clone());
                            }
                        }
                        self.wake_jobs(job_id);
                        Err(message)
                    }
                };
                // callable_runner always continues on port 0.
                match result {
                    Ok(output_values) => {
                        let list_value = RuntimeValue::Canonical(CanonicalValue::List(
                            output_values
                                .iter()
                                .filter_map(|v| v.as_canonical().cloned())
                                .collect(),
                        ));
                        self.record_for_run(
                            &mut callable_runner_run,
                            activation_id,
                            &[],
                            &[list_value],
                            None,
                        )?;
                    }
                    Err(message) => {
                        self.record_for_run(
                            &mut callable_runner_run,
                            activation_id,
                            &[],
                            &[],
                            Some(message),
                        )?;
                    }
                }
                let ports = self.ordered_normal_exec_ports(activation_id, &node.id)?;
                self.emit_tokens(
                    task,
                    &node.id,
                    &node.name,
                    &ports,
                    &callable_runner_run.token_ctx,
                )?;
                Ok(())
            }
            ScriptWaitKind::ScriptNode => match result {
                Ok(outputs) => self.finish_script_success(task, run, &node, inputs, outputs),
                Err(error) => {
                    let (message, original_type, traceback, route) =
                        node_error_parts(&error, &node);
                    self.route_or_fail_node_error(
                        task,
                        &mut run,
                        &node,
                        &inputs,
                        message,
                        original_type,
                        traceback,
                        route,
                    )
                }
            },
        }
    }

    fn record_plain_returning(
        &mut self,
        activation_id: u64,
        node_id: &str,
        node_name: &str,
        inputs: &[RuntimeValue],
        outputs: &[RuntimeValue],
        error: Option<String>,
        invocation: u64,
        duration_ms: f64,
    ) -> Result<ExecutionRecord, ExecutionError> {
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let details = details_from(vec![(
            "invocation",
            serde_json::Value::from(invocation),
        )]);
        let kind = if error.is_some() {
            "node_failed"
        } else {
            "node_finished"
        };
        let sequence = self.trace.next_record_sequence();
        let record = ExecutionRecord {
            sequence,
            node_id: node_id.to_string(),
            node_name: node_name.to_string(),
            context: context.clone(),
            duration_ms,
            inputs: inputs.iter().map(runtime_value_to_json).collect(),
            outputs: outputs.iter().map(runtime_value_to_json).collect(),
            error: error.clone(),
        };
        self.activation_mut(activation_id)?.records.push(record.clone());
        self.emit_trace(
            kind,
            &context,
            Some(node_id),
            Some(node_name),
            Some(duration_ms),
            inputs,
            outputs,
            error,
            details,
        );
        Ok(record)
    }

    fn trace_node_failure_plain(
        &mut self,
        activation_id: u64,
        node_id: &str,
        node_name: &str,
        error: &str,
        invocation: u64,
        duration_ms: f64,
    ) -> Result<(), ExecutionError> {
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let details = details_from(vec![(
            "invocation",
            serde_json::Value::from(invocation),
        )]);
        self.emit_trace(
            "node_failed",
            &context,
            Some(node_id),
            Some(node_name),
            Some(duration_ms),
            &[],
            &[],
            Some(error.to_string()),
            details,
        );
        Ok(())
    }

    fn handle_graph_wait(
        &mut self,
        task: &mut Task,
        mut run: NodeRun,
        child_id: u64,
        inputs: Vec<RuntimeValue>,
        kind: GraphWaitKind,
    ) -> Result<(), ExecutionError> {
        let status = self
            .activations
            .get(&child_id)
            .map(|activation| activation.status.clone());
        match status {
            Some(ActivationStatus::Active) | None => {
                task.stack.push(Frame::GraphWait {
                    run,
                    child_id,
                    inputs,
                    kind,
                });
                task.waiting = Some(WaitKind::Child(child_id));
                Ok(())
            }
            Some(ActivationStatus::Cancelled) => {
                let message = "graph execution cancelled".to_string();
                return Err(ExecutionError::new(message));
            }
            Some(ActivationStatus::Failed(error)) => match kind {
                GraphWaitKind::GraphNode => {
                    let node = self.activation_node(task.activation_id, &run.node_id)?;
                    if node.error_output().is_some() && node.error_exec_output().is_some() {
                        return self.route_or_fail_node_error(
                            task,
                            &mut run,
                            &node,
                            &inputs,
                            error.message,
                            error.original_type.unwrap_or_else(|| "StatelessExecutionError".to_string()),
                            error.traceback,
                            true,
                        );
                    }
                    self.trace_node_failure(&mut run, task.activation_id, &error.message)?;
                    let mut propagated = error.clone();
                    if propagated.node_id.is_none() {
                        propagated.node_id = Some(run.node_id.clone());
                    }
                    if propagated.node_name.is_none() {
                        propagated.node_name = Some(run.node_name.clone());
                    }
                    self.fail_activation(task.activation_id, propagated)
                }
                GraphWaitKind::CallableTarget {
                    target_id,
                    target_name,
                    target_activation_id,
                    job_id,
                    target_inputs: _,
                    invocation,
                    started,
                    mut callable_runner_run,
                    target_instance_path: _,
                } => {
                    let message = error.message.clone();
                    self.trace_node_failure_plain(
                        target_activation_id,
                        &target_id,
                        &target_name,
                        &message,
                        invocation,
                        started.elapsed().as_secs_f64() * 1000.0,
                    )?;
                    if let Some(job) = self.jobs.get_mut(&job_id) {
                        if !job.done {
                            job.done = true;
                            job.error = Some(message.clone());
                        }
                    }
                    self.wake_jobs(job_id);
                    self.record_for_run(
                        &mut callable_runner_run,
                        task.activation_id,
                        &[],
                        &[],
                        Some(message),
                    )?;
                    let node = self.activation_node(task.activation_id, &run.node_id)?;
                    let ports = self.ordered_normal_exec_ports(task.activation_id, &node.id)?;
                    self.emit_tokens(
                        task,
                        &node.id,
                        &node.name,
                        &ports,
                        &callable_runner_run.token_ctx,
                    )?;
                    Ok(())
                }
            },
            Some(ActivationStatus::Returned { names, values }) => match kind {
                GraphWaitKind::GraphNode => {
                    let node = self.activation_node(task.activation_id, &run.node_id)?;
                    let expected = node.normal_data_outputs().len();
                    if values.len() != expected {
                        return self.fail_activation(
                            task.activation_id,
                            ExecutionError::new(format!(
                                "graph node '{}' ({}) inner graph returned {} value(s) but the node declares {} output(s)",
                                node.id, node.name, values.len(), expected
                            ))
                            .with_node(Some(node.id.clone()), Some(node.name.clone())),
                        );
                    }
                    let mut output_bindings = node.normal_data_outputs();
                    output_bindings.sort_by_key(|binding| binding.ordinal);
                    let mut coerced = Vec::new();
                    for (value, binding) in values.iter().cloned().zip(output_bindings.iter()) {
                        coerced.push(self.coerce_boundary_value(
                            task.activation_id,
                            &node.id,
                            &node.name,
                            value,
                            &binding.type_name,
                            &format!("output '{}' of graph node '{}'", binding.name, node.id),
                        )?);
                    }
                    let cache = self.store_outputs_cache(
                        task.activation_id,
                        &node,
                        Some(&coerced),
                        None,
                    )?;
                    if run.pure {
                        self.record_for_run(&mut run, task.activation_id, &inputs, &coerced, None)?;
                        let scope = task.scope.clone();
                        self.commit_outputs_pure(task.activation_id, task, &node, cache, true, &scope)?;
                    } else {
                        self.record_for_run(&mut run, task.activation_id, &inputs, &coerced, None)?;
                        self.commit_outputs_pure(
                            task.activation_id,
                            task,
                            &node,
                            cache,
                            false,
                            &task.scope.clone(),
                        )?;
                        let scope = self.last_committed_scope.take();
                        if let Some(scope) = scope {
                            task.scope = scope;
                        }
                        let ports =
                            self.ordered_normal_exec_ports(task.activation_id, &node.id)?;
                        self.emit_tokens(task, &node.id, &node.name, &ports, &run.token_ctx)?;
                    }
                    let _ = names;
                    Ok(())
                }
                GraphWaitKind::CallableTarget {
                    target_id,
                    target_name,
                    target_activation_id,
                    job_id,
                    target_inputs,
                    invocation,
                    started,
                    mut callable_runner_run,
                    target_instance_path: _,
                } => {
                    let duration = started.elapsed().as_secs_f64() * 1000.0;
                    self.record_plain_returning(
                        target_activation_id,
                        &target_id,
                        &target_name,
                        &target_inputs,
                        &values,
                        None,
                        invocation,
                        duration,
                    )?;
                    let canonical_values: Vec<CanonicalValue> = values
                        .iter()
                        .filter_map(|value| value.as_canonical().cloned())
                        .collect();
                    let list = CanonicalValue::List(canonical_values);
                    if let Some(job) = self.jobs.get_mut(&job_id) {
                        if !job.done {
                            job.done = true;
                            job.value = Some(list.clone());
                        }
                    }
                    self.wake_jobs(job_id);
                    let list_value = RuntimeValue::Canonical(list);
                    self.record_for_run(
                        &mut callable_runner_run,
                        task.activation_id,
                        &[],
                        &[list_value],
                        None,
                    )?;
                    let node = self.activation_node(task.activation_id, &run.node_id)?;
                    let ports = self.ordered_normal_exec_ports(task.activation_id, &node.id)?;
                    self.emit_tokens(
                        task,
                        &node.id,
                        &node.name,
                        &ports,
                        &callable_runner_run.token_ctx,
                    )?;
                    let _ = names;
                    Ok(())
                }
            },
        }
    }

    fn execute_var_set(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let name = node.variable_name.clone().unwrap_or_default();
        if inputs.is_empty() {
            return Err(ExecutionError::new(format!(
                "var_set node '{}' needs a value input",
                node.id
            ))
            .with_node(Some(node.id.clone()), Some(node.name.clone())));
        }
        let value = inputs[0].clone();
        let updated = self
            .set_var_value(
                activation_id,
                task.id,
                run.token_ctx.region_id,
                task.branch_index,
                &name,
                value.clone(),
            )
            .map_err(|error| {
                let mut wrapped = ExecutionError::new(format!(
                    "var_set node '{}' cannot set variable '{}': {}",
                    node.id, name, error.message
                ));
                wrapped.node_id = Some(node.id.clone());
                wrapped.node_name = Some(node.name.clone());
                wrapped
            })?;
        let outputs = if !node.normal_data_outputs().is_empty() {
            vec![updated.clone()]
        } else {
            Vec::new()
        };
        let cache = self.store_outputs_cache(activation_id, node, Some(&outputs), None)?;
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let details = details_from(vec![
            ("variableName", serde_json::Value::String(name.clone())),
            ("value", runtime_value_to_json(&updated)),
            ("action", serde_json::Value::String("set".to_string())),
        ]);
        self.emit_trace(
            "variable_changed",
            &context,
            Some(&node.id),
            Some(&node.name),
            None,
            &[value.clone()],
            &outputs,
            None,
            details,
        );
        self.record_for_run(run, activation_id, &[value], &outputs, None)?;
        self.commit_outputs_pure(activation_id, task, node, cache, false, &task.scope.clone())?;
        let scope = self.last_committed_scope.take();
        if let Some(scope) = scope {
            task.scope = scope;
        }
        let ports = self.ordered_normal_exec_ports(activation_id, &node.id)?;
        self.emit_tokens(task, &node.id, &node.name, &ports, &run.token_ctx)
    }

    fn require_queue_input(
        &self,
        activation_id: u64,
        node: &BoundNode,
        inputs: &[RuntimeValue],
        name: &str,
    ) -> Result<QueueRef, ExecutionError> {
        let mut bindings = node.data_inputs.clone();
        bindings.sort_by_key(|binding| binding.ordinal);
        let Some(index) = bindings.iter().position(|binding| binding.name == name) else {
            return Err(ExecutionError::new(format!(
                "node '{}' ({}) is missing required input '{}'",
                node.id, node.name, name
            )));
        };
        let Some(value) = inputs.get(index) else {
            return Err(ExecutionError::new(format!(
                "node '{}' ({}) is missing required input '{}'",
                node.id, node.name, name
            )));
        };
        match value {
            RuntimeValue::Queue(queue_ref) => {
                if queue_ref.activation_id != activation_id && false {
                    // queue references are already resolved globally by id
                }
                Ok(queue_ref.clone())
            }
            _ => Err(ExecutionError::new(format!(
                "node '{}' ({}) expected a queue reference",
                node.id, node.name
            ))
            .with_node(Some(node.id.clone()), Some(node.name.clone()))),
        }
    }

    fn require_job_input(
        &self,
        node: &BoundNode,
        inputs: &[RuntimeValue],
        name: &str,
    ) -> Result<u64, ExecutionError> {
        let mut bindings = node.data_inputs.clone();
        bindings.sort_by_key(|binding| binding.ordinal);
        let Some(index) = bindings.iter().position(|binding| binding.name == name) else {
            return Err(ExecutionError::new(format!(
                "node '{}' ({}) is missing required input '{}'",
                node.id, node.name, name
            )));
        };
        let Some(value) = inputs.get(index) else {
            return Err(ExecutionError::new(format!(
                "node '{}' ({}) is missing required input '{}'",
                node.id, node.name, name
            )));
        };
        match value {
            RuntimeValue::Job(id) => Ok(*id),
            _ => Err(ExecutionError::new(format!(
                "node '{}' ({}) expected a job handle",
                node.id, node.name
            ))
            .with_node(Some(node.id.clone()), Some(node.name.clone()))),
        }
    }

    fn execute_queue_add_start(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let queue_ref = self.require_queue_input(activation_id, node, &inputs, "queue")?;
        let mut bindings = node.data_inputs.clone();
        bindings.sort_by_key(|binding| binding.ordinal);
        let Some(callable_index) = bindings.iter().position(|binding| binding.name == "callable")
        else {
            return Err(ExecutionError::new(format!(
                "node '{}' ({}) is missing required input 'callable'",
                node.id, node.name
            )));
        };
        let Some(callable_value) = inputs.get(callable_index) else {
            return Err(ExecutionError::new(format!(
                "node '{}' ({}) is missing required input 'callable'",
                node.id, node.name
            )));
        };
        let callable = match callable_value {
            RuntimeValue::CallableRef {
                activation_id: ref_activation,
                target_id,
            } => CallableRefValue {
                activation_id: *ref_activation,
                target_id: target_id.clone(),
            },
            _ => {
                return Err(ExecutionError::new(format!(
                    "queue_add node '{}' expected a callable reference",
                    node.id
                ))
                .with_node(Some(node.id.clone()), Some(node.name.clone())));
            }
        };
        let target_node = self.activation_node(callable.activation_id, &callable.target_id)?;
        let mut target_bindings = target_node.data_inputs.clone();
        target_bindings.sort_by_key(|binding| binding.ordinal);
        // Callable inputs are snapshotted from the current task scope.
        let mut values = vec![None; target_node.data_inputs.len().max(1)];
        let target_node_for_frame = target_node.clone();
        let _ = activation_id;
        // Resolve synchronously if possible; otherwise suspend via frame.
        self.resolve_callable_snapshot(
            task,
            run,
            callable,
            target_node_for_frame,
            target_bindings,
            &mut values,
            0,
            inputs,
            queue_ref,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_callable_snapshot(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        callable: CallableRefValue,
        target_node: BoundNode,
        bindings: Vec<DataPinBinding>,
        values: &mut Vec<Option<RuntimeValue>>,
        next_index: usize,
        _queue_inputs: Vec<RuntimeValue>,
        queue_ref: QueueRef,
    ) -> Result<(), ExecutionError> {
        let snapshot_owner_activation = callable.activation_id;
        let mut index = next_index;
        while index < bindings.len() {
            let binding = bindings[index].clone();
            let resolution = self.resolve_input_step_for_node(
                snapshot_owner_activation,
                &task.scope,
                &target_node,
                &binding,
            )?;
            match resolution {
                Resolution::Ready(value) => {
                    if binding.ordinal >= values.len() {
                        values.resize(binding.ordinal + 1, None);
                    }
                    values[binding.ordinal] = Some(value);
                    index += 1;
                }
                Resolution::NeedPure(source_id) => {
                    let outer = Frame::CallableSnapshot {
                        run: run.clone(),
                        callable: callable.clone(),
                        target_node: target_node.clone(),
                        input_bindings: bindings.clone(),
                        input_values: values.clone(),
                        next_input: index,
                        inputs: Vec::new(),
                    };
                    // We need queue_ref to survive; stash it in run? Use a
                    // synthetic input resolution and finish queue add immediately
                    // after the snapshot frame returns via NodeInputs replay.
                    // Simpler: encode queue_ref in a special field by re-running
                    // snapshot resolution; store queue ref on task via pending.
                    let _ = queue_ref.clone();
                    self.pending_queue_targets.insert(task.id, queue_ref);
                    self.start_pure_evaluation_for_callable(
                        task,
                        run,
                        &source_id,
                        outer,
                    )?;
                    return Ok(());
                }
            }
        }
        let inputs: Vec<RuntimeValue> = bindings
            .iter()
            .map(|binding| {
                values
                    .get(binding.ordinal)
                    .and_then(|value| value.clone())
                    .ok_or_else(|| {
                        ExecutionError::new(format!(
                            "callable input '{}' of node '{}' is not connected and has no default",
                            binding.name, target_node.id
                        ))
                    })
            })
            .collect::<Result<_, _>>()?;
        let queue_target = self
            .pending_queue_targets
            .remove(&task.id)
            .unwrap_or(queue_ref);
        self.finish_queue_add_with_snapshot(task, run, &target_node, callable, inputs, queue_target)
    }

    fn resolve_input_step_for_node(
        &mut self,
        activation_id: u64,
        task_scope: &Scope,
        node: &BoundNode,
        binding: &DataPinBinding,
    ) -> Result<Resolution, ExecutionError> {
        self.resolve_input_step(activation_id, task_scope, node, binding)
    }

    fn start_pure_evaluation_for_callable(
        &mut self,
        task: &mut Task,
        callable_run: &mut NodeRun,
        source_id: &str,
        outer_frame: Frame,
    ) -> Result<(), ExecutionError> {
        if let Some(index) = task.pure_stack.iter().position(|id| id == source_id) {
            let chain: Vec<String> = task.pure_stack[index..]
                .iter()
                .cloned()
                .chain(std::iter::once(source_id.to_string()))
                .collect();
            let mut rendered = Vec::new();
            for id in chain {
                let node = self.activation_node(task.activation_id, &id)?;
                rendered.push(format!("{}({})", node.name, id));
            }
            return Err(ExecutionError::new(format!(
                "pure data cycle detected: {}",
                rendered.join(" -> ")
            )));
        }
        let activation_id = task.activation_id;
        let source = self.activation_node(activation_id, source_id)?;
        task.pure_stack.push(source_id.to_string());
        let pure_run = self.start_node_run(
            activation_id,
            &source,
            callable_run.token_ctx.clone(),
            true,
        )?;
        task.stack.push(outer_frame);
        task.stack.push(Frame::NodeInputs { run: pure_run });
        Ok(())
    }

    fn handle_callable_snapshot(
        &mut self,
        task: &mut Task,
        mut run: NodeRun,
        callable: CallableRefValue,
        target_node: BoundNode,
        input_bindings: Vec<DataPinBinding>,
        input_values: Vec<Option<RuntimeValue>>,
        next_input: usize,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let mut values = input_values;
        let mut index = next_input;
        let bindings = input_bindings;
        while index < bindings.len() {
            let binding = bindings[index].clone();
            let resolution = self.resolve_input_step(
                callable.activation_id,
                &task.scope,
                &target_node,
                &binding,
            )?;
            match resolution {
                Resolution::Ready(value) => {
                    if binding.ordinal >= values.len() {
                        values.resize(binding.ordinal + 1, None);
                    }
                    values[binding.ordinal] = Some(value);
                    index += 1;
                }
                Resolution::NeedPure(source_id) => {
                    let outer = Frame::CallableSnapshot {
                        run,
                        callable,
                        target_node,
                        input_bindings: bindings,
                        input_values: values,
                        next_input: index,
                        inputs,
                    };
                    // Need a callable_run token ctx; clone via outer? Use a fresh
                    // run start token ctx from outer? We cannot access outer after
                    // moving; use task token_ctx.
                    let dummy = NodeRun {
                        node_id: String::new(),
                        node_name: String::new(),
                        token_ctx: task.token_ctx.clone(),
                        pure: false,
                        input_bindings: Vec::new(),
                        input_values: Vec::new(),
                        next_input: 0,
                        invocation: 0,
                        started: Instant::now(),
                        recorded: false,
                    };
                    let mut dummy = dummy;
                    self.start_pure_evaluation_for_callable(task, &mut dummy, &source_id, outer)?;
                    return Ok(());
                }
            }
        }
        let inputs2: Vec<RuntimeValue> = bindings
            .iter()
            .map(|binding| {
                values
                    .get(binding.ordinal)
                    .and_then(|value| value.clone())
                    .ok_or_else(|| {
                        ExecutionError::new(format!(
                            "callable input '{}' of node '{}' is not connected and has no default",
                            binding.name, target_node.id
                        ))
                    })
            })
            .collect::<Result<_, _>>()?;
        let queue_ref = self
            .pending_queue_targets
            .remove(&task.id)
            .ok_or_else(|| ExecutionError::new("internal error: missing queue target"))?;
        let _ = inputs;
        self.finish_queue_add_with_snapshot(
            task,
            &mut run,
            &target_node,
            callable,
            inputs2,
            queue_ref,
        )
    }

    fn finish_queue_add_with_snapshot(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        _target: &BoundNode,
        callable: CallableRefValue,
        inputs: Vec<RuntimeValue>,
        queue_ref: QueueRef,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let node = self.activation_node(activation_id, &run.node_id)?;
        let job_id = self.next_job_id();
        self.jobs.insert(
            job_id,
            JobState {
                done: false,
                value: None,
                error: None,
                consumed: false,
            },
        );
        let queued_id = self.next_queued_callable_id();
        self.queued_callables.insert(
            queued_id,
            QueuedCallable {
                target_id: callable.target_id.clone(),
                inputs,
                job_id,
                activation_id: callable.activation_id,
            },
        );
        let (_state, length, _revision, closed, capacity, on_full) =
            self.queue_snapshot(&queue_ref)?;
        let will_wait = length >= capacity && on_full == "wait" && !closed;
        if closed || (length >= capacity && on_full != "wait") {
            let message = if closed {
                "queue is closed".to_string()
            } else {
                "queue is full".to_string()
            };
            if let Some(job) = self.jobs.get_mut(&job_id) {
                job.done = true;
                job.error = Some(message.clone());
            }
            let context = self.activation_ref(activation_id)?.instance_path.clone();
            let details = self.queue_details(&queue_ref, "add", Some(&message))?;
            self.trace.emit(
                "queue_changed",
                &context,
                Some(&node.id),
                Some(&node.name),
                None,
                Vec::new(),
                Vec::new(),
                None,
                details,
            );
            return self.queue_add_failure(task, run, &node, Some(job_id), &message);
        }
        if will_wait {
            let context = self.activation_ref(activation_id)?.instance_path.clone();
            let mut details = details_from(vec![(
                "reason",
                serde_json::Value::String("queue_add".to_string()),
            )]);
            for (key, value) in self.queue_details(&queue_ref, "add", None)? {
                details.insert(key, value);
            }
            self.trace.emit(
                "activation_suspended",
                &context,
                Some(&node.id),
                Some(&node.name),
                None,
                Vec::new(),
                Vec::new(),
                None,
                details,
            );
            task.stack.push(Frame::QueueAddWait {
                run: run.clone(),
                queue_ref: queue_ref.clone(),
                queued_id,
                job_id,
                suspended: true,
            });
            task.waiting = Some(WaitKind::QueueAdd(queue_ref));
            return Ok(());
        }
        self.add_to_queue(&queue_ref, queued_id)?;
        self.wake_queue(&queue_ref);
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let mut details = self.queue_details(&queue_ref, "add", None)?;
        details.insert(
            "callableTargetId".to_string(),
            serde_json::Value::String(callable.target_id.clone()),
        );
        self.trace.emit(
            "queue_changed",
            &context,
            Some(&node.id),
            Some(&node.name),
            None,
            Vec::new(),
            Vec::new(),
            None,
            details,
        );
        let job_value = RuntimeValue::Job(job_id);
        let cache = self.store_outputs_cache(activation_id, &node, Some(&[job_value.clone()]), None)?;
        self.record_for_run(run, activation_id, &[], &[job_value], None)?;
        self.commit_outputs_pure(activation_id, task, &node, cache, false, &task.scope.clone())?;
        let scope = self.last_committed_scope.take();
        if let Some(scope) = scope {
            task.scope = scope;
        }
        self.emit_tokens(task, &node.id, &node.name, &[0], &run.token_ctx)
    }

    fn add_to_queue(&mut self, queue_ref: &QueueRef, queued_id: u64) -> Result<(), ExecutionError> {
        let activation = self.activation_mut(queue_ref.activation_id)?;
        let Some(Variable::Queue(queue)) = activation.variables.get_mut(&queue_ref.name) else {
            return Err(ExecutionError::new(format!(
                "graph variable '{}' is not a queue",
                queue_ref.name
            )));
        };
        queue.items.push_back(queued_id);
        queue.revision += 1;
        Ok(())
    }

    fn queue_add_failure(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        _job_id: Option<u64>,
        message: &str,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let error_value = RuntimeValue::Canonical(CanonicalValue::String(message.to_string()));
        let cache = self.store_outputs_cache(activation_id, node, None, Some(error_value))?;
        self.record_for_run(run, activation_id, &[], &[], Some(message.to_string()))?;
        self.commit_outputs_pure(activation_id, task, node, cache, false, &task.scope.clone())?;
        let scope = self.last_committed_scope.take();
        if let Some(scope) = scope {
            task.scope = scope;
        }
        let port = self.error_exec_port(activation_id, &node.id)?;
        self.emit_tokens(task, &node.id, &node.name, &[port], &run.token_ctx)
    }

    fn handle_queue_add_wait(
        &mut self,
        task: &mut Task,
        mut run: NodeRun,
        queue_ref: QueueRef,
        queued_id: u64,
        job_id: u64,
        suspended: bool,
    ) -> Result<(), ExecutionError> {
        let (_state, length, _revision, closed, capacity, on_full) =
            self.queue_snapshot(&queue_ref)?;
        if closed || (length >= capacity && on_full != "wait") {
            let message = if closed {
                "queue is closed"
            } else {
                "queue is full"
            }
            .to_string();
            let activation_id = task.activation_id;
            let node = self.activation_node(activation_id, &run.node_id)?;
            if suspended {
                let context = self.activation_ref(activation_id)?.instance_path.clone();
                let mut details = details_from(vec![(
                    "reason",
                    serde_json::Value::String("queue_add".to_string()),
                )]);
                for (key, value) in self.queue_details(&queue_ref, "add", None)? {
                    details.insert(key, value);
                }
                self.trace.emit(
                    "activation_resumed",
                    &context,
                    Some(&node.id),
                    Some(&node.name),
                    None,
                    Vec::new(),
                    Vec::new(),
                    None,
                    details,
                );
            }
            if let Some(job) = self.jobs.get_mut(&job_id) {
                job.done = true;
                job.error = Some(message.clone());
            }
            let context = self.activation_ref(activation_id)?.instance_path.clone();
            let details = self.queue_details(&queue_ref, "add", Some(&message))?;
            self.trace.emit(
                "queue_changed",
                &context,
                Some(&node.id),
                Some(&node.name),
                None,
                Vec::new(),
                Vec::new(),
                None,
                details,
            );
            return self.queue_add_failure(task, &mut run, &node, Some(job_id), &message);
        }
        if length >= capacity && on_full == "wait" {
            task.stack.push(Frame::QueueAddWait {
                run,
                queue_ref: queue_ref.clone(),
                queued_id,
                job_id,
                suspended,
            });
            task.waiting = Some(WaitKind::QueueAdd(queue_ref));
            return Ok(());
        }
        self.add_to_queue(&queue_ref, queued_id)?;
        self.wake_queue(&queue_ref);
        let activation_id = task.activation_id;
        let node = self.activation_node(activation_id, &run.node_id)?;
        if suspended {
            let context = self.activation_ref(activation_id)?.instance_path.clone();
            let mut details = details_from(vec![(
                "reason",
                serde_json::Value::String("queue_add".to_string()),
            )]);
            for (key, value) in self.queue_details(&queue_ref, "add", None)? {
                details.insert(key, value);
            }
            self.trace.emit(
                "activation_resumed",
                &context,
                Some(&node.id),
                Some(&node.name),
                None,
                Vec::new(),
                Vec::new(),
                None,
                details,
            );
        }
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let details = self.queue_details(&queue_ref, "add", None)?;
        self.trace.emit(
            "queue_changed",
            &context,
            Some(&node.id),
            Some(&node.name),
            None,
            Vec::new(),
            Vec::new(),
            None,
            details,
        );
        let job_value = RuntimeValue::Job(job_id);
        let cache = self.store_outputs_cache(activation_id, &node, Some(&[job_value.clone()]), None)?;
        self.record_for_run(&mut run, activation_id, &[], &[job_value], None)?;
        self.commit_outputs_pure(activation_id, task, &node, cache, false, &task.scope.clone())?;
        let scope = self.last_committed_scope.take();
        if let Some(scope) = scope {
            task.scope = scope;
        }
        self.emit_tokens(task, &node.id, &node.name, &[0], &run.token_ctx)
    }

    fn execute_queue_pop(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let queue_ref = self.require_queue_input(activation_id, node, &inputs, "queue")?;
        let popped = {
            let activation = self.activation_mut(queue_ref.activation_id)?;
            let Some(Variable::Queue(queue)) = activation.variables.get_mut(&queue_ref.name) else {
                return Err(ExecutionError::new(format!(
                    "graph variable '{}' is not a queue",
                    queue_ref.name
                )));
            };
            let item = queue.items.pop_front();
            if item.is_some() {
                queue.revision += 1;
            }
            item
        };
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let Some(item) = popped else {
            let message = "queue is empty".to_string();
            let details = self.queue_details(&queue_ref, "pop", Some(&message))?;
            self.trace.emit(
                "queue_changed",
                &context,
                Some(&node.id),
                Some(&node.name),
                None,
                Vec::new(),
                Vec::new(),
                None,
                details,
            );
            return self.queue_add_failure(task, run, node, None, &message);
        };
        let target_id = self
            .queued_callables
            .get(&item)
            .map(|callable| callable.target_id.clone());
        let mut details = self.queue_details(&queue_ref, "pop", None)?;
        if let Some(target_id) = target_id {
            details.insert(
                "callableTargetId".to_string(),
                serde_json::Value::String(target_id),
            );
        }
        self.trace.emit(
            "queue_changed",
            &context,
            Some(&node.id),
            Some(&node.name),
            None,
            Vec::new(),
            Vec::new(),
            None,
            details,
        );
        self.wake_queue(&queue_ref);
        let value = RuntimeValue::QueuedCallable(item);
        let cache = self.store_outputs_cache(activation_id, node, Some(&[value.clone()]), None)?;
        self.record_for_run(run, activation_id, &[], &[value], None)?;
        self.commit_outputs_pure(activation_id, task, node, cache, false, &task.scope.clone())?;
        let scope = self.last_committed_scope.take();
        if let Some(scope) = scope {
            task.scope = scope;
        }
        self.emit_tokens(task, &node.id, &node.name, &[0], &run.token_ctx)
    }

    fn execute_queue_close(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let queue_ref = self.require_queue_input(activation_id, node, &inputs, "queue")?;
        {
            let activation = self.activation_mut(queue_ref.activation_id)?;
            let Some(Variable::Queue(queue)) = activation.variables.get_mut(&queue_ref.name) else {
                return Err(ExecutionError::new(format!(
                    "graph variable '{}' is not a queue",
                    queue_ref.name
                )));
            };
            if !queue.closed {
                queue.closed = true;
                queue.revision += 1;
            }
        }
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let details = self.queue_details(&queue_ref, "close", None)?;
        self.trace.emit(
            "queue_changed",
            &context,
            Some(&node.id),
            Some(&node.name),
            None,
            Vec::new(),
            Vec::new(),
            None,
            details,
        );
        self.wake_queue(&queue_ref);
        let cache = self.store_outputs_cache(activation_id, node, Some(&[]), None)?;
        self.record_for_run(run, activation_id, &[], &[], None)?;
        self.commit_outputs_pure(activation_id, task, node, cache, false, &task.scope.clone())?;
        let scope = self.last_committed_scope.take();
        if let Some(scope) = scope {
            task.scope = scope;
        }
        self.emit_tokens(task, &node.id, &node.name, &[0], &run.token_ctx)
    }

    fn execute_queue_wait_start(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let queue_ref = self.require_queue_input(activation_id, node, &inputs, "queue")?;
        let (state, length, _revision, closed, _capacity, _on_full) =
            self.queue_snapshot(&queue_ref)?;
        if state == "empty" && !closed {
            let context = self.activation_ref(activation_id)?.instance_path.clone();
            let mut details = details_from(vec![(
                "reason",
                serde_json::Value::String("queue_wait".to_string()),
            )]);
            for (key, value) in self.queue_details(&queue_ref, "wait", None)? {
                details.insert(key, value);
            }
            self.trace.emit(
                "activation_suspended",
                &context,
                Some(&node.id),
                Some(&node.name),
                None,
                Vec::new(),
                Vec::new(),
                None,
                details,
            );
            let _ = length;
            task.stack.push(Frame::QueueWait {
                run: run.clone(),
                queue_ref: queue_ref.clone(),
            });
            task.waiting = Some(WaitKind::QueueWait(queue_ref));
            return Ok(());
        }
        self.finish_queue_wait(task, run, &node, queue_ref, false)
    }

    fn handle_queue_wait(
        &mut self,
        task: &mut Task,
        mut run: NodeRun,
        queue_ref: QueueRef,
    ) -> Result<(), ExecutionError> {
        let (state, _length, _revision, closed, _capacity, _on_full) =
            self.queue_snapshot(&queue_ref)?;
        if state == "empty" && !closed {
            task.stack.push(Frame::QueueWait {
                run,
                queue_ref: queue_ref.clone(),
            });
            task.waiting = Some(WaitKind::QueueWait(queue_ref));
            return Ok(());
        }
        let node = self.activation_node(task.activation_id, &run.node_id)?;
        self.finish_queue_wait(task, &mut run, &node, queue_ref, true)
    }

    fn finish_queue_wait(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        queue_ref: QueueRef,
        was_suspended: bool,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let (state, length, revision, _closed, _capacity, _on_full) =
            self.queue_snapshot(&queue_ref)?;
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        if was_suspended {
            let mut details = details_from(vec![(
                "reason",
                serde_json::Value::String("queue_wait".to_string()),
            )]);
            for (key, value) in self.queue_details(&queue_ref, "wait", None)? {
                details.insert(key, value);
            }
            self.trace.emit(
                "activation_resumed",
                &context,
                Some(&node.id),
                Some(&node.name),
                None,
                Vec::new(),
                Vec::new(),
                None,
                details,
            );
        }
        let details = self.queue_details(&queue_ref, "wait", None)?;
        self.trace.emit(
            "queue_waited",
            &context,
            Some(&node.id),
            Some(&node.name),
            None,
            Vec::new(),
            Vec::new(),
            None,
            details,
        );
        let outputs = vec![
            RuntimeValue::Canonical(CanonicalValue::String(state)),
            RuntimeValue::Canonical(CanonicalValue::Int(length as i64)),
            RuntimeValue::Canonical(CanonicalValue::Int(revision as i64)),
        ];
        let cache = self.store_outputs_cache(activation_id, node, Some(&outputs), None)?;
        self.record_for_run(run, activation_id, &[], &outputs, None)?;
        self.commit_outputs_pure(activation_id, task, node, cache, false, &task.scope.clone())?;
        let scope = self.last_committed_scope.take();
        if let Some(scope) = scope {
            task.scope = scope;
        }
        self.emit_tokens(task, &node.id, &node.name, &[0], &run.token_ctx)
    }

    fn execute_activation_builtin(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let queue_ref = self.require_queue_input(activation_id, node, &inputs, "queue")?;
        let (state, length, revision, closed, _capacity, _on_full) =
            self.queue_snapshot(&queue_ref)?;
        let port = if length > 0 {
            0
        } else if closed {
            2
        } else {
            1
        };
        let outputs = vec![
            RuntimeValue::Canonical(CanonicalValue::String(state)),
            RuntimeValue::Canonical(CanonicalValue::Int(length as i64)),
            RuntimeValue::Canonical(CanonicalValue::Int(revision as i64)),
        ];
        let cache = self.store_outputs_cache(activation_id, node, Some(&outputs), None)?;
        self.record_for_run(run, activation_id, &[], &outputs, None)?;
        self.commit_outputs_pure(activation_id, task, node, cache, false, &task.scope.clone())?;
        let scope = self.last_committed_scope.take();
        if let Some(scope) = scope {
            task.scope = scope;
        }
        self.emit_tokens(task, &node.id, &node.name, &[port], &run.token_ctx)
    }

    fn execute_await_start(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let job_id = self.require_job_input(node, &inputs, "job")?;
        let Some(job) = self.jobs.get_mut(&job_id) else {
            return Err(ExecutionError::new(format!(
                "await node '{}' expected a job handle",
                node.id
            ))
            .with_node(Some(node.id.clone()), Some(node.name.clone())));
        };
        if job.consumed {
            return Err(ExecutionError::new(format!(
                "await node '{}' cannot consume a job handle that was already awaited; a job may be awaited at most once",
                node.id
            ))
            .with_node(Some(node.id.clone()), Some(node.name.clone())));
        }
        job.consumed = true;
        if !job.done {
            let context = self.activation_ref(activation_id)?.instance_path.clone();
            let details = details_from(vec![(
                "reason",
                serde_json::Value::String("await".to_string()),
            )]);
            self.trace.emit(
                "activation_suspended",
                &context,
                Some(&node.id),
                Some(&node.name),
                None,
                Vec::new(),
                Vec::new(),
                None,
                details,
            );
            task.stack.push(Frame::AwaitWait {
                run: run.clone(),
                job_id,
                suspended: true,
            });
            task.waiting = Some(WaitKind::Job(job_id));
            return Ok(());
        }
        let node_clone = node.clone();
        self.finish_await(task, run, &node_clone, job_id, false)
    }

    fn handle_await_wait(
        &mut self,
        task: &mut Task,
        mut run: NodeRun,
        job_id: u64,
        suspended: bool,
    ) -> Result<(), ExecutionError> {
        if !self.jobs.get(&job_id).map(|job| job.done).unwrap_or(true) {
            task.stack.push(Frame::AwaitWait {
                run,
                job_id,
                suspended,
            });
            task.waiting = Some(WaitKind::Job(job_id));
            return Ok(());
        }
        let node = self.activation_node(task.activation_id, &run.node_id)?;
        self.finish_await(task, &mut run, &node, job_id, suspended)
    }

    fn finish_await(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        job_id: u64,
        was_suspended: bool,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        if was_suspended {
            let details = details_from(vec![(
                "reason",
                serde_json::Value::String("await".to_string()),
            )]);
            self.trace.emit(
                "activation_resumed",
                &context,
                Some(&node.id),
                Some(&node.name),
                None,
                Vec::new(),
                Vec::new(),
                None,
                details,
            );
        }
        let job = self.jobs.get(&job_id).cloned().unwrap_or(JobState {
            done: true,
            value: None,
            error: Some("job is unavailable".to_string()),
            consumed: true,
        });
        if let Some(error) = job.error {
            let outputs = vec![
                RuntimeValue::Canonical(CanonicalValue::Null),
                RuntimeValue::Canonical(CanonicalValue::String(error.clone())),
            ];
            let cache = self.store_outputs_cache(activation_id, node, Some(&outputs), None)?;
            self.record_for_run(run, activation_id, &[], &[], Some(error))?;
            self.commit_outputs_pure(activation_id, task, node, cache, false, &task.scope.clone())?;
            let scope = self.last_committed_scope.take();
            if let Some(scope) = scope {
                task.scope = scope;
            }
            return self.emit_tokens(task, &node.id, &node.name, &[1], &run.token_ctx);
        }
        let value = job.value.unwrap_or(CanonicalValue::Null);
        let value = RuntimeValue::Canonical(value);
        let outputs = vec![value.clone(), RuntimeValue::Canonical(CanonicalValue::Null)];
        let cache = self.store_outputs_cache(activation_id, node, Some(&outputs), None)?;
        self.record_for_run(run, activation_id, &[], &[value], None)?;
        self.commit_outputs_pure(activation_id, task, node, cache, false, &task.scope.clone())?;
        let scope = self.last_committed_scope.take();
        if let Some(scope) = scope {
            task.scope = scope;
        }
        self.emit_tokens(task, &node.id, &node.name, &[0], &run.token_ctx)
    }

    fn execute_callable_runner(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let mut bindings = node.data_inputs.clone();
        bindings.sort_by_key(|binding| binding.ordinal);
        let Some(index) = bindings.iter().position(|binding| binding.name == "callable") else {
            return Err(ExecutionError::new(format!(
                "node '{}' ({}) is missing required input 'callable'",
                node.id, node.name
            )));
        };
        let Some(value) = inputs.get(index).cloned() else {
            return Err(ExecutionError::new(format!(
                "node '{}' ({}) is missing required input 'callable'",
                node.id, node.name
            )));
        };
        let RuntimeValue::QueuedCallable(queued_id) = value else {
            return Err(ExecutionError::new(format!(
                "callable_runner node '{}' expected a queued callable",
                node.id
            ))
            .with_node(Some(node.id.clone()), Some(node.name.clone())));
        };
        let Some(item) = self.queued_callables.get(&queued_id).cloned() else {
            return Err(ExecutionError::new(format!(
                "queued callable {queued_id} is unavailable"
            )));
        };
        let target_node = match self.activation_node(item.activation_id, &item.target_id) {
            Ok(node) => node,
            Err(error) => {
                self.finish_callable_runner_error(task, run, &node, &error.message, item.job_id)?;
                return Ok(());
            }
        };
        if target_node.definition.is_none() {
            self.finish_callable_runner_error(
                task,
                run,
                &node,
                &format!("node '{}' ({}) is not callable", target_node.id, target_node.name),
                item.job_id,
            )?;
            return Ok(());
        }
        let target_activation = self.activation_ref(item.activation_id)?;
        let target_instance_path = target_activation.instance_path.clone();
        let target_invocation = {
            let activation = self.activation_mut(item.activation_id)?;
            let count = activation
                .node_invocations
                .get(&target_node.id)
                .copied()
                .unwrap_or(0)
                + 1;
            activation.node_invocations.insert(target_node.id.clone(), count);
            count
        };
        let target_details = details_from(vec![(
            "invocation",
            serde_json::Value::from(target_invocation),
        )]);
        if target_invocation > 1 {
            self.emit_trace(
                "loop_iteration",
                &target_instance_path,
                Some(&target_node.id),
                Some(&target_node.name),
                None,
                &[],
                &[],
                None,
                target_details.clone(),
            );
        }
        self.emit_trace(
            "node_started",
            &target_instance_path,
            Some(&target_node.id),
            Some(&target_node.name),
            None,
            &[],
            &[],
            None,
            target_details,
        );
        let started = Instant::now();
        if target_node.is_graph() {
            let Some(subgraph) = target_node.subgraph.clone() else {
                self.finish_callable_runner_error(
                    task,
                    run,
                    &node,
                    &format!(
                        "graph node '{}' ({}) has no resolved inner graph",
                        target_node.id, target_node.name
                    ),
                    item.job_id,
                )?;
                return Ok(());
            };
            let child_counter = {
                let activation = self.activation_mut(item.activation_id)?;
                activation.child_counter += 1;
                activation.child_counter
            };
            let child_path = format!(
                "{target_instance_path}/{}:{}",
                target_node.id, child_counter
            );
            let entrypoint = self.activation_ref(item.activation_id)?.entrypoint.clone();
            let child_id = match self.create_activation(ActivationSeed {
                graph: subgraph,
                parent_id: Some(item.activation_id),
                instance_path: child_path,
                entrypoint,
                register_signals: true,
                listener_mode: false,
                inputs: item.inputs.clone(),
                listener: None,
            }) {
                Ok(id) => id,
                Err(error) => {
                    self.trace_node_failure_plain(
                        item.activation_id,
                        &target_node.id,
                        &target_node.name,
                        &error.message,
                        target_invocation,
                        started.elapsed().as_secs_f64() * 1000.0,
                    )?;
                    self.finish_callable_runner_error(
                        task,
                        run,
                        &node,
                        &error.message,
                        item.job_id,
                    )?;
                    return Ok(());
                }
            };
            task.stack.push(Frame::GraphWait {
                run: run.clone(),
                child_id,
                inputs: item.inputs.clone(),
                kind: GraphWaitKind::CallableTarget {
                    target_id: target_node.id.clone(),
                    target_name: target_node.name.clone(),
                    target_activation_id: item.activation_id,
                    job_id: item.job_id,
                    target_inputs: item.inputs.clone(),
                    invocation: target_invocation,
                    started,
                    callable_runner_run: run.clone(),
                    target_instance_path: target_instance_path.clone(),
                },
            });
            task.waiting = Some(WaitKind::Child(child_id));
            return Ok(());
        }
        let definition = target_node.definition.clone().unwrap();
        let deadline = self.deadline;
        let invocation_id = self.submit_invocation(
            definition,
            item.inputs.clone(),
            task.id,
            activation_id,
            &target_node.id,
            &target_node.name,
            deadline,
        )?;
        task.stack.push(Frame::ScriptWait {
            run: run.clone(),
            invocation_id,
            inputs: item.inputs.clone(),
            kind: ScriptWaitKind::CallableTarget {
                target_id: target_node.id.clone(),
                target_name: target_node.name.clone(),
                target_activation_id: item.activation_id,
                job_id: item.job_id,
                target_inputs: item.inputs.clone(),
                invocation: target_invocation,
                started,
                callable_runner_run: run.clone(),
                target_instance_path: target_instance_path.clone(),
            },
        });
        task.waiting = Some(WaitKind::Invocation(invocation_id));
        Ok(())
    }

    fn finish_callable_runner_error(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        message: &str,
        job_id: u64,
    ) -> Result<(), ExecutionError> {
        if let Some(job) = self.jobs.get_mut(&job_id) {
            if !job.done {
                job.done = true;
                job.error = Some(message.to_string());
            }
        }
        self.wake_jobs(job_id);
        self.record_for_run(run, task.activation_id, &[], &[], Some(message.to_string()))?;
        let ports = self.ordered_normal_exec_ports(task.activation_id, &node.id)?;
        self.emit_tokens(task, &node.id, &node.name, &ports, &run.token_ctx)
    }

    fn execute_emit_start(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        if node.signal_unresolved || node.signal_key.is_none() {
            return Err(ExecutionError::new(format!(
                "unresolved signal '{}' on emit node '{}' ({}) cannot be fired in this activation",
                node.event_name
                    .clone()
                    .or_else(|| node.signal_id.clone())
                    .unwrap_or_default(),
                node.id,
                node.name
            ))
            .with_node(Some(node.id.clone()), Some(node.name.clone())));
        }
        let key = node.signal_key.clone().unwrap();
        if !self.signals.contains_key(&key) {
            return Err(ExecutionError::new(format!(
                "signal '{}' on emit node '{}' ({}) is not registered in this activation scope",
                node.event_name.clone().unwrap_or_else(|| key.clone()),
                node.id,
                node.name
            ))
            .with_node(Some(node.id.clone()), Some(node.name.clone())));
        }
        self.record_for_run(run, activation_id, &inputs, &[], None)?;
        let targets = self.signal_channel_snapshot(&key);
        if targets.is_empty() {
            return self.emit_tokens(task, &node.id, &node.name, &[0], &run.token_ctx);
        }
        let snapshots: Vec<Vec<RuntimeValue>> = targets
            .iter()
            .map(|_| {
                inputs
                    .iter()
                    .map(|value| match value {
                        RuntimeValue::Canonical(canonical) => {
                            RuntimeValue::Canonical(canonical.clone())
                        }
                        other => other.clone(),
                    })
                    .collect()
            })
            .collect();
        let mode = node.event_mode.clone().unwrap_or_else(|| "sequence".to_string());
        let mut frame = Frame::EmitWait {
            run: run.clone(),
            ctx: run.token_ctx.clone(),
            mode: mode.clone(),
            snapshots,
            targets,
            next_index: 0,
            pending: Vec::new(),
            outcomes: BTreeMap::new(),
            suspended: false,
        };
        if let Frame::EmitWait {
            snapshots,
            targets,
            next_index,
            pending,
            ..
        } = &mut frame
        {
            if mode == "parallel" && targets.len() > 1 {
                for index in 0..targets.len() {
                    let target = targets[index].clone();
                    let snapshot = snapshots[index].clone();
                    let child_id = self.spawn_listener_activation(activation_id, &target, snapshot)?;
                    pending.push((index, child_id));
                }
                *next_index = targets.len();
            } else {
                let target = targets[0].clone();
                let snapshot = snapshots[0].clone();
                let child_id = self.spawn_listener_activation(activation_id, &target, snapshot)?;
                pending.push((0, child_id));
                *next_index = 1;
            }
        }
        task.stack.push(frame);
        task.waiting = Some(WaitKind::AnyChild);
        Ok(())
    }

    fn spawn_listener_activation(
        &mut self,
        emitter_activation: u64,
        target: &ListenerTarget,
        values: Vec<RuntimeValue>,
    ) -> Result<u64, ExecutionError> {
        let graph = self
            .activation_ref(target.owner_activation_id)?
            .graph
            .clone();
        let child_counter = {
            let activation = self.activation_mut(target.owner_activation_id)?;
            activation.child_counter += 1;
            activation.child_counter
        };
        let _ = child_counter;
        let instance_path = format!(
            "{}/listener:{}",
            target.instance_path, target.listener_id
        );
        let child_id = self.create_activation(ActivationSeed {
            graph,
            parent_id: Some(emitter_activation),
            instance_path,
            entrypoint: "listener".to_string(),
            register_signals: false,
            listener_mode: true,
            inputs: Vec::new(),
            listener: Some((target.listener_id.clone(), values)),
        })?;
        Ok(child_id)
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_emit_wait(
        &mut self,
        task: &mut Task,
        run: NodeRun,
        ctx: TokenContext,
        mode: String,
        snapshots: Vec<Vec<RuntimeValue>>,
        targets: Vec<ListenerTarget>,
        next_index: usize,
        pending: Vec<(usize, u64)>,
        outcomes: BTreeMap<usize, Result<Vec<ExecutionRecord>, ExecutionError>>,
        suspended: bool,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let mut pending = pending;
        let mut outcomes = outcomes;
        let mut still_pending = Vec::new();
        for (index, child_id) in pending.drain(..) {
            let status = self
                .activations
                .get(&child_id)
                .map(|activation| activation.status.clone());
            match status {
                Some(ActivationStatus::Returned { .. }) => {
                    let records = self
                        .activations
                        .get(&child_id)
                        .map(|activation| activation.records.clone())
                        .unwrap_or_default();
                    outcomes.insert(index, Ok(records));
                }
                Some(ActivationStatus::Failed(error)) => {
                    outcomes.insert(index, Err(error));
                }
                Some(ActivationStatus::Cancelled) => {
                    outcomes.insert(
                        index,
                        Err(ExecutionError::new("listener activation was cancelled")),
                    );
                }
                Some(ActivationStatus::Active) | None => {
                    still_pending.push((index, child_id));
                }
            }
        }
        if !still_pending.is_empty() {
            task.stack.push(Frame::EmitWait {
                run,
                ctx,
                mode,
                snapshots,
                targets,
                next_index,
                pending: still_pending,
                outcomes,
                suspended,
            });
            task.waiting = Some(WaitKind::AnyChild);
            return Ok(());
        }
        if mode != "parallel" || targets.len() <= 1 {
            if let Some(Err(error)) = outcomes.values().next() {
                return Err(error.clone());
            }
            if let Some(Ok(records)) = outcomes.values().next() {
                self.activation_mut(activation_id)?.records.extend(records.clone());
            }
            let node = self.activation_node(activation_id, &run.node_id)?;
            if next_index < targets.len() {
                let target = targets[next_index].clone();
                let snapshot = snapshots[next_index].clone();
                let child_id = self.spawn_listener_activation(activation_id, &target, snapshot)?;
                task.stack.push(Frame::EmitWait {
                    run,
                    ctx,
                    mode,
                    snapshots,
                    targets,
                    next_index: next_index + 1,
                    pending: vec![(next_index, child_id)],
                    outcomes: BTreeMap::new(),
                    suspended,
                });
                task.waiting = Some(WaitKind::Child(child_id));
                return Ok(());
            }
            return self.emit_tokens(task, &node.id, &node.name, &[0], &ctx);
        }
        // Parallel: append records in target order and report first error.
        for index in 0..targets.len() {
            if let Some(outcome) = outcomes.remove(&index) {
                match outcome {
                    Ok(records) => {
                        self.activation_mut(activation_id)?.records.extend(records);
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        let node = self.activation_node(activation_id, &run.node_id)?;
        self.emit_tokens(task, &node.id, &node.name, &[0], &ctx)
    }

    fn handle_sequence_next(
        &mut self,
        task: &mut Task,
        node_id: String,
        ctx: TokenContext,
        wires: Vec<(usize, BoundWire)>,
        next_index: usize,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        if next_index >= wires.len() {
            return Ok(());
        }
        let (port, wire) = wires[next_index].clone();
        let _ = port;
        let node = self.activation_node(activation_id, &node_id)?;
        self.emit_edge_fired(activation_id, &node.id, &node.name, &wire, &ctx)?;
        task.stack.push(Frame::SequenceNext {
            node_id,
            ctx: ctx.clone(),
            wires,
            next_index: next_index + 1,
        });
        task.stack.push(Frame::Token {
            node_id: wire.target_node_id.clone(),
            input_port: wire.target_port,
            ctx,
        });
        Ok(())
    }

    fn execute_fork(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let region_id = self.next_region_id();
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let region_string = format!("{context}:fork:{}:{region_id}", node.id);
        let branch_wires = self.ordered_exec_wires(activation_id, &node.id, false)?;
        let expected_branches = node.exec_outputs.len();
        let base_scope = task.scope.clone();
        let parent_context = run.token_ctx.clone();
        let trace_branch_count = branch_wires.len();
        let regions_by_task = {
            let activation = self.activation_mut(activation_id)?;
            activation.regions_by_task.insert(task.id, region_id);
            activation
                .regions
                .insert(
                    region_id,
                    ForkRegion {
                        id: region_id,
                        fork_node_id: node.id.clone(),
                        fork_node_name: node.name.clone(),
                        parent_task_id: task.id,
                        parent_context: parent_context.clone(),
                        base_scope: base_scope.clone(),
                        expected_branches,
                        branch_tasks: Vec::new(),
                        branches_remaining: branch_wires.len(),
                        arrivals: BTreeMap::new(),
                        variable_writers: HashMap::new(),
                        warned_variables: BTreeSet::new(),
                    },
                );
            activation.regions_by_task.get(&task.id).copied()
        };
        let _ = regions_by_task;
        let details = details_from(vec![
            (
                "regionId",
                serde_json::Value::String(region_string.clone()),
            ),
            ("branches", serde_json::Value::from(trace_branch_count)),
            (
                "declaredBranches",
                serde_json::Value::from(expected_branches),
            ),
        ]);
        self.trace.emit(
            "fork_started",
            &context,
            Some(&node.id),
            Some(&node.name),
            None,
            Vec::new(),
            Vec::new(),
            None,
            details,
        );
        self.record_for_run(run, activation_id, &[], &[], None)?;
        for (port, wire) in branch_wires {
            let branch_task_id = self.next_task_id();
            let branch_scope = self.alloc_child_scope(&base_scope);
            let branch_ctx = TokenContext {
                region_id: Some(region_id),
            };
            let details = details_from(vec![
                (
                    "regionId",
                    serde_json::Value::String(region_string.clone()),
                ),
                ("branchIndex", serde_json::Value::from(port)),
                (
                    "targetNodeId",
                    serde_json::Value::String(wire.target_node_id.clone()),
                ),
            ]);
            self.trace.emit(
                "fork_branch_started",
                &context,
                Some(&node.id),
                Some(&node.name),
                None,
                Vec::new(),
                Vec::new(),
                None,
                details,
            );
            self.emit_edge_fired(activation_id, &node.id, &node.name, &wire, &branch_ctx)?;
            let branch_task = Task {
                id: branch_task_id,
                activation_id,
                instance_path: context.clone(),
                scope: branch_scope,
                token_ctx: branch_ctx,
                branch_index: Some(port),
                stack: vec![Frame::Token {
                    node_id: wire.target_node_id.clone(),
                    input_port: wire.target_port,
                    ctx: TokenContext {
                        region_id: Some(region_id),
                    },
                }],
                pure_stack: Vec::new(),
                waiting: None,
                done: false,
                branch_joined: false,
                branch_fork_node_id: Some(node.id.clone()),
                branch_fork_node_name: Some(node.name.clone()),
                branch_target_node: Some(wire.target_node_id.clone()),
            };
            self.tasks.insert(branch_task_id, branch_task);
            self.ready.push_back(branch_task_id);
            if let Some(region) = self
                .activations
                .get_mut(&activation_id)
                .and_then(|activation| activation.regions.get_mut(&region_id))
            {
                region.branch_tasks.push(branch_task_id);
            }
        }
        if trace_branch_count == 0 {
            let _ = self.finalize_region(activation_id, region_id)?;
            task.done = true;
            return Ok(());
        }
        task.waiting = Some(WaitKind::Region(region_id));
        Ok(())
    }

    // Fields used by `execute` only (kept outside constructor to keep the
    // constructor compact).
    fn set_root_inputs(&mut self, graph: Arc<BoundGraph>, inputs: Vec<CanonicalValue>) {
        self.root_graph = Some(graph);
        self.root_inputs = Some(inputs);
    }
}

// Extra fields injected on Scheduler via a second impl block are not possible
// in Rust; the fields are declared below by extending the struct definition
// through a textual include-free approach. See `SchedulerExt` fields.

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
    ExecutionError::new(format!(
        "data output '{}' of node '{}' ({}) is unavailable",
        name, source.id, source.name
    ))
    .with_node(Some(source.id.clone()), Some(source.name.clone()))
}

fn node_runtime_message(error: &NodeRuntimeError) -> String {
    match error.kind {
        NodeErrorKind::Payload => error.message.clone(),
        _ => error.message.clone(),
    }
}

fn node_error_parts(error: &NodeRuntimeError, _node: &BoundNode) -> (String, String, Option<String>, bool) {
    let message = node_runtime_message(error);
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
    let route = matches!(
        error.kind,
        NodeErrorKind::Invocation | NodeErrorKind::Payload
    );
    (message, original_type, error.stack.clone(), route)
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

#[allow(dead_code)]
fn clone_task_placeholder(task: &Task) -> Task {
    Task {
        id: task.id,
        activation_id: task.activation_id,
        instance_path: task.instance_path.clone(),
        scope: task.scope.clone(),
        token_ctx: task.token_ctx.clone(),
        branch_index: task.branch_index,
        stack: Vec::new(),
        pure_stack: Vec::new(),
        waiting: None,
        done: false,
        branch_joined: false,
        branch_fork_node_id: None,
        branch_fork_node_name: None,
        branch_target_node: None,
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
    scheduler.execute()
}
