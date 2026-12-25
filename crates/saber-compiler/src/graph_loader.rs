//! Shared graph loading, extraction, dependency resolution, and binding.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;

use crate::bind::{bind_graph, BoundGraph, GraphSignature};
use crate::extract::extract_graph;
use crate::fragments::consume_catalog_fragments;
use crate::resolver::{resolve_graph_dependencies, ResolvedReferences};
use crate::scene::load_scene;
use crate::signals::{load_graph_signals, signals_path_for, SignalDef};
use crate::variables::load_graph_variables;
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
    let (signals, signal_diagnostics) = load_graph_signals(graph_path);
    diagnostics.extend(signal_diagnostics.clone());
    if signal_diagnostics.iter().any(Diagnostic::is_error) {
        return Err(GraphLoadError::new(
            "compile",
            "graph signals validation failed",
            diagnostics,
        ));
    }
    let signals_loaded = signals_path_for(graph_path).is_file();
    if consume_fragments {
        consume_catalog_fragments(root).map_err(|exc| {
            GraphLoadError::new("compile", exc.message, diagnostics.clone())
        })?;
    }
    let resolved = resolve_graph_dependencies(
        &spatial,
        root,
        signals.clone(),
        signals_loaded,
        Some(graph_path),
    )
    .map_err(|exc| GraphLoadError::new("compile", exc.message, diagnostics.clone()))?;
    diagnostics.extend(resolved.diagnostics.clone());

    let (variables, var_diagnostics) = load_graph_variables(graph_path);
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
    let binding = bind_graph(
        &spatial,
        &resolved.nodes,
        signature,
        Some(&subgraphs),
        Some(&variables),
        Some(&signals),
        Some(&local_signals),
        signals_loaded,
        Some(graph_path),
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

// Keep ResolvedReferences/IndexMap imports used by callers in this module's API.
#[allow(dead_code)]
fn _type_anchors(_: &ResolvedReferences, _: &IndexMap<String, String>) {}
