//! Shared Saber type-system metadata embedded from the `schema` submodule.
//!
//! The embedded JSON is the single source of truth for canonical primitive,
//! container, and resource names, defaults, and Rust mappings.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

const EMBEDDED_TYPE_SYSTEM: &str =
    include_str!("../../../schema/type-system.json");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaError {
    pub message: String,
}

impl SchemaError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SchemaError {}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TypeSystem {
    pub version: u32,
    pub defaults: TypeDefaults,
    pub canonical: CanonicalTypes,
    #[serde(rename = "rustTypes")]
    pub rust_types: Vec<RustType>,
    #[serde(rename = "rustAliases")]
    pub rust_aliases: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TypeDefaults {
    pub canonical: String,
    pub rust: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CanonicalTypes {
    pub primitives: Vec<CanonicalPrimitive>,
    pub resources: Vec<CanonicalResource>,
    pub containers: Vec<CanonicalContainer>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CanonicalPrimitive {
    pub name: String,
    #[serde(rename = "rustType")]
    pub rust_type: Option<String>,
    pub label: String,
    pub description: String,
    #[serde(default)]
    pub keywords: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CanonicalResource {
    pub name: String,
    #[serde(rename = "rustType")]
    pub rust_type: Option<String>,
    pub label: String,
    pub description: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(rename = "scriptPin", default)]
    pub script_pin: Option<bool>,
    #[serde(default)]
    pub variable: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CanonicalContainer {
    pub name: String,
    #[serde(rename = "rustType")]
    pub rust_type: Option<String>,
    pub label: String,
    pub description: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(rename = "scriptPin", default)]
    pub script_pin: Option<bool>,
    #[serde(default)]
    pub variable: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RustType {
    pub name: String,
    pub label: String,
    pub description: String,
    pub canonical: String,
    pub kind: String,
    #[serde(default)]
    pub keywords: Vec<String>,
}

/// Indexed view of the shared schema used throughout the compiler.
#[derive(Debug, Clone)]
pub struct TypeSystemIndex {
    pub system: TypeSystem,
    primitive_names: BTreeSet<String>,
    resource_names: BTreeSet<String>,
    container_names: BTreeSet<String>,
    variable_resource_names: BTreeSet<String>,
    primitive_rust_types: BTreeMap<String, String>,
    container_rust_types: BTreeMap<String, String>,
    rust_alias_to_canonical: BTreeMap<String, String>,
}

impl TypeSystem {
    /// Parse a type-system document from JSON text.
    pub fn from_json_str(text: &str) -> Result<Self, SchemaError> {
        serde_json::from_str(text).map_err(|err| SchemaError::new(format!("invalid type system schema: {err}")))
    }

    /// Return the embedded shared schema document.
    pub fn embedded_json() -> &'static str {
        EMBEDDED_TYPE_SYSTEM
    }

    /// Load the embedded shared schema.
    pub fn embedded() -> Result<Self, SchemaError> {
        Self::from_json_str(EMBEDDED_TYPE_SYSTEM)
    }

    /// Build an indexed view for fast name/mapping lookups.
    pub fn index(self) -> TypeSystemIndex {
        TypeSystemIndex::new(self)
    }
}

impl TypeSystemIndex {
    fn new(system: TypeSystem) -> Self {
        let primitive_names = system
            .canonical
            .primitives
            .iter()
            .map(|item| item.name.clone())
            .collect();
        let resource_names = system
            .canonical
            .resources
            .iter()
            .map(|item| item.name.clone())
            .collect();
        let container_names = system
            .canonical
            .containers
            .iter()
            .map(|item| item.name.clone())
            .collect();
        let variable_resource_names = system
            .canonical
            .resources
            .iter()
            .filter(|item| item.variable == Some(true))
            .map(|item| item.name.clone())
            .collect();
        let primitive_rust_types = system
            .canonical
            .primitives
            .iter()
            .filter_map(|item| {
                item.rust_type
                    .as_ref()
                    .map(|rust| (item.name.clone(), rust.clone()))
            })
            .collect();
        let container_rust_types = system
            .canonical
            .containers
            .iter()
            .filter_map(|item| {
                item.rust_type
                    .as_ref()
                    .map(|rust| (item.name.clone(), rust.clone()))
            })
            .collect();
        let rust_alias_to_canonical = system
            .rust_aliases
            .iter()
            .flat_map(|(canonical, aliases)| {
                aliases
                    .iter()
                    .map(move |alias| (alias.clone(), canonical.clone()))
            })
            .collect();
        Self {
            system,
            primitive_names,
            resource_names,
            container_names,
            variable_resource_names,
            primitive_rust_types,
            container_rust_types,
            rust_alias_to_canonical,
        }
    }

    /// Return the process-wide indexed schema. The embedded document is
    /// validated once and reused for all type queries.
    pub fn shared() -> &'static TypeSystemIndex {
        static SHARED: OnceLock<TypeSystemIndex> = OnceLock::new();
        SHARED.get_or_init(|| {
            TypeSystem::embedded()
                .expect("embedded _schema/type-system.json must be valid")
                .index()
        })
    }

    pub fn system(&self) -> &TypeSystem {
        &self.system
    }

    pub fn version(&self) -> u32 {
        self.system.version
    }

    pub fn default_canonical_type(&self) -> &str {
        &self.system.defaults.canonical
    }

    pub fn default_rust_type(&self) -> &str {
        &self.system.defaults.rust
    }

    pub fn primitives(&self) -> &[CanonicalPrimitive] {
        &self.system.canonical.primitives
    }

    pub fn resources(&self) -> &[CanonicalResource] {
        &self.system.canonical.resources
    }

    pub fn containers(&self) -> &[CanonicalContainer] {
        &self.system.canonical.containers
    }

    pub fn rust_types(&self) -> &[RustType] {
        &self.system.rust_types
    }

    pub fn is_primitive(&self, name: &str) -> bool {
        self.primitive_names.contains(name)
    }

    pub fn is_resource(&self, name: &str) -> bool {
        self.resource_names.contains(name)
    }

    pub fn is_container(&self, name: &str) -> bool {
        self.container_names.contains(name)
    }

    pub fn is_variable_resource(&self, name: &str) -> bool {
        self.variable_resource_names.contains(name)
    }

    pub fn is_variable_type(&self, name: &str) -> bool {
        self.is_primitive(name)
            || self.is_container(name)
            || self.is_variable_resource(name)
    }

    pub fn primitive_rust_type(&self, name: &str) -> Option<&str> {
        self.primitive_rust_types.get(name).map(String::as_str)
    }

    pub fn container_rust_type(&self, name: &str) -> Option<&str> {
        self.container_rust_types.get(name).map(String::as_str)
    }

    pub fn rust_aliases_for(&self, canonical: &str) -> Option<&[String]> {
        self.system
            .rust_aliases
            .get(canonical)
            .map(Vec::as_slice)
    }

    pub fn canonical_for_rust_alias(&self, alias: &str) -> Option<&str> {
        self.rust_alias_to_canonical.get(alias).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_schema_matches_expected_type_sets() {
        let index = TypeSystemIndex::shared();
        assert_eq!(index.version(), 1);
        assert_eq!(index.default_canonical_type(), "int");
        assert_eq!(index.default_rust_type(), "i32");

        let primitives: Vec<&str> = index.primitives().iter().map(|p| p.name.as_str()).collect();
        assert_eq!(primitives, ["bool", "int", "float", "string", "bytes", "any"]);
        let resources: Vec<&str> = index.resources().iter().map(|p| p.name.as_str()).collect();
        assert_eq!(resources, ["queue", "callable", "job"]);
        let containers: Vec<&str> = index.containers().iter().map(|p| p.name.as_str()).collect();
        assert_eq!(containers, ["list", "map"]);

        for name in ["bool", "int", "float", "string", "bytes", "any"] {
            assert!(index.is_primitive(name));
            assert!(index.is_variable_type(name));
            assert!(!index.is_resource(name));
        }
        for name in ["list", "map"] {
            assert!(index.is_container(name));
            assert!(index.is_variable_type(name));
        }
        assert!(index.is_resource("queue"));
        assert!(index.is_variable_resource("queue"));
        assert!(!index.is_variable_resource("callable"));
        assert!(!index.is_variable_resource("job"));
        assert!(!index.is_variable_type("callable"));
    }

    #[test]
    fn rust_mappings_come_from_schema() {
        let index = TypeSystemIndex::shared();
        assert_eq!(index.primitive_rust_type("int"), Some("i64"));
        assert_eq!(index.primitive_rust_type("any"), Some("SaberValue"));
        assert_eq!(index.container_rust_type("list"), Some("Vec"));
        assert_eq!(index.container_rust_type("map"), Some("HashMap"));
        assert_eq!(index.primitive_rust_type("queue"), None);

        for alias in ["i8", "i16", "i32", "i64", "i128", "isize", "u8", "u64", "int"] {
            assert_eq!(index.canonical_for_rust_alias(alias), Some("int"));
        }
        assert_eq!(index.canonical_for_rust_alias("f32"), Some("float"));
        assert_eq!(index.canonical_for_rust_alias("BTreeMap"), Some("map"));
        assert_eq!(index.canonical_for_rust_alias("SaberValue"), Some("any"));
        assert_eq!(index.canonical_for_rust_alias("missing"), None);
    }
}
