//! Nominal type declarations, registry, validation/coercion, and checked casts.
//!
//! Frozen Semantics 1.4 wire mapping (language-neutral, structural):
//!
//! - record -> map keyed by exactly the declared field names; missing or extra
//!   fields are invalid;
//! - enum -> tagged map `{"tag": "<Variant>", "fields": { ... }}`; unit
//!   variants omit `fields` or use an empty object;
//! - alias -> transparent, erased to its target;
//! - recursion is resolved by name and terminates on finite value structure;
//! - checked casts (`value.as<T>`) never silently coerce and always fail with
//!   `invocation` / `value.cast` and expected/actual details.

use std::collections::{BTreeMap, BTreeSet};

use saber_schema::TypeSystemIndex;

use crate::canonical::{coerce_canonical_value, CanonicalValue};
use crate::error::{SemanticCategory, SemanticError};
use crate::types::{format_type, TypeContext, TypeSpec, ValueClass};

/// Maximum nesting depth for nominal validation/checked casts.
///
/// Unified with the canonical/protobuf/Python/Rust-worker limit.
pub const MAX_VALIDATION_DEPTH: usize = crate::proto::MAX_NESTING_DEPTH;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NominalType {
    Record {
        fields: Vec<(String, TypeSpec)>,
    },
    Enum {
        variants: Vec<(String, Vec<(String, TypeSpec)>)>,
    },
    Alias(TypeSpec),
}

impl NominalType {
    pub fn record(fields: impl IntoIterator<Item = (impl Into<String>, TypeSpec)>) -> Self {
        Self::Record {
            fields: fields
                .into_iter()
                .map(|(name, spec)| (name.into(), spec))
                .collect(),
        }
    }

    pub fn enum_variants(
        variants: impl IntoIterator<Item = (impl Into<String>, Vec<(String, TypeSpec)>)>,
    ) -> Self {
        Self::Enum {
            variants: variants
                .into_iter()
                .map(|(name, fields)| (name.into(), fields))
                .collect(),
        }
    }

    pub fn alias(target: TypeSpec) -> Self {
        Self::Alias(target)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NominalEntry {
    pub type_params: Vec<String>,
    pub decl: NominalType,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NominalRegistry {
    entries: BTreeMap<String, NominalEntry>,
}

impl NominalRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn declare(
        &mut self,
        name: impl Into<String>,
        type_params: Vec<String>,
        decl: NominalType,
    ) -> Result<(), SemanticError> {
        let name = name.into();
        if name.trim().is_empty()
            || !name.chars().all(|ch| ch.is_alphanumeric() || ch == '_')
            || name
                .chars()
                .next()
                .map(|ch| ch.is_ascii_digit())
                .unwrap_or(true)
        {
            return Err(SemanticError::new(
                SemanticCategory::Compile,
                "nominal.invalid",
                format!("invalid nominal type name '{name}'"),
            ));
        }
        if is_reserved_type_name(&name) {
            return Err(SemanticError::new(
                SemanticCategory::Compile,
                "nominal.prelude",
                format!("prelude/reserved type '{name}' cannot be redefined"),
            ));
        }
        if self.entries.contains_key(&name) {
            return Err(SemanticError::new(
                SemanticCategory::Compile,
                "nominal.duplicate",
                format!("nominal type '{name}' is already declared"),
            ));
        }
        let mut seen_params = BTreeSet::new();
        for param in &type_params {
            if !is_valid_identifier(param) {
                return Err(SemanticError::new(
                    SemanticCategory::Compile,
                    "nominal.invalid",
                    format!("nominal type '{name}' has invalid type parameter name '{param}'"),
                ));
            }
            if is_reserved_type_name(param) {
                return Err(SemanticError::new(
                    SemanticCategory::Compile,
                    "nominal.prelude",
                    format!(
                        "nominal type '{name}' type parameter '{param}' cannot shadow a prelude/reserved type"
                    ),
                ));
            }
            if !seen_params.insert(param.clone()) {
                return Err(SemanticError::new(
                    SemanticCategory::Compile,
                    "nominal.invalid",
                    format!("nominal type '{name}' repeats type parameter '{param}'"),
                ));
            }
        }
        match &decl {
            NominalType::Record { fields } => {
                validate_field_declarations(&name, fields)?;
            }
            NominalType::Enum { variants } => {
                let mut seen_variants = BTreeSet::new();
                for (variant, fields) in variants {
                    if !seen_variants.insert(variant.clone()) {
                        return Err(SemanticError::new(
                            SemanticCategory::Compile,
                            "nominal.invalid",
                            format!("enum '{name}' repeats variant '{variant}'"),
                        ));
                    }
                    validate_field_declarations(&format!("{name}.{variant}"), fields)?;
                }
            }
            NominalType::Alias(target) => {
                if target.contains_resource() {
                    return Err(SemanticError::new(
                        SemanticCategory::Compile,
                        "nominal.invalid",
                        format!("alias '{name}' cannot target a resource type"),
                    ));
                }
                if target.contains_dynamic() {
                    return Err(SemanticError::new(
                        SemanticCategory::Compile,
                        "nominal.invalid",
                        format!("alias '{name}' cannot target the dynamic pin type"),
                    ));
                }
            }
        }
        self.entries
            .insert(name, NominalEntry { type_params, decl });
        Ok(())
    }

    pub fn declare_simple(
        &mut self,
        name: impl Into<String>,
        decl: NominalType,
    ) -> Result<(), SemanticError> {
        self.declare(name, Vec::new(), decl)
    }

    pub fn declare_record(
        &mut self,
        name: impl Into<String>,
        type_params: Vec<String>,
        fields: impl IntoIterator<Item = (impl Into<String>, TypeSpec)>,
    ) -> Result<(), SemanticError> {
        self.declare(name, type_params, NominalType::record(fields))
    }

    pub fn declare_enum(
        &mut self,
        name: impl Into<String>,
        type_params: Vec<String>,
        variants: impl IntoIterator<Item = (impl Into<String>, Vec<(String, TypeSpec)>)>,
    ) -> Result<(), SemanticError> {
        self.declare(name, type_params, NominalType::enum_variants(variants))
    }

    pub fn declare_alias(
        &mut self,
        name: impl Into<String>,
        type_params: Vec<String>,
        target: TypeSpec,
    ) -> Result<(), SemanticError> {
        self.declare(name, type_params, NominalType::Alias(target))
    }

    pub fn get(&self, name: &str) -> Option<&NominalEntry> {
        self.entries.get(name)
    }

    pub fn type_params(&self, name: &str) -> Option<&[String]> {
        self.entries
            .get(name)
            .map(|entry| entry.type_params.as_slice())
    }

    pub fn contains(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    /// Build a parser context carrying all registered nominal arities.
    pub fn type_context(&self) -> TypeContext {
        let mut context = TypeContext::new();
        for (name, entry) in &self.entries {
            context.declare_nominal(name, entry.type_params.len());
        }
        context
    }

    pub fn type_context_with_params<I, S>(&self, params: I) -> TypeContext
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut context = self.type_context();
        for param in params {
            context.declare_type_param(param);
        }
        context
    }

    /// Value class derived through aliases using the shared schema.
    pub fn value_class(&self, spec: &TypeSpec, schema: &TypeSystemIndex) -> ValueClass {
        let mut stack = Vec::new();
        self.value_class_inner(spec, schema, &mut stack)
    }

    fn value_class_inner(
        &self,
        spec: &TypeSpec,
        schema: &TypeSystemIndex,
        stack: &mut Vec<String>,
    ) -> ValueClass {
        match spec {
            TypeSpec::Nominal { name, args } => {
                if name == "Value" && args.is_empty() {
                    return TypeSpec::Value.value_class(schema);
                }
                if name == "Result" || name == "Error" {
                    return ValueClass::Immutable;
                }
                match self.entries.get(name) {
                    Some(entry) => match &entry.decl {
                        NominalType::Alias(target) => {
                            if stack.iter().any(|seen| seen == name) {
                                return ValueClass::Immutable;
                            }
                            stack.push(name.clone());
                            let bindings: BTreeMap<String, TypeSpec> = entry
                                .type_params
                                .iter()
                                .cloned()
                                .zip(args.iter().cloned())
                                .collect();
                            let resolved = target.substitute(&bindings);
                            let class = self.value_class_inner(&resolved, schema, stack);
                            stack.pop();
                            class
                        }
                        NominalType::Record { .. } | NominalType::Enum { .. } => {
                            ValueClass::Immutable
                        }
                    },
                    // Type parameter or unresolved nominal reference.
                    None => ValueClass::Immutable,
                }
            }
            other => other.value_class(schema),
        }
    }

    /// Validate and coerce a canonical value against `spec` at a logical
    /// canonical boundary (`int` may widen to `float` where `float` is
    /// expected; `bool` never acts as numeric).
    pub fn coerce_value(
        &self,
        value: &CanonicalValue,
        spec: &TypeSpec,
        path: &str,
    ) -> Result<CanonicalValue, SemanticError> {
        let mut alias_stack = Vec::new();
        self.coerce_spec(value, spec, path, 0, false, &mut alias_stack)
    }

    /// Validate a value at the logical boundary, returning `()`.
    pub fn validate_value(
        &self,
        value: &CanonicalValue,
        spec: &TypeSpec,
        path: &str,
    ) -> Result<(), SemanticError> {
        self.coerce_value(value, spec, path).map(|_| ())
    }

    /// Checked cast (`value.as<T>`): exact structural validation without any
    /// silent coercion. Failures use category `invocation`, code `value.cast`,
    /// and `expected`/`actual` details.
    pub fn checked_cast(
        &self,
        value: &CanonicalValue,
        target: &TypeSpec,
        path: &str,
    ) -> Result<CanonicalValue, SemanticError> {
        let mut alias_stack = Vec::new();
        self.coerce_spec(value, target, path, 0, true, &mut alias_stack)
            .map_err(|error| {
                // Report the checked cast's top-level target and actual root
                // shape; keep the precise nested mismatch as `cause`.
                let cause = error
                    .details
                    .as_deref()
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                SemanticError::invocation(
                    "value.cast",
                    format!(
                        "{path}: checked cast to {} failed: {}",
                        format_type(target),
                        error.message
                    ),
                )
                .with_details(serde_json::json!({
                    "expected": format_type(target),
                    "actual": value.tag(),
                    "path": path,
                    "cause": cause,
                }))
            })
    }

    fn coerce_spec(
        &self,
        value: &CanonicalValue,
        spec: &TypeSpec,
        path: &str,
        depth: usize,
        exact: bool,
        alias_stack: &mut Vec<String>,
    ) -> Result<CanonicalValue, SemanticError> {
        if depth > MAX_VALIDATION_DEPTH {
            return Err(self.validation_error(
                value,
                spec,
                path,
                exact,
                "type nesting depth exceeds maximum",
            ));
        }
        match spec {
            TypeSpec::Nominal { name, args } => {
                if name == "Value" {
                    if !args.is_empty() {
                        return Err(self.validation_error(
                            value,
                            spec,
                            path,
                            exact,
                            "prelude type 'Value' takes no type arguments",
                        ));
                    }
                    return self.coerce_leaf_value(value, spec, path, exact);
                }
                if name == "Result" {
                    if args.len() != 1 {
                        return Err(self.validation_error(
                            value,
                            spec,
                            path,
                            exact,
                            "prelude type 'Result' expects exactly 1 type argument",
                        ));
                    }
                    return self.coerce_result(
                        value,
                        &args[0],
                        spec,
                        path,
                        depth,
                        exact,
                        alias_stack,
                    );
                }
                if name == "Error" {
                    if !args.is_empty() {
                        return Err(self.validation_error(
                            value,
                            spec,
                            path,
                            exact,
                            "prelude type 'Error' takes no type arguments",
                        ));
                    }
                    return self.coerce_error(value, spec, path, depth, exact, alias_stack);
                }
                let Some(entry) = self.entries.get(name) else {
                    return Err(self.validation_error(
                        value,
                        spec,
                        path,
                        exact,
                        &format!("unknown nominal type '{name}'"),
                    ));
                };
                if entry.type_params.len() != args.len() {
                    return Err(self.validation_error(
                        value,
                        spec,
                        path,
                        exact,
                        &format!(
                            "nominal type '{}' expects {} type argument(s), got {}",
                            name,
                            entry.type_params.len(),
                            args.len()
                        ),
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
                        if alias_stack.iter().any(|seen| seen == name) {
                            return Err(self.validation_error(
                                value,
                                spec,
                                path,
                                exact,
                                &format!("recursive alias cycle involving '{name}'"),
                            ));
                        }
                        alias_stack.push(name.clone());
                        let target = target.substitute(&bindings);
                        let result =
                            self.coerce_spec(value, &target, path, depth + 1, exact, alias_stack);
                        alias_stack.pop();
                        result
                    }
                    NominalType::Record { fields } => self.coerce_record(
                        value,
                        name,
                        fields,
                        &bindings,
                        spec,
                        path,
                        depth,
                        exact,
                        alias_stack,
                    ),
                    NominalType::Enum { variants } => self.coerce_enum(
                        value,
                        name,
                        variants,
                        &bindings,
                        spec,
                        path,
                        depth,
                        exact,
                        alias_stack,
                    ),
                }
            }
            _ if !spec.contains_nominal() => {
                if exact {
                    self.validate_exact_canonical(value, spec, path, depth)
                } else {
                    coerce_canonical_value(value, spec, path).map_err(|error| {
                        let code = if error.message.contains("non-finite") {
                            "float.non_finite"
                        } else {
                            "type.mismatch"
                        };
                        let mut semantic = SemanticError::boundary(code, error.message)
                            .with_details(serde_json::json!({
                                "expected": format_type(spec),
                                "actual": value.tag(),
                                "path": path,
                            }));
                        if code == "float.non_finite" {
                            semantic.category = SemanticCategory::Invocation;
                        }
                        semantic
                    })
                }
            }
            TypeSpec::List(item_spec) => match value {
                CanonicalValue::List(items) => {
                    let mut result = Vec::with_capacity(items.len());
                    for (index, item) in items.iter().enumerate() {
                        result.push(self.coerce_spec(
                            item,
                            item_spec,
                            &format!("{path}[{index}]"),
                            depth + 1,
                            exact,
                            alias_stack,
                        )?);
                    }
                    Ok(CanonicalValue::List(result))
                }
                other => Err(self.validation_error(other, spec, path, exact, "expected list")),
            },
            TypeSpec::Map(value_spec) => match value {
                CanonicalValue::Map(entries) => {
                    let mut result = BTreeMap::new();
                    for (key, item) in entries {
                        let coerced = self.coerce_spec(
                            item,
                            value_spec,
                            &format!("{path}[{key:?}]"),
                            depth + 1,
                            exact,
                            alias_stack,
                        )?;
                        result.insert(key.clone(), coerced);
                    }
                    Ok(CanonicalValue::Map(result))
                }
                other => Err(self.validation_error(other, spec, path, exact, "expected map")),
            },
            // Nominal-only container branches are unreachable because
            // `!spec.contains_nominal()` handled non-nominal containers.
            _ => unreachable!(),
        }
    }

    fn coerce_leaf_value(
        &self,
        value: &CanonicalValue,
        spec: &TypeSpec,
        path: &str,
        exact: bool,
    ) -> Result<CanonicalValue, SemanticError> {
        if exact {
            self.validate_exact_canonical(value, &TypeSpec::Value, path, 0)
        } else {
            coerce_canonical_value(value, &TypeSpec::Value, path).map_err(|error| {
                let code = if error.message.contains("non-finite") {
                    "float.non_finite"
                } else {
                    "type.mismatch"
                };
                let mut semantic =
                    SemanticError::boundary(code, error.message).with_details(serde_json::json!({
                        "expected": format_type(spec),
                        "actual": value.tag(),
                        "path": path,
                    }));
                if code == "float.non_finite" {
                    semantic.category = SemanticCategory::Invocation;
                }
                semantic
            })
        }
    }

    #[allow(clippy::too_many_arguments)] // recursive validator context is threaded explicitly
    fn coerce_record(
        &self,
        value: &CanonicalValue,
        name: &str,
        fields: &[(String, TypeSpec)],
        bindings: &BTreeMap<String, TypeSpec>,
        spec: &TypeSpec,
        path: &str,
        depth: usize,
        exact: bool,
        alias_stack: &mut Vec<String>,
    ) -> Result<CanonicalValue, SemanticError> {
        let CanonicalValue::Map(entries) = value else {
            return Err(self.nominal_shape_error(
                value,
                spec,
                path,
                exact,
                &format!("record '{name}' expects a map with fields"),
            ));
        };
        let expected_fields: BTreeSet<&str> =
            fields.iter().map(|(field, _)| field.as_str()).collect();
        let missing: Vec<String> = fields
            .iter()
            .filter(|(field, _)| !entries.contains_key(field))
            .map(|(field, _)| field.clone())
            .collect();
        let extra: Vec<String> = entries
            .keys()
            .filter(|key| !expected_fields.contains(key.as_str()))
            .cloned()
            .collect();
        if !missing.is_empty() || !extra.is_empty() {
            let mut error = self.nominal_shape_error(
                value,
                spec,
                path,
                exact,
                &format!(
                    "record '{name}' field mismatch (missing: {:?}, extra: {:?})",
                    missing, extra
                ),
            );
            if let Some(serde_json::Value::Object(details)) = error.details.as_deref_mut() {
                details.insert(
                    "missing".to_string(),
                    serde_json::Value::Array(
                        missing
                            .iter()
                            .map(|field| serde_json::Value::String(field.clone()))
                            .collect(),
                    ),
                );
                details.insert(
                    "extra".to_string(),
                    serde_json::Value::Array(
                        extra
                            .iter()
                            .map(|field| serde_json::Value::String(field.clone()))
                            .collect(),
                    ),
                );
            }
            return Err(error);
        }
        let mut result = BTreeMap::new();
        for (field, field_spec) in fields {
            let field_spec = field_spec.substitute(bindings);
            let raw = &entries[field];
            let coerced = self.coerce_spec(
                raw,
                &field_spec,
                &format!("{path}.{field}"),
                depth + 1,
                exact,
                alias_stack,
            )?;
            result.insert(field.clone(), coerced);
        }
        Ok(CanonicalValue::Map(result))
    }

    #[allow(clippy::too_many_arguments)] // recursive validator context is threaded explicitly
    fn coerce_enum(
        &self,
        value: &CanonicalValue,
        name: &str,
        variants: &[(String, Vec<(String, TypeSpec)>)],
        bindings: &BTreeMap<String, TypeSpec>,
        spec: &TypeSpec,
        path: &str,
        depth: usize,
        exact: bool,
        alias_stack: &mut Vec<String>,
    ) -> Result<CanonicalValue, SemanticError> {
        let CanonicalValue::Map(entries) = value else {
            return Err(self.nominal_shape_error(
                value,
                spec,
                path,
                exact,
                &format!("enum '{name}' expects a tagged map {{\"tag\", \"fields\"}}"),
            ));
        };
        let extra_top: Vec<String> = entries
            .keys()
            .filter(|key| key.as_str() != "tag" && key.as_str() != "fields")
            .cloned()
            .collect();
        if !extra_top.is_empty() {
            return Err(self.nominal_shape_error(
                value,
                spec,
                path,
                exact,
                &format!(
                    "enum '{name}' tagged map has unexpected keys {:?}",
                    extra_top
                ),
            ));
        }
        let tag = match entries.get("tag") {
            Some(CanonicalValue::String(tag)) => tag.clone(),
            Some(other) => {
                return Err(self.nominal_shape_error(
                    value,
                    spec,
                    path,
                    exact,
                    &format!(
                        "enum '{name}' field 'tag' must be a string, got {}",
                        other.tag()
                    ),
                ))
            }
            None => {
                return Err(self.nominal_shape_error(
                    value,
                    spec,
                    path,
                    exact,
                    &format!("enum '{name}' tagged map is missing 'tag'"),
                ))
            }
        };
        let Some((_, variant_fields)) = variants.iter().find(|(variant, _)| *variant == tag) else {
            let known: Vec<String> = variants
                .iter()
                .map(|(variant, _)| variant.clone())
                .collect();
            return Err(self.nominal_shape_error(
                value,
                spec,
                path,
                exact,
                &format!(
                    "enum '{name}' has unknown variant '{tag}' (expected one of {:?})",
                    known
                ),
            ));
        };
        let raw_fields = entries.get("fields");
        let field_map: BTreeMap<String, CanonicalValue> = match raw_fields {
            None => BTreeMap::new(),
            Some(CanonicalValue::Map(map)) => map.clone(),
            Some(other) => {
                return Err(self.nominal_shape_error(
                    value,
                    spec,
                    path,
                    exact,
                    &format!(
                        "enum '{name}' variant '{tag}' field 'fields' must be a map, got {}",
                        other.tag()
                    ),
                ))
            }
        };
        if variant_fields.is_empty() {
            if !field_map.is_empty() {
                return Err(self.nominal_shape_error(
                    value,
                    spec,
                    path,
                    exact,
                    &format!(
                        "unit variant '{name}.{tag}' must not carry fields, got {:?}",
                        field_map.keys().collect::<Vec<_>>()
                    ),
                ));
            }
            let mut result = BTreeMap::new();
            result.insert("tag".to_string(), CanonicalValue::String(tag));
            return Ok(CanonicalValue::Map(result));
        }
        let expected_fields: BTreeSet<&str> = variant_fields
            .iter()
            .map(|(field, _)| field.as_str())
            .collect();
        let missing: Vec<String> = variant_fields
            .iter()
            .filter(|(field, _)| !field_map.contains_key(field))
            .map(|(field, _)| field.clone())
            .collect();
        let extra: Vec<String> = field_map
            .keys()
            .filter(|key| !expected_fields.contains(key.as_str()))
            .cloned()
            .collect();
        if !missing.is_empty() || !extra.is_empty() {
            return Err(self.nominal_shape_error(
                value,
                spec,
                path,
                exact,
                &format!(
                    "enum variant '{name}.{tag}' field mismatch (missing: {:?}, extra: {:?})",
                    missing, extra
                ),
            ));
        }
        let mut result_fields = BTreeMap::new();
        for (field, field_spec) in variant_fields {
            let field_spec = field_spec.substitute(bindings);
            let raw = &field_map[field];
            let coerced = self.coerce_spec(
                raw,
                &field_spec,
                &format!("{path}.{field}"),
                depth + 1,
                exact,
                alias_stack,
            )?;
            result_fields.insert(field.clone(), coerced);
        }
        let mut result = BTreeMap::new();
        result.insert("tag".to_string(), CanonicalValue::String(tag));
        result.insert("fields".to_string(), CanonicalValue::Map(result_fields));
        Ok(CanonicalValue::Map(result))
    }

    #[allow(clippy::too_many_arguments)] // recursive validator context is threaded explicitly
    fn coerce_result(
        &self,
        value: &CanonicalValue,
        ok_type: &TypeSpec,
        spec: &TypeSpec,
        path: &str,
        depth: usize,
        exact: bool,
        alias_stack: &mut Vec<String>,
    ) -> Result<CanonicalValue, SemanticError> {
        let CanonicalValue::Map(entries) = value else {
            return Err(self.nominal_shape_error(
                value,
                spec,
                path,
                exact,
                "Result<T> expects a tagged map {\"tag\": \"Ok\"|\"Err\", \"fields\": {...}}",
            ));
        };
        let Some(CanonicalValue::String(tag)) = entries.get("tag") else {
            return Err(self.nominal_shape_error(
                value,
                spec,
                path,
                exact,
                "Result<T> tagged map requires a string 'tag'",
            ));
        };
        if entries.keys().any(|key| key != "tag" && key != "fields") {
            return Err(self.nominal_shape_error(
                value,
                spec,
                path,
                exact,
                "Result<T> tagged map has unexpected keys",
            ));
        }
        let fields = match entries.get("fields") {
            Some(CanonicalValue::Map(fields)) => fields,
            Some(other) => {
                return Err(self.nominal_shape_error(
                    other,
                    spec,
                    path,
                    exact,
                    "Result<T> 'fields' must be a map",
                ))
            }
            None => {
                return Err(self.nominal_shape_error(
                    value,
                    spec,
                    path,
                    exact,
                    "Result<T> requires a 'fields' map",
                ))
            }
        };
        let mut result_fields = BTreeMap::new();
        match tag.as_str() {
            "Ok" => {
                if fields.len() != 1 || !fields.contains_key("value") {
                    return Err(self.nominal_shape_error(
                        value,
                        spec,
                        path,
                        exact,
                        "Result Ok variant requires exactly field 'value'",
                    ));
                }
                let coerced = self.coerce_spec(
                    &fields["value"],
                    ok_type,
                    &format!("{path}.value"),
                    depth + 1,
                    exact,
                    alias_stack,
                )?;
                result_fields.insert("value".to_string(), coerced);
            }
            "Err" => {
                if fields.len() != 1 || !fields.contains_key("error") {
                    return Err(self.nominal_shape_error(
                        value,
                        spec,
                        path,
                        exact,
                        "Result Err variant requires exactly field 'error'",
                    ));
                }
                let error_spec = TypeSpec::Nominal {
                    name: "Error".to_string(),
                    args: Vec::new(),
                };
                let coerced = self.coerce_spec(
                    &fields["error"],
                    &error_spec,
                    &format!("{path}.error"),
                    depth + 1,
                    exact,
                    alias_stack,
                )?;
                result_fields.insert("error".to_string(), coerced);
            }
            other => {
                return Err(self.nominal_shape_error(
                    value,
                    spec,
                    path,
                    exact,
                    &format!("Result<T> has unknown variant '{other}'"),
                ))
            }
        }
        let mut result = BTreeMap::new();
        result.insert("tag".to_string(), CanonicalValue::String(tag.clone()));
        result.insert("fields".to_string(), CanonicalValue::Map(result_fields));
        Ok(CanonicalValue::Map(result))
    }

    fn coerce_error(
        &self,
        value: &CanonicalValue,
        spec: &TypeSpec,
        path: &str,
        depth: usize,
        exact: bool,
        alias_stack: &mut Vec<String>,
    ) -> Result<CanonicalValue, SemanticError> {
        let CanonicalValue::Map(entries) = value else {
            return Err(self.nominal_shape_error(
                value,
                spec,
                path,
                exact,
                "Error expects a record/map",
            ));
        };
        let allowed = [
            "category", "code", "message", "blame", "details", "trace", "stack",
        ];
        let required = ["category", "code", "message"];
        for field in required {
            match entries.get(field) {
                Some(CanonicalValue::String(_)) => {}
                Some(other) => {
                    return Err(self.nominal_shape_error(
                        other,
                        spec,
                        path,
                        exact,
                        &format!("Error field '{field}' must be a string"),
                    ))
                }
                None => {
                    return Err(self.nominal_shape_error(
                        value,
                        spec,
                        path,
                        exact,
                        &format!("Error record is missing required field '{field}'"),
                    ))
                }
            }
        }
        let extra: Vec<&String> = entries
            .keys()
            .filter(|key| !allowed.contains(&key.as_str()))
            .collect();
        if !extra.is_empty() {
            return Err(self.nominal_shape_error(
                value,
                spec,
                path,
                exact,
                &format!("Error record has unexpected fields {:?}", extra),
            ));
        }
        if let Some(CanonicalValue::String(category)) = entries.get("category") {
            if crate::error::SemanticCategory::parse(category).is_none() {
                return Err(self.nominal_shape_error(
                    value,
                    spec,
                    path,
                    exact,
                    &format!("Error field 'category' has unknown category '{category}'"),
                ));
            }
        }
        if let Some(blame) = entries.get("blame") {
            let CanonicalValue::Map(blame_fields) = blame else {
                return Err(self.nominal_shape_error(
                    blame,
                    spec,
                    path,
                    exact,
                    &format!("Error field 'blame' must be a map, got {}", blame.tag()),
                ));
            };
            for (key, field_value) in blame_fields {
                if !matches!(key.as_str(), "side" | "node" | "pin") {
                    return Err(self.nominal_shape_error(
                        blame,
                        spec,
                        path,
                        exact,
                        &format!("Error blame has unexpected field '{key}'"),
                    ));
                }
                if !matches!(field_value, CanonicalValue::String(_)) {
                    return Err(self.nominal_shape_error(
                        field_value,
                        spec,
                        path,
                        exact,
                        &format!("Error blame field '{key}' must be a string"),
                    ));
                }
            }
            for required_field in ["side", "node"] {
                if !blame_fields.contains_key(required_field) {
                    return Err(self.nominal_shape_error(
                        blame,
                        spec,
                        path,
                        exact,
                        &format!("Error blame is missing required field '{required_field}'"),
                    ));
                }
            }
        }
        if let Some(details) = entries.get("details") {
            let CanonicalValue::Map(details_fields) = details else {
                return Err(self.nominal_shape_error(
                    details,
                    spec,
                    path,
                    exact,
                    &format!("Error field 'details' must be a map, got {}", details.tag()),
                ));
            };
            for (key, item) in details_fields {
                self.coerce_spec(
                    item,
                    &TypeSpec::Value,
                    &format!("{path}.details[{key:?}]"),
                    depth + 1,
                    exact,
                    alias_stack,
                )?;
            }
        }
        for field in ["trace", "stack"] {
            if let Some(field_value) = entries.get(field) {
                if !matches!(field_value, CanonicalValue::String(_)) {
                    return Err(self.nominal_shape_error(
                        field_value,
                        spec,
                        path,
                        exact,
                        &format!("Error field '{field}' must be a string"),
                    ));
                }
            }
        }
        Ok(CanonicalValue::Map(entries.clone()))
    }

    fn validate_exact_canonical(
        &self,
        value: &CanonicalValue,
        spec: &TypeSpec,
        path: &str,
        depth: usize,
    ) -> Result<CanonicalValue, SemanticError> {
        if depth > MAX_VALIDATION_DEPTH {
            return Err(SemanticError::invocation(
                "value.cast",
                format!("{path}: type nesting depth exceeds maximum"),
            )
            .with_details(serde_json::json!({
                "expected": format_type(spec),
                "actual": value.tag(),
                "path": path,
            })));
        }
        let ok = match (spec, value) {
            (TypeSpec::Bool, CanonicalValue::Bool(_)) => true,
            (TypeSpec::Int, CanonicalValue::Int(_)) => true,
            (TypeSpec::Float, CanonicalValue::Float(float)) => float.is_finite(),
            (TypeSpec::String, CanonicalValue::String(_)) => true,
            (TypeSpec::Bytes, CanonicalValue::Bytes(_)) => true,
            (TypeSpec::Value | TypeSpec::Dynamic, _) => match value {
                CanonicalValue::Float(float) => float.is_finite(),
                CanonicalValue::List(items) => {
                    for (index, item) in items.iter().enumerate() {
                        self.validate_exact_canonical(
                            item,
                            &TypeSpec::Value,
                            &format!("{path}[{index}]"),
                            depth + 1,
                        )?;
                    }
                    true
                }
                CanonicalValue::Map(entries) => {
                    for (key, item) in entries {
                        self.validate_exact_canonical(
                            item,
                            &TypeSpec::Value,
                            &format!("{path}[{key:?}]"),
                            depth + 1,
                        )?;
                    }
                    true
                }
                _ => true,
            },
            (TypeSpec::List(item_spec), CanonicalValue::List(items)) => {
                for (index, item) in items.iter().enumerate() {
                    self.coerce_spec(
                        item,
                        item_spec,
                        &format!("{path}[{index}]"),
                        depth + 1,
                        true,
                        &mut Vec::new(),
                    )?;
                }
                true
            }
            (TypeSpec::Map(value_spec), CanonicalValue::Map(entries)) => {
                for (key, item) in entries {
                    self.coerce_spec(
                        item,
                        value_spec,
                        &format!("{path}[{key:?}]"),
                        depth + 1,
                        true,
                        &mut Vec::new(),
                    )?;
                }
                true
            }
            _ => false,
        };
        if ok {
            Ok(value.clone())
        } else {
            Err(SemanticError::invocation(
                "value.cast",
                format!(
                    "{path}: expected {}, got {}",
                    format_type(spec),
                    value.tag()
                ),
            )
            .with_details(serde_json::json!({
                "expected": format_type(spec),
                "actual": value.tag(),
                "path": path,
            })))
        }
    }

    fn validation_error(
        &self,
        value: &CanonicalValue,
        spec: &TypeSpec,
        path: &str,
        exact: bool,
        message: &str,
    ) -> SemanticError {
        self.nominal_shape_error(value, spec, path, exact, message)
    }

    fn nominal_shape_error(
        &self,
        value: &CanonicalValue,
        spec: &TypeSpec,
        path: &str,
        exact: bool,
        message: &str,
    ) -> SemanticError {
        let details = serde_json::json!({
            "expected": format_type(spec),
            "actual": value.tag(),
            "path": path,
        });
        if exact {
            SemanticError::invocation(
                "value.cast",
                format!(
                    "{path}: {message} (expected {}, got {})",
                    format_type(spec),
                    value.tag()
                ),
            )
            .with_details(details)
        } else {
            SemanticError::boundary(
                "type.mismatch",
                format!(
                    "{path}: {message} (expected {}, got {})",
                    format_type(spec),
                    value.tag()
                ),
            )
            .with_details(details)
        }
    }
}

fn is_valid_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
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

fn validate_field_declarations(
    owner: &str,
    fields: &[(String, TypeSpec)],
) -> Result<(), SemanticError> {
    let mut seen = BTreeSet::new();
    for (field, spec) in fields {
        if field.is_empty() {
            return Err(SemanticError::new(
                SemanticCategory::Compile,
                "nominal.invalid",
                format!("'{owner}' has an empty field name"),
            ));
        }
        if !seen.insert(field.clone()) {
            return Err(SemanticError::new(
                SemanticCategory::Compile,
                "nominal.invalid",
                format!("'{owner}' repeats field '{field}'"),
            ));
        }
        if spec.contains_resource() {
            return Err(SemanticError::new(
                SemanticCategory::Compile,
                "nominal.invalid",
                format!("'{owner}' field '{field}' cannot have a resource type"),
            ));
        }
        if spec.contains_dynamic() {
            return Err(SemanticError::new(
                SemanticCategory::Compile,
                "nominal.invalid",
                format!("'{owner}' field '{field}' cannot have the dynamic pin type"),
            ));
        }
    }
    Ok(())
}

/// Free checked-cast helper matching `value.as<T>` semantics.
pub fn checked_cast(
    value: &CanonicalValue,
    target: &TypeSpec,
    registry: &NominalRegistry,
    path: &str,
) -> Result<CanonicalValue, SemanticError> {
    registry.checked_cast(value, target, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(entries: &[(&str, CanonicalValue)]) -> CanonicalValue {
        CanonicalValue::Map(
            entries
                .iter()
                .map(|(key, value)| (key.to_string(), value.clone()))
                .collect(),
        )
    }

    fn int(value: i64) -> CanonicalValue {
        CanonicalValue::Int(value)
    }

    fn string(value: &str) -> CanonicalValue {
        CanonicalValue::String(value.to_string())
    }

    fn point_registry() -> NominalRegistry {
        let mut registry = NominalRegistry::new();
        registry
            .declare_record(
                "Point",
                Vec::new(),
                [("x", TypeSpec::Int), ("y", TypeSpec::Int)],
            )
            .unwrap();
        registry
    }

    #[test]
    fn record_validation_requires_exactly_declared_fields() {
        let registry = point_registry();
        let point = TypeSpec::Nominal {
            name: "Point".into(),
            args: vec![],
        };
        let valid = map(&[("x", int(1)), ("y", int(2))]);
        assert_eq!(
            registry.coerce_value(&valid, &point, "point").unwrap(),
            valid
        );
        registry.validate_value(&valid, &point, "point").unwrap();
        // Field order in the map does not matter for validation.
        assert_eq!(
            registry
                .coerce_value(&map(&[("y", int(2)), ("x", int(1))]), &point, "point")
                .unwrap(),
            valid
        );
        let missing = map(&[("x", int(1))]);
        let err = registry
            .coerce_value(&missing, &point, "point")
            .unwrap_err();
        assert_eq!(err.code, "type.mismatch");
        assert!(err.message.contains("missing"), "{}", err.message);
        assert_eq!(err.details.as_ref().unwrap()["missing"][0], "y");
        let extra = map(&[("x", int(1)), ("y", int(2)), ("z", int(3))]);
        let err = registry.coerce_value(&extra, &point, "point").unwrap_err();
        assert_eq!(err.code, "type.mismatch");
        assert_eq!(err.details.as_ref().unwrap()["extra"][0], "z");
        let wrong = map(&[("x", int(1)), ("y", string("2"))]);
        let err = registry.coerce_value(&wrong, &point, "point").unwrap_err();
        assert_eq!(err.code, "type.mismatch");
        let not_map = int(1);
        let err = registry
            .coerce_value(&not_map, &point, "point")
            .unwrap_err();
        assert_eq!(err.code, "type.mismatch");
    }

    #[test]
    fn boundary_coercion_widens_int_to_float_but_checked_cast_does_not() {
        let mut registry = NominalRegistry::new();
        registry
            .declare_record("Sample", Vec::new(), [("value", TypeSpec::Float)])
            .unwrap();
        let sample = TypeSpec::Nominal {
            name: "Sample".into(),
            args: vec![],
        };
        let raw = map(&[("value", int(2))]);
        let coerced = registry.coerce_value(&raw, &sample, "sample").unwrap();
        assert_eq!(coerced, map(&[("value", CanonicalValue::Float(2.0))]));
        let err = registry.checked_cast(&raw, &sample, "sample").unwrap_err();
        assert_eq!(err.code, "value.cast");
        assert_eq!(err.category, SemanticCategory::Invocation);
        let details = err.details.unwrap();
        assert_eq!(details["expected"], "Sample");
        assert_eq!(details["actual"], "map");
        // Checked cast of exact shape succeeds.
        let exact = map(&[("value", CanonicalValue::Float(2.0))]);
        assert_eq!(
            registry.checked_cast(&exact, &sample, "sample").unwrap(),
            exact
        );
    }

    #[test]
    fn enum_tagged_shape_and_unit_variants() {
        let mut registry = NominalRegistry::new();
        registry
            .declare_enum(
                "Shape",
                Vec::new(),
                [
                    ("Empty".to_string(), Vec::new()),
                    (
                        "Circle".to_string(),
                        vec![("radius".to_string(), TypeSpec::Float)],
                    ),
                    (
                        "Rect".to_string(),
                        vec![
                            ("width".to_string(), TypeSpec::Float),
                            ("height".to_string(), TypeSpec::Float),
                        ],
                    ),
                ],
            )
            .unwrap();
        let shape = TypeSpec::Nominal {
            name: "Shape".into(),
            args: vec![],
        };
        let empty_omitted = map(&[("tag", string("Empty"))]);
        let empty_explicit = map(&[("tag", string("Empty")), ("fields", map(&[]))]);
        assert_eq!(
            registry
                .coerce_value(&empty_omitted, &shape, "shape")
                .unwrap(),
            empty_omitted
        );
        assert_eq!(
            registry
                .coerce_value(&empty_explicit, &shape, "shape")
                .unwrap(),
            empty_omitted
        );
        let unit_extra = map(&[("tag", string("Empty")), ("fields", map(&[("x", int(1))]))]);
        assert_eq!(
            registry
                .coerce_value(&unit_extra, &shape, "shape")
                .unwrap_err()
                .code,
            "type.mismatch"
        );
        let circle = map(&[
            ("tag", string("Circle")),
            ("fields", map(&[("radius", int(2))])),
        ]);
        let expected_circle = map(&[
            ("tag", string("Circle")),
            ("fields", map(&[("radius", CanonicalValue::Float(2.0))])),
        ]);
        assert_eq!(
            registry.coerce_value(&circle, &shape, "shape").unwrap(),
            expected_circle
        );
        let missing_field = map(&[
            ("tag", string("Rect")),
            ("fields", map(&[("width", CanonicalValue::Float(1.0))])),
        ]);
        assert_eq!(
            registry
                .coerce_value(&missing_field, &shape, "shape")
                .unwrap_err()
                .code,
            "type.mismatch"
        );
        let extra_field = map(&[
            ("tag", string("Circle")),
            (
                "fields",
                map(&[("radius", CanonicalValue::Float(1.0)), ("x", int(1))]),
            ),
        ]);
        assert_eq!(
            registry
                .coerce_value(&extra_field, &shape, "shape")
                .unwrap_err()
                .code,
            "type.mismatch"
        );
        let unknown = map(&[("tag", string("Triangle")), ("fields", map(&[]))]);
        let err = registry
            .coerce_value(&unknown, &shape, "shape")
            .unwrap_err();
        assert_eq!(err.code, "type.mismatch");
        assert!(err.message.contains("unknown variant"));
        let no_tag = map(&[("fields", map(&[]))]);
        assert_eq!(
            registry
                .coerce_value(&no_tag, &shape, "shape")
                .unwrap_err()
                .code,
            "type.mismatch"
        );
        let extra_top = map(&[("tag", string("Empty")), ("kind", string("x"))]);
        assert_eq!(
            registry
                .coerce_value(&extra_top, &shape, "shape")
                .unwrap_err()
                .code,
            "type.mismatch"
        );
        // Checked cast failures use value.cast with expected/actual tags.
        let err = registry
            .checked_cast(&unknown, &shape, "shape")
            .unwrap_err();
        assert_eq!(err.code, "value.cast");
        assert_eq!(err.details.as_ref().unwrap()["expected"], "Shape");
        assert_eq!(err.details.as_ref().unwrap()["actual"], "map");
    }

    #[test]
    fn aliases_are_transparent_and_cycles_fail_cleanly() {
        let mut registry = NominalRegistry::new();
        registry
            .declare_alias("Score", Vec::new(), TypeSpec::Int)
            .unwrap();
        registry
            .declare_alias(
                "PointAlias",
                Vec::new(),
                TypeSpec::Nominal {
                    name: "Point".into(),
                    args: vec![],
                },
            )
            .unwrap();
        registry
            .declare_record("Point", Vec::new(), [("x", TypeSpec::Int)])
            .unwrap();
        let score = TypeSpec::Nominal {
            name: "Score".into(),
            args: vec![],
        };
        assert_eq!(
            registry.checked_cast(&int(5), &score, "score").unwrap(),
            int(5)
        );
        assert_eq!(
            registry
                .checked_cast(&string("5"), &score, "score")
                .unwrap_err()
                .code,
            "value.cast"
        );
        let alias_spec = TypeSpec::Nominal {
            name: "PointAlias".into(),
            args: vec![],
        };
        let point = map(&[("x", int(1))]);
        assert_eq!(
            registry.checked_cast(&point, &alias_spec, "point").unwrap(),
            point
        );
        // Alias value class resolves to target: Score -> int -> copy.
        let schema = TypeSystemIndex::shared();
        assert_eq!(registry.value_class(&score, schema), ValueClass::Copy);
        assert_eq!(
            registry.value_class(&alias_spec, schema),
            ValueClass::Immutable
        );

        registry
            .declare_alias(
                "Loop",
                Vec::new(),
                TypeSpec::Nominal {
                    name: "Loop".into(),
                    args: vec![],
                },
            )
            .unwrap();
        let loop_spec = TypeSpec::Nominal {
            name: "Loop".into(),
            args: vec![],
        };
        let err = registry
            .coerce_value(&int(1), &loop_spec, "loop")
            .unwrap_err();
        assert!(err.message.contains("cycle"), "{}", err.message);
    }

    #[test]
    fn recursive_enums_terminate_on_value_structure() {
        let mut registry = NominalRegistry::new();
        registry
            .declare_enum(
                "IntList",
                Vec::new(),
                [
                    ("Nil".to_string(), Vec::new()),
                    (
                        "Cons".to_string(),
                        vec![
                            ("head".to_string(), TypeSpec::Int),
                            (
                                "tail".to_string(),
                                TypeSpec::Nominal {
                                    name: "IntList".into(),
                                    args: vec![],
                                },
                            ),
                        ],
                    ),
                ],
            )
            .unwrap();
        let int_list = TypeSpec::Nominal {
            name: "IntList".into(),
            args: vec![],
        };
        let nil = map(&[("tag", string("Nil"))]);
        let one = map(&[
            ("tag", string("Cons")),
            ("fields", map(&[("head", int(1)), ("tail", nil.clone())])),
        ]);
        assert_eq!(registry.checked_cast(&one, &int_list, "list").unwrap(), one);
        // Malformed tail fails cleanly.
        let bad = map(&[
            ("tag", string("Cons")),
            ("fields", map(&[("head", int(1)), ("tail", int(2))])),
        ]);
        assert_eq!(
            registry
                .checked_cast(&bad, &int_list, "list")
                .unwrap_err()
                .code,
            "value.cast"
        );
    }

    #[test]
    fn generic_nominal_substitution_and_nested_containers() {
        let mut registry = NominalRegistry::new();
        let t = TypeSpec::Nominal {
            name: "T".into(),
            args: vec![],
        };
        registry
            .declare_record(
                "Pair",
                vec!["T".into()],
                [("first", t.clone()), ("second", t)],
            )
            .unwrap();
        let int_pair = TypeSpec::Nominal {
            name: "Pair".into(),
            args: vec![TypeSpec::Int],
        };
        let value = map(&[("first", int(1)), ("second", int(2))]);
        assert_eq!(
            registry.checked_cast(&value, &int_pair, "pair").unwrap(),
            value
        );
        let wrong = map(&[("first", int(1)), ("second", string("x"))]);
        assert_eq!(
            registry
                .checked_cast(&wrong, &int_pair, "pair")
                .unwrap_err()
                .code,
            "value.cast"
        );
        let list_of_points = TypeSpec::List(Box::new(int_pair.clone()));
        let values = CanonicalValue::List(vec![value.clone()]);
        assert_eq!(
            registry
                .coerce_value(&values, &list_of_points, "pairs")
                .unwrap(),
            values
        );
        // Wrong arity fails.
        let bad_arity = TypeSpec::Nominal {
            name: "Pair".into(),
            args: Vec::new(),
        };
        assert_eq!(
            registry
                .coerce_value(&int(1), &bad_arity, "pair")
                .unwrap_err()
                .code,
            "type.mismatch"
        );
        // Declaration errors.
        assert_eq!(
            registry
                .declare_simple("Pair", NominalType::record([] as [(String, TypeSpec); 0]))
                .unwrap_err()
                .code,
            "nominal.duplicate"
        );
        for reserved in ["Value", "Result", "Error"] {
            assert_eq!(
                registry
                    .declare_simple(reserved, NominalType::record([] as [(String, TypeSpec); 0]))
                    .unwrap_err()
                    .code,
                "nominal.prelude"
            );
        }
        let mut bogus = NominalRegistry::new();
        assert_eq!(
            bogus
                .declare_simple("Result", NominalType::Alias(TypeSpec::Int))
                .unwrap_err()
                .code,
            "nominal.prelude"
        );
        assert_eq!(
            bogus
                .declare_simple(
                    "Bad",
                    NominalType::Alias(TypeSpec::Queue(Box::new(TypeSpec::Int)))
                )
                .unwrap_err()
                .code,
            "nominal.invalid"
        );
    }

    #[test]
    fn structural_value_and_prelude_result_error_validation() {
        let registry = NominalRegistry::new();
        let tagged = map(&[("tag", string("Ok")), ("fields", map(&[("value", int(1))]))]);
        let result_int = TypeSpec::Nominal {
            name: "Result".into(),
            args: vec![TypeSpec::Int],
        };
        assert_eq!(
            registry.coerce_value(&tagged, &result_int, "r").unwrap(),
            tagged
        );
        // Value admits the same structural shape.
        assert_eq!(
            registry
                .coerce_value(&tagged, &TypeSpec::Value, "v")
                .unwrap(),
            tagged
        );
        let err_record = map(&[
            ("category", string("invocation")),
            ("code", string("int.div_zero")),
            ("message", string("division by zero")),
        ]);
        let err_result = map(&[
            ("tag", string("Err")),
            ("fields", map(&[("error", err_record)])),
        ]);
        assert_eq!(
            registry
                .coerce_value(&err_result, &result_int, "r")
                .unwrap(),
            err_result
        );
        let bad_error = map(&[("category", string("invocation"))]);
        let bad_result = map(&[
            ("tag", string("Err")),
            ("fields", map(&[("error", bad_error)])),
        ]);
        assert_eq!(
            registry
                .coerce_value(&bad_result, &result_int, "r")
                .unwrap_err()
                .code,
            "type.mismatch"
        );
        let error_spec = TypeSpec::parse("Error").unwrap();
        let good_error = map(&[
            ("category", string("invocation")),
            ("code", string("bounds")),
            ("message", string("oops")),
            ("details", map(&[("index", int(2))])),
        ]);
        assert_eq!(
            registry
                .checked_cast(&good_error, &error_spec, "e")
                .unwrap(),
            good_error
        );
        let unknown = map(&[
            ("category", string("x")),
            ("code", string("y")),
            ("message", string("z")),
            ("bogus", int(1)),
        ]);
        assert_eq!(
            registry
                .coerce_value(&unknown, &error_spec, "e")
                .unwrap_err()
                .code,
            "type.mismatch"
        );
    }

    #[test]
    fn type_param_parsing_context_roundtrips() {
        let schema = TypeSystemIndex::shared();
        let mut registry = NominalRegistry::new();
        registry
            .declare_record("Point", Vec::new(), [("x", TypeSpec::Int)])
            .unwrap();
        registry
            .declare(
                "Pair",
                vec!["T".into()],
                NominalType::record([(
                    "item",
                    TypeSpec::Nominal {
                        name: "T".into(),
                        args: vec![],
                    },
                )]),
            )
            .unwrap();
        let context = registry.type_context_with_params(["U"]);
        for text in [
            "Point",
            "Pair<int>",
            "list<Point>",
            "map<string, Pair<U>>",
            "Result<Point>",
        ] {
            let spec = TypeSpec::parse_in_context(text, schema, &context).unwrap();
            assert_eq!(
                TypeSpec::parse_in_context(&spec.format(), schema, &context).unwrap(),
                spec,
                "{text}"
            );
        }
        // Plain parse still rejects user nominal names.
        assert!(TypeSpec::parse("Point").is_err());
        assert!(TypeSpec::parse("Pair<int>").is_err());
    }

    #[test]
    fn rejects_all_reserved_nominal_names_and_type_parameters() {
        for reserved in [
            "bool", "int", "float", "string", "bytes", "Value", "list", "map", "queue", "Result",
            "Error", "any", "dynamic",
        ] {
            let mut registry = NominalRegistry::new();
            let err = registry
                .declare_simple(reserved, NominalType::record([] as [(String, TypeSpec); 0]))
                .unwrap_err();
            assert_eq!(err.code, "nominal.prelude", "{reserved}: {err}");
            assert_eq!(err.category, SemanticCategory::Compile, "{reserved}");
        }
        for reserved in [
            "bool", "int", "float", "string", "bytes", "Value", "list", "map", "queue", "Result",
            "Error", "any", "dynamic",
        ] {
            let mut registry = NominalRegistry::new();
            let err = registry
                .declare_record(
                    "Thing",
                    vec![reserved.to_string()],
                    [] as [(String, TypeSpec); 0],
                )
                .unwrap_err();
            assert_eq!(err.code, "nominal.prelude", "{reserved}: {err}");
        }
        let mut registry = NominalRegistry::new();
        assert_eq!(
            registry
                .declare_record(
                    "Thing",
                    vec!["1bad".to_string()],
                    [] as [(String, TypeSpec); 0],
                )
                .unwrap_err()
                .code,
            "nominal.invalid"
        );
        // Ordinary user nominal names and type parameters remain valid.
        registry
            .declare_record(
                "Wrapper",
                vec!["T".to_string()],
                [(
                    "item",
                    TypeSpec::Nominal {
                        name: "T".into(),
                        args: vec![],
                    },
                )],
            )
            .unwrap();
    }

    fn nested_value(depth: usize) -> CanonicalValue {
        let mut value = int(1);
        for _ in 0..depth {
            value = CanonicalValue::List(vec![value]);
        }
        value
    }

    #[test]
    fn validation_depth_limit_is_128() {
        assert_eq!(MAX_VALIDATION_DEPTH, 128);
        let registry = NominalRegistry::new();
        let spec = TypeSpec::Value;
        let ok = nested_value(MAX_VALIDATION_DEPTH);
        let too_deep = nested_value(MAX_VALIDATION_DEPTH + 1);
        assert_eq!(registry.coerce_value(&ok, &spec, "value").unwrap(), ok);
        registry.validate_value(&ok, &spec, "value").unwrap();
        assert_eq!(registry.checked_cast(&ok, &spec, "value").unwrap(), ok);
        let coerce_err = registry
            .coerce_value(&too_deep, &spec, "value")
            .unwrap_err();
        let validate_err = registry
            .validate_value(&too_deep, &spec, "value")
            .unwrap_err();
        let cast_err = registry
            .checked_cast(&too_deep, &spec, "value")
            .unwrap_err();
        for err in [coerce_err, validate_err, cast_err] {
            assert!(err.message.contains("depth"), "{}", err.message);
        }
    }
}
