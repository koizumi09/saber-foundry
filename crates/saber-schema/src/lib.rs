//! Shared Saber type-system metadata embedded from the `schema` submodule.
//!
//! The embedded JSON is the single source of truth for canonical primitive,
//! container, and resource names, defaults, and Rust mappings.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

const EMBEDDED_TYPE_SYSTEM: &str = include_str!("../../../schema/type-system.json");
const EMBEDDED_INTRINSICS: &str = include_str!("../../../schema/intrinsics.json");

/// Version of the frozen canonical value/primitive semantics (Frozen Semantics
/// 1.2). Independent of the type-system document version, the `.saber` catalog
/// schema version, the worker protocol version, and the CLI report version.
pub const CANONICAL_SEMANTICS_VERSION: u32 = 1;

/// Supported `schema/intrinsics.json` document schema version.
pub const SUPPORTED_INTRINSICS_SCHEMA_VERSION: u32 = 1;

/// Oldest `schema/type-system.json` document version this compiler supports.
///
/// Version 2 retired `any` in favor of `Value` and introduced `preludeTypes`;
/// version 3 added `dynamicPinType`.
pub const MIN_SUPPORTED_TYPE_SYSTEM_VERSION: u32 = 2;

/// Newest `schema/type-system.json` document version this compiler supports.
pub const MAX_SUPPORTED_TYPE_SYSTEM_VERSION: u32 = 3;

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
    #[serde(rename = "preludeTypes", default)]
    pub prelude_types: Vec<String>,
    #[serde(rename = "dynamicType", default = "default_dynamic_type")]
    pub dynamic_type: String,
    #[serde(rename = "dynamicPinType", default = "default_dynamic_pin_type")]
    pub dynamic_pin_type: String,
    pub canonical: CanonicalTypes,
    #[serde(rename = "rustTypes")]
    pub rust_types: Vec<RustType>,
    #[serde(rename = "rustAliases")]
    pub rust_aliases: BTreeMap<String, Vec<String>>,
}

fn default_dynamic_type() -> String {
    "Value".to_string()
}

fn default_dynamic_pin_type() -> String {
    "dynamic".to_string()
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
    #[serde(rename = "valueClass", default)]
    pub value_class: Option<String>,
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
    #[serde(rename = "valueClass", default)]
    pub value_class: Option<String>,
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
    #[serde(rename = "valueClass", default)]
    pub value_class: Option<String>,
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

/// A pin on a built-in intrinsic contract (from `schema/intrinsics.json`).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct IntrinsicPin {
    pub name: String,
    #[serde(rename = "type")]
    pub type_name: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct IntrinsicExec {
    #[serde(rename = "in")]
    pub inputs: usize,
    #[serde(rename = "out")]
    pub outputs: usize,
}

/// Canonical contract of a language-neutral floor primitive.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct IntrinsicSpec {
    pub intrinsic: String,
    pub exec: IntrinsicExec,
    #[serde(rename = "typeParams", default)]
    pub type_params: Vec<String>,
    #[serde(rename = "typeConstraints", default)]
    pub type_constraints: BTreeMap<String, Vec<String>>,
    pub inputs: Vec<IntrinsicPin>,
    pub outputs: Vec<IntrinsicPin>,
    /// True when the operation has structured failures on some inputs.
    #[serde(default)]
    pub partial: bool,
    #[serde(default)]
    pub effects: Vec<String>,
}

impl IntrinsicSpec {
    pub fn is_pure(&self) -> bool {
        self.exec.inputs == 0 && self.exec.outputs == 0
    }

    pub fn allowed_types_for_param(&self, param: &str) -> Option<&[String]> {
        self.type_constraints.get(param).map(Vec::as_slice)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct IntrinsicsDocument {
    #[serde(rename = "schemaVersion")]
    pub schema_version: u32,
    #[serde(rename = "semanticsVersion")]
    pub semantics_version: u32,
    pub intrinsics: Vec<IntrinsicSpec>,
}

/// Indexed view of the built-in intrinsic catalog embedded from
/// `schema/intrinsics.json`. This is the single source of truth shared by the
/// compiler's built-in catalog/validation and the runtime's provider registry.
#[derive(Debug, Clone)]
pub struct IntrinsicsIndex {
    pub document: IntrinsicsDocument,
    by_id: BTreeMap<String, usize>,
}

impl IntrinsicsIndex {
    pub fn from_json_str(text: &str) -> Result<Self, SchemaError> {
        let document: IntrinsicsDocument = serde_json::from_str(text)
            .map_err(|err| SchemaError::new(format!("invalid intrinsics schema: {err}")))?;
        if document.schema_version != SUPPORTED_INTRINSICS_SCHEMA_VERSION {
            return Err(SchemaError::new(format!(
                "unsupported intrinsics schemaVersion {} (supported: {})",
                document.schema_version, SUPPORTED_INTRINSICS_SCHEMA_VERSION
            )));
        }
        if document.semantics_version != CANONICAL_SEMANTICS_VERSION {
            return Err(SchemaError::new(format!(
                "unsupported intrinsics semanticsVersion {} (supported: {})",
                document.semantics_version, CANONICAL_SEMANTICS_VERSION
            )));
        }
        let mut by_id = BTreeMap::new();
        for (index, spec) in document.intrinsics.iter().enumerate() {
            if by_id.insert(spec.intrinsic.clone(), index).is_some() {
                return Err(SchemaError::new(format!(
                    "duplicate intrinsic '{}' in schema",
                    spec.intrinsic
                )));
            }
        }
        Ok(Self { document, by_id })
    }

    pub fn embedded() -> Result<Self, SchemaError> {
        Self::from_json_str(EMBEDDED_INTRINSICS)
    }

    pub fn shared() -> &'static IntrinsicsIndex {
        static SHARED: OnceLock<IntrinsicsIndex> = OnceLock::new();
        SHARED.get_or_init(|| {
            IntrinsicsIndex::embedded().expect("embedded schema/intrinsics.json must be valid")
        })
    }

    pub fn all(&self) -> &[IntrinsicSpec] {
        &self.document.intrinsics
    }

    pub fn get(&self, id: &str) -> Option<&IntrinsicSpec> {
        self.by_id
            .get(id)
            .map(|index| &self.document.intrinsics[*index])
    }

    pub fn contains(&self, id: &str) -> bool {
        self.by_id.contains_key(id)
    }

    pub fn schema_version(&self) -> u32 {
        self.document.schema_version
    }

    pub fn semantics_version(&self) -> u32 {
        self.document.semantics_version
    }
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
    value_classes: BTreeMap<String, String>,
}

impl TypeSystem {
    /// Parse a type-system document from JSON text.
    pub fn from_json_str(text: &str) -> Result<Self, SchemaError> {
        let system: TypeSystem = serde_json::from_str(text)
            .map_err(|err| SchemaError::new(format!("invalid type system schema: {err}")))?;
        if !(MIN_SUPPORTED_TYPE_SYSTEM_VERSION..=MAX_SUPPORTED_TYPE_SYSTEM_VERSION)
            .contains(&system.version)
        {
            return Err(SchemaError::new(format!(
                "unsupported type system version {} (supported: {}..={})",
                system.version,
                MIN_SUPPORTED_TYPE_SYSTEM_VERSION,
                MAX_SUPPORTED_TYPE_SYSTEM_VERSION
            )));
        }
        Ok(system)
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
        let mut value_classes = BTreeMap::new();
        for item in &system.canonical.primitives {
            if let Some(class) = &item.value_class {
                value_classes.insert(item.name.clone(), class.clone());
            }
        }
        for item in &system.canonical.containers {
            if let Some(class) = &item.value_class {
                value_classes.insert(item.name.clone(), class.clone());
            }
        }
        for item in &system.canonical.resources {
            if let Some(class) = &item.value_class {
                value_classes.insert(item.name.clone(), class.clone());
            }
        }
        Self {
            system,
            primitive_names,
            resource_names,
            container_names,
            variable_resource_names,
            primitive_rust_types,
            container_rust_types,
            rust_alias_to_canonical,
            value_classes,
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

    pub fn prelude_types(&self) -> &[String] {
        &self.system.prelude_types
    }

    pub fn is_prelude_type(&self, name: &str) -> bool {
        self.system.prelude_types.iter().any(|item| item == name)
    }

    pub fn dynamic_type(&self) -> &str {
        &self.system.dynamic_type
    }

    /// Type string for runtime-typed Python script pins (`dynamic`), distinct
    /// from the dynamic canonical value type `dynamic_type` (`Value`).
    pub fn dynamic_pin_type(&self) -> &str {
        &self.system.dynamic_pin_type
    }

    /// Frozen value class (`copy`, `immutable`, `shared`, `affine`, `linear`)
    /// declared for a canonical type or resource in the shared schema.
    pub fn value_class(&self, name: &str) -> Option<&str> {
        self.value_classes.get(name).map(String::as_str)
    }

    pub fn is_variable_resource(&self, name: &str) -> bool {
        self.variable_resource_names.contains(name)
    }

    pub fn is_variable_type(&self, name: &str) -> bool {
        self.is_primitive(name) || self.is_container(name) || self.is_variable_resource(name)
    }

    pub fn primitive_rust_type(&self, name: &str) -> Option<&str> {
        self.primitive_rust_types.get(name).map(String::as_str)
    }

    pub fn container_rust_type(&self, name: &str) -> Option<&str> {
        self.container_rust_types.get(name).map(String::as_str)
    }

    pub fn rust_aliases_for(&self, canonical: &str) -> Option<&[String]> {
        self.system.rust_aliases.get(canonical).map(Vec::as_slice)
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
        assert_eq!(index.version(), 3);
        assert_eq!(index.default_canonical_type(), "int");
        assert_eq!(index.default_rust_type(), "i32");

        let primitives: Vec<&str> = index.primitives().iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            primitives,
            ["bool", "int", "float", "string", "bytes", "Value"]
        );
        let resources: Vec<&str> = index.resources().iter().map(|p| p.name.as_str()).collect();
        assert_eq!(resources, ["queue"]);
        let containers: Vec<&str> = index.containers().iter().map(|p| p.name.as_str()).collect();
        assert_eq!(containers, ["list", "map"]);

        for name in ["bool", "int", "float", "string", "bytes", "Value"] {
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
        assert!(!index.is_resource("callable"));
        assert!(!index.is_resource("job"));
        assert!(!index.is_variable_type("callable"));
    }

    #[test]
    fn rust_mappings_come_from_schema() {
        let index = TypeSystemIndex::shared();
        assert_eq!(index.primitive_rust_type("int"), Some("i64"));
        assert_eq!(index.primitive_rust_type("Value"), Some("SaberValue"));
        assert_eq!(index.container_rust_type("list"), Some("Vec"));
        assert_eq!(index.container_rust_type("map"), Some("HashMap"));
        assert_eq!(index.primitive_rust_type("queue"), None);

        for alias in [
            "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u64", "int",
        ] {
            assert_eq!(index.canonical_for_rust_alias(alias), Some("int"));
        }
        assert_eq!(index.canonical_for_rust_alias("f32"), Some("float"));
        assert_eq!(index.canonical_for_rust_alias("BTreeMap"), Some("map"));
        assert_eq!(index.canonical_for_rust_alias("SaberValue"), Some("Value"));
        assert_eq!(index.canonical_for_rust_alias("any"), None);
        assert_eq!(index.canonical_for_rust_alias("missing"), None);
    }

    #[test]
    fn value_classes_and_prelude_come_from_schema() {
        let index = TypeSystemIndex::shared();
        assert_eq!(index.dynamic_type(), "Value");
        assert_eq!(index.dynamic_pin_type(), "dynamic");
        assert_eq!(index.prelude_types(), ["Value", "Result", "Error"]);
        assert!(index.is_prelude_type("Value"));
        assert!(!index.is_prelude_type("Option"));
        assert_eq!(index.value_class("bool"), Some("copy"));
        assert_eq!(index.value_class("int"), Some("copy"));
        assert_eq!(index.value_class("float"), Some("copy"));
        assert_eq!(index.value_class("string"), Some("immutable"));
        assert_eq!(index.value_class("bytes"), Some("immutable"));
        assert_eq!(index.value_class("list"), Some("immutable"));
        assert_eq!(index.value_class("map"), Some("immutable"));
        assert_eq!(index.value_class("Value"), Some("immutable"));
        assert_eq!(index.value_class("queue"), Some("shared"));
        assert_eq!(index.value_class("job"), None);
        assert_eq!(index.value_class("callable"), None);
        assert_eq!(index.value_class("missing"), None);
    }

    #[test]
    fn embedded_intrinsics_cover_frozen_floor() {
        let intrinsics = IntrinsicsIndex::shared();
        assert_eq!(intrinsics.semantics_version(), CANONICAL_SEMANTICS_VERSION);
        assert_eq!(intrinsics.all().len(), 40);
        for id in [
            "bool.not",
            "int.add",
            "int.div",
            "int.to_float",
            "float.to_int",
            "string.from_codepoint",
            "string.to_bytes",
            "bytes.push",
            "list.push",
            "map.keys",
            "value.of",
            "value.tag",
            "value.as",
            "equal",
            "less",
        ] {
            let spec = intrinsics.get(id).unwrap_or_else(|| panic!("missing {id}"));
            assert!(spec.is_pure(), "{id} must be pure");
            assert!(spec.exec.inputs == 0 && spec.exec.outputs == 0);
        }
        assert!(intrinsics.get("int.add").unwrap().partial);
        assert!(!intrinsics.get("int.to_float").unwrap().partial);
        assert_eq!(intrinsics.get("int.add").unwrap().inputs[0].name, "x");
        assert_eq!(intrinsics.get("int.add").unwrap().outputs[0].name, "sum");
        assert_eq!(intrinsics.get("list.get").unwrap().type_params, ["T"]);
        assert_eq!(
            intrinsics.get("less").unwrap().allowed_types_for_param("T"),
            Some(
                [
                    "int".to_string(),
                    "float".to_string(),
                    "string".to_string(),
                    "bytes".to_string()
                ]
                .as_slice()
            )
        );
        for missing in ["list.concat", "string.at", "bytes.from_list"] {
            assert!(
                !intrinsics.contains(missing),
                "{missing} must not be a floor op"
            );
        }
    }

    #[test]
    fn loaders_reject_unsupported_schema_and_semantics_versions() {
        let mut intrinsics_doc: serde_json::Value =
            serde_json::from_str(EMBEDDED_INTRINSICS).unwrap();
        intrinsics_doc["schemaVersion"] =
            serde_json::json!(SUPPORTED_INTRINSICS_SCHEMA_VERSION + 1);
        let err = IntrinsicsIndex::from_json_str(&intrinsics_doc.to_string()).unwrap_err();
        assert!(err.message.contains("schemaVersion"), "{}", err.message);
        intrinsics_doc["schemaVersion"] = serde_json::json!(SUPPORTED_INTRINSICS_SCHEMA_VERSION);
        intrinsics_doc["semanticsVersion"] = serde_json::json!(CANONICAL_SEMANTICS_VERSION + 1);
        let err = IntrinsicsIndex::from_json_str(&intrinsics_doc.to_string()).unwrap_err();
        assert!(err.message.contains("semanticsVersion"), "{}", err.message);
        intrinsics_doc["semanticsVersion"] = serde_json::json!(CANONICAL_SEMANTICS_VERSION);
        let loaded = IntrinsicsIndex::from_json_str(&intrinsics_doc.to_string()).unwrap();
        assert_eq!(loaded.schema_version(), SUPPORTED_INTRINSICS_SCHEMA_VERSION);
        assert_eq!(loaded.semantics_version(), CANONICAL_SEMANTICS_VERSION);
        assert_eq!(IntrinsicsIndex::embedded().unwrap().all().len(), 40);

        let mut type_system_doc: serde_json::Value =
            serde_json::from_str(EMBEDDED_TYPE_SYSTEM).unwrap();
        for unsupported in [
            0,
            MIN_SUPPORTED_TYPE_SYSTEM_VERSION - 1,
            MAX_SUPPORTED_TYPE_SYSTEM_VERSION + 1,
            99,
        ] {
            type_system_doc["version"] = serde_json::json!(unsupported);
            let err = TypeSystem::from_json_str(&type_system_doc.to_string()).unwrap_err();
            assert!(
                err.message.contains("type system version"),
                "{unsupported}: {}",
                err.message
            );
        }
        for supported in MIN_SUPPORTED_TYPE_SYSTEM_VERSION..=MAX_SUPPORTED_TYPE_SYSTEM_VERSION {
            type_system_doc["version"] = serde_json::json!(supported);
            let loaded = TypeSystem::from_json_str(&type_system_doc.to_string()).unwrap();
            assert_eq!(loaded.version, supported);
        }
        assert_eq!(
            TypeSystem::embedded().unwrap().version,
            MAX_SUPPORTED_TYPE_SYSTEM_VERSION
        );
    }
}
