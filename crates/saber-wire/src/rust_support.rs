#![allow(dead_code, unused_imports, non_snake_case)]

//! Standalone Rust worker support source.
//!
//! This file is compiled as part of `saber-wire` (to catch syntax/type errors)
//! and is also embedded verbatim into generated Rust node harnesses.  It must
//! therefore only depend on `std`.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};

pub const __SABER_WORKER_PROTOCOL_VERSION: u32 = 2;
pub const __SABER_MAX_MESSAGE_BYTES: usize = 256 * 1024 * 1024;
pub const __SABER_MAX_NESTING_DEPTH: usize = 128;

const __WIRE_VARINT: u8 = 0;
const __WIRE_FIXED64: u8 = 1;
const __WIRE_LENGTH_DELIMITED: u8 = 2;
const __WIRE_FIXED32: u8 = 5;

#[derive(Clone, Debug, PartialEq)]
pub enum SaberValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    Bytes(Vec<u8>),
    List(Vec<SaberValue>),
    Map(HashMap<String, SaberValue>),
}

impl Default for SaberValue {
    fn default() -> Self {
        SaberValue::Null
    }
}

impl SaberValue {
    fn type_name(&self) -> &'static str {
        match self {
            SaberValue::Null => "NoneType",
            SaberValue::Bool(_) => "bool",
            SaberValue::Int(_) => "int",
            SaberValue::Float(_) => "float",
            SaberValue::String(_) => "str",
            SaberValue::Bytes(_) => "bytes",
            SaberValue::List(_) => "list",
            SaberValue::Map(_) => "dict",
        }
    }

    fn is_default_scalar(&self) -> bool {
        match self {
            SaberValue::Bool(value) => !*value,
            SaberValue::Int(value) => *value == 0,
            SaberValue::Float(value) => value.to_bits() == 0,
            SaberValue::String(value) => value.is_empty(),
            SaberValue::Bytes(value) => value.is_empty(),
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum __SaberType {
    Bool,
    Int,
    Float,
    String,
    Bytes,
    Any,
    List(&'static __SaberType),
    Map(&'static __SaberType),
}

impl __SaberType {
    fn is_message(&self) -> bool {
        matches!(
            self,
            __SaberType::Any | __SaberType::List(_) | __SaberType::Map(_)
        )
    }

    fn kind_name(&self) -> &'static str {
        match self {
            __SaberType::Bool => "bool",
            __SaberType::Int => "int",
            __SaberType::Float => "float",
            __SaberType::String => "string",
            __SaberType::Bytes => "bytes",
            __SaberType::Any => "any",
            __SaberType::List(_) => "list",
            __SaberType::Map(_) => "map",
        }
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
        let mut shift: u32 = 0;
        for index in 0..10 {
            if self.pos >= self.data.len() {
                return Err("unexpected end of protobuf message".to_string());
            }
            let byte = self.data[self.pos];
            self.pos += 1;
            if index == 9 && byte > 1 {
                return Err("protobuf varint overflow".to_string());
            }
            result |= ((byte & 0x7f) as u64) << shift;
            if byte & 0x80 == 0 {
                return Ok(result);
            }
            shift += 7;
        }
        Err("protobuf varint overflow".to_string())
    }

    fn next_field(&mut self) -> Result<Option<(u32, u8)>, String> {
        if self.pos >= self.data.len() {
            return Ok(None);
        }
        let key = self.read_varint()?;
        let field = key >> 3;
        let wire = (key & 7) as u8;
        if field == 0 || field > 0x1fff_ffff {
            return Err("protobuf field number out of range".to_string());
        }
        Ok(Some((field as u32, wire)))
    }

    fn read_len(&mut self) -> Result<&'a [u8], String> {
        let len = self.read_varint()?;
        if len > self.remaining() as u64 {
            return Err("protobuf length-delimited field overruns message".to_string());
        }
        let start = self.pos;
        self.pos += len as usize;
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
            __WIRE_VARINT => {
                self.read_varint()?;
            }
            __WIRE_FIXED64 => {
                self.read_fixed64()?;
            }
            __WIRE_LENGTH_DELIMITED => {
                self.read_len()?;
            }
            __WIRE_FIXED32 => {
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
    let mut reader = __SaberReader::new(data);
    let mut items = Vec::new();
    while let Some((field, wire)) = reader.next_field()? {
        if field == 1 {
            if wire != __WIRE_LENGTH_DELIMITED {
                return Err(format!(
                    "{path}: expected length-delimited wire type for any list item, got {wire}"
                ));
            }
            items.push(__decode_saber_any(reader.read_len()?, path, depth + 1)?);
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
                                "{path}: expected length-delimited any value, got {entry_wire}"
                            ));
                        }
                        value = Some(__decode_saber_any(
                            entry_reader.read_len()?,
                            path,
                            depth + 1,
                        )?);
                    }
                    _ => entry_reader.skip(entry_wire)?,
                }
            }
            let value = value.ok_or_else(|| format!("{path}: empty 'any' value"))?;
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
                        "{path}: expected length-delimited any list, got {wire}"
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
                        "{path}: expected length-delimited any map, got {wire}"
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
            _ => reader.skip(wire)?,
        }
    }
    value.ok_or_else(|| format!("{path}: empty 'any' value"))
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
                __SaberType::Any => return Err(format!("{item_path}: empty 'any' value")),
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
        __SaberType::Any => __decode_saber_any(data, path, depth),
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
                    __SaberType::Any => {
                        return Err(format!("{path}: missing value for type 'any'"))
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

fn __decode_worker_request(data: &[u8]) -> Result<(u32, u64, String, Vec<u8>), String> {
    if data.len() > __SABER_MAX_MESSAGE_BYTES {
        return Err(format!(
            "protobuf message exceeds {__SABER_MAX_MESSAGE_BYTES} bytes"
        ));
    }
    let mut reader = __SaberReader::new(data);
    let mut protocol_version: u32 = 0;
    let mut request_id: u64 = 0;
    let mut node_name = String::new();
    let mut inputs = Vec::new();
    while let Some((field, wire)) = reader.next_field()? {
        match field {
            1 => {
                if wire != __WIRE_VARINT {
                    return Err(format!(
                        "WorkerRequest.protocol_version must be a varint (got wire type {wire})"
                    ));
                }
                let raw = reader.read_varint()?;
                protocol_version = u32::try_from(raw)
                    .map_err(|_| "WorkerRequest.protocol_version is outside the uint32 range".to_string())?;
            }
            2 => {
                if wire != __WIRE_VARINT {
                    return Err(format!(
                        "WorkerRequest.request_id must be a varint (got wire type {wire})"
                    ));
                }
                request_id = reader.read_varint()?;
            }
            3 => node_name = __read_string_field(&mut reader, wire, "WorkerRequest.node_name")?,
            4 => {
                let _ = __read_string_field(&mut reader, wire, "WorkerRequest.language")?;
            }
            5 => {
                let _ = __read_string_field(&mut reader, wire, "WorkerRequest.language_version")?;
            }
            6 => {
                let _ = __read_string_field(&mut reader, wire, "WorkerRequest.catalog_root")?;
            }
            7 => {
                let _ = __read_string_field(&mut reader, wire, "WorkerRequest.script_path")?;
            }
            8 => {
                let _ = __read_string_field(&mut reader, wire, "WorkerRequest.files")?;
            }
            9 => {
                if wire != __WIRE_LENGTH_DELIMITED {
                    return Err(format!(
                        "WorkerRequest.contract must be length-delimited (got wire type {wire})"
                    ));
                }
                let _ = reader.read_len()?;
            }
            10 => {
                if wire != __WIRE_LENGTH_DELIMITED {
                    return Err(format!(
                        "WorkerRequest.inputs must be length-delimited (got wire type {wire})"
                    ));
                }
                inputs = reader.read_len()?.to_vec();
            }
            11 => {
                if wire != __WIRE_VARINT {
                    return Err(format!(
                        "WorkerRequest.timeout_ms must be a varint (got wire type {wire})"
                    ));
                }
                let _ = reader.read_varint()?;
            }
            _ => reader.skip(wire)?,
        }
    }
    Ok((protocol_version, request_id, node_name, inputs))
}

fn __encode_worker_response(
    request_id: u64,
    status: i32,
    outputs: &[u8],
    error_type: &str,
    error_message: &str,
    error_stack: &str,
) -> Vec<u8> {
    let mut response = Vec::new();
    __write_uint64_field(&mut response, 1, __SABER_WORKER_PROTOCOL_VERSION as u64);
    if request_id != 0 {
        __write_uint64_field(&mut response, 2, request_id);
    }
    if status != 0 {
        __write_int32_field(&mut response, 3, status);
    }
    if !outputs.is_empty() {
        __write_len_field(&mut response, 4, outputs);
    }
    if !error_type.is_empty() {
        __write_string_field(&mut response, 5, error_type);
    }
    if !error_message.is_empty() {
        __write_string_field(&mut response, 6, error_message);
    }
    if !error_stack.is_empty() {
        __write_string_field(&mut response, 7, error_stack);
    }
    response
}

pub fn __saber_worker_main<D, E>(prepare: E, expected_node: &str, dispatch: D) -> i32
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
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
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
        if length > __SABER_MAX_MESSAGE_BYTES {
            eprintln!("saber rust worker: request frame is too large");
            return 1;
        }
        let mut request_bytes = vec![0u8; length];
        if let Err(error) = input.read_exact(&mut request_bytes) {
            eprintln!("saber rust worker: failed to read request body: {error}");
            return 1;
        }

        let (request_id, response) = match __decode_worker_request(&request_bytes) {
            Err(message) => (
                0u64,
                __encode_worker_response(
                    0,
                    2,
                    &[],
                    "ProtocolError",
                    &message,
                    &message,
                ),
            ),
            Ok((version, request_id, node_name, inputs)) => {
                if version != __SABER_WORKER_PROTOCOL_VERSION {
                    let message = format!(
                        "unsupported worker protocol version {version}; expected {__SABER_WORKER_PROTOCOL_VERSION}"
                    );
                    (
                        request_id,
                        __encode_worker_response(
                            request_id,
                            2,
                            &[],
                            "ProtocolError",
                            &message,
                            &message,
                        ),
                    )
                } else if node_name != expected_node {
                    let message = format!(
                        "worker is compiled for node '{expected_node}', got request for node '{node_name}'"
                    );
                    (
                        request_id,
                        __encode_worker_response(
                            request_id,
                            2,
                            &[],
                            "ProtocolError",
                            &message,
                            &message,
                        ),
                    )
                } else {
                    let outcome = catch_unwind(AssertUnwindSafe(|| dispatch(&inputs)));
                    let response = match outcome {
                        Ok(Ok(outputs)) => {
                            __encode_worker_response(request_id, 0, &outputs, "", "", "")
                        }
                        Ok(Err((status, error_type, message))) => __encode_worker_response(
                            request_id,
                            status as i32,
                            &[],
                            &error_type,
                            &message,
                            &message,
                        ),
                        Err(payload) => {
                            let message = if let Some(text) = payload.downcast_ref::<&str>() {
                                (*text).to_string()
                            } else if let Some(text) = payload.downcast_ref::<String>() {
                                text.clone()
                            } else {
                                "panic".to_string()
                            };
                            __encode_worker_response(
                                request_id,
                                1,
                                &[],
                                "panic",
                                &message,
                                &message,
                            )
                        }
                    };
                    (request_id, response)
                }
            }
        };
        let _ = request_id;
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();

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
