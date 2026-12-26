//! Sequence and fork control-flow builtins.

use super::*;

impl Scheduler {
    pub(super) fn handle_sequence_next(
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

    pub(super) fn execute_fork(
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
            self.finalize_region(activation_id, region_id)?;
            task.done = true;
            return Ok(());
        }
        task.waiting = Some(WaitKind::Region(region_id));
        Ok(())
    }
}
