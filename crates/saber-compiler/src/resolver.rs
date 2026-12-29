//! Graph-driven lazy resolution of catalog nodes and graph nodes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use indexmap::IndexMap;

use crate::bind::{bind_graph_with_catalog_types, BoundGraph, GraphSignature, BUILTIN_NODE_TITLES};
use crate::catalog::{CatalogError, CatalogIndex, NodeSpec, NominalRegistry};
use crate::extract::{extract_graph, SpatialGraph};
use crate::scene::load_scene;
use crate::signals::{
    load_graph_signals_with_types, merge_signal_scope, passthrough_signals, signals_path_for,
    SignalDef,
};
use crate::util::format_diagnostics;
use crate::variables::load_graph_variables_with_types;
use crate::Diagnostic;

#[derive(Debug, Clone)]
pub struct ResolvedReferences {
    pub nodes: IndexMap<String, NodeSpec>,
    pub subgraphs: IndexMap<String, Arc<BoundGraph>>,
    pub node_subgraphs: HashMap<String, Arc<BoundGraph>>,
    pub catalog_types: NominalRegistry,
    pub diagnostics: Vec<Diagnostic>,
}

fn signal_scope_key(spec_name: &str, inherited: &IndexMap<String, SignalDef>) -> String {
    let mut entries: Vec<(&String, &SignalDef)> = inherited.iter().collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    let mut key = String::new();
    key.push_str(spec_name);
    key.push('\u{0}');
    for (entry_key, signal) in entries {
        key.push_str(entry_key);
        key.push('\u{1}');
        key.push_str(&signal.name);
        key.push('\u{1}');
        key.push_str(&signal.id);
        key.push('\u{1}');
        key.push_str(if signal.passthrough { "1" } else { "0" });
        key.push('\u{1}');
        for output in &signal.outputs {
            key.push_str(&output.name);
            key.push('\u{2}');
            key.push_str(&output.r#type);
            key.push('\u{1}');
        }
        key.push('\u{1}');
        key.push_str(&signal.origin);
        key.push('\u{0}');
    }
    key
}

struct GraphResolver {
    index: CatalogIndex,
    spec_cache: HashMap<String, Option<NodeSpec>>,
    subgraphs: HashMap<String, Arc<BoundGraph>>,
    resolve_stack: Vec<String>,
    graph_stack: Vec<PathBuf>,
    warnings: Vec<Diagnostic>,
    top_signals: IndexMap<String, SignalDef>,
}

impl GraphResolver {
    fn new(root: &Path, signals: IndexMap<String, SignalDef>) -> Result<Self, CatalogError> {
        Ok(Self {
            index: CatalogIndex::new(root)?,
            spec_cache: HashMap::new(),
            subgraphs: HashMap::new(),
            resolve_stack: Vec::new(),
            graph_stack: Vec::new(),
            warnings: Vec::new(),
            top_signals: signals,
        })
    }

    fn resolve_for_graph(
        &mut self,
        spatial: &SpatialGraph,
    ) -> Result<ResolvedReferences, CatalogError> {
        let mut nodes: IndexMap<String, NodeSpec> = IndexMap::new();
        let mut node_subgraphs: HashMap<String, Arc<BoundGraph>> = HashMap::new();
        let mut title_subgraphs: IndexMap<String, Arc<BoundGraph>> = IndexMap::new();
        let inherited = passthrough_signals(&self.top_signals);
        for graph_node in &spatial.nodes {
            let title = graph_node.title.as_str();
            if BUILTIN_NODE_TITLES.contains(&title) {
                continue;
            }
            let Some(spec) = self.resolve_spec(title)? else {
                continue;
            };
            nodes.insert(title.to_string(), spec.clone());
            if spec.is_graph() {
                let subgraph = self.resolve_graph_node(&spec, &inherited)?;
                node_subgraphs.insert(graph_node.id.clone(), subgraph.clone());
                title_subgraphs.insert(title.to_string(), subgraph);
            }
        }
        Ok(ResolvedReferences {
            nodes,
            subgraphs: title_subgraphs,
            node_subgraphs,
            catalog_types: self.index.types().clone(),
            diagnostics: self.warnings.clone(),
        })
    }

    fn resolve_spec(&mut self, node_name: &str) -> Result<Option<NodeSpec>, CatalogError> {
        if let Some(cached) = self.spec_cache.get(node_name) {
            return Ok(cached.clone());
        }
        let spec = self.index.resolve(node_name)?;
        self.spec_cache.insert(node_name.to_string(), spec.clone());
        Ok(spec)
    }

    fn resolve_graph_node(
        &mut self,
        spec: &NodeSpec,
        inherited: &IndexMap<String, SignalDef>,
    ) -> Result<Arc<BoundGraph>, CatalogError> {
        let cache_key = signal_scope_key(&spec.name, inherited);
        if let Some(cached) = self.subgraphs.get(&cache_key) {
            return Ok(cached.clone());
        }
        if let Some(start_index) = self
            .resolve_stack
            .iter()
            .position(|name| name == &spec.name)
        {
            let mut chain: Vec<String> = self.resolve_stack[start_index..].to_vec();
            chain.push(spec.name.clone());
            return Err(CatalogError::new(format!(
                "graph-node-cycle: graph node cycle detected: {}",
                chain.join(" -> ")
            )));
        }
        let Some(graph_path) = spec.graph.clone() else {
            return Err(CatalogError::new(format!(
                "graph node '{}' has no graph path",
                spec.name
            )));
        };
        if let Some(start_index) = self.graph_stack.iter().position(|path| path == &graph_path) {
            let mut chain: Vec<String> = self
                .resolve_stack
                .get(start_index..)
                .unwrap_or(&[])
                .to_vec();
            chain.push(spec.name.clone());
            return Err(CatalogError::new(format!(
                "graph-node-cycle: graph node cycle detected: {}",
                chain.join(" -> ")
            )));
        }
        let catalog_types = self.index.types().clone();
        self.resolve_stack.push(spec.name.clone());
        self.graph_stack.push(graph_path.clone());
        let result = (|| -> Result<Arc<BoundGraph>, CatalogError> {
            let scene = load_scene(&graph_path).map_err(|exc| {
                CatalogError::new(format!("graph node '{}': {}", spec.name, exc.message))
            })?;
            let extraction = extract_graph(&scene);
            let Some(inner_spatial) = extraction.graph.clone() else {
                return Err(CatalogError::new(format!(
                    "graph node '{}' ({}): {}",
                    spec.name,
                    graph_path.display(),
                    format_diagnostics(&extraction.diagnostics)
                )));
            };
            let (inner_local_signals, signal_diagnostics) =
                load_graph_signals_with_types(&graph_path, &catalog_types);
            if signal_diagnostics.iter().any(Diagnostic::is_error) {
                return Err(CatalogError::new(format!(
                    "graph node '{}' ({}): {}",
                    spec.name,
                    graph_path.display(),
                    format_diagnostics(&signal_diagnostics)
                )));
            }
            self.warnings.extend(
                signal_diagnostics
                    .iter()
                    .filter(|diagnostic| !diagnostic.is_error())
                    .cloned(),
            );
            let (effective_signals, shadow_diagnostics) =
                merge_signal_scope(inherited, &inner_local_signals);
            self.warnings.extend(shadow_diagnostics);
            let child_inherited = passthrough_signals(&effective_signals);
            let mut inner_nodes: IndexMap<String, NodeSpec> = IndexMap::new();
            let mut inner_node_subgraphs: HashMap<String, Arc<BoundGraph>> = HashMap::new();
            for inner_node in &inner_spatial.nodes {
                let title = inner_node.title.as_str();
                if BUILTIN_NODE_TITLES.contains(&title) {
                    continue;
                }
                let Some(inner_spec) = self.resolve_spec(title)? else {
                    continue;
                };
                inner_nodes.insert(title.to_string(), inner_spec.clone());
                if inner_spec.is_graph() {
                    let subgraph = self.resolve_graph_node(&inner_spec, &child_inherited)?;
                    inner_node_subgraphs.insert(inner_node.id.clone(), subgraph);
                }
            }
            let mut inner_nominal = catalog_types.clone();
            for inner_spec in inner_nodes.values() {
                crate::catalog::merge_nominal_registries(&mut inner_nominal, &inner_spec.types);
            }
            let (inner_vars, var_diagnostics) =
                load_graph_variables_with_types(&graph_path, &inner_nominal);
            if var_diagnostics.iter().any(Diagnostic::is_error) {
                return Err(CatalogError::new(format!(
                    "graph node '{}' ({}): {}",
                    spec.name,
                    graph_path.display(),
                    format_diagnostics(&var_diagnostics)
                )));
            }
            for inner_node in &inner_spatial.nodes {
                let title = inner_node.title.as_str();
                if BUILTIN_NODE_TITLES.contains(&title) {
                    continue;
                }
                if let Some(inner_spec) = inner_nodes.get(title) {
                    if inner_spec.is_graph() && !inner_node_subgraphs.contains_key(&inner_node.id) {
                        let subgraph =
                            self.resolve_graph_node(&inner_spec.clone(), &child_inherited)?;
                        inner_node_subgraphs.insert(inner_node.id.clone(), subgraph);
                    }
                }
            }
            let local_signals: Vec<SignalDef> = inner_local_signals.values().cloned().collect();
            let binding = bind_graph_with_catalog_types(
                &inner_spatial,
                &inner_nodes,
                Some(GraphSignature {
                    inputs: spec.inputs.clone(),
                    outputs: spec.outputs.clone(),
                }),
                Some(&inner_node_subgraphs),
                Some(&inner_vars),
                Some(&effective_signals),
                Some(&local_signals),
                signals_path_for(&graph_path).is_file(),
                Some(&graph_path),
                &spec.type_params,
                Some(&catalog_types),
            );
            let Some(graph) = binding.graph.clone() else {
                return Err(CatalogError::new(format!(
                    "graph node '{}' ({}): {}",
                    spec.name,
                    graph_path.display(),
                    format_diagnostics(&binding.diagnostics)
                )));
            };
            let graph = Arc::new(graph);
            self.subgraphs.insert(cache_key.clone(), graph.clone());
            Ok(graph)
        })();
        self.resolve_stack.pop();
        self.graph_stack.pop();
        result
    }
}

/// Resolve only catalog definitions reachable from the given spatial graph.
pub fn resolve_graph_dependencies(
    spatial: &SpatialGraph,
    root: &Path,
    signals: IndexMap<String, SignalDef>,
    _signals_loaded: bool,
    _source_path: Option<&Path>,
) -> Result<ResolvedReferences, CatalogError> {
    let mut resolver = GraphResolver::new(root, signals)?;
    resolver.resolve_for_graph(spatial)
}
