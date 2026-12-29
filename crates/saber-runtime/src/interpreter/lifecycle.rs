//! Scheduler construction, activation creation, and low-level lifecycle helpers.

use super::*;

impl Scheduler {
    pub(super) fn new(options: &RunOptions) -> Self {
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
            next_invocation_id: 0,
            scope_memos: HashMap::new(),
            variable_epoch: 0,
            signals: HashMap::new(),
            trace: TraceSession::new(options.trace.clone()),
            warnings: Vec::new(),
            steps: 0,
            max_steps,
            timeout: timeout_seconds,
            deadline,
            external_cancel: options.cancel.clone(),
            invocations: HashMap::new(),
            invocation_results: HashMap::new(),
            invocation_tx,
            invocation_rx,
            sessions: HashMap::new(),
            retired_sessions: HashMap::new(),
            pending_drains: HashMap::new(),
            component_outcomes: HashMap::new(),
            next_session_id: 0,
            shared_pool: Arc::new(Mutex::new(WorkerPool::new())),
            prepared_templates: Arc::new(Mutex::new(HashMap::new())),
            root_graph: None,
            root_inputs: None,
            last_committed_scope: None,
        }
    }

    pub(super) fn alloc_scope(
        &mut self,
        parent: Option<Scope>,
        overlay: BTreeMap<ScopeKey, RuntimeValue>,
    ) -> Scope {
        self.next_scope_id += 1;
        Arc::new(ScopeNode {
            id: self.next_scope_id,
            parent,
            overlay,
        })
    }

    pub(super) fn alloc_child_scope(&mut self, parent: &Scope) -> Scope {
        self.alloc_scope(Some(parent.clone()), BTreeMap::new())
    }

    pub(super) fn write_scope(
        &mut self,
        parent: &Scope,
        overlay: BTreeMap<ScopeKey, RuntimeValue>,
    ) -> Scope {
        self.alloc_scope(Some(parent.clone()), overlay)
    }

    pub(super) fn next_task_id(&mut self) -> u64 {
        self.next_task_id += 1;
        self.next_task_id
    }

    pub(super) fn next_activation_id(&mut self) -> u64 {
        self.next_activation_id += 1;
        self.next_activation_id
    }

    pub(super) fn next_region_id(&mut self) -> u64 {
        self.next_region_id += 1;
        self.next_region_id
    }

    pub(super) fn next_invocation_id(&mut self) -> u64 {
        self.next_invocation_id += 1;
        self.next_invocation_id
    }

    pub(super) fn next_session_id(&mut self) -> u64 {
        self.next_session_id += 1;
        self.next_session_id
    }

    pub(super) fn timeout_label(&self) -> String {
        let Some(value) = self.timeout else {
            return String::new();
        };
        if value.fract() == 0.0 {
            format!("{}", value as i64)
        } else {
            format!("{value}")
        }
    }

    pub(super) fn check_active(&self) -> Result<(), ExecutionError> {
        if self
            .external_cancel
            .as_ref()
            .map(|flag| flag.load(Ordering::SeqCst))
            .unwrap_or(false)
        {
            return Err(ExecutionError::from_structured(StructuredError::cancelled(
                "graph execution cancelled",
            )));
        }
        if let Some(deadline) = self.deadline {
            if Instant::now() > deadline {
                return Err(ExecutionError::from_structured(StructuredError::timeout(
                    format!("graph execution timed out after {}s", self.timeout_label()),
                )));
            }
        }
        Ok(())
    }

    pub(super) fn step_active(&mut self) -> Result<(), ExecutionError> {
        self.check_active()?;
        self.steps += 1;
        if let Some(max_steps) = self.max_steps {
            if self.steps > max_steps {
                let message =
                    format!("step limit exceeded: graph executed more than {max_steps} step(s)");
                let structured = StructuredError::invocation("graph.step_limit", message);
                return Err(ExecutionError::from_structured(structured));
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_trace(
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

    pub(super) fn emit_trace_no_values(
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

    pub(super) fn activation_ref(&self, activation_id: u64) -> Result<&Activation, ExecutionError> {
        self.activations
            .get(&activation_id)
            .ok_or_else(|| ExecutionError::new("internal error: missing activation"))
    }

    pub(super) fn activation_mut(
        &mut self,
        activation_id: u64,
    ) -> Result<&mut Activation, ExecutionError> {
        self.activations
            .get_mut(&activation_id)
            .ok_or_else(|| ExecutionError::new("internal error: missing activation"))
    }

    pub(super) fn activation_node(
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

    pub(super) fn activation_is_active(&self, activation_id: u64) -> bool {
        self.activations
            .get(&activation_id)
            .map(|activation| matches!(activation.status, ActivationStatus::Active))
            .unwrap_or(false)
    }

    pub(super) fn create_activation(
        &mut self,
        seed: ActivationSeed,
    ) -> Result<u64, ExecutionError> {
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
        let mut nominal_registry = NominalRegistry::new();
        for node in &graph.nodes {
            if let Some(definition) = &node.definition {
                for name in definition.types.names() {
                    if nominal_registry.get(name).is_none() {
                        if let Some(entry) = definition.types.get(name) {
                            let _ = nominal_registry.declare(
                                name.to_string(),
                                entry.type_params.clone(),
                                entry.decl.clone(),
                            );
                        }
                    }
                }
            }
        }
        let type_context = nominal_registry.type_context();
        let schema = saber_schema::TypeSystemIndex::shared();
        let mut variables = BTreeMap::new();
        for variable in &graph.variables {
            if variable.is_queue() {
                let element_spec = variable
                    .element_spec
                    .clone()
                    .or_else(|| {
                        variable.element_type.as_deref().and_then(|text| {
                            TypeSpec::parse_in_context(text.trim(), schema, &type_context).ok()
                        })
                    })
                    .or_else(|| {
                        TypeSpec::parse_in_context(variable.r#type.trim(), schema, &type_context)
                            .ok()
                            .and_then(|spec| spec.queue_element().cloned())
                    })
                    .unwrap_or(TypeSpec::Nominal {
                        name: "Value".to_string(),
                        args: Vec::new(),
                    });
                let element_type = variable
                    .element_type
                    .clone()
                    .unwrap_or_else(|| format_type(&element_spec));
                variables.insert(
                    variable.name.clone(),
                    Variable::Queue(QueueState {
                        capacity: variable.capacity.max(1) as usize,
                        on_full: variable.on_full.clone(),
                        element_type,
                        element_spec,
                        items: VecDeque::new(),
                        closed: false,
                        revision: 0,
                    }),
                );
            } else {
                let initial = variable.initial_value.clone().unwrap_or_else(|| {
                    default_value_for_type(&variable.r#type).unwrap_or(CanonicalValue::Null)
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
        let listener_seed = seed.listener;
        let inputs_seed = seed.inputs;
        let activation = Activation {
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
            nominal_registry,
            component_outputs: HashMap::new(),
            status: ActivationStatus::Active,
            listener_mode: seed.listener_mode,
        };
        self.activations.insert(activation_id, activation);
        if let Err(error) = self.seed_created_activation(activation_id, listener_seed, inputs_seed)
        {
            self.tasks
                .retain(|_, task| task.activation_id != activation_id);
            self.ready
                .retain(|task_id| self.tasks.contains_key(task_id));
            self.exit_signals(activation_id);
            self.activations.remove(&activation_id);
            return Err(error);
        }
        Ok(activation_id)
    }

    fn seed_created_activation(
        &mut self,
        activation_id: u64,
        listener_seed: Option<(String, Vec<RuntimeValue>)>,
        inputs_seed: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        self.enter_signals(activation_id)?;

        if let Some((listener_id, values)) = listener_seed {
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
            let instance_path = self.activation_ref(activation_id)?.instance_path.clone();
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
                detached: false,
            };
            self.tasks.insert(task_id, task);
            self.ready.push_back(task_id);
            return Ok(());
        }

        // Seed start outputs for a normal activation.
        let activation = self.activation_ref(activation_id)?;
        let start_id = activation
            .start_node_id
            .clone()
            .ok_or_else(|| ExecutionError::new("validated graph has no start node"))?;
        let start = self.activation_node(activation_id, &start_id)?;
        let mut bindings = start.data_outputs.clone();
        bindings.sort_by_key(|binding| binding.ordinal);
        if inputs_seed.len() < bindings.len() {
            let binding = &bindings[inputs_seed.len()];
            return Err(self.missing_input_error(&start, binding));
        }
        if inputs_seed.len() > bindings.len() {
            let message = format!(
                "graph expects {} input(s) but got {}",
                bindings.len(),
                inputs_seed.len()
            );
            let structured = StructuredError::boundary("input.unexpected", message)
                .with_blame(ErrorBlame::new("target", start.id.clone()));
            return Err(ExecutionError::from_structured(structured)
                .with_node(Some(start.id.clone()), Some(start.name.clone())));
        }
        let mut overlay = BTreeMap::new();
        for (value, binding) in inputs_seed.iter().cloned().zip(bindings.iter()) {
            let coerced = self.coerce_boundary_value(
                activation_id,
                &start.id,
                &start.name,
                Some(&binding.name),
                value,
                &binding.type_name,
                &format!("graph input '{}'", binding.name),
                None,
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
            detached: false,
        };
        self.tasks.insert(task_id, task);
        self.ready.push_back(task_id);
        Ok(())
    }

    pub(super) fn ordered_exec_wires(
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

    pub(super) fn ordered_normal_exec_ports(
        &self,
        activation_id: u64,
        node_id: &str,
    ) -> Result<Vec<usize>, ExecutionError> {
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

    pub(super) fn error_exec_port(
        &self,
        activation_id: u64,
        node_id: &str,
    ) -> Result<usize, ExecutionError> {
        let activation = self.activation_ref(activation_id)?;
        let Some(index) = activation.node_index.get(node_id).copied() else {
            return Ok(1);
        };
        let node = &activation.graph.nodes[index];
        if let Some(binding) = node.exec_outputs.iter().find(|binding| binding.is_error) {
            return Ok(binding.ordinal);
        }
        let mut ordinals: Vec<usize> = node
            .exec_outputs
            .iter()
            .map(|binding| binding.ordinal)
            .collect();
        ordinals.sort_unstable();
        if ordinals.contains(&1) {
            Ok(1)
        } else {
            Ok(ordinals.last().copied().unwrap_or(1))
        }
    }

    pub(super) fn emit_edge_fired(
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

    // Fields used by `execute` only (kept outside constructor to keep the
    // constructor compact).
    pub(super) fn set_root_inputs(&mut self, graph: Arc<BoundGraph>, inputs: Vec<CanonicalValue>) {
        self.root_graph = Some(graph);
        self.root_inputs = Some(inputs);
    }
}
