//! Persistent invocation scheduler integration: session ownership, FIFO
//! triggers, per-trigger replies, fatal/closed routing, and scope teardown.

use super::*;
use crate::invoke::{pin_name_from_message, schema_for_spec, status_error};
use crate::session::{spawn_session_thread, SessionCommand, SessionEvent};
use saber_wire::{
    encode_canonical_value, NodePayloadSchema, SessionFrame, WorkerResponse,
    WORKER_PROTOCOL_VERSION,
};

impl Scheduler {
    fn canonical_persistent_inputs(
        &self,
        node: &BoundNode,
        inputs: &[RuntimeValue],
    ) -> Result<Vec<CanonicalValue>, ExecutionError> {
        inputs
            .iter()
            .map(|value| match value {
                RuntimeValue::Canonical(value) => Ok(value.clone()),
                other => Err(ExecutionError::new(format!(
                    "node '{}' ({}) cannot receive resource value {}",
                    node.id,
                    node.name,
                    other.describe()
                ))
                .with_node(Some(node.id.clone()), Some(node.name.clone()))),
            })
            .collect()
    }

    fn persistent_op_payload(
        &self,
        node: &BoundNode,
        canonical_inputs: &[CanonicalValue],
    ) -> Result<Vec<u8>, ExecutionError> {
        let Some(binding) = node.data_inputs.iter().find(|binding| binding.name == "op") else {
            return Ok(Vec::new());
        };
        let value = canonical_inputs
            .get(binding.ordinal)
            .cloned()
            .unwrap_or(CanonicalValue::Null);
        encode_canonical_value(&value).map_err(|error| {
            let blame = ErrorBlame::new("source", node.id.clone()).with_pin("op");
            ExecutionError::from_structured(
                StructuredError::boundary("output.type_mismatch", error.message)
                    .with_blame(blame),
            )
        })
    }

    fn persistent_input_error(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        inputs: &[RuntimeValue],
        error: saber_wire::PayloadError,
        language: &str,
    ) -> Result<(), ExecutionError> {
        let pin = pin_name_from_message(&error.message);
        let node_error = NodeRuntimeError::payload(
            error.exception_type,
            error.message,
            Some(node.name.clone()),
            Some(language.to_string()),
        )
        .with_code("type.mismatch")
        .with_pin(pin);
        let (structured, original_type, route) = node_error_parts(&node_error, node);
        self.route_or_fail_node_error(
            task,
            run,
            node,
            inputs,
            structured,
            original_type,
            route,
        )
    }

    pub(super) fn trigger_persistent_node(
        &mut self,
        task: &mut Task,
        run: &mut NodeRun,
        node: &BoundNode,
        definition: NodeSpec,
        inputs: Vec<RuntimeValue>,
    ) -> Result<(), ExecutionError> {
        let activation_id = task.activation_id;
        let key = (activation_id, node.id.clone());
        let canonical_inputs = self.canonical_persistent_inputs(node, &inputs)?;
        let op_payload = match self.persistent_op_payload(node, &canonical_inputs) {
            Ok(payload) => payload,
            Err(error) => {
                let structured = error.structured_error();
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
        let language = definition.language.clone().unwrap_or_default();

        match self.sessions.get(&key) {
            Some(SessionEntry::Closed) => {
                let structured = StructuredError::invocation(
                    "session.closed",
                    format!(
                        "persistent session for node '{}' ({}) is closed",
                        node.name, node.id
                    ),
                )
                .with_blame(ErrorBlame::new("worker", node.id.clone()));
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
            Some(SessionEntry::Live(session)) => {
                let schema = session.schema.clone();
                let command_tx = session.command_tx.clone();
                let session_cancel = session.cancel.clone();
                let encoded_inputs = match schema.encode_inputs(&canonical_inputs) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        return self.persistent_input_error(
                            task, run, node, &inputs, error, &language,
                        )
                    }
                };
                let invocation_id = self.next_invocation_id();
                let frame = SessionFrame::trigger(invocation_id, op_payload, encoded_inputs);
                if command_tx.send(SessionCommand::Trigger(frame)).is_err() {
                    if let Some(entry) = self.sessions.get_mut(&key) {
                        *entry = SessionEntry::Closed;
                    }
                    let structured = StructuredError::invocation(
                        "session.closed",
                        format!(
                            "persistent session for node '{}' ({}) is closed",
                            node.name, node.id
                        ),
                    )
                    .with_blame(ErrorBlame::new("worker", node.id.clone()));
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
                self.invocations.insert(
                    invocation_id,
                    InFlightInvocation {
                        task_id: task.id,
                        cancel: session_cancel,
                    },
                );
                if let Some(SessionEntry::Live(session)) = self.sessions.get_mut(&key) {
                    session.pending.insert(invocation_id, task.id);
                }
                task.stack.push(Frame::ScriptWait {
                    run: run.clone(),
                    invocation_id,
                    inputs,
                    kind: ScriptWaitKind::ScriptNode,
                });
                task.waiting = Some(WaitKind::Invocation(invocation_id));
                Ok(())
            }
            None => {
                let schema = match schema_for_spec(&definition) {
                    Ok(schema) => schema,
                    Err(error) => {
                        let (structured, original_type, route) = node_error_parts(&error, node);
                        return self.route_or_fail_node_error(
                            task,
                            run,
                            node,
                            &inputs,
                            structured,
                            original_type,
                            route,
                        );
                    }
                };
                if let Err(error) = schema.encode_inputs(&canonical_inputs) {
                    return self.persistent_input_error(
                        task, run, node, &inputs, error, &language,
                    );
                }
                let owner_invocation_id = self.next_invocation_id();
                let session_id = self.next_session_id();
                let cancel = Arc::new(AtomicBool::new(false));
                let (command_tx, command_rx) = mpsc::channel();
                let manager = spawn_session_thread(
                    session_id,
                    owner_invocation_id,
                    definition.clone(),
                    canonical_inputs,
                    command_rx,
                    cancel.clone(),
                    self.invocation_tx.clone(),
                );
                self.invocations.insert(
                    owner_invocation_id,
                    InFlightInvocation {
                        task_id: task.id,
                        cancel: cancel.clone(),
                    },
                );
                let mut pending = BTreeMap::new();
                pending.insert(owner_invocation_id, task.id);
                self.sessions.insert(
                    key,
                    SessionEntry::Live(PersistentSession {
                        session_id,
                        schema,
                        node_name: node.name.clone(),
                        language,
                        rust_backend: definition.language.as_deref() == Some("rust"),
                        owner_invocation_id,
                        command_tx,
                        cancel,
                        manager: Some(manager),
                        pending,
                    }),
                );
                task.stack.push(Frame::ScriptWait {
                    run: run.clone(),
                    invocation_id: owner_invocation_id,
                    inputs,
                    kind: ScriptWaitKind::ScriptNode,
                });
                task.waiting = Some(WaitKind::Invocation(owner_invocation_id));
                Ok(())
            }
        }
    }

    fn session_key_for_id(&self, session_id: u64) -> Option<(u64, String)> {
        self.sessions.iter().find_map(|(key, entry)| match entry {
            SessionEntry::Live(session) if session.session_id == session_id => Some(key.clone()),
            _ => None,
        })
    }

    pub(super) fn resolve_invocation_result(
        &mut self,
        invocation_id: u64,
        task_id: Option<u64>,
        result: Result<Vec<CanonicalValue>, NodeRuntimeError>,
    ) {
        self.invocations.remove(&invocation_id);
        self.invocation_results.insert(invocation_id, result);
        if let Some(task_id) = task_id {
            if let Some(task) = self.tasks.get_mut(&task_id) {
                if matches!(
                    task.waiting,
                    Some(WaitKind::Invocation(id)) if id == invocation_id
                ) {
                    task.waiting = None;
                    self.ready.push_back(task_id);
                }
            }
        }
    }

    fn session_closed_node_error(node_name: &str, language: &str) -> NodeRuntimeError {
        NodeRuntimeError::invocation(
            "SessionClosed",
            format!("persistent session for node '{node_name}' is closed"),
            None,
            Some(node_name.to_string()),
            Some(language.to_string()),
        )
        .with_code("session.closed")
    }

    fn frame_outcome(
        frame: &SessionFrame,
        schema: &NodePayloadSchema,
        node_name: &str,
        language: &str,
        rust_backend: bool,
    ) -> Result<Vec<CanonicalValue>, NodeRuntimeError> {
        if frame.status == 0 {
            return schema.decode_outputs(&frame.outputs).map_err(|error| {
                let pin = pin_name_from_message(&error.message);
                let _ = rust_backend;
                NodeRuntimeError::payload(
                    error.exception_type,
                    error.message,
                    Some(node_name.to_string()),
                    Some(language.to_string()),
                )
                .with_code("output.type_mismatch")
                .with_pin(pin)
            });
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
            return Err(NodeRuntimeError::invocation(
                "HandlerError",
                message,
                Some(frame.error_stack.clone()),
                Some(node_name.to_string()),
                Some(language.to_string()),
            )
            .with_code(code));
        }
        let response = WorkerResponse {
            protocol_version: WORKER_PROTOCOL_VERSION,
            request_id: frame.id,
            status: frame.status,
            outputs: frame.outputs.clone(),
            error_type: frame.error_type.clone(),
            error_message: frame.error_message.clone(),
            error_stack: frame.error_stack.clone(),
        };
        let mut error = status_error(response, node_name, language, rust_backend);
        if !frame.error_code.is_empty() {
            error = error.with_code(frame.error_code.clone());
        }
        Err(error)
    }

    fn handle_session_reply(
        &mut self,
        session_id: u64,
        trigger_id: u64,
        frame: SessionFrame,
    ) {
        let Some(key) = self.session_key_for_id(session_id) else {
            return;
        };
        let info = match self.sessions.get_mut(&key) {
            Some(SessionEntry::Live(session)) => {
                let Some(task_id) = session.pending.remove(&trigger_id) else {
                    return;
                };
                (
                    task_id,
                    session.schema.clone(),
                    session.node_name.clone(),
                    session.language.clone(),
                    session.rust_backend,
                )
            }
            _ => return,
        };
        let (task_id, schema, node_name, language, rust_backend) = info;
        let result = Self::frame_outcome(&frame, &schema, &node_name, &language, rust_backend);
        self.resolve_invocation_result(trigger_id, Some(task_id), result);
    }

    fn handle_session_complete(&mut self, session_id: u64, frame: SessionFrame) {
        let Some(key) = self.session_key_for_id(session_id) else {
            return;
        };
        let entry = self.sessions.remove(&key);
        let Some(SessionEntry::Live(mut session)) = entry else {
            return;
        };
        self.sessions.insert(key, SessionEntry::Closed);
        let owner_id = session.owner_invocation_id;
        let owner_result = Self::frame_outcome(
            &frame,
            &session.schema,
            &session.node_name,
            &session.language,
            session.rust_backend,
        );
        let fatal_error = owner_result.as_ref().err().cloned();
        let mut pending = std::mem::take(&mut session.pending);
        // Ensure the owner always resolves even if pending lost its entry.
        pending.entry(owner_id).or_insert_with(|| {
            self.invocations
                .get(&owner_id)
                .map(|info| info.task_id)
                .unwrap_or(0)
        });
        let _ = session.cancel.store(true, Ordering::SeqCst);
        for (trigger_id, task_id) in pending {
            let task_id = if task_id == 0 { None } else { Some(task_id) };
            let result = if trigger_id == owner_id {
                owner_result.clone()
            } else if let Some(error) = &fatal_error {
                Err(error.clone())
            } else {
                Err(Self::session_closed_node_error(
                    &session.node_name,
                    &session.language,
                ))
            };
            self.resolve_invocation_result(trigger_id, task_id, result);
        }
        drop(session.command_tx);
        if let Some(handle) = session.manager.take() {
            let _ = handle.join();
        }
    }

    fn handle_session_fatal(&mut self, session_id: u64, error: NodeRuntimeError) {
        let Some(key) = self.session_key_for_id(session_id) else {
            return;
        };
        let entry = self.sessions.remove(&key);
        let Some(SessionEntry::Live(mut session)) = entry else {
            return;
        };
        self.sessions.insert(key, SessionEntry::Closed);
        let _ = session.cancel.store(true, Ordering::SeqCst);
        let pending = std::mem::take(&mut session.pending);
        drop(session.command_tx);
        if let Some(handle) = session.manager.take() {
            let _ = handle.join();
        }
        for (trigger_id, task_id) in pending {
            self.resolve_invocation_result(trigger_id, Some(task_id), Err(error.clone()));
        }
    }

    pub(super) fn handle_session_event(&mut self, event: SessionEvent) {
        match event {
            SessionEvent::Reply {
                session_id,
                trigger_id,
                frame,
            } => self.handle_session_reply(session_id, trigger_id, frame),
            SessionEvent::Complete { session_id, frame } => {
                self.handle_session_complete(session_id, frame)
            }
            SessionEvent::Fatal { session_id, error } => {
                self.handle_session_fatal(session_id, error)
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
        self.sessions
            .values()
            .any(|entry| matches!(entry, SessionEntry::Live(_)))
    }

    pub(super) fn teardown_sessions_for_activations(&mut self, activations: &BTreeSet<u64>) {
        let keys: Vec<(u64, String)> = self
            .sessions
            .keys()
            .filter(|(activation_id, _)| activations.contains(activation_id))
            .cloned()
            .collect();
        for key in keys {
            let entry = self.sessions.remove(&key);
            let Some(SessionEntry::Live(mut session)) = entry else {
                continue;
            };
            let _ = session.command_tx.send(SessionCommand::Cancel);
            session.cancel.store(true, Ordering::SeqCst);
            let pending = std::mem::take(&mut session.pending);
            for (trigger_id, _) in pending {
                if let Some(info) = self.invocations.remove(&trigger_id) {
                    info.cancel.store(true, Ordering::SeqCst);
                }
                self.invocation_results.remove(&trigger_id);
            }
            drop(session.command_tx);
            if let Some(handle) = session.manager.take() {
                let _ = handle.join();
            }
        }
    }

    pub(super) fn teardown_sessions_for_activation(&mut self, activation_id: u64) {
        let mut ids = BTreeSet::new();
        ids.insert(activation_id);
        self.teardown_sessions_for_activations(&ids);
    }

    pub(super) fn teardown_all_live_sessions(&mut self) {
        let ids: BTreeSet<u64> = self
            .sessions
            .iter()
            .filter_map(|((activation_id, _), entry)| match entry {
                SessionEntry::Live(_) => Some(*activation_id),
                SessionEntry::Closed => None,
            })
            .collect();
        if !ids.is_empty() {
            self.teardown_sessions_for_activations(&ids);
        }
    }
}
