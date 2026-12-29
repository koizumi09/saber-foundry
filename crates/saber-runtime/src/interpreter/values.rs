//! Scope/output resolution, records, failure routing, and graph variables.

use super::*;

impl Scheduler {
    #[allow(clippy::too_many_arguments)] // small private error-builder with explicit blame fields
    pub(super) fn boundary_coercion_error(
        &self,
        node_id: &str,
        node_name: &str,
        pin: Option<&str>,
        side: &str,
        code: &str,
        message: String,
        details: Option<serde_json::Value>,
        original_type: Option<String>,
    ) -> ExecutionError {
        let mut blame = ErrorBlame::new(side, node_id.to_string());
        if let Some(pin) = pin {
            blame = blame.with_pin(pin.to_string());
        }
        let mut structured = StructuredError::boundary(code, message).with_blame(blame);
        if let Some(details) = details {
            structured.details = Some(details);
        }
        let mut error = ExecutionError::from_structured(structured);
        error.node_id = Some(node_id.to_string());
        error.node_name = Some(node_name.to_string());
        error.original_type = original_type;
        error
    }

    /// Type parsing context for runtime coercions in an activation. This
    /// combines the activation's merged catalog nominal registry with the
    /// node's declared generic parameters (and any node-local declarations).
    pub(super) fn runtime_type_context(
        &self,
        activation_id: u64,
        node_id: Option<&str>,
    ) -> saber_wire::TypeContext {
        let mut context = self
            .activations
            .get(&activation_id)
            .map(|activation| activation.nominal_registry.type_context())
            .unwrap_or_default();
        if let Some(node_id) = node_id {
            if let Ok(node) = self.activation_node(activation_id, node_id) {
                for param in &node.type_params {
                    context.declare_type_param(param.clone());
                }
                if let Some(definition) = &node.definition {
                    for param in &definition.type_params {
                        context.declare_type_param(param.clone());
                    }
                    for name in definition.types.names() {
                        if context.nominal_arity(name).is_none() {
                            if let Some(entry) = definition.types.get(name) {
                                context.declare_nominal(name, entry.type_params.len());
                            }
                        }
                    }
                }
            }
        }
        context
    }

    /// Nominal registry used to validate/coerce values at runtime boundaries
    /// in an activation. The activation registry merges all catalog node
    /// declarations; include node-local declarations as a fallback.
    pub(super) fn runtime_nominal_registry(
        &self,
        activation_id: u64,
        node_id: Option<&str>,
    ) -> NominalRegistry {
        let mut registry = self
            .activations
            .get(&activation_id)
            .map(|activation| activation.nominal_registry.clone())
            .unwrap_or_default();
        if let Some(node_id) = node_id {
            if let Ok(node) = self.activation_node(activation_id, node_id) {
                if let Some(definition) = &node.definition {
                    for name in definition.types.names() {
                        if registry.get(name).is_none() {
                            if let Some(entry) = definition.types.get(name) {
                                let _ = registry.declare(
                                    name.to_string(),
                                    entry.type_params.clone(),
                                    entry.decl.clone(),
                                );
                            }
                        }
                    }
                }
            }
        }
        registry
    }

    pub(super) fn parse_runtime_type(
        &self,
        activation_id: u64,
        node_id: Option<&str>,
        type_name: &str,
        context_path: &str,
    ) -> Result<TypeSpec, String> {
        let trimmed = type_name.trim();
        let effective = if trimmed.is_empty() { "Value" } else { trimmed };
        let context = self.runtime_type_context(activation_id, node_id);
        TypeSpec::parse_in_context(effective, saber_schema::TypeSystemIndex::shared(), &context)
            .map_err(|exc| {
                format!(
                    "{context_path} has invalid canonical type '{type_name}': {}",
                    exc.message
                )
            })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn coerce_boundary_value(
        &self,
        activation_id: u64,
        node_id: &str,
        node_name: &str,
        pin: Option<&str>,
        value: RuntimeValue,
        type_name: &str,
        path: &str,
        wire: Option<&BoundWire>,
    ) -> Result<RuntimeValue, ExecutionError> {
        let trimmed = type_name.trim();
        let effective = if trimmed.is_empty() { "Value" } else { trimmed };
        let is_output = path.starts_with("output");
        let side = if is_output { "source" } else { "target" };
        let code = if is_output {
            "output.type_mismatch"
        } else {
            "type.mismatch"
        };
        let context = self.runtime_type_context(activation_id, Some(node_id));
        let registry = self.runtime_nominal_registry(activation_id, Some(node_id));
        let spec = TypeSpec::parse_in_context(
            effective,
            saber_schema::TypeSystemIndex::shared(),
            &context,
        )
        .map_err(|exc| {
            self.boundary_coercion_error(
                node_id,
                node_name,
                pin,
                side,
                "type.mismatch",
                format!(
                    "{path} has invalid canonical type '{type_name}': {}",
                    exc.message
                ),
                Some(serde_json::json!({
                    "expected": effective,
                    "path": path,
                    "reason": exc.message,
                })),
                Some("TypeParseError".to_string()),
            )
        })?;
        if spec.is_resource() || spec.contains_resource() {
            return Ok(value);
        }
        let canonical = match value {
            RuntimeValue::Canonical(canonical) => canonical,
            other => {
                return Err(self.boundary_coercion_error(
                    node_id,
                    node_name,
                    pin,
                    side,
                    code,
                    format!("{path} expects {}, got {}", effective, other.describe()),
                    Some(serde_json::json!({
                        "expected": effective,
                        "actual": other.describe(),
                        "path": path,
                    })),
                    Some("TypeError".to_string()),
                ));
            }
        };
        let actual = canonical.tag();
        let details = |base: Option<&serde_json::Value>| -> serde_json::Value {
            let mut object = match base {
                Some(serde_json::Value::Object(map)) => map.clone(),
                _ => serde_json::Map::new(),
            };
            object.insert(
                "expected".to_string(),
                serde_json::Value::String(format_type(&spec)),
            );
            object.insert(
                "actual".to_string(),
                serde_json::Value::String(actual.to_string()),
            );
            object.insert(
                "path".to_string(),
                serde_json::Value::String(path.to_string()),
            );
            if let Some(wire) = wire {
                object.insert(
                    "wireId".to_string(),
                    serde_json::Value::String(wire.id.clone()),
                );
                object.insert(
                    "sourceNodeId".to_string(),
                    serde_json::Value::String(wire.source_node_id.clone()),
                );
                object.insert(
                    "sourcePort".to_string(),
                    serde_json::Value::from(wire.source_port),
                );
                object.insert(
                    "targetNodeId".to_string(),
                    serde_json::Value::String(wire.target_node_id.clone()),
                );
                object.insert(
                    "targetPort".to_string(),
                    serde_json::Value::from(wire.target_port),
                );
            }
            serde_json::Value::Object(object)
        };
        let coerced = if spec.contains_nominal() {
            registry
                .coerce_value(&canonical, &spec, path)
                .map_err(|error| {
                    self.boundary_coercion_error(
                        node_id,
                        node_name,
                        pin,
                        side,
                        code,
                        error.message,
                        Some(details(error.details.as_deref())),
                        Some("TypeError".to_string()),
                    )
                })?
        } else {
            coerce_canonical_value(&canonical, &spec, path).map_err(|exc| {
                self.boundary_coercion_error(
                    node_id,
                    node_name,
                    pin,
                    side,
                    code,
                    exc.message,
                    Some(details(None)),
                    Some(exc.exception_type),
                )
            })?
        };
        let _ = activation_id;
        Ok(RuntimeValue::Canonical(coerced))
    }

    pub(super) fn missing_input_error(
        &self,
        node: &BoundNode,
        binding: &DataPinBinding,
    ) -> ExecutionError {
        let message = format!(
            "data input '{}' of node '{}' ({}) is not connected",
            binding.name, node.id, node.name
        );
        self.boundary_coercion_error(
            &node.id,
            &node.name,
            Some(&binding.name),
            "target",
            "input.missing",
            message,
            Some(serde_json::json!({
                "pin": binding.name,
                "node": node.id,
            })),
            Some("NodeInputError".to_string()),
        )
    }

    pub(super) fn default_for_binding(
        &self,
        activation_id: u64,
        node: &BoundNode,
        binding: &DataPinBinding,
    ) -> Result<RuntimeValue, ExecutionError> {
        let trimmed = binding.type_name.trim();
        let effective = if trimmed.is_empty() { "Value" } else { trimmed };
        let parsed = self
            .parse_runtime_type(
                activation_id,
                Some(&node.id),
                effective,
                &format!(
                    "input '{}' of node '{}' ({})",
                    binding.name, node.id, node.name
                ),
            )
            .map_err(|message| {
                self.boundary_coercion_error(
                    &node.id,
                    &node.name,
                    Some(&binding.name),
                    "target",
                    "type.mismatch",
                    message,
                    None,
                    Some("TypeParseError".to_string()),
                )
            })?;
        if parsed.is_resource() || parsed.contains_resource() {
            return Err(self.boundary_coercion_error(
                &node.id,
                &node.name,
                Some(&binding.name),
                "target",
                "type.mismatch",
                format!(
                    "default for input '{}' of node '{}' ({}) is not allowed on resource-typed pins",
                    binding.name, node.id, node.name
                ),
                None,
                Some("TypeError".to_string()),
            ));
        }
        let Some(raw) = binding.default.clone() else {
            return Err(self.missing_input_error(node, binding));
        };
        // Freshly canonicalize and clone the declared default for every
        // invocation; absent uses defaults but explicit Null never does.
        self.coerce_boundary_value(
            activation_id,
            &node.id,
            &node.name,
            Some(&binding.name),
            RuntimeValue::Canonical(raw),
            &binding.type_name,
            &format!("default for input '{}' of node '{}'", binding.name, node.id),
            None,
        )
    }

    pub(super) fn is_error_data_source(
        &self,
        activation_id: u64,
        source_id: &str,
        source_port: usize,
    ) -> bool {
        let Ok(source) = self.activation_node(activation_id, source_id) else {
            return false;
        };
        let Some(binding) = source.data_outputs.get(source_port) else {
            return false;
        };
        binding.is_error
    }

    pub(super) fn resolve_input_step(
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
            return Err(self.missing_input_error(node, binding));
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
        // Error-pin payloads are always the structured Error prelude value;
        // do not coerce them against a legacy string/declared target pin.
        let value =
            if self.is_error_data_source(activation_id, &wire.source_node_id, wire.source_port)
                || node.is_primitive()
            {
                // Primitive inputs are validated/coerced at the logical canonical
                // boundary inside the in-process primitive evaluator, where the
                // catalog NominalRegistry and resolved type arguments are available.
                value
            } else {
                self.coerce_boundary_value(
                    activation_id,
                    &node.id,
                    &node.name,
                    Some(&binding.name),
                    value,
                    &binding.type_name,
                    &format!("input '{}' of node '{}'", binding.name, node.id),
                    Some(&wire),
                )?
            };
        let context = self.activation_ref(activation_id)?.instance_path.clone();
        let details = details_from(vec![
            ("wireId", serde_json::Value::String(wire.id.clone())),
            (
                "sourceNodeId",
                serde_json::Value::String(wire.source_node_id.clone()),
            ),
            ("sourcePort", serde_json::Value::from(wire.source_port)),
            ("targetNodeId", serde_json::Value::String(node.id.clone())),
            ("targetPort", serde_json::Value::from(binding.ordinal)),
        ]);
        self.emit_trace(
            "data_delivered",
            &context,
            Some(&node.id),
            Some(&node.name),
            None,
            std::slice::from_ref(&value),
            &[],
            None,
            details,
        );
        Ok(Resolution::Ready(value))
    }

    pub(super) fn resolve_source_output(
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
        let is_event_component = source
            .definition
            .as_ref()
            .map(|definition| definition.is_event_component())
            .unwrap_or(false);
        if is_event_component {
            let activation = self.activation_ref(activation_id)?;
            if let Some(state) = activation.component_outputs.get(&source.id) {
                let ready = output_binding.is_error
                    || state.fired_groups.contains(&output_binding.output_group);
                if ready {
                    if let Some(value) = state.values.get(&port) {
                        return Ok(Resolution::Ready(value.clone()));
                    }
                }
            }
            return Err(unavailable_output_error(&source, port));
        }
        let is_pure_builtin = source.is_literal() || source.is_var() || source.is_break_tuple();
        let is_pure_definition = source
            .definition
            .as_ref()
            .map(|_| source.exec_inputs.is_empty() && source.exec_outputs.is_empty())
            .unwrap_or(false);
        if is_pure_builtin || is_pure_definition {
            if let Some(memo) = self.scope_memos.get(&scope.id) {
                if let Some(entry) = memo.get(&(source.id.clone(), self.variable_epoch)) {
                    if let Some(error) = &entry.error {
                        return Ok(Resolution::Failed(Box::new(error.clone())));
                    }
                    if let Some(Some(value)) = entry.outputs.get(port) {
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

    pub(super) fn store_outputs_cache(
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
                let message = format!(
                    "node '{}' ({}) produced {} normal output(s) but has {} normal output pin(s)",
                    node.id,
                    node.name,
                    normal_outputs.len(),
                    normal_bindings.len()
                );
                let structured = StructuredError::boundary("output.type_mismatch", message.clone())
                    .with_blame(ErrorBlame::new("source", node.id.clone()));
                return Err(ExecutionError::from_structured(structured)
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

    pub(super) fn record_for_run(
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
            abstract_node: run.abstract_node,
        };
        self.activation_mut(activation_id)?
            .records
            .push(record.clone());
        let mut detail_pairs = vec![("invocation", serde_json::Value::from(run.invocation))];
        if run.abstract_node {
            detail_pairs.push(("abstract", serde_json::Value::Bool(true)));
        }
        let details = details_from(detail_pairs);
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

    pub(super) fn record_plain(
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
            activation
                .node_invocations
                .insert(node_id.to_string(), count);
            count
        };
        let details = details_from(vec![("invocation", serde_json::Value::from(invocation))]);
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
            abstract_node: false,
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

    pub(super) fn start_node_run(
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
        let abstract_node = node.is_abstract();
        let mut detail_pairs = vec![("invocation", serde_json::Value::from(invocation))];
        if abstract_node {
            detail_pairs.push(("abstract", serde_json::Value::Bool(true)));
        }
        let details = details_from(detail_pairs);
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
            token_input_port: 0,
            started: Instant::now(),
            recorded: false,
            abstract_node: node.is_abstract(),
        })
    }

    pub(super) fn trace_node_failure(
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
        let mut detail_pairs = vec![("invocation", serde_json::Value::from(run.invocation))];
        if run.abstract_node {
            detail_pairs.push(("abstract", serde_json::Value::Bool(true)));
        }
        let details = details_from(detail_pairs);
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

    pub(super) fn finish_node_no_record(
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
        let mut detail_pairs = vec![("invocation", serde_json::Value::from(run.invocation))];
        if run.abstract_node {
            detail_pairs.push(("abstract", serde_json::Value::Bool(true)));
        }
        let details = details_from(detail_pairs);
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

    pub(super) fn emit_tokens(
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

    pub(super) fn finish_task_flow(&mut self, task: Task) -> Result<(), ExecutionError> {
        // Natural end of an asynchronously emitted event continuation strand
        // does not end or fail the owning activation.
        if task.detached && task.branch_index.is_none() {
            return Ok(());
        }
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

    pub(super) fn fail_activation(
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
            activation.status = ActivationStatus::Failed(Box::new(error.clone()));
        } else {
            return Ok(());
        }
        self.cancel_activation_tree(activation_id);
        self.deliver_activation_outcome(activation_id);
        Ok(())
    }

    pub(super) fn complete_activation(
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

    pub(super) fn cancel_activation_tree(&mut self, activation_id: u64) {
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

    pub(super) fn cancel_activation_tasks(&mut self, activation_id: u64) {
        let task_ids: BTreeSet<u64> = self
            .tasks
            .values()
            .filter(|task| task.activation_id == activation_id)
            .map(|task| task.id)
            .collect();
        // Cancel in-flight worker calls owned by these task strands so sibling
        // work settles promptly instead of hanging the run after failure.
        for info in self.invocations.values() {
            if task_ids.contains(&info.task_id) {
                info.cancel.store(true, Ordering::SeqCst);
            }
        }
        for task_id in task_ids {
            self.tasks.remove(&task_id);
        }
        self.ready
            .retain(|task_id| self.tasks.contains_key(task_id));
        self.teardown_sessions_for_activation(activation_id);
    }

    pub(super) fn deliver_activation_outcome(&mut self, activation_id: u64) {
        let waiter_ids: Vec<u64> = self
            .tasks
            .values()
            .filter(|task| {
                matches!(task.waiting, Some(WaitKind::Child(id)) if id == activation_id)
                    || matches!(task.waiting, Some(WaitKind::AnyChild))
            })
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

    pub(super) fn read_var_value(
        &self,
        activation_id: u64,
        name: &str,
    ) -> Result<RuntimeValue, ExecutionError> {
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

    #[allow(clippy::too_many_arguments)]
    pub(super) fn set_var_value(
        &mut self,
        activation_id: u64,
        task_id: u64,
        region_id: Option<u64>,
        branch_index: Option<usize>,
        name: &str,
        value: RuntimeValue,
        node_id: &str,
        node_name: &str,
    ) -> Result<RuntimeValue, ExecutionError> {
        let canonical = match value {
            RuntimeValue::Canonical(value) => value,
            other => {
                return Err(self.boundary_coercion_error(
                    node_id,
                    node_name,
                    Some("value"),
                    "target",
                    "type.mismatch",
                    format!(
                        "var_set node '{}' ({}) value for variable '{}' must be canonical data, got {}",
                        node_id,
                        node_name,
                        name,
                        other.describe()
                    ),
                    Some(serde_json::json!({
                        "actual": other.describe(),
                        "path": "value",
                        "variable": name,
                    })),
                    Some("TypeError".to_string()),
                ));
            }
        };
        let variable_type = {
            let activation = self.activation_ref(activation_id)?;
            match activation.variables.get(name) {
                Some(Variable::Value { type_name, .. }) => type_name.clone(),
                Some(Variable::Queue(_)) => {
                    return Err(self.boundary_coercion_error(
                        node_id,
                        node_name,
                        Some("value"),
                        "target",
                        "type.mismatch",
                        format!(
                            "var_set cannot set queue variable '{}'; use add_to_queue/close_queue instead",
                            name
                        ),
                        Some(serde_json::json!({
                            "variable": name,
                            "path": "value",
                        })),
                        Some("TypeError".to_string()),
                    ));
                }
                None => {
                    return Err(self.boundary_coercion_error(
                        node_id,
                        node_name,
                        Some("value"),
                        "target",
                        "variable.missing",
                        format!("graph variable '{}' is not available", name),
                        Some(serde_json::json!({"variable": name})),
                        Some("NodeError".to_string()),
                    ));
                }
            }
        };
        let spec = self
            .parse_runtime_type(
                activation_id,
                Some(node_id),
                &variable_type,
                &format!("variable '{}'", name),
            )
            .map_err(|message| {
                self.boundary_coercion_error(
                    node_id,
                    node_name,
                    Some("value"),
                    "target",
                    "type.mismatch",
                    format!(
                        "var_set node '{}' ({}) cannot set variable '{}': {}",
                        node_id, node_name, name, message
                    ),
                    Some(serde_json::json!({
                        "expected": variable_type,
                        "path": "value",
                        "variable": name,
                    })),
                    Some("TypeParseError".to_string()),
                )
            })?;
        let registry = self.runtime_nominal_registry(activation_id, Some(node_id));
        let coerced = if spec.contains_nominal() {
            registry
                .coerce_value(&canonical, &spec, "value")
                .map_err(|error| {
                    let mut details = serde_json::json!({
                        "expected": format_type(&spec),
                        "actual": canonical.tag(),
                        "path": "value",
                        "variable": name,
                    });
                    if let Some(cause) = error.details.as_deref() {
                        details["cause"] = cause.clone();
                    }
                    self.boundary_coercion_error(
                        node_id,
                        node_name,
                        Some("value"),
                        "target",
                        "type.mismatch",
                        format!(
                            "var_set node '{}' ({}) cannot set variable '{}': {}",
                            node_id, node_name, name, error.message
                        ),
                        Some(details),
                        Some("TypeError".to_string()),
                    )
                })?
        } else {
            coerce_canonical_value(&canonical, &spec, "value").map_err(|exc| {
                self.boundary_coercion_error(
                    node_id,
                    node_name,
                    Some("value"),
                    "target",
                    "type.mismatch",
                    format!(
                        "var_set node '{}' ({}) cannot set variable '{}': {}",
                        node_id, node_name, name, exc
                    ),
                    Some(serde_json::json!({
                        "expected": format_type(&spec),
                        "actual": canonical.tag(),
                        "path": "value",
                        "variable": name,
                    })),
                    Some(exc.exception_type),
                )
            })?
        };
        {
            let activation = self.activation_mut(activation_id)?;
            let Some(Variable::Value { value, .. }) = activation.variables.get_mut(name) else {
                return Err(self.boundary_coercion_error(
                    node_id,
                    node_name,
                    Some("value"),
                    "target",
                    "variable.missing",
                    format!("graph variable '{}' is not available", name),
                    Some(serde_json::json!({"variable": name})),
                    Some("NodeError".to_string()),
                ));
            };
            *value = coerced.clone();
        }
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
                    let writers = region.variable_writers.entry(name.to_string()).or_default();
                    writers.insert(branch_index.unwrap_or(0));
                    let count = writers.len();
                    let branches: Vec<usize> = writers.iter().copied().collect();
                    let should_warn = count > 1 && !region.warned_variables.contains(name);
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
                    let region_string = format!("{instance_path}:fork:{fork_id}:{region_number}");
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
                        ("variableName", serde_json::Value::String(name.to_string())),
                        ("regionId", serde_json::Value::String(region_string.clone())),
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
                        abstract_node: false,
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

    pub(super) fn execute_var_set(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let name = node.variable_name.clone().unwrap_or_default();
        let value_pin = node
            .data_inputs
            .iter()
            .min_by_key(|binding| binding.ordinal)
            .map(|binding| binding.name.clone())
            .unwrap_or_else(|| "value".to_string());
        if inputs.is_empty() {
            let structured = StructuredError::boundary(
                "input.missing",
                format!("var_set node '{}' needs a value input", node.id),
            )
            .with_blame(ErrorBlame::new("target", node.id.clone()).with_pin(value_pin.clone()))
            .with_details(serde_json::json!({
                "pin": value_pin,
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
        }
        let value = inputs[0].clone();
        let updated = match self.set_var_value(
            activation_id,
            task.id,
            run.token_ctx.region_id,
            task.branch_index,
            &name,
            value.clone(),
            &node.id,
            &node.name,
        ) {
            Ok(updated) => updated,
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
            std::slice::from_ref(&value),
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
}
