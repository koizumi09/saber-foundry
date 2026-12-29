//! Static compiler pipeline for Saber Foundry.

pub mod bind;
pub mod catalog;
pub mod compiler;
pub mod diagnostics;
pub mod extract;
pub mod fragments;
pub mod geometry;
pub mod graph_loader;
pub mod literal;
pub mod preflight;
pub mod python_tool;
pub mod resolver;
mod rust_harness;
pub mod scene;
pub mod signals;
pub mod util;
pub mod variables;

pub use bind::{
    bind_graph, BindingResult, BoundGraph, BoundNode, BoundWire, DataPinBinding, ExecPinBinding,
    GraphSignature,
};
pub use catalog::{
    builtin_catalog, builtin_catalog_json, builtin_catalog_value, discover_catalogs, load_catalog,
    load_catalog_node, load_workspace, BuiltinCatalog, BuiltinPrimitive, Catalog, CatalogError,
    CatalogIndex, ExecSpec, NodeKind, NodeSpec, PinSpec, TypeDeclKind, TypeDeclarationSummary,
    CATALOG_SCHEMA_VERSION, SABER_FILE,
};
pub use compiler::{compile_script_node, CompiledNodeArtifact, NodeError};
pub use diagnostics::Diagnostic;
pub use extract::{
    extract_graph, Direction, GraphExtraction, GraphNode, GraphPin, GraphWire, PinKind, PinSide,
    SpatialGraph,
};
pub use fragments::{consume_catalog_fragments, discover_fragments};
pub use geometry::{Point, Rect};
pub use graph_loader::{load_bound_graph, GraphLoadError, LoadedGraph};
pub use preflight::{preflight_bound_graph, NodePreflightReport, PreflightResult};
pub use resolver::{resolve_graph_dependencies, ResolvedReferences};
pub use scene::{load_scene, parse_scene, Scene, SceneElement, SceneError};
pub use signals::{
    load_graph_signals, merge_signal_scope, passthrough_signals, SignalDef, SignalOutput,
};
pub use variables::{
    default_value_for_type, infer_python_type, load_graph_variables,
    load_graph_variables_with_types, merged_nominal_registry, parse_rust_variable_type,
    parse_rust_variable_type_with_types, GraphVariable,
};
