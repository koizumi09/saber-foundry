//! In-process evaluation of `kind: "primitive"` nodes through the reference
//! floor provider with the frozen logical canonical boundary.
//!
//! Primitives are pure (`exec 0/0`) and never cross a worker boundary. Even
//! so, their inputs are validated/coerced against the declared contract pins
//! using the node catalog's [`NominalRegistry`], and provider outputs are
//! validated against the declared output pins before delivery. This mirrors
//! the boundary rules a byte-encoded worker call would apply.
//!
//! # Runtime type-argument resolution (practical bridge)
//!
//! Frozen Semantics 1.4 requires static monomorphization of generics, which
//! is a later compiler wave. Until then this module resolves the concrete
//! type arguments for generic intrinsics at runtime:
//!
//! 1. Concrete types already present on the node's bound pin types or catalog
//!    contract pins (when a caller/monomorphizer specialized them) win.
//! 2. Otherwise type parameters are inferred from the contract pattern and the
//!    actual canonical input values. `T` in a bare `T` pin takes the runtime
//!    value type; `list<T>`/`map<string, T>` infer `T` from the container's
//!    elements/values (empty or heterogeneous containers fall back to `Value`
//!    for the element type).
//! 3. `value.as<T>` additionally derives an unambiguous target from the
//!    `Value` tag when no concrete pin type exists (`bool`, `int`, `float`,
//!    `string`, `bytes`; `list<Value>` / `map<string, Value>` for containers).
//!    A `null` value is ambiguous and fails with `intrinsic.type_args`.
//!
//! Unresolved or conflicting type arguments produce a structured
//! `invocation` / `intrinsic.type_args` failure with operation blame; they
//! never panic. Full fidelity (including nominal generic targets and
//! compile-time diagnostic timing) awaits static monomorphization.

use std::collections::{BTreeMap, BTreeSet};

use saber_compiler::bind::BoundNode;
use saber_compiler::catalog::NodeSpec;
use saber_schema::{IntrinsicSpec, IntrinsicsIndex, TypeSystemIndex};
use saber_wire::{
    CanonicalValue, FloorProvider, SemanticCategory, SemanticError, TypeContext, TypeSpec,
};
use serde_json::{json, Map as JsonMap, Value as JsonValue};

use crate::error::{ErrorBlame, ErrorCategory, StructuredError};

pub(crate) struct PrimitiveSuccess {
    pub coerced_inputs: Vec<CanonicalValue>,
    pub outputs: Vec<CanonicalValue>,
}

pub(crate) struct PrimitiveFailure {
    pub structured: StructuredError,
    pub original_type: String,
}

impl PrimitiveFailure {
    fn new(structured: StructuredError) -> Self {
        let original_type = match structured.category {
            ErrorCategory::Compile => "NodeCompileError",
            ErrorCategory::Setup => "NodeSetupError",
            ErrorCategory::Boundary => "TypeError",
            ErrorCategory::Invocation => "NodeError",
            ErrorCategory::Protocol => "WorkerProtocolError",
            ErrorCategory::Timeout => "TimeoutError",
            ErrorCategory::Cancelled => "CancelledError",
        }
        .to_string();
        Self {
            structured,
            original_type,
        }
    }
}

pub(crate) fn evaluate_primitive_node(
    node: &BoundNode,
    inputs: &[CanonicalValue],
) -> Result<PrimitiveSuccess, PrimitiveFailure> {
    let Some(contract) = node.definition.as_ref() else {
        let structured = StructuredError::invocation(
            "primitive.contract",
            format!(
                "primitive node '{}' ({}) has no catalog contract definition",
                node.id, node.name
            ),
        )
        .with_blame(ErrorBlame::new(
            "operation",
            node.intrinsic.clone().unwrap_or_else(|| node.name.clone()),
        ));
        return Err(PrimitiveFailure::new(structured));
    };
    let intrinsic = node
        .intrinsic
        .clone()
        .or_else(|| contract.intrinsic.clone())
        .unwrap_or_default();
    let bound_input_types = binding_types_by_ordinal(&node.data_inputs, contract.inputs.len());
    let normal_outputs = node.normal_data_outputs();
    let bound_output_types = binding_types_by_ordinal(&normal_outputs, contract.outputs.len());
    evaluate(
        &node.id,
        contract,
        &intrinsic,
        inputs,
        &bound_input_types,
        &bound_output_types,
    )
}

pub(crate) fn evaluate_primitive_spec(
    spec: &NodeSpec,
    inputs: &[CanonicalValue],
) -> Result<PrimitiveSuccess, PrimitiveFailure> {
    let intrinsic = spec.intrinsic.clone().unwrap_or_default();
    let bound_input_types = vec![None; spec.inputs.len()];
    let bound_output_types = vec![None; spec.outputs.len()];
    evaluate(
        &spec.name,
        spec,
        &intrinsic,
        inputs,
        &bound_input_types,
        &bound_output_types,
    )
}

fn binding_types_by_ordinal(
    bindings: &[saber_compiler::bind::DataPinBinding],
    len: usize,
) -> Vec<Option<String>> {
    let mut types = vec![None; len];
    for binding in bindings {
        if binding.ordinal < types.len() {
            types[binding.ordinal] = Some(binding.type_name.clone());
        }
    }
    types
}

fn evaluate(
    node_id: &str,
    contract: &NodeSpec,
    intrinsic: &str,
    inputs: &[CanonicalValue],
    bound_input_types: &[Option<String>],
    bound_output_types: &[Option<String>],
) -> Result<PrimitiveSuccess, PrimitiveFailure> {
    let intrinsics = IntrinsicsIndex::shared();
    let Some(intrinsic_spec) = intrinsics.get(intrinsic) else {
        let error = SemanticError::invocation(
            "intrinsic.unknown",
            format!("unknown intrinsic '{intrinsic}'"),
        )
        .with_details(json!({"intrinsic": intrinsic}));
        return Err(operation_semantic_failure(intrinsic, &error));
    };

    if inputs.len() != contract.inputs.len() {
        let structured = StructuredError::boundary(
            "type.mismatch",
            format!(
                "primitive '{}' (intrinsic '{}') expects {} input(s), got {}",
                node_id,
                intrinsic,
                contract.inputs.len(),
                inputs.len()
            ),
        )
        .with_blame(ErrorBlame::new("target", node_id))
        .with_details(json!({
            "intrinsic": intrinsic,
            "expectedInputs": contract.inputs.len(),
            "actualInputs": inputs.len(),
        }));
        return Err(PrimitiveFailure::new(structured));
    }

    let type_args = resolve_type_args(
        contract,
        intrinsic,
        intrinsic_spec,
        inputs,
        bound_input_types,
        bound_output_types,
    )?;

    let mut bindings = BTreeMap::new();
    for (param, arg) in intrinsic_spec.type_params.iter().zip(type_args.iter()) {
        bindings.insert(param.clone(), arg.clone());
    }
    let intrinsic_params: BTreeSet<String> = intrinsic_spec
        .type_params
        .iter()
        .cloned()
        .chain(contract.type_params.iter().cloned())
        .collect();

    let mut coerced_inputs = Vec::with_capacity(inputs.len());
    for (index, pin) in contract.inputs.iter().enumerate() {
        let expected = substituted_pin_type(
            node_id,
            contract,
            intrinsic,
            &pin.type_name,
            &bindings,
            &intrinsic_params,
            "input",
        )?;
        let path = format!(
            "input '{}' of primitive '{}' ({})",
            pin.name, node_id, intrinsic
        );
        match contract
            .types
            .coerce_value(&inputs[index], &expected, &path)
        {
            Ok(value) => coerced_inputs.push(value),
            Err(error) => {
                return Err(input_coercion_failure(node_id, intrinsic, &pin.name, error));
            }
        }
    }

    let provider = FloorProvider::new();
    let raw_outputs = match provider.call_with_registry(
        intrinsic,
        &type_args,
        &coerced_inputs,
        &contract.types,
    ) {
        Ok(outputs) => outputs,
        Err(error) => return Err(operation_semantic_failure(intrinsic, &error)),
    };

    if raw_outputs.len() != contract.outputs.len() {
        let structured = StructuredError::boundary(
            "output.type_mismatch",
            format!(
                "primitive '{}' (intrinsic '{}') produced {} output(s) but its contract declares {}",
                node_id,
                intrinsic,
                raw_outputs.len(),
                contract.outputs.len()
            ),
        )
        .with_blame(ErrorBlame::new("source", node_id))
        .with_details(json!({
            "intrinsic": intrinsic,
            "expectedOutputs": contract.outputs.len(),
            "actualOutputs": raw_outputs.len(),
        }));
        return Err(PrimitiveFailure::new(structured));
    }

    let mut outputs = Vec::with_capacity(raw_outputs.len());
    for (index, pin) in contract.outputs.iter().enumerate() {
        let expected = substituted_pin_type(
            node_id,
            contract,
            intrinsic,
            &pin.type_name,
            &bindings,
            &intrinsic_params,
            "output",
        )?;
        let path = format!(
            "output '{}' of primitive '{}' ({})",
            pin.name, node_id, intrinsic
        );
        match contract
            .types
            .coerce_value(&raw_outputs[index], &expected, &path)
        {
            Ok(value) => outputs.push(value),
            Err(error) => {
                return Err(output_coercion_failure(
                    node_id, intrinsic, &pin.name, error,
                ));
            }
        }
    }

    Ok(PrimitiveSuccess {
        coerced_inputs,
        outputs,
    })
}

fn resolve_type_args(
    contract: &NodeSpec,
    intrinsic: &str,
    intrinsic_spec: &IntrinsicSpec,
    inputs: &[CanonicalValue],
    bound_input_types: &[Option<String>],
    bound_output_types: &[Option<String>],
) -> Result<Vec<TypeSpec>, PrimitiveFailure> {
    if intrinsic_spec.type_params.is_empty() {
        return Ok(Vec::new());
    }
    let schema = TypeSystemIndex::shared();
    let intrinsic_context =
        TypeContext::with_type_params(intrinsic_spec.type_params.iter().cloned());
    let param_names: BTreeSet<String> = intrinsic_spec.type_params.iter().cloned().collect();
    let unresolved_names: BTreeSet<String> = param_names
        .iter()
        .cloned()
        .chain(contract.type_params.iter().cloned())
        .collect();

    let input_patterns: Vec<TypeSpec> = intrinsic_spec
        .inputs
        .iter()
        .map(|pin| {
            TypeSpec::parse_in_context(pin.type_name.trim(), schema, &intrinsic_context).map_err(
                |exc| {
                    type_args_failure(
                        intrinsic,
                        format!(
                            "intrinsic '{}' has invalid contract pin type '{}': {}",
                            intrinsic, pin.type_name, exc.message
                        ),
                        json!({"intrinsic": intrinsic, "pin": pin.name, "type": pin.type_name}),
                    )
                },
            )
        })
        .collect::<Result<_, _>>()?;
    let output_patterns: Vec<TypeSpec> = intrinsic_spec
        .outputs
        .iter()
        .map(|pin| {
            TypeSpec::parse_in_context(pin.type_name.trim(), schema, &intrinsic_context).map_err(
                |exc| {
                    type_args_failure(
                        intrinsic,
                        format!(
                            "intrinsic '{}' has invalid contract pin type '{}': {}",
                            intrinsic, pin.type_name, exc.message
                        ),
                        json!({"intrinsic": intrinsic, "pin": pin.name, "type": pin.type_name}),
                    )
                },
            )
        })
        .collect::<Result<_, _>>()?;

    // 1. Prefer concrete types already present on the node's bound pins or
    //    catalog contract pins (specialized by a caller/monomorphizer).
    let mut explicit: BTreeMap<String, TypeSpec> = BTreeMap::new();
    for (index, pattern) in input_patterns.iter().enumerate() {
        let mut actual_texts: Vec<&str> = Vec::new();
        if let Some(Some(text)) = bound_input_types.get(index) {
            actual_texts.push(text.as_str());
        }
        if let Some(pin) = contract.inputs.get(index) {
            actual_texts.push(pin.type_name.as_str());
        }
        for text in actual_texts {
            if let Some(actual) = parse_candidate_type(text, contract) {
                collect_explicit_candidates(
                    pattern,
                    &actual,
                    &param_names,
                    &unresolved_names,
                    intrinsic,
                    &mut explicit,
                )?;
            }
        }
    }
    for (index, pattern) in output_patterns.iter().enumerate() {
        let mut actual_texts: Vec<&str> = Vec::new();
        if let Some(Some(text)) = bound_output_types.get(index) {
            actual_texts.push(text.as_str());
        }
        if let Some(pin) = contract.outputs.get(index) {
            actual_texts.push(pin.type_name.as_str());
        }
        for text in actual_texts {
            if let Some(actual) = parse_candidate_type(text, contract) {
                collect_explicit_candidates(
                    pattern,
                    &actual,
                    &param_names,
                    &unresolved_names,
                    intrinsic,
                    &mut explicit,
                )?;
            }
        }
    }

    let mut resolved = explicit;

    // 2. Infer any remaining type parameters from actual input values paired
    //    with the intrinsic contract patterns.
    if intrinsic_spec
        .type_params
        .iter()
        .any(|param| !resolved.contains_key(param))
    {
        let mut inferred: BTreeMap<String, TypeSpec> = BTreeMap::new();
        for (index, pattern) in input_patterns.iter().enumerate() {
            let Some(value) = inputs.get(index) else {
                continue;
            };
            let mut local: BTreeMap<String, Vec<TypeSpec>> = BTreeMap::new();
            infer_pattern(pattern, value, &param_names, &mut local);
            for (param, candidates) in local {
                if resolved.contains_key(&param) {
                    continue;
                }
                let candidate = collapse_candidates(candidates);
                merge_candidate(&mut inferred, &param, candidate, intrinsic)?;
            }
        }
        for (param, value) in inferred {
            resolved.entry(param).or_insert(value);
        }
    }

    // 3. `value.as<T>` fallback from the dynamic Value tag, then require every
    //    declared type parameter to be resolved.
    for param in &intrinsic_spec.type_params {
        if resolved.contains_key(param) {
            continue;
        }
        if intrinsic == "value.as" {
            let derived = derive_value_as_type(intrinsic, inputs.first())?;
            resolved.insert(param.clone(), derived);
        } else {
            return Err(type_args_failure(
                intrinsic,
                format!(
                    "could not resolve type argument '{}' for intrinsic '{}'; static monomorphization or a concrete pin type is required",
                    param, intrinsic
                ),
                json!({"intrinsic": intrinsic, "typeParam": param}),
            ));
        }
    }

    Ok(intrinsic_spec
        .type_params
        .iter()
        .map(|param| resolved[param].clone())
        .collect())
}

fn parse_candidate_type(text: &str, contract: &NodeSpec) -> Option<TypeSpec> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let schema = TypeSystemIndex::shared();
    TypeSpec::parse_in_context(trimmed, schema, &contract.type_context())
        .or_else(|_| TypeSpec::parse(trimmed))
        .ok()
}

fn is_concrete_type(spec: &TypeSpec, unresolved_names: &BTreeSet<String>) -> bool {
    match spec {
        TypeSpec::Dynamic => false,
        TypeSpec::Nominal { name, args } => {
            if args.is_empty() && unresolved_names.contains(name) {
                return false;
            }
            args.iter()
                .all(|arg| is_concrete_type(arg, unresolved_names))
        }
        TypeSpec::List(item) | TypeSpec::Map(item) => is_concrete_type(item, unresolved_names),
        _ => true,
    }
}

fn collect_explicit_candidates(
    pattern: &TypeSpec,
    actual: &TypeSpec,
    param_names: &BTreeSet<String>,
    unresolved_names: &BTreeSet<String>,
    intrinsic: &str,
    out: &mut BTreeMap<String, TypeSpec>,
) -> Result<(), PrimitiveFailure> {
    match pattern {
        TypeSpec::Nominal { name, args } if args.is_empty() && param_names.contains(name) => {
            if !is_concrete_type(actual, unresolved_names) {
                return Ok(());
            }
            if let Some(existing) = out.get(name) {
                if existing != actual {
                    return Err(type_args_conflict(intrinsic, name, existing, actual));
                }
            } else {
                out.insert(name.clone(), actual.clone());
            }
        }
        TypeSpec::List(pattern_inner) => {
            if let TypeSpec::List(actual_inner) = actual {
                collect_explicit_candidates(
                    pattern_inner,
                    actual_inner,
                    param_names,
                    unresolved_names,
                    intrinsic,
                    out,
                )?;
            }
        }
        TypeSpec::Map(pattern_inner) => {
            if let TypeSpec::Map(actual_inner) = actual {
                collect_explicit_candidates(
                    pattern_inner,
                    actual_inner,
                    param_names,
                    unresolved_names,
                    intrinsic,
                    out,
                )?;
            }
        }
        TypeSpec::Nominal {
            name: pattern_name,
            args: pattern_args,
        } => {
            if let TypeSpec::Nominal {
                name: actual_name,
                args: actual_args,
            } = actual
            {
                if pattern_name == actual_name && pattern_args.len() == actual_args.len() {
                    for (pattern_arg, actual_arg) in pattern_args.iter().zip(actual_args.iter()) {
                        collect_explicit_candidates(
                            pattern_arg,
                            actual_arg,
                            param_names,
                            unresolved_names,
                            intrinsic,
                            out,
                        )?;
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn infer_pattern(
    pattern: &TypeSpec,
    value: &CanonicalValue,
    params: &BTreeSet<String>,
    out: &mut BTreeMap<String, Vec<TypeSpec>>,
) {
    match pattern {
        TypeSpec::Nominal { name, args } if args.is_empty() && params.contains(name) => {
            out.entry(name.clone())
                .or_default()
                .push(infer_value_type(value));
        }
        TypeSpec::List(inner) => {
            if let CanonicalValue::List(items) = value {
                if let Some(param) = bare_param(inner, params) {
                    out.entry(param.to_string())
                        .or_default()
                        .push(common_value_type(items.iter()));
                } else {
                    let inner_params = params_in_spec(inner, params);
                    if inner_params.is_empty() {
                        return;
                    }
                    if items.is_empty() {
                        for param in inner_params {
                            out.entry(param).or_default().push(TypeSpec::Value);
                        }
                    } else {
                        for item in items {
                            infer_pattern(inner, item, params, out);
                        }
                    }
                }
            }
        }
        TypeSpec::Map(inner) => {
            if let CanonicalValue::Map(entries) = value {
                if let Some(param) = bare_param(inner, params) {
                    out.entry(param.to_string())
                        .or_default()
                        .push(common_value_type(entries.values()));
                } else {
                    let inner_params = params_in_spec(inner, params);
                    if inner_params.is_empty() {
                        return;
                    }
                    if entries.is_empty() {
                        for param in inner_params {
                            out.entry(param).or_default().push(TypeSpec::Value);
                        }
                    } else {
                        for item in entries.values() {
                            infer_pattern(inner, item, params, out);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

fn bare_param<'a>(spec: &'a TypeSpec, params: &BTreeSet<String>) -> Option<&'a str> {
    match spec {
        TypeSpec::Nominal { name, args } if args.is_empty() && params.contains(name) => {
            Some(name.as_str())
        }
        _ => None,
    }
}

fn params_in_spec(spec: &TypeSpec, params: &BTreeSet<String>) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    collect_params_in_spec(spec, params, &mut found);
    found
}

fn collect_params_in_spec(
    spec: &TypeSpec,
    params: &BTreeSet<String>,
    found: &mut BTreeSet<String>,
) {
    match spec {
        TypeSpec::Nominal { name, args } => {
            if args.is_empty() && params.contains(name) {
                found.insert(name.clone());
            } else {
                for arg in args {
                    collect_params_in_spec(arg, params, found);
                }
            }
        }
        TypeSpec::List(inner) | TypeSpec::Map(inner) => {
            collect_params_in_spec(inner, params, found);
        }
        _ => {}
    }
}

fn infer_value_type(value: &CanonicalValue) -> TypeSpec {
    match value {
        // Null is only admitted by `Value`, so it carries no more specific type.
        CanonicalValue::Null => TypeSpec::Value,
        CanonicalValue::Bool(_) => TypeSpec::Bool,
        CanonicalValue::Int(_) => TypeSpec::Int,
        CanonicalValue::Float(_) => TypeSpec::Float,
        CanonicalValue::String(_) => TypeSpec::String,
        CanonicalValue::Bytes(_) => TypeSpec::Bytes,
        CanonicalValue::List(items) => TypeSpec::List(Box::new(common_value_type(items.iter()))),
        CanonicalValue::Map(entries) => {
            TypeSpec::Map(Box::new(common_value_type(entries.values())))
        }
    }
}

fn common_value_type<'a>(mut values: impl Iterator<Item = &'a CanonicalValue>) -> TypeSpec {
    let Some(first) = values.next() else {
        return TypeSpec::Value;
    };
    let first_type = infer_value_type(first);
    for value in values {
        if infer_value_type(value) != first_type {
            return TypeSpec::Value;
        }
    }
    first_type
}

fn collapse_candidates(candidates: Vec<TypeSpec>) -> TypeSpec {
    let mut iter = candidates.into_iter();
    let Some(first) = iter.next() else {
        return TypeSpec::Value;
    };
    if iter.all(|candidate| candidate == first) {
        first
    } else {
        TypeSpec::Value
    }
}

fn merge_candidate(
    out: &mut BTreeMap<String, TypeSpec>,
    param: &str,
    candidate: TypeSpec,
    intrinsic: &str,
) -> Result<(), PrimitiveFailure> {
    if let Some(existing) = out.get(param) {
        if existing != &candidate {
            return Err(type_args_conflict(intrinsic, param, existing, &candidate));
        }
    } else {
        out.insert(param.to_string(), candidate);
    }
    Ok(())
}

fn derive_value_as_type(
    intrinsic: &str,
    value: Option<&CanonicalValue>,
) -> Result<TypeSpec, PrimitiveFailure> {
    let Some(value) = value else {
        return Err(type_args_failure(
            intrinsic,
            "value.as<T>: cannot infer type argument T without an input value",
            json!({"intrinsic": intrinsic}),
        ));
    };
    match value {
        CanonicalValue::Null => Err(type_args_failure(
            intrinsic,
            "value.as<T>: cannot infer type argument T from null; declare a concrete target pin type",
            json!({"intrinsic": intrinsic, "actual": "null"}),
        )),
        CanonicalValue::Bool(_) => Ok(TypeSpec::Bool),
        CanonicalValue::Int(_) => Ok(TypeSpec::Int),
        CanonicalValue::Float(_) => Ok(TypeSpec::Float),
        CanonicalValue::String(_) => Ok(TypeSpec::String),
        CanonicalValue::Bytes(_) => Ok(TypeSpec::Bytes),
        CanonicalValue::List(_) => Ok(TypeSpec::List(Box::new(TypeSpec::Value))),
        CanonicalValue::Map(_) => Ok(TypeSpec::Map(Box::new(TypeSpec::Value))),
    }
}

fn substituted_pin_type(
    node_id: &str,
    contract: &NodeSpec,
    intrinsic: &str,
    pin_type: &str,
    bindings: &BTreeMap<String, TypeSpec>,
    param_names: &BTreeSet<String>,
    side: &str,
) -> Result<TypeSpec, PrimitiveFailure> {
    let schema = TypeSystemIndex::shared();
    let parsed = TypeSpec::parse_in_context(pin_type.trim(), schema, &contract.type_context())
        .or_else(|_| TypeSpec::parse(pin_type.trim()))
        .map_err(|exc| {
            let structured = StructuredError::boundary(
                "type.mismatch",
                format!(
                    "primitive '{}' (intrinsic '{}') has invalid declared {} pin type '{}': {}",
                    node_id, intrinsic, side, pin_type, exc.message
                ),
            )
            .with_blame(ErrorBlame::new("target", node_id))
            .with_details(json!({
                "intrinsic": intrinsic,
                "type": pin_type,
                "reason": exc.message,
            }));
            PrimitiveFailure::new(structured)
        })?;
    let substituted = parsed.substitute(bindings);
    if contains_type_params(&substituted, param_names) {
        return Err(type_args_failure(
            intrinsic,
            format!(
                "unresolved type parameter in {} pin type '{}' of intrinsic '{}'",
                side, pin_type, intrinsic
            ),
            json!({"intrinsic": intrinsic, "pinType": pin_type}),
        ));
    }
    Ok(substituted)
}

fn contains_type_params(spec: &TypeSpec, names: &BTreeSet<String>) -> bool {
    match spec {
        TypeSpec::Nominal { name, args } => {
            (args.is_empty() && names.contains(name))
                || args.iter().any(|arg| contains_type_params(arg, names))
        }
        TypeSpec::List(item) | TypeSpec::Map(item) => contains_type_params(item, names),
        _ => false,
    }
}

fn augment_details(
    details: Option<JsonValue>,
    intrinsic: &str,
    pin: Option<&str>,
) -> Option<JsonValue> {
    let mut map = match details {
        Some(JsonValue::Object(map)) => map,
        Some(other) => {
            let mut map = JsonMap::new();
            map.insert("cause".to_string(), other);
            map
        }
        None => JsonMap::new(),
    };
    map.entry("intrinsic".to_string())
        .or_insert_with(|| JsonValue::String(intrinsic.to_string()));
    if let Some(pin) = pin {
        map.entry("pin".to_string())
            .or_insert_with(|| JsonValue::String(pin.to_string()));
    }
    Some(JsonValue::Object(map))
}

fn input_coercion_failure(
    node_id: &str,
    intrinsic: &str,
    pin: &str,
    error: SemanticError,
) -> PrimitiveFailure {
    let blame = ErrorBlame::new("target", node_id).with_pin(pin.to_string());
    let details = augment_details(error.details.as_deref().cloned(), intrinsic, Some(pin));
    let structured = if error.category == SemanticCategory::Boundary {
        StructuredError::boundary("type.mismatch", error.message.clone())
            .with_blame(blame)
            .with_optional_details(details)
    } else {
        StructuredError::from_semantic(&error)
            .with_blame(blame)
            .with_optional_details(details)
    };
    PrimitiveFailure::new(structured)
}

fn output_coercion_failure(
    node_id: &str,
    intrinsic: &str,
    pin: &str,
    error: SemanticError,
) -> PrimitiveFailure {
    let blame = ErrorBlame::new("source", node_id).with_pin(pin.to_string());
    let details = augment_details(error.details.as_deref().cloned(), intrinsic, Some(pin));
    let structured = StructuredError::boundary("output.type_mismatch", error.message.clone())
        .with_blame(blame)
        .with_optional_details(details);
    PrimitiveFailure::new(structured)
}

fn operation_semantic_failure(intrinsic: &str, error: &SemanticError) -> PrimitiveFailure {
    let structured =
        StructuredError::from_semantic_with_blame(error, ErrorBlame::new("operation", intrinsic));
    PrimitiveFailure::new(structured)
}

fn type_args_failure(
    intrinsic: &str,
    message: impl Into<String>,
    details: JsonValue,
) -> PrimitiveFailure {
    let structured = StructuredError::invocation("intrinsic.type_args", message.into())
        .with_blame(ErrorBlame::new("operation", intrinsic))
        .with_details(details);
    PrimitiveFailure::new(structured)
}

fn type_args_conflict(
    intrinsic: &str,
    param: &str,
    existing: &TypeSpec,
    other: &TypeSpec,
) -> PrimitiveFailure {
    type_args_failure(
        intrinsic,
        format!(
            "conflicting type arguments for '{}' in intrinsic '{}': {} vs {}",
            param,
            intrinsic,
            saber_wire::format_type(existing),
            saber_wire::format_type(other)
        ),
        json!({
            "intrinsic": intrinsic,
            "typeParam": param,
            "first": saber_wire::format_type(existing),
            "second": saber_wire::format_type(other),
        }),
    )
}
