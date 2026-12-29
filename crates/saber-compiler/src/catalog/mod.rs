//! Loading and validation of `.saber` node catalogs.
//!
//! Module layout:
//! - this module: public catalog/node/type models, path resolution, JSON value
//!   coercion against nominal types, catalog discovery/loading, and
//!   [`CatalogIndex`];
//! - [`parse`]: `.saber` JSON parsing, split into shared helpers/document
//!   entry points, `types`, `metadata`, `pins`, `primitive`, and `node`
//!   submodules;
//! - [`builtin`]: deterministic read-only catalog of schema floor primitives.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use indexmap::IndexMap;
use serde_json::Value;

use saber_schema::TypeSystemIndex;
pub use saber_wire::NominalRegistry;
use saber_wire::{
    coerce_json_value, CanonicalValue, NominalType, TypeContext, TypeSpec, ValueClass,
};

use crate::python_tool::top_level_functions;

pub const SABER_FILE: &str = ".saber";

/// Version of the `.saber` catalog document schema accepted by this compiler.
pub const CATALOG_SCHEMA_VERSION: u32 = 1;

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
    "var_set",
    "add_to_queue",
    "close_queue",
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
    "function",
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
    "kind", "graph", "exec", "inputs", "outputs", "error", "abstract", "comment",
];
const PIN_FIELDS: &[&str] = &["name", "type"];
const PIN_ALLOWED_FIELDS: &[&str] = &["name", "type", "default", "mock", "valueClass", "emitsOn"];
const EXEC_FIELDS: &[&str] = &["in", "out"];
const SKIP_DIRS: &[&str] = &[
    ".git",
    ".obsidian",
    ".venv",
    "venv",
    "__pycache__",
    "node_modules",
];
const SUPPORTED_LANGUAGES: &[&str] = &["python", "rust"];
const RUST_KEYWORDS: &[&str] = &[
    "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn", "for",
    "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return",
    "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where",
    "while", "async", "await", "dyn", "abstract", "become", "box", "do", "final", "macro",
    "override", "priv", "typeof", "unsized", "virtual", "yield", "try", "union", "gen",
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
    Primitive,
}

/// Kind of a user-declared nominal type in top-level catalog `types`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeDeclKind {
    Record,
    Enum,
    Alias,
}

impl TypeDeclKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Record => "record",
            Self::Enum => "enum",
            Self::Alias => "alias",
        }
    }
}

/// Ordered metadata for one nominal declaration parsed from `types`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeDeclarationSummary {
    pub name: String,
    pub kind: TypeDeclKind,
    pub type_params: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PinSpec {
    pub name: String,
    pub type_name: String,
    pub has_default: bool,
    pub default: Option<CanonicalValue>,
    pub has_mock: bool,
    pub mock: Option<CanonicalValue>,
    /// Optional explicit value-class metadata (`copy`, `immutable`, `shared`,
    /// `affine`, `linear`). Canonical declarations omitted this in older files;
    /// catalog validation checks it against intrinsic/declared classes.
    pub value_class: Option<String>,
    /// Raw `emitsOn` declaration on output pins (execOut name or index text).
    pub emits_on: Option<String>,
    /// Resolved exec-output ordinal owning this output pin. `None` for pins
    /// without `emitsOn` (default/legacy group 0) and input pins.
    pub emits_on_ordinal: Option<usize>,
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
            value_class: None,
            emits_on: None,
            emits_on_ordinal: None,
        }
    }

    /// Resolved exec-output group ordinal for a data output pin (default 0).
    pub fn output_group(&self) -> usize {
        self.emits_on_ordinal.unwrap_or(0)
    }

    /// True when this pin's declared type is a `queue<T>` capability resource.
    pub fn is_queue_capability(&self) -> bool {
        let trimmed = self.type_name.trim();
        trimmed.starts_with("queue<") || trimmed == "queue"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecSpec {
    pub inputs: usize,
    pub outputs: usize,
}

#[derive(Debug, Clone)]
pub struct NodeSpec {
    /// Catalog node key, used for graph references, tests, and runtime errors.
    pub name: String,
    /// Display label for UI surfaces; falls back to `name` when absent.
    pub display_name: Option<String>,
    /// Top-level function executed for script nodes; defaults to `name`.
    pub function_name: String,
    pub language: Option<String>,
    pub language_version: Option<String>,
    pub script: Option<PathBuf>,
    pub exec: ExecSpec,
    /// Optional `execIn` names (may be empty when omitted).
    pub exec_in_names: Vec<String>,
    /// Optional `execOut` names (may be empty when omitted).
    pub exec_out_names: Vec<String>,
    pub inputs: Vec<PinSpec>,
    pub outputs: Vec<PinSpec>,
    pub error: Option<PinSpec>,
    pub kind: NodeKind,
    pub graph: Option<PathBuf>,
    pub files: Vec<PathBuf>,
    pub catalog_dir: Option<PathBuf>,
    pub abstract_node: bool,
    pub comment: Option<String>,
    /// Canonical intrinsic ID for `kind: "primitive"` nodes.
    pub intrinsic: Option<String>,
    /// Node-level generic type parameters (`typeParams`).
    pub type_params: Vec<String>,
    /// Stable dot-namespaced effect labels (`effects`).
    pub effects: Vec<String>,
    /// Type-parameter constraints, e.g. `{"T": ["int", "float"]}`.
    pub type_constraints: BTreeMap<String, Vec<String>>,
    /// Nominal declarations from the owning catalog's top-level `types`.
    pub types: NominalRegistry,
}

impl NodeSpec {
    pub fn is_graph(&self) -> bool {
        self.kind == NodeKind::Graph
    }

    pub fn is_primitive(&self) -> bool {
        self.kind == NodeKind::Primitive
    }

    /// Type parsing context carrying catalog nominal declarations and this
    /// node's declared type parameters.
    pub fn type_context(&self) -> TypeContext {
        self.types
            .type_context_with_params(self.type_params.iter().cloned())
    }

    pub fn exec_input_name(&self, ordinal: usize) -> Option<&str> {
        self.exec_in_names.get(ordinal).map(String::as_str)
    }

    pub fn exec_output_name(&self, ordinal: usize) -> Option<&str> {
        self.exec_out_names.get(ordinal).map(String::as_str)
    }

    /// True when this script node uses the event-component session ABI:
    /// queue capability inputs, `emitsOn` output groups, or multiple exec pins.
    pub fn is_event_component(&self) -> bool {
        if self.kind != NodeKind::Script {
            return false;
        }
        if self.exec.inputs > 1 || self.exec.outputs > 1 {
            return true;
        }
        if self.inputs.iter().any(PinSpec::is_queue_capability) {
            return true;
        }
        self.outputs.iter().any(|pin| pin.emits_on.is_some())
    }
}

fn nominal_registries_equal(a: &NominalRegistry, b: &NominalRegistry) -> bool {
    let a_names: Vec<&str> = a.names().collect();
    let b_names: Vec<&str> = b.names().collect();
    if a_names != b_names {
        return false;
    }
    a_names.iter().all(|name| match (a.get(name), b.get(name)) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    })
}

impl PartialEq for NodeSpec {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.display_name == other.display_name
            && self.function_name == other.function_name
            && self.language == other.language
            && self.language_version == other.language_version
            && self.script == other.script
            && self.exec == other.exec
            && self.inputs == other.inputs
            && self.outputs == other.outputs
            && self.error == other.error
            && self.kind == other.kind
            && self.graph == other.graph
            && self.files == other.files
            && self.catalog_dir == other.catalog_dir
            && self.abstract_node == other.abstract_node
            && self.comment == other.comment
            && self.intrinsic == other.intrinsic
            && self.type_params == other.type_params
            && self.effects == other.effects
            && self.exec_in_names == other.exec_in_names
            && self.exec_out_names == other.exec_out_names
            && self.type_constraints == other.type_constraints
            && nominal_registries_equal(&self.types, &other.types)
    }
}

#[derive(Debug, Clone)]
pub struct Catalog {
    pub path: PathBuf,
    pub nodes: IndexMap<String, NodeSpec>,
    /// Nominal declarations from top-level `types`, shared by all nodes.
    pub types: NominalRegistry,
    /// Source-ordered metadata for the declarations in `types`.
    pub type_declarations: Vec<TypeDeclarationSummary>,
}

impl PartialEq for Catalog {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && self.nodes == other.nodes
            && self.type_declarations == other.type_declarations
            && nominal_registries_equal(&self.types, &other.types)
    }
}

impl Catalog {
    pub fn type_context(&self) -> TypeContext {
        self.types.type_context()
    }
}

/// Merge nominal declarations from `source` into `target`, keeping existing
/// declarations on name collisions (matching workspace catalog merging).
pub(crate) fn merge_nominal_registries(target: &mut NominalRegistry, source: &NominalRegistry) {
    for name in source.names() {
        if target.contains(name) {
            continue;
        }
        if let Some(entry) = source.get(name) {
            let _ = target.declare(
                name.to_string(),
                entry.type_params.clone(),
                entry.decl.clone(),
            );
        }
    }
}

/// Validate one node entry (typically from a single-node fragment) against a
/// supplied nominal registry, for example the sibling directory catalog's
/// declarations.
pub(crate) fn validate_node_entry_with_types(
    path: &Path,
    node_name: &str,
    raw_entry: &Value,
    types: &NominalRegistry,
) -> Result<NodeSpec, CatalogError> {
    let mut function_cache: HashMap<PathBuf, Vec<String>> = HashMap::new();
    parse_node_entry(node_name, raw_entry, path, &mut function_cache, types)
}

/// Validate a catalog document's top-level shape without parsing its nodes.
pub(crate) fn validate_catalog_document_value(
    path: &Path,
    data: &Value,
) -> Result<(), CatalogError> {
    parse_catalog_document_value(path, data).map(|_| ())
}

/// Load only the nominal type declarations from a catalog document.
pub(crate) fn load_catalog_types_file(path: &Path) -> Result<NominalRegistry, CatalogError> {
    read_catalog_document(path).map(|document| document.types)
}

/// Load and merge nominal type declarations from every catalog discovered under
/// `root`, without parsing node entries.
pub(crate) fn load_workspace_catalog_types(root: &Path) -> Result<NominalRegistry, CatalogError> {
    let mut merged = NominalRegistry::new();
    for catalog_path in discover_catalogs(root)? {
        let document = read_catalog_document(&catalog_path)?;
        merge_nominal_registries(&mut merged, &document.types);
    }
    Ok(merged)
}

/// Discover and merge nominal types from a directory's sibling `.saber`
/// catalog when one exists. Missing or invalid directory catalogs contribute
/// no types for standalone sidecar loading helpers.
pub(crate) fn directory_catalog_types(directory: &Path) -> NominalRegistry {
    let path = directory.join(SABER_FILE);
    if !path.is_file() {
        return NominalRegistry::new();
    }
    load_catalog_types_file(&path).unwrap_or_default()
}

pub fn resolve_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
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

mod builtin;
mod parse;

pub(crate) use parse::parse_json_value_strict;
use parse::{parse_catalog_document_value, parse_node_entry, read_catalog_document};

pub use builtin::{
    builtin_catalog, builtin_catalog_json, builtin_catalog_value, BuiltinCatalog, BuiltinPrimitive,
};

/// True when `spec` references one of the declared type-parameter names.
pub(crate) fn spec_contains_type_param(spec: &TypeSpec, type_params: &[String]) -> bool {
    match spec {
        TypeSpec::Nominal { name, args } => {
            if args.is_empty() && type_params.iter().any(|param| param == name) {
                return true;
            }
            args.iter()
                .any(|arg| spec_contains_type_param(arg, type_params))
        }
        TypeSpec::List(item) | TypeSpec::Map(item) => spec_contains_type_param(item, type_params),
        _ => false,
    }
}

/// Validate/coerce a JSON default or mock value against a catalog pin type.
///
/// Canonical/prelude/container types use the shared JSON coercer. Nominal
/// declarations are resolved through the catalog registry. When a type still
/// contains an unresolved node type parameter we deliberately skip value
/// coercion (the generic is only concrete after monomorphization) and decode
/// the JSON as a canonical `Value` shape instead.
pub(crate) fn coerce_json_in_catalog(
    raw: &Value,
    spec: &TypeSpec,
    registry: &NominalRegistry,
    type_params: &[String],
    path: &str,
) -> Result<CanonicalValue, String> {
    coerce_json_in_catalog_with_depth(raw, spec, registry, type_params, path, 0)
}

fn coerce_json_in_catalog_with_depth(
    raw: &Value,
    spec: &TypeSpec,
    registry: &NominalRegistry,
    type_params: &[String],
    path: &str,
    depth: usize,
) -> Result<CanonicalValue, String> {
    if depth > 128 {
        return Err(format!("{path}: type nesting depth exceeds maximum"));
    }
    if spec_contains_type_param(spec, type_params) {
        return coerce_json_value(raw, &TypeSpec::Value, path).map_err(|exc| exc.message);
    }
    match spec {
        TypeSpec::Nominal { name, args } => {
            if name == "Value" && args.is_empty() {
                return coerce_json_value(raw, &TypeSpec::Value, path).map_err(|exc| exc.message);
            }
            if name == "Result" && args.len() == 1 {
                return coerce_json_result(raw, &args[0], registry, type_params, path, depth + 1);
            }
            if name == "Error" && args.is_empty() {
                let decoded =
                    coerce_json_value(raw, &TypeSpec::Value, path).map_err(|exc| exc.message)?;
                return registry
                    .coerce_value(&decoded, spec, path)
                    .map_err(|exc| exc.message);
            }
            let Some(entry) = registry.get(name) else {
                return Err(format!("{path}: unknown nominal type '{name}'"));
            };
            if entry.type_params.len() != args.len() {
                return Err(format!(
                    "{path}: nominal type '{}' expects {} type argument(s), got {}",
                    name,
                    entry.type_params.len(),
                    args.len()
                ));
            }
            let bindings: BTreeMap<String, TypeSpec> = entry
                .type_params
                .iter()
                .cloned()
                .zip(args.iter().cloned())
                .collect();
            match &entry.decl {
                NominalType::Alias(target) => {
                    let target = target.substitute(&bindings);
                    coerce_json_in_catalog_with_depth(
                        raw,
                        &target,
                        registry,
                        type_params,
                        path,
                        depth + 1,
                    )
                }
                NominalType::Record { fields } => {
                    let Some(obj) = raw.as_object() else {
                        return Err(format!("{path}: record '{name}' expects a JSON object"));
                    };
                    let expected: BTreeSet<&str> =
                        fields.iter().map(|(field, _)| field.as_str()).collect();
                    let missing: Vec<String> = fields
                        .iter()
                        .filter(|(field, _)| !obj.contains_key(field))
                        .map(|(field, _)| field.clone())
                        .collect();
                    let extra: Vec<String> = obj
                        .keys()
                        .filter(|key| !expected.contains(key.as_str()))
                        .cloned()
                        .collect();
                    if !missing.is_empty() || !extra.is_empty() {
                        return Err(format!(
                            "{path}: record '{name}' field mismatch (missing: {:?}, extra: {:?})",
                            missing, extra
                        ));
                    }
                    let mut result = BTreeMap::new();
                    for (field, field_spec) in fields {
                        let field_spec = field_spec.substitute(&bindings);
                        let value = coerce_json_in_catalog_with_depth(
                            &obj[field],
                            &field_spec,
                            registry,
                            type_params,
                            &format!("{path}.{field}"),
                            depth + 1,
                        )?;
                        result.insert(field.clone(), value);
                    }
                    Ok(CanonicalValue::Map(result))
                }
                NominalType::Enum { variants } => {
                    let Some(obj) = raw.as_object() else {
                        return Err(format!(
                            "{path}: enum '{name}' expects a tagged JSON object {{\"tag\", \"fields\"}}"
                        ));
                    };
                    if let Some(extra) = obj
                        .keys()
                        .find(|key| key.as_str() != "tag" && key.as_str() != "fields")
                    {
                        return Err(format!(
                            "{path}: enum '{name}' tagged object has unexpected key '{extra}'"
                        ));
                    }
                    let Some(tag) = obj.get("tag").and_then(Value::as_str) else {
                        return Err(format!(
                            "{path}: enum '{name}' tagged object requires string 'tag'"
                        ));
                    };
                    let Some((_, variant_fields)) =
                        variants.iter().find(|(variant, _)| variant == tag)
                    else {
                        let known: Vec<&str> = variants
                            .iter()
                            .map(|(variant, _)| variant.as_str())
                            .collect();
                        return Err(format!(
                            "{path}: enum '{name}' has unknown variant '{tag}' (expected one of {:?})",
                            known
                        ));
                    };
                    let field_obj = match obj.get("fields") {
                        None | Some(Value::Null) => None,
                        Some(Value::Object(map)) => Some(map),
                        Some(_) => {
                            return Err(format!(
                                "{path}: enum '{name}' variant '{tag}' field 'fields' must be an object"
                            ))
                        }
                    };
                    if variant_fields.is_empty() {
                        if let Some(map) = field_obj {
                            if !map.is_empty() {
                                return Err(format!(
                                    "{path}: unit variant '{name}.{tag}' must not carry fields"
                                ));
                            }
                        }
                        let mut result = BTreeMap::new();
                        result.insert("tag".to_string(), CanonicalValue::String(tag.to_string()));
                        return Ok(CanonicalValue::Map(result));
                    }
                    let Some(map) = field_obj else {
                        return Err(format!(
                            "{path}: enum variant '{name}.{tag}' requires fields {:?}",
                            variant_fields
                                .iter()
                                .map(|(field, _)| field.as_str())
                                .collect::<Vec<_>>()
                        ));
                    };
                    let expected: BTreeSet<&str> = variant_fields
                        .iter()
                        .map(|(field, _)| field.as_str())
                        .collect();
                    let missing: Vec<String> = variant_fields
                        .iter()
                        .filter(|(field, _)| !map.contains_key(field))
                        .map(|(field, _)| field.clone())
                        .collect();
                    let extra: Vec<String> = map
                        .keys()
                        .filter(|key| !expected.contains(key.as_str()))
                        .cloned()
                        .collect();
                    if !missing.is_empty() || !extra.is_empty() {
                        return Err(format!(
                            "{path}: enum variant '{name}.{tag}' field mismatch (missing: {:?}, extra: {:?})",
                            missing, extra
                        ));
                    }
                    let mut result_fields = BTreeMap::new();
                    for (field, field_spec) in variant_fields {
                        let field_spec = field_spec.substitute(&bindings);
                        let value = coerce_json_in_catalog_with_depth(
                            &map[field],
                            &field_spec,
                            registry,
                            type_params,
                            &format!("{path}.{field}"),
                            depth + 1,
                        )?;
                        result_fields.insert(field.clone(), value);
                    }
                    let mut result = BTreeMap::new();
                    result.insert("tag".to_string(), CanonicalValue::String(tag.to_string()));
                    result.insert("fields".to_string(), CanonicalValue::Map(result_fields));
                    Ok(CanonicalValue::Map(result))
                }
            }
        }
        TypeSpec::List(item) => {
            let Some(items) = raw.as_array() else {
                return Err(format!("{path}: expected list"));
            };
            let mut result = Vec::with_capacity(items.len());
            for (index, item_raw) in items.iter().enumerate() {
                result.push(coerce_json_in_catalog_with_depth(
                    item_raw,
                    item,
                    registry,
                    type_params,
                    &format!("{path}[{index}]"),
                    depth + 1,
                )?);
            }
            Ok(CanonicalValue::List(result))
        }
        TypeSpec::Map(value_spec) => {
            let Some(obj) = raw.as_object() else {
                return Err(format!("{path}: expected map"));
            };
            let mut result = BTreeMap::new();
            for (key, item_raw) in obj {
                let value = coerce_json_in_catalog_with_depth(
                    item_raw,
                    value_spec,
                    registry,
                    type_params,
                    &format!("{path}[{key:?}]"),
                    depth + 1,
                )?;
                result.insert(key.clone(), value);
            }
            Ok(CanonicalValue::Map(result))
        }
        _ => coerce_json_value(raw, spec, path).map_err(|exc| exc.message),
    }
}

fn coerce_json_result(
    raw: &Value,
    ok_type: &TypeSpec,
    registry: &NominalRegistry,
    type_params: &[String],
    path: &str,
    depth: usize,
) -> Result<CanonicalValue, String> {
    let Some(obj) = raw.as_object() else {
        return Err(format!(
            "{path}: Result<T> expects a tagged JSON object {{\"tag\", \"fields\"}}"
        ));
    };
    if let Some(extra) = obj
        .keys()
        .find(|key| key.as_str() != "tag" && key.as_str() != "fields")
    {
        return Err(format!(
            "{path}: Result<T> tagged object has unexpected key '{extra}'"
        ));
    }
    let Some(tag) = obj.get("tag").and_then(Value::as_str) else {
        return Err(format!(
            "{path}: Result<T> tagged object requires string 'tag'"
        ));
    };
    let Some(Value::Object(fields)) = obj.get("fields") else {
        return Err(format!("{path}: Result<T> requires a 'fields' object"));
    };
    let mut result_fields = BTreeMap::new();
    match tag {
        "Ok" => {
            if fields.len() != 1 || !fields.contains_key("value") {
                return Err(format!(
                    "{path}: Result Ok variant requires exactly field 'value'"
                ));
            }
            let value = coerce_json_in_catalog_with_depth(
                &fields["value"],
                ok_type,
                registry,
                type_params,
                &format!("{path}.value"),
                depth + 1,
            )?;
            result_fields.insert("value".to_string(), value);
        }
        "Err" => {
            if fields.len() != 1 || !fields.contains_key("error") {
                return Err(format!(
                    "{path}: Result Err variant requires exactly field 'error'"
                ));
            }
            let error_spec = TypeSpec::Nominal {
                name: "Error".to_string(),
                args: Vec::new(),
            };
            let value = coerce_json_in_catalog_with_depth(
                &fields["error"],
                &error_spec,
                registry,
                type_params,
                &format!("{path}.error"),
                depth + 1,
            )?;
            result_fields.insert("error".to_string(), value);
        }
        other => return Err(format!("{path}: Result<T> has unknown variant '{other}'")),
    }
    let mut result = BTreeMap::new();
    result.insert("tag".to_string(), CanonicalValue::String(tag.to_string()));
    result.insert("fields".to_string(), CanonicalValue::Map(result_fields));
    Ok(CanonicalValue::Map(result))
}

pub fn load_catalog_node(path: &Path, node_name: &str) -> Result<NodeSpec, CatalogError> {
    let document = read_catalog_document(path)?;
    let raw_entry = document
        .nodes
        .get(node_name)
        .ok_or_else(|| error(path, format!("node '{node_name}' not found")))?;
    parse_node_entry(
        node_name,
        raw_entry,
        path,
        &mut HashMap::new(),
        &document.types,
    )
}

pub fn load_catalog(path: &Path) -> Result<Catalog, CatalogError> {
    let document = read_catalog_document(path)?;
    let mut function_cache: HashMap<PathBuf, Vec<String>> = HashMap::new();
    let mut nodes: IndexMap<String, NodeSpec> = IndexMap::new();
    for (node_name, raw_entry) in &document.nodes {
        let spec = parse_node_entry(
            node_name,
            raw_entry,
            path,
            &mut function_cache,
            &document.types,
        )?;
        nodes.insert(node_name.clone(), spec);
    }
    Ok(Catalog {
        path: resolve_path(path),
        nodes,
        types: document.types,
        type_declarations: document.type_declarations,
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
    types: NominalRegistry,
}

pub struct CatalogIndex {
    root: PathBuf,
    entries: HashMap<String, Vec<IndexEntry>>,
    types: NominalRegistry,
    function_cache: HashMap<PathBuf, Vec<String>>,
    resolved: HashMap<String, Option<NodeSpec>>,
}

impl CatalogIndex {
    pub fn new(root: &Path) -> Result<Self, CatalogError> {
        let mut index = Self {
            root: root.to_path_buf(),
            entries: HashMap::new(),
            types: NominalRegistry::new(),
            function_cache: HashMap::new(),
            resolved: HashMap::new(),
        };
        index.scan()?;
        Ok(index)
    }

    /// All catalog nominal type declarations discovered under the index root.
    pub fn types(&self) -> &NominalRegistry {
        &self.types
    }

    fn scan(&mut self) -> Result<(), CatalogError> {
        for catalog_path in discover_catalogs(&self.root)? {
            let document = read_catalog_document(&catalog_path)?;
            merge_nominal_registries(&mut self.types, &document.types);
            for (node_name, raw_entry) in &document.nodes {
                if !node_name.trim().is_empty() {
                    self.entries
                        .entry(node_name.clone())
                        .or_default()
                        .push(IndexEntry {
                            catalog_path: catalog_path.clone(),
                            raw_entry: raw_entry.clone(),
                            types: document.types.clone(),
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
            &entry.types,
        )?;
        self.resolved
            .insert(node_name.to_string(), Some(spec.clone()));
        Ok(Some(spec))
    }
}
