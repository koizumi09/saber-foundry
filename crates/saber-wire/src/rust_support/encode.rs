// Node payload encoding.
fn __encode_scalar_field(
    out: &mut Vec<u8>,
    field: u32,
    spec: &__SaberType,
    value: &SaberValue,
    path: &str,
) -> Result<(), String> {
    match (spec, value) {
        (__SaberType::Bool, SaberValue::Bool(value)) => {
            __write_bool_field(out, field, *value);
            Ok(())
        }
        (__SaberType::Int, SaberValue::Int(value)) => {
            __write_i64_field(out, field, *value);
            Ok(())
        }
        (__SaberType::Float, SaberValue::Float(value)) => {
            if !value.is_finite() {
                return Err(format!("{path}: non-finite float is not canonical"));
            }
            __write_f64_field(out, field, *value);
            Ok(())
        }
        (__SaberType::String, SaberValue::String(value)) => {
            __write_string_field(out, field, value);
            Ok(())
        }
        (__SaberType::Bytes, SaberValue::Bytes(value)) => {
            __write_bytes_field(out, field, value);
            Ok(())
        }
        (spec, value) => Err(format!(
            "{path}: cannot encode {} as {}",
            value.type_name(),
            spec.kind_name()
        )),
    }
}

fn __encode_any(value: &SaberValue, path: &str, depth: usize) -> Result<Vec<u8>, String> {
    __check_depth(depth, path)?;
    let mut out = Vec::new();
    match value {
        SaberValue::Null => __write_bool_field(&mut out, 1, true),
        SaberValue::Bool(value) => __write_bool_field(&mut out, 2, *value),
        SaberValue::Int(value) => __write_i64_field(&mut out, 3, *value),
        SaberValue::Float(value) => {
            if !value.is_finite() {
                return Err(format!(
                    "{path}: non-finite float is not JSON-compatible"
                ));
            }
            __write_f64_field(&mut out, 4, *value);
        }
        SaberValue::String(value) => __write_string_field(&mut out, 5, value),
        SaberValue::List(items) => {
            let mut list = Vec::new();
            for item in items {
                let encoded = __encode_any(item, path, depth + 1)?;
                __write_len_field(&mut list, 1, &encoded);
            }
            __write_bytes_field(&mut out, 6, &list);
        }
        SaberValue::Map(entries) => {
            let mut map = Vec::new();
            let mut keys: Vec<&String> = entries.keys().collect();
            keys.sort();
            for key in keys {
                let mut entry = Vec::new();
                if !key.is_empty() {
                    __write_string_field(&mut entry, 1, key);
                }
                let encoded = __encode_any(&entries[key], path, depth + 1)?;
                __write_len_field(&mut entry, 2, &encoded);
                __write_len_field(&mut map, 1, &entry);
            }
            __write_bytes_field(&mut out, 7, &map);
        }
        SaberValue::Bytes(_) => {
            return Err(format!(
                "{path}: value of type bytes is not JSON-compatible for type 'any'"
            ))
        }
    }
    Ok(out)
}

fn __encode_message_value(
    spec: &__SaberType,
    value: &SaberValue,
    path: &str,
    depth: usize,
) -> Result<Vec<u8>, String> {
    __check_depth(depth, path)?;
    match spec {
        __SaberType::Any => __encode_any(value, path, depth),
        __SaberType::List(item_spec) => {
            let SaberValue::List(items) = value else {
                return Err(format!("{path}: expected list value"));
            };
            let mut out = Vec::new();
            for (index, item) in items.iter().enumerate() {
                let item_path = format!("{path}[{index}]");
                if item_spec.is_message() {
                    let bytes = __encode_message_value(item_spec, item, &item_path, depth + 1)?;
                    __write_bytes_field(&mut out, 1, &bytes);
                } else {
                    __encode_scalar_field(&mut out, 1, item_spec, item, &item_path)?;
                }
            }
            Ok(out)
        }
        __SaberType::Map(value_spec) => {
            let SaberValue::Map(entries) = value else {
                return Err(format!("{path}: expected map value"));
            };
            let mut out = Vec::new();
            let mut keys: Vec<&String> = entries.keys().collect();
            keys.sort();
            for key in keys {
                let item = &entries[key];
                let item_path = format!("{path}[{}]", __py_repr_string(key));
                let mut entry = Vec::new();
                if !key.is_empty() {
                    __write_string_field(&mut entry, 1, key);
                }
                if value_spec.is_message() {
                    let bytes = __encode_message_value(value_spec, item, &item_path, depth + 1)?;
                    if !bytes.is_empty() {
                        __write_bytes_field(&mut entry, 2, &bytes);
                    }
                } else if !item.is_default_scalar() {
                    __encode_scalar_field(&mut entry, 2, value_spec, item, &item_path)?;
                }
                __write_len_field(&mut out, 1, &entry);
            }
            Ok(out)
        }
        _ => Err(format!(
            "{path}: unsupported message type {}",
            spec.kind_name()
        )),
    }
}

pub fn __saber_encode_payload(
    values: &[SaberValue],
    pins: &[(&str, &__SaberType)],
    direction: &str,
) -> Result<Vec<u8>, String> {
    if values.len() != pins.len() {
        return Err(if direction == "input" {
            format!(
                "node expects {} input value(s) but got {}",
                pins.len(),
                values.len()
            )
        } else {
            format!(
                "node produces {} output value(s) but got {}",
                pins.len(),
                values.len()
            )
        });
    }
    let mut out = Vec::new();
    for (index, ((name, spec), value)) in pins.iter().zip(values.iter()).enumerate() {
        let field = (index + 1) as u32;
        let path = format!("{direction} '{name}'");
        let canonical = __coerce_value(value, spec, &path, 0)?;
        if spec.is_message() {
            let bytes = __encode_message_value(spec, &canonical, &path, 0)?;
            __write_bytes_field(&mut out, field, &bytes);
        } else if !canonical.is_default_scalar() {
            __encode_scalar_field(&mut out, field, spec, &canonical, &path)?;
        }
    }
    Ok(out)
}

