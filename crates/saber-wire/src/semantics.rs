//! Canonical floor primitive semantics and provider.
//!
//! This module implements every built-in intrinsic contract from
//! `schema/intrinsics.json` (`saber_schema::IntrinsicsIndex::shared()`) with
//! the frozen behavior of Frozen Semantics 1.2.
//!
//! # Stable semantics error code registry
//!
//! All floor-operation failures use category `invocation` (structural input
//! contract mismatches use `type.mismatch`, which may be reported as
//! `boundary` when surfaced at a worker boundary):
//!
//! | code | meaning |
//! |---|---|
//! | `int.overflow` | checked integer add/sub/mul overflow, or `MIN / -1` |
//! | `int.div_zero` | integer division/modulo by zero |
//! | `float.non_finite` | non-finite float input or operation result |
//! | `float.range` | `float.to_int` result outside signed 64-bit range |
//! | `bounds` | strict string/bytes slice, bytes get/push bounds failures |
//! | `string.codepoint` | invalid Unicode scalar value for `string.from_codepoint` |
//! | `bytes.utf8` | bytes not valid UTF-8 for `bytes.to_string` |
//! | `list.index` | `list.get` / `list.set` index out of bounds |
//! | `map.missing_key` | `map.get` missing key |
//! | `value.cast` | checked `value.as<T>` mismatch (with expected/actual) |
//! | `type.mismatch` | argument count or canonical input type mismatch |
//! | `intrinsic.unknown` | intrinsic id not in the built-in catalog |
//! | `intrinsic.unimplemented` | catalog entry with no floor implementation |
//!
//! No input can panic: checks are explicit, checked arithmetic is used, and
//! extreme values (overflow, NaN/Inf, negative/reversed/oversized bounds)
//! return structured [`SemanticError`] values.

use std::collections::BTreeMap;

use saber_schema::IntrinsicsIndex;

use crate::canonical::CanonicalValue;
use crate::error::SemanticError;
use crate::nominal::{checked_cast, NominalRegistry, NominalType};
use crate::types::{format_type, TypeContext, TypeSpec};

pub trait IntrinsicProvider {
    fn call(
        &self,
        intrinsic: &str,
        type_args: &[TypeSpec],
        inputs: &[CanonicalValue],
    ) -> Result<Vec<CanonicalValue>, SemanticError>;
}

/// Reference floor provider implementing all 40 built-in intrinsics.
#[derive(Debug, Clone, Copy, Default)]
pub struct FloorProvider;

impl FloorProvider {
    pub fn new() -> Self {
        Self
    }

    /// Call an intrinsic using a nominal registry for nominal input types and
    /// `value.as<T>` checked casts.
    pub fn call_with_registry(
        &self,
        intrinsic: &str,
        type_args: &[TypeSpec],
        inputs: &[CanonicalValue],
        registry: &NominalRegistry,
    ) -> Result<Vec<CanonicalValue>, SemanticError> {
        self.call_inner(intrinsic, type_args, inputs, Some(registry))
    }

    fn call_inner(
        &self,
        intrinsic: &str,
        type_args: &[TypeSpec],
        inputs: &[CanonicalValue],
        registry: Option<&NominalRegistry>,
    ) -> Result<Vec<CanonicalValue>, SemanticError> {
        let intrinsics = IntrinsicsIndex::shared();
        let Some(spec) = intrinsics.get(intrinsic) else {
            return Err(SemanticError::invocation(
                "intrinsic.unknown",
                format!("unknown intrinsic '{intrinsic}'"),
            )
            .with_details(serde_json::json!({"intrinsic": intrinsic})));
        };
        if spec.type_params.len() != type_args.len() {
            return Err(SemanticError::invocation(
                "type.mismatch",
                format!(
                    "intrinsic '{intrinsic}' expects {} type argument(s), got {}",
                    spec.type_params.len(),
                    type_args.len()
                ),
            )
            .with_details(serde_json::json!({
                "intrinsic": intrinsic,
                "expectedTypeArgs": spec.type_params.len(),
                "actualTypeArgs": type_args.len(),
            })));
        }
        if spec.inputs.len() != inputs.len() {
            return Err(SemanticError::invocation(
                "type.mismatch",
                format!(
                    "intrinsic '{intrinsic}' expects {} input(s), got {}",
                    spec.inputs.len(),
                    inputs.len()
                ),
            )
            .with_details(serde_json::json!({
                "intrinsic": intrinsic,
                "expectedInputs": spec.inputs.len(),
                "actualInputs": inputs.len(),
            })));
        }

        let fallback_registry;
        let registry_ref = match registry {
            Some(registry) => registry,
            None => {
                fallback_registry = NominalRegistry::new();
                &fallback_registry
            }
        };

        let context = TypeContext::with_type_params(spec.type_params.iter().cloned());
        let mut bindings = BTreeMap::new();
        for (param, arg) in spec.type_params.iter().zip(type_args.iter()) {
            bindings.insert(param.clone(), arg.clone());
        }
        let mut coerced = Vec::with_capacity(inputs.len());
        for (pin, value) in spec.inputs.iter().zip(inputs.iter()) {
            let pattern = TypeSpec::parse_in_context(&pin.type_name, registry_schema(), &context)
                .map_err(|error| {
                SemanticError::invocation(
                    "type.mismatch",
                    format!(
                        "intrinsic '{intrinsic}' contract pin '{}' has invalid type '{}': {}",
                        pin.name, pin.type_name, error.message
                    ),
                )
            })?;
            let expected = pattern.substitute(&bindings);
            let coerced_value = registry_ref
                .coerce_value(
                    value,
                    &expected,
                    &format!("intrinsic '{intrinsic}' input '{}'", pin.name),
                )
                .map_err(|error| {
                    let mut error = error;
                    if let Some(serde_json::Value::Object(details)) = error.details.as_deref_mut() {
                        details.insert(
                            "intrinsic".to_string(),
                            serde_json::Value::String(intrinsic.to_string()),
                        );
                        details.insert(
                            "pin".to_string(),
                            serde_json::Value::String(pin.name.clone()),
                        );
                    }
                    error
                })?;
            coerced.push(coerced_value);
        }

        match intrinsic {
            "bool.not" => {
                let value = as_bool(&coerced[0], intrinsic, 0)?;
                Ok(vec![CanonicalValue::Bool(!value)])
            }
            "bool.and" => {
                let left = as_bool(&coerced[0], intrinsic, 0)?;
                let right = as_bool(&coerced[1], intrinsic, 1)?;
                Ok(vec![CanonicalValue::Bool(left && right)])
            }
            "bool.or" => {
                let left = as_bool(&coerced[0], intrinsic, 0)?;
                let right = as_bool(&coerced[1], intrinsic, 1)?;
                Ok(vec![CanonicalValue::Bool(left || right)])
            }
            "int.add" => {
                let x = as_int(&coerced[0], intrinsic, 0)?;
                let y = as_int(&coerced[1], intrinsic, 1)?;
                let result = x.checked_add(y).ok_or_else(|| {
                    SemanticError::invocation(
                        "int.overflow",
                        format!("int.add: {x} + {y} overflows signed 64-bit int"),
                    )
                    .with_details(serde_json::json!({"intrinsic": intrinsic, "x": x, "y": y}))
                })?;
                Ok(vec![CanonicalValue::Int(result)])
            }
            "int.sub" => {
                let x = as_int(&coerced[0], intrinsic, 0)?;
                let y = as_int(&coerced[1], intrinsic, 1)?;
                let result = x.checked_sub(y).ok_or_else(|| {
                    SemanticError::invocation(
                        "int.overflow",
                        format!("int.sub: {x} - {y} overflows signed 64-bit int"),
                    )
                    .with_details(serde_json::json!({"intrinsic": intrinsic, "x": x, "y": y}))
                })?;
                Ok(vec![CanonicalValue::Int(result)])
            }
            "int.mul" => {
                let x = as_int(&coerced[0], intrinsic, 0)?;
                let y = as_int(&coerced[1], intrinsic, 1)?;
                let result = x.checked_mul(y).ok_or_else(|| {
                    SemanticError::invocation(
                        "int.overflow",
                        format!("int.mul: {x} * {y} overflows signed 64-bit int"),
                    )
                    .with_details(serde_json::json!({"intrinsic": intrinsic, "x": x, "y": y}))
                })?;
                Ok(vec![CanonicalValue::Int(result)])
            }
            "int.div" => {
                let x = as_int(&coerced[0], intrinsic, 0)?;
                let y = as_int(&coerced[1], intrinsic, 1)?;
                if y == 0 {
                    return Err(SemanticError::invocation(
                        "int.div_zero",
                        "int.div: division by zero",
                    )
                    .with_details(serde_json::json!({"intrinsic": intrinsic, "x": x, "y": y})));
                }
                if x == i64::MIN && y == -1 {
                    return Err(SemanticError::invocation(
                        "int.overflow",
                        "int.div: i64::MIN / -1 overflows signed 64-bit int",
                    )
                    .with_details(serde_json::json!({"intrinsic": intrinsic, "x": x, "y": y})));
                }
                Ok(vec![CanonicalValue::Int(x / y)])
            }
            "int.mod" => {
                let x = as_int(&coerced[0], intrinsic, 0)?;
                let y = as_int(&coerced[1], intrinsic, 1)?;
                if y == 0 {
                    return Err(SemanticError::invocation(
                        "int.div_zero",
                        "int.mod: remainder by zero",
                    )
                    .with_details(serde_json::json!({"intrinsic": intrinsic, "x": x, "y": y})));
                }
                // i64::MIN % -1 is mathematically 0; avoid Rust's overflow trap.
                if y == -1 {
                    return Ok(vec![CanonicalValue::Int(0)]);
                }
                Ok(vec![CanonicalValue::Int(x % y)])
            }
            "int.to_float" => {
                let value = as_int(&coerced[0], intrinsic, 0)?;
                Ok(vec![CanonicalValue::Float(value as f64)])
            }
            "float.add" => float_op(&coerced, intrinsic, |x, y| x + y),
            "float.sub" => float_op(&coerced, intrinsic, |x, y| x - y),
            "float.mul" => float_op(&coerced, intrinsic, |x, y| x * y),
            "float.div" => float_op(&coerced, intrinsic, |x, y| x / y),
            "float.to_int" => {
                let value = as_float(&coerced[0], intrinsic, 0)?;
                if !value.is_finite() {
                    return Err(SemanticError::invocation(
                        "float.non_finite",
                        format!("float.to_int: non-finite input {value:?}"),
                    )
                    .with_details(serde_json::json!({"intrinsic": intrinsic})));
                }
                let truncated = value.trunc();
                if truncated == 0.0 {
                    return Ok(vec![CanonicalValue::Int(0)]);
                }
                let min = i64::MIN as f64;
                let max_exclusive = 9223372036854775808.0_f64; // 2^63
                if !(truncated >= min && truncated < max_exclusive) {
                    return Err(SemanticError::invocation(
                        "float.range",
                        format!("float.to_int: {value} is outside signed 64-bit int range"),
                    )
                    .with_details(serde_json::json!({"intrinsic": intrinsic, "value": value})));
                }
                Ok(vec![CanonicalValue::Int(truncated as i64)])
            }
            "string.length" => {
                let text = as_string(&coerced[0], intrinsic, 0)?;
                Ok(vec![CanonicalValue::Int(text.chars().count() as i64)])
            }
            "string.concat" => {
                let left = as_string(&coerced[0], intrinsic, 0)?;
                let right = as_string(&coerced[1], intrinsic, 1)?;
                Ok(vec![CanonicalValue::String(format!("{left}{right}"))])
            }
            "string.slice" => {
                let text = as_string(&coerced[0], intrinsic, 0)?;
                let start = as_int(&coerced[1], intrinsic, 1)?;
                let end = as_int(&coerced[2], intrinsic, 2)?;
                let length = text.chars().count();
                check_slice_bounds(intrinsic, start, end, length)?;
                let sliced: String = text
                    .chars()
                    .skip(start as usize)
                    .take((end - start) as usize)
                    .collect();
                Ok(vec![CanonicalValue::String(sliced)])
            }
            "string.from_codepoint" => {
                let codepoint = as_int(&coerced[0], intrinsic, 0)?;
                let valid =
                    (0..=0x10FFFF).contains(&codepoint) && !(0xD800..=0xDFFF).contains(&codepoint);
                if !valid {
                    return Err(SemanticError::invocation(
                        "string.codepoint",
                        format!("string.from_codepoint: {codepoint} is not a Unicode scalar value"),
                    )
                    .with_details(
                        serde_json::json!({"intrinsic": intrinsic, "codepoint": codepoint}),
                    ));
                }
                let ch = char::from_u32(codepoint as u32).ok_or_else(|| {
                    SemanticError::invocation(
                        "string.codepoint",
                        format!("string.from_codepoint: {codepoint} is not a Unicode scalar value"),
                    )
                    .with_details(
                        serde_json::json!({"intrinsic": intrinsic, "codepoint": codepoint}),
                    )
                })?;
                Ok(vec![CanonicalValue::String(ch.to_string())])
            }
            "string.to_bytes" => {
                let text = as_string(&coerced[0], intrinsic, 0)?;
                Ok(vec![CanonicalValue::Bytes(text.into_bytes())])
            }
            "bytes.to_string" => {
                let bytes = as_bytes(&coerced[0], intrinsic, 0)?;
                let text = String::from_utf8(bytes).map_err(|error| {
                    SemanticError::invocation(
                        "bytes.utf8",
                        format!("bytes.to_string: invalid UTF-8: {error}"),
                    )
                    .with_details(serde_json::json!({"intrinsic": intrinsic}))
                })?;
                Ok(vec![CanonicalValue::String(text)])
            }
            "bytes.length" => {
                let bytes = as_bytes(&coerced[0], intrinsic, 0)?;
                Ok(vec![CanonicalValue::Int(bytes.len() as i64)])
            }
            "bytes.concat" => {
                let mut left = as_bytes(&coerced[0], intrinsic, 0)?;
                let right = as_bytes(&coerced[1], intrinsic, 1)?;
                left.extend_from_slice(&right);
                Ok(vec![CanonicalValue::Bytes(left)])
            }
            "bytes.slice" => {
                let bytes = as_bytes(&coerced[0], intrinsic, 0)?;
                let start = as_int(&coerced[1], intrinsic, 1)?;
                let end = as_int(&coerced[2], intrinsic, 2)?;
                let length = bytes.len();
                check_slice_bounds(intrinsic, start, end, length)?;
                Ok(vec![CanonicalValue::Bytes(
                    bytes[start as usize..end as usize].to_vec(),
                )])
            }
            "bytes.get" => {
                let bytes = as_bytes(&coerced[0], intrinsic, 0)?;
                let index = as_int(&coerced[1], intrinsic, 1)?;
                if index < 0 || (index as u64) >= bytes.len() as u64 {
                    return Err(bounds_error(
                        intrinsic,
                        format!(
                            "bytes.get: index {index} out of bounds for length {}",
                            bytes.len()
                        ),
                        serde_json::json!({"index": index, "length": bytes.len()}),
                    ));
                }
                Ok(vec![CanonicalValue::Int(bytes[index as usize] as i64)])
            }
            "bytes.push" => {
                let mut bytes = as_bytes(&coerced[0], intrinsic, 0)?;
                let byte = as_int(&coerced[1], intrinsic, 1)?;
                if !(0..=255).contains(&byte) {
                    return Err(bounds_error(
                        intrinsic,
                        format!("bytes.push: byte {byte} out of range 0..=255"),
                        serde_json::json!({"byte": byte}),
                    ));
                }
                bytes.push(byte as u8);
                Ok(vec![CanonicalValue::Bytes(bytes)])
            }
            "list.length" => {
                let items = as_list(&coerced[0], intrinsic, 0)?;
                Ok(vec![CanonicalValue::Int(items.len() as i64)])
            }
            "list.get" => {
                let items = as_list(&coerced[0], intrinsic, 0)?;
                let index = as_int(&coerced[1], intrinsic, 1)?;
                if index < 0 || (index as u64) >= items.len() as u64 {
                    return Err(SemanticError::invocation(
                        "list.index",
                        format!(
                            "list.get: index {index} out of bounds for length {}",
                            items.len()
                        ),
                    )
                    .with_details(serde_json::json!({
                        "intrinsic": intrinsic,
                        "index": index,
                        "length": items.len(),
                    })));
                }
                Ok(vec![items[index as usize].clone()])
            }
            "list.set" => {
                let mut items = as_list(&coerced[0], intrinsic, 0)?;
                let index = as_int(&coerced[1], intrinsic, 1)?;
                if index < 0 || (index as u64) >= items.len() as u64 {
                    return Err(SemanticError::invocation(
                        "list.index",
                        format!(
                            "list.set: index {index} out of bounds for length {}",
                            items.len()
                        ),
                    )
                    .with_details(serde_json::json!({
                        "intrinsic": intrinsic,
                        "index": index,
                        "length": items.len(),
                    })));
                }
                items[index as usize] = coerced[2].clone();
                Ok(vec![CanonicalValue::List(items)])
            }
            "list.push" => {
                let mut items = as_list(&coerced[0], intrinsic, 0)?;
                items.push(coerced[1].clone());
                Ok(vec![CanonicalValue::List(items)])
            }
            "map.length" => {
                let entries = as_map(&coerced[0], intrinsic, 0)?;
                Ok(vec![CanonicalValue::Int(entries.len() as i64)])
            }
            "map.get" => {
                let entries = as_map(&coerced[0], intrinsic, 0)?;
                let key = as_string(&coerced[1], intrinsic, 1)?;
                let value = entries.get(&key).ok_or_else(|| {
                    SemanticError::invocation(
                        "map.missing_key",
                        format!("map.get: missing key {key:?}"),
                    )
                    .with_details(serde_json::json!({"intrinsic": intrinsic, "key": key}))
                })?;
                Ok(vec![value.clone()])
            }
            "map.has" => {
                let entries = as_map(&coerced[0], intrinsic, 0)?;
                let key = as_string(&coerced[1], intrinsic, 1)?;
                Ok(vec![CanonicalValue::Bool(entries.contains_key(&key))])
            }
            "map.set" => {
                let mut entries = as_map(&coerced[0], intrinsic, 0)?;
                let key = as_string(&coerced[1], intrinsic, 1)?;
                entries.insert(key, coerced[2].clone());
                Ok(vec![CanonicalValue::Map(entries)])
            }
            "map.remove" => {
                let mut entries = as_map(&coerced[0], intrinsic, 0)?;
                let key = as_string(&coerced[1], intrinsic, 1)?;
                entries.remove(&key);
                Ok(vec![CanonicalValue::Map(entries)])
            }
            "map.keys" => {
                let entries = as_map(&coerced[0], intrinsic, 0)?;
                let mut keys: Vec<&String> = entries.keys().collect();
                keys.sort();
                Ok(vec![CanonicalValue::List(
                    keys.into_iter()
                        .map(|key| CanonicalValue::String(key.clone()))
                        .collect(),
                )])
            }
            "value.of" => {
                // Input was already coerced to T at the logical boundary;
                // Null is admitted only when T is Value.
                Ok(vec![coerced[0].clone()])
            }
            "value.tag" => {
                let tag = coerced[0].tag();
                Ok(vec![CanonicalValue::String(tag.to_string())])
            }
            "value.as" => {
                let target = &type_args[0];
                let result = checked_cast(
                    &coerced[0],
                    target,
                    registry_ref,
                    &format!("value.as<{}>", format_type(target)),
                )?;
                Ok(vec![result])
            }
            "equal" => {
                let equal = values_equal(&coerced[0], &coerced[1]);
                Ok(vec![CanonicalValue::Bool(equal)])
            }
            "less" => {
                // Resolve transparent top-level nominal aliases first so an
                // alias such as `Score = int` behaves exactly like `less<int>`.
                let target = resolve_top_level_alias(registry_ref, &type_args[0], intrinsic)?;
                if !matches!(
                    target,
                    TypeSpec::Int | TypeSpec::Float | TypeSpec::String | TypeSpec::Bytes
                ) {
                    return Err(SemanticError::invocation(
                        "type.mismatch",
                        format!(
                            "less<T> supports only int, float, string, and bytes; got {}",
                            format_type(&target)
                        ),
                    )
                    .with_details(serde_json::json!({
                        "intrinsic": intrinsic,
                        "expected": ["int", "float", "string", "bytes"],
                        "actual": format_type(&target),
                    })));
                }
                let less = match (&coerced[0], &coerced[1]) {
                    (CanonicalValue::Int(left), CanonicalValue::Int(right)) => left < right,
                    (CanonicalValue::Float(left), CanonicalValue::Float(right)) => left < right,
                    (CanonicalValue::String(left), CanonicalValue::String(right)) => left < right,
                    (CanonicalValue::Bytes(left), CanonicalValue::Bytes(right)) => left < right,
                    (left, right) => {
                        return Err(SemanticError::invocation(
                            "type.mismatch",
                            format!(
                                "less<{}>: cannot order {} and {}",
                                format_type(&target),
                                left.tag(),
                                right.tag()
                            ),
                        ))
                    }
                };
                Ok(vec![CanonicalValue::Bool(less)])
            }
            other => Err(SemanticError::invocation(
                "intrinsic.unimplemented",
                format!("intrinsic '{other}' has no floor implementation"),
            )
            .with_details(serde_json::json!({"intrinsic": other}))),
        }
    }
}

impl IntrinsicProvider for FloorProvider {
    fn call(
        &self,
        intrinsic: &str,
        type_args: &[TypeSpec],
        inputs: &[CanonicalValue],
    ) -> Result<Vec<CanonicalValue>, SemanticError> {
        self.call_inner(intrinsic, type_args, inputs, None)
    }
}

fn registry_schema() -> &'static saber_schema::TypeSystemIndex {
    saber_schema::TypeSystemIndex::shared()
}

/// Resolve transparent top-level nominal aliases (with generic substitution)
/// until a non-alias type remains. Prelude and unknown nominal types are
/// returned unchanged.
fn resolve_top_level_alias(
    registry: &NominalRegistry,
    spec: &TypeSpec,
    intrinsic: &str,
) -> Result<TypeSpec, SemanticError> {
    let mut current = spec.clone();
    let mut seen: Vec<String> = Vec::new();
    loop {
        let TypeSpec::Nominal { name, args } = &current else {
            return Ok(current);
        };
        if matches!(name.as_str(), "Value" | "Result" | "Error") {
            return Ok(current);
        }
        let Some(entry) = registry.get(name) else {
            return Ok(current);
        };
        let NominalType::Alias(target) = &entry.decl else {
            return Ok(current);
        };
        if seen.iter().any(|seen_name| seen_name == name) {
            return Err(SemanticError::invocation(
                "type.mismatch",
                format!(
                    "{intrinsic}<{}>: recursive nominal alias cycle involving '{name}'",
                    format_type(spec)
                ),
            )
            .with_details(serde_json::json!({
                "intrinsic": intrinsic,
                "actual": format_type(spec),
            })));
        }
        if entry.type_params.len() != args.len() {
            return Err(SemanticError::invocation(
                "type.mismatch",
                format!(
                    "{intrinsic}<{}>: nominal type '{}' expects {} type argument(s), got {}",
                    format_type(spec),
                    name,
                    entry.type_params.len(),
                    args.len()
                ),
            )
            .with_details(serde_json::json!({
                "intrinsic": intrinsic,
                "actual": format_type(spec),
            })));
        }
        seen.push(name.clone());
        let bindings: BTreeMap<String, TypeSpec> = entry
            .type_params
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        current = target.substitute(&bindings);
    }
}

fn float_op(
    inputs: &[CanonicalValue],
    intrinsic: &str,
    operation: impl FnOnce(f64, f64) -> f64,
) -> Result<Vec<CanonicalValue>, SemanticError> {
    let x = as_float(&inputs[0], intrinsic, 0)?;
    let y = as_float(&inputs[1], intrinsic, 1)?;
    if !x.is_finite() || !y.is_finite() {
        return Err(SemanticError::invocation(
            "float.non_finite",
            format!("{intrinsic}: non-finite input"),
        )
        .with_details(serde_json::json!({"intrinsic": intrinsic})));
    }
    let result = operation(x, y);
    if !result.is_finite() {
        return Err(SemanticError::invocation(
            "float.non_finite",
            format!("{intrinsic}: result is non-finite ({result:?})"),
        )
        .with_details(serde_json::json!({"intrinsic": intrinsic, "x": x, "y": y})));
    }
    Ok(vec![CanonicalValue::Float(result)])
}

fn check_slice_bounds(
    intrinsic: &str,
    start: i64,
    end: i64,
    length: usize,
) -> Result<(), SemanticError> {
    let valid = start >= 0 && end >= 0 && start <= end && (end as u64) <= length as u64;
    if !valid {
        return Err(bounds_error(
            intrinsic,
            format!("{intrinsic}: invalid slice [{start}, {end}) for length {length}"),
            serde_json::json!({"start": start, "end": end, "length": length}),
        ));
    }
    Ok(())
}

fn bounds_error(intrinsic: &str, message: String, mut details: serde_json::Value) -> SemanticError {
    if let serde_json::Value::Object(map) = &mut details {
        map.insert(
            "intrinsic".to_string(),
            serde_json::Value::String(intrinsic.to_string()),
        );
    }
    SemanticError::invocation("bounds", message).with_details(details)
}

fn type_mismatch(
    intrinsic: &str,
    index: usize,
    expected: &str,
    value: &CanonicalValue,
) -> SemanticError {
    SemanticError::invocation(
        "type.mismatch",
        format!(
            "{intrinsic}: input {index} expects {expected}, got {}",
            value.tag()
        ),
    )
    .with_details(serde_json::json!({
        "intrinsic": intrinsic,
        "index": index,
        "expected": expected,
        "actual": value.tag(),
    }))
}

fn as_bool(value: &CanonicalValue, intrinsic: &str, index: usize) -> Result<bool, SemanticError> {
    match value {
        CanonicalValue::Bool(value) => Ok(*value),
        other => Err(type_mismatch(intrinsic, index, "bool", other)),
    }
}

fn as_int(value: &CanonicalValue, intrinsic: &str, index: usize) -> Result<i64, SemanticError> {
    match value {
        CanonicalValue::Int(value) => Ok(*value),
        other => Err(type_mismatch(intrinsic, index, "int", other)),
    }
}

fn as_float(value: &CanonicalValue, intrinsic: &str, index: usize) -> Result<f64, SemanticError> {
    match value {
        CanonicalValue::Float(value) => Ok(*value),
        CanonicalValue::Int(value) => Ok(*value as f64),
        other => Err(type_mismatch(intrinsic, index, "float", other)),
    }
}

fn as_string(
    value: &CanonicalValue,
    intrinsic: &str,
    index: usize,
) -> Result<String, SemanticError> {
    match value {
        CanonicalValue::String(value) => Ok(value.clone()),
        other => Err(type_mismatch(intrinsic, index, "string", other)),
    }
}

fn as_bytes(
    value: &CanonicalValue,
    intrinsic: &str,
    index: usize,
) -> Result<Vec<u8>, SemanticError> {
    match value {
        CanonicalValue::Bytes(value) => Ok(value.clone()),
        other => Err(type_mismatch(intrinsic, index, "bytes", other)),
    }
}

fn as_list(
    value: &CanonicalValue,
    intrinsic: &str,
    index: usize,
) -> Result<Vec<CanonicalValue>, SemanticError> {
    match value {
        CanonicalValue::List(value) => Ok(value.clone()),
        other => Err(type_mismatch(intrinsic, index, "list", other)),
    }
}

fn as_map(
    value: &CanonicalValue,
    intrinsic: &str,
    index: usize,
) -> Result<BTreeMap<String, CanonicalValue>, SemanticError> {
    match value {
        CanonicalValue::Map(value) => Ok(value.clone()),
        other => Err(type_mismatch(intrinsic, index, "map", other)),
    }
}

/// Deep, strict structural equality (`bool != int`, `int != float`).
pub fn values_equal(left: &CanonicalValue, right: &CanonicalValue) -> bool {
    match (left, right) {
        (CanonicalValue::Null, CanonicalValue::Null) => true,
        (CanonicalValue::Bool(left), CanonicalValue::Bool(right)) => left == right,
        (CanonicalValue::Int(left), CanonicalValue::Int(right)) => left == right,
        (CanonicalValue::Float(left), CanonicalValue::Float(right)) => left == right,
        (CanonicalValue::String(left), CanonicalValue::String(right)) => left == right,
        (CanonicalValue::Bytes(left), CanonicalValue::Bytes(right)) => left == right,
        (CanonicalValue::List(left), CanonicalValue::List(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right.iter())
                    .all(|(left, right)| values_equal(left, right))
        }
        (CanonicalValue::Map(left), CanonicalValue::Map(right)) => {
            left.len() == right.len()
                && left.iter().all(|(key, left_value)| {
                    right
                        .get(key)
                        .map(|right_value| values_equal(left_value, right_value))
                        .unwrap_or(false)
                })
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nominal::NominalType;
    use crate::types::ValueClass;

    fn call(
        intrinsic: &str,
        type_args: &[TypeSpec],
        inputs: &[CanonicalValue],
    ) -> Result<Vec<CanonicalValue>, SemanticError> {
        FloorProvider::call(&FloorProvider, intrinsic, type_args, inputs)
    }

    fn call_ok(
        intrinsic: &str,
        type_args: &[TypeSpec],
        inputs: &[CanonicalValue],
    ) -> Vec<CanonicalValue> {
        call(intrinsic, type_args, inputs)
            .unwrap_or_else(|error| panic!("{intrinsic} failed: {error}"))
    }

    fn int(value: i64) -> CanonicalValue {
        CanonicalValue::Int(value)
    }

    fn float(value: f64) -> CanonicalValue {
        CanonicalValue::Float(value)
    }

    fn string(value: &str) -> CanonicalValue {
        CanonicalValue::String(value.to_string())
    }

    fn bytes(value: &[u8]) -> CanonicalValue {
        CanonicalValue::Bytes(value.to_vec())
    }

    fn list(items: Vec<CanonicalValue>) -> CanonicalValue {
        CanonicalValue::List(items)
    }

    fn map(entries: &[(&str, CanonicalValue)]) -> CanonicalValue {
        CanonicalValue::Map(
            entries
                .iter()
                .map(|(key, value)| (key.to_string(), value.clone()))
                .collect(),
        )
    }

    #[test]
    fn catalog_covers_all_40_intrinsics() {
        let provider = FloorProvider;
        let intrinsics = IntrinsicsIndex::shared();
        assert_eq!(intrinsics.all().len(), 40);
        // Every intrinsic should be recognized (not intrinsic.unknown) and
        // its missing-argument path should be a structured error, not panic.
        for spec in intrinsics.all() {
            let type_args: Vec<TypeSpec> = spec.type_params.iter().map(|_| TypeSpec::Int).collect();
            let err = provider.call(&spec.intrinsic, &type_args, &[]).unwrap_err();
            assert_ne!(err.code, "intrinsic.unknown", "{} missing", spec.intrinsic);
            assert_ne!(
                err.code, "intrinsic.unimplemented",
                "{} unimplemented",
                spec.intrinsic
            );
        }
    }

    #[test]
    fn bool_ops() {
        let t = TypeSpec::Bool;
        assert_eq!(
            call_ok("bool.not", &[], &[CanonicalValue::Bool(true)]),
            vec![CanonicalValue::Bool(false)]
        );
        assert_eq!(
            call_ok("bool.not", &[], &[CanonicalValue::Bool(false)]),
            vec![CanonicalValue::Bool(true)]
        );
        assert_eq!(
            call_ok(
                "bool.and",
                &[],
                &[CanonicalValue::Bool(true), CanonicalValue::Bool(false)]
            ),
            vec![CanonicalValue::Bool(false)]
        );
        assert_eq!(
            call_ok(
                "bool.or",
                &[],
                &[CanonicalValue::Bool(false), CanonicalValue::Bool(true)]
            ),
            vec![CanonicalValue::Bool(true)]
        );
        let err = call("bool.not", &[], &[int(1)]).unwrap_err();
        assert_eq!(err.code, "type.mismatch");
        let _ = t;
    }

    #[test]
    fn int_arithmetic_and_overflow() {
        let cases = [
            ("int.add", 2, 3, 5),
            ("int.add", -2, -3, -5),
            ("int.add", i64::MAX, 1, i64::MIN), // overflow expected separately
        ];
        assert_eq!(call_ok("int.add", &[], &[int(2), int(3)]), vec![int(5)]);
        assert_eq!(call_ok("int.sub", &[], &[int(2), int(5)]), vec![int(-3)]);
        assert_eq!(call_ok("int.mul", &[], &[int(-4), int(7)]), vec![int(-28)]);
        assert_eq!(
            call_ok("int.add", &[], &[int(i64::MAX), int(0)]),
            vec![int(i64::MAX)]
        );
        assert_eq!(
            call_ok("int.add", &[], &[int(i64::MIN), int(0)]),
            vec![int(i64::MIN)]
        );
        let _ = cases;

        let overflow_cases = [
            ("int.add", i64::MAX, 1),
            ("int.add", i64::MIN, -1),
            ("int.sub", i64::MIN, 1),
            ("int.sub", i64::MAX, -1),
            ("int.mul", i64::MAX, 2),
            ("int.mul", i64::MIN, -1),
            ("int.div", i64::MIN, -1),
        ];
        for (op, x, y) in overflow_cases {
            let err = call(op, &[], &[int(x), int(y)]).unwrap_err();
            assert_eq!(err.code, "int.overflow", "{op} {x} {y}: {err}");
            assert_eq!(err.category, "invocation");
        }
        for op in ["int.div", "int.mod"] {
            let err = call(op, &[], &[int(1), int(0)]).unwrap_err();
            assert_eq!(err.code, "int.div_zero");
            assert_eq!(err.category, "invocation");
        }
    }

    #[test]
    fn int_division_remainder_examples_and_min_mod() {
        // Frozen exact examples.
        for (x, y, quotient, remainder) in [
            (-7, 2, -3, -1),
            (7, -2, -3, 1),
            (-7, -2, 3, -1),
            (7, 2, 3, 1),
            (-7, 2, -3, -1),
        ] {
            assert_eq!(
                call_ok("int.div", &[], &[int(x), int(y)]),
                vec![int(quotient)]
            );
            assert_eq!(
                call_ok("int.mod", &[], &[int(x), int(y)]),
                vec![int(remainder)]
            );
        }
        assert_eq!(
            call_ok("int.mod", &[], &[int(i64::MIN), int(-1)]),
            vec![int(0)]
        );
        assert_eq!(
            call_ok("int.div", &[], &[int(i64::MIN), int(1)]),
            vec![int(i64::MIN)]
        );
    }

    #[test]
    fn int_to_float_rounds_to_nearest_even_and_is_total() {
        for value in [
            0,
            1,
            -1,
            2,
            3,
            i64::MAX,
            i64::MIN,
            (1i64 << 53) + 1,
            (1i64 << 53) + 3,
        ] {
            let result = call_ok("int.to_float", &[], &[int(value)]);
            let CanonicalValue::Float(float) = result[0] else {
                panic!()
            };
            assert_eq!(float, value as f64);
            assert!(float.is_finite());
        }
        // Ties to even above 2^53.
        let (two53_plus_1, two53_plus_3) = ((1i64 << 53) + 1, (1i64 << 53) + 3);
        let CanonicalValue::Float(a) = call_ok("int.to_float", &[], &[int(two53_plus_1)])[0] else {
            panic!()
        };
        let CanonicalValue::Float(b) = call_ok("int.to_float", &[], &[int(two53_plus_3)])[0] else {
            panic!()
        };
        assert_eq!(a, 9007199254740992.0);
        assert_eq!(b, 9007199254740996.0);
    }

    #[test]
    fn float_ops_reject_non_finite_results() {
        assert_eq!(
            call_ok("float.add", &[], &[float(1.5), float(2.25)]),
            vec![float(3.75)]
        );
        assert_eq!(
            call_ok("float.sub", &[], &[float(1.5), float(2.25)]),
            vec![float(-0.75)]
        );
        assert_eq!(
            call_ok("float.mul", &[], &[float(2.0), float(-3.5)]),
            vec![float(-7.0)]
        );
        assert_eq!(
            call_ok("float.div", &[], &[float(7.0), float(2.0)]),
            vec![float(3.5)]
        );
        // int widens to float where float expected.
        assert_eq!(
            call_ok("float.add", &[], &[int(2), float(0.5)]),
            vec![float(2.5)]
        );

        for (op, x, y) in [
            ("float.add", f64::MAX, f64::MAX),
            ("float.sub", -f64::MAX, f64::MAX),
            ("float.mul", f64::MAX, 2.0),
            ("float.div", 1.0, 0.0),
            ("float.div", 0.0, 0.0),
            ("float.div", -1.0, 0.0),
        ] {
            let err = call(op, &[], &[float(x), float(y)]).unwrap_err();
            assert_eq!(err.code, "float.non_finite", "{op}");
            assert_eq!(err.category, "invocation");
        }
        let err = call("float.add", &[], &[float(f64::NAN), float(1.0)]).unwrap_err();
        assert_eq!(err.code, "float.non_finite");
        let err = call("float.add", &[], &[float(f64::INFINITY), float(1.0)]).unwrap_err();
        assert_eq!(err.code, "float.non_finite");
    }

    #[test]
    fn float_to_int_truncates_and_range_checks() {
        for (value, expected) in [
            (0.0, 0),
            (-0.0, 0),
            (1.9, 1),
            (-1.9, -1),
            (2.5, 2),
            (-2.5, -2),
            (9223372036854774784.0, 9223372036854774784),
        ] {
            assert_eq!(
                call_ok("float.to_int", &[], &[float(value)]),
                vec![int(expected)]
            );
        }
        // i64::MIN exactly representable and valid.
        assert_eq!(
            call_ok("float.to_int", &[], &[float(-9223372036854775808.0)]),
            vec![int(i64::MIN)]
        );
        for value in [9223372036854775808.0, 1e30, -1e30, f64::MAX] {
            let err = call("float.to_int", &[], &[float(value)]).unwrap_err();
            assert_eq!(err.code, "float.range", "{value}: {err}");
        }
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let err = call("float.to_int", &[], &[float(value)]).unwrap_err();
            assert_eq!(err.code, "float.non_finite");
        }
        // -0.0 == 0.0 and neither is less than the other.
        assert_eq!(
            call_ok("equal", &[TypeSpec::Float], &[float(-0.0), float(0.0)]),
            vec![CanonicalValue::Bool(true)]
        );
        assert_eq!(
            call_ok("less", &[TypeSpec::Float], &[float(-0.0), float(0.0)]),
            vec![CanonicalValue::Bool(false)]
        );
    }

    #[test]
    fn string_semantics_unicode_scalar_indexing() {
        let text = "hé🌍"; // chars: h, é, 🌍 ; bytes: 1 + 2 + 4 = 7
        assert_eq!(call_ok("string.length", &[], &[string(text)]), vec![int(3)]);
        assert_eq!(
            call_ok("string.concat", &[], &[string("a"), string("b")]),
            vec![string("ab")]
        );
        assert_eq!(
            call_ok("string.slice", &[], &[string(text), int(0), int(3)]),
            vec![string(text)]
        );
        assert_eq!(
            call_ok("string.slice", &[], &[string(text), int(1), int(2)]),
            vec![string("é")]
        );
        assert_eq!(
            call_ok("string.slice", &[], &[string(text), int(2), int(3)]),
            vec![string("🌍")]
        );
        assert_eq!(
            call_ok("string.slice", &[], &[string(text), int(3), int(3)]),
            vec![string("")]
        );
        assert_eq!(
            call_ok("string.slice", &[], &[string(text), int(0), int(0)]),
            vec![string("")]
        );
        for (start, end) in [(-1, 0), (0, -1), (2, 1), (0, 4), (1, 100), (4, 4), (-5, -2)] {
            let err = call("string.slice", &[], &[string(text), int(start), int(end)]).unwrap_err();
            assert_eq!(err.code, "bounds", "[{start}, {end}): {err}");
        }
        assert_eq!(
            call_ok("string.from_codepoint", &[], &[int(0x1F30D)]),
            vec![string("🌍")]
        );
        assert_eq!(
            call_ok("string.from_codepoint", &[], &[int(0)]),
            vec![string("\0")]
        );
        for bad in [-1, 0xD800, 0xDFFF, 0x110000, i64::MAX, i64::MIN] {
            let err = call("string.from_codepoint", &[], &[int(bad)]).unwrap_err();
            assert_eq!(err.code, "string.codepoint", "{bad}");
        }
        assert_eq!(
            call_ok("string.to_bytes", &[], &[string(text)]),
            vec![bytes(text.as_bytes())]
        );
    }

    #[test]
    fn bytes_semantics_and_bounds() {
        assert_eq!(
            call_ok("bytes.to_string", &[], &[bytes("hé".as_bytes())]),
            vec![string("hé")]
        );
        for bad in [vec![0xff], vec![0xc3, 0x28], vec![0xed, 0xa0, 0x80]] {
            let err = call("bytes.to_string", &[], &[bytes(&bad)]).unwrap_err();
            assert_eq!(err.code, "bytes.utf8");
        }
        assert_eq!(
            call_ok("bytes.length", &[], &[bytes(&[1, 2, 3])]),
            vec![int(3)]
        );
        assert_eq!(
            call_ok("bytes.concat", &[], &[bytes(&[1, 2]), bytes(&[3])]),
            vec![bytes(&[1, 2, 3])]
        );
        assert_eq!(
            call_ok("bytes.slice", &[], &[bytes(&[0, 1, 2, 3]), int(1), int(3)]),
            vec![bytes(&[1, 2])]
        );
        for (start, end) in [(-1, 0), (0, 5), (3, 2), (4, 5), (5, 5)] {
            let err = call(
                "bytes.slice",
                &[],
                &[bytes(&[0, 1, 2, 3]), int(start), int(end)],
            )
            .unwrap_err();
            assert_eq!(err.code, "bounds");
        }
        assert_eq!(
            call_ok("bytes.get", &[], &[bytes(&[0, 255]), int(1)]),
            vec![int(255)]
        );
        for index in [-1, 2, i64::MAX] {
            let err = call("bytes.get", &[], &[bytes(&[0, 255]), int(index)]).unwrap_err();
            assert_eq!(err.code, "bounds", "{index}");
        }
        assert_eq!(
            call_ok("bytes.push", &[], &[bytes(&[1]), int(255)]),
            vec![bytes(&[1, 255])]
        );
        assert_eq!(
            call_ok("bytes.push", &[], &[bytes(&[]), int(0)]),
            vec![bytes(&[0])]
        );
        for bad in [-1, 256, i64::MAX, i64::MIN] {
            let err = call("bytes.push", &[], &[bytes(&[1]), int(bad)]).unwrap_err();
            assert_eq!(err.code, "bounds", "{bad}");
        }
    }

    #[test]
    fn immutable_list_operations_and_bounds() {
        let t = TypeSpec::Int;
        let original = list(vec![int(1), int(2)]);
        assert_eq!(
            call_ok(
                "list.length",
                std::slice::from_ref(&t),
                std::slice::from_ref(&original)
            ),
            vec![int(2)]
        );
        assert_eq!(
            call_ok(
                "list.get",
                std::slice::from_ref(&t),
                &[original.clone(), int(1)]
            ),
            vec![int(2)]
        );
        assert_eq!(
            call_ok(
                "list.set",
                std::slice::from_ref(&t),
                &[original.clone(), int(1), int(9)]
            ),
            vec![list(vec![int(1), int(9)])]
        );
        assert_eq!(
            call_ok(
                "list.push",
                std::slice::from_ref(&t),
                &[original.clone(), int(3)]
            ),
            vec![list(vec![int(1), int(2), int(3)])]
        );
        // Original unchanged (immutable/copy-on-write semantics).
        assert_eq!(original, list(vec![int(1), int(2)]));
        for index in [-1, 2, 100] {
            let err = call(
                "list.get",
                std::slice::from_ref(&t),
                &[original.clone(), int(index)],
            )
            .unwrap_err();
            assert_eq!(err.code, "list.index");
            let err = call(
                "list.set",
                std::slice::from_ref(&t),
                &[original.clone(), int(index), int(0)],
            )
            .unwrap_err();
            assert_eq!(err.code, "list.index");
        }
        // Element type mismatch rejected at logical boundary.
        let err = call("list.push", &[t], &[original, string("bad")]).unwrap_err();
        assert_eq!(err.code, "type.mismatch");
    }

    #[test]
    fn map_semantics_keys_missing_and_order_independence() {
        let m = map(&[("é", int(1)), ("z", int(2)), ("a", int(3)), ("🌍", int(4))]);
        let t = TypeSpec::Int;
        assert_eq!(
            call_ok(
                "map.length",
                std::slice::from_ref(&t),
                std::slice::from_ref(&m)
            ),
            vec![int(4)]
        );
        assert_eq!(
            call_ok(
                "map.get",
                std::slice::from_ref(&t),
                &[m.clone(), string("z")]
            ),
            vec![int(2)]
        );
        let err = call(
            "map.get",
            std::slice::from_ref(&t),
            &[m.clone(), string("missing")],
        )
        .unwrap_err();
        assert_eq!(err.code, "map.missing_key");
        assert_eq!(
            call_ok(
                "map.has",
                std::slice::from_ref(&t),
                &[m.clone(), string("z")]
            ),
            vec![CanonicalValue::Bool(true)]
        );
        assert_eq!(
            call_ok(
                "map.has",
                std::slice::from_ref(&t),
                &[m.clone(), string("missing")]
            ),
            vec![CanonicalValue::Bool(false)]
        );
        let updated = call_ok(
            "map.set",
            std::slice::from_ref(&t),
            &[m.clone(), string("new"), int(5)],
        );
        assert_eq!(
            updated,
            vec![map(&[
                ("a", int(3)),
                ("new", int(5)),
                ("z", int(2)),
                ("é", int(1)),
                ("🌍", int(4)),
            ])]
        );
        let removed = call_ok(
            "map.remove",
            std::slice::from_ref(&t),
            &[m.clone(), string("missing")],
        );
        assert_eq!(removed, vec![m.clone()]);
        let removed = call_ok(
            "map.remove",
            std::slice::from_ref(&t),
            &[m.clone(), string("z")],
        );
        assert_eq!(
            removed,
            vec![map(&[("a", int(3)), ("é", int(1)), ("🌍", int(4))])]
        );
        // Lexicographic by UTF-8/Unicode scalar order: "a" < "z" < "é" < "🌍".
        let keys = call_ok(
            "map.keys",
            std::slice::from_ref(&t),
            std::slice::from_ref(&m),
        );
        assert_eq!(
            keys,
            vec![list(vec![
                string("a"),
                string("z"),
                string("é"),
                string("🌍")
            ])]
        );
        // Order-independent deep map equality.
        let left = map(&[("a", int(1)), ("b", list(vec![int(2)]))]);
        let right = map(&[("b", list(vec![int(2)])), ("a", int(1))]);
        assert_eq!(
            call_ok("equal", &[TypeSpec::Value], &[left.clone(), right.clone()]),
            vec![CanonicalValue::Bool(true)]
        );
        let different = map(&[("a", int(1)), ("b", list(vec![int(3)]))]);
        assert_eq!(
            call_ok("equal", &[TypeSpec::Value], &[left, different]),
            vec![CanonicalValue::Bool(false)]
        );
        assert!(m == m);
    }

    #[test]
    fn value_dynamic_tag_of_and_checked_cast() {
        let cases = [
            (CanonicalValue::Null, "null", TypeSpec::Value),
            (CanonicalValue::Bool(true), "bool", TypeSpec::Bool),
            (int(7), "int", TypeSpec::Int),
            (float(1.5), "float", TypeSpec::Float),
            (string("x"), "string", TypeSpec::String),
            (bytes(&[1, 2]), "bytes", TypeSpec::Bytes),
            (
                list(vec![int(1)]),
                "list",
                TypeSpec::List(Box::new(TypeSpec::Int)),
            ),
            (
                map(&[("a", int(1))]),
                "map",
                TypeSpec::Map(Box::new(TypeSpec::Int)),
            ),
        ];
        for (value, tag, target) in &cases {
            assert_eq!(
                call_ok("value.of", &[TypeSpec::Value], std::slice::from_ref(value)),
                vec![value.clone()]
            );
            assert_eq!(
                call_ok("value.tag", &[], std::slice::from_ref(value)),
                vec![string(tag)]
            );
            // Checked casts exact; Null only casts to Value.
            if *tag == "null" {
                let err =
                    call("value.as", &[TypeSpec::Int], std::slice::from_ref(value)).unwrap_err();
                assert_eq!(err.code, "value.cast");
                assert_eq!(err.category, "invocation");
                assert_eq!(
                    call_ok("value.as", &[TypeSpec::Value], std::slice::from_ref(value)),
                    vec![value.clone()]
                );
            } else {
                assert_eq!(
                    call_ok(
                        "value.as",
                        std::slice::from_ref(target),
                        std::slice::from_ref(value)
                    ),
                    vec![value.clone()]
                );
            }
        }
        // Null is allowed only as Value.
        let err = call("value.of", &[TypeSpec::Int], &[CanonicalValue::Null]).unwrap_err();
        assert_eq!(err.code, "type.mismatch");
        // Checked casts never silently coerce int->float.
        let err = call("value.as", &[TypeSpec::Float], &[int(1)]).unwrap_err();
        assert_eq!(err.code, "value.cast");
        assert_eq!(
            call("value.as", &[TypeSpec::String], &[int(1)])
                .unwrap_err()
                .details
                .unwrap()["expected"],
            "string"
        );
        // Structural list/map shape validation.
        let err = call(
            "value.as",
            &[TypeSpec::List(Box::new(TypeSpec::Int))],
            &[list(vec![string("x")])],
        )
        .unwrap_err();
        assert_eq!(err.code, "value.cast");
        let err = call(
            "value.as",
            &[TypeSpec::Map(Box::new(TypeSpec::Int))],
            &[map(&[("a", string("x"))])],
        )
        .unwrap_err();
        assert_eq!(err.code, "value.cast");
    }

    #[test]
    fn checked_cast_to_nominal_with_registry() {
        let mut registry = NominalRegistry::new();
        registry
            .declare_simple(
                "Point",
                NominalType::record([("x", TypeSpec::Int), ("y", TypeSpec::Int)]),
            )
            .unwrap();
        let point_spec = TypeSpec::Nominal {
            name: "Point".into(),
            args: vec![],
        };
        let provider = FloorProvider;
        let value = map(&[("x", int(1)), ("y", int(2))]);
        let ok = provider
            .call_with_registry(
                "value.as",
                std::slice::from_ref(&point_spec),
                std::slice::from_ref(&value),
                &registry,
            )
            .unwrap();
        assert_eq!(ok, vec![value.clone()]);
        let wrong = map(&[("x", int(1)), ("y", string("2"))]);
        let err = provider
            .call_with_registry(
                "value.as",
                std::slice::from_ref(&point_spec),
                &[wrong],
                &registry,
            )
            .unwrap_err();
        assert_eq!(err.code, "value.cast");
        // Without a registry, a user nominal target cannot be resolved.
        let err = call("value.as", &[point_spec], &[value]).unwrap_err();
        assert_eq!(err.code, "value.cast");
    }

    #[test]
    fn equality_is_deep_and_strict() {
        let t = TypeSpec::Value;
        let cases = [
            (CanonicalValue::Null, CanonicalValue::Null, true),
            (CanonicalValue::Bool(true), int(1), false),
            (int(1), float(1.0), false),
            (int(1), int(1), true),
            (float(1.0), float(1.0), true),
            (string("a"), string("a"), true),
            (bytes(&[1]), list(vec![int(1)]), false),
            (bytes(&[1]), bytes(&[1]), true),
            (
                list(vec![int(1), string("x")]),
                list(vec![int(1), string("x")]),
                true,
            ),
            (list(vec![int(1)]), list(vec![int(1), int(2)]), false),
        ];
        for (left, right, expected) in cases {
            assert_eq!(
                call_ok(
                    "equal",
                    std::slice::from_ref(&t),
                    &[left.clone(), right.clone()]
                ),
                vec![CanonicalValue::Bool(expected)]
            );
        }
        // Records/enums are maps/tagged maps and compare structurally.
        let rec1 = map(&[("x", int(1)), ("tag", string("A"))]);
        let rec2 = map(&[("tag", string("A")), ("x", int(1))]);
        assert_eq!(
            call_ok("equal", std::slice::from_ref(&t), &[rec1, rec2]),
            vec![CanonicalValue::Bool(true)]
        );
    }

    #[test]
    fn less_supports_only_ordered_scalars() {
        assert_eq!(
            call_ok("less", &[TypeSpec::Int], &[int(1), int(2)]),
            vec![CanonicalValue::Bool(true)]
        );
        assert_eq!(
            call_ok("less", &[TypeSpec::Int], &[int(2), int(1)]),
            vec![CanonicalValue::Bool(false)]
        );
        assert_eq!(
            call_ok("less", &[TypeSpec::Float], &[float(1.0), float(2.0)]),
            vec![CanonicalValue::Bool(true)]
        );
        assert_eq!(
            call_ok("less", &[TypeSpec::String], &[string("a"), string("é")]),
            vec![CanonicalValue::Bool(true)]
        );
        assert_eq!(
            call_ok("less", &[TypeSpec::Bytes], &[bytes(&[1]), bytes(&[1, 0])]),
            vec![CanonicalValue::Bool(true)]
        );
        // int widens to float where float expected.
        assert_eq!(
            call_ok("less", &[TypeSpec::Float], &[int(1), float(2.0)]),
            vec![CanonicalValue::Bool(true)]
        );
        for target in [
            TypeSpec::Bool,
            TypeSpec::Value,
            TypeSpec::List(Box::new(TypeSpec::Int)),
            TypeSpec::Nominal {
                name: "Error".into(),
                args: vec![],
            },
        ] {
            let err = call("less", std::slice::from_ref(&target), &[int(1), int(2)]).unwrap_err();
            assert_eq!(err.code, "type.mismatch", "{}", format_type(&target));
        }
    }

    #[test]
    fn less_resolves_transparent_nominal_aliases() {
        let mut registry = NominalRegistry::new();
        registry
            .declare_alias("Score", Vec::new(), TypeSpec::Int)
            .unwrap();
        registry
            .declare_alias(
                "AliasScore",
                Vec::new(),
                TypeSpec::Nominal {
                    name: "Score".into(),
                    args: vec![],
                },
            )
            .unwrap();
        registry
            .declare_alias("Ratio", Vec::new(), TypeSpec::Float)
            .unwrap();
        registry
            .declare_alias("Flag", Vec::new(), TypeSpec::Bool)
            .unwrap();
        registry
            .declare_alias(
                "Same",
                vec!["T".into()],
                TypeSpec::Nominal {
                    name: "T".into(),
                    args: vec![],
                },
            )
            .unwrap();
        let provider = FloorProvider;
        let score = TypeSpec::Nominal {
            name: "Score".into(),
            args: vec![],
        };
        assert_eq!(
            provider
                .call_with_registry("less", &[score], &[int(1), int(2)], &registry)
                .unwrap(),
            vec![CanonicalValue::Bool(true)]
        );
        let alias_score = TypeSpec::Nominal {
            name: "AliasScore".into(),
            args: vec![],
        };
        assert_eq!(
            provider
                .call_with_registry(
                    "less",
                    std::slice::from_ref(&alias_score),
                    &[int(2), int(1)],
                    &registry,
                )
                .unwrap(),
            vec![CanonicalValue::Bool(false)]
        );
        let ratio = TypeSpec::Nominal {
            name: "Ratio".into(),
            args: vec![],
        };
        assert_eq!(
            provider
                .call_with_registry(
                    "less",
                    std::slice::from_ref(&ratio),
                    &[int(1), float(2.5)],
                    &registry,
                )
                .unwrap(),
            vec![CanonicalValue::Bool(true)]
        );
        let generic_int = TypeSpec::Nominal {
            name: "Same".into(),
            args: vec![TypeSpec::Int],
        };
        assert_eq!(
            provider
                .call_with_registry(
                    "less",
                    std::slice::from_ref(&generic_int),
                    &[int(1), int(2)],
                    &registry,
                )
                .unwrap(),
            vec![CanonicalValue::Bool(true)]
        );
        let flag = TypeSpec::Nominal {
            name: "Flag".into(),
            args: vec![],
        };
        let err = provider
            .call_with_registry(
                "less",
                std::slice::from_ref(&flag),
                &[CanonicalValue::Bool(false), CanonicalValue::Bool(true)],
                &registry,
            )
            .unwrap_err();
        assert_eq!(err.code, "type.mismatch");
        assert_eq!(err.details.unwrap()["actual"], "bool");
    }

    #[test]
    fn type_mismatch_never_panics_and_bool_is_not_numeric() {
        let err = call("int.add", &[], &[CanonicalValue::Bool(true), int(1)]).unwrap_err();
        assert_eq!(err.code, "type.mismatch");
        let err = call("int.add", &[], &[float(1.0), int(1)]).unwrap_err();
        assert_eq!(err.code, "type.mismatch");
        let err = call("float.add", &[], &[CanonicalValue::Bool(true), float(1.0)]).unwrap_err();
        assert_eq!(err.code, "type.mismatch");
        let err = call("int.add", &[], &[int(1)]).unwrap_err();
        assert_eq!(err.code, "type.mismatch");
        let err = call("int.add", &[], &[int(1), int(2), int(3)]).unwrap_err();
        assert_eq!(err.code, "type.mismatch");
        let err = call("nope", &[], &[]).unwrap_err();
        assert_eq!(err.code, "intrinsic.unknown");
        let err = call("list.length", &[], &[list(vec![])]).unwrap_err();
        assert_eq!(err.code, "type.mismatch");
        let err = call("int.add", &[TypeSpec::Int], &[int(1), int(2)]).unwrap_err();
        assert_eq!(err.code, "type.mismatch");
        let _ = ValueClass::Affine;
    }
}
