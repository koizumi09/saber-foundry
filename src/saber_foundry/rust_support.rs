#![allow(dead_code, unused_imports, non_snake_case)]

use std::collections::HashMap;
use std::io::{Read, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};

#[derive(Clone, Debug, PartialEq)]
pub enum SaberValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    List(Vec<SaberValue>),
    Map(HashMap<String, SaberValue>),
}

impl Default for SaberValue {
    fn default() -> Self {
        SaberValue::Null
    }
}

pub struct __SaberReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> __SaberReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn read_varint(&mut self) -> Result<u64, String> {
        let mut result: u64 = 0;
        let mut shift = 0u32;
        loop {
            if self.pos >= self.data.len() {
                return Err("unexpected end of protobuf message".to_string());
            }
            let byte = self.data[self.pos];
            self.pos += 1;
            if shift >= 64 {
                return Err("protobuf varint overflow".to_string());
            }
            result |= ((byte & 0x7f) as u64) << shift;
            if byte & 0x80 == 0 {
                return Ok(result);
            }
            shift += 7;
        }
    }

    fn next_field(&mut self) -> Result<Option<(u32, u8)>, String> {
        if self.pos >= self.data.len() {
            return Ok(None);
        }
        let key = self.read_varint()?;
        let field = (key >> 3) as u32;
        let wire = (key & 7) as u8;
        if field == 0 {
            return Err("protobuf field number 0 is invalid".to_string());
        }
        Ok(Some((field, wire)))
    }

    fn read_len(&mut self) -> Result<&'a [u8], String> {
        let len = self.read_varint()? as usize;
        if len > self.remaining() {
            return Err("protobuf length-delimited field overruns message".to_string());
        }
        let start = self.pos;
        self.pos += len;
        Ok(&self.data[start..self.pos])
    }

    fn read_fixed64(&mut self) -> Result<u64, String> {
        if self.remaining() < 8 {
            return Err("unexpected end of fixed64 field".to_string());
        }
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&self.data[self.pos..self.pos + 8]);
        self.pos += 8;
        Ok(u64::from_le_bytes(bytes))
    }

    fn read_fixed32(&mut self) -> Result<u32, String> {
        if self.remaining() < 4 {
            return Err("unexpected end of fixed32 field".to_string());
        }
        let mut bytes = [0u8; 4];
        bytes.copy_from_slice(&self.data[self.pos..self.pos + 4]);
        self.pos += 4;
        Ok(u32::from_le_bytes(bytes))
    }

    fn skip(&mut self, wire: u8) -> Result<(), String> {
        match wire {
            0 => {
                self.read_varint()?;
            }
            1 => {
                self.read_fixed64()?;
            }
            2 => {
                self.read_len()?;
            }
            5 => {
                self.read_fixed32()?;
            }
            other => {
                return Err(format!("unsupported protobuf wire type {other}"));
            }
        }
        Ok(())
    }
}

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
    __write_tag(out, field, 2);
    __write_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

fn __write_bool_field(out: &mut Vec<u8>, field: u32, value: bool) {
    __write_tag(out, field, 0);
    __write_varint(out, if value { 1 } else { 0 });
}

fn __write_int32_field(out: &mut Vec<u8>, field: u32, value: i32) {
    __write_tag(out, field, 0);
    __write_varint(out, value as u64);
}

fn __write_i64_field(out: &mut Vec<u8>, field: u32, value: i64) {
    __write_tag(out, field, 0);
    let zigzag = ((value << 1) ^ (value >> 63)) as u64;
    __write_varint(out, zigzag);
}

fn __write_f64_field(out: &mut Vec<u8>, field: u32, value: f64) {
    __write_tag(out, field, 1);
    out.extend_from_slice(&value.to_bits().to_le_bytes());
}

fn __write_string_field(out: &mut Vec<u8>, field: u32, value: &str) {
    __write_len_field(out, field, value.as_bytes());
}

fn __write_bytes_field(out: &mut Vec<u8>, field: u32, value: &[u8]) {
    __write_len_field(out, field, value);
}

fn __read_bool_field(reader: &mut __SaberReader, wire: u8) -> Result<bool, String> {
    if wire != 0 {
        return Err(format!("expected varint wire type for bool, got {wire}"));
    }
    Ok(reader.read_varint()? != 0)
}

fn __read_i64_field(reader: &mut __SaberReader, wire: u8) -> Result<i64, String> {
    if wire != 0 {
        return Err(format!("expected varint wire type for int, got {wire}"));
    }
    let raw = reader.read_varint()?;
    Ok(((raw >> 1) as i64) ^ (-((raw & 1) as i64)))
}

fn __read_f64_field(reader: &mut __SaberReader, wire: u8) -> Result<f64, String> {
    if wire != 1 {
        return Err(format!("expected fixed64 wire type for float, got {wire}"));
    }
    Ok(f64::from_bits(reader.read_fixed64()?))
}

fn __read_string_field(reader: &mut __SaberReader, wire: u8) -> Result<String, String> {
    if wire != 2 {
        return Err(format!("expected length-delimited wire type for string, got {wire}"));
    }
    let bytes = reader.read_len()?;
    String::from_utf8(bytes.to_vec()).map_err(|error| format!("invalid UTF-8 string: {error}"))
}

fn __read_bytes_field(reader: &mut __SaberReader, wire: u8) -> Result<Vec<u8>, String> {
    if wire != 2 {
        return Err(format!("expected length-delimited wire type for bytes, got {wire}"));
    }
    Ok(reader.read_len()?.to_vec())
}

fn __saber_packed_bools(data: &[u8]) -> Result<Vec<bool>, String> {
    let mut reader = __SaberReader::new(data);
    let mut out = Vec::new();
    while reader.remaining() > 0 {
        out.push(reader.read_varint()? != 0);
    }
    Ok(out)
}

fn __saber_packed_i64s(data: &[u8]) -> Result<Vec<i64>, String> {
    let mut reader = __SaberReader::new(data);
    let mut out = Vec::new();
    while reader.remaining() > 0 {
        let raw = reader.read_varint()?;
        out.push(((raw >> 1) as i64) ^ (-((raw & 1) as i64)));
    }
    Ok(out)
}

fn __saber_packed_f64s(data: &[u8]) -> Result<Vec<f64>, String> {
    if data.len() % 8 != 0 {
        return Err("packed double field has invalid length".to_string());
    }
    let mut reader = __SaberReader::new(data);
    let mut out = Vec::new();
    while reader.remaining() > 0 {
        out.push(f64::from_bits(reader.read_fixed64()?));
    }
    Ok(out)
}

fn __decode_saber_any_list(data: &[u8]) -> Result<Vec<SaberValue>, String> {
    let mut reader = __SaberReader::new(data);
    let mut items = Vec::new();
    while let Some((field, wire)) = reader.next_field()? {
        if field == 1 {
            if wire != 2 {
                return Err("SaberAnyList.values must be length-delimited".to_string());
            }
            items.push(__decode_saber_any(reader.read_len()?)?);
        } else {
            reader.skip(wire)?;
        }
    }
    Ok(items)
}

fn __decode_saber_any_map(data: &[u8]) -> Result<HashMap<String, SaberValue>, String> {
    let mut reader = __SaberReader::new(data);
    let mut map = HashMap::new();
    while let Some((field, wire)) = reader.next_field()? {
        if field == 1 {
            if wire != 2 {
                return Err("SaberAnyMap.entries must be length-delimited".to_string());
            }
            let mut entry_reader = __SaberReader::new(reader.read_len()?);
            let mut key = String::new();
            let mut value = SaberValue::Null;
            while let Some((entry_field, entry_wire)) = entry_reader.next_field()? {
                match entry_field {
                    1 => key = __read_string_field(&mut entry_reader, entry_wire)?,
                    2 => {
                        if entry_wire != 2 {
                            return Err("SaberAnyMapEntry.value must be length-delimited".to_string());
                        }
                        value = __decode_saber_any(entry_reader.read_len()?)?;
                    }
                    _ => entry_reader.skip(entry_wire)?,
                }
            }
            map.insert(key, value);
        } else {
            reader.skip(wire)?;
        }
    }
    Ok(map)
}

fn __decode_saber_any(data: &[u8]) -> Result<SaberValue, String> {
    let mut reader = __SaberReader::new(data);
    let mut value: Option<SaberValue> = None;
    while let Some((field, wire)) = reader.next_field()? {
        match field {
            1 => {
                let _ = __read_bool_field(&mut reader, wire)?;
                value = Some(SaberValue::Null);
            }
            2 => value = Some(SaberValue::Bool(__read_bool_field(&mut reader, wire)?)),
            3 => value = Some(SaberValue::Int(__read_i64_field(&mut reader, wire)?)),
            4 => value = Some(SaberValue::Float(__read_f64_field(&mut reader, wire)?)),
            5 => value = Some(SaberValue::String(__read_string_field(&mut reader, wire)?)),
            6 => {
                if wire != 2 {
                    return Err("SaberAny.list_value must be length-delimited".to_string());
                }
                value = Some(SaberValue::List(__decode_saber_any_list(reader.read_len()?)?));
            }
            7 => {
                if wire != 2 {
                    return Err("SaberAny.map_value must be length-delimited".to_string());
                }
                value = Some(SaberValue::Map(__decode_saber_any_map(reader.read_len()?)?));
            }
            _ => reader.skip(wire)?,
        }
    }
    value.ok_or_else(|| "empty SaberAny value".to_string())
}

fn __encode_saber_any_list(values: &[SaberValue]) -> Vec<u8> {
    let mut out = Vec::new();
    for item in values {
        let encoded = __encode_saber_any(item);
        __write_len_field(&mut out, 1, &encoded);
    }
    out
}

fn __encode_saber_any_map(map: &HashMap<String, SaberValue>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort();
    for key in keys {
        let value = &map[key];
        let mut entry = Vec::new();
        __write_string_field(&mut entry, 1, key);
        let encoded = __encode_saber_any(value);
        __write_len_field(&mut entry, 2, &encoded);
        __write_len_field(&mut out, 1, &entry);
    }
    out
}

fn __encode_saber_any(value: &SaberValue) -> Vec<u8> {
    let mut out = Vec::new();
    match value {
        SaberValue::Null => __write_bool_field(&mut out, 1, true),
        SaberValue::Bool(item) => __write_bool_field(&mut out, 2, *item),
        SaberValue::Int(item) => __write_i64_field(&mut out, 3, *item),
        SaberValue::Float(item) => __write_f64_field(&mut out, 4, *item),
        SaberValue::String(item) => __write_string_field(&mut out, 5, item),
        SaberValue::List(items) => {
            let encoded = __encode_saber_any_list(items);
            __write_len_field(&mut out, 6, &encoded);
        }
        SaberValue::Map(map) => {
            let encoded = __encode_saber_any_map(map);
            __write_len_field(&mut out, 7, &encoded);
        }
    }
    out
}

pub fn __saber_worker_main<D, E>(prepare: E, dispatch: D) -> i32
where
    D: Fn(&[u8]) -> Result<Vec<u8>, (u8, String, String)>,
    E: FnOnce() -> Result<(Box<dyn Read>, Box<dyn Write>), String>,
{
    let (mut input, mut output) = match prepare() {
        Ok(pair) => pair,
        Err(message) => {
            eprintln!("saber rust worker: {message}");
            return 2;
        }
    };

    loop {
        let mut length_bytes = [0u8; 4];
        let mut first = [0u8; 1];
        match input.read(&mut first) {
            Ok(0) => return 0,
            Ok(_) => {
                length_bytes[0] = first[0];
            }
            Err(error) => {
                eprintln!("saber rust worker: failed to read request: {error}");
                return 1;
            }
        }
        if let Err(error) = input.read_exact(&mut length_bytes[1..]) {
            eprintln!("saber rust worker: failed to read request length: {error}");
            return 1;
        }
        let length = u32::from_be_bytes(length_bytes) as usize;
        if length > 256 * 1024 * 1024 {
            eprintln!("saber rust worker: request frame is too large");
            return 1;
        }
        let mut request_bytes = vec![0u8; length];
        if let Err(error) = input.read_exact(&mut request_bytes) {
            eprintln!("saber rust worker: failed to read request body: {error}");
            return 1;
        }

        let mut inputs: Vec<u8> = Vec::new();
        let mut reader = __SaberReader::new(&request_bytes);
        let decode_result: Result<(), String> = (|| {
            while let Some((field, wire)) = reader.next_field()? {
                if field == 2 {
                    if wire != 2 {
                        return Err("WorkerRequest.inputs must be length-delimited".to_string());
                    }
                    inputs = reader.read_len()?.to_vec();
                } else {
                    reader.skip(wire)?;
                }
            }
            Ok(())
        })();
        let response = match decode_result {
            Err(message) => {
                let mut response = Vec::new();
                __write_int32_field(&mut response, 1, 2);
                __write_string_field(&mut response, 3, "ProtocolError");
                __write_string_field(&mut response, 4, &message);
                __write_string_field(&mut response, 5, &message);
                response
            }
            Ok(()) => {
                let outcome = catch_unwind(AssertUnwindSafe(|| dispatch(&inputs)));
                match outcome {
                    Ok(Ok(outputs)) => {
                        let mut response = Vec::new();
                        __write_int32_field(&mut response, 1, 0);
                        if !outputs.is_empty() {
                            __write_len_field(&mut response, 2, &outputs);
                        }
                        response
                    }
                    Ok(Err((status, error_type, message))) => {
                        let mut response = Vec::new();
                        __write_int32_field(&mut response, 1, status as i32);
                        __write_string_field(&mut response, 3, &error_type);
                        __write_string_field(&mut response, 4, &message);
                        __write_string_field(&mut response, 5, &message);
                        response
                    }
                    Err(payload) => {
                        let message = if let Some(text) = payload.downcast_ref::<&str>() {
                            (*text).to_string()
                        } else if let Some(text) = payload.downcast_ref::<String>() {
                            text.clone()
                        } else {
                            "panic".to_string()
                        };
                        let mut response = Vec::new();
                        __write_int32_field(&mut response, 1, 1);
                        __write_string_field(&mut response, 3, "panic");
                        __write_string_field(&mut response, 4, &message);
                        __write_string_field(&mut response, 5, &message);
                        response
                    }
                }
            }
        };

        let mut frame = Vec::with_capacity(4 + response.len());
        frame.extend_from_slice(&(response.len() as u32).to_be_bytes());
        frame.extend_from_slice(&response);
        if let Err(error) = output.write_all(&frame).and_then(|_| output.flush()) {
            eprintln!("saber rust worker: failed to write response: {error}");
            return 1;
        }
    }
}

#[cfg(unix)]
pub fn __saber_open_transport() -> Result<(Box<dyn Read>, Box<dyn Write>), String> {
    use std::env;
    use std::fs::File;
    use std::os::fd::FromRawFd;

    let request_fd: i32 = env::var("SABER_REQUEST_FD")
        .map_err(|_| "SABER_REQUEST_FD is not set".to_string())?
        .parse()
        .map_err(|_| "SABER_REQUEST_FD is not a valid file descriptor".to_string())?;
    let response_fd: i32 = env::var("SABER_RESPONSE_FD")
        .map_err(|_| "SABER_RESPONSE_FD is not set".to_string())?
        .parse()
        .map_err(|_| "SABER_RESPONSE_FD is not a valid file descriptor".to_string())?;
    let input = unsafe { File::from_raw_fd(request_fd) };
    let output = unsafe { File::from_raw_fd(response_fd) };
    Ok((Box::new(input), Box::new(output)))
}

#[cfg(not(unix))]
pub fn __saber_open_transport() -> Result<(Box<dyn Read>, Box<dyn Write>), String> {
    Ok((Box::new(std::io::stdin()), Box::new(std::io::stdout())))
}
