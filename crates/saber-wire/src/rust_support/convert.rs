// Typed Rust conversion helpers for node parameters and outputs.
fn __type_error(path: &str, expected: &str, value: &SaberValue) -> String {
    format!("{path} expects {expected}, got {}", value.type_name())
}

pub fn __saber_as_bool(value: &SaberValue, path: &str) -> Result<bool, String> {
    match value {
        SaberValue::Bool(value) => Ok(*value),
        other => Err(__type_error(path, "bool", other)),
    }
}

pub fn __saber_as_i64(value: &SaberValue, path: &str) -> Result<i64, String> {
    match value {
        SaberValue::Int(value) => Ok(*value),
        other => Err(__type_error(path, "int", other)),
    }
}

pub fn __saber_as_f64(value: &SaberValue, path: &str) -> Result<f64, String> {
    match value {
        SaberValue::Float(value) => Ok(*value),
        SaberValue::Int(value) => Ok(*value as f64),
        other => Err(__type_error(path, "float", other)),
    }
}

pub fn __saber_as_string(value: &SaberValue, path: &str) -> Result<String, String> {
    match value {
        SaberValue::String(value) => Ok(value.clone()),
        other => Err(__type_error(path, "string", other)),
    }
}

pub fn __saber_as_bytes(value: &SaberValue, path: &str) -> Result<Vec<u8>, String> {
    match value {
        SaberValue::Bytes(value) => Ok(value.clone()),
        other => Err(__type_error(path, "bytes", other)),
    }
}

pub fn __saber_as_list<T, F>(
    value: &SaberValue,
    path: &str,
    mut convert: F,
) -> Result<Vec<T>, String>
where
    F: FnMut(&SaberValue, &str) -> Result<T, String>,
{
    match value {
        SaberValue::List(items) => {
            let mut result = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let item_path = format!("{path}[{index}]");
                result.push(convert(item, &item_path)?);
            }
            Ok(result)
        }
        other => Err(__type_error(path, "list", other)),
    }
}

pub fn __saber_as_map<T, F>(
    value: &SaberValue,
    path: &str,
    mut convert: F,
) -> Result<HashMap<String, T>, String>
where
    F: FnMut(&SaberValue, &str) -> Result<T, String>,
{
    match value {
        SaberValue::Map(entries) => {
            let mut result = HashMap::new();
            let mut keys: Vec<&String> = entries.keys().collect();
            keys.sort();
            for key in keys {
                let item_path = format!("{path}[{}]", __py_repr_string(key));
                result.insert(key.clone(), convert(&entries[key], &item_path)?);
            }
            Ok(result)
        }
        other => Err(__type_error(path, "map", other)),
    }
}

pub fn __saber_from_bool(value: bool) -> SaberValue {
    SaberValue::Bool(value)
}

pub fn __saber_from_i64(value: i64) -> SaberValue {
    SaberValue::Int(value)
}

pub fn __saber_from_f64(value: f64) -> SaberValue {
    SaberValue::Float(value)
}

pub fn __saber_from_string(value: String) -> SaberValue {
    SaberValue::String(value)
}

pub fn __saber_from_bytes(value: Vec<u8>) -> SaberValue {
    SaberValue::Bytes(value)
}

pub fn __saber_from_list<T, F>(values: Vec<T>, mut convert: F) -> SaberValue
where
    F: FnMut(T) -> SaberValue,
{
    SaberValue::List(values.into_iter().map(&mut convert).collect())
}

pub fn __saber_from_map<T, F>(values: HashMap<String, T>, mut convert: F) -> SaberValue
where
    F: FnMut(T) -> SaberValue,
{
    let mut result = HashMap::new();
    for (key, value) in values {
        result.insert(key, convert(value));
    }
    SaberValue::Map(result)
}

