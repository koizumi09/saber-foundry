//! Node-level metadata parsing: type parameters, effects, invocation, and
//! type constraints.

use super::*;
use saber_wire::format_type;

pub(super) fn parse_type_params(
    raw: Option<&Value>,
    path: &Path,
    context: &str,
    types: &NominalRegistry,
) -> Result<Vec<String>, CatalogError> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let params = set_type_params_field(raw, path, &format!("{context}.typeParams"))?;
    for param in &params {
        if types.contains(param) {
            return Err(error(
                path,
                format!(
                    "{context}.typeParams: type parameter '{param}' conflicts with declared nominal type '{param}'"
                ),
            ));
        }
    }
    Ok(params)
}

pub(super) fn parse_effects(
    raw: Option<&Value>,
    path: &Path,
    context: &str,
) -> Result<Vec<String>, CatalogError> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let Some(items) = raw.as_array() else {
        return Err(error(path, format!("{context}.effects must be an array")));
    };
    let mut effects = Vec::with_capacity(items.len());
    let mut seen = HashSet::new();
    for (index, item) in items.iter().enumerate() {
        let Some(text) = item.as_str() else {
            return Err(error(
                path,
                format!("{context}.effects[{index}] must be a non-empty string"),
            ));
        };
        let valid = !text.is_empty()
            && text.split('.').all(|segment| {
                let mut chars = segment.chars();
                let Some(first) = chars.next() else {
                    return false;
                };
                first.is_ascii_lowercase()
                    && chars.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
            });
        if !valid {
            return Err(error(
                path,
                format!(
                    "{context}.effects[{index}]: effect label '{text}' must be dot-separated lowercase identifier segments (e.g. 'fs.read')"
                ),
            ));
        }
        if !seen.insert(text.to_string()) {
            return Err(error(
                path,
                format!("{context}.effects repeats label '{text}'"),
            ));
        }
        effects.push(text.to_string());
    }
    Ok(effects)
}

pub(super) fn parse_invocation(
    raw: Option<&Value>,
    path: &Path,
    context: &str,
    exec: ExecSpec,
    kind: NodeKind,
) -> Result<Invocation, CatalogError> {
    let invocation = match raw {
        None => Invocation::Stateless,
        Some(Value::String(text)) => Invocation::parse(text).ok_or_else(|| {
            error(
                path,
                format!("{context}.invocation must be 'stateless' or 'persistent', got '{text}'"),
            )
        })?,
        Some(_) => {
            return Err(error(
                path,
                format!("{context}.invocation must be 'stateless' or 'persistent'"),
            ))
        }
    };
    if invocation == Invocation::Persistent {
        match kind {
            NodeKind::Graph => {
                return Err(error(
                    path,
                    format!(
                        "{context}.invocation: persistent invocation is supported only for script nodes"
                    ),
                ));
            }
            NodeKind::Script => {
                if exec.inputs != 1 || exec.outputs != 1 {
                    return Err(error(
                        path,
                        format!(
                            "{context}.invocation: persistent invocation requires an exec interface of exec {{in: 1, out: 1}} (got {}/{})",
                            exec.inputs, exec.outputs
                        ),
                    ));
                }
            }
            NodeKind::Primitive => {
                if exec.inputs == 0 && exec.outputs == 0 {
                    return Err(error(
                        path,
                        format!(
                            "{context}.invocation: persistent invocation requires an exec interface (nonzero exec pins)"
                        ),
                    ));
                }
            }
        }
    }
    Ok(invocation)
}

pub(super) fn parse_type_constraints(
    raw: Option<&Value>,
    path: &Path,
    context: &str,
    type_params: &[String],
    types: &NominalRegistry,
) -> Result<BTreeMap<String, Vec<String>>, CatalogError> {
    let Some(raw) = raw else {
        return Ok(BTreeMap::new());
    };
    let Some(obj) = raw.as_object() else {
        return Err(error(
            path,
            format!("{context}.typeConstraints must be an object"),
        ));
    };
    let schema = TypeSystemIndex::shared();
    let base_context = types.type_context();
    let mut constraints = BTreeMap::new();
    for (param, raw_values) in obj {
        if !type_params.iter().any(|declared| declared == param) {
            return Err(error(
                path,
                format!(
                    "{context}.typeConstraints: constraint for undeclared type parameter '{param}'"
                ),
            ));
        }
        let Some(values) = raw_values.as_array() else {
            return Err(error(
                path,
                format!("{context}.typeConstraints.{param} must be an array of type strings"),
            ));
        };
        let mut normalized = Vec::with_capacity(values.len());
        for (index, value) in values.iter().enumerate() {
            let Some(text) = value.as_str() else {
                return Err(error(
                    path,
                    format!(
                        "{context}.typeConstraints.{param}[{index}] must be a non-empty string"
                    ),
                ));
            };
            if text.trim().is_empty() {
                return Err(error(
                    path,
                    format!(
                        "{context}.typeConstraints.{param}[{index}] must be a non-empty string"
                    ),
                ));
            }
            let parsed =
                TypeSpec::parse_in_context(text.trim(), schema, &base_context).map_err(|exc| {
                    error(
                        path,
                        format!(
                            "{context}.typeConstraints.{param}[{index}]: {}",
                            exc.message
                        ),
                    )
                })?;
            normalized.push(format_type(&parsed));
        }
        constraints.insert(param.clone(), normalized);
    }
    Ok(constraints)
}
