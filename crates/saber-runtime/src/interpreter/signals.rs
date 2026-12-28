//! Signal dispatch, listener activation, and emit suspension handling.

use super::*;

impl Scheduler {
    pub(super) fn enter_signals(&mut self, activation_id: u64) -> Result<(), ExecutionError> {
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
                let already = channel.listeners.iter().any(|target| {
                    target.owner_activation_id == activation_id && target.listener_id == node.id
                });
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

    pub(super) fn exit_signals(&mut self, activation_id: u64) {
        let registrations = match self.activations.get_mut(&activation_id) {
            Some(activation) => std::mem::take(&mut activation.registrations),
            None => return,
        };
        for (key, _slot) in registrations {
            if let Some(channel) = self.signals.get_mut(&key) {
                channel
                    .listeners
                    .retain(|target| !(target.owner_activation_id == activation_id));
            }
        }
    }

    pub(super) fn signal_channel_snapshot(&self, key: &str) -> Vec<ListenerTarget> {
        self.signals
            .get(key)
            .map(|channel| channel.listeners.clone())
            .unwrap_or_default()
    }

    pub(super) fn execute_emit_start(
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
        let mode = node
            .event_mode
            .clone()
            .unwrap_or_else(|| "sequence".to_string());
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
                    let child_id =
                        self.spawn_listener_activation(activation_id, &target, snapshot)?;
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

    pub(super) fn spawn_listener_activation(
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
        let instance_path = format!("{}/listener:{}", target.instance_path, target.listener_id);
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
    pub(super) fn handle_emit_wait(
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
                    outcomes.insert(index, Err(*error));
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
                self.activation_mut(activation_id)?
                    .records
                    .extend(records.clone());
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
                {
                    let records = outcome?;
                    self.activation_mut(activation_id)?.records.extend(records);
                }
            }
        }
        let node = self.activation_node(activation_id, &run.node_id)?;
        self.emit_tokens(task, &node.id, &node.name, &[0], &ctx)
    }
}
