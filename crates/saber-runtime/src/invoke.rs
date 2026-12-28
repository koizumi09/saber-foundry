//! High-level script node invocation through worker protocol v4.

use std::path::Path;
use std::sync::{Arc, Mutex};

use saber_compiler::{
    compile_script_node, catalog::resolve_path, NodeKind, NodeSpec,
};
use saber_wire::{
    format_type, CanonicalValue, InvocationMode, NodeContract, NominalRegistry, NominalType,
    NodePayloadSchema, PinContract, PinSchema, TypeSpec, WorkerRequest, WorkerResponse,
};

use crate::error::{ErrorCategory, NodeRuntimeError};
use crate::pool::{InvocationOptions, WorkerPool};
use crate::python_worker::{language_worker_command, WorkerCommand};

fn build_schema(spec: &NodeSpec) -> Result<NodePayloadSchema, NodeRuntimeError> {
    let node_name = Some(spec.name.clone());
    let language = spec.language.clone();
    let mut inputs = Vec::new();
    for pin in &spec.inputs {
        let schema = PinSchema::from_type_with_types(
            pin.name.clone(),
            pin.type_name.trim(),
            &spec.types,
        )
        .map_err(|error| {
            NodeRuntimeError::setup(
                format!(
                    "node '{}' has an unsupported pin type: {}",
                    spec.name, error.message
                ),
                node_name.clone(),
                language.clone(),
            )
        })?;
        inputs.push(schema);
    }
    let mut outputs = Vec::new();
    for pin in &spec.outputs {
        let schema = PinSchema::from_type_with_types(
            pin.name.clone(),
            pin.type_name.trim(),
            &spec.types,
        )
        .map_err(|error| {
            NodeRuntimeError::setup(
                format!(
                    "node '{}' has an unsupported pin type: {}",
                    spec.name, error.message
                ),
                node_name.clone(),
                language.clone(),
            )
        })?;
        outputs.push(schema);
    }
    NodePayloadSchema::new_with_types(inputs, outputs, spec.types.clone()).map_err(|error| {
        NodeRuntimeError::setup(
            format!(
                "node '{}' has an unsupported pin type: {}",
                spec.name, error.message
            ),
            node_name,
            language,
        )
    })
}

fn expand_alias(types: &NominalRegistry, spec: &TypeSpec) -> TypeSpec {
    let mut current = spec.clone();
    let mut seen: Vec<String> = Vec::new();
    loop {
        let TypeSpec::Nominal { name, args } = &current else {
            return current;
        };
        if matches!(name.as_str(), "Value" | "Result" | "Error") {
            return current;
        }
        let Some(entry) = types.get(name) else {
            return current;
        };
        let NominalType::Alias(target) = &entry.decl else {
            return current;
        };
        if seen.iter().any(|seen| seen == name) || entry.type_params.len() != args.len() {
            return current;
        }
        seen.push(name.clone());
        let bindings: std::collections::BTreeMap<String, TypeSpec> = entry
            .type_params
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        current = target.substitute(&bindings);
    }
}

/// Wire contract pin type string. Transparent nominal aliases are erased to
/// their target type so workers (which have no catalog registry) parse the
/// actual wire shape; records/enums/`Result`/`Error` keep their type names
/// and are treated dynamically by workers.
fn contract_type_name(spec: &NodeSpec, pin: &saber_compiler::catalog::PinSpec) -> String {
    let schema = saber_schema::TypeSystemIndex::shared();
    let type_context = spec.type_context();
    match TypeSpec::parse_in_context(pin.type_name.trim(), schema, &type_context) {
        Ok(parsed) => {
            let resolved = expand_alias(&spec.types, &parsed);
            if resolved == parsed {
                pin.type_name.trim().to_string()
            } else {
                format_type(&resolved)
            }
        }
        Err(_) => pin.type_name.trim().to_string(),
    }
}

fn contract_for(spec: &NodeSpec) -> NodeContract {
    let inputs = spec
        .inputs
        .iter()
        .map(|pin| PinContract::new(pin.name.clone(), contract_type_name(spec, pin)))
        .collect();
    let outputs = spec
        .outputs
        .iter()
        .map(|pin| PinContract::new(pin.name.clone(), contract_type_name(spec, pin)))
        .collect();
    NodeContract::new(inputs, outputs)
}

fn catalog_root_string(spec: &NodeSpec, script: &Path) -> String {
    let root = spec
        .catalog_dir
        .as_ref()
        .map(|path| resolve_path(path))
        .or_else(|| script.parent().map(resolve_path))
        .unwrap_or_else(|| Path::new(".").to_path_buf());
    root.to_string_lossy().to_string()
}

fn worker_request(
    spec: &NodeSpec,
    script: &Path,
    language: &str,
    encoded_inputs: Vec<u8>,
    options: &InvocationOptions,
) -> WorkerRequest {
    let files = spec
        .files
        .iter()
        .map(|path| resolve_path(path).to_string_lossy().to_string())
        .collect::<Vec<_>>();
    WorkerRequest::new(spec.name.clone(), contract_for(spec), encoded_inputs)
        .with_language(language.to_string())
        .with_language_version(spec.language_version.clone().unwrap_or_default())
        .with_catalog_root(catalog_root_string(spec, script))
        .with_script_path(resolve_path(script).to_string_lossy().to_string())
        .with_files(files)
        .with_timeout_ms(options.timeout_ms)
}

fn pin_from_message(message: &str) -> Option<String> {
    for prefix in ["output '", "input '"] {
        if let Some(index) = message.find(prefix) {
            let rest = &message[index + prefix.len()..];
            if let Some(end) = rest.find('\'') {
                return Some(rest[..end].to_string());
            }
        }
    }
    None
}

pub(crate) fn schema_for_spec(spec: &NodeSpec) -> Result<NodePayloadSchema, NodeRuntimeError> {
    build_schema(spec)
}

pub(crate) fn pin_name_from_message(message: &str) -> Option<String> {
    pin_from_message(message)
}

pub(crate) struct PreparedPersistent {
    pub(crate) command: WorkerCommand,
    pub(crate) request: WorkerRequest,
    pub(crate) node_name: String,
    pub(crate) language: String,
}

/// Prepare the dedicated long-lived worker invocation for a persistent node.
/// The first trigger's inputs travel in the start request; subsequent triggers
/// use session frames over the same request/response streams.
pub(crate) fn prepare_persistent(
    spec: &NodeSpec,
    inputs: &[CanonicalValue],
    options: &InvocationOptions,
    owner_request_id: u64,
) -> Result<PreparedPersistent, NodeRuntimeError> {
    let node_name = Some(spec.name.clone());
    if spec.language.as_deref() == Some("rust") {
        return Err(NodeRuntimeError::setup(
            format!(
                "node '{}': persistent invocation is not supported for Rust nodes yet",
                spec.name
            ),
            node_name,
            Some("rust".to_string()),
        )
        .with_code("persistent.rust_unsupported"));
    }
    let mut prepared = prepare_invocation(spec, inputs, options)?;
    prepared.request.invocation = InvocationMode::Persistent;
    prepared.request.request_id = owner_request_id;
    Ok(PreparedPersistent {
        command: prepared.command,
        request: prepared.request,
        node_name: prepared.node_name,
        language: prepared.language,
    })
}

pub(crate) fn status_error(
    response: WorkerResponse,
    node_name: &str,
    language: &str,
    rust_backend: bool,
) -> NodeRuntimeError {
    let status = response.status;
    match status {
        0 => unreachable!("success is handled before status_error"),
        1 => {
            if response.error_type == "NodePayloadError" {
                let actual_type = if response.error_stack.is_empty() {
                    "TypeError".to_string()
                } else {
                    response.error_stack
                };
                let pin = pin_from_message(&response.error_message);
                NodeRuntimeError::payload(
                    actual_type,
                    &response.error_message,
                    Some(node_name.to_string()),
                    Some(language.to_string()),
                )
                .with_code("output.type_mismatch")
                .with_pin(pin)
            } else {
                let error_type = if response.error_type.is_empty() {
                    if rust_backend {
                        "RustError".to_string()
                    } else {
                        "NodeError".to_string()
                    }
                } else {
                    response.error_type
                };
                let message = if response.error_message.is_empty() {
                    error_type.clone()
                } else {
                    response.error_message
                };
                let stack = if response.error_stack.is_empty() {
                    Some(message.clone())
                } else {
                    Some(response.error_stack)
                };
                let code = if error_type == "panic" {
                    "node.panic"
                } else {
                    "node.exception"
                };
                NodeRuntimeError::invocation(
                    error_type,
                    message,
                    stack,
                    Some(node_name.to_string()),
                    Some(language.to_string()),
                )
                .with_code(code)
            }
        }
        2 => {
            let message = if !response.error_message.is_empty() {
                response.error_message
            } else if !response.error_type.is_empty() {
                response.error_type.clone()
            } else {
                "worker setup failed".to_string()
            };
            if response.error_type == "NodeCompileError" {
                NodeRuntimeError::compile(
                    message,
                    Some(node_name.to_string()),
                    Some(language.to_string()),
                )
                .with_code("node.compile")
            } else if response.error_type == "ProtocolError" {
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
            } else {
                NodeRuntimeError::setup(
                    message,
                    Some(node_name.to_string()),
                    Some(language.to_string()),
                )
                .with_code("worker.setup")
            }
        }
        other => NodeRuntimeError::setup(
            format!(
                "worker for node '{node_name}' returned unknown status {other}"
            ),
            Some(node_name.to_string()),
            Some(language.to_string()),
        )
        .with_code("worker.setup"),
    }
}

pub(crate) struct PreparedInvocation {
    command: WorkerCommand,
    request: WorkerRequest,
    schema: NodePayloadSchema,
    node_name: String,
    language: String,
    rust_backend: bool,
    options: InvocationOptions,
}

impl PreparedInvocation {
    fn finish_response(
        &self,
        response: WorkerResponse,
    ) -> Result<Vec<CanonicalValue>, NodeRuntimeError> {
        if response.status != 0 {
            return Err(status_error(
                response,
                &self.node_name,
                &self.language,
                self.rust_backend,
            ));
        }
        self.schema.decode_outputs(&response.outputs).map_err(|error| {
            let pin = pin_from_message(&error.message);
            let _ = self.rust_backend;
            NodeRuntimeError::payload(
                error.exception_type,
                error.message,
                Some(self.node_name.clone()),
                Some(self.language.clone()),
            )
            .with_code("output.type_mismatch")
            .with_pin(pin)
        })
    }

    pub(crate) fn execute_sync(
        self,
        pool: &mut WorkerPool,
    ) -> Result<Vec<CanonicalValue>, NodeRuntimeError> {
        let response = pool.invoke_request(
            &self.command,
            &self.request,
            &self.options,
            &self.node_name,
            &self.language,
        )?;
        self.finish_response(response)
    }

    pub(crate) fn execute_shared(
        self,
        pool: &Arc<Mutex<WorkerPool>>,
        cancel: Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<Vec<CanonicalValue>, NodeRuntimeError> {
        let (worker, request_id) = {
            let mut guard = pool.lock().map_err(|_| {
                NodeRuntimeError::setup(
                    "worker pool lock was poisoned",
                    Some(self.node_name.clone()),
                    Some(self.language.clone()),
                )
            })?;
            let mut worker =
                guard.acquire_worker(&self.command, &self.node_name, &self.language)?;
            let request_id = guard.next_id();
            let _ = &mut worker;
            (worker, request_id)
        };
        let mut worker = worker;
        let mut request = self.request.clone();
        request.request_id = request_id;
        if request.timeout_ms == 0 && self.options.timeout_ms != 0 {
            request.timeout_ms = self.options.timeout_ms;
        }
        let result = (|| -> Result<WorkerResponse, NodeRuntimeError> {
            worker
                .send_request(&request, &self.node_name, &self.language)
                .map_err(|error| error.with_language_if_missing(&self.language))?;
            worker
                .await_response(
                    request_id,
                    &self.node_name,
                    &self.language,
                    self.options.deadline,
                    Some(&cancel),
                )
                .map_err(|error| error.with_language_if_missing(&self.language))
        })();
        match result {
            Ok(response) => {
                if worker.is_alive() {
                    if let Ok(mut guard) = pool.lock() {
                        guard.release_worker(&self.command, worker);
                    }
                }
                self.finish_response(response)
            }
            Err(error) => {
                drop(worker);
                Err(error)
            }
        }
    }
}

pub(crate) fn prepare_invocation(
    spec: &NodeSpec,
    inputs: &[CanonicalValue],
    options: &InvocationOptions,
) -> Result<PreparedInvocation, NodeRuntimeError> {
    let node_name = spec.name.clone();
    let language = spec.language.clone().unwrap_or_default();
    let language_opt = if language.is_empty() {
        None
    } else {
        Some(language.clone())
    };
    if spec.is_primitive() || spec.kind == NodeKind::Primitive {
        return Err(NodeRuntimeError::setup(
            format!(
                "node '{}' is a floor primitive and must execute in-process, not as a script worker",
                spec.name
            ),
            Some(node_name),
            language_opt,
        )
        .with_code("primitive.in_process"));
    }
    if spec.is_graph() || spec.kind != NodeKind::Script {
        return Err(NodeRuntimeError::setup(
            format!(
                "node '{}' is a graph node and cannot be invoked as a script node",
                spec.name
            ),
            Some(node_name),
            language_opt,
        ));
    }
    let Some(script) = &spec.script else {
        return Err(NodeRuntimeError::setup(
            format!("node '{}' has no script", spec.name),
            Some(node_name),
            language_opt,
        ));
    };
    if language.is_empty() {
        return Err(NodeRuntimeError::setup(
            format!("node '{}' uses unsupported language 'None'", spec.name),
            Some(node_name),
            language_opt,
        ));
    }
    let schema = build_schema(spec)?;
    let encoded_inputs = schema.encode_inputs(inputs).map_err(|error| {
        let pin = pin_from_message(&error.message);
        NodeRuntimeError::payload(
            error.exception_type,
            error.message,
            Some(node_name.clone()),
            Some(language.clone()),
        )
        .with_code("type.mismatch")
        .with_pin(pin)
    })?;

    if language == "rust" {
        let artifact = compile_script_node(spec).map_err(|error| {
            if error.error_type == "NodeCompileError" {
                NodeRuntimeError::compile(
                    error.message,
                    Some(node_name.clone()),
                    Some("rust".to_string()),
                )
            } else {
                NodeRuntimeError::setup(
                    error.message,
                    Some(node_name.clone()),
                    Some("rust".to_string()),
                )
            }
        })?;
        let Some(binary) = artifact.path else {
            return Err(NodeRuntimeError::setup(
                format!(
                    "node '{}' Rust compilation produced no executable artifact",
                    spec.name
                ),
                Some(node_name),
                Some("rust".to_string()),
            ));
        };
        let command = WorkerCommand::new(binary);
        let request = worker_request(spec, script, "rust", encoded_inputs, options);
        return Ok(PreparedInvocation {
            command,
            request,
            schema,
            node_name,
            language: "rust".to_string(),
            rust_backend: true,
            options: options.clone(),
        });
    }

    let command = language_worker_command(&language).map_err(|error| {
        error
            .with_language_if_missing(&language)
            .with_node_if_missing(&node_name)
    })?;
    let request = worker_request(spec, script, &language, encoded_inputs, options);
    Ok(PreparedInvocation {
        command,
        request,
        schema,
        node_name,
        language,
        rust_backend: false,
        options: options.clone(),
    })
}

fn primitive_failure_to_node_error(
    failure: crate::primitive::PrimitiveFailure,
    spec: &NodeSpec,
) -> NodeRuntimeError {
    let structured = failure.structured;
    let category = structured.category;
    let code = structured.code.clone();
    let message = structured.message.clone();
    let pin = structured.blame.as_ref().and_then(|blame| blame.pin.clone());
    let error = match category {
        ErrorCategory::Compile => {
            NodeRuntimeError::compile(message, Some(spec.name.clone()), None)
        }
        ErrorCategory::Setup => NodeRuntimeError::setup(message, Some(spec.name.clone()), None),
        ErrorCategory::Boundary => {
            NodeRuntimeError::payload("TypeError", message, Some(spec.name.clone()), None)
        }
        ErrorCategory::Invocation => {
            NodeRuntimeError::invocation("NodeError", message, None, Some(spec.name.clone()), None)
        }
        ErrorCategory::Protocol => {
            NodeRuntimeError::protocol(message, Some(spec.name.clone()), None)
        }
        ErrorCategory::Timeout => NodeRuntimeError::timeout(message, Some(spec.name.clone()), None),
        ErrorCategory::Cancelled => {
            NodeRuntimeError::cancelled(message, Some(spec.name.clone()), None)
        }
    };
    error.with_code(code).with_pin(pin)
}

impl WorkerPool {
    pub fn invoke_script_node(
        &mut self,
        spec: &NodeSpec,
        inputs: &[CanonicalValue],
        options: &InvocationOptions,
    ) -> Result<Vec<CanonicalValue>, NodeRuntimeError> {
        if spec.is_primitive() || spec.kind == NodeKind::Primitive {
            return crate::primitive::evaluate_primitive_spec(spec, inputs)
                .map(|success| success.outputs)
                .map_err(|failure| primitive_failure_to_node_error(failure, spec));
        }
        let prepared = prepare_invocation(spec, inputs, options)?;
        prepared.execute_sync(self)
    }
}

trait ErrorContextExt {
    fn with_node_if_missing(self, node_name: &str) -> Self;
}

impl ErrorContextExt for NodeRuntimeError {
    fn with_node_if_missing(mut self, node_name: &str) -> Self {
        if self.node_name.is_none() {
            self.node_name = Some(node_name.to_string());
        }
        self
    }
}
