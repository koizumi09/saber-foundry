//! Preflight compilation for a bound graph and its nested graph nodes.

use std::collections::HashSet;

use serde_json::{json, Value};

use crate::bind::BoundGraph;
use crate::catalog::NodeKind;
use crate::compiler::compile_script_node;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodePreflightReport {
    pub node_id: String,
    pub node_name: String,
    pub language: Option<String>,
    pub status: String,
    pub artifact_kind: Option<String>,
    pub cache_key: Option<String>,
    pub message: Option<String>,
    pub error_type: Option<String>,
}

impl NodePreflightReport {
    pub fn to_json(&self) -> Value {
        json!({
            "nodeId": self.node_id,
            "nodeName": self.node_name,
            "language": self.language,
            "status": self.status,
            "artifactKind": self.artifact_kind,
            "cacheKey": self.cache_key,
            "message": self.message,
            "errorType": self.error_type,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreflightResult {
    pub ok: bool,
    pub nodes: Vec<NodePreflightReport>,
}

impl PreflightResult {
    pub fn errors(&self) -> Vec<&NodePreflightReport> {
        self.nodes
            .iter()
            .filter(|report| report.status == "error")
            .collect()
    }

    pub fn error_summary(&self) -> String {
        self.errors()
            .iter()
            .map(|report| {
                format!(
                    "node '{}' ({}): {}",
                    report.node_name,
                    report.node_id,
                    report.message.as_deref().unwrap_or("")
                )
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    pub fn to_json(&self) -> Value {
        json!({
            "ok": self.ok,
            "nodes": self.nodes.iter().map(NodePreflightReport::to_json).collect::<Vec<_>>(),
            "failed": self.errors().len(),
            "compiled": self.nodes.iter().filter(|report| report.status == "ok").count(),
        })
    }
}

/// Compile every reachable script node, recursing through graph nodes.
pub fn preflight_bound_graph(graph: &BoundGraph) -> PreflightResult {
    let mut reports: Vec<NodePreflightReport> = Vec::new();
    let mut visited: HashSet<usize> = HashSet::new();
    visit(
        graph as *const BoundGraph as usize,
        graph,
        &mut visited,
        &mut reports,
    );
    let ok = reports.iter().all(|report| report.status == "ok");
    PreflightResult { ok, nodes: reports }
}

fn visit(
    identity: usize,
    graph: &BoundGraph,
    visited: &mut HashSet<usize>,
    reports: &mut Vec<NodePreflightReport>,
) {
    if !visited.insert(identity) {
        return;
    }
    for node in &graph.nodes {
        if let Some(definition) = &node.definition {
            if definition.kind == NodeKind::Primitive {
                reports.push(NodePreflightReport {
                    node_id: node.id.clone(),
                    node_name: node.name.clone(),
                    language: None,
                    status: "ok".to_string(),
                    artifact_kind: Some("primitive".to_string()),
                    cache_key: None,
                    message: None,
                    error_type: None,
                });
            } else if !node.is_graph() {
                match compile_script_node(definition) {
                    Ok(artifact) => reports.push(NodePreflightReport {
                        node_id: node.id.clone(),
                        node_name: node.name.clone(),
                        language: definition.language.clone(),
                        status: "ok".to_string(),
                        artifact_kind: Some(artifact.artifact_kind),
                        cache_key: Some(artifact.cache_key),
                        message: None,
                        error_type: None,
                    }),
                    Err(error) => reports.push(NodePreflightReport {
                        node_id: node.id.clone(),
                        node_name: node.name.clone(),
                        language: error
                            .language
                            .clone()
                            .or_else(|| definition.language.clone()),
                        status: "error".to_string(),
                        artifact_kind: None,
                        cache_key: None,
                        message: Some(error.message),
                        error_type: Some(error.error_type),
                    }),
                }
            }
        }
        if node.is_graph() {
            if let Some(subgraph) = &node.subgraph {
                let identity = std::sync::Arc::as_ptr(subgraph) as usize;
                visit(identity, subgraph.as_ref(), visited, reports);
            }
        }
    }
}
