//! High-level script node invocation through worker protocol v6.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use saber_compiler::{catalog::resolve_path, compile_script_node, NodeKind, NodeSpec};
use saber_wire::{
    format_type, CanonicalValue, NodeContract, NodePayloadSchema, NominalRegistry, NominalType,
    PinContract, PinSchema, TypeSpec, WorkerRequest, WorkerResponse,
};

use crate::error::{ErrorCategory, NodeRuntimeError};
use crate::pool::{InvocationOptions, WorkerPool};
use crate::python_worker::{language_worker_command, WorkerCommand};

fn build_schema(spec: &NodeSpec) -> Result<NodePayloadSchema, NodeRuntimeError> {
    let node_name = Some(spec.name.clone());
    let language = spec.language.clone();
    let mut inputs = Vec::new();
    for pin in &spec.inputs {
        let schema =
            PinSchema::from_type_with_types(pin.name.clone(), pin.type_name.trim(), &spec.types)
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
        let schema =
            PinSchema::from_type_with_types(pin.name.clone(), pin.type_name.trim(), &spec.types)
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

fn expand_aliases(types: &NominalRegistry, spec: &TypeSpec, seen: &mut Vec<String>) -> TypeSpec {
    match spec {
        TypeSpec::List(item) => TypeSpec::List(Box::new(expand_aliases(types, item, seen))),
        TypeSpec::Map(item) => TypeSpec::Map(Box::new(expand_aliases(types, item, seen))),
        TypeSpec::Queue(item) => TypeSpec::Queue(Box::new(expand_aliases(types, item, seen))),
        TypeSpec::Nominal { name, args } => {
            let args: Vec<TypeSpec> = args
                .iter()
                .map(|arg| expand_aliases(types, arg, seen))
                .collect();
            if matches!(name.as_str(), "Value" | "Result" | "Error") {
                return TypeSpec::Nominal {
                    name: name.clone(),
                    args,
                };
            }
            let Some(entry) = types.get(name) else {
                return TypeSpec::Nominal {
                    name: name.clone(),
                    args,
                };
            };
            let NominalType::Alias(target) = &entry.decl else {
                return TypeSpec::Nominal {
                    name: name.clone(),
                    args,
                };
            };
            if seen.iter().any(|seen| seen == name) || entry.type_params.len() != args.len() {
                return TypeSpec::Nominal {
                    name: name.clone(),
                    args,
                };
            }
            seen.push(name.clone());
            let bindings: std::collections::BTreeMap<String, TypeSpec> =
                entry.type_params.iter().cloned().zip(args).collect();
            let resolved = target.substitute(&bindings);
            let expanded = expand_aliases(types, &resolved, seen);
            seen.pop();
            expanded
        }
        other => other.clone(),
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
            let resolved = expand_aliases(&spec.types, &parsed, &mut Vec::new());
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
        .map(|pin| {
            PinContract::new(pin.name.clone(), contract_type_name(spec, pin))
                .with_output_group(pin.output_group() as u32)
        })
        .collect();
    let exec_in_names = (0..spec.exec.inputs)
        .map(|ordinal| {
            spec.exec_input_name(ordinal)
                .map(str::to_string)
                .unwrap_or_else(|| format!("in{ordinal}"))
        })
        .collect();
    let exec_out_names = (0..spec.exec.outputs)
        .map(|ordinal| {
            spec.exec_output_name(ordinal)
                .map(str::to_string)
                .unwrap_or_else(|| format!("out{ordinal}"))
        })
        .collect();
    NodeContract::new(inputs, outputs).with_exec_names(exec_in_names, exec_out_names)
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

fn worker_request(spec: &NodeSpec, script: &Path, language: &str) -> WorkerRequest {
    let files = spec
        .files
        .iter()
        .map(|path| resolve_path(path).to_string_lossy().to_string())
        .collect::<Vec<_>>();
    WorkerRequest::new(spec.name.clone(), contract_for(spec), Vec::new())
        .with_event_component(false)
        .with_function_name(spec.function_name.clone())
        .with_language(language.to_string())
        .with_language_version(spec.language_version.clone().unwrap_or_default())
        .with_catalog_root(catalog_root_string(spec, script))
        .with_script_path(resolve_path(script).to_string_lossy().to_string())
        .with_files(files)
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

pub(crate) struct PreparedComponentSession {
    pub(crate) command: WorkerCommand,
    pub(crate) request: WorkerRequest,
    pub(crate) node_name: String,
    pub(crate) language: String,
}

/// Prepare the dedicated long-lived worker for an event-component session.
/// Regular inputs and queue batches travel on subsequent `COMMAND` frames, so
/// the start request carries no input payload.
pub(crate) fn prepare_component_session(
    spec: &NodeSpec,
) -> Result<PreparedComponentSession, NodeRuntimeError> {
    let (node_name, language, script) = script_target(spec)?;
    let schema = build_schema(spec)?;
    let template = prepare_template_rest(spec, schema.clone(), node_name, language, script)?;
    let mut request = template.request.clone();
    request.event_component = true;
    request.inputs.clear();
    request.timeout_ms = 0;
    Ok(PreparedComponentSession {
        command: template.command,
        request,
        node_name: template.node_name,
        language: template.language,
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
            } else if response.error_type == "DecodeError" {
                let actual_type =
                    if response.error_stack.is_empty() || response.error_stack == message {
                        "TypeError".to_string()
                    } else {
                        response.error_stack
                    };
                let pin = pin_from_message(&message);
                NodeRuntimeError::payload(
                    actual_type,
                    message,
                    Some(node_name.to_string()),
                    Some(language.to_string()),
                )
                .with_code("type.mismatch")
                .with_pin(pin)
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
            format!("worker for node '{node_name}' returned unknown status {other}"),
            Some(node_name.to_string()),
            Some(language.to_string()),
        )
        .with_code("worker.setup"),
    }
}

fn script_target(spec: &NodeSpec) -> Result<(String, String, PathBuf), NodeRuntimeError> {
    let node_name = spec.name.clone();
    let language = spec.language.clone().unwrap_or_default();
    let language_opt = if language.is_empty() {
        None
    } else {
        Some(language.clone())
    };
    if spec.is_primitive() {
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
    Ok((node_name, language, script.clone()))
}

fn encode_inputs_for(
    schema: &NodePayloadSchema,
    inputs: &[CanonicalValue],
    node_name: &str,
    language: &str,
) -> Result<Vec<u8>, NodeRuntimeError> {
    schema.encode_inputs(inputs).map_err(|error| {
        let pin = pin_from_message(&error.message);
        NodeRuntimeError::payload(
            error.exception_type,
            error.message,
            Some(node_name.to_string()),
            Some(language.to_string()),
        )
        .with_code("type.mismatch")
        .with_pin(pin)
    })
}

#[derive(Clone)]
pub(crate) struct PreparedTemplate {
    command: WorkerCommand,
    request: WorkerRequest,
    schema: NodePayloadSchema,
    node_name: String,
    language: String,
    rust_backend: bool,
}

impl PreparedTemplate {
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
        self.schema
            .decode_outputs(&response.outputs)
            .map_err(|error| {
                let pin = pin_from_message(&error.message);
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

    fn build_request(
        &self,
        inputs: &[CanonicalValue],
        options: &InvocationOptions,
    ) -> Result<WorkerRequest, NodeRuntimeError> {
        let encoded_inputs =
            encode_inputs_for(&self.schema, inputs, &self.node_name, &self.language)?;
        let mut request = self.request.clone();
        request.inputs = encoded_inputs;
        request.timeout_ms = options.timeout_ms;
        Ok(request)
    }

    fn execute_prepared_sync(
        &self,
        request: &WorkerRequest,
        options: &InvocationOptions,
        pool: &mut WorkerPool,
    ) -> Result<Vec<CanonicalValue>, NodeRuntimeError> {
        let response = pool.invoke_request(
            &self.command,
            request,
            options,
            &self.node_name,
            &self.language,
        )?;
        self.finish_response(response)
    }

    fn execute_prepared_shared(
        &self,
        mut request: WorkerRequest,
        options: &InvocationOptions,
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
            let worker = guard.acquire_worker(&self.command, &self.node_name, &self.language)?;
            let request_id = guard.next_id();
            (worker, request_id)
        };
        let mut worker = worker;
        request.request_id = request_id;
        if request.timeout_ms == 0 && options.timeout_ms != 0 {
            request.timeout_ms = options.timeout_ms;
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
                    options.deadline,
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

    pub(crate) fn execute_shared(
        &self,
        inputs: &[CanonicalValue],
        options: &InvocationOptions,
        pool: &Arc<Mutex<WorkerPool>>,
        cancel: Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<Vec<CanonicalValue>, NodeRuntimeError> {
        let request = self.build_request(inputs, options)?;
        self.execute_prepared_shared(request, options, pool, cancel)
    }
}

fn prepare_template_rest(
    spec: &NodeSpec,
    schema: NodePayloadSchema,
    node_name: String,
    language: String,
    script: PathBuf,
) -> Result<PreparedTemplate, NodeRuntimeError> {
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
        let request = worker_request(spec, &script, "rust");
        return Ok(PreparedTemplate {
            command,
            request,
            schema,
            node_name,
            language: "rust".to_string(),
            rust_backend: true,
        });
    }

    let command = language_worker_command(&language).map_err(|error| {
        error
            .with_language_if_missing(&language)
            .with_node_if_missing(&node_name)
    })?;
    let request = worker_request(spec, &script, &language);
    Ok(PreparedTemplate {
        command,
        request,
        schema,
        node_name,
        language,
        rust_backend: false,
    })
}

/// Prepare the reusable schema, worker command, and request template for one
/// script node. Scheduler invocations cache this per graph node so loops do
/// not rebuild types, resolve paths, or re-materialize the worker each step.
pub(crate) fn prepare_template(spec: &NodeSpec) -> Result<PreparedTemplate, NodeRuntimeError> {
    let (node_name, language, script) = script_target(spec)?;
    let schema = build_schema(spec)?;
    prepare_template_rest(spec, schema, node_name, language, script)
}

pub(crate) struct PreparedInvocation {
    template: PreparedTemplate,
    request: WorkerRequest,
    options: InvocationOptions,
}

impl PreparedInvocation {
    pub(crate) fn execute_sync(
        self,
        pool: &mut WorkerPool,
    ) -> Result<Vec<CanonicalValue>, NodeRuntimeError> {
        self.template
            .execute_prepared_sync(&self.request, &self.options, pool)
    }
}

pub(crate) fn prepare_invocation(
    spec: &NodeSpec,
    inputs: &[CanonicalValue],
    options: &InvocationOptions,
) -> Result<PreparedInvocation, NodeRuntimeError> {
    let (node_name, language, script) = script_target(spec)?;
    let schema = build_schema(spec)?;
    let encoded_inputs = encode_inputs_for(&schema, inputs, &node_name, &language)?;
    let template = prepare_template_rest(spec, schema, node_name, language, script)?;
    let mut request = template.request.clone();
    request.inputs = encoded_inputs;
    request.timeout_ms = options.timeout_ms;
    Ok(PreparedInvocation {
        template,
        request,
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
    let pin = structured
        .blame
        .as_ref()
        .and_then(|blame| blame.pin.clone());
    let error = match category {
        ErrorCategory::Compile => NodeRuntimeError::compile(message, Some(spec.name.clone()), None),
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
        if spec.is_primitive() {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(registry: &NominalRegistry, text: &str) -> TypeSpec {
        TypeSpec::parse_in_context(
            text,
            saber_schema::TypeSystemIndex::shared(),
            &registry.type_context(),
        )
        .unwrap()
    }

    #[test]
    fn expand_aliases_recurses_through_containers_and_generic_arguments() {
        let mut registry = NominalRegistry::new();
        registry
            .declare_alias("Score", Vec::new(), TypeSpec::Int)
            .unwrap();
        registry
            .declare_alias(
                "Box",
                vec!["T".to_string()],
                TypeSpec::List(Box::new(TypeSpec::Nominal {
                    name: "T".to_string(),
                    args: Vec::new(),
                })),
            )
            .unwrap();

        let parsed = parse(&registry, "map<string, list<Box<Score>>>");
        let expanded = expand_aliases(&registry, &parsed, &mut Vec::new());
        assert_eq!(format_type(&expanded), "map<string, list<list<int>>>");
    }

    #[test]
    fn expand_aliases_handles_cycles_and_arity_mismatch() {
        let mut registry = NominalRegistry::new();
        registry
            .declare_alias(
                "Loop",
                Vec::new(),
                TypeSpec::List(Box::new(TypeSpec::Nominal {
                    name: "Loop".to_string(),
                    args: Vec::new(),
                })),
            )
            .unwrap();
        registry
            .declare_alias(
                "Pair",
                vec!["T".to_string()],
                TypeSpec::List(Box::new(TypeSpec::Nominal {
                    name: "T".to_string(),
                    args: Vec::new(),
                })),
            )
            .unwrap();

        let cyclic = parse(&registry, "Loop");
        assert_eq!(
            format_type(&expand_aliases(&registry, &cyclic, &mut Vec::new())),
            "list<Loop>"
        );

        let wrong_arity = TypeSpec::Nominal {
            name: "Pair".to_string(),
            args: vec![TypeSpec::Int, TypeSpec::String],
        };
        assert_eq!(
            expand_aliases(&registry, &wrong_arity, &mut Vec::new()),
            wrong_arity
        );
    }
}
