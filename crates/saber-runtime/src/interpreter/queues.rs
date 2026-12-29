//! Queue builtin execution (`add_to_queue`, `close_queue`).
//!
//! Queues store canonical Saber values in FIFO order. `add_to_queue` validates
//! and coerces the item against the queue variable's configured element type;
//! full/closed queues route a structured `invocation` error (`queue.full` /
//! `queue.closed`) to the node's error exec/data pins.

use super::*;

fn queue_error(node: &BoundNode, code: &str, message: String) -> StructuredError {
    StructuredError::invocation(code, message)
        .with_blame(ErrorBlame::new("node", node.id.clone()).with_pin("queue"))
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

    pub(super) fn queue_binding_index(
        node: &BoundNode,
        name: &str,
    ) -> Result<usize, ExecutionError> {
        let mut bindings = node.data_inputs.clone();
        bindings.sort_by_key(|binding| binding.ordinal);
        bindings
            .iter()
            .position(|binding| binding.name == name)
            .ok_or_else(|| {
                let structured = StructuredError::boundary(
                    "input.missing",
                    format!(
                        "node '{}' ({}) is missing required input '{}'",
                        node.id, node.name, name
                    ),
                )
                .with_blame(ErrorBlame::new("target", node.id.clone()).with_pin(name))
                .with_details(serde_json::json!({
                    "pin": name,
                    "node": node.id,
                }));
                ExecutionError::from_structured(structured)
                    .with_node(Some(node.id.clone()), Some(node.name.clone()))
            })
    }

    pub(super) fn require_queue_input(
        &self,
        node: &BoundNode,
        inputs: &[RuntimeValue],
        name: &str,
    ) -> Result<QueueRef, ExecutionError> {
        let index = Self::queue_binding_index(node, name)?;
        let Some(value) = inputs.get(index) else {
            return Err(self.boundary_coercion_error(
                &node.id,
                &node.name,
                Some(name),
                "target",
                "input.missing",
                format!(
                    "node '{}' ({}) is missing required input '{}'",
                    node.id, node.name, name
                ),
                Some(serde_json::json!({
                    "pin": name,
                    "node": node.id,
                })),
                Some("NodeInputError".to_string()),
            ));
        };
        match value {
            RuntimeValue::Queue(queue_ref) => Ok(queue_ref.clone()),
            other => Err(self.boundary_coercion_error(
                &node.id,
                &node.name,
                Some(name),
                "target",
                "type.mismatch",
                format!(
                    "node '{}' ({}) expected a queue reference for input '{}', got {}",
                    node.id,
                    node.name,
                    name,
                    other.describe()
                ),
                Some(serde_json::json!({
                    "expected": "queue",
                    "actual": other.describe(),
                    "pin": name,
                    "node": node.id,
                })),
                Some("TypeError".to_string()),
            )),
        }
    }

    pub(super) fn execute_add_to_queue(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let queue_ref = match self.require_queue_input(node, &inputs, "queue") {
            Ok(queue_ref) => queue_ref,
            Err(error) => {
                let structured = error.structured_error();
                let original_type = error
                    .original_type
                    .clone()
                    .unwrap_or_else(|| legacy_type_for_structured(&structured));
                return self.route_or_fail_node_error(
                    task,
                    run,
                    node,
                    &inputs,
                    structured,
                    original_type,
                    true,
                );
            }
        };
        let item_index = match Self::queue_binding_index(node, "item") {
            Ok(index) => index,
            Err(error) => {
                let structured = error.structured_error();
                let original_type = error
                    .original_type
                    .clone()
                    .unwrap_or_else(|| legacy_type_for_structured(&structured));
                return self.route_or_fail_node_error(
                    task,
                    run,
                    node,
                    &inputs,
                    structured,
                    original_type,
                    true,
                );
            }
        };
        let Some(item_value) = inputs.get(item_index) else {
            let structured = StructuredError::boundary(
                "input.missing",
                format!(
                    "node '{}' ({}) is missing required input 'item'",
                    node.id, node.name
                ),
            )
            .with_blame(ErrorBlame::new("target", node.id.clone()).with_pin("item"))
            .with_details(serde_json::json!({
                "pin": "item",
                "node": node.id,
            }));
            return self.route_or_fail_node_error(
                task,
                run,
                node,
                &inputs,
                structured,
                "NodeInputError".to_string(),
                true,
            );
        };
        let canonical_item = match item_value {
            RuntimeValue::Canonical(value) => value.clone(),
            other => {
                let structured = StructuredError::boundary(
                    "type.mismatch",
                    format!(
                        "add_to_queue node '{}' ({}) item must be canonical data, got {}",
                        node.id,
                        node.name,
                        other.describe()
                    ),
                )
                .with_blame(ErrorBlame::new("target", node.id.clone()).with_pin("item"))
                .with_details(serde_json::json!({
                    "expected": "canonical data",
                    "actual": other.describe(),
                    "pin": "item",
                    "node": node.id,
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
        };
        let (element_spec, registry, variable_type) = {
            let activation = self.activation_ref(queue_ref.activation_id)?;
            let Some(Variable::Queue(queue)) = activation.variables.get(&queue_ref.name) else {
                return Err(ExecutionError::new(format!(
                    "graph variable '{}' is not a queue",
                    queue_ref.name
                )));
            };
            (
                queue.element_spec.clone(),
                activation.nominal_registry.clone(),
                queue.element_type.clone(),
            )
        };
        let path = format!("queue '{}' item", queue_ref.name);
        let coerced = if element_spec.contains_nominal() {
            registry
                .coerce_value(&canonical_item, &element_spec, &path)
                .map_err(|error| error.message)
        } else {
            coerce_canonical_value(&canonical_item, &element_spec, &path)
                .map_err(|error| error.message)
        };
        let coerced_item = match coerced {
            Ok(value) => value,
            Err(message) => {
                let structured = StructuredError::boundary(
                    "type.mismatch",
                    format!(
                        "add_to_queue node '{}' ({}) item does not match queue '{}' element type '{}': {}",
                        node.id, node.name, queue_ref.name, variable_type, message
                    ),
                )
                .with_blame(ErrorBlame::new("target", node.id.clone()).with_pin("item"))
                .with_details(serde_json::json!({
                    "expected": variable_type,
                    "actual": canonical_item.tag(),
                    "queue": queue_ref.name,
                    "pin": "item",
                    "node": node.id,
                    "reason": message,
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
        };

        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let failure = {
            let activation = self.activation_mut(queue_ref.activation_id)?;
            let Some(Variable::Queue(queue)) = activation.variables.get_mut(&queue_ref.name) else {
                return Err(ExecutionError::new(format!(
                    "graph variable '{}' is not a queue",
                    queue_ref.name
                )));
            };
            if queue.closed {
                Some(("queue.closed", "queue is closed".to_string()))
            } else if queue.items.len() >= queue.capacity {
                Some(("queue.full", "queue is full".to_string()))
            } else {
                queue.items.push_back(coerced_item.clone());
                queue.revision += 1;
                None
            }
        };
        if let Some((code, message)) = failure {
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
            let structured = queue_error(node, code, message).with_details(serde_json::json!({
                "job": crate::trace::canonical_to_json(&coerced_item),
            }));
            return self.route_or_fail_node_error(
                task,
                run,
                node,
                &inputs,
                structured,
                "NodeError".to_string(),
                true,
            );
        }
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
        let cache = self.store_outputs_cache(activation_id, node, Some(&[]), None)?;
        self.record_for_run(run, activation_id, &inputs, &[], None)?;
        self.commit_outputs_pure(activation_id, task, node, cache, false, &task.scope.clone())?;
        let scope = self.last_committed_scope.take();
        if let Some(scope) = scope {
            task.scope = scope;
        }
        let ports = self.ordered_normal_exec_ports(activation_id, &node.id)?;
        self.emit_tokens(task, &node.id, &node.name, &ports, &run.token_ctx)
    }

    pub(super) fn execute_close_queue(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let queue_ref = match self.require_queue_input(node, &inputs, "queue") {
            Ok(queue_ref) => queue_ref,
            Err(error) => {
                let structured = error.structured_error();
                let original_type = error
                    .original_type
                    .clone()
                    .unwrap_or_else(|| legacy_type_for_structured(&structured));
                return self.route_or_fail_node_error(
                    task,
                    run,
                    node,
                    &inputs,
                    structured,
                    original_type,
                    true,
                );
            }
        };
        {
            let activation = self.activation_mut(queue_ref.activation_id)?;
            let Some(Variable::Queue(queue)) = activation.variables.get_mut(&queue_ref.name) else {
                let structured = StructuredError::boundary(
                    "type.mismatch",
                    format!(
                        "close_queue node '{}' ({}) input 'queue' does not reference a queue variable '{}'",
                        node.id, node.name, queue_ref.name
                    ),
                )
                .with_blame(ErrorBlame::new("target", node.id.clone()).with_pin("queue"))
                .with_details(serde_json::json!({
                    "expected": "queue",
                    "variable": queue_ref.name,
                    "pin": "queue",
                    "node": node.id,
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
        let cache = self.store_outputs_cache(activation_id, node, Some(&[]), None)?;
        self.record_for_run(run, activation_id, &inputs, &[], None)?;
        self.commit_outputs_pure(activation_id, task, node, cache, false, &task.scope.clone())?;
        let scope = self.last_committed_scope.take();
        if let Some(scope) = scope {
            task.scope = scope;
        }
        let ports = self.ordered_normal_exec_ports(activation_id, &node.id)?;
        self.emit_tokens(task, &node.id, &node.name, &ports, &run.token_ctx)
    }
}
