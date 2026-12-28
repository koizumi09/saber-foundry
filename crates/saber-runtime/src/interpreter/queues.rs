//! Queue, callable, job, await, and activation builtin execution.

use super::*;

fn queue_structured_error(node: &BoundNode, message: &str) -> StructuredError {
    let code = if message.contains("closed") {
        "queue.closed"
    } else if message.contains("full") {
        "queue.full"
    } else if message.contains("empty") {
        "queue.empty"
    } else {
        "queue.error"
    };
    StructuredError::invocation(code, message.to_string())
        .with_blame(ErrorBlame::new("node", node.id.clone()))
}

impl Scheduler {
    pub(super) fn queue_snapshot(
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

    pub(super) fn queue_details(
        &self,
        queue_ref: &QueueRef,
        action: &str,
        error: Option<&str>,
    ) -> Result<serde_json::Map<String, serde_json::Value>, ExecutionError> {
        let (state, length, revision, closed, capacity, on_full) =
            self.queue_snapshot(queue_ref)?;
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

    pub(super) fn require_queue_input(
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

    pub(super) fn require_job_input(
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

    pub(super) fn execute_queue_add_start(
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
        let Some(callable_index) = bindings
            .iter()
            .position(|binding| binding.name == "callable")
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
    pub(super) fn resolve_callable_snapshot(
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
                    self.start_pure_evaluation_for_callable(task, run, &source_id, outer)?;
                    return Ok(());
                }
                Resolution::Failed(error) => {
                    let legacy_type = legacy_type_for_structured(&error);
                    let node = self.activation_node(task.activation_id, &run.node_id)?;
                    return self.route_or_fail_node_error(
                        task,
                        run,
                        &node,
                        &[],
                        *error,
                        legacy_type,
                        true,
                    );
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

    pub(super) fn resolve_input_step_for_node(
        &mut self,
        activation_id: u64,
        task_scope: &Scope,
        node: &BoundNode,
        binding: &DataPinBinding,
    ) -> Result<Resolution, ExecutionError> {
        self.resolve_input_step(activation_id, task_scope, node, binding)
    }

    pub(super) fn start_pure_evaluation_for_callable(
        &mut self,
        task: &mut Task,
        callable_run: &mut NodeRun,
        source_id: &str,
        outer_frame: Frame,
    ) -> Result<(), ExecutionError> {
        let token_ctx = callable_run.token_ctx.clone();
        task.stack.push(outer_frame);
        self.begin_pure_evaluation(task, source_id, token_ctx)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_callable_snapshot(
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
                        abstract_node: false,
                    };
                    let mut dummy = dummy;
                    self.start_pure_evaluation_for_callable(task, &mut dummy, &source_id, outer)?;
                    return Ok(());
                }
                Resolution::Failed(error) => {
                    let legacy_type = legacy_type_for_structured(&error);
                    let node = self.activation_node(task.activation_id, &run.node_id)?;
                    return self.route_or_fail_node_error(
                        task,
                        &mut run,
                        &node,
                        &[],
                        *error,
                        legacy_type,
                        true,
                    );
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

    pub(super) fn finish_queue_add_with_snapshot(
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
            let structured = queue_structured_error(&node, &message);
            if let Some(job) = self.jobs.get_mut(&job_id) {
                job.done = true;
                job.error = Some(structured.clone());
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
        let cache = self.store_outputs_cache(
            activation_id,
            &node,
            Some(std::slice::from_ref(&job_value)),
            None,
        )?;
        self.record_for_run(run, activation_id, &[], &[job_value], None)?;
        self.commit_outputs_pure(
            activation_id,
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
        self.emit_tokens(task, &node.id, &node.name, &[0], &run.token_ctx)
    }

    pub(super) fn add_to_queue(
        &mut self,
        queue_ref: &QueueRef,
        queued_id: u64,
    ) -> Result<(), ExecutionError> {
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

    pub(super) fn queue_add_failure(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        _job_id: Option<u64>,
        message: &str,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let structured = queue_structured_error(node, message);
        let error_value = RuntimeValue::Canonical(structured.to_canonical_value());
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

    pub(super) fn handle_queue_add_wait(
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
                job.error = Some(queue_structured_error(&node, &message));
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
        let cache = self.store_outputs_cache(
            activation_id,
            &node,
            Some(std::slice::from_ref(&job_value)),
            None,
        )?;
        self.record_for_run(&mut run, activation_id, &[], &[job_value], None)?;
        self.commit_outputs_pure(
            activation_id,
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
        self.emit_tokens(task, &node.id, &node.name, &[0], &run.token_ctx)
    }

    pub(super) fn execute_queue_pop(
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
        let cache = self.store_outputs_cache(
            activation_id,
            node,
            Some(std::slice::from_ref(&value)),
            None,
        )?;
        self.record_for_run(run, activation_id, &[], &[value], None)?;
        self.commit_outputs_pure(activation_id, task, node, cache, false, &task.scope.clone())?;
        let scope = self.last_committed_scope.take();
        if let Some(scope) = scope {
            task.scope = scope;
        }
        self.emit_tokens(task, &node.id, &node.name, &[0], &run.token_ctx)
    }

    pub(super) fn execute_queue_close(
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

    pub(super) fn execute_queue_wait_start(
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
        self.finish_queue_wait(task, run, node, queue_ref, false)
    }

    pub(super) fn handle_queue_wait(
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

    pub(super) fn finish_queue_wait(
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

    pub(super) fn execute_activation_builtin(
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

    pub(super) fn execute_await_start(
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

    pub(super) fn handle_await_wait(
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

    pub(super) fn finish_await(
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
            error: Some(
                StructuredError::invocation("job.unavailable", "job is unavailable")
                    .with_blame(ErrorBlame::new("node", node.id.clone())),
            ),
            consumed: true,
        });
        if let Some(error) = job.error {
            let error_message = error.message.clone();
            let outputs = vec![
                RuntimeValue::Canonical(CanonicalValue::Null),
                RuntimeValue::Canonical(error.to_canonical_value()),
            ];
            let cache = self.store_outputs_cache(activation_id, node, Some(&outputs), None)?;
            self.record_for_run(run, activation_id, &[], &[], Some(error_message))?;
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

    pub(super) fn execute_callable_runner(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let mut bindings = node.data_inputs.clone();
        bindings.sort_by_key(|binding| binding.ordinal);
        let Some(index) = bindings
            .iter()
            .position(|binding| binding.name == "callable")
        else {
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
                self.finish_callable_runner_error(task, run, node, &error.message, item.job_id)?;
                return Ok(());
            }
        };
        if target_node.definition.is_none() {
            self.finish_callable_runner_error(
                task,
                run,
                node,
                &format!(
                    "node '{}' ({}) is not callable",
                    target_node.id, target_node.name
                ),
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
            activation
                .node_invocations
                .insert(target_node.id.clone(), count);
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
                    node,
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
                        node,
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
            task.activation_id,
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
            },
        });
        task.waiting = Some(WaitKind::Invocation(invocation_id));
        Ok(())
    }

    pub(super) fn finish_callable_runner_error(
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
                job.error = Some(
                    StructuredError::invocation("callable.error", message.to_string())
                        .with_blame(ErrorBlame::new("node", node.id.clone())),
                );
            }
        }
        self.wake_jobs(job_id);
        self.record_for_run(run, task.activation_id, &[], &[], Some(message.to_string()))?;
        let ports = self.ordered_normal_exec_ports(task.activation_id, &node.id)?;
        self.emit_tokens(task, &node.id, &node.name, &ports, &run.token_ctx)
    }
}
