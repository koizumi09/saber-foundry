//! Graph variable sidecar (`.vars`) loading and validation.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde_json::Value;

use saber_schema::TypeSystemIndex;
use saber_wire::{format_type, CanonicalValue, NominalRegistry, TypeSpec};

use crate::bind::resolve_nominal_aliases;
use crate::catalog::{coerce_json_in_catalog, merge_nominal_registries, NodeSpec};
use crate::util::{py_repr_json, py_repr_string};
use crate::Diagnostic;

pub const VARS_SUFFIX: &str = ".vars";
pub const DEFAULT_QUEUE_CAPACITY: i64 = 64;
pub const SUPPORTED_ON_FULL: &[&str] = &["error"];
pub const DEFAULT_ON_FULL: &str = "error";
pub const SUPPORTED_VARIABLE_LANGUAGES: &[&str] = &["python", "rust"];

#[derive(Debug, Clone, PartialEq)]
pub struct GraphVariable {
    pub id: String,
    pub name: String,
    /// Canonical type string (`int`, `queue<int>`, `queue<Value>`, ...).
    pub r#type: String,
    pub capacity: i64,
    /// `"queue"` or `"value"`.
    pub kind: String,
    pub on_full: String,
    /// Optional script queue language (`python`/`rust`); also the language of
    /// language-specific value variables.
    pub language: Option<String>,
    /// Original declared type text (e.g. Rust `i32` or `queue<i64>`).
    pub declared_type: Option<String>,
    pub initial_value: Option<CanonicalValue>,
    /// Canonical element type string of a queue variable (`int`, `Value`, `JobRequest`).
    pub element_type: Option<String>,
    /// Canonical element `TypeSpec` of a queue variable.
    pub element_spec: Option<TypeSpec>,
}

impl GraphVariable {
    pub fn is_queue(&self) -> bool {
        self.kind == "queue" || self.r#type.trim().starts_with("queue<")
    }

    pub fn is_language_specific(&self) -> bool {
        self.language.is_some()
    }

    /// Configured queue language (`python`, `rust`, or `None` for neutral).
    pub fn queue_language(&self) -> Option<&str> {
        if self.is_queue() {
            self.language.as_deref()
        } else {
            None
        }
    }
}

/// Merge the nominal type declarations carried by catalog node specs into one
/// registry for `.vars` queue element resolution.
pub fn merged_nominal_registry(nodes: &IndexMap<String, NodeSpec>) -> NominalRegistry {
    let mut merged = NominalRegistry::new();
    for spec in nodes.values() {
        merge_nominal_registries(&mut merged, &spec.types);
    }
    merged
}

pub fn variables_path_for(graph_path: &Path) -> PathBuf {
    let mut path = graph_path.to_path_buf();
    path.set_extension("vars");
    path
}

fn parse_value_type_with_registry(
    text: &str,
    registry: &NominalRegistry,
) -> Result<TypeSpec, String> {
    let schema = TypeSystemIndex::shared();
    let context = registry.type_context();
    let spec = TypeSpec::parse_in_context(text, schema, &context).map_err(|error| error.message)?;
    if spec.contains_dynamic() {
        return Err(
            "the 'dynamic' pin type is only allowed on non-abstract Python script node pins"
                .to_string(),
        );
    }
    if spec.is_resource() || spec.contains_resource() {
        return Err(format!(
            "type {} is a resource type; declare queues explicitly as queue<T> queue variables",
            py_repr_string(text)
        ));
    }
    Ok(spec)
}

/// Infer the canonical Saber type of a Python/JSON value.
pub fn infer_python_type(value: &Value) -> String {
    match value {
        Value::Null => "Value".to_string(),
        Value::Bool(_) => "bool".to_string(),
        Value::Number(number) => {
            if number.is_i64() || number.is_u64() {
                "int".to_string()
            } else {
                "float".to_string()
            }
        }
        Value::String(_) => "string".to_string(),
        Value::Array(items) => {
            if items.is_empty() {
                return "list<Value>".to_string();
            }
            let mut types = HashSet::new();
            for item in items {
                types.insert(infer_python_type(item));
            }
            if types.len() == 1 {
                let item_type = types.iter().next().unwrap();
                if item_type != "Value" {
                    return format!("list<{item_type}>");
                }
            }
            "list<Value>".to_string()
        }
        Value::Object(entries) => {
            if entries.is_empty() {
                return "map<string, Value>".to_string();
            }
            let mut types = HashSet::new();
            for item in entries.values() {
                types.insert(infer_python_type(item));
            }
            if types.len() == 1 {
                let value_type = types.iter().next().unwrap();
                if value_type != "Value" {
                    return format!("map<string, {value_type}>");
                }
            }
            "map<string, Value>".to_string()
        }
    }
}

struct RustTypeParser<'a> {
    text: &'a str,
    chars: Vec<char>,
    pos: usize,
    schema: &'a TypeSystemIndex,
    registry: Option<&'a NominalRegistry>,
}

impl<'a> RustTypeParser<'a> {
    fn new(text: &'a str, registry: Option<&'a NominalRegistry>) -> Self {
        Self {
            text,
            chars: text.chars().collect(),
            pos: 0,
            schema: TypeSystemIndex::shared(),
            registry,
        }
    }

    fn parse(&mut self) -> Result<String, String> {
        let result = self.parse_type()?;
        self.skip_ws();
        if self.pos != self.chars.len() {
            return Err(format!(
                "unexpected trailing input at position {}",
                self.pos + 1
            ));
        }
        Ok(result)
    }

    fn skip_ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.skip_ws();
        self.chars.get(self.pos).copied()
    }

    fn expect(&mut self, expected: char) -> Result<(), String> {
        self.skip_ws();
        if self.chars.get(self.pos).copied() != Some(expected) {
            return Err(format!(
                "expected {} at position {}",
                py_repr_string(&expected.to_string()),
                self.pos + 1
            ));
        }
        self.pos += 1;
        Ok(())
    }

    fn identifier(&mut self) -> Result<String, String> {
        self.skip_ws();
        let start = self.pos;
        while self.pos < self.chars.len() {
            let ch = self.chars[self.pos];
            if ch.is_alphanumeric() || ch == '_' {
                self.pos += 1;
            } else {
                break;
            }
        }
        if start == self.pos {
            return Err(format!("expected a type name at position {}", self.pos + 1));
        }
        Ok(self.chars[start..self.pos].iter().collect())
    }

    fn parse_type(&mut self) -> Result<String, String> {
        self.skip_ws();
        if self.peek() == Some('&') {
            self.pos += 1;
            self.skip_ws();
            if self.peek() == Some('\'') {
                self.pos += 1;
                while self.pos < self.chars.len()
                    && (self.chars[self.pos].is_alphanumeric() || self.chars[self.pos] == '_')
                {
                    self.pos += 1;
                }
            }
            return self.parse_type();
        }
        let name = self.identifier()?;
        let canonical = self
            .schema
            .canonical_for_rust_alias(&name)
            .map(str::to_string);
        match canonical.as_deref() {
            Some("bool") => return Ok("bool".to_string()),
            Some("int") => return Ok("int".to_string()),
            Some("float") => return Ok("float".to_string()),
            Some("string") => return Ok("string".to_string()),
            Some("bytes") => return Ok("bytes".to_string()),
            Some("Value") => return Ok("Value".to_string()),
            Some("list") => {
                self.expect('<')?;
                let inner_name = self.peek_identifier();
                let inner = self.parse_type()?;
                self.expect('>')?;
                if name == "Vec" && inner_name == "u8" {
                    return Ok("bytes".to_string());
                }
                return Ok(format!("list<{inner}>"));
            }
            Some("map") => {
                self.expect('<')?;
                let key = self.parse_type()?;
                if key != "string" {
                    return Err("map keys must be String".to_string());
                }
                self.expect(',')?;
                let value = self.parse_type()?;
                self.expect('>')?;
                return Ok(format!("map<string, {value}>"));
            }
            _ => {}
        }
        if let Some(registry) = self.registry {
            if let Some(entry) = registry.get(&name) {
                let mut args = Vec::new();
                if self.peek() == Some('<') {
                    self.expect('<')?;
                    loop {
                        args.push(self.parse_type()?);
                        self.skip_ws();
                        if self.chars.get(self.pos).copied() == Some(',') {
                            self.pos += 1;
                            continue;
                        }
                        break;
                    }
                    self.expect('>')?;
                }
                if entry.type_params.len() != args.len() {
                    return Err(format!(
                        "nominal type '{}' expects {} type argument(s), got {}",
                        name,
                        entry.type_params.len(),
                        args.len()
                    ));
                }
                if args.is_empty() {
                    return Ok(name);
                }
                return Ok(format!("{}<{}>", name, args.join(", ")));
            }
        }
        let _ = self.text;
        Err(format!(
            "unsupported Rust type '{name}'; supported types include bool, integer types, float types, String/&str, Vec<T>, HashMap<String, T>, and BTreeMap<String, T>"
        ))
    }

    fn peek_identifier(&mut self) -> String {
        self.skip_ws();
        let start = self.pos;
        let mut pos = self.pos;
        while pos < self.chars.len() {
            let ch = self.chars[pos];
            if ch.is_alphanumeric() || ch == '_' {
                pos += 1;
            } else {
                break;
            }
        }
        self.chars[start..pos].iter().collect()
    }
}

/// Map an explicitly declared Rust type to its canonical Saber type.
pub fn parse_rust_variable_type(text: &str) -> Result<String, String> {
    parse_rust_variable_type_with_types(text, &NominalRegistry::new())
}

/// Map an explicitly declared Rust type to its canonical Saber type, resolving
/// catalog nominal type names when supplied.
pub fn parse_rust_variable_type_with_types(
    text: &str,
    registry: &NominalRegistry,
) -> Result<String, String> {
    if text.trim().is_empty() {
        return Err("Rust variables require an explicit type".to_string());
    }
    RustTypeParser::new(text.trim(), Some(registry)).parse()
}

pub fn default_value_for_type(type_name: &str) -> Result<CanonicalValue, String> {
    default_value_for_type_with_types(type_name, &NominalRegistry::new())
}

fn default_value_for_type_with_types(
    type_name: &str,
    registry: &NominalRegistry,
) -> Result<CanonicalValue, String> {
    let spec = parse_value_type_with_registry(type_name, registry)?;
    default_value_for_spec(&spec, registry, type_name)
}

fn default_value_for_spec(
    spec: &TypeSpec,
    registry: &NominalRegistry,
    original: &str,
) -> Result<CanonicalValue, String> {
    let resolved = resolve_nominal_aliases(spec, registry);
    match resolved {
        TypeSpec::Bool => Ok(CanonicalValue::Bool(false)),
        TypeSpec::Int => Ok(CanonicalValue::Int(0)),
        TypeSpec::Float => Ok(CanonicalValue::Float(0.0)),
        TypeSpec::String => Ok(CanonicalValue::String(String::new())),
        TypeSpec::Bytes => Ok(CanonicalValue::Bytes(Vec::new())),
        TypeSpec::Value => Ok(CanonicalValue::Null),
        TypeSpec::Dynamic => Err(format!("unsupported variable type {original:?}")),
        TypeSpec::List(_) => Ok(CanonicalValue::List(Vec::new())),
        TypeSpec::Map(_) => Ok(CanonicalValue::Map(Default::default())),
        TypeSpec::Queue(_) => Err(format!("unsupported variable type {original:?}")),
        TypeSpec::Nominal { ref name, .. } if name == "Value" => Ok(CanonicalValue::Null),
        TypeSpec::Nominal { .. } => Err(format!("unsupported variable type {original:?}")),
    }
}

/// Validate and convert a JSON value to the canonical type's runtime value.
pub fn coerce_value_for_type_json(
    value: &Value,
    type_name: &str,
) -> Result<CanonicalValue, String> {
    coerce_value_for_type_json_with_types(value, type_name, &NominalRegistry::new())
}

fn coerce_value_for_type_json_with_types(
    value: &Value,
    type_name: &str,
    registry: &NominalRegistry,
) -> Result<CanonicalValue, String> {
    let spec = parse_value_type_with_registry(type_name, registry)?;
    coerce_json_in_catalog(value, &spec, registry, &[], "value")
}

fn diagnostic(code: &str, path_name: &str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::error(code, format!("{path_name}: {}", message.into()))
}

/// Split `queue<...>` and return the raw inner type expression.
fn split_queue_type_text(text: &str) -> Result<&str, String> {
    let trimmed = text.trim();
    if trimmed == "queue" {
        return Err(
            "bare 'queue' is no longer supported; declare queue<T> explicitly (for example queue<Value> or queue<JobRequest>) and remove old callable/job queue semantics"
                .to_string(),
        );
    }
    let Some(rest) = trimmed.strip_prefix("queue") else {
        return Err(format!("expected queue<T>, got {}", py_repr_string(text)));
    };
    let rest = rest.trim_start();
    let Some(rest) = rest.strip_prefix('<') else {
        return Err(format!(
            "expected queue<T> after 'queue; got {}",
            py_repr_string(text)
        ));
    };
    let mut depth = 1usize;
    let chars: Vec<(usize, char)> = rest.char_indices().collect();
    for (index, ch) in &chars {
        match ch {
            '<' => depth += 1,
            '>' => {
                depth -= 1;
                if depth == 0 {
                    let trailing = rest[index + ch.len_utf8()..].trim();
                    if !trailing.is_empty() {
                        return Err(format!(
                            "unexpected trailing input after queue<T>: {}",
                            py_repr_string(trailing)
                        ));
                    }
                    let inner = rest[..*index].trim();
                    if inner.is_empty() {
                        return Err("queue<T> requires a non-empty element type".to_string());
                    }
                    return Ok(inner);
                }
            }
            _ => {}
        }
    }
    Err("queue<T> is missing its closing '>'".to_string())
}

/// Load `<graph>.vars` sidecar declarations. Missing file means no variables.
pub fn load_graph_variables(
    graph_path: &Path,
) -> (IndexMap<String, GraphVariable>, Vec<Diagnostic>) {
    let directory = graph_path.parent().unwrap_or(Path::new("."));
    let registry = crate::catalog::directory_catalog_types(directory);
    load_graph_variables_with_types(graph_path, &registry)
}

/// Load `<graph>.vars` with a merged catalog nominal registry available for
/// resolving language-neutral `queue<CatalogNominal>` element declarations.
pub fn load_graph_variables_with_types(
    graph_path: &Path,
    registry: &NominalRegistry,
) -> (IndexMap<String, GraphVariable>, Vec<Diagnostic>) {
    let path = variables_path_for(graph_path);
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    if !path.is_file() {
        return (IndexMap::new(), diagnostics);
    }
    let file_label = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    let raw: Value = match fs::read_to_string(&path)
        .map_err(|exc| exc.to_string())
        .and_then(|text| serde_json::from_str(&text).map_err(|exc| exc.to_string()))
    {
        Ok(value) => value,
        Err(exc) => {
            diagnostics.push(diagnostic(
                "vars-invalid",
                &file_label,
                format!("invalid graph variables JSON: {exc}"),
            ));
            return (IndexMap::new(), diagnostics);
        }
    };
    let Some(root) = raw.as_object() else {
        diagnostics.push(diagnostic(
            "vars-invalid",
            &file_label,
            "root must be a JSON object",
        ));
        return (IndexMap::new(), diagnostics);
    };
    let version = root.get("version").cloned().unwrap_or(Value::from(1));
    if version != 1 {
        diagnostics.push(diagnostic(
            "vars-version",
            &file_label,
            format!("unsupported vars version {}", py_repr_json(&version)),
        ));
    }
    let empty_vars = Value::Array(Vec::new());
    let raw_vars = match root.get("variables") {
        None => &empty_vars,
        Some(value) => value,
    };
    let Some(entries) = raw_vars.as_array() else {
        diagnostics.push(diagnostic(
            "vars-invalid",
            &file_label,
            "'variables' must be an array",
        ));
        return (IndexMap::new(), diagnostics);
    };
    let schema = TypeSystemIndex::shared();
    let registry_context = registry.type_context();
    let mut variables: IndexMap<String, GraphVariable> = IndexMap::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    for (index, entry) in entries.iter().enumerate() {
        let Some(entry_obj) = entry.as_object() else {
            diagnostics.push(diagnostic(
                "vars-invalid",
                &file_label,
                format!("variables[{index}] must be an object"),
            ));
            continue;
        };
        let raw_id = entry_obj.get("id");
        let raw_name = entry_obj.get("name");
        let Some(var_id) = raw_id
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
        else {
            diagnostics.push(diagnostic(
                "vars-invalid",
                &file_label,
                format!("variables[{index}].id must be a non-empty string"),
            ));
            continue;
        };
        let Some(name) = raw_name
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
        else {
            diagnostics.push(diagnostic(
                "vars-invalid",
                &file_label,
                format!("variable '{var_id}' needs a non-empty name"),
            ));
            continue;
        };
        let var_id = var_id.trim().to_string();
        let name = name.trim().to_string();
        if seen_ids.contains(&var_id) || variables.contains_key(&name) {
            diagnostics.push(diagnostic(
                "vars-duplicate",
                &file_label,
                format!("duplicate variable id '{var_id}' or name '{name}'"),
            ));
            continue;
        }

        let language_raw = entry_obj.get("language").filter(|value| !value.is_null());
        let mut language: Option<String> = None;
        if let Some(raw_language) = language_raw {
            let valid = raw_language
                .as_str()
                .filter(|text| SUPPORTED_VARIABLE_LANGUAGES.contains(text));
            match valid {
                Some(text) => language = Some(text.to_string()),
                None => {
                    diagnostics.push(diagnostic(
                        "vars-language",
                        &file_label,
                        format!(
                            "variable '{name}' has unsupported language {}; supported languages are: {}",
                            py_repr_json(raw_language),
                            SUPPORTED_VARIABLE_LANGUAGES.join(", ")
                        ),
                    ));
                    continue;
                }
            }
        }

        let raw_type = entry_obj.get("type").filter(|value| !value.is_null());
        let initializer = match entry_obj.get("initializer") {
            None => serde_json::Map::new(),
            Some(Value::Object(map)) => map.clone(),
            Some(_) => {
                diagnostics.push(diagnostic(
                    "vars-initializer",
                    &file_label,
                    format!("variable '{name}' initializer must be an object"),
                ));
                continue;
            }
        };

        let queue_type_text = raw_type
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| {
                *text == "queue" || text.starts_with("queue<") || text.starts_with("queue ")
            });
        if let Some(raw_type_text) = queue_type_text {
            let inner_text = match split_queue_type_text(raw_type_text) {
                Ok(inner) => inner,
                Err(exc) => {
                    diagnostics.push(diagnostic(
                        "vars-type",
                        &file_label,
                        format!("variable '{name}' has invalid queue type: {exc}"),
                    ));
                    continue;
                }
            };
            let capacity = match initializer.get("capacity") {
                None => DEFAULT_QUEUE_CAPACITY,
                Some(value) => match value.as_i64() {
                    Some(number) if number >= 1 => number,
                    _ => {
                        diagnostics.push(diagnostic(
                            "vars-capacity",
                            &file_label,
                            format!("variable '{name}' capacity must be a positive integer"),
                        ));
                        DEFAULT_QUEUE_CAPACITY
                    }
                },
            };
            let on_full = match initializer.get("onFull") {
                None => DEFAULT_ON_FULL.to_string(),
                Some(Value::String(text)) if SUPPORTED_ON_FULL.contains(&text.as_str()) => {
                    text.clone()
                }
                Some(Value::String(text)) if text == "wait" => {
                    diagnostics.push(diagnostic(
                        "vars-on-full",
                        &file_label,
                        format!(
                            "variable '{name}' onFull 'wait' is no longer supported; queues fail with structured queue.full (onFull must be 'error')"
                        ),
                    ));
                    DEFAULT_ON_FULL.to_string()
                }
                Some(_) => {
                    diagnostics.push(diagnostic(
                        "vars-on-full",
                        &file_label,
                        format!(
                            "variable '{name}' onFull must be one of: {}",
                            SUPPORTED_ON_FULL.join(", ")
                        ),
                    ));
                    DEFAULT_ON_FULL.to_string()
                }
            };
            let (element_type, element_spec) = match language.as_deref() {
                Some("python") => {
                    if inner_text != "Value" {
                        diagnostics.push(diagnostic(
                            "vars-type",
                            &file_label,
                            format!(
                                "Python queue variable '{name}' must declare queue<Value>, got {}",
                                py_repr_string(raw_type_text)
                            ),
                        ));
                        continue;
                    }
                    (TypeSpec::Value.format(), TypeSpec::Value)
                }
                Some("rust") => {
                    let canonical = match parse_rust_variable_type_with_types(inner_text, registry)
                    {
                        Ok(canonical) => canonical,
                        Err(exc) => {
                            diagnostics.push(diagnostic(
                                "vars-type",
                                &file_label,
                                format!(
                                    "Rust queue variable '{name}' has invalid element type {}: {exc}",
                                    py_repr_string(inner_text)
                                ),
                            ));
                            continue;
                        }
                    };
                    match TypeSpec::parse_in_context(&canonical, schema, &registry_context) {
                        Ok(spec) => (format_type(&spec), spec),
                        Err(exc) => {
                            diagnostics.push(diagnostic(
                                "vars-type",
                                &file_label,
                                format!(
                                    "Rust queue variable '{name}' element type {} resolved to invalid canonical type '{canonical}': {}",
                                    py_repr_string(inner_text),
                                    exc.message
                                ),
                            ));
                            continue;
                        }
                    }
                }
                _ => match TypeSpec::parse_in_context(inner_text, schema, &registry_context) {
                    Ok(spec) => {
                        if spec.contains_resource() || spec.contains_dynamic() {
                            diagnostics.push(diagnostic(
                                "vars-type",
                                &file_label,
                                format!(
                                    "queue variable '{name}' has unsupported element type {}",
                                    py_repr_string(inner_text)
                                ),
                            ));
                            continue;
                        }
                        (format_type(&spec), spec)
                    }
                    Err(exc) => {
                        diagnostics.push(diagnostic(
                            "vars-type",
                            &file_label,
                            format!(
                                "queue variable '{name}' has invalid element type {}: {}",
                                py_repr_string(inner_text),
                                exc.message
                            ),
                        ));
                        continue;
                    }
                },
            };
            let canonical_queue_type = format!("queue<{element_type}>");
            seen_ids.insert(var_id.clone());
            variables.insert(
                name.clone(),
                GraphVariable {
                    id: var_id,
                    name,
                    r#type: canonical_queue_type,
                    capacity,
                    kind: "queue".to_string(),
                    on_full,
                    language,
                    declared_type: Some(raw_type_text.to_string()),
                    initial_value: None,
                    element_type: Some(element_type),
                    element_spec: Some(element_spec),
                },
            );
            continue;
        }

        let raw_value = initializer.get("value");
        if language.as_deref() == Some("python") {
            if let Some(raw_type_value) = raw_type {
                if raw_type_value.as_str().is_none() {
                    diagnostics.push(diagnostic(
                        "vars-type",
                        &file_label,
                        format!("variable '{name}' type must be a string"),
                    ));
                    continue;
                }
            }
            let inferred = infer_python_type(raw_value.unwrap_or(&Value::Null));
            if let Some(Value::String(raw_type_text)) = raw_type {
                let trimmed = raw_type_text.trim();
                if !trimmed.is_empty() && trimmed != "Value" && trimmed != inferred {
                    diagnostics.push(diagnostic(
                        "vars-type",
                        &file_label,
                        format!(
                            "Python variable '{name}' type is inferred from its initializer value as '{inferred}', not '{trimmed}'"
                        ),
                    ));
                    continue;
                }
            }
            let value = raw_value.unwrap_or(&Value::Null);
            match coerce_value_for_type_json_with_types(value, &inferred, registry) {
                Ok(initial_value) => {
                    seen_ids.insert(var_id.clone());
                    variables.insert(
                        name.clone(),
                        GraphVariable {
                            id: var_id,
                            name,
                            r#type: inferred,
                            capacity: DEFAULT_QUEUE_CAPACITY,
                            kind: "value".to_string(),
                            on_full: DEFAULT_ON_FULL.to_string(),
                            language: Some("python".to_string()),
                            declared_type: None,
                            initial_value: Some(initial_value),
                            element_type: None,
                            element_spec: None,
                        },
                    );
                }
                Err(exc) => diagnostics.push(diagnostic(
                    "vars-value",
                    &file_label,
                    format!("variable '{name}' initializer value is invalid: {exc}"),
                )),
            }
            continue;
        }

        if language.as_deref() == Some("rust") {
            let raw_type_text = match raw_type {
                Some(Value::String(text)) if !text.trim().is_empty() => text.clone(),
                _ => {
                    diagnostics.push(diagnostic(
                        "vars-type",
                        &file_label,
                        format!("Rust variable '{name}' needs an explicit type"),
                    ));
                    continue;
                }
            };
            let canonical = match parse_rust_variable_type_with_types(&raw_type_text, registry) {
                Ok(canonical) => canonical,
                Err(exc) => {
                    diagnostics.push(diagnostic(
                        "vars-type",
                        &file_label,
                        format!(
                            "Rust variable '{name}' has invalid type {}: {exc}",
                            py_repr_string(&raw_type_text)
                        ),
                    ));
                    continue;
                }
            };
            let initial = if let Some(value) = raw_value {
                coerce_value_for_type_json_with_types(value, &canonical, registry)
            } else {
                default_value_for_type_with_types(&canonical, registry)
            };
            match initial {
                Ok(initial_value) => {
                    seen_ids.insert(var_id.clone());
                    variables.insert(
                        name.clone(),
                        GraphVariable {
                            id: var_id,
                            name,
                            r#type: canonical,
                            capacity: DEFAULT_QUEUE_CAPACITY,
                            kind: "value".to_string(),
                            on_full: DEFAULT_ON_FULL.to_string(),
                            language: Some("rust".to_string()),
                            declared_type: Some(raw_type_text.trim().to_string()),
                            initial_value: Some(initial_value),
                            element_type: None,
                            element_spec: None,
                        },
                    );
                }
                Err(exc) => diagnostics.push(diagnostic(
                    "vars-value",
                    &file_label,
                    format!("Rust variable '{name}' initializer value is invalid: {exc}"),
                )),
            }
            continue;
        }

        // Language-agnostic value variable.
        let raw_type_text = match raw_type {
            Some(Value::String(text)) if !text.trim().is_empty() => text.clone(),
            _ => {
                diagnostics.push(diagnostic(
                    "vars-type",
                    &file_label,
                    format!("variable '{name}' needs a type"),
                ));
                continue;
            }
        };
        let type_text = raw_type_text.trim();
        if let Ok(parsed_type) = TypeSpec::parse_in_context(type_text, schema, &registry_context) {
            if parsed_type.is_resource() || parsed_type.contains_resource() {
                let class = parsed_type.value_class(schema);
                diagnostics.push(diagnostic(
                    "ownership-variable",
                    &file_label,
                    format!(
                        "variable '{name}' has resource type '{}' (value class '{}'); queue variables must declare queue<T> explicitly with optional language",
                        type_text, class
                    ),
                ));
                continue;
            }
        }
        let spec = match parse_value_type_with_registry(type_text, registry) {
            Ok(spec) => spec,
            Err(exc) => {
                diagnostics.push(diagnostic(
                    "vars-type",
                    &file_label,
                    format!(
                        "variable '{name}' has unsupported type {}: {exc}",
                        py_repr_string(&raw_type_text)
                    ),
                ));
                continue;
            }
        };
        let canonical = format_type(&spec);
        let initial = if let Some(value) = raw_value {
            coerce_value_for_type_json_with_types(value, &canonical, registry)
        } else {
            default_value_for_type_with_types(&canonical, registry)
        };
        match initial {
            Ok(initial_value) => {
                seen_ids.insert(var_id.clone());
                variables.insert(
                    name.clone(),
                    GraphVariable {
                        id: var_id,
                        name,
                        r#type: canonical,
                        capacity: DEFAULT_QUEUE_CAPACITY,
                        kind: "value".to_string(),
                        on_full: DEFAULT_ON_FULL.to_string(),
                        language: None,
                        declared_type: None,
                        initial_value: Some(initial_value),
                        element_type: None,
                        element_spec: None,
                    },
                );
            }
            Err(exc) => diagnostics.push(diagnostic(
                "vars-value",
                &file_label,
                format!("variable '{name}' initializer value is invalid: {exc}"),
            )),
        }
    }
    (variables, diagnostics)
}
