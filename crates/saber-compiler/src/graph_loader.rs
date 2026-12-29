//! Shared graph loading, extraction, dependency resolution, and binding.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::bind::{bind_graph_with_catalog_types, BoundGraph, GraphSignature};
use crate::catalog::{load_workspace_catalog_types, merge_nominal_registries};
use crate::extract::extract_graph;
use crate::fragments::consume_catalog_fragments;
use crate::resolver::resolve_graph_dependencies;
use crate::scene::load_scene;
use crate::signals::{load_graph_signals_with_types, signals_path_for, SignalDef};
use crate::variables::{load_graph_variables_with_types, merged_nominal_registry};
use crate::Diagnostic;

#[derive(Debug, Clone)]
pub struct GraphLoadError {
    pub phase: String,
    pub message: String,
    pub diagnostics: Vec<Diagnostic>,
}

impl GraphLoadError {
    pub fn new(phase: &str, message: impl Into<String>, diagnostics: Vec<Diagnostic>) -> Self {
        Self {
            phase: phase.to_string(),
            message: message.into(),
            diagnostics,
        }
    }

    pub fn errors(&self) -> Vec<&Diagnostic> {
        self.diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.is_error())
            .collect()
    }
}

impl std::fmt::Display for GraphLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for GraphLoadError {}

#[derive(Debug, Clone)]
pub struct LoadedGraph {
    pub graph_path: PathBuf,
    pub root: PathBuf,
    pub graph: BoundGraph,
    pub diagnostics: Vec<Diagnostic>,
}

/// Load one Excalidraw graph and bind it against workspace catalogs.
pub fn load_bound_graph(
    graph_path: &Path,
    root: &Path,
    signature: Option<GraphSignature>,
    consume_fragments: bool,
) -> Result<LoadedGraph, GraphLoadError> {
    let scene = load_scene(graph_path)
        .map_err(|exc| GraphLoadError::new("load", exc.message, Vec::new()))?;
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let extraction = extract_graph(&scene);
    diagnostics.extend(extraction.diagnostics.clone());
    let Some(spatial) = extraction.graph.clone() else {
        return Err(GraphLoadError::new(
            "compile",
            "graph extraction failed",
            diagnostics,
        ));
    };
    if consume_fragments {
        consume_catalog_fragments(root)
            .map_err(|exc| GraphLoadError::new("compile", exc.message, diagnostics.clone()))?;
    }
    let workspace_catalog_types = load_workspace_catalog_types(root)
        .map_err(|exc| GraphLoadError::new("compile", exc.message, diagnostics.clone()))?;
    let (signals, signal_diagnostics) =
        load_graph_signals_with_types(graph_path, &workspace_catalog_types);
    diagnostics.extend(signal_diagnostics.clone());
    if signal_diagnostics.iter().any(Diagnostic::is_error) {
        return Err(GraphLoadError::new(
            "compile",
            "graph signals validation failed",
            diagnostics,
        ));
    }
    let signals_loaded = signals_path_for(graph_path).is_file();
    let resolved = resolve_graph_dependencies(
        &spatial,
        root,
        signals.clone(),
        signals_loaded,
        Some(graph_path),
    )
    .map_err(|exc| GraphLoadError::new("compile", exc.message, diagnostics.clone()))?;
    diagnostics.extend(resolved.diagnostics.clone());

    let mut nominal_registry = resolved.catalog_types.clone();
    merge_nominal_registries(
        &mut nominal_registry,
        &merged_nominal_registry(&resolved.nodes),
    );
    let (variables, var_diagnostics) =
        load_graph_variables_with_types(graph_path, &nominal_registry);
    diagnostics.extend(var_diagnostics.clone());
    if var_diagnostics.iter().any(Diagnostic::is_error) {
        return Err(GraphLoadError::new(
            "compile",
            "graph variables validation failed",
            diagnostics,
        ));
    }
    let subgraphs: HashMap<String, std::sync::Arc<BoundGraph>> =
        if !resolved.node_subgraphs.is_empty() {
            resolved.node_subgraphs.clone()
        } else {
            resolved
                .subgraphs
                .iter()
                .map(|(title, graph)| (title.clone(), graph.clone()))
                .collect()
        };
    let local_signals: Vec<SignalDef> = signals.values().cloned().collect();
    let binding = bind_graph_with_catalog_types(
        &spatial,
        &resolved.nodes,
        signature,
        Some(&subgraphs),
        Some(&variables),
        Some(&signals),
        Some(&local_signals),
        signals_loaded,
        Some(graph_path),
        &[],
        Some(&nominal_registry),
    );
    diagnostics.extend(binding.diagnostics.clone());
    let Some(graph) = binding.graph else {
        return Err(GraphLoadError::new(
            "compile",
            "graph validation failed",
            diagnostics,
        ));
    };
    Ok(LoadedGraph {
        graph_path: graph_path.to_path_buf(),
        root: root.to_path_buf(),
        graph,
        diagnostics,
    })
}
