//! Scheduler loop, invocation delivery, join merging, and task stepping.

use super::*;

type JoinArrival = (String, usize, usize, Scope);
type JoinMerge = (String, Vec<JoinArrival>);

impl Scheduler {
    pub(super) fn wake_jobs(&mut self, job_id: u64) {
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

    pub(super) fn wake_queue(&mut self, queue_ref: &QueueRef) {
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

    pub(super) fn wake_all_ready_waiters(&mut self) {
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
                if task
                    .waiting
                    .as_ref()
                    .map(|w| same_wait(w, &wait))
                    .unwrap_or(false)
                {
                    task.waiting = None;
                }
            }
            self.ready.push_back(task_id);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn submit_invocation(
        &mut self,
        spec: NodeSpec,
        inputs: Vec<RuntimeValue>,
        task_id: u64,
        activation_id: u64,
        node_id: &str,
        node_name: &str,
        deadline: Option<Instant>,
    ) -> Result<u64, ExecutionError> {
        if spec.is_primitive() {
            let structured = StructuredError::invocation(
                "primitive.in_process",
                format!(
                    "primitive node '{}' ({}) must execute in-process, not through a script worker",
                    node_name, node_id
                ),
            )
            .with_blame(ErrorBlame::new(
                "operation",
                spec.intrinsic.clone().unwrap_or_else(|| spec.name.clone()),
            ));
            return Err(ExecutionError::from_structured(structured));
        }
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
        let options = InvocationOptions::default().with_timeout_ms(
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
                cancel: cancel_flag.clone(),
            },
        );
        let pool = self.shared_pool.clone();
        let templates = self.prepared_templates.clone();
        let sender = self.invocation_tx.clone();
        let template_key = (activation_id, node_id.to_string());
        crate::task_pool::spawn_invocation(move || {
            let template = {
                let mut cache = templates
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(template) = cache.get(&template_key) {
                    Ok(template.clone())
                } else {
                    prepare_template(&spec).map(|template| {
                        let template = Arc::new(template);
                        cache.insert(template_key, template.clone());
                        template
                    })
                }
            };
            let result = template.and_then(|template| {
                template.execute_shared(&canonical_inputs, &options, &pool, cancel_flag)
            });
            let _ = sender.send(SchedulerEvent::Invocation(InvocationCompletion {
                invocation_id,
                result,
            }));
        });
        Ok(invocation_id)
    }

    pub(super) fn handle_invocation_completion(&mut self, completion: InvocationCompletion) {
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

    pub(super) fn fail_global(
        &mut self,
        error: ExecutionError,
        cancel_workers: bool,
    ) -> Result<(), ExecutionError> {
        if cancel_workers {
            for info in self.invocations.values() {
                info.cancel.store(true, Ordering::SeqCst);
            }
            self.teardown_all_live_sessions();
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

    pub(super) fn root_is_terminal(&self) -> bool {
        self.activations
            .get(&self.root_activation)
            .map(|activation| !matches!(activation.status, ActivationStatus::Active))
            .unwrap_or(false)
    }

    pub(super) fn execute(mut self) -> Result<RunResult, ExecutionError> {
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
        self.emit_trace_no_values(
            "run_started",
            &trace_context,
            None,
            None,
            Default::default(),
        );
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

    pub(super) fn run_loop(&mut self) -> Result<RunResult, ExecutionError> {
        loop {
            if let Err(error) = self.check_active() {
                let deadline_hit =
                    error.message.contains("timed out") || error.message.contains("cancelled");
                self.fail_global(error.clone(), deadline_hit)?;
            }
            if self.root_is_terminal() {
                if self.has_live_sessions() {
                    self.teardown_all_live_sessions();
                    continue;
                }
                if self.invocations.is_empty() {
                    return self.root_result();
                }
                // Settle in-flight calls, discarding results.
                match self.invocation_rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(SchedulerEvent::Invocation(completion)) => {
                        self.invocations.remove(&completion.invocation_id);
                    }
                    Ok(SchedulerEvent::Session(_)) => {}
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
            if !self.invocations.is_empty() || self.has_live_sessions() {
                let wait = match self.deadline {
                    Some(deadline) => deadline
                        .saturating_duration_since(Instant::now())
                        .max(Duration::from_millis(1)),
                    None => Duration::from_millis(50),
                };
                match self
                    .invocation_rx
                    .recv_timeout(wait.min(Duration::from_millis(50)))
                {
                    Ok(event) => self.handle_scheduler_event(event),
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
            // No runnable tasks, no in-flight invocations, and no live
            // persistent sessions. First drain any already-sent events.
            let mut handled_event = false;
            while let Ok(event) = self.invocation_rx.try_recv() {
                self.handle_scheduler_event(event);
                handled_event = true;
            }
            if handled_event {
                continue;
            }
            self.wake_all_ready_waiters();
            if !self.ready.is_empty() {
                continue;
            }
            if self.has_live_sessions() || !self.invocations.is_empty() {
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

    pub(super) fn deadlock_error(&self) -> ExecutionError {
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
        let message = format!(
            "graph execution deadlocked; suspended tasks: {}",
            parts.join("; ")
        );
        ExecutionError::from_structured(StructuredError::invocation("graph.deadlock", message))
    }

    pub(super) fn finish_root_idle(&mut self) -> Result<(), ExecutionError> {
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

    pub(super) fn root_result(&mut self) -> Result<RunResult, ExecutionError> {
        let activation = self.activation_ref(self.root_activation)?;
        match &activation.status {
            ActivationStatus::Returned { names, values } => Ok(RunResult {
                output_names: names.clone(),
                outputs: values.iter().map(runtime_value_to_json).collect(),
                records: activation.records.clone(),
                warnings: self.warnings.clone(),
                duration_ms: 0.0,
            }),
            ActivationStatus::Failed(error) => Err((**error).clone()),
            ActivationStatus::Cancelled => Err(ExecutionError::from_structured(
                StructuredError::cancelled("graph execution cancelled"),
            )),
            ActivationStatus::Active => Err(ExecutionError::new("graph execution still active")),
        }
    }

    pub(super) fn finalize_region(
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
        let mut merges: Vec<JoinMerge> = Vec::new();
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
                ("regionId", serde_json::Value::String(region_string.clone())),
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
            ("regionId", serde_json::Value::String(region_string.clone())),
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

    pub(super) fn step_task(&mut self, task: &mut Task) {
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
}
