//! Loading and validation of `.saber` node catalogs.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use indexmap::IndexMap;
use serde_json::Value;

use saber_schema::TypeSystemIndex;
use saber_wire::{coerce_json_value, parse_type, CanonicalValue};

use crate::python_tool::top_level_functions;

pub const SABER_FILE: &str = ".saber";

const RESERVED_NODE_NAMES: &[&str] = &[
    "start",
    "branch",
    "return",
    "literal",
    "fork",
    "join",
    "sequence",
    "emit",
    "listen",
    "var",
    "queue_add",
    "queue_pop",
    "queue_close",
    "queue_wait",
    "activation",
    "callable_runner",
    "await",
    "break_tuple",
];

const SCRIPT_REQUIRED_FIELDS: &[&str] = &[
    "language",
    "languageVersion",
    "script",
    "exec",
    "inputs",
    "outputs",
];
const SCRIPT_ALLOWED_FIELDS: &[&str] = &[
    "language",
    "languageVersion",
    "script",
    "exec",
    "inputs",
    "outputs",
    "error",
    "kind",
    "files",
    "abstract",
    "comment",
];
const GRAPH_REQUIRED_FIELDS: &[&str] = &["kind", "graph", "exec", "inputs", "outputs"];
const GRAPH_ALLOWED_FIELDS: &[&str] = &[
    "kind",
    "graph",
    "exec",
    "inputs",
    "outputs",
    "error",
    "abstract",
    "comment",
];
const PIN_FIELDS: &[&str] = &["name", "type"];
const PIN_ALLOWED_FIELDS: &[&str] = &["name", "type", "default", "mock"];
const EXEC_FIELDS: &[&str] = &["in", "out"];
const SKIP_DIRS: &[&str] = &[".git", ".obsidian", ".venv", "venv", "__pycache__", "node_modules"];
const SUPPORTED_LANGUAGES: &[&str] = &["python", "rust"];
const RUST_KEYWORDS: &[&str] = &[
    "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn",
    "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
    "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe",
    "use", "where", "while", "async", "await", "dyn", "abstract", "become", "box", "do",
    "final", "macro", "override", "priv", "typeof", "unsized", "virtual", "yield", "try",
    "union", "gen",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogError {
    pub message: String,
}

impl CatalogError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CatalogError {}

fn error(path: &Path, message: impl Into<String>) -> CatalogError {
    CatalogError::new(format!("{}: {}", path.display(), message.into()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Script,
    Graph,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PinSpec {
    pub name: String,
    pub type_name: String,
    pub has_default: bool,
    pub default: Option<CanonicalValue>,
    pub has_mock: bool,
    pub mock: Option<CanonicalValue>,
}

impl PinSpec {
    pub fn new(name: impl Into<String>, type_name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            type_name: type_name.into(),
            has_default: false,
            default: None,
            has_mock: false,
            mock: None,
        }
    }

    pub fn with_default(
        name: impl Into<String>,
        type_name: impl Into<String>,
        default: CanonicalValue,
    ) -> Self {
        Self {
            name: name.into(),
            type_name: type_name.into(),
            has_default: true,
            default: Some(default),
            has_mock: false,
            mock: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecSpec {
    pub inputs: usize,
    pub outputs: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NodeSpec {
    pub name: String,
    pub language: Option<String>,
    pub language_version: Option<String>,
    pub script: Option<PathBuf>,
    pub exec: ExecSpec,
    pub inputs: Vec<PinSpec>,
    pub outputs: Vec<PinSpec>,
    pub error: Option<PinSpec>,
    pub kind: NodeKind,
    pub graph: Option<PathBuf>,
    pub files: Vec<PathBuf>,
    pub catalog_dir: Option<PathBuf>,
    pub abstract_node: bool,
    pub comment: Option<String>,
}

impl NodeSpec {
    pub fn is_graph(&self) -> bool {
        self.kind == NodeKind::Graph
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Catalog {
    pub path: PathBuf,
    pub nodes: IndexMap<String, NodeSpec>,
}

pub fn resolve_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_default()
            .join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}


mod parse;

use parse::{parse_node_entry, read_catalog_nodes};

pub fn load_catalog_node(path: &Path, node_name: &str) -> Result<NodeSpec, CatalogError> {
    let raw_nodes = read_catalog_nodes(path)?;
    let raw_entry = raw_nodes
        .get(node_name)
        .ok_or_else(|| error(path, format!("node '{node_name}' not found")))?;
    parse_node_entry(node_name, raw_entry, path, &mut HashMap::new())
}

pub fn load_catalog(path: &Path) -> Result<Catalog, CatalogError> {
    let raw_nodes = read_catalog_nodes(path)?;
    let mut function_cache: HashMap<PathBuf, Vec<String>> = HashMap::new();
    let mut nodes: IndexMap<String, NodeSpec> = IndexMap::new();
    for (node_name, raw_entry) in &raw_nodes {
        let spec = parse_node_entry(node_name, raw_entry, path, &mut function_cache)?;
        nodes.insert(node_name.clone(), spec);
    }
    Ok(Catalog {
        path: resolve_path(path),
        nodes,
    })
}

pub fn discover_catalogs(root: &Path) -> Result<Vec<PathBuf>, CatalogError> {
    if !root.is_dir() {
        return Err(CatalogError::new(format!(
            "{}: catalog search root is not a directory",
            root.display()
        )));
    }
    let mut found: Vec<PathBuf> = Vec::new();
    walk_catalogs(root, &mut found);
    found.sort();
    Ok(found)
}

fn walk_catalogs(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut has_catalog = false;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let path = entry.path();
        if path.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) {
                dirs.push(path);
            }
        } else if path.is_file() && name == SABER_FILE {
            has_catalog = true;
        }
    }
    if has_catalog {
        found.push(dir.join(SABER_FILE));
    }
    dirs.sort();
    for subdir in dirs {
        walk_catalogs(&subdir, found);
    }
}

pub fn load_workspace(root: &Path) -> Result<IndexMap<String, NodeSpec>, CatalogError> {
    let mut nodes: IndexMap<String, NodeSpec> = IndexMap::new();
    let mut origins: HashMap<String, PathBuf> = HashMap::new();
    for catalog_path in discover_catalogs(root)? {
        let catalog = load_catalog(&catalog_path)?;
        for (node_name, spec) in catalog.nodes {
            if let Some(origin) = origins.get(&node_name) {
                return Err(CatalogError::new(format!(
                    "duplicate node '{}' in {} and {}",
                    node_name,
                    origin.display(),
                    catalog.path.display()
                )));
            }
            origins.insert(node_name.clone(), catalog.path.clone());
            nodes.insert(node_name, spec);
        }
    }
    Ok(nodes)
}

struct IndexEntry {
    catalog_path: PathBuf,
    raw_entry: Value,
}

pub struct CatalogIndex {
    root: PathBuf,
    entries: HashMap<String, Vec<IndexEntry>>,
    function_cache: HashMap<PathBuf, Vec<String>>,
    resolved: HashMap<String, Option<NodeSpec>>,
}

impl CatalogIndex {
    pub fn new(root: &Path) -> Result<Self, CatalogError> {
        let mut index = Self {
            root: root.to_path_buf(),
            entries: HashMap::new(),
            function_cache: HashMap::new(),
            resolved: HashMap::new(),
        };
        index.scan()?;
        Ok(index)
    }

    fn scan(&mut self) -> Result<(), CatalogError> {
        for catalog_path in discover_catalogs(&self.root)? {
            let Ok(raw) = fs::read_to_string(&catalog_path) else {
                continue;
            };
            let Ok(data) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let Some(raw_nodes) = data.get("nodes").and_then(Value::as_object) else {
                continue;
            };
            for (node_name, raw_entry) in raw_nodes {
                if !node_name.trim().is_empty() {
                    self.entries
                        .entry(node_name.clone())
                        .or_default()
                        .push(IndexEntry {
                            catalog_path: catalog_path.clone(),
                            raw_entry: raw_entry.clone(),
                        });
                }
            }
        }
        Ok(())
    }

    pub fn resolve(&mut self, node_name: &str) -> Result<Option<NodeSpec>, CatalogError> {
        if let Some(cached) = self.resolved.get(node_name) {
            return Ok(cached.clone());
        }
        let Some(entries) = self.entries.get(node_name) else {
            self.resolved.insert(node_name.to_string(), None);
            return Ok(None);
        };
        if entries.len() > 1 {
            let paths = entries
                .iter()
                .map(|entry| entry.catalog_path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(CatalogError::new(format!(
                "duplicate node '{node_name}' in {paths}"
            )));
        }
        let entry = &entries[0];
        let spec = parse_node_entry(
            node_name,
            &entry.raw_entry,
            &entry.catalog_path,
            &mut self.function_cache,
        )?;
        self.resolved.insert(node_name.to_string(), Some(spec.clone()));
        Ok(Some(spec))
    }
}

