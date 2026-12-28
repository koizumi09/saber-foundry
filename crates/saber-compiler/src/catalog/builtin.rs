//! Read-only built-in catalog of language-neutral floor primitives.
//!
//! The catalog is derived deterministically from
//! [`saber_schema::IntrinsicsIndex::shared`] in schema declaration order. It is
//! the IDE picker/listing source and the compiler's authoritative list of
//! canonical primitive contracts.
//!
//! # Deterministic JSON shape
//!
//! ```json
//! {
//!   "version": 1,
//!   "semanticsVersion": 1,
//!   "nodes": {
//!     "int.add": {
//!       "kind": "primitive",
//!       "intrinsic": "int.add",
//!       "exec": { "in": 0, "out": 0 },
//!       "inputs": [{ "name": "x", "type": "int" }, ...],
//!       "outputs": [{ "name": "sum", "type": "int" }],
//!       "typeParams": [],
//!       "typeConstraints": {},
//!       "partial": true,
//!       "effects": [],
//!       "abstract": false
//!     }
//!   }
//! }
//! ```
//!
//! `nodes` is an object whose insertion order matches `schema/intrinsics.json`.
//! Every entry always carries the full canonical contract, including
//! `typeParams`, `typeConstraints`, `partial`, and the empty `effects` list,
//! plus the stable default `abstract: false`.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use saber_schema::IntrinsicsIndex;
use serde_json::{Map, Value};

use super::CATALOG_SCHEMA_VERSION;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltinPrimitive {
    pub intrinsic: String,
    pub exec_inputs: usize,
    pub exec_outputs: usize,
    pub type_params: Vec<String>,
    pub type_constraints: BTreeMap<String, Vec<String>>,
    pub inputs: Vec<(String, String)>,
    pub outputs: Vec<(String, String)>,
    pub partial: bool,
    pub effects: Vec<String>,
}

impl BuiltinPrimitive {
    pub fn to_value(&self) -> Value {
        let mut entry = Map::new();
        entry.insert("kind".to_string(), Value::String("primitive".to_string()));
        entry.insert(
            "intrinsic".to_string(),
            Value::String(self.intrinsic.clone()),
        );
        let mut exec = Map::new();
        exec.insert("in".to_string(), Value::from(self.exec_inputs));
        exec.insert("out".to_string(), Value::from(self.exec_outputs));
        entry.insert("exec".to_string(), Value::Object(exec));
        entry.insert(
            "inputs".to_string(),
            Value::Array(
                self.inputs
                    .iter()
                    .map(|(name, type_name)| {
                        let mut pin = Map::new();
                        pin.insert("name".to_string(), Value::String(name.clone()));
                        pin.insert("type".to_string(), Value::String(type_name.clone()));
                        Value::Object(pin)
                    })
                    .collect(),
            ),
        );
        entry.insert(
            "outputs".to_string(),
            Value::Array(
                self.outputs
                    .iter()
                    .map(|(name, type_name)| {
                        let mut pin = Map::new();
                        pin.insert("name".to_string(), Value::String(name.clone()));
                        pin.insert("type".to_string(), Value::String(type_name.clone()));
                        Value::Object(pin)
                    })
                    .collect(),
            ),
        );
        entry.insert(
            "typeParams".to_string(),
            Value::Array(
                self.type_params
                    .iter()
                    .map(|param| Value::String(param.clone()))
                    .collect(),
            ),
        );
        entry.insert(
            "typeConstraints".to_string(),
            serde_json::to_value(&self.type_constraints)
                .unwrap_or_else(|_| Value::Object(Map::new())),
        );
        entry.insert("partial".to_string(), Value::Bool(self.partial));
        entry.insert(
            "effects".to_string(),
            Value::Array(
                self.effects
                    .iter()
                    .map(|effect| Value::String(effect.clone()))
                    .collect(),
            ),
        );
        entry.insert("abstract".to_string(), Value::Bool(false));
        Value::Object(entry)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltinCatalog {
    pub version: u32,
    pub semantics_version: u32,
    pub entries: Vec<BuiltinPrimitive>,
}

impl BuiltinCatalog {
    fn from_index(index: &IntrinsicsIndex) -> Self {
        let entries = index
            .all()
            .iter()
            .map(|spec| BuiltinPrimitive {
                intrinsic: spec.intrinsic.clone(),
                exec_inputs: spec.exec.inputs,
                exec_outputs: spec.exec.outputs,
                type_params: spec.type_params.clone(),
                type_constraints: spec.type_constraints.clone(),
                inputs: spec
                    .inputs
                    .iter()
                    .map(|pin| (pin.name.clone(), pin.type_name.clone()))
                    .collect(),
                outputs: spec
                    .outputs
                    .iter()
                    .map(|pin| (pin.name.clone(), pin.type_name.clone()))
                    .collect(),
                partial: spec.partial,
                effects: spec.effects.clone(),
            })
            .collect();
        Self {
            version: CATALOG_SCHEMA_VERSION,
            semantics_version: index.semantics_version(),
            entries,
        }
    }

    pub fn entry(&self, intrinsic: &str) -> Option<&BuiltinPrimitive> {
        self.entries
            .iter()
            .find(|entry| entry.intrinsic == intrinsic)
    }

    pub fn to_value(&self) -> Value {
        let mut nodes = Map::new();
        for entry in &self.entries {
            nodes.insert(entry.intrinsic.clone(), entry.to_value());
        }
        let mut root = Map::new();
        root.insert("version".to_string(), Value::from(self.version));
        root.insert(
            "semanticsVersion".to_string(),
            Value::from(self.semantics_version),
        );
        root.insert("nodes".to_string(), Value::Object(nodes));
        Value::Object(root)
    }
}

/// Return the cached built-in catalog in schema order.
pub fn builtin_catalog() -> &'static BuiltinCatalog {
    static SHARED: OnceLock<BuiltinCatalog> = OnceLock::new();
    SHARED.get_or_init(|| BuiltinCatalog::from_index(IntrinsicsIndex::shared()))
}

/// Deterministic JSON value for the built-in catalog.
pub fn builtin_catalog_value() -> Value {
    builtin_catalog().to_value()
}

/// Pretty deterministic JSON text for the built-in catalog.
pub fn builtin_catalog_json() -> String {
    serde_json::to_string_pretty(&builtin_catalog_value()).unwrap_or_else(|_| "{}".to_string())
}
