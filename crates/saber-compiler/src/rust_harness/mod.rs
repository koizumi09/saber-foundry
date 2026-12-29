//! Rust node harness generation, compilation, and artifact caching.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

use saber_wire::{format_type, TypeSpec, RUST_WORKER_SUPPORT_SOURCE};

use crate::catalog::NodeSpec;
use crate::compiler::{CompiledNodeArtifact, NodeError};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

mod cargo;
mod generator;

use cargo::compile_with_cargo;
use generator::{expand_aliases, strip_inner_attributes, HarnessGenerator};

fn hex_digest(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn temp_path(cache_dir: &Path, prefix: &str, suffix: &str) -> PathBuf {
    cache_dir.join(format!(
        "{}{}_{}{}",
        prefix,
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed),
        suffix
    ))
}

fn file_digest(path: &Path) -> Result<String, NodeError> {
    let bytes = fs::read(path).map_err(|exc| {
        NodeError::compile(
            format!("cannot read Rust helper file '{}': {exc}", path.display()),
            Some("rust"),
        )
    })?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Ok(hex_digest(&hasher.finalize()))
}

fn helper_fingerprints(spec: &NodeSpec) -> Result<Vec<(String, String)>, NodeError> {
    let catalog_root = spec
        .catalog_dir
        .as_ref()
        .map(|path| crate::catalog::resolve_path(path))
        .or_else(|| {
            spec.script
                .as_ref()
                .and_then(|path| path.parent().map(crate::catalog::resolve_path))
        });
    let mut entries = Vec::new();
    for helper in &spec.files {
        let resolved = crate::catalog::resolve_path(helper);
        let label = match &catalog_root {
            Some(root) => resolved
                .strip_prefix(root)
                .map(|relative| relative.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| resolved.to_string_lossy().to_string()),
            None => resolved.to_string_lossy().to_string(),
        };
        let digest = file_digest(&resolved)?;
        entries.push((label, digest));
    }
    entries.sort();
    Ok(entries)
}

fn format_nominal_decl(decl: &saber_wire::NominalType) -> String {
    match decl {
        saber_wire::NominalType::Alias(target) => format!("alias:{}", format_type(target)),
        saber_wire::NominalType::Record { fields } => {
            let fields = fields
                .iter()
                .map(|(name, spec)| format!("{name}:{}", format_type(spec)))
                .collect::<Vec<_>>()
                .join(",");
            format!("record:{{{fields}}}")
        }
        saber_wire::NominalType::Enum { variants } => {
            let variants = variants
                .iter()
                .map(|(name, fields)| {
                    let fields = fields
                        .iter()
                        .map(|(field, spec)| format!("{field}:{}", format_type(spec)))
                        .collect::<Vec<_>>()
                        .join(",");
                    format!("{name}:{{{fields}}}")
                })
                .collect::<Vec<_>>()
                .join(",");
            format!("enum:{{{variants}}}")
        }
    }
}

fn harness_key(
    spec: &NodeSpec,
    script: &Path,
    source: &str,
    support: &str,
    helpers: &[(String, String)],
) -> String {
    let mut hasher = Sha256::new();
    let mut update = |bytes: &[u8]| {
        hasher.update(bytes);
        hasher.update([0u8]);
    };
    update(b"v3");
    update(support.as_bytes());
    update(
        crate::catalog::resolve_path(script)
            .to_string_lossy()
            .as_bytes(),
    );
    update(source.as_bytes());
    update(spec.name.as_bytes());
    update(spec.function_name.as_bytes());
    update(spec.language_version.as_deref().unwrap_or("").as_bytes());
    let type_context = spec.type_context();
    let schema = saber_schema::TypeSystemIndex::shared();
    let render_pin = |pin: &crate::catalog::PinSpec| {
        let rendered =
            saber_wire::TypeSpec::parse_in_context(pin.type_name.trim(), schema, &type_context)
                .map(|parsed| format_type(&expand_aliases(&spec.types, &parsed, &mut Vec::new())))
                .unwrap_or_else(|_| pin.type_name.clone());
        format!(
            "{}:{}{}{}",
            pin.name,
            rendered,
            pin.value_class
                .as_deref()
                .map(|class| format!("@{class}"))
                .unwrap_or_default(),
            pin.emits_on
                .as_deref()
                .map(|group| format!("@emitsOn={group}"))
                .unwrap_or_default()
        )
    };
    let inputs = spec
        .inputs
        .iter()
        .map(render_pin)
        .collect::<Vec<_>>()
        .join(",");
    let outputs = spec
        .outputs
        .iter()
        .map(render_pin)
        .collect::<Vec<_>>()
        .join(",");
    update(inputs.as_bytes());
    update(b"->");
    update(outputs.as_bytes());
    update(spec.intrinsic.as_deref().unwrap_or("").as_bytes());
    update(spec.type_params.join(",").as_bytes());
    let constraints = spec
        .type_constraints
        .iter()
        .map(|(param, values)| format!("{param}={}", values.join("|")))
        .collect::<Vec<_>>()
        .join(";");
    update(constraints.as_bytes());
    update(spec.effects.join(",").as_bytes());
    update(spec.exec.inputs.to_string().as_bytes());
    update(spec.exec.outputs.to_string().as_bytes());
    update(spec.exec_in_names.join(",").as_bytes());
    update(spec.exec_out_names.join(",").as_bytes());
    if let Some(error_pin) = &spec.error {
        update(render_pin(error_pin).as_bytes());
    }
    // Nominal declarations affect generated harness types when aliases are
    // resolved and when generic/record declarations change, so include them in
    // the cache key alongside the expanded pin types.
    let mut declarations = String::new();
    for name in spec.types.names() {
        let Some(entry) = spec.types.get(name) else {
            continue;
        };
        declarations.push_str(&format!(
            "type:{name}<{}>={}",
            entry.type_params.join(","),
            format_nominal_decl(&entry.decl)
        ));
        declarations.push(';');
    }
    update(declarations.as_bytes());
    for (label, digest) in helpers {
        update(format!("file:{label}:{digest}").as_bytes());
    }
    if !spec.files.is_empty() {
        update(b"mode:cargo");
    }
    hex_digest(&hasher.finalize())
}

fn compile_with_rustc(
    spec: &NodeSpec,
    script: &Path,
    source: &str,
    cache_dir: &Path,
    binary: &Path,
) -> Result<(), NodeError> {
    let rustc = std::env::var("SABER_RUSTC").unwrap_or_else(|_| "rustc".to_string());
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let sanitized = strip_inner_attributes(source);
    let mut cleanup: Vec<PathBuf> = Vec::new();
    let include_path = if sanitized != source {
        let path = temp_path(cache_dir, "saber_source_", ".rs");
        fs::write(&path, &sanitized).map_err(|exc| {
            NodeError::compile(
                format!("node '{}': failed to build Rust harness: {exc}", spec.name),
                Some("rust"),
            )
        })?;
        cleanup.push(path.clone());
        path
    } else {
        crate::catalog::resolve_path(script)
    };
    let generator = HarnessGenerator::new(spec, &include_path)?;
    let harness_source = generator.generate();
    let harness_path = temp_path(cache_dir, "saber_harness_", ".rs");
    fs::write(&harness_path, harness_source).map_err(|exc| {
        NodeError::compile(
            format!("node '{}': failed to build Rust harness: {exc}", spec.name),
            Some("rust"),
        )
    })?;
    cleanup.push(harness_path.clone());
    let output_temp = temp_path(cache_dir, "saber_build_", suffix);
    cleanup.push(output_temp.clone());
    let completed = Command::new(&rustc)
        .arg("--edition=2021")
        .arg(&harness_path)
        .arg("-o")
        .arg(&output_temp)
        .output();
    let result = match completed {
        Ok(output) => {
            if output.status.success() {
                if let Err(exc) = fs::rename(&output_temp, binary) {
                    Err(NodeError::compile(
                        format!("node '{}': failed to build Rust harness: {exc}", spec.name),
                        Some("rust"),
                    ))
                } else {
                    Ok(())
                }
            } else {
                let mut details = String::from_utf8_lossy(&output.stderr).trim().to_string();
                if details.is_empty() {
                    details = String::from_utf8_lossy(&output.stdout).trim().to_string();
                }
                if details.is_empty() {
                    details = "rustc exited without diagnostics".to_string();
                }
                if sanitized != source {
                    details = details.replace(
                        &include_path.to_string_lossy().to_string(),
                        crate::catalog::resolve_path(script)
                            .to_string_lossy()
                            .as_ref(),
                    );
                }
                Err(NodeError::compile(
                    format!(
                        "node '{}' failed to compile Rust script '{}':\n{}",
                        spec.name,
                        script.display(),
                        details
                    ),
                    Some("rust"),
                ))
            }
        }
        Err(exc) => Err(NodeError::compile(
            if exc.kind() == std::io::ErrorKind::NotFound {
                format!(
                    "node '{}': Rust compiler '{}' was not found; install Rust (rustc) or set SABER_RUSTC",
                    spec.name, rustc
                )
            } else {
                format!(
                    "node '{}': failed to run Rust compiler '{}': {exc}",
                    spec.name, rustc
                )
            },
            Some("rust"),
        )),
    };
    for path in cleanup {
        let _ = fs::remove_file(path);
    }
    result
}

pub fn compile_rust_node(spec: &NodeSpec) -> Result<CompiledNodeArtifact, NodeError> {
    let Some(script) = &spec.script else {
        return Err(NodeError::setup(
            format!("node '{}' has no Rust script", spec.name),
            Some("rust"),
        ));
    };
    let source = fs::read_to_string(script).map_err(|exc| {
        NodeError::compile(
            format!(
                "node '{}': cannot read Rust script '{}': {exc}",
                spec.name,
                script.display()
            ),
            Some("rust"),
        )
    })?;
    let helpers = helper_fingerprints(spec)?;
    let support = RUST_WORKER_SUPPORT_SOURCE;
    let key = harness_key(spec, script, &source, support, &helpers);
    let cache_dir = std::env::var_os("SABER_RUST_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("saber-foundry-rust-cache"));
    fs::create_dir_all(&cache_dir).map_err(|exc| {
        NodeError::compile(
            format!(
                "node '{}': cannot create Rust cache directory '{}': {exc}",
                spec.name,
                cache_dir.display()
            ),
            Some("rust"),
        )
    })?;
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let binary = cache_dir.join(format!(
        "saber_rust_{}{}",
        &key[..24.min(key.len())],
        suffix
    ));
    if !binary.is_file() {
        if spec.files.is_empty() {
            compile_with_rustc(spec, script, &source, &cache_dir, &binary)?;
        } else {
            compile_with_cargo(spec, script, &source, &cache_dir, &binary, &key)?;
        }
    }
    let artifact = CompiledNodeArtifact {
        node_name: spec.name.clone(),
        language: "rust".to_string(),
        artifact_kind: "rust-binary".to_string(),
        cache_key: format!(
            "rust:{}",
            binary.file_stem().unwrap_or_default().to_string_lossy()
        ),
        path: Some(binary),
    };
    Ok(artifact)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{ExecSpec, NodeKind, NodeSpec, PinSpec};
    use saber_wire::{NominalRegistry, TypeSpec};

    fn spec_with_types(types: NominalRegistry) -> NodeSpec {
        NodeSpec {
            name: "cached".to_string(),
            display_name: None,
            function_name: "cached".to_string(),
            language: Some("rust".to_string()),
            language_version: Some("1.99".to_string()),
            script: Some(PathBuf::from("/tmp/cached.rs")),
            exec: ExecSpec {
                inputs: 1,
                outputs: 1,
            },
            exec_in_names: Vec::new(),
            exec_out_names: Vec::new(),
            inputs: vec![PinSpec::new("value", "list<Score>")],
            outputs: vec![PinSpec::new("value", "list<Score>")],
            error: None,
            kind: NodeKind::Script,
            graph: None,
            files: Vec::new(),
            catalog_dir: None,
            abstract_node: false,
            comment: None,
            intrinsic: None,
            type_params: Vec::new(),
            effects: Vec::new(),
            type_constraints: Default::default(),
            types,
        }
    }

    fn key(spec: &NodeSpec) -> String {
        harness_key(
            spec,
            spec.script.as_deref().unwrap(),
            "pub fn cached(value: Vec<i64>) -> Vec<i64> { value }",
            "support",
            &[],
        )
    }

    #[test]
    fn harness_key_tracks_nominal_declarations_and_expanded_alias_targets() {
        let mut int_registry = NominalRegistry::new();
        int_registry
            .declare_alias("Score", Vec::new(), TypeSpec::Int)
            .unwrap();
        let int_key = key(&spec_with_types(int_registry));

        let mut float_registry = NominalRegistry::new();
        float_registry
            .declare_alias("Score", Vec::new(), TypeSpec::Float)
            .unwrap();
        let float_key = key(&spec_with_types(float_registry));
        assert_ne!(int_key, float_key);

        let mut extra_registry = NominalRegistry::new();
        extra_registry
            .declare_alias("Score", Vec::new(), TypeSpec::Float)
            .unwrap();
        extra_registry
            .declare_record(
                "Point",
                Vec::new(),
                [("x", TypeSpec::Float), ("y", TypeSpec::Float)],
            )
            .unwrap();
        let extra_key = key(&spec_with_types(extra_registry));
        assert_ne!(float_key, extra_key);
    }
}
