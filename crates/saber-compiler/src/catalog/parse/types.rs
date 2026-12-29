//! Parsing of top-level catalog `types` declarations into nominal registry
//! entries and source-ordered declaration summaries.
use saber_wire::format_type;

use super::*;

fn parse_field_declarations(
    raw: &Value,
    path: &Path,
    context: &str,
) -> Result<Vec<(String, String)>, CatalogError> {
    let Some(items) = raw.as_array() else {
        return Err(error(path, format!("{context} must be an array")));
    };
    let mut fields = Vec::with_capacity(items.len());
    let mut seen = HashSet::new();
    for (index, raw_field) in items.iter().enumerate() {
        let field_context = format!("{context}[{index}]");
        let field_obj = require_object(raw_field, path, &field_context)?;
        require_keys(
            field_obj,
            &["name", "type"],
            &["name", "type"],
            path,
            &field_context,
        )?;
        let name = require_string(
            field_obj.get("name").unwrap_or(&Value::Null),
            path,
            &format!("{field_context}.name"),
        )?;
        if name.trim().is_empty() {
            return Err(error(
                path,
                format!("{field_context}.name must be non-empty"),
            ));
        }
        if !seen.insert(name.clone()) {
            return Err(error(
                path,
                format!("{context} repeats field name '{name}'"),
            ));
        }
        let type_name = require_string(
            field_obj.get("type").unwrap_or(&Value::Null),
            path,
            &format!("{field_context}.type"),
        )?;
        fields.push((name, type_name));
    }
    Ok(fields)
}

enum RawTypeKind {
    Record(Vec<(String, String)>),
    Enum(Vec<(String, Vec<(String, String)>)>),
    Alias(String),
}

struct RawTypeDecl {
    name: String,
    type_params: Vec<String>,
    kind: RawTypeKind,
}

pub(super) fn parse_top_level_types(
    raw: Option<&Value>,
    path: &Path,
) -> Result<(NominalRegistry, Vec<TypeDeclarationSummary>), CatalogError> {
    let Some(raw) = raw else {
        return Ok((NominalRegistry::new(), Vec::new()));
    };
    let Some(entries) = raw.as_object() else {
        return Err(error(path, "catalog.types must be an object"));
    };
    let mut raw_types: Vec<RawTypeDecl> = Vec::with_capacity(entries.len());
    for (name, raw_entry) in entries {
        let context = format!("types.{name}");
        if name.trim().is_empty() || !is_pascal_type_identifier(name) {
            return Err(error(
                path,
                format!("types: type name '{name}' must be a valid PascalCase identifier"),
            ));
        }
        if is_reserved_type_name(name) {
            return Err(error(
                path,
                format!("types.{name}: prelude/canonical type '{name}' cannot be redefined"),
            ));
        }
        let entry = require_object(raw_entry, path, &context)?;
        let Some(kind_value) = entry.get("kind") else {
            return Err(error(
                path,
                format!("{context} is missing required field(s): kind"),
            ));
        };
        let Some(kind_text) = kind_value.as_str() else {
            return Err(error(path, format!("{context}.kind must be a string")));
        };
        let type_params = match entry.get("typeParams") {
            None => Vec::new(),
            Some(raw_params) => {
                let params =
                    set_type_params_field(raw_params, path, &format!("{context}.typeParams"))?;
                for param in &params {
                    if is_reserved_type_name(param) {
                        return Err(error(
                            path,
                            format!(
                                "{context}.typeParams: type parameter '{param}' cannot shadow a canonical/prelude type"
                            ),
                        ));
                    }
                }
                params
            }
        };
        let kind = match kind_text {
            "record" => {
                require_keys(
                    entry,
                    &["kind", "fields"],
                    &["kind", "fields", "typeParams"],
                    path,
                    &context,
                )?;
                let fields = parse_field_declarations(
                    entry.get("fields").unwrap_or(&Value::Null),
                    path,
                    &format!("{context}.fields"),
                )?;
                RawTypeKind::Record(fields)
            }
            "enum" => {
                require_keys(
                    entry,
                    &["kind", "variants"],
                    &["kind", "variants", "typeParams"],
                    path,
                    &context,
                )?;
                let raw_variants = entry.get("variants").unwrap_or(&Value::Null);
                let Some(items) = raw_variants.as_array() else {
                    return Err(error(path, format!("{context}.variants must be an array")));
                };
                let mut variants = Vec::with_capacity(items.len());
                let mut seen_variants = HashSet::new();
                for (index, raw_variant) in items.iter().enumerate() {
                    let variant_context = format!("{context}.variants[{index}]");
                    let variant_obj = require_object(raw_variant, path, &variant_context)?;
                    require_keys(
                        variant_obj,
                        &["name"],
                        &["name", "fields"],
                        path,
                        &variant_context,
                    )?;
                    let variant_name = require_string(
                        variant_obj.get("name").unwrap_or(&Value::Null),
                        path,
                        &format!("{variant_context}.name"),
                    )?;
                    if !seen_variants.insert(variant_name.clone()) {
                        return Err(error(
                            path,
                            format!("{context}.variants repeats variant name '{variant_name}'"),
                        ));
                    }
                    let fields = match variant_obj.get("fields") {
                        None | Some(Value::Null) => Vec::new(),
                        Some(raw_fields) => parse_field_declarations(
                            raw_fields,
                            path,
                            &format!("{variant_context}.fields"),
                        )?,
                    };
                    variants.push((variant_name, fields));
                }
                RawTypeKind::Enum(variants)
            }
            "alias" => {
                require_keys(
                    entry,
                    &["kind", "type"],
                    &["kind", "type", "typeParams"],
                    path,
                    &context,
                )?;
                let target = require_string(
                    entry.get("type").unwrap_or(&Value::Null),
                    path,
                    &format!("{context}.type"),
                )?;
                RawTypeKind::Alias(target)
            }
            other => {
                return Err(error(
                    path,
                    format!("{context}.kind must be 'record', 'enum', or 'alias', got '{other}'"),
                ))
            }
        };
        raw_types.push(RawTypeDecl {
            name: name.clone(),
            type_params,
            kind,
        });
    }

    let schema = TypeSystemIndex::shared();
    let mut base_context = TypeContext::new();
    for decl in &raw_types {
        base_context.declare_nominal(&decl.name, decl.type_params.len());
    }
    let mut registry = NominalRegistry::new();
    let mut summaries = Vec::with_capacity(raw_types.len());
    for decl in raw_types {
        let name = decl.name;
        let context = format!("types.{name}");
        let mut type_context = base_context.clone();
        for param in &decl.type_params {
            type_context.declare_type_param(param.clone());
        }
        let parse_type = |text: &str, field_context: &str| -> Result<TypeSpec, CatalogError> {
            let parsed = TypeSpec::parse_in_context(text.trim(), schema, &type_context)
                .map_err(|exc| error(path, format!("{field_context}: {}", exc.message)))?;
            if parsed.contains_dynamic() {
                return Err(error(
                    path,
                    format!(
                        "{field_context}: the 'dynamic' pin type is only allowed on non-abstract Python script node pins"
                    ),
                ));
            }
            if parsed.contains_resource() {
                return Err(error(
                    path,
                    format!(
                        "{field_context}: resource type '{}' is not allowed in nominal type declarations",
                        format_type(&parsed)
                    ),
                ));
            }
            Ok(parsed)
        };
        let (nominal_type, kind) = match decl.kind {
            RawTypeKind::Record(fields) => {
                let mut parsed_fields = Vec::with_capacity(fields.len());
                for (index, (field_name, type_name)) in fields.into_iter().enumerate() {
                    let field_context = format!("{context}.fields[{index}].type");
                    let parsed = parse_type(&type_name, &field_context)?;
                    parsed_fields.push((field_name, parsed));
                }
                (
                    NominalType::Record {
                        fields: parsed_fields,
                    },
                    TypeDeclKind::Record,
                )
            }
            RawTypeKind::Enum(variants) => {
                let mut parsed_variants = Vec::with_capacity(variants.len());
                for (variant_index, (variant_name, fields)) in variants.into_iter().enumerate() {
                    let mut parsed_fields = Vec::with_capacity(fields.len());
                    for (field_index, (field_name, type_name)) in fields.into_iter().enumerate() {
                        let field_context = format!(
                            "{context}.variants[{variant_index}].fields[{field_index}].type"
                        );
                        let parsed = parse_type(&type_name, &field_context)?;
                        parsed_fields.push((field_name, parsed));
                    }
                    parsed_variants.push((variant_name, parsed_fields));
                }
                (
                    NominalType::Enum {
                        variants: parsed_variants,
                    },
                    TypeDeclKind::Enum,
                )
            }
            RawTypeKind::Alias(type_name) => {
                let parsed = parse_type(&type_name, &format!("{context}.type"))?;
                (NominalType::Alias(parsed), TypeDeclKind::Alias)
            }
        };
        registry
            .declare(name.clone(), decl.type_params.clone(), nominal_type)
            .map_err(|exc| error(path, format!("{context}: {}", exc.message)))?;
        summaries.push(TypeDeclarationSummary {
            name,
            kind,
            type_params: decl.type_params,
        });
    }
    Ok((registry, summaries))
}
