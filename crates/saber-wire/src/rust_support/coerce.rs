// Canonical value coercion and Python-compatible repr helpers.
fn __py_repr_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len() + 2);
    escaped.push('\'');
    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '\'' => escaped.push_str("\\'"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            other => escaped.push(other),
        }
    }
    escaped.push('\'');
    escaped
}

fn __coerce_value(
    value: &SaberValue,
    spec: &__SaberType,
    path: &str,
    depth: usize,
) -> Result<SaberValue, String> {
    __check_depth(depth, path)?;
    match spec {
        __SaberType::Bool => match value {
            SaberValue::Bool(value) => Ok(SaberValue::Bool(*value)),
            other => Err(format!("{path} expects bool, got {}", other.type_name())),
        },
        __SaberType::Int => match value {
            SaberValue::Int(value) => Ok(SaberValue::Int(*value)),
            other => Err(format!("{path} expects int, got {}", other.type_name())),
        },
        __SaberType::Float => match value {
            SaberValue::Int(value) => Ok(SaberValue::Float(*value as f64)),
            SaberValue::Float(value) => {
                if !value.is_finite() {
                    return Err(format!("{path}: non-finite float is not canonical"));
                }
                Ok(SaberValue::Float(*value))
            }
            other => Err(format!("{path} expects float, got {}", other.type_name())),
        },
        __SaberType::String => match value {
            SaberValue::String(value) => Ok(SaberValue::String(value.clone())),
            other => Err(format!("{path} expects string, got {}", other.type_name())),
        },
        __SaberType::Bytes => match value {
            SaberValue::Bytes(value) => Ok(SaberValue::Bytes(value.clone())),
            other => Err(format!("{path} expects bytes, got {}", other.type_name())),
        },
        __SaberType::List(item) => match value {
            SaberValue::List(items) => {
                let mut result = Vec::with_capacity(items.len());
                for (index, item_value) in items.iter().enumerate() {
                    result.push(__coerce_value(
                        item_value,
                        item,
                        &format!("{path}[{index}]"),
                        depth + 1,
                    )?);
                }
                Ok(SaberValue::List(result))
            }
            other => Err(format!("{path} expects list, got {}", other.type_name())),
        },
        __SaberType::Map(value_spec) => match value {
            SaberValue::Map(entries) => {
                let mut result = HashMap::new();
                for (key, item_value) in entries {
                    result.insert(
                        key.clone(),
                        __coerce_value(
                            item_value,
                            value_spec,
                            &format!("{path}[{}]", __py_repr_string(key)),
                            depth + 1,
                        )?,
                    );
                }
                Ok(SaberValue::Map(result))
            }
            other => Err(format!("{path} expects map, got {}", other.type_name())),
        },
        __SaberType::Any => __coerce_any(value, path, depth),
    }
}

fn __coerce_any(value: &SaberValue, path: &str, depth: usize) -> Result<SaberValue, String> {
    __check_depth(depth, path)?;
    match value {
        SaberValue::Null => Ok(SaberValue::Null),
        SaberValue::Bool(value) => Ok(SaberValue::Bool(*value)),
        SaberValue::Int(value) => Ok(SaberValue::Int(*value)),
        SaberValue::Float(value) => {
            if !value.is_finite() {
                return Err(format!(
                    "{path}: non-finite float is not JSON-compatible"
                ));
            }
            Ok(SaberValue::Float(*value))
        }
        SaberValue::String(value) => Ok(SaberValue::String(value.clone())),
        SaberValue::List(items) => {
            let mut result = Vec::with_capacity(items.len());
            for item in items {
                result.push(__coerce_any(item, path, depth + 1)?);
            }
            Ok(SaberValue::List(result))
        }
        SaberValue::Map(entries) => {
            let mut result = HashMap::new();
            for (key, item) in entries {
                result.insert(key.clone(), __coerce_any(item, path, depth + 1)?);
            }
            Ok(SaberValue::Map(result))
        }
        SaberValue::Bytes(_) => Err(format!(
            "{path}: value of type bytes is not JSON-compatible for type 'any'"
        )),
    }
}

