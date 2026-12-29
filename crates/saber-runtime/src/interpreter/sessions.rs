//! Event-component lifecycle: live worker sessions keyed by
//! `(activation_id, drawn node id)`, queue drains on commands, event output
//! group commits, completion/error routing, and scope teardown.

use super::*;
use crate::invoke::{pin_name_from_message, schema_for_spec};
use crate::session::{spawn_session_thread, SessionCommand, SessionEvent};
use saber_wire::{PinSchema, QueueBatch, SessionFrame};

struct ComponentCommand {
    frame: SessionFrame,
    drains: Vec<QueueDrain>,
}

impl Scheduler {
    fn commit_component_group(
        &mut self,
        activation_id: u64,
        node: &BoundNode,
        ordinal: usize,
        values: Vec<CanonicalValue>,
        pin_ordinals: &[usize],
    ) -> Result<(), ExecutionError> {
        if values.len() != pin_ordinals.len() {
            return Err(ExecutionError::new(format!(
                "event component node '{}' ({}) exec output {ordinal} produced {} value(s) for {} output pin(s)",
                node.id,
                node.name,
                values.len(),
                pin_ordinals.len()
            )));
        }
        let activation = self.activation_mut(activation_id)?;
        let state = activation
            .component_outputs
            .entry(node.id.clone())
            .or_default();
        for (pin_ordinal, value) in pin_ordinals.iter().zip(values) {
            state
                .values
                .insert(*pin_ordinal, RuntimeValue::Canonical(value));
        }
        state.fired_groups.insert(ordinal);
        Ok(())
    }

    fn store_component_error_pin(
        &mut self,
        activation_id: u64,
        node: &BoundNode,
        error_value: RuntimeValue,
    ) -> Result<(), ExecutionError> {
        let Some(binding) = node.error_output() else {
            return Ok(());
        };
        let activation = self.activation_mut(activation_id)?;
        activation
            .component_outputs
            .entry(node.id.clone())
            .or_default()
            .values
            .insert(binding.ordinal, error_value);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn route_component_error(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: &[RuntimeValue],
        structured: StructuredError,
        original_type: String,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let message = structured.message.clone();
        let traceback = structured.stack.clone();
        let catchable = structured.is_catchable_at_error_pin();
        let has_error_pin = node.error_output().is_some() && node.error_exec_output().is_some();
        if catchable && has_error_pin {
            let error_value = RuntimeValue::Canonical(structured.to_canonical_value());
            self.store_component_error_pin(activation_id, node, error_value)?;
            self.record_for_run(run, activation_id, inputs, &[], Some(message))?;
            let port = self.error_exec_port(activation_id, &node.id)?;
            return self.emit_tokens(task, &node.id, &node.name, &[port], &run.token_ctx);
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

    fn component_group_metadata(
        spec: &NodeSpec,
        node: &BoundNode,
    ) -> Result<(Vec<NodePayloadSchema>, Vec<Vec<usize>>), ExecutionError> {
        let exec_out_count = spec.exec.outputs.max(1);
        let mut group_schemas = Vec::with_capacity(exec_out_count);
        let mut group_pin_ordinals = Vec::with_capacity(exec_out_count);
        for ordinal in 0..exec_out_count {
            let mut pins = Vec::new();
            let mut ordinals = Vec::new();
            for pin in spec
                .outputs
                .iter()
                .filter(|pin| pin.output_group() == ordinal)
            {
                let schema = PinSchema::from_type_with_types(
                    pin.name.clone(),
                    pin.type_name.trim(),
                    &spec.types,
                )
                .map_err(|error| {
                    let structured = StructuredError::setup(
                        "node.contract",
                        format!(
                            "node '{}' ({}) output pin '{}' has invalid type: {}",
                            node.id, node.name, pin.name, error.message
                        ),
                    )
                    .with_blame(
                        ErrorBlame::new("source", node.id.clone()).with_pin(pin.name.clone()),
                    );
                    ExecutionError::from_structured(structured)
                })?;
                let binding = node
                    .data_outputs
                    .iter()
                    .find(|binding| !binding.is_error && binding.name == pin.name)
                    .ok_or_else(|| {
                        ExecutionError::new(format!(
                            "event component node '{}' ({}) has no bound data output '{}'",
                            node.id, node.name, pin.name
                        ))
                    })?;
                pins.push(schema);
                ordinals.push(binding.ordinal);
            }
            let schema = NodePayloadSchema::new_with_types(Vec::new(), pins, spec.types.clone())
                .map_err(|error| {
                    ExecutionError::from_structured(StructuredError::setup(
                        "node.contract",
                        format!(
                            "node '{}' ({}) has invalid output group {ordinal}: {}",
                            node.id, node.name, error.message
                        ),
                    ))
                })?;
            group_schemas.push(schema);
            group_pin_ordinals.push(ordinals);
        }
        Ok((group_schemas, group_pin_ordinals))
    }

    fn snapshot_queue_batch(
        &self,
        queue_ref: &QueueRef,
        pin_name: &str,
        pin_ordinal: u32,
        schema: &NodePayloadSchema,
        offset: usize,
    ) -> Result<(QueueBatch, QueueDrain), ExecutionError> {
        let activation = self.activation_ref(queue_ref.activation_id)?;
        let Some(Variable::Queue(queue)) = activation.variables.get(&queue_ref.name) else {
            return Err(ExecutionError::new(format!(
                "graph variable '{}' is not a queue",
                queue_ref.name
            )));
        };
        let mut items = Vec::new();
        for item in queue.items.iter().skip(offset) {
            let encoded = schema.encode_queue_item(pin_name, item).map_err(|error| {
                let structured = StructuredError::boundary(
                    "type.mismatch",
                    format!(
                        "queue '{}' item for input '{pin_name}' cannot be encoded: {}",
                        queue_ref.name, error.message
                    ),
                )
                .with_blame(ErrorBlame::new("source", queue_ref.name.clone()).with_pin(pin_name));
                ExecutionError::from_structured(structured)
            })?;
            items.push(encoded);
        }
        let drained = queue.items.len().saturating_sub(offset);
        let closed = queue.closed;
        let batch = QueueBatch::new(pin_name, pin_ordinal, items, closed);
        let drain = QueueDrain {
            activation_id: queue_ref.activation_id,
            queue_name: queue_ref.name.clone(),
            count: drained,
        };
        Ok((batch, drain))
    }

    fn build_component_command(
        &mut self,
        node: &BoundNode,
        inputs: &[RuntimeValue],
        schema: &NodePayloadSchema,
        exec_ordinal: usize,
        exec_name: &str,
        pending_offsets: &HashMap<(u64, String), usize>,
    ) -> Result<ComponentCommand, ExecutionError> {
        let mut bindings = node.data_inputs.clone();
        bindings.sort_by_key(|binding| binding.ordinal);
        let queue_names: BTreeSet<String> = schema
            .queue_input_pins()
            .iter()
            .map(|pin| pin.name.clone())
            .collect();
        let mut regular_values = Vec::new();
        let mut queue_batches = Vec::new();
        let mut queue_drains = Vec::new();
        // Multiple pins may reference the same queue in one command; track our
        // own offsets so each item is captured at most once, then update only
        // after a committed drain.
        let mut local_offsets = pending_offsets.clone();
        for (index, binding) in bindings.iter().enumerate() {
            let value = inputs.get(index).ok_or_else(|| {
                ExecutionError::new(format!(
                    "input '{}' of node '{}' is unavailable",
                    binding.name, node.id
                ))
            })?;
            if queue_names.contains(&binding.name) {
                let RuntimeValue::Queue(queue_ref) = value else {
                    return Err(ExecutionError::from_structured(
                        StructuredError::boundary(
                            "type.mismatch",
                            format!(
                                "node '{}' ({}) queue input '{}' expects a queue handle, got {}",
                                node.id,
                                node.name,
                                binding.name,
                                value.describe()
                            ),
                        )
                        .with_blame(
                            ErrorBlame::new("target", node.id.clone())
                                .with_pin(binding.name.clone()),
                        ),
                    ));
                };
                let offset = local_offsets
                    .get(&(queue_ref.activation_id, queue_ref.name.clone()))
                    .copied()
                    .unwrap_or(0);
                let (batch, drain) = self.snapshot_queue_batch(
                    queue_ref,
                    &binding.name,
                    binding.ordinal as u32,
                    schema,
                    offset,
                )?;
                local_offsets.insert(
                    (queue_ref.activation_id, queue_ref.name.clone()),
                    offset.saturating_add(drain.count),
                );
                queue_drains.push(drain);
                queue_batches.push(batch);
            } else {
                match value {
                    RuntimeValue::Canonical(canonical) => regular_values.push(canonical.clone()),
                    other => {
                        return Err(ExecutionError::from_structured(
                            StructuredError::boundary(
                                "type.mismatch",
                                format!(
                                    "node '{}' ({}) input '{}' expects canonical data, got {}",
                                    node.id,
                                    node.name,
                                    binding.name,
                                    other.describe()
                                ),
                            )
                            .with_blame(
                                ErrorBlame::new("target", node.id.clone())
                                    .with_pin(binding.name.clone()),
                            ),
                        ));
                    }
                }
            }
        }
        let payload = schema.encode_inputs(&regular_values).map_err(|error| {
            let pin = pin_name_from_message(&error.message);
            let mut blame = ErrorBlame::new("target", node.id.clone());
            if let Some(pin) = pin.clone() {
                blame = blame.with_pin(pin);
            }
            let mut structured = StructuredError::boundary(
                "type.mismatch",
                format!(
                    "node '{}' ({}) input payload cannot be encoded: {}",
                    node.id, node.name, error.message
                ),
            )
            .with_blame(blame);
            structured.stack = Some(error.exception_type);
            ExecutionError::from_structured(structured)
        })?;
        Ok(ComponentCommand {
            frame: SessionFrame::command(
                exec_ordinal as u32,
                exec_name.to_string(),
                queue_batches,
                payload,
            ),
            drains: queue_drains,
        })
    }

    fn shutdown_component_session(&mut self, mut session: ComponentSession) {
        // Signal cancellation before dropping the command channel; the manager
        // checks the flag between non-blocking transport operations so it can
        // kill the worker promptly instead of staying blocked on a full pipe.
        session.cancel.store(true, Ordering::SeqCst);
        let _ = session.command_tx.send(SessionCommand::Cancel);
        drop(session.command_tx);
        if let Some(handle) = session.manager.take() {
            let _ = handle.join();
        }
    }

    fn remove_live_session_by_id(
        &mut self,
        session_id: u64,
    ) -> Option<((u64, String), ComponentSession)> {
        let key = self
            .sessions
            .iter()
            .find_map(|(key, session)| (session.session_id == session_id).then(|| key.clone()))?;
        let session = self.sessions.remove(&key)?;
        Some((key, session))
    }

    fn terminate_session_by_id(&mut self, session_id: u64) {
        if let Some((_key, session)) = self.remove_live_session_by_id(session_id) {
            self.pending_drains.remove(&session.session_id);
            self.component_outcomes.remove(&session.session_id);
            self.shutdown_component_session(session);
        }
        self.retired_sessions.remove(&session_id);
        self.pending_drains.remove(&session_id);
        self.component_outcomes.remove(&session_id);
    }

    fn retire_live_session_for_key(&mut self, key: &(u64, String)) {
        if let Some(session) = self.sessions.remove(key) {
            let id = session.session_id;
            let meta = RetiredSession {
                activation_id: key.0,
                node_id: key.1.clone(),
                node_name: session.node_name.clone(),
                spec: session.spec.clone(),
                language: session.language.clone(),
                rust_backend: session.rust_backend,
                scope: session.scope.clone(),
                group_schemas: session.group_schemas.clone(),
                group_pin_ordinals: session.group_pin_ordinals.clone(),
            };
            self.retired_sessions.insert(id, meta);
            // Undelivered pending queue drains must not be committed; leave
            // their items in the queue for the fresh instance (or a later
            // trigger).
            self.pending_drains.remove(&id);
            self.shutdown_component_session(session);
        }
    }

    fn session_metadata(&self, session_id: u64) -> Option<RetiredSession> {
        if let Some((key, session)) = self
            .sessions
            .iter()
            .find(|(_, session)| session.session_id == session_id)
        {
            return Some(RetiredSession {
                activation_id: key.0,
                node_id: key.1.clone(),
                node_name: session.node_name.clone(),
                spec: session.spec.clone(),
                language: session.language.clone(),
                rust_backend: session.rust_backend,
                scope: session.scope.clone(),
                group_schemas: session.group_schemas.clone(),
                group_pin_ordinals: session.group_pin_ordinals.clone(),
            });
        }
        self.retired_sessions.get(&session_id).cloned()
    }

    fn pending_queue_offsets(&self, session_id: u64) -> HashMap<(u64, String), usize> {
        let mut offsets = HashMap::new();
        if let Some(plans) = self.pending_drains.get(&session_id) {
            for drains in plans.values() {
                for drain in drains {
                    *offsets
                        .entry((drain.activation_id, drain.queue_name.clone()))
                        .or_insert(0) += drain.count;
                }
            }
        }
        offsets
    }

    fn commit_queue_drains(&mut self, drains: Vec<QueueDrain>) {
        for drain in drains {
            let Some(activation) = self.activations.get_mut(&drain.activation_id) else {
                continue;
            };
            let Some(Variable::Queue(queue)) = activation.variables.get_mut(&drain.queue_name)
            else {
                continue;
            };
            let count = drain.count.min(queue.items.len());
            if count > 0 {
                queue.items.drain(..count);
                queue.revision += count as u64;
            }
        }
    }

    fn handle_session_command_delivered(&mut self, session_id: u64, seq: u64) {
        let plan = self
            .pending_drains
            .get_mut(&session_id)
            .and_then(|plans| plans.remove(&seq));
        if let Some(plans) = self.pending_drains.get(&session_id) {
            if plans.is_empty() {
                self.pending_drains.remove(&session_id);
            }
        }
        if let Some(drains) = plan {
            self.commit_queue_drains(drains);
        }
    }

    fn deliver_session_failure(
        &mut self,
        session_id: u64,
        activation_id: u64,
        structured: StructuredError,
        original_type: String,
    ) {
        if let Some((_key, session)) = self.remove_live_session_by_id(session_id) {
            self.shutdown_component_session(session);
        }
        self.retired_sessions.remove(&session_id);
        self.pending_drains.remove(&session_id);
        self.component_outcomes.insert(
            session_id,
            ComponentOutcome::Failed {
                structured: structured.clone(),
                original_type,
            },
        );
        let woken = self.wake_component_waiters(session_id);
        if woken == 0 {
            self.component_outcomes.remove(&session_id);
            if self.activation_is_active(activation_id) {
                let _ = self
                    .fail_activation(activation_id, ExecutionError::from_structured(structured));
            }
        }
    }

    pub(super) fn trigger_event_component(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        definition: NodeSpec,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let exec_ordinal = run.token_input_port;
        if exec_ordinal >= definition.exec.inputs {
            let structured = StructuredError::setup(
                "node.contract",
                format!(
                    "event component node '{}' ({}) was triggered on exec input {} but declares {} exec input(s)",
                    node.id, node.name, exec_ordinal, definition.exec.inputs
                ),
            )
            .with_blame(ErrorBlame::new("target", node.id.clone()));
            return self.route_component_error(
                task,
                run,
                node,
                &inputs,
                structured,
                "NodeSetupError".to_string(),
            );
        }
        let exec_name = definition
            .exec_input_name(exec_ordinal)
            .map(str::to_string)
            .unwrap_or_else(|| format!("in{exec_ordinal}"));
        let key = (activation_id, node.id.clone());

        let schema = match self.sessions.get(&key) {
            Some(session) => session.schema.clone(),
            None => match schema_for_spec(&definition) {
                Ok(schema) => schema,
                Err(error) => {
                    let (structured, original_type, _route) = node_error_parts(&error, node);
                    return self.route_component_error(
                        task,
                        run,
                        node,
                        &inputs,
                        structured,
                        original_type,
                    );
                }
            },
        };

        if let Some(session_id) = self.sessions.get(&key).map(|session| session.session_id) {
            let pending_offsets = self.pending_queue_offsets(session_id);
            let command = match self.build_component_command(
                node,
                &inputs,
                &schema,
                exec_ordinal,
                &exec_name,
                &pending_offsets,
            ) {
                Ok(command) => command,
                Err(error) => {
                    let structured = error.structured_error();
                    let original_type = error
                        .original_type
                        .clone()
                        .unwrap_or_else(|| legacy_type_for_structured(&structured));
                    return self.route_component_error(
                        task,
                        run,
                        node,
                        &inputs,
                        structured,
                        original_type,
                    );
                }
            };
            let sent = if let Some(session) = self.sessions.get_mut(&key) {
                session.scope = task.scope.clone();
                let seq = session.next_command_seq;
                if session
                    .command_tx
                    .send(SessionCommand::Command {
                        seq,
                        frame: command.frame.clone(),
                    })
                    .is_ok()
                {
                    session.next_command_seq += 1;
                    Some((session.session_id, seq))
                } else {
                    None
                }
            } else {
                None
            };
            if let Some((session_id, seq)) = sent {
                self.pending_drains
                    .entry(session_id)
                    .or_default()
                    .insert(seq, command.drains);
                // Later exec-in signals feed the live component and are consumed;
                // component outputs/exec-outs fire asynchronously from events.
                self.record_for_run(run, activation_id, &inputs, &[], None)?;
                return Ok(());
            }
            // The live session channel closed (manager ended concurrently);
            // retire the old session metadata so its queued completion still
            // reaches the original waiter, then start a fresh instance.
            self.retire_live_session_for_key(&key);
        }

        let (group_schemas, group_pin_ordinals) =
            match Self::component_group_metadata(&definition, node) {
                Ok(metadata) => metadata,
                Err(error) => {
                    let structured = error.structured_error();
                    let original_type = error
                        .original_type
                        .clone()
                        .unwrap_or_else(|| legacy_type_for_structured(&structured));
                    return self.route_component_error(
                        task,
                        run,
                        node,
                        &inputs,
                        structured,
                        original_type,
                    );
                }
            };
        // Starting a fresh instance discards every prior instance's committed
        // outputs/error-pin state for this node so unfired groups report
        // boundary/output.missing again.
        if let Some(activation) = self.activations.get_mut(&activation_id) {
            activation.component_outputs.remove(&node.id);
        }
        let command = match self.build_component_command(
            node,
            &inputs,
            &schema,
            exec_ordinal,
            &exec_name,
            &HashMap::new(),
        ) {
            Ok(command) => command,
            Err(error) => {
                let structured = error.structured_error();
                let original_type = error
                    .original_type
                    .clone()
                    .unwrap_or_else(|| legacy_type_for_structured(&structured));
                return self.route_component_error(
                    task,
                    run,
                    node,
                    &inputs,
                    structured,
                    original_type,
                );
            }
        };
        let session_id = self.next_session_id();
        let cancel = Arc::new(AtomicBool::new(false));
        let (command_tx, command_rx) = mpsc::channel();
        let manager = spawn_session_thread(
            session_id,
            definition.clone(),
            Some(command.frame),
            command_rx,
            cancel.clone(),
            self.invocation_tx.clone(),
        );
        let language = definition.language.clone().unwrap_or_default();
        let rust_backend = definition.language.as_deref() == Some("rust");
        self.pending_drains
            .entry(session_id)
            .or_default()
            .insert(0, command.drains);
        self.sessions.insert(
            key,
            ComponentSession {
                session_id,
                spec: definition,
                schema,
                node_name: node.name.clone(),
                language,
                rust_backend,
                command_tx,
                cancel,
                manager: Some(manager),
                scope: task.scope.clone(),
                group_schemas,
                group_pin_ordinals,
                next_command_seq: 1,
            },
        );
        task.stack.push(Frame::ComponentWait {
            run: run.clone(),
            session_id,
            inputs,
        });
        task.waiting = Some(WaitKind::Component(session_id));
        Ok(())
    }

    pub(super) fn handle_component_wait(
        &mut self,
        task: &mut Task,
        mut run: NodeRun,
        session_id: u64,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let Some(outcome) = self.component_outcomes.remove(&session_id) else {
            task.stack.push(Frame::ComponentWait {
                run,
                session_id,
                inputs,
            });
            task.waiting = Some(WaitKind::Component(session_id));
            return Ok(());
        };
        let activation_id = task.activation_id;
        let node = self.activation_node(activation_id, &run.node_id)?;
        match outcome {
            ComponentOutcome::Completed(outputs) => {
                self.check_active()?;
                let output_values: Vec<RuntimeValue> =
                    outputs.into_iter().map(RuntimeValue::Canonical).collect();
                self.record_for_run(&mut run, activation_id, &inputs, &output_values, None)?;
                self.pop_pure_stack(task, &run);
                let ports: Vec<usize> = if node
                    .exec_outputs
                    .iter()
                    .any(|binding| !binding.is_error && binding.ordinal == 0)
                {
                    vec![0]
                } else {
                    Vec::new()
                };
                self.emit_tokens(task, &node.id, &node.name, &ports, &run.token_ctx)
            }
            ComponentOutcome::Failed {
                structured,
                original_type,
            } => self.route_component_error(
                task,
                &mut run,
                &node,
                &inputs,
                structured,
                original_type,
            ),
        }
    }

    fn wake_component_waiters(&mut self, session_id: u64) -> usize {
        let waiter_ids: Vec<u64> = self
            .tasks
            .values()
            .filter(
                |task| matches!(task.waiting, Some(WaitKind::Component(id)) if id == session_id),
            )
            .map(|task| task.id)
            .collect();
        let mut woken = 0;
        for task_id in waiter_ids {
            if let Some(task) = self.tasks.get_mut(&task_id) {
                if matches!(task.waiting, Some(WaitKind::Component(id)) if id == session_id) {
                    task.waiting = None;
                    self.ready.push_back(task_id);
                    woken += 1;
                }
            }
        }
        woken
    }

    fn frame_runtime_error(
        frame: &SessionFrame,
        node_name: &str,
        language: &str,
        rust_backend: bool,
    ) -> NodeRuntimeError {
        match frame.status {
            1 => {
                if frame.error_type == "NodePayloadError" {
                    let actual_type = if frame.error_stack.is_empty() {
                        "TypeError".to_string()
                    } else {
                        frame.error_stack.clone()
                    };
                    let pin = pin_name_from_message(&frame.error_message);
                    let mut error = NodeRuntimeError::payload(
                        actual_type,
                        frame.error_message.clone(),
                        Some(node_name.to_string()),
                        Some(language.to_string()),
                    )
                    .with_code(if frame.error_code.is_empty() {
                        "output.type_mismatch".to_string()
                    } else {
                        frame.error_code.clone()
                    });
                    if pin.is_some() {
                        error = error.with_pin(pin);
                    }
                    return error;
                }
                if frame.error_type == "HandlerError" {
                    let message = if frame.error_message.is_empty() {
                        "handler failure".to_string()
                    } else {
                        frame.error_message.clone()
                    };
                    let code = if frame.error_code.is_empty() {
                        "handler.error".to_string()
                    } else {
                        frame.error_code.clone()
                    };
                    return NodeRuntimeError::invocation(
                        "HandlerError",
                        message,
                        Some(frame.error_stack.clone()),
                        Some(node_name.to_string()),
                        Some(language.to_string()),
                    )
                    .with_code(code);
                }
                if matches!(frame.error_type.as_str(), "TimeoutError" | "CancelledError") {
                    let message = if frame.error_message.is_empty() {
                        frame.error_type.clone()
                    } else {
                        frame.error_message.clone()
                    };
                    let default_code = if frame.error_type == "TimeoutError" {
                        "timeout"
                    } else {
                        "cancelled"
                    };
                    let code = if frame.error_code.is_empty() {
                        default_code.to_string()
                    } else {
                        frame.error_code.clone()
                    };
                    let error = if frame.error_type == "TimeoutError" {
                        NodeRuntimeError::timeout(
                            message,
                            Some(node_name.to_string()),
                            Some(language.to_string()),
                        )
                    } else {
                        NodeRuntimeError::cancelled(
                            message,
                            Some(node_name.to_string()),
                            Some(language.to_string()),
                        )
                    };
                    return error.with_code(code);
                }
                let error_type = if frame.error_type.is_empty() {
                    if rust_backend {
                        "RustError".to_string()
                    } else {
                        "NodeError".to_string()
                    }
                } else {
                    frame.error_type.clone()
                };
                let message = if frame.error_message.is_empty() {
                    error_type.clone()
                } else {
                    frame.error_message.clone()
                };
                let stack = if frame.error_stack.is_empty() {
                    message.clone()
                } else {
                    frame.error_stack.clone()
                };
                let code = if !frame.error_code.is_empty() {
                    frame.error_code.clone()
                } else if error_type == "panic" {
                    "node.panic".to_string()
                } else {
                    "node.exception".to_string()
                };
                NodeRuntimeError::invocation(
                    error_type,
                    message,
                    Some(stack),
                    Some(node_name.to_string()),
                    Some(language.to_string()),
                )
                .with_code(code)
            }
            2 => {
                let message = if !frame.error_message.is_empty() {
                    frame.error_message.clone()
                } else if !frame.error_type.is_empty() {
                    frame.error_type.clone()
                } else {
                    "worker setup failed".to_string()
                };
                let mut error = if frame.error_type == "NodeCompileError" {
                    NodeRuntimeError::compile(
                        message,
                        Some(node_name.to_string()),
                        Some(language.to_string()),
                    )
                    .with_code("node.compile")
                } else if frame.error_type == "ProtocolError" {
                    let code = if message.contains("protocol version") {
                        "protocol.version"
                    } else {
                        "protocol.error"
                    };
                    NodeRuntimeError::protocol(
                        message,
                        Some(node_name.to_string()),
                        Some(language.to_string()),
                    )
                    .with_code(code)
                } else if matches!(frame.error_type.as_str(), "TimeoutError" | "CancelledError") {
                    let default_code = if frame.error_type == "TimeoutError" {
                        "timeout"
                    } else {
                        "cancelled"
                    };
                    let code = if frame.error_code.is_empty() {
                        default_code.to_string()
                    } else {
                        frame.error_code.clone()
                    };
                    let error = if frame.error_type == "TimeoutError" {
                        NodeRuntimeError::timeout(
                            message,
                            Some(node_name.to_string()),
                            Some(language.to_string()),
                        )
                    } else {
                        NodeRuntimeError::cancelled(
                            message,
                            Some(node_name.to_string()),
                            Some(language.to_string()),
                        )
                    };
                    error.with_code(code)
                } else if frame.error_type == "DecodeError" {
                    let pin = pin_name_from_message(&message);
                    let code = if frame.error_code.is_empty() {
                        "type.mismatch".to_string()
                    } else {
                        frame.error_code.clone()
                    };
                    let mut error = NodeRuntimeError::payload(
                        "DecodeError",
                        message,
                        Some(node_name.to_string()),
                        Some(language.to_string()),
                    )
                    .with_code(code);
                    if pin.is_some() {
                        error = error.with_pin(pin);
                    }
                    error
                } else {
                    NodeRuntimeError::setup(
                        message,
                        Some(node_name.to_string()),
                        Some(language.to_string()),
                    )
                    .with_code("worker.setup")
                };
                if !frame.error_code.is_empty() {
                    error = error.with_code(frame.error_code.clone());
                }
                error
            }
            other => NodeRuntimeError::setup(
                format!("worker for node '{node_name}' returned unknown status {other}"),
                Some(node_name.to_string()),
                Some(language.to_string()),
            )
            .with_code("worker.setup"),
        }
    }

    fn protocol_failure_structured(node_id: &str, message: String, code: &str) -> StructuredError {
        StructuredError::protocol(code, message)
            .with_blame(ErrorBlame::new("worker", node_id.to_string()))
    }

    fn handle_session_event_frame(&mut self, session_id: u64, frame: SessionFrame) {
        let Some(meta) = self.session_metadata(session_id) else {
            return;
        };
        let node_id = meta.node_id.clone();
        let node_name = meta.node_name.clone();
        let activation_id = meta.activation_id;

        let ordinal = frame.exec_ordinal as usize;
        if ordinal >= meta.spec.exec.outputs {
            let message = format!(
                "event component node '{}' ({}) emitted exec-out ordinal {} but declares {} exec output(s)",
                node_id, node_name, ordinal, meta.spec.exec.outputs
            );
            let structured = Self::protocol_failure_structured(&node_id, message, "protocol.error");
            self.deliver_session_failure(
                session_id,
                activation_id,
                structured,
                "WorkerProtocolError".to_string(),
            );
            return;
        }
        let expected_name = meta
            .spec
            .exec_output_name(ordinal)
            .map(str::to_string)
            .unwrap_or_else(|| format!("out{ordinal}"));
        if frame.exec_name != expected_name {
            let message = format!(
                "event component node '{}' ({}) emitted exec-out ordinal {} with name '{}'; expected '{}'",
                node_id, node_name, ordinal, frame.exec_name, expected_name
            );
            let structured = Self::protocol_failure_structured(&node_id, message, "protocol.error");
            self.deliver_session_failure(
                session_id,
                activation_id,
                structured,
                "WorkerProtocolError".to_string(),
            );
            return;
        }
        let Some(group_schema) = meta.group_schemas.get(ordinal) else {
            let message = format!(
                "event component node '{}' ({}) has no output group {ordinal}",
                node_id, node_name
            );
            let structured = Self::protocol_failure_structured(&node_id, message, "protocol.error");
            self.deliver_session_failure(
                session_id,
                activation_id,
                structured,
                "WorkerProtocolError".to_string(),
            );
            return;
        };
        let values = match group_schema.decode_outputs(&frame.payload) {
            Ok(values) => values,
            Err(error) => {
                let pin = pin_name_from_message(&error.message);
                let mut blame = ErrorBlame::new("source", node_id.clone());
                if let Some(pin) = &pin {
                    blame = blame.with_pin(pin.clone());
                }
                let structured = StructuredError::boundary(
                    "output.type_mismatch",
                    format!(
                        "event component node '{}' ({}) emitted invalid output group {ordinal} payload: {}",
                        node_id, node_name, error.message
                    ),
                )
                .with_blame(blame);
                self.deliver_session_failure(
                    session_id,
                    activation_id,
                    structured,
                    "TypeError".to_string(),
                );
                return;
            }
        };
        let pin_ordinals = &meta.group_pin_ordinals[ordinal];
        let node = match self.activation_node(activation_id, &node_id) {
            Ok(node) => node,
            Err(_) => {
                self.terminate_session_by_id(session_id);
                return;
            }
        };
        if let Err(error) =
            self.commit_component_group(activation_id, &node, ordinal, values.clone(), pin_ordinals)
        {
            let structured = error.structured_error();
            let original_type = error
                .original_type
                .clone()
                .unwrap_or_else(|| legacy_type_for_structured(&structured));
            self.deliver_session_failure(session_id, activation_id, structured, original_type);
            return;
        }
        let context = self
            .activation_ref(activation_id)
            .map(|activation| activation.instance_path.clone())
            .unwrap_or_default();
        let output_values: Vec<RuntimeValue> =
            values.into_iter().map(RuntimeValue::Canonical).collect();
        let details = details_from(vec![
            ("execOut", serde_json::Value::String(expected_name.clone())),
            ("execOutOrdinal", serde_json::Value::from(ordinal)),
            ("nodeId", serde_json::Value::String(node_id.clone())),
        ]);
        self.emit_trace(
            "event_emitted",
            &context,
            Some(&node_id),
            Some(&node_name),
            None,
            &[],
            &output_values,
            None,
            details,
        );
        let wire = self.activations.get(&activation_id).and_then(|activation| {
            activation
                .exec_output_wires
                .get(&(node_id.clone(), ordinal))
                .cloned()
        });
        let Some(wire) = wire else {
            return;
        };
        if let Err(error) = self.emit_edge_fired(
            activation_id,
            &node_id,
            &node_name,
            &wire,
            &TokenContext { region_id: None },
        ) {
            let _ = self.fail_activation(activation_id, error);
            return;
        }
        let task_id = self.next_task_id();
        let task = Task {
            id: task_id,
            activation_id,
            instance_path: context.clone(),
            scope: meta.scope.clone(),
            token_ctx: TokenContext { region_id: None },
            branch_index: None,
            stack: vec![Frame::Token {
                node_id: wire.target_node_id.clone(),
                input_port: wire.target_port,
                ctx: TokenContext { region_id: None },
            }],
            pure_stack: Vec::new(),
            waiting: None,
            done: false,
            branch_joined: false,
            branch_fork_node_id: None,
            branch_fork_node_name: None,
            branch_target_node: None,
            detached: true,
        };
        self.tasks.insert(task_id, task);
        self.ready.push_back(task_id);
    }

    fn handle_session_complete(&mut self, session_id: u64, frame: SessionFrame) {
        let Some(meta) = self.session_metadata(session_id) else {
            return;
        };
        if let Some((_key, session)) = self.remove_live_session_by_id(session_id) {
            self.shutdown_component_session(session);
        }
        self.retired_sessions.remove(&session_id);
        self.pending_drains.remove(&session_id);
        let activation_id = meta.activation_id;
        if !self.activation_is_active(activation_id) {
            return;
        }
        let outcome = if frame.status == 0 {
            let group_schema = meta.group_schemas.first().cloned();
            let pin_ordinals = meta.group_pin_ordinals.first().cloned().unwrap_or_default();
            let decoded = group_schema
                .ok_or_else(|| saber_wire::PayloadError::new("missing output group 0 schema"))
                .and_then(|schema| schema.decode_outputs(&frame.payload));
            match decoded {
                Ok(values) => {
                    let mut failed = None;
                    if let Ok(node) = self.activation_node(activation_id, &meta.node_id) {
                        if let Err(error) = self.commit_component_group(
                            activation_id,
                            &node,
                            0,
                            values.clone(),
                            &pin_ordinals,
                        ) {
                            let structured = error.structured_error();
                            let original_type = error
                                .original_type
                                .clone()
                                .unwrap_or_else(|| legacy_type_for_structured(&structured));
                            failed = Some(ComponentOutcome::Failed {
                                structured,
                                original_type,
                            });
                        }
                    }
                    failed.unwrap_or(ComponentOutcome::Completed(values))
                }
                Err(error) => {
                    let pin = pin_name_from_message(&error.message);
                    let mut blame = ErrorBlame::new("source", meta.node_id.clone());
                    if let Some(pin) = &pin {
                        blame = blame.with_pin(pin.clone());
                    }
                    let structured = StructuredError::boundary(
                        "output.type_mismatch",
                        format!(
                            "event component node '{}' ({}) returned invalid group 0 payload: {}",
                            meta.node_id, meta.node_name, error.message
                        ),
                    )
                    .with_blame(blame);
                    ComponentOutcome::Failed {
                        structured,
                        original_type: "TypeError".to_string(),
                    }
                }
            }
        } else {
            let error = Self::frame_runtime_error(
                &frame,
                &meta.node_name,
                &meta.language,
                meta.rust_backend,
            );
            let (structured, original_type) =
                node_error_parts_for(&error, &meta.node_id, &meta.node_name);
            ComponentOutcome::Failed {
                structured,
                original_type,
            }
        };
        self.component_outcomes.insert(session_id, outcome);
        self.wake_component_waiters(session_id);
    }

    fn handle_session_fatal(&mut self, session_id: u64, error: NodeRuntimeError) {
        let Some(meta) = self.session_metadata(session_id) else {
            return;
        };
        let (structured, original_type) =
            node_error_parts_for(&error, &meta.node_id, &meta.node_name);
        self.deliver_session_failure(session_id, meta.activation_id, structured, original_type);
    }

    pub(super) fn handle_session_event(&mut self, event: SessionEvent) {
        match event {
            SessionEvent::Event { session_id, frame } => {
                self.handle_session_event_frame(session_id, frame)
            }
            SessionEvent::Complete { session_id, frame } => {
                self.handle_session_complete(session_id, frame)
            }
            SessionEvent::Fatal { session_id, error } => {
                self.handle_session_fatal(session_id, error)
            }
            SessionEvent::CommandDelivered { session_id, seq } => {
                self.handle_session_command_delivered(session_id, seq)
            }
        }
    }

    pub(super) fn handle_scheduler_event(&mut self, event: SchedulerEvent) {
        match event {
            SchedulerEvent::Invocation(completion) => self.handle_invocation_completion(completion),
            SchedulerEvent::Session(event) => self.handle_session_event(event),
        }
    }

    pub(super) fn has_live_sessions(&self) -> bool {
        !self.sessions.is_empty()
    }

    pub(super) fn teardown_sessions_for_activations(&mut self, activations: &BTreeSet<u64>) {
        let keys: Vec<(u64, String)> = self
            .sessions
            .keys()
            .filter(|(activation_id, _)| activations.contains(activation_id))
            .cloned()
            .collect();
        for key in keys {
            if let Some(session) = self.sessions.remove(&key) {
                let id = session.session_id;
                self.retired_sessions.remove(&id);
                self.pending_drains.remove(&id);
                self.component_outcomes.remove(&id);
                self.shutdown_component_session(session);
            }
        }
        let retired_ids: Vec<u64> = self
            .retired_sessions
            .iter()
            .filter(|(_, meta)| activations.contains(&meta.activation_id))
            .map(|(id, _)| *id)
            .collect();
        for id in retired_ids {
            self.retired_sessions.remove(&id);
            self.pending_drains.remove(&id);
            self.component_outcomes.remove(&id);
        }
    }

    pub(super) fn teardown_sessions_for_activation(&mut self, activation_id: u64) {
        let mut ids = BTreeSet::new();
        ids.insert(activation_id);
        self.teardown_sessions_for_activations(&ids);
    }

    pub(super) fn teardown_all_live_sessions(&mut self) {
        let keys: Vec<(u64, String)> = self.sessions.keys().cloned().collect();
        for key in keys {
            if let Some(session) = self.sessions.remove(&key) {
                let id = session.session_id;
                self.retired_sessions.remove(&id);
                self.pending_drains.remove(&id);
                self.component_outcomes.remove(&id);
                self.shutdown_component_session(session);
            }
        }
        self.retired_sessions.clear();
        self.pending_drains.clear();
        self.component_outcomes.clear();
    }
}
