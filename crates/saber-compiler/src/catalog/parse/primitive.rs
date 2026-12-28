//! Primitive-node contract validation: normalizing catalog pin types and
//! comparing them against the authoritative schema intrinsic contracts.

use super::*;
use saber_schema::{IntrinsicPin, IntrinsicSpec, IntrinsicsIndex};
use saber_wire::{format_type, TypeContext};

fn normalize_contract_type(
    text: &str,
    path: &Path,
    context: &str,
    registry: &NominalRegistry,
    type_params: &[String],
) -> Result<String, CatalogError> {
    let schema = TypeSystemIndex::shared();
    let type_context = registry.type_context_with_params(type_params.iter().cloned());
    let parsed = TypeSpec::parse_in_context(text.trim(), schema, &type_context)
        .map_err(|exc| error(path, format!("{context}: {}", exc.message)))?;
    if parsed.contains_dynamic() {
        return Err(error(
            path,
            format!(
                "{context}: the 'dynamic' pin type is only allowed on non-abstract Python script nodes"
            ),
        ));
    }
    Ok(format_type(&parsed))
}

fn normalize_intrinsic_constraints(intrinsic: &IntrinsicSpec) -> BTreeMap<String, Vec<String>> {
    let schema = TypeSystemIndex::shared();
    let context = TypeContext::with_type_params(intrinsic.type_params.iter().cloned());
    intrinsic
        .type_constraints
        .iter()
        .map(|(param, values)| {
            let normalized = values
                .iter()
                .map(|text| {
                    TypeSpec::parse_in_context(text.trim(), schema, &context)
                        .map(|spec| format_type(&spec))
                        .unwrap_or_else(|_| text.clone())
                })
                .collect();
            (param.clone(), normalized)
        })
        .collect()
}

fn format_canonical_pins(
    pins: &[IntrinsicPin],
    intrinsic: &IntrinsicSpec,
) -> Result<Vec<String>, CatalogError> {
    let schema = TypeSystemIndex::shared();
    let context = TypeContext::with_type_params(intrinsic.type_params.iter().cloned());
    let mut formatted = Vec::with_capacity(pins.len());
    for pin in pins {
        let parsed =
            TypeSpec::parse_in_context(pin.type_name.trim(), schema, &context).map_err(|exc| {
                CatalogError::new(format!(
                    "built-in intrinsic '{}' has invalid schema pin type '{}': {}",
                    intrinsic.intrinsic, pin.type_name, exc.message
                ))
            })?;
        formatted.push(format!("{}: {}", pin.name, format_type(&parsed)));
    }
    Ok(formatted)
}

fn format_project_pins(
    pins: &[PinSpec],
    path: &Path,
    context: &str,
    registry: &NominalRegistry,
    type_params: &[String],
) -> Result<Vec<String>, CatalogError> {
    let mut formatted = Vec::with_capacity(pins.len());
    for (index, pin) in pins.iter().enumerate() {
        let normalized = normalize_contract_type(
            &pin.type_name,
            path,
            &format!("{context}[{index}]"),
            registry,
            type_params,
        )?;
        formatted.push(format!("{}: {}", pin.name, normalized));
    }
    Ok(formatted)
}

#[allow(clippy::too_many_arguments)]
fn compare_primitive_pins(
    node_name: &str,
    side: &str,
    project_pins: &[PinSpec],
    canonical_pins: &[IntrinsicPin],
    intrinsic: &IntrinsicSpec,
    path: &Path,
    registry: &NominalRegistry,
    type_params: &[String],
) -> Result<(), CatalogError> {
    let expected =
        format_canonical_pins(canonical_pins, intrinsic).map_err(|exc| error(path, exc.message))?;
    let actual = format_project_pins(
        project_pins,
        path,
        &format!("nodes.{node_name}.{side}"),
        registry,
        type_params,
    )?;
    if expected.len() != actual.len() {
        return Err(error(
            path,
            format!(
                "nodes.{node_name}: primitive node '{node_name}' intrinsic '{}' contract mismatch: {} expected [{}], got [{}]",
                intrinsic.intrinsic,
                side,
                expected.join(", "),
                actual.join(", ")
            ),
        ));
    }
    for (index, (expected_pin, actual_pin)) in expected.iter().zip(actual.iter()).enumerate() {
        if expected_pin != actual_pin {
            let (expected_name, expected_type) = expected_pin
                .split_once(": ")
                .unwrap_or((expected_pin.as_str(), ""));
            let (actual_name, actual_type) = actual_pin
                .split_once(": ")
                .unwrap_or((actual_pin.as_str(), ""));
            let detail = if expected_name != actual_name {
                format!("{side}[{index}].name: expected '{expected_name}', got '{actual_name}'")
            } else {
                format!("{side}[{index}].type: expected '{expected_type}', got '{actual_type}'")
            };
            return Err(error(
                path,
                format!(
                    "nodes.{node_name}: primitive node '{node_name}' intrinsic '{}' contract mismatch: {}",
                    intrinsic.intrinsic,
                    detail
                ),
            ));
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn validate_primitive_contract(
    node_name: &str,
    context: &str,
    path: &Path,
    intrinsic: &str,
    exec: &ExecSpec,
    inputs: &[PinSpec],
    outputs: &[PinSpec],
    type_params: &[String],
    type_constraints: &BTreeMap<String, Vec<String>>,
    effects: &[String],
    registry: &NominalRegistry,
) -> Result<(), CatalogError> {
    let intrinsics = IntrinsicsIndex::shared();
    let Some(canonical) = intrinsics.get(intrinsic) else {
        return Err(error(
            path,
            format!(
                "{context}: primitive node '{node_name}' references unknown intrinsic '{intrinsic}'"
            ),
        ));
    };
    let mismatch = |detail: String| {
        error(
            path,
            format!(
                "{context}: primitive node '{node_name}' intrinsic '{intrinsic}' contract mismatch: {detail}"
            ),
        )
    };
    if exec.inputs != canonical.exec.inputs || exec.outputs != canonical.exec.outputs {
        return Err(mismatch(format!(
            "exec expected in={}, out={}, got in={}, out={}",
            canonical.exec.inputs, canonical.exec.outputs, exec.inputs, exec.outputs
        )));
    }
    if type_params != canonical.type_params.as_slice() {
        return Err(mismatch(format!(
            "typeParams expected {:?}, got {:?}",
            canonical.type_params, type_params
        )));
    }
    let expected_constraints = normalize_intrinsic_constraints(canonical);
    if type_constraints != &expected_constraints {
        return Err(mismatch(format!(
            "typeConstraints expected {:?}, got {:?}",
            expected_constraints, type_constraints
        )));
    }
    if effects != canonical.effects.as_slice() {
        return Err(mismatch(format!(
            "effects expected {:?}, got {:?}",
            canonical.effects, effects
        )));
    }
    compare_primitive_pins(
        node_name,
        "inputs",
        inputs,
        &canonical.inputs,
        canonical,
        path,
        registry,
        type_params,
    )?;
    compare_primitive_pins(
        node_name,
        "outputs",
        outputs,
        &canonical.outputs,
        canonical,
        path,
        registry,
        type_params,
    )?;
    Ok(())
}
