//! Catalog JSON parsing, node entry validation, and script-pin contract checks.
//!
//! This module is split by responsibility:
//! - `types`: top-level nominal `types` declarations (`record`/`enum`/`alias`).
//! - `metadata`: node-level generic parameters, effects, and type-constraint
//!   metadata.
//! - `pins`: pin/default/mock/error-pin parsing plus script and Rust pin rules.
//! - `primitive`: primitive-node intrinsic contract validation.
//! - `node`: node entry parsing (`parse_node_entry`) and script/graph/primitive
//!   assembly, including helper-file and script-function checks.
//!
//! This root module owns shared validation helpers (`require_*`), identifier
//! predicates, duplicate-key detection, and the document entry points
//! (`parse_catalog_document_value`, `read_catalog_document`).

use super::*;
use serde::Deserialize;

mod metadata;
mod node;
mod pins;
mod primitive;
mod types;

pub(super) use node::parse_node_entry;
use types::parse_top_level_types;

const TOP_LEVEL_FIELDS: &[&str] = &["version", "nodes", "types", "extensions"];
const COMMON_NODE_METADATA_FIELDS: &[&str] = &[
    "displayName",
    "typeParams",
    "effects",
    "execIn",
    "execOut",
    "typeConstraints",
];
const PRIMITIVE_REQUIRED_FIELDS: &[&str] = &["kind", "intrinsic", "exec", "inputs", "outputs"];
const PRIMITIVE_ALLOWED_FIELDS: &[&str] = &[
    "kind",
    "intrinsic",
    "exec",
    "inputs",
    "outputs",
    "error",
    "comment",
    "displayName",
    "typeParams",
    "effects",
    "execIn",
    "execOut",
    "typeConstraints",
];
const PRIMITIVE_FORBIDDEN_FIELDS: &[&str] =
    &["language", "languageVersion", "script", "files", "abstract"];

fn require_object<'a>(
    value: &'a Value,
    path: &Path,
    context: &str,
) -> Result<&'a serde_json::Map<String, Value>, CatalogError> {
    value
        .as_object()
        .ok_or_else(|| error(path, format!("{context} must be an object")))
}

fn require_keys(
    value: &serde_json::Map<String, Value>,
    required: &[&str],
    allowed: &[&str],
    path: &Path,
    context: &str,
) -> Result<(), CatalogError> {
    let keys: BTreeSet<&str> = value.keys().map(String::as_str).collect();
    let required_set: BTreeSet<&str> = required.iter().copied().collect();
    let allowed_set: BTreeSet<&str> = allowed.iter().copied().collect();
    let missing: Vec<&str> = required_set.difference(&keys).copied().collect();
    if !missing.is_empty() {
        return Err(error(
            path,
            format!(
                "{context} is missing required field(s): {}",
                missing.join(", ")
            ),
        ));
    }
    let unknown: Vec<&str> = keys.difference(&allowed_set).copied().collect();
    if !unknown.is_empty() {
        return Err(error(
            path,
            format!("{context} has unknown field(s): {}", unknown.join(", ")),
        ));
    }
    Ok(())
}

fn require_string(value: &Value, path: &Path, context: &str) -> Result<String, CatalogError> {
    match value {
        Value::String(text) if !text.trim().is_empty() => Ok(text.clone()),
        _ => Err(error(path, format!("{context} must be a non-empty string"))),
    }
}

fn require_count(value: &Value, path: &Path, context: &str) -> Result<usize, CatalogError> {
    let number = match value {
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                if value >= 0 {
                    Some(value as u64)
                } else {
                    None
                }
            } else {
                number.as_u64()
            }
        }
        _ => None,
    };
    match number.and_then(|value| usize::try_from(value).ok()) {
        Some(value) => Ok(value),
        None => Err(error(
            path,
            format!("{context} must be a non-negative integer"),
        )),
    }
}

fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn is_pascal_type_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_uppercase() {
        return false;
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn is_reserved_type_name(name: &str) -> bool {
    let schema = TypeSystemIndex::shared();
    name == "any"
        || name == schema.dynamic_pin_type()
        || schema.is_primitive(name)
        || schema.is_resource(name)
        || schema.is_container(name)
        || schema.is_prelude_type(name)
}

fn is_intrinsic_identifier(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    text.split('.').all(|segment| {
        let mut chars = segment.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        if !first.is_ascii_lowercase() {
            return false;
        }
        chars.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
    })
}

fn set_type_params_field(
    value: &Value,
    path: &Path,
    context: &str,
) -> Result<Vec<String>, CatalogError> {
    let Some(items) = value.as_array() else {
        return Err(error(path, format!("{context} must be an array")));
    };
    let mut params = Vec::with_capacity(items.len());
    let mut seen: HashSet<String> = HashSet::new();
    for (index, item) in items.iter().enumerate() {
        let Some(text) = item.as_str() else {
            return Err(error(
                path,
                format!("{context}[{index}] must be a non-empty string"),
            ));
        };
        if text.trim().is_empty() || !is_identifier(text) {
            return Err(error(
                path,
                format!("{context}[{index}]: type parameter '{text}' is not a valid identifier"),
            ));
        }
        if is_reserved_type_name(text) {
            return Err(error(
                path,
                format!(
                    "{context}[{index}]: type parameter '{text}' cannot shadow a canonical/prelude type"
                ),
            ));
        }
        if !seen.insert(text.to_string()) {
            return Err(error(
                path,
                format!("{context} repeats type parameter '{text}'"),
            ));
        }
        params.push(text.to_string());
    }
    Ok(params)
}

#[derive(Debug, Clone)]
pub(super) struct ParsedCatalogDocument {
    pub nodes: serde_json::Map<String, Value>,
    pub types: NominalRegistry,
    pub type_declarations: Vec<TypeDeclarationSummary>,
}

struct DuplicateKeyCheck;

impl<'de> serde::Deserialize<'de> for DuplicateKeyCheck {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct CheckVisitor;

        impl<'de> serde::de::Visitor<'de> for CheckVisitor {
            type Value = DuplicateKeyCheck;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("any JSON value")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut seen: BTreeSet<String> = BTreeSet::new();
                while let Some(key) = map.next_key::<String>()? {
                    if !seen.insert(key.clone()) {
                        return Err(serde::de::Error::custom(format!("duplicate key '{key}'")));
                    }
                    let _ = map.next_value::<DuplicateKeyCheck>()?;
                }
                Ok(DuplicateKeyCheck)
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::SeqAccess<'de>,
            {
                while seq.next_element::<DuplicateKeyCheck>()?.is_some() {}
                Ok(DuplicateKeyCheck)
            }

            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(DuplicateKeyCheck)
            }
            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(DuplicateKeyCheck)
            }
            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(DuplicateKeyCheck)
            }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(DuplicateKeyCheck)
            }
            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                Ok(DuplicateKeyCheck)
            }
            fn visit_string<E>(self, _: String) -> Result<Self::Value, E> {
                Ok(DuplicateKeyCheck)
            }
            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(DuplicateKeyCheck)
            }
            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(DuplicateKeyCheck)
            }
            fn visit_some<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                DuplicateKeyCheck::deserialize(deserializer)
            }
        }

        deserializer.deserialize_any(CheckVisitor)
    }
}

pub(super) fn parse_catalog_document_value(
    path: &Path,
    data: &Value,
) -> Result<ParsedCatalogDocument, CatalogError> {
    let top = require_object(data, path, "catalog")?;
    if top.contains_key("interfaces") {
        return Err(error(
            path,
            "catalog field 'interfaces' is reserved: formal interfaces are a reserved extension and are not accepted in .saber schema v1",
        ));
    }
    let unknown: Vec<&str> = top
        .keys()
        .map(String::as_str)
        .filter(|key| !TOP_LEVEL_FIELDS.contains(key))
        .collect();
    if !unknown.is_empty() {
        return Err(error(
            path,
            format!("catalog has unknown field(s): {}", unknown.join(", ")),
        ));
    }
    if let Some(raw_version) = top.get("version") {
        if raw_version.as_u64() != Some(CATALOG_SCHEMA_VERSION as u64) {
            let rendered =
                serde_json::to_string(raw_version).unwrap_or_else(|_| raw_version.to_string());
            return Err(error(
                path,
                format!(
                    "catalog-version: unsupported .saber catalog schema version {} (expected {})",
                    rendered, CATALOG_SCHEMA_VERSION
                ),
            ));
        }
    }
    if let Some(extensions) = top.get("extensions") {
        if !extensions.is_object() {
            return Err(error(path, "catalog.extensions must be an object"));
        }
    }
    let Some(raw_nodes) = top.get("nodes") else {
        return Err(error(path, "catalog is missing required field(s): nodes"));
    };
    let Some(nodes_obj) = raw_nodes.as_object() else {
        return Err(error(path, "nodes must be an object"));
    };
    let (types, type_declarations) = parse_top_level_types(top.get("types"), path)?;
    Ok(ParsedCatalogDocument {
        nodes: nodes_obj.clone(),
        types,
        type_declarations,
    })
}

pub(crate) fn parse_json_value_strict(path: &Path, raw: &str) -> Result<Value, CatalogError> {
    let data: Value = serde_json::from_str(raw).map_err(|exc| {
        error(
            path,
            format!(
                "invalid JSON at line {}, column {}: {}",
                exc.line(),
                exc.column(),
                exc
            ),
        )
    })?;
    if let Err(exc) = serde_json::from_str::<DuplicateKeyCheck>(raw) {
        return Err(error(path, format!("invalid JSON: {exc}")));
    }
    Ok(data)
}

pub(super) fn read_catalog_document(path: &Path) -> Result<ParsedCatalogDocument, CatalogError> {
    let raw = fs::read_to_string(path)
        .map_err(|exc| error(path, format!("cannot read catalog: {exc}")))?;
    let data = parse_json_value_strict(path, &raw)?;
    parse_catalog_document_value(path, &data)
}
