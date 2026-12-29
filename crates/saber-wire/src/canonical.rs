//! Single source of truth for canonical Saber values and coercion.
//!
//! Canonical values are language-independent data values:
//! `bool`, `int` (signed 64-bit), finite `float`, `string`, `bytes`,
//! `list<T>`, `map<string, T>`, and the explicit dynamic `Value` tree. Resource
//! types are runtime handles and never canonical data.

use std::collections::BTreeMap;
use std::fmt;

use serde_json::Value as JsonValue;

use crate::repr::py_repr_string;
use crate::types::{format_type, TypeSpec};

/// Maximum nesting depth for canonical value validation.
///
/// Unified with the protobuf codec/Python/Rust worker limit (`MAX_NESTING_DEPTH`).
pub const MAX_CANONICAL_DEPTH: usize = crate::proto::MAX_NESTING_DEPTH;

#[derive(Debug, Clone, PartialEq)]
pub enum CanonicalValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    Bytes(Vec<u8>),
    List(Vec<CanonicalValue>),
    Map(BTreeMap<String, CanonicalValue>),
}

impl CanonicalValue {
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "NoneType",
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::Float(_) => "float",
            Self::String(_) => "str",
            Self::Bytes(_) => "bytes",
            Self::List(_) => "list",
            Self::Map(_) => "dict",
        }
    }

    /// Stable variant tag used by `value.tag` and the `Value` wire encoding.
    pub fn tag(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::Float(_) => "float",
            Self::String(_) => "string",
            Self::Bytes(_) => "bytes",
            Self::List(_) => "list",
            Self::Map(_) => "map",
        }
    }

    pub fn is_default_scalar(&self) -> bool {
        match self {
            Self::Bool(value) => !*value,
            Self::Int(value) => *value == 0,
            Self::Float(value) => value.to_bits() == 0,
            Self::String(value) => value.is_empty(),
            Self::Bytes(value) => value.is_empty(),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalError {
    pub message: String,
    pub exception_type: String,
}

impl CanonicalError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            exception_type: "TypeError".to_string(),
        }
    }

    pub fn with_exception_type(
        message: impl Into<String>,
        exception_type: impl Into<String>,
    ) -> Self {
        Self {
            message: message.into(),
            exception_type: exception_type.into(),
        }
    }
}

impl fmt::Display for CanonicalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CanonicalError {}

fn check_resource(spec: &TypeSpec, path: &str) -> Result<(), CanonicalError> {
    if spec.is_resource() || spec.contains_resource() {
        return Err(CanonicalError::new(format!(
            "{path}: resource type '{}' is not a canonical data value",
            format_type(spec)
        )));
    }
    Ok(())
}

/// Validate and normalize a canonical value against a parsed type.
///
/// Mirrors Python `coerce_canonical_value(..., source="python")`: `int` is
/// accepted where `float` is expected, `bool` is never accepted as `int` or
/// `float`, and `Value` admits every canonical variant including `bytes`.
pub fn coerce_canonical_value(
    value: &CanonicalValue,
    spec: &TypeSpec,
    path: &str,
) -> Result<CanonicalValue, CanonicalError> {
    check_resource(spec, path)?;
    coerce_inner(value, spec, path, 0)
}

/// Convenience wrapper that parses a type string before coercing.
pub fn coerce_canonical_by_type(
    value: &CanonicalValue,
    type_name: &str,
    path: &str,
) -> Result<CanonicalValue, CanonicalError> {
    let spec = TypeSpec::parse(type_name).map_err(|err| {
        CanonicalError::new(format!(
            "{path} has invalid canonical type '{type_name}': {err}"
        ))
    })?;
    coerce_canonical_value(value, &spec, path)
}

fn coerce_inner(
    value: &CanonicalValue,
    spec: &TypeSpec,
    path: &str,
    depth: usize,
) -> Result<CanonicalValue, CanonicalError> {
    if depth > MAX_CANONICAL_DEPTH {
        return Err(CanonicalError::new(format!(
            "{path}: value nesting depth exceeds {MAX_CANONICAL_DEPTH}"
        )));
    }
    match spec {
        TypeSpec::Bool => match value {
            CanonicalValue::Bool(value) => Ok(CanonicalValue::Bool(*value)),
            other => Err(expects("bool", value, other, path)),
        },
        TypeSpec::Int => match value {
            CanonicalValue::Int(value) => Ok(CanonicalValue::Int(*value)),
            other => Err(expects("int", value, other, path)),
        },
        TypeSpec::Float => match value {
            CanonicalValue::Int(value) => Ok(CanonicalValue::Float(*value as f64)),
            CanonicalValue::Float(value) => {
                check_finite(*value, path, "canonical")?;
                Ok(CanonicalValue::Float(*value))
            }
            other => Err(expects("float", value, other, path)),
        },
        TypeSpec::String => match value {
            CanonicalValue::String(value) => Ok(CanonicalValue::String(value.clone())),
            other => Err(expects("string", value, other, path)),
        },
        TypeSpec::Bytes => match value {
            CanonicalValue::Bytes(value) => Ok(CanonicalValue::Bytes(value.clone())),
            other => Err(expects("bytes", value, other, path)),
        },
        TypeSpec::List(item_spec) => match value {
            CanonicalValue::List(items) => {
                let mut result = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    result.push(coerce_inner(
                        item,
                        item_spec,
                        &format!("{path}[{index}]"),
                        depth + 1,
                    )?);
                }
                Ok(CanonicalValue::List(result))
            }
            other => Err(CanonicalError::new(format!(
                "{path} expects {}, got {}",
                format_type(spec),
                other.type_name()
            ))),
        },
        TypeSpec::Map(value_spec) => match value {
            CanonicalValue::Map(entries) => {
                let mut result = BTreeMap::new();
                for (key, item) in entries {
                    let coerced = coerce_inner(
                        item,
                        value_spec,
                        &format!("{path}[{}]", py_repr_string(key)),
                        depth + 1,
                    )?;
                    result.insert(key.clone(), coerced);
                }
                Ok(CanonicalValue::Map(result))
            }
            other => Err(CanonicalError::new(format!(
                "{path} expects {}, got {}",
                format_type(spec),
                other.type_name()
            ))),
        },
        TypeSpec::Value | TypeSpec::Dynamic => coerce_dynamic_value(value, path, depth),
        TypeSpec::Queue(_) => Err(CanonicalError::new(format!(
            "{path}: resource type '{}' is not a canonical data value",
            format_type(spec)
        ))),
        TypeSpec::Nominal { .. } => Err(CanonicalError::new(format!(
            "{path}: nominal type '{}' requires nominal-registry validation",
            format_type(spec)
        ))),
    }
}

fn expects(
    expected: &str,
    original: &CanonicalValue,
    actual: &CanonicalValue,
    path: &str,
) -> CanonicalError {
    let _ = original;
    CanonicalError::new(format!(
        "{path} expects {expected}, got {}",
        actual.type_name()
    ))
}

fn check_finite(value: f64, path: &str, context: &str) -> Result<(), CanonicalError> {
    if !value.is_finite() {
        let suffix = if context == "canonical" {
            "is not canonical"
        } else {
            "is not JSON-compatible"
        };
        return Err(CanonicalError::new(format!(
            "{path}: non-finite float {:?} {suffix}",
            value
        )));
    }
    Ok(())
}

fn coerce_dynamic_value(
    value: &CanonicalValue,
    path: &str,
    depth: usize,
) -> Result<CanonicalValue, CanonicalError> {
    if depth > MAX_CANONICAL_DEPTH {
        return Err(CanonicalError::new(format!(
            "{path}: value nesting depth exceeds {MAX_CANONICAL_DEPTH}"
        )));
    }
    match value {
        CanonicalValue::Null => Ok(CanonicalValue::Null),
        CanonicalValue::Bool(value) => Ok(CanonicalValue::Bool(*value)),
        CanonicalValue::Int(value) => Ok(CanonicalValue::Int(*value)),
        CanonicalValue::Float(value) => {
            check_finite(*value, path, "json")?;
            Ok(CanonicalValue::Float(*value))
        }
        CanonicalValue::String(value) => Ok(CanonicalValue::String(value.clone())),
        CanonicalValue::List(items) => {
            let mut result = Vec::with_capacity(items.len());
            for item in items {
                result.push(coerce_dynamic_value(item, path, depth + 1)?);
            }
            Ok(CanonicalValue::List(result))
        }
        CanonicalValue::Map(entries) => {
            let mut result = BTreeMap::new();
            for (key, item) in entries {
                result.insert(key.clone(), coerce_dynamic_value(item, path, depth + 1)?);
            }
            Ok(CanonicalValue::Map(result))
        }
        CanonicalValue::Bytes(value) => Ok(CanonicalValue::Bytes(value.clone())),
    }
}

/// Validate and coerce a decoded JSON value (`source="json"` in Python).
///
/// This supports the documented JSON encoding for `bytes`: a UTF-8 string or
/// an array of integers `0..255`.
pub fn coerce_json_value(
    value: &JsonValue,
    spec: &TypeSpec,
    path: &str,
) -> Result<CanonicalValue, CanonicalError> {
    check_resource(spec, path)?;
    coerce_json_inner(value, spec, path, 0)
}

fn json_type_name(value: &JsonValue) -> &'static str {
    match value {
        JsonValue::Null => "NoneType",
        JsonValue::Bool(_) => "bool",
        JsonValue::Number(number) => {
            if number.is_i64() || number.is_u64() {
                "int"
            } else {
                "float"
            }
        }
        JsonValue::String(_) => "str",
        JsonValue::Array(_) => "list",
        JsonValue::Object(_) => "dict",
    }
}

fn json_expects(expected: &str, value: &JsonValue, path: &str) -> CanonicalError {
    CanonicalError::new(format!(
        "{path} expects {expected}, got {}",
        json_type_name(value)
    ))
}

fn coerce_json_inner(
    value: &JsonValue,
    spec: &TypeSpec,
    path: &str,
    depth: usize,
) -> Result<CanonicalValue, CanonicalError> {
    if depth > MAX_CANONICAL_DEPTH {
        return Err(CanonicalError::new(format!(
            "{path}: value nesting depth exceeds {MAX_CANONICAL_DEPTH}"
        )));
    }
    match spec {
        TypeSpec::Bool => match value {
            JsonValue::Bool(value) => Ok(CanonicalValue::Bool(*value)),
            other => Err(json_expects("bool", other, path)),
        },
        TypeSpec::Int => match value {
            JsonValue::Number(number) => {
                if let Some(value) = number.as_i64() {
                    Ok(CanonicalValue::Int(value))
                } else if let Some(value) = number.as_u64() {
                    Err(CanonicalError::new(format!(
                        "{path}: integer {value} is outside the signed 64-bit range"
                    )))
                } else {
                    Err(json_expects("int", value, path))
                }
            }
            other => Err(json_expects("int", other, path)),
        },
        TypeSpec::Float => match value {
            JsonValue::Number(number) => {
                if let Some(integer) = number.as_i64() {
                    Ok(CanonicalValue::Float(integer as f64))
                } else if let Some(integer) = number.as_u64() {
                    Err(CanonicalError::new(format!(
                        "{path}: integer {integer} is outside the signed 64-bit range"
                    )))
                } else if let Some(float) = number.as_f64() {
                    check_finite(float, path, "canonical")?;
                    Ok(CanonicalValue::Float(float))
                } else {
                    Err(json_expects("float", value, path))
                }
            }
            other => Err(json_expects("float", other, path)),
        },
        TypeSpec::String => match value {
            JsonValue::String(value) => Ok(CanonicalValue::String(value.clone())),
            other => Err(json_expects("string", other, path)),
        },
        TypeSpec::Bytes => match value {
            JsonValue::String(text) => Ok(CanonicalValue::Bytes(text.as_bytes().to_vec())),
            JsonValue::Array(items) => {
                let mut bytes = Vec::with_capacity(items.len());
                for item in items {
                    let byte = match item {
                        JsonValue::Number(number) => number.as_i64(),
                        _ => None,
                    };
                    match byte {
                        Some(value) if (0..=255).contains(&value) => bytes.push(value as u8),
                        _ => {
                            return Err(CanonicalError::new(format!(
                            "{path} expects bytes as a UTF-8 string or a list of integers 0..255"
                        )))
                        }
                    }
                }
                Ok(CanonicalValue::Bytes(bytes))
            }
            other => Err(json_expects("bytes", other, path)),
        },
        TypeSpec::List(item_spec) => match value {
            JsonValue::Array(items) => {
                let mut result = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    result.push(coerce_json_inner(
                        item,
                        item_spec,
                        &format!("{path}[{index}]"),
                        depth + 1,
                    )?);
                }
                Ok(CanonicalValue::List(result))
            }
            other => Err(CanonicalError::new(format!(
                "{path} expects {}, got {}",
                format_type(spec),
                json_type_name(other)
            ))),
        },
        TypeSpec::Map(value_spec) => match value {
            JsonValue::Object(entries) => {
                let mut result = BTreeMap::new();
                for (key, item) in entries {
                    let coerced = coerce_json_inner(
                        item,
                        value_spec,
                        &format!("{path}[{}]", py_repr_string(key)),
                        depth + 1,
                    )?;
                    result.insert(key.clone(), coerced);
                }
                Ok(CanonicalValue::Map(result))
            }
            other => Err(CanonicalError::new(format!(
                "{path} expects {}, got {}",
                format_type(spec),
                json_type_name(other)
            ))),
        },
        TypeSpec::Value | TypeSpec::Dynamic => coerce_json_dynamic_value(value, path, depth),
        TypeSpec::Queue(_) => Err(CanonicalError::new(format!(
            "{path}: resource type '{}' is not a canonical data value",
            format_type(spec)
        ))),
        TypeSpec::Nominal { .. } => Err(CanonicalError::new(format!(
            "{path}: nominal type '{}' requires nominal-registry validation",
            format_type(spec)
        ))),
    }
}

fn coerce_json_dynamic_value(
    value: &JsonValue,
    path: &str,
    depth: usize,
) -> Result<CanonicalValue, CanonicalError> {
    if depth > MAX_CANONICAL_DEPTH {
        return Err(CanonicalError::new(format!(
            "{path}: value nesting depth exceeds {MAX_CANONICAL_DEPTH}"
        )));
    }
    match value {
        JsonValue::Null => Ok(CanonicalValue::Null),
        JsonValue::Bool(value) => Ok(CanonicalValue::Bool(*value)),
        JsonValue::Number(number) => {
            if let Some(value) = number.as_i64() {
                Ok(CanonicalValue::Int(value))
            } else if let Some(value) = number.as_u64() {
                Err(CanonicalError::new(format!(
                    "{path}: integer {value} is outside the signed 64-bit range"
                )))
            } else if let Some(value) = number.as_f64() {
                check_finite(value, path, "json")?;
                Ok(CanonicalValue::Float(value))
            } else {
                Err(CanonicalError::new(format!(
                    "{path}: value of type number is not JSON-compatible for type 'any'"
                )))
            }
        }
        JsonValue::String(value) => Ok(CanonicalValue::String(value.clone())),
        JsonValue::Array(items) => {
            let mut result = Vec::with_capacity(items.len());
            for item in items {
                result.push(coerce_json_dynamic_value(item, path, depth + 1)?);
            }
            Ok(CanonicalValue::List(result))
        }
        JsonValue::Object(entries) => {
            let mut result = BTreeMap::new();
            for (key, item) in entries {
                result.insert(
                    key.clone(),
                    coerce_json_dynamic_value(item, path, depth + 1)?,
                );
            }
            Ok(CanonicalValue::Map(result))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canonical(value: CanonicalValue, type_name: &str) -> Result<CanonicalValue, CanonicalError> {
        coerce_canonical_value(&value, &TypeSpec::parse(type_name).unwrap(), "value")
    }

    #[test]
    fn canonical_coercion_modes() {
        assert_eq!(
            canonical(CanonicalValue::Int(1), "float").unwrap(),
            CanonicalValue::Float(1.0)
        );
        assert_eq!(
            canonical(
                CanonicalValue::Map(BTreeMap::from([("a".to_string(), CanonicalValue::Int(1))])),
                "map<string, float>"
            )
            .unwrap(),
            CanonicalValue::Map(BTreeMap::from([(
                "a".to_string(),
                CanonicalValue::Float(1.0)
            )]))
        );

        let json = serde_json::json!("hé");
        assert_eq!(
            coerce_json_value(&json, &TypeSpec::parse("bytes").unwrap(), "value").unwrap(),
            CanonicalValue::Bytes(b"h\xc3\xa9".to_vec())
        );
        let json = serde_json::json!([0, 255]);
        assert_eq!(
            coerce_json_value(&json, &TypeSpec::parse("bytes").unwrap(), "value").unwrap(),
            CanonicalValue::Bytes(vec![0, 255])
        );
        let json = serde_json::Value::Null;
        assert_eq!(
            coerce_json_value(&json, &TypeSpec::parse("Value").unwrap(), "value").unwrap(),
            CanonicalValue::Null
        );
        let json = serde_json::json!({"a": [null, true, 1, 2.5, "x"]});
        assert_eq!(
            coerce_json_value(&json, &TypeSpec::parse("Value").unwrap(), "value").unwrap(),
            CanonicalValue::Map(BTreeMap::from([(
                "a".to_string(),
                CanonicalValue::List(vec![
                    CanonicalValue::Null,
                    CanonicalValue::Bool(true),
                    CanonicalValue::Int(1),
                    CanonicalValue::Float(2.5),
                    CanonicalValue::String("x".to_string()),
                ])
            )]))
        );
    }

    #[test]
    fn rejects_invalid_canonical_values() {
        let cases: Vec<(CanonicalValue, &str, &str)> = vec![
            (CanonicalValue::Bool(true), "int", "expects int"),
            (CanonicalValue::Float(f64::NAN), "float", "non-finite"),
            (CanonicalValue::Float(f64::INFINITY), "float", "non-finite"),
            (
                CanonicalValue::String("nope".to_string()),
                "int",
                "expects int",
            ),
        ];
        for (value, type_name, needle) in cases {
            let err = canonical(value, type_name).unwrap_err();
            assert!(err.message.contains(needle), "{}", err.message);
        }
        assert_eq!(
            canonical(CanonicalValue::Bytes(vec![1]), "Value").unwrap(),
            CanonicalValue::Bytes(vec![1])
        );
        let resource = TypeSpec::parse("queue<int>").unwrap();
        let err = coerce_canonical_value(&CanonicalValue::Null, &resource, "value").unwrap_err();
        assert!(err.message.contains("not a canonical data value"));
    }

    #[test]
    fn dynamic_pin_coerces_like_canonical_value() {
        let dynamic = TypeSpec::parse("dynamic").unwrap();
        let map = CanonicalValue::Map(BTreeMap::from([
            ("s".to_string(), CanonicalValue::String("x".to_string())),
            ("b".to_string(), CanonicalValue::Bytes(vec![1, 2])),
            (
                "list".to_string(),
                CanonicalValue::List(vec![
                    CanonicalValue::Null,
                    CanonicalValue::Bool(true),
                    CanonicalValue::Float(1.5),
                ]),
            ),
        ]));
        assert_eq!(
            coerce_canonical_value(&map, &dynamic, "value").unwrap(),
            map
        );
        let json = serde_json::json!({"a": [null, true, 1, "x"]});
        assert_eq!(
            coerce_json_value(&json, &dynamic, "value").unwrap(),
            CanonicalValue::Map(BTreeMap::from([(
                "a".to_string(),
                CanonicalValue::List(vec![
                    CanonicalValue::Null,
                    CanonicalValue::Bool(true),
                    CanonicalValue::Int(1),
                    CanonicalValue::String("x".to_string()),
                ])
            )]))
        );
        // dynamic is only allowed at the top level of a pin type.
        assert!(TypeSpec::parse("list<dynamic>").is_err());
        assert!(TypeSpec::parse("map<string, dynamic>").is_err());
        assert!(TypeSpec::parse("Result<dynamic>").is_err());
    }

    #[test]
    fn rejects_invalid_json_values() {
        let cases = [
            (serde_json::json!(true), "int", "expects int"),
            (
                serde_json::json!(9223372036854775808u64),
                "int",
                "signed 64-bit",
            ),
            (serde_json::json!([256]), "bytes", "bytes"),
            (
                serde_json::json!({"a": "x"}),
                "map<string, int>",
                "expects int",
            ),
            (serde_json::json!([1, "x"]), "list<int>", "expects int"),
        ];
        for (json, type_name, needle) in cases {
            let err = coerce_json_value(&json, &TypeSpec::parse(type_name).unwrap(), "value")
                .unwrap_err();
            assert!(err.message.contains(needle), "{}", err.message);
        }
    }

    #[test]
    fn json_float_rejects_unsigned_integers_outside_i64_range() {
        let float = TypeSpec::parse("float").unwrap();
        let value = TypeSpec::parse("Value").unwrap();
        let dynamic = TypeSpec::parse("dynamic").unwrap();
        for spec in [&float, &value, &dynamic] {
            for number in [9223372036854775808u64, u64::MAX] {
                let err = coerce_json_value(&serde_json::json!(number), spec, "value").unwrap_err();
                assert!(
                    err.message.contains("signed 64-bit"),
                    "{}: {}",
                    number,
                    err.message
                );
            }
        }
        assert_eq!(
            coerce_json_value(&serde_json::json!(i64::MAX), &float, "value").unwrap(),
            CanonicalValue::Float(i64::MAX as f64)
        );
        assert_eq!(
            coerce_json_value(&serde_json::json!(i64::MIN), &float, "value").unwrap(),
            CanonicalValue::Float(i64::MIN as f64)
        );
        assert_eq!(
            coerce_json_value(&serde_json::json!(1.5), &float, "value").unwrap(),
            CanonicalValue::Float(1.5)
        );
    }

    fn nested_canonical_list(depth: usize) -> CanonicalValue {
        let mut value = CanonicalValue::Int(1);
        for _ in 0..depth {
            value = CanonicalValue::List(vec![value]);
        }
        value
    }

    fn nested_json_list(depth: usize) -> serde_json::Value {
        let mut value = serde_json::json!(1);
        for _ in 0..depth {
            value = serde_json::Value::Array(vec![value]);
        }
        value
    }

    #[test]
    fn canonical_and_json_depth_limit_is_128() {
        assert_eq!(MAX_CANONICAL_DEPTH, 128);
        let value_spec = TypeSpec::parse("Value").unwrap();
        let ok_value = nested_canonical_list(MAX_CANONICAL_DEPTH);
        let too_deep_value = nested_canonical_list(MAX_CANONICAL_DEPTH + 1);
        assert!(coerce_canonical_value(&ok_value, &value_spec, "value").is_ok());
        let err = coerce_canonical_value(&too_deep_value, &value_spec, "value").unwrap_err();
        assert!(err.message.contains("depth"), "{}", err.message);

        let ok_json = nested_json_list(MAX_CANONICAL_DEPTH);
        let too_deep_json = nested_json_list(MAX_CANONICAL_DEPTH + 1);
        assert!(coerce_json_value(&ok_json, &value_spec, "value").is_ok());
        let err = coerce_json_value(&too_deep_json, &value_spec, "value").unwrap_err();
        assert!(err.message.contains("depth"), "{}", err.message);
    }
}
