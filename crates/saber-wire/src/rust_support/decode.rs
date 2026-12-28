// Node payload decoding and canonical validation.
fn __default_scalar(spec: &__SaberType) -> SaberValue {
    match spec {
        __SaberType::Bool => SaberValue::Bool(false),
        __SaberType::Int => SaberValue::Int(0),
        __SaberType::Float => SaberValue::Float(0.0),
        __SaberType::String => SaberValue::String(String::new()),
        __SaberType::Bytes => SaberValue::Bytes(Vec::new()),
        _ => SaberValue::Null,
    }
}

fn __decode_scalar(
    reader: &mut __SaberReader,
    wire: u8,
    spec: &__SaberType,
    path: &str,
) -> Result<SaberValue, String> {
    match spec {
        __SaberType::Bool => {
            let value = __read_bool_field(reader, wire, path)?;
            Ok(SaberValue::Bool(value))
        }
        __SaberType::Int => {
            let value = __read_i64_field(reader, wire, path)?;
            Ok(SaberValue::Int(value))
        }
        __SaberType::Float => {
            let value = __read_f64_field(reader, wire, path)?;
            Ok(SaberValue::Float(value))
        }
        __SaberType::String => {
            let value = __read_string_field(reader, wire, path)?;
            Ok(SaberValue::String(value))
        }
        __SaberType::Bytes => {
            let value = __read_bytes_field(reader, wire, path)?;
            Ok(SaberValue::Bytes(value))
        }
        _ => Err(format!(
            "{path}: unsupported scalar type {}",
            spec.kind_name()
        )),
    }
}

fn __decode_any_list(data: &[u8], path: &str, depth: usize) -> Result<Vec<SaberValue>, String> {
    __check_depth(depth, path)?;
    let mut reader = __SaberReader::new(data);
    let mut items = Vec::new();
    while let Some((field, wire)) = reader.next_field()? {
        if field == 1 {
            if wire != __WIRE_LENGTH_DELIMITED {
                return Err(format!(
                    "{path}: expected length-delimited wire type for Value list item, got {wire}"
                ));
            }
            items.push(__decode_saber_any(reader.read_len()?, path, depth)?);
        } else {
            reader.skip(wire)?;
        }
    }
    Ok(items)
}

fn __decode_any_map(
    data: &[u8],
    path: &str,
    depth: usize,
) -> Result<HashMap<String, SaberValue>, String> {
    __check_depth(depth, path)?;
    let mut reader = __SaberReader::new(data);
    let mut map = HashMap::new();
    while let Some((field, wire)) = reader.next_field()? {
        if field == 1 {
            if wire != __WIRE_LENGTH_DELIMITED {
                return Err(format!(
                    "{path}: expected length-delimited map entry, got {wire}"
                ));
            }
            let mut entry_reader = __SaberReader::new(reader.read_len()?);
            let mut key = String::new();
            let mut value: Option<SaberValue> = None;
            while let Some((entry_field, entry_wire)) = entry_reader.next_field()? {
                match entry_field {
                    1 => key = __read_string_field(&mut entry_reader, entry_wire, path)?,
                    2 => {
                        if entry_wire != __WIRE_LENGTH_DELIMITED {
                            return Err(format!(
                                "{path}: expected length-delimited Value value, got {entry_wire}"
                            ));
                        }
                        value = Some(__decode_saber_any(
                            entry_reader.read_len()?,
                            path,
                            depth,
                        )?);
                    }
                    _ => entry_reader.skip(entry_wire)?,
                }
            }
            let value = value.ok_or_else(|| format!("{path}: empty 'Value' value"))?;
            map.insert(key, value);
        } else {
            reader.skip(wire)?;
        }
    }
    Ok(map)
}

fn __decode_saber_any(data: &[u8], path: &str, depth: usize) -> Result<SaberValue, String> {
    __check_depth(depth, path)?;
    let mut reader = __SaberReader::new(data);
    let mut value: Option<SaberValue> = None;
    while let Some((field, wire)) = reader.next_field()? {
        match field {
            1 => {
                let _ = __read_bool_field(&mut reader, wire, path)?;
                value = Some(SaberValue::Null);
            }
            2 => {
                value = Some(SaberValue::Bool(__read_bool_field(
                    &mut reader, wire, path,
                )?))
            }
            3 => {
                value = Some(SaberValue::Int(__read_i64_field(
                    &mut reader, wire, path,
                )?))
            }
            4 => {
                value = Some(SaberValue::Float(__read_f64_field(
                    &mut reader, wire, path,
                )?))
            }
            5 => {
                value = Some(SaberValue::String(__read_string_field(
                    &mut reader, wire, path,
                )?))
            }
            6 => {
                if wire != __WIRE_LENGTH_DELIMITED {
                    return Err(format!(
                        "{path}: expected length-delimited Value list, got {wire}"
                    ));
                }
                let items = __decode_any_list(reader.read_len()?, path, depth + 1)?;
                value = Some(match value {
                    Some(SaberValue::List(mut existing)) => {
                        existing.extend(items);
                        SaberValue::List(existing)
                    }
                    _ => SaberValue::List(items),
                });
            }
            7 => {
                if wire != __WIRE_LENGTH_DELIMITED {
                    return Err(format!(
                        "{path}: expected length-delimited Value map, got {wire}"
                    ));
                }
                let entries = __decode_any_map(reader.read_len()?, path, depth + 1)?;
                value = Some(match value {
                    Some(SaberValue::Map(mut existing)) => {
                        existing.extend(entries);
                        SaberValue::Map(existing)
                    }
                    _ => SaberValue::Map(entries),
                });
            }
            8 => {
                if wire != __WIRE_LENGTH_DELIMITED {
                    return Err(format!(
                        "{path}: expected length-delimited Value bytes, got {wire}"
                    ));
                }
                value = Some(SaberValue::Bytes(reader.read_len()?.to_vec()));
            }
            _ => reader.skip(wire)?,
        }
    }
    value.ok_or_else(|| format!("{path}: empty 'Value' value"))
}

fn __decode_list(
    data: &[u8],
    item_spec: &__SaberType,
    path: &str,
    depth: usize,
) -> Result<SaberValue, String> {
    __check_depth(depth, path)?;
    let mut reader = __SaberReader::new(data);
    let mut items = Vec::new();
    while let Some((field, wire)) = reader.next_field()? {
        if field != 1 {
            reader.skip(wire)?;
            continue;
        }
        let item_path = format!("{path}[{}]", items.len());
        match item_spec {
            __SaberType::Bool | __SaberType::Int => match wire {
                __WIRE_VARINT => {
                    let raw = reader.read_varint()?;
                    items.push(if matches!(item_spec, __SaberType::Bool) {
                        SaberValue::Bool(raw != 0)
                    } else {
                        SaberValue::Int(((raw >> 1) as i64) ^ (-((raw & 1) as i64)))
                    });
                }
                __WIRE_LENGTH_DELIMITED => {
                    let packed = reader.read_len()?;
                    let mut packed_reader = __SaberReader::new(packed);
                    while packed_reader.remaining() > 0 {
                        let raw = packed_reader.read_varint()?;
                        items.push(if matches!(item_spec, __SaberType::Bool) {
                            SaberValue::Bool(raw != 0)
                        } else {
                            SaberValue::Int(((raw >> 1) as i64) ^ (-((raw & 1) as i64)))
                        });
                    }
                }
                other => {
                    return Err(format!(
                        "{item_path}: expected varint or packed wire type, got {other}"
                    ))
                }
            },
            __SaberType::Float => match wire {
                __WIRE_FIXED64 => {
                    let bits = reader.read_fixed64()?;
                    let value = f64::from_bits(bits);
                    if !value.is_finite() {
                        return Err(format!("{item_path}: non-finite float is not canonical"));
                    }
                    items.push(SaberValue::Float(value));
                }
                __WIRE_LENGTH_DELIMITED => {
                    let packed = reader.read_len()?;
                    if packed.len() % 8 != 0 {
                        return Err(format!("{path}: packed double field has invalid length"));
                    }
                    let mut packed_reader = __SaberReader::new(packed);
                    while packed_reader.remaining() > 0 {
                        let bits = packed_reader.read_fixed64()?;
                        let value = f64::from_bits(bits);
                        if !value.is_finite() {
                            return Err(format!(
                                "{item_path}: non-finite float is not canonical"
                            ));
                        }
                        items.push(SaberValue::Float(value));
                    }
                }
                other => {
                    return Err(format!(
                        "{item_path}: expected fixed64 or packed wire type, got {other}"
                    ))
                }
            },
            __SaberType::String | __SaberType::Bytes => {
                items.push(__decode_scalar(&mut reader, wire, item_spec, &item_path)?);
            }
            _ => {
                if wire != __WIRE_LENGTH_DELIMITED {
                    return Err(format!(
                        "{item_path}: expected length-delimited wire type for {}, got {wire}",
                        item_spec.kind_name()
                    ));
                }
                let nested = reader.read_len()?;
                items.push(__decode_message_value(
                    nested,
                    item_spec,
                    &item_path,
                    depth + 1,
                )?);
            }
        }
    }
    Ok(SaberValue::List(items))
}

fn __decode_map(
    data: &[u8],
    value_spec: &__SaberType,
    path: &str,
    depth: usize,
) -> Result<SaberValue, String> {
    __check_depth(depth, path)?;
    let mut reader = __SaberReader::new(data);
    let mut map = HashMap::new();
    while let Some((field, wire)) = reader.next_field()? {
        if field != 1 {
            reader.skip(wire)?;
            continue;
        }
        if wire != __WIRE_LENGTH_DELIMITED {
            return Err(format!(
                "{path}: expected length-delimited map entry, got {wire}"
            ));
        }
        let entry = reader.read_len()?;
        let (key, value) = __decode_map_entry(entry, value_spec, path, depth)?;
        map.insert(key, value);
    }
    Ok(SaberValue::Map(map))
}

fn __decode_map_entry(
    data: &[u8],
    value_spec: &__SaberType,
    path: &str,
    depth: usize,
) -> Result<(String, SaberValue), String> {
    let mut reader = __SaberReader::new(data);
    let mut key = String::new();
    let mut scalar_value: Option<SaberValue> = None;
    let mut message_value: Option<Vec<u8>> = None;
    let mut message_present = false;
    while let Some((field, wire)) = reader.next_field()? {
        match field {
            1 => {
                if wire != __WIRE_LENGTH_DELIMITED {
                    return Err(format!(
                        "{path}: expected length-delimited map key, got {wire}"
                    ));
                }
                let raw = reader.read_len()?;
                key = String::from_utf8(raw.to_vec())
                    .map_err(|error| format!("{path}: invalid UTF-8 string: {error}"))?;
            }
            2 => {
                let item_path = format!("{path}[{}]", __py_repr_string(&key));
                if value_spec.is_message() {
                    if wire != __WIRE_LENGTH_DELIMITED {
                        return Err(format!(
                            "{item_path}: expected length-delimited wire type, got {wire}"
                        ));
                    }
                    let chunk = reader.read_len()?;
                    match &mut message_value {
                        Some(buffer) => buffer.extend_from_slice(chunk),
                        None => message_value = Some(chunk.to_vec()),
                    }
                    message_present = true;
                } else {
                    scalar_value = Some(__decode_scalar(&mut reader, wire, value_spec, &item_path)?);
                }
            }
            _ => reader.skip(wire)?,
        }
    }
    let item_path = format!("{path}[{}]", __py_repr_string(&key));
    let value = if value_spec.is_message() {
        if message_present {
            __decode_message_value(
                message_value.as_deref().unwrap_or(&[]),
                value_spec,
                &item_path,
                depth + 1,
            )?
        } else {
            match value_spec {
                __SaberType::Value => return Err(format!("{item_path}: empty 'Value' value")),
                __SaberType::List(_) => SaberValue::List(Vec::new()),
                __SaberType::Map(_) => SaberValue::Map(HashMap::new()),
                _ => unreachable!(),
            }
        }
    } else {
        scalar_value.unwrap_or_else(|| __default_scalar(value_spec))
    };
    Ok((key, value))
}

fn __decode_message_value(
    data: &[u8],
    spec: &__SaberType,
    path: &str,
    depth: usize,
) -> Result<SaberValue, String> {
    __check_depth(depth, path)?;
    match spec {
        __SaberType::Value => __decode_saber_any(data, path, depth),
        __SaberType::List(item) => __decode_list(data, item, path, depth),
        __SaberType::Map(value) => __decode_map(data, value, path, depth),
        _ => Err(format!(
            "{path}: unsupported message type {}",
            spec.kind_name()
        )),
    }
}

pub fn __saber_decode_payload(
    data: &[u8],
    pins: &[(&str, &__SaberType)],
    direction: &str,
) -> Result<Vec<SaberValue>, String> {
    if data.len() > __SABER_MAX_MESSAGE_BYTES {
        return Err(format!(
            "cannot decode node {direction} payload: message exceeds {__SABER_MAX_MESSAGE_BYTES} bytes"
        ));
    }
    let mut reader = __SaberReader::new(data);
    let mut scalar_values: Vec<Option<SaberValue>> = (0..pins.len()).map(|_| None).collect();
    let mut message_buffers: Vec<Option<Vec<u8>>> = (0..pins.len()).map(|_| None).collect();
    while let Some((field, wire)) = reader.next_field()? {
        if field >= 1 && field <= pins.len() as u32 {
            let index = (field - 1) as usize;
            let (name, spec) = pins[index];
            let path = format!("{direction} '{name}'");
            if spec.is_message() {
                if wire != __WIRE_LENGTH_DELIMITED {
                    return Err(format!(
                        "{path}: expected length-delimited wire type for {}, got {wire}",
                        spec.kind_name()
                    ));
                }
                let chunk = reader.read_len()?;
                match &mut message_buffers[index] {
                    Some(buffer) => buffer.extend_from_slice(chunk),
                    None => message_buffers[index] = Some(chunk.to_vec()),
                }
            } else {
                scalar_values[index] = Some(__decode_scalar(&mut reader, wire, spec, &path)?);
            }
        } else {
            reader.skip(wire)?;
        }
    }
    let mut output = Vec::with_capacity(pins.len());
    for (index, (name, spec)) in pins.iter().enumerate() {
        let path = format!("{direction} '{name}'");
        if spec.is_message() {
            match &message_buffers[index] {
                Some(bytes) => output.push(__decode_message_value(bytes, spec, &path, 0)?),
                None => match spec {
                    __SaberType::List(_) => output.push(SaberValue::List(Vec::new())),
                    __SaberType::Map(_) => output.push(SaberValue::Map(HashMap::new())),
                    __SaberType::Value => {
                        return Err(format!("{path}: missing value for type 'Value'"))
                    }
                    _ => unreachable!(),
                },
            }
        } else if let Some(value) = scalar_values[index].take() {
            output.push(value);
        } else {
            output.push(__default_scalar(spec));
        }
    }
    Ok(output)
}

