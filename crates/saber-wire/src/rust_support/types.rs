// Canonical Rust value/type helpers and protobuf wire reader.
pub const __SABER_WORKER_PROTOCOL_VERSION: u32 = 3;
pub const __SABER_MAX_MESSAGE_BYTES: usize = 256 * 1024 * 1024;
pub const __SABER_MAX_NESTING_DEPTH: usize = 128;

const __WIRE_VARINT: u8 = 0;
const __WIRE_FIXED64: u8 = 1;
const __WIRE_LENGTH_DELIMITED: u8 = 2;
const __WIRE_FIXED32: u8 = 5;

#[derive(Clone, Debug, PartialEq)]
#[derive(Default)]
pub enum SaberValue {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    Bytes(Vec<u8>),
    List(Vec<SaberValue>),
    Map(HashMap<String, SaberValue>),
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
    Value,
    List(&'static __SaberType),
    Map(&'static __SaberType),
}

impl __SaberType {
    fn is_message(&self) -> bool {
        matches!(
            self,
            __SaberType::Value | __SaberType::List(_) | __SaberType::Map(_)
        )
    }

    fn kind_name(&self) -> &'static str {
        match self {
            __SaberType::Bool => "bool",
            __SaberType::Int => "int",
            __SaberType::Float => "float",
            __SaberType::String => "string",
            __SaberType::Bytes => "bytes",
            __SaberType::Value => "Value",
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

