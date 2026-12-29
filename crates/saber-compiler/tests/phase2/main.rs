use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use saber_compiler::bind::bind_graph;
use saber_compiler::catalog::{
    discover_catalogs, load_catalog, load_catalog_node, load_workspace, CatalogIndex, ExecSpec,
    NodeKind, NodeSpec, PinSpec,
};
use saber_compiler::compiler::compile_script_node;
use saber_compiler::extract::{extract_graph, Direction, PinKind, PinSide};
use saber_compiler::fragments::{consume_catalog_fragments, discover_fragments};
use saber_compiler::graph_loader::load_bound_graph;
use saber_compiler::scene::{parse_scene, SceneElement};
use saber_compiler::signals::load_graph_signals;
use saber_compiler::variables::{
    infer_python_type, load_graph_variables, load_graph_variables_with_types,
    parse_rust_variable_type, GraphVariable,
};
use serde_json::{json, Value};

mod binding;
mod catalog;
mod catalog_v1;
mod extraction;
mod generics;
mod ownership;
mod preflight;
mod signals_variables;
mod support;

use support::*;
