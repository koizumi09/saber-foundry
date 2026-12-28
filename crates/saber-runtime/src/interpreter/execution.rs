//! Token/frame dispatch, pure evaluation, script waits, and graph waits.

use super::*;

impl Scheduler {
    pub(super) fn handle_frame(&mut self, task: &mut Task, frame: Frame) -> Result<(), ExecutionError> {
        match frame {
            Frame::Token {
                node_id,
                input_port,
                ctx,
            } => self.handle_token(task, node_id, input_port, ctx),
            Frame::NodeInputs { mut run } => self.handle_node_inputs(task, &mut run),
            Frame::PureInputs {
                node_id,
                token_ctx,
                input_bindings,
                input_values,
                next_input,
            } => self.handle_pure_inputs(
                task,
                node_id,
                token_ctx,
                input_bindings,
                input_values,
                next_input,
            ),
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

    pub(super) fn handle_token(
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

    pub(super) fn handle_node_inputs(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        while run.next_input < run.input_bindings.len() {
            let binding = run.input_bindings[run.next_input].clone();
            let node = self.activation_node(activation_id, &run.node_id)?;
            let resolution = match self.resolve_input_step(
                activation_id,
                &task.scope,
                &node,
                &binding,
            ) {
                Ok(resolution) => resolution,
                Err(error) => Resolution::Failed(error.structured_error()),
            };
            let value = match resolution {
                Resolution::Ready(value) => value,
                Resolution::NeedPure(source_id) => {
                    self.start_pure_evaluation(task, run, &source_id, binding.ordinal)?;
                    return Ok(());
                }
                Resolution::Failed(error) => {
                    let legacy_type = legacy_type_for_structured(&error);
                    return self.route_or_fail_node_error(
                        task,
                        run,
                        &node,
                        &[],
                        error,
                        legacy_type,
                        true,
                    );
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

    pub(super) fn start_pure_evaluation(
        &mut self,
        task: &mut Task,
        outer_run: &mut NodeRun,
        source_id: &str,
        _binding_ordinal: usize,
    ) -> Result<(), ExecutionError> {
        let token_ctx = outer_run.token_ctx.clone();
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
                    abstract_node: false,
                },
            ),
        });
        self.begin_pure_evaluation(task, source_id, token_ctx)
    }

    pub(super) fn begin_pure_evaluation(
        &mut self,
        task: &mut Task,
        source_id: &str,
        token_ctx: TokenContext,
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
        let mut input_bindings = source.data_inputs.clone();
        input_bindings.sort_by_key(|binding| binding.ordinal);
        task.stack.push(Frame::PureInputs {
            node_id: source_id.to_string(),
            token_ctx,
            input_bindings,
            input_values: vec![None; source.data_inputs.len().max(1)],
            next_input: 0,
        });
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_pure_inputs(
        &mut self,
        task: &mut Task,
        node_id: String,
        token_ctx: TokenContext,
        input_bindings: Vec<DataPinBinding>,
        mut input_values: Vec<Option<RuntimeValue>>,
        mut next_input: usize,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let source = self.activation_node(activation_id, &node_id)?;
        while next_input < input_bindings.len() {
            let binding = input_bindings[next_input].clone();
            let resolution = match self.resolve_input_step(
                activation_id,
                &task.scope,
                &source,
                &binding,
            ) {
                Ok(resolution) => resolution,
                Err(error) => Resolution::Failed(error.structured_error()),
            };
            match resolution {
                Resolution::Ready(value) => {
                    if binding.ordinal >= input_values.len() {
                        input_values.resize(binding.ordinal + 1, None);
                    }
                    input_values[binding.ordinal] = Some(value);
                    next_input += 1;
                }
                Resolution::NeedPure(dependency_id) => {
                    task.stack.push(Frame::PureInputs {
                        node_id: node_id.clone(),
                        token_ctx: token_ctx.clone(),
                        input_bindings: input_bindings.clone(),
                        input_values: input_values.clone(),
                        next_input,
                    });
                    return self.begin_pure_evaluation(task, &dependency_id, token_ctx);
                }
                Resolution::Failed(error) => {
                    // Downstream pure node must not be evaluated or traced.
                    self.pop_pure_stack_by_id(task, &node_id);
                    let scope = task.scope.clone();
                    self.set_pure_failure(&scope, &node_id, error);
                    return Ok(());
                }
            }
        }
        let inputs: Vec<RuntimeValue> = input_bindings
            .iter()
            .map(|binding| {
                input_values
                    .get(binding.ordinal)
                    .and_then(|value| value.clone())
                    .ok_or_else(|| {
                        ExecutionError::new(format!(
                            "input '{}' of node '{}' is unavailable",
                            binding.name, node_id
                        ))
                    })
            })
            .collect::<Result<_, _>>()?;
        let mut run = self.start_node_run(activation_id, &source, token_ctx, true)?;
        match self.finish_node_with_inputs(task, &mut run, inputs.clone()) {
            Ok(()) => Ok(()),
            Err(error) => {
                let structured = error.structured_error();
                let message = structured.message.clone();
                let _ = self.record_for_run(
                    &mut run,
                    activation_id,
                    &inputs,
                    &[],
                    Some(message),
                );
                self.pop_pure_stack_by_id(task, &node_id);
                let scope = task.scope.clone();
                self.set_pure_failure(&scope, &node_id, structured);
                Ok(())
            }
        }
    }

    pub(super) fn finish_node_with_inputs(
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
            // Frozen semantics: any `return` terminates the enclosing activation
            // immediately, including from inside loops/cycles/sequences and while
            // fork regions are still active/unjoined. Outstanding branch work is
            // cancelled/abandoned and the activation's region tree is cleaned up.
            let mut bindings = node.data_inputs.clone();
            bindings.sort_by_key(|binding| binding.ordinal);
            let names: Vec<String> = bindings.iter().map(|binding| binding.name.clone()).collect();
            let values = inputs.clone();
            self.finish_node_no_record(run, activation_id, &values)?;
            self.cleanup_terminated_activation_tree(activation_id);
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
        if node.is_primitive() {
            if node.invocation == Invocation::Persistent {
                let structured = StructuredError::setup(
                    "invocation.unsupported",
                    format!(
                        "persistent invocation is not supported for primitive node '{}' ({})",
                        node.id, node.name
                    ),
                )
                .with_blame(ErrorBlame::new("target", node.id.clone()));
                return self.route_or_fail_node_error(
                    task,
                    run,
                    &node,
                    &inputs,
                    structured,
                    "NodeSetupError".to_string(),
                    true,
                );
            }
            return self.execute_primitive(task, run, &node, inputs);
        }
        if let Some(definition) = node.definition.clone() {
            if node.is_graph() {
                if node.invocation == Invocation::Persistent
                    || definition.invocation == Invocation::Persistent
                {
                    let structured = StructuredError::setup(
                        "invocation.unsupported",
                        format!(
                            "persistent invocation is not supported for graph node '{}' ({})",
                            node.id, node.name
                        ),
                    )
                    .with_blame(ErrorBlame::new("target", node.id.clone()));
                    return self.route_or_fail_node_error(
                        task,
                        run,
                        &node,
                        &inputs,
                        structured,
                        "NodeSetupError".to_string(),
                        true,
                    );
                }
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
                        Some(&binding.name),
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
            if node.invocation == Invocation::Persistent
                || definition.invocation == Invocation::Persistent
            {
                return self.trigger_persistent_node(task, run, &node, definition, inputs);
            }
            if run.pure {
                // Keep cycle stack alive while the invocation settles.
            }
            let deadline = self.deadline;
            let invocation_id = self.submit_invocation(
                definition,
                inputs.clone(),
                task.id,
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

    pub(super) fn execute_primitive(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        self.step_active()?;
        let intrinsic = node
            .intrinsic
            .clone()
            .or_else(|| node.definition.as_ref().and_then(|definition| definition.intrinsic.clone()))
            .unwrap_or_else(|| node.name.clone());
        let mut canonical_inputs = Vec::with_capacity(inputs.len());
        for (index, value) in inputs.iter().enumerate() {
            match value {
                RuntimeValue::Canonical(value) => canonical_inputs.push(value.clone()),
                other => {
                    let pin = node
                        .data_inputs
                        .iter()
                        .find(|binding| binding.ordinal == index)
                        .map(|binding| binding.name.clone());
                    let mut blame = ErrorBlame::new("target", node.id.clone());
                    if let Some(pin) = &pin {
                        blame = blame.with_pin(pin.clone());
                    }
                    let structured = StructuredError::boundary(
                        "type.mismatch",
                        format!(
                            "input {} of primitive '{}' ({}) expects a canonical value, got {}",
                            pin.as_deref().unwrap_or("?"),
                            node.id,
                            node.name,
                            other.describe()
                        ),
                    )
                    .with_blame(blame)
                    .with_details(serde_json::json!({
                        "intrinsic": intrinsic,
                        "actual": other.describe(),
                    }));
                    return self.route_or_fail_node_error(
                        task,
                        run,
                        node,
                        &inputs,
                        structured,
                        "TypeError".to_string(),
                        true,
                    );
                }
            }
        }
        match crate::primitive::evaluate_primitive_node(node, &canonical_inputs) {
            Ok(success) => {
                let input_values: Vec<RuntimeValue> = success
                    .coerced_inputs
                    .into_iter()
                    .map(RuntimeValue::Canonical)
                    .collect();
                let output_values: Vec<RuntimeValue> = success
                    .outputs
                    .into_iter()
                    .map(RuntimeValue::Canonical)
                    .collect();
                let cache =
                    self.store_outputs_cache(activation_id, node, Some(&output_values), None)?;
                self.record_for_run(
                    run,
                    activation_id,
                    &input_values,
                    &output_values,
                    None,
                )?;
                self.pop_pure_stack(task, run);
                self.commit_outputs_pure(
                    activation_id,
                    task,
                    node,
                    cache,
                    run.pure,
                    &task.scope.clone(),
                )?;
                let scope = self.last_committed_scope.take();
                if !run.pure {
                    if let Some(scope) = scope {
                        task.scope = scope;
                    }
                    let ports = self.ordered_normal_exec_ports(activation_id, &node.id)?;
                    self.emit_tokens(task, &node.id, &node.name, &ports, &run.token_ctx)?;
                }
                Ok(())
            }
            Err(failure) => self.route_or_fail_node_error(
                task,
                run,
                node,
                &inputs,
                failure.structured,
                failure.original_type,
                true,
            ),
        }
    }

    pub(super) fn execute_pure_builtin(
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
            let cache = self.store_outputs_cache(activation_id, node, Some(std::slice::from_ref(&value)), None)?;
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
                std::slice::from_ref(&value),
                None,
                details,
            );
            let cache = self.store_outputs_cache(activation_id, node, Some(std::slice::from_ref(&value)), None)?;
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

    pub(super) fn commit_outputs_pure(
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
            entry.error = None;
            entry.outputs = cache;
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

    pub(super) fn pop_pure_stack(&self, task: &mut Task, run: &NodeRun) {
        if run.pure {
            self.pop_pure_stack_by_id(task, &run.node_id);
        }
    }

    pub(super) fn pop_pure_stack_by_id(&self, task: &mut Task, node_id: &str) {
        if let Some(last) = task.pure_stack.last() {
            if last == node_id {
                task.pure_stack.pop();
            } else if let Some(index) = task.pure_stack.iter().position(|id| id == node_id) {
                task.pure_stack.remove(index);
            }
        }
    }

    pub(super) fn set_pure_failure(
        &mut self,
        scope: &Scope,
        node_id: &str,
        error: StructuredError,
    ) {
        let entry = self
            .scope_memos
            .entry(scope.id)
            .or_default()
            .entry((node_id.to_string(), self.variable_epoch))
            .or_default();
        entry.outputs.clear();
        entry.error = Some(error);
    }

    #[allow(clippy::too_many_arguments)]
    fn abstract_mock_outputs(node: &BoundNode) -> Option<Vec<RuntimeValue>> {
        let definition = node.definition.as_ref()?;
        let mut bindings = node.normal_data_outputs();
        bindings.sort_by_key(|binding| binding.ordinal);
        let mut values = Vec::with_capacity(bindings.len());
        for binding in bindings {
            let spec = definition
                .outputs
                .iter()
                .find(|spec| spec.name == binding.name)?;
            let mock = spec.mock.clone()?;
            values.push(RuntimeValue::Canonical(mock));
        }
        Some(values)
    }

    fn push_abstract_error_warning(
        &mut self,
        activation_id: u64,
        node: &BoundNode,
        message: &str,
        original_type: &str,
        traceback: Option<&str>,
    ) -> Result<(), ExecutionError> {
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let warning_message = format!(
            "abstract node '{}' ({}) failed and was treated as non-fatal: {}",
            node.name, node.id, message
        );
        let details = details_from(vec![
            (
                "warning",
                serde_json::Value::String("abstract_node_error".to_string()),
            ),
            ("abstract", serde_json::Value::Bool(true)),
            (
                "nodeId",
                serde_json::Value::String(node.id.clone()),
            ),
            (
                "nodeName",
                serde_json::Value::String(node.name.clone()),
            ),
            (
                "errorType",
                serde_json::Value::String(original_type.to_string()),
            ),
            ("message", serde_json::Value::String(message.to_string())),
            (
                "traceback",
                traceback
                    .map(|text| serde_json::Value::String(text.to_string()))
                    .unwrap_or(serde_json::Value::Null),
            ),
        ]);
        self.warnings.push(RuntimeWarning {
            code: "abstract_node_error".to_string(),
            message: warning_message,
            details: details.clone(),
            abstract_node: true,
        });
        self.emit_trace(
            "warning",
            &context,
            Some(&node.id),
            Some(&node.name),
            None,
            &[],
            &[],
            None,
            details,
        );
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn route_or_fail_node_error(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: &[RuntimeValue],
        structured: StructuredError,
        original_type: String,
        allow_route: bool,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let message = structured.message.clone();
        let traceback = structured.stack.clone();
        let is_abstract = node.is_abstract();
        if is_abstract {
            self.push_abstract_error_warning(
                activation_id,
                node,
                &message,
                &original_type,
                traceback.as_deref(),
            )?;
        }
        let catchable = structured.is_catchable_at_error_pin();
        // Pure failures are captured as a failure outcome on the pure node's
        // outputs and propagate until an exec node pulls them. Timeout and
        // external cancellation are non-catchable run-level termination.
        if run.pure && !is_abstract && catchable {
            let _ = self.record_for_run(
                run,
                activation_id,
                inputs,
                &[],
                Some(message.clone()),
            );
            self.pop_pure_stack(task, run);
            let scope = task.scope.clone();
            self.set_pure_failure(&scope, &node.id, structured);
            return Ok(());
        }
        let route_allowed = (allow_route || is_abstract) && catchable;
        let has_error_pin = node.error_output().is_some() && node.error_exec_output().is_some();
        if route_allowed && has_error_pin {
            let error_value =
                RuntimeValue::Canonical(structured.to_canonical_value());
            let cache = self.store_outputs_cache(activation_id, node, None, Some(error_value))?;
            self.record_for_run(run, activation_id, inputs, &[], Some(message))?;
            self.commit_outputs_pure(
                activation_id,
                task,
                node,
                cache,
                run.pure,
                &task.scope.clone(),
            )?;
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
        if route_allowed && is_abstract {
            let mock_outputs = Self::abstract_mock_outputs(node);
            let cache = self.store_outputs_cache(
                activation_id,
                node,
                mock_outputs.as_deref(),
                None,
            )?;
            let recorded_outputs = mock_outputs.as_deref().unwrap_or(&[]);
            self.record_for_run(
                run,
                activation_id,
                inputs,
                recorded_outputs,
                Some(message),
            )?;
            self.commit_outputs_pure(
                activation_id,
                task,
                node,
                cache,
                run.pure,
                &task.scope.clone(),
            )?;
            let scope = self.last_committed_scope.take();
            if run.pure {
                self.pop_pure_stack(task, run);
            } else {
                if let Some(scope) = scope {
                    task.scope = scope;
                }
                let ports = self.ordered_normal_exec_ports(activation_id, &node.id)?;
                self.emit_tokens(task, &node.id, &node.name, &ports, &run.token_ctx)?;
            }
            return Ok(());
        }
        self.trace_node_failure(run, activation_id, &message)?;
        self.pop_pure_stack(task, run);
        let mut fail_error = ExecutionError::from_structured(structured);
        fail_error.node_id = Some(node.id.clone());
        fail_error.node_name = Some(node.name.clone());
        fail_error.original_type = Some(original_type.clone());
        fail_error.traceback = traceback;
        if matches!(
            original_type.as_str(),
            "NodeCompileError" | "NodeSetupError"
        ) || message.starts_with(&format!("node '{}' (", node.id))
        {
            fail_error.message = message;
        } else {
            fail_error.message = format!("node '{}' ({}) failed: {}", node.id, node.name, message);
        }
        self.fail_activation(activation_id, fail_error)
    }

    pub(super) fn finish_script_success(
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

    pub(super) fn handle_script_wait(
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
                        let structured = error.to_structured_error(
                            Some(&target_id),
                            Some(&target_name),
                            "worker",
                        );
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
                                job.error = Some(structured);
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
                    let (structured, original_type, route) = node_error_parts(&error, &node);
                    self.route_or_fail_node_error(
                        task,
                        &mut run,
                        &node,
                        &inputs,
                        structured,
                        original_type,
                        route,
                    )
                }
            },
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_plain_returning(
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
            abstract_node: false,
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

    pub(super) fn trace_node_failure_plain(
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

    /// Cancel/abandon all outstanding work owned by an activation and its
    /// descendant activations when the activation terminates via `return`.
    /// This clears fork regions, removes their pending task strands (including
    /// suspended branch tasks), cancels in-flight worker invocations, and
    /// unregisters signals/resources owned by the region tree.
    pub(super) fn cleanup_terminated_activation_tree(&mut self, activation_id: u64) {
        let mut tree = vec![activation_id];
        let mut cursor = 0;
        while cursor < tree.len() {
            let parent = tree[cursor];
            cursor += 1;
            let children: Vec<u64> = self
                .activations
                .iter()
                .filter(|(_, activation)| activation.parent_id == Some(parent))
                .map(|(id, _)| *id)
                .collect();
            for child in children {
                if !tree.contains(&child) {
                    tree.push(child);
                }
            }
        }
        // Descendant activations have no independent outcome once the parent
        // activation terminates; mark them cancelled before dropping tasks.
        for id in tree.iter().skip(1) {
            if let Some(activation) = self.activations.get_mut(id) {
                if matches!(activation.status, ActivationStatus::Active) {
                    activation.status = ActivationStatus::Cancelled;
                }
            }
        }
        let mut task_ids = BTreeSet::new();
        for task in self.tasks.values() {
            if tree.iter().any(|id| *id == task.activation_id) {
                task_ids.insert(task.id);
            }
        }
        // Cancel in-flight node calls so workers that support cancellation can
        // settle promptly; their results are discarded because the tasks go away.
        for info in self.invocations.values() {
            if task_ids.contains(&info.task_id) {
                info.cancel.store(true, Ordering::SeqCst);
            }
        }
        let teardown_ids: BTreeSet<u64> = tree.iter().copied().collect();
        self.teardown_sessions_for_activations(&teardown_ids);
        self.tasks.retain(|_, task| !tree.iter().any(|id| *id == task.activation_id));
        self.ready.retain(|task_id| self.tasks.contains_key(task_id));
        for task_id in &task_ids {
            self.pending_queue_targets.remove(task_id);
        }
        for id in &tree {
            self.exit_signals(*id);
        }
        for id in tree {
            if let Some(activation) = self.activations.get_mut(&id) {
                activation.regions.clear();
                activation.regions_by_task.clear();
            }
        }
    }

    pub(super) fn handle_graph_wait(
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
                Err(ExecutionError::from_structured(
                    StructuredError::cancelled("graph execution cancelled"),
                ))
            }
            Some(ActivationStatus::Failed(error)) => match kind {
                GraphWaitKind::GraphNode => {
                    let node = self.activation_node(task.activation_id, &run.node_id)?;
                    let structured = error.structured_error();
                    if node.error_output().is_some() && node.error_exec_output().is_some() {
                        return self.route_or_fail_node_error(
                            task,
                            &mut run,
                            &node,
                            &inputs,
                            structured,
                            error
                                .original_type
                                .unwrap_or_else(|| "StatelessExecutionError".to_string()),
                            true,
                        );
                    }
                    if run.pure && structured.is_catchable_at_error_pin() {
                        let _ = self.record_for_run(
                            &mut run,
                            task.activation_id,
                            &inputs,
                            &[],
                            Some(error.message.clone()),
                        );
                        self.pop_pure_stack(task, &run);
                        let scope = task.scope.clone();
                        self.set_pure_failure(&scope, &node.id, structured);
                        return Ok(());
                    }
                    self.trace_node_failure(&mut run, task.activation_id, &error.message)?;
                    let mut propagated = error.clone();
                    if propagated.node_id.is_none() {
                        propagated.node_id = Some(run.node_id.clone());
                    }
                    if propagated.node_name.is_none() {
                        propagated.node_name = Some(run.node_name.clone());
                    }
                    if propagated.structured.is_none() {
                        propagated.structured = Some(structured);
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
                    } => {
                    let message = error.message.clone();
                    let structured = error.structured_error();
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
                            job.error = Some(structured);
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
                            Some(&binding.name),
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
                        self.pop_pure_stack(task, &run);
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
}
