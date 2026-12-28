//! Low-level protobuf wire primitives shared by payloads and envelopes.
//!
//! The codec is deliberately small, strict, and dependency-free: varint,
//! zigzag `sint64`, fixed64, length-delimited fields, tag/wire dispatch, and
//! unknown-field skipping. There is no `protoc` or generated-struct dependency.

use std::fmt;

/// Maximum accepted protobuf message/frame body size (256 MiB).
pub const MAX_MESSAGE_BYTES: usize = 256 * 1024 * 1024;
/// Maximum container/`Value` nesting depth accepted by the codec.
pub const MAX_NESTING_DEPTH: usize = 128;

pub const WIRE_VARINT: u8 = 0;
pub const WIRE_FIXED64: u8 = 1;
pub const WIRE_LENGTH_DELIMITED: u8 = 2;
pub const WIRE_FIXED32: u8 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtoError {
    pub message: String,
}

impl ProtoError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ProtoError {}

pub fn zigzag_encode(value: i64) -> u64 {
    ((value << 1) ^ (value >> 63)) as u64
}

pub fn zigzag_decode(value: u64) -> i64 {
    ((value >> 1) as i64) ^ (-((value & 1) as i64))
}

#[derive(Debug, Clone)]
pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    pub fn is_empty(&self) -> bool {
        self.pos >= self.data.len()
    }

    pub fn read_varint(&mut self) -> Result<u64, ProtoError> {
        let mut result: u64 = 0;
        let mut shift: u32 = 0;
        for index in 0..10 {
            if self.pos >= self.data.len() {
                return Err(ProtoError::new("unexpected end of protobuf message"));
            }
            let byte = self.data[self.pos];
            self.pos += 1;
            if index == 9 {
                // The 10th byte may only contribute bit 63.
                if byte > 1 {
                    return Err(ProtoError::new("protobuf varint overflow"));
                }
            }
            result |= ((byte & 0x7f) as u64) << shift;
            if byte & 0x80 == 0 {
                return Ok(result);
            }
            shift += 7;
        }
        Err(ProtoError::new("protobuf varint overflow"))
    }

    pub fn read_tag(&mut self) -> Result<Option<(u32, u8)>, ProtoError> {
        if self.is_empty() {
            return Ok(None);
        }
        let key = self.read_varint()?;
        let wire = (key & 7) as u8;
        let field = key >> 3;
        if field == 0 {
            return Err(ProtoError::new("protobuf field number 0 is invalid"));
        }
        if field > 0x1fff_ffff {
            return Err(ProtoError::new("protobuf field number out of range"));
        }
        Ok(Some((field as u32, wire)))
    }

    pub fn read_len(&mut self) -> Result<&'a [u8], ProtoError> {
        let length = self.read_varint()?;
        if length > self.remaining() as u64 {
            return Err(ProtoError::new(
                "protobuf length-delimited field overruns message",
            ));
        }
        let start = self.pos;
        self.pos += length as usize;
        Ok(&self.data[start..self.pos])
    }

    pub fn read_fixed64(&mut self) -> Result<u64, ProtoError> {
        if self.remaining() < 8 {
            return Err(ProtoError::new("unexpected end of fixed64 field"));
        }
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&self.data[self.pos..self.pos + 8]);
        self.pos += 8;
        Ok(u64::from_le_bytes(bytes))
    }

    pub fn read_fixed32(&mut self) -> Result<u32, ProtoError> {
        if self.remaining() < 4 {
            return Err(ProtoError::new("unexpected end of fixed32 field"));
        }
        let mut bytes = [0u8; 4];
        bytes.copy_from_slice(&self.data[self.pos..self.pos + 4]);
        self.pos += 4;
        Ok(u32::from_le_bytes(bytes))
    }

    pub fn skip(&mut self, wire: u8) -> Result<(), ProtoError> {
        match wire {
            WIRE_VARINT => {
                self.read_varint()?;
            }
            WIRE_FIXED64 => {
                self.read_fixed64()?;
            }
            WIRE_LENGTH_DELIMITED => {
                self.read_len()?;
            }
            WIRE_FIXED32 => {
                self.read_fixed32()?;
            }
            other => {
                return Err(ProtoError::new(format!(
                    "unsupported protobuf wire type {other}"
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default)]
pub struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity),
        }
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    pub fn write_varint(&mut self, mut value: u64) {
        loop {
            let mut byte = (value & 0x7f) as u8;
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            self.bytes.push(byte);
            if value == 0 {
                break;
            }
        }
    }

    pub fn write_tag(&mut self, field: u32, wire: u8) {
        self.write_varint(((field as u64) << 3) | (wire as u64));
    }

    pub fn write_bool_field(&mut self, field: u32, value: bool) {
        self.write_tag(field, WIRE_VARINT);
        self.write_varint(if value { 1 } else { 0 });
    }

    pub fn write_int32_field(&mut self, field: u32, value: i32) {
        self.write_tag(field, WIRE_VARINT);
        self.write_varint(value as i64 as u64);
    }

    pub fn write_uint64_field(&mut self, field: u32, value: u64) {
        self.write_tag(field, WIRE_VARINT);
        self.write_varint(value);
    }

    pub fn write_sint64_field(&mut self, field: u32, value: i64) {
        self.write_tag(field, WIRE_VARINT);
        self.write_varint(zigzag_encode(value));
    }

    pub fn write_f64_field(&mut self, field: u32, value: f64) {
        self.write_tag(field, WIRE_FIXED64);
        self.bytes.extend_from_slice(&value.to_bits().to_le_bytes());
    }

    pub fn write_bytes_field(&mut self, field: u32, value: &[u8]) {
        self.write_tag(field, WIRE_LENGTH_DELIMITED);
        self.write_varint(value.len() as u64);
        self.bytes.extend_from_slice(value);
    }

    pub fn write_string_field(&mut self, field: u32, value: &str) {
        self.write_bytes_field(field, value.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varint_roundtrip_and_limits() {
        for value in [0u64, 1, 127, 128, 300, u32::MAX as u64, u64::MAX] {
            let mut writer = Writer::new();
            writer.write_varint(value);
            let bytes = writer.into_bytes();
            let mut reader = Reader::new(&bytes);
            assert_eq!(reader.read_varint().unwrap(), value);
            assert!(reader.is_empty());
        }
        let mut truncated = Reader::new(&[0x80]);
        assert!(truncated
            .read_varint()
            .unwrap_err()
            .message
            .contains("unexpected end"));

        // 10th byte > 1 overflows 64 bits.
        let overflow = [0xff; 9].into_iter().chain([0x02]).collect::<Vec<_>>();
        let mut reader = Reader::new(&overflow);
        assert!(reader
            .read_varint()
            .unwrap_err()
            .message
            .contains("overflow"));
    }

    #[test]
    fn zigzag_extremes() {
        for value in [0, -1, 1, i64::MIN, i64::MAX, -2, 2] {
            assert_eq!(zigzag_decode(zigzag_encode(value)), value);
        }
        assert_eq!(zigzag_encode(-1), 1);
        assert_eq!(zigzag_encode(i64::MIN), u64::MAX);
    }

    #[test]
    fn reader_rejects_malformed_fields() {
        let mut zero_field = Reader::new(&[0x00]);
        assert!(zero_field
            .read_tag()
            .unwrap_err()
            .message
            .contains("field number 0"));

        let mut overrun = Reader::new(&[0x0a, 0x05, 0x01]);
        assert_eq!(
            overrun.read_tag().unwrap(),
            Some((1, WIRE_LENGTH_DELIMITED))
        );
        assert!(overrun.read_len().unwrap_err().message.contains("overruns"));

        let mut group = Reader::new(&[0x0b]);
        assert_eq!(group.read_tag().unwrap(), Some((1, 3)));
        assert!(group.skip(3).unwrap_err().message.contains("unsupported"));
    }
}
