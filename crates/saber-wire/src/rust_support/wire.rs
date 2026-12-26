// Low-level protobuf field read/write helpers.
fn __write_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
}

fn __write_tag(out: &mut Vec<u8>, field: u32, wire: u8) {
    __write_varint(out, ((field as u64) << 3) | (wire as u64));
}

fn __write_len_field(out: &mut Vec<u8>, field: u32, bytes: &[u8]) {
    __write_tag(out, field, __WIRE_LENGTH_DELIMITED);
    __write_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

fn __write_bool_field(out: &mut Vec<u8>, field: u32, value: bool) {
    __write_tag(out, field, __WIRE_VARINT);
    __write_varint(out, if value { 1 } else { 0 });
}

fn __write_int32_field(out: &mut Vec<u8>, field: u32, value: i32) {
    __write_tag(out, field, __WIRE_VARINT);
    __write_varint(out, value as i64 as u64);
}

fn __write_uint64_field(out: &mut Vec<u8>, field: u32, value: u64) {
    __write_tag(out, field, __WIRE_VARINT);
    __write_varint(out, value);
}

fn __write_i64_field(out: &mut Vec<u8>, field: u32, value: i64) {
    __write_tag(out, field, __WIRE_VARINT);
    let zigzag = ((value << 1) ^ (value >> 63)) as u64;
    __write_varint(out, zigzag);
}

fn __write_f64_field(out: &mut Vec<u8>, field: u32, value: f64) {
    __write_tag(out, field, __WIRE_FIXED64);
    out.extend_from_slice(&value.to_bits().to_le_bytes());
}

fn __write_string_field(out: &mut Vec<u8>, field: u32, value: &str) {
    __write_len_field(out, field, value.as_bytes());
}

fn __write_bytes_field(out: &mut Vec<u8>, field: u32, value: &[u8]) {
    __write_len_field(out, field, value);
}

fn __read_bool_field(reader: &mut __SaberReader, wire: u8, path: &str) -> Result<bool, String> {
    if wire != __WIRE_VARINT {
        return Err(format!("{path}: expected varint wire type for bool, got {wire}"));
    }
    Ok(reader.read_varint()? != 0)
}

fn __read_i64_field(reader: &mut __SaberReader, wire: u8, path: &str) -> Result<i64, String> {
    if wire != __WIRE_VARINT {
        return Err(format!("{path}: expected varint wire type for int, got {wire}"));
    }
    let raw = reader.read_varint()?;
    Ok(((raw >> 1) as i64) ^ (-((raw & 1) as i64)))
}

fn __read_f64_field(reader: &mut __SaberReader, wire: u8, path: &str) -> Result<f64, String> {
    if wire != __WIRE_FIXED64 {
        return Err(format!("{path}: expected fixed64 wire type for float, got {wire}"));
    }
    let value = f64::from_bits(reader.read_fixed64()?);
    if !value.is_finite() {
        return Err(format!("{path}: non-finite float is not canonical"));
    }
    Ok(value)
}

fn __read_string_field(
    reader: &mut __SaberReader,
    wire: u8,
    path: &str,
) -> Result<String, String> {
    if wire != __WIRE_LENGTH_DELIMITED {
        return Err(format!(
            "{path}: expected length-delimited wire type for string, got {wire}"
        ));
    }
    let bytes = reader.read_len()?;
    String::from_utf8(bytes.to_vec())
        .map_err(|error| format!("{path}: invalid UTF-8 string: {error}"))
}

fn __read_bytes_field(
    reader: &mut __SaberReader,
    wire: u8,
    path: &str,
) -> Result<Vec<u8>, String> {
    if wire != __WIRE_LENGTH_DELIMITED {
        return Err(format!(
            "{path}: expected length-delimited wire type for bytes, got {wire}"
        ));
    }
    Ok(reader.read_len()?.to_vec())
}

fn __check_depth(depth: usize, path: &str) -> Result<(), String> {
    if depth > __SABER_MAX_NESTING_DEPTH {
        return Err(format!(
            "{path}: maximum nesting depth exceeded (limit {__SABER_MAX_NESTING_DEPTH})"
        ));
    }
    Ok(())
}

