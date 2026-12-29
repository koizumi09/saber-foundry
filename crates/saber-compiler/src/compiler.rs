//! Node compilation interface and artifact metadata.

use std::fmt;
use std::fs;
use std::path::PathBuf;

use sha2::{Digest, Sha256};

use crate::catalog::{NodeKind, NodeSpec};
use crate::python_tool::compile_python_file;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeError {
    pub error_type: String,
    pub message: String,
    pub language: Option<String>,
}

impl NodeError {
    pub fn compile(message: impl Into<String>, language: Option<&str>) -> Self {
        Self {
            error_type: "NodeCompileError".to_string(),
            message: message.into(),
            language: language.map(str::to_string),
        }
    }

    pub fn setup(message: impl Into<String>, language: Option<&str>) -> Self {
        Self {
            error_type: "NodeSetupError".to_string(),
            message: message.into(),
            language: language.map(str::to_string),
        }
    }
}

impl fmt::Display for NodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for NodeError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledNodeArtifact {
    pub node_name: String,
    pub language: String,
    pub artifact_kind: String,
    pub cache_key: String,
    pub path: Option<PathBuf>,
}

fn hex_digest(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn format_pin_contract(pin: &crate::catalog::PinSpec) -> String {
    format!(
        "{}:{}{}{}",
        pin.name,
        pin.type_name,
        pin.value_class
            .as_deref()
            .map(|class| format!("@{class}"))
            .unwrap_or_default(),
        pin.emits_on
            .as_deref()
            .map(|group| format!("@emitsOn={group}"))
            .unwrap_or_default()
    )
}

fn content_cache_key(spec: &NodeSpec) -> Result<String, NodeError> {
    let Some(script) = &spec.script else {
        return Err(NodeError::setup(
            format!("node '{}' has no script", spec.name),
            spec.language.as_deref(),
        ));
    };
    let constraints = spec
        .type_constraints
        .iter()
        .map(|(param, values)| format!("{param}={}", values.join("|")))
        .collect::<Vec<_>>()
        .join(";");
    let error_pin = spec
        .error
        .as_ref()
        .map(format_pin_contract)
        .unwrap_or_default();
    let contract = format!(
        "{}\0{}\0{}\0{}\0{}\0->\0{}\0intrinsic={}\0typeParams={}\0typeConstraints={}\0effects={}\0error={}\0exec_in={}\0exec_out={}\0execIn={}\0execOut={}",
        spec.name,
        spec.function_name,
        spec.language.as_deref().unwrap_or(""),
        spec.language_version.as_deref().unwrap_or(""),
        spec.inputs
            .iter()
            .map(format_pin_contract)
            .collect::<Vec<_>>()
            .join(","),
        spec.outputs
            .iter()
            .map(format_pin_contract)
            .collect::<Vec<_>>()
            .join(","),
        spec.intrinsic.as_deref().unwrap_or(""),
        spec.type_params.join(","),
        constraints,
        spec.effects.join(","),
        error_pin,
        spec.exec.inputs,
        spec.exec.outputs,
        spec.exec_in_names.join(","),
        spec.exec_out_names.join(","),
    );
    let mut hasher = Sha256::new();
    hasher.update(contract.as_bytes());
    hasher.update([0u8]);
    let mut entries: Vec<PathBuf> = vec![script.clone()];
    entries.extend(spec.files.iter().cloned());
    entries.sort_by(|a, b| {
        crate::catalog::resolve_path(a)
            .to_string_lossy()
            .cmp(&crate::catalog::resolve_path(b).to_string_lossy())
    });
    for path in entries {
        let resolved = crate::catalog::resolve_path(&path);
        let label = resolved.to_string_lossy().to_string();
        let content = fs::read(&resolved).map_err(|exc| {
            NodeError::setup(
                format!("cannot read node file '{}': {exc}", resolved.display()),
                spec.language.as_deref(),
            )
        })?;
        hasher.update(label.as_bytes());
        hasher.update([0u8]);
        hasher.update(&content);
        hasher.update([0u8]);
    }
    Ok(hex_digest(&hasher.finalize()))
}

fn compile_python_node(spec: &NodeSpec) -> Result<(), NodeError> {
    let Some(script) = &spec.script else {
        return Err(NodeError::setup(
            format!("node '{}' has no script", spec.name),
            spec.language.as_deref(),
        ));
    };
    if !script.is_file() {
        return Err(NodeError::setup(
            format!(
                "node '{}': script file not found: {}",
                spec.name,
                script.display()
            ),
            spec.language.as_deref(),
        ));
    }
    if let Err(exc) = fs::read_to_string(script) {
        return Err(NodeError::setup(
            format!(
                "node '{}': cannot read script '{}': {exc}",
                spec.name,
                script.display()
            ),
            spec.language.as_deref(),
        ));
    }
    if let Err(exc) = compile_python_file(script) {
        return Err(NodeError::compile(
            format!(
                "node '{}' failed to compile Python script '{}': {}",
                spec.name,
                script.display(),
                exc.full_message()
            ),
            spec.language.as_deref(),
        ));
    }
    for helper in &spec.files {
        if helper.extension().and_then(|ext| ext.to_str()) == Some("py") {
            if let Err(exc) = compile_python_file(helper) {
                return Err(NodeError::setup(
                    format!(
                        "failed to compile Python helper file '{}': {}",
                        helper.display(),
                        exc.full_message()
                    ),
                    spec.language.as_deref(),
                ));
            }
        }
    }
    Ok(())
}

/// Compile (or reuse a cached artifact for) one script node.
pub fn compile_script_node(spec: &NodeSpec) -> Result<CompiledNodeArtifact, NodeError> {
    if spec.kind != NodeKind::Script {
        let kind_label = match spec.kind {
            NodeKind::Graph => "graph",
            NodeKind::Primitive => "primitive",
            NodeKind::Script => "script",
        };
        return Err(NodeError::setup(
            format!(
                "node '{}' is a {kind_label} node and is not compiled as a script",
                spec.name
            ),
            spec.language.as_deref(),
        ));
    }
    match spec.language.as_deref() {
        Some("python") => {
            compile_python_node(spec)?;
            let key = content_cache_key(spec)?;
            Ok(CompiledNodeArtifact {
                node_name: spec.name.clone(),
                language: "python".to_string(),
                artifact_kind: "python-code".to_string(),
                cache_key: format!("py:{}", &key[..16.min(key.len())]),
                path: None,
            })
        }
        Some("rust") => crate::rust_harness::compile_rust_node(spec),
        other => Err(NodeError::setup(
            format!(
                "node '{}' uses unsupported language '{}'",
                spec.name,
                other.unwrap_or("None")
            ),
            spec.language.as_deref(),
        )),
    }
}
