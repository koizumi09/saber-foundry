//! Worker protocol v4 envelope and length-prefixed framing.
//!
//! Package `saber.worker`, explicit `protocol_version = 4`, plus request ids
//! so stale responses can be discarded when a worker is restarted. Payload
//! bytes carried in `inputs`/`outputs` are canonical `NodeInput`/`NodeOutput`
//! protobuf messages produced by [`crate::payload`].
//!
//! Protocol v4 adds persistent sessions: the initial `WorkerRequest` carries
//! an invocation mode (field 12), and a persistent worker subsequently speaks
//! [`SessionFrame`] messages bidirectionally on the same request/response
//! streams (host -> worker trigger/cancel/close, worker -> host reply/complete).
//! Stateless workers continue to receive requests and return responses exactly
//! as in v3.

use std::fmt;
use std::io::{Read, Write};

use crate::proto::{Reader, Writer, MAX_MESSAGE_BYTES, WIRE_LENGTH_DELIMITED, WIRE_VARINT};

pub const WORKER_PROTOCOL_VERSION: u32 = 4;
pub const MAX_FRAME_BYTES: usize = MAX_MESSAGE_BYTES;

pub const SESSION_FRAME_TRIGGER: u32 = 1;
pub const SESSION_FRAME_REPLY: u32 = 2;
pub const SESSION_FRAME_COMPLETE: u32 = 3;
pub const SESSION_FRAME_CANCEL: u32 = 4;
pub const SESSION_FRAME_CLOSE: u32 = 5;

/// Invocation mode conveyed on the start `WorkerRequest` (field 12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InvocationMode {
    #[default]
    Stateless,
    Persistent,
}

impl InvocationMode {
    pub fn as_u32(self) -> u32 {
        match self {
            Self::Stateless => 0,
            Self::Persistent => 1,
        }
    }

    pub fn from_u32(value: u32) -> Option<Self> {
        match value {
            0 => Some(Self::Stateless),
            1 => Some(Self::Persistent),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinContract {
    pub name: String,
    pub type_name: String,
}

impl PinContract {
    pub fn new(name: impl Into<String>, type_name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            type_name: type_name.into(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NodeContract {
    pub inputs: Vec<PinContract>,
    pub outputs: Vec<PinContract>,
}

impl NodeContract {
    pub fn new(inputs: Vec<PinContract>, outputs: Vec<PinContract>) -> Self {
        Self { inputs, outputs }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerRequest {
    pub protocol_version: u32,
    pub request_id: u64,
    pub node_name: String,
    pub language: String,
    pub language_version: String,
    pub catalog_root: String,
    pub script_path: String,
    pub files: Vec<String>,
    pub contract: NodeContract,
    pub inputs: Vec<u8>,
    pub timeout_ms: u64,
    pub invocation: InvocationMode,
}

impl WorkerRequest {
    pub fn new(
        node_name: impl Into<String>,
        contract: NodeContract,
        inputs: Vec<u8>,
    ) -> Self {
        Self {
            protocol_version: WORKER_PROTOCOL_VERSION,
            request_id: 0,
            node_name: node_name.into(),
            language: String::new(),
            language_version: String::new(),
            catalog_root: String::new(),
            script_path: String::new(),
            files: Vec::new(),
            contract,
            inputs,
            timeout_ms: 0,
            invocation: InvocationMode::Stateless,
        }
    }

    pub fn with_invocation(mut self, invocation: InvocationMode) -> Self {
        self.invocation = invocation;
        self
    }

    pub fn with_request_id(mut self, request_id: u64) -> Self {
        self.request_id = request_id;
        self
    }

    pub fn with_language(mut self, language: impl Into<String>) -> Self {
        self.language = language.into();
        self
    }

    pub fn with_language_version(mut self, version: impl Into<String>) -> Self {
        self.language_version = version.into();
        self
    }

    pub fn with_catalog_root(mut self, root: impl Into<String>) -> Self {
        self.catalog_root = root.into();
        self
    }

    pub fn with_script_path(mut self, path: impl Into<String>) -> Self {
        self.script_path = path.into();
        self
    }

    pub fn with_files(mut self, files: Vec<String>) -> Self {
        self.files = files;
        self
    }

    pub fn with_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = timeout_ms;
        self
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut writer = Writer::new();
        if self.protocol_version != 0 {
            writer.write_uint64_field(1, self.protocol_version as u64);
        }
        if self.request_id != 0 {
            writer.write_uint64_field(2, self.request_id);
        }
        if !self.node_name.is_empty() {
            writer.write_string_field(3, &self.node_name);
        }
        if !self.language.is_empty() {
            writer.write_string_field(4, &self.language);
        }
        if !self.language_version.is_empty() {
            writer.write_string_field(5, &self.language_version);
        }
        if !self.catalog_root.is_empty() {
            writer.write_string_field(6, &self.catalog_root);
        }
        if !self.script_path.is_empty() {
            writer.write_string_field(7, &self.script_path);
        }
        for file in &self.files {
            writer.write_string_field(8, file);
        }
        if !self.contract.inputs.is_empty() || !self.contract.outputs.is_empty() {
            writer.write_bytes_field(9, &encode_contract(&self.contract));
        }
        if !self.inputs.is_empty() {
            writer.write_bytes_field(10, &self.inputs);
        }
        if self.timeout_ms != 0 {
            writer.write_uint64_field(11, self.timeout_ms);
        }
        if self.invocation != InvocationMode::Stateless {
            writer.write_uint64_field(12, self.invocation.as_u32() as u64);
        }
        writer.into_bytes()
    }

    pub fn decode(data: &[u8]) -> Result<Self, WorkerProtocolError> {
        check_message_size(data)?;
        let mut reader = Reader::new(data);
        let mut request = Self {
            protocol_version: 0,
            request_id: 0,
            node_name: String::new(),
            language: String::new(),
            language_version: String::new(),
            catalog_root: String::new(),
            script_path: String::new(),
            files: Vec::new(),
            contract: NodeContract::default(),
            inputs: Vec::new(),
            timeout_ms: 0,
            invocation: InvocationMode::Stateless,
        };
        while let Some((field, wire)) = reader.read_tag().map_err(protocol_from_proto)? {
            match field {
                1 => {
                    request.protocol_version =
                        read_u32(&mut reader, wire, "WorkerRequest.protocol_version")?;
                }
                2 => {
                    request.request_id =
                        read_varint_field(&mut reader, wire, "WorkerRequest.request_id")?;
                }
                3 => request.node_name = read_string(&mut reader, wire, "WorkerRequest.node_name")?,
                4 => request.language = read_string(&mut reader, wire, "WorkerRequest.language")?,
                5 => {
                    request.language_version =
                        read_string(&mut reader, wire, "WorkerRequest.language_version")?
                }
                6 => {
                    request.catalog_root =
                        read_string(&mut reader, wire, "WorkerRequest.catalog_root")?
                }
                7 => {
                    request.script_path =
                        read_string(&mut reader, wire, "WorkerRequest.script_path")?
                }
                8 => request.files.push(read_string(
                    &mut reader,
                    wire,
                    "WorkerRequest.files",
                )?),
                9 => {
                    let bytes = read_bytes(&mut reader, wire, "WorkerRequest.contract")?;
                    let decoded = decode_contract(bytes)?;
                    request.contract.inputs.extend(decoded.inputs);
                    request.contract.outputs.extend(decoded.outputs);
                }
                10 => {
                    request.inputs = read_bytes(&mut reader, wire, "WorkerRequest.inputs")?.to_vec()
                }
                11 => {
                    request.timeout_ms =
                        read_varint_field(&mut reader, wire, "WorkerRequest.timeout_ms")?
                }
                12 => {
                    let raw = read_u32(&mut reader, wire, "WorkerRequest.invocation")?;
                    request.invocation = InvocationMode::from_u32(raw).ok_or_else(|| {
                        WorkerProtocolError::new(format!(
                            "WorkerRequest.invocation has unknown mode {raw}"
                        ))
                    })?;
                }
                _ => reader.skip(wire).map_err(protocol_from_proto)?,
            }
        }
        Ok(request)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerResponse {
    pub protocol_version: u32,
    pub request_id: u64,
    /// `0` ok, `1` node invocation error, `2` setup/protocol error.
    pub status: i32,
    pub outputs: Vec<u8>,
    pub error_type: String,
    pub error_message: String,
    pub error_stack: String,
}

impl WorkerResponse {
    pub fn ok(request_id: u64, outputs: Vec<u8>) -> Self {
        Self {
            protocol_version: WORKER_PROTOCOL_VERSION,
            request_id,
            status: 0,
            outputs,
            error_type: String::new(),
            error_message: String::new(),
            error_stack: String::new(),
        }
    }

    pub fn error(
        request_id: u64,
        status: i32,
        error_type: impl Into<String>,
        error_message: impl Into<String>,
        error_stack: impl Into<String>,
    ) -> Self {
        Self {
            protocol_version: WORKER_PROTOCOL_VERSION,
            request_id,
            status,
            outputs: Vec::new(),
            error_type: error_type.into(),
            error_message: error_message.into(),
            error_stack: error_stack.into(),
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut writer = Writer::new();
        if self.protocol_version != 0 {
            writer.write_uint64_field(1, self.protocol_version as u64);
        }
        if self.request_id != 0 {
            writer.write_uint64_field(2, self.request_id);
        }
        if self.status != 0 {
            writer.write_int32_field(3, self.status);
        }
        if !self.outputs.is_empty() {
            writer.write_bytes_field(4, &self.outputs);
        }
        if !self.error_type.is_empty() {
            writer.write_string_field(5, &self.error_type);
        }
        if !self.error_message.is_empty() {
            writer.write_string_field(6, &self.error_message);
        }
        if !self.error_stack.is_empty() {
            writer.write_string_field(7, &self.error_stack);
        }
        writer.into_bytes()
    }

    pub fn decode(data: &[u8]) -> Result<Self, WorkerProtocolError> {
        check_message_size(data)?;
        let mut reader = Reader::new(data);
        let mut response = Self {
            protocol_version: 0,
            request_id: 0,
            status: 0,
            outputs: Vec::new(),
            error_type: String::new(),
            error_message: String::new(),
            error_stack: String::new(),
        };
        while let Some((field, wire)) = reader.read_tag().map_err(protocol_from_proto)? {
            match field {
                1 => {
                    response.protocol_version =
                        read_u32(&mut reader, wire, "WorkerResponse.protocol_version")?
                }
                2 => {
                    response.request_id =
                        read_varint_field(&mut reader, wire, "WorkerResponse.request_id")?
                }
                3 => {
                    let raw = read_varint_field(&mut reader, wire, "WorkerResponse.status")?;
                    response.status = raw as i64 as i32;
                }
                4 => {
                    response.outputs =
                        read_bytes(&mut reader, wire, "WorkerResponse.outputs")?.to_vec()
                }
                5 => {
                    response.error_type =
                        read_string(&mut reader, wire, "WorkerResponse.error_type")?
                }
                6 => {
                    response.error_message =
                        read_string(&mut reader, wire, "WorkerResponse.error_message")?
                }
                7 => {
                    response.error_stack =
                        read_string(&mut reader, wire, "WorkerResponse.error_stack")?
                }
                _ => reader.skip(wire).map_err(protocol_from_proto)?,
            }
        }
        Ok(response)
    }
}

/// One persistent-session frame exchanged after the start `WorkerRequest`.
///
/// Field layout (protobuf-compatible):
/// 1 protocol_version uint32
/// 2 kind uint32 (`SESSION_FRAME_*`)
/// 3 id uint64 (trigger/request id for trigger & reply; owner trigger id for complete)
/// 4 op bytes (standalone canonical `SaberAny` value; empty when absent)
/// 5 inputs bytes (canonical `NodeInput` payload in pin order)
/// 6 status int32 (0 ok, 1 invocation/handler/payload failure, 2 setup/protocol)
/// 7 outputs bytes (canonical `NodeOutput` payload)
/// 8 error_type string
/// 9 error_code string
/// 10 error_message string
/// 11 error_stack string
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionFrame {
    pub protocol_version: u32,
    pub kind: u32,
    pub id: u64,
    pub op: Vec<u8>,
    pub inputs: Vec<u8>,
    pub status: i32,
    pub outputs: Vec<u8>,
    pub error_type: String,
    pub error_code: String,
    pub error_message: String,
    pub error_stack: String,
}

impl SessionFrame {
    pub fn new(kind: u32) -> Self {
        Self {
            protocol_version: WORKER_PROTOCOL_VERSION,
            kind,
            ..Self::default()
        }
    }

    pub fn trigger(id: u64, op: Vec<u8>, inputs: Vec<u8>) -> Self {
        Self {
            id,
            op,
            inputs,
            ..Self::new(SESSION_FRAME_TRIGGER)
        }
    }

    pub fn reply_ok(id: u64, outputs: Vec<u8>) -> Self {
        Self {
            id,
            outputs,
            ..Self::new(SESSION_FRAME_REPLY)
        }
    }

    pub fn reply_error(
        id: u64,
        status: i32,
        error_type: impl Into<String>,
        error_code: impl Into<String>,
        error_message: impl Into<String>,
        error_stack: impl Into<String>,
    ) -> Self {
        Self {
            id,
            status,
            error_type: error_type.into(),
            error_code: error_code.into(),
            error_message: error_message.into(),
            error_stack: error_stack.into(),
            ..Self::new(SESSION_FRAME_REPLY)
        }
    }

    pub fn complete_ok(id: u64, outputs: Vec<u8>) -> Self {
        Self {
            id,
            outputs,
            ..Self::new(SESSION_FRAME_COMPLETE)
        }
    }

    pub fn complete_error(
        id: u64,
        status: i32,
        error_type: impl Into<String>,
        error_code: impl Into<String>,
        error_message: impl Into<String>,
        error_stack: impl Into<String>,
    ) -> Self {
        Self {
            id,
            status,
            error_type: error_type.into(),
            error_code: error_code.into(),
            error_message: error_message.into(),
            error_stack: error_stack.into(),
            ..Self::new(SESSION_FRAME_COMPLETE)
        }
    }

    pub fn cancel() -> Self {
        Self::new(SESSION_FRAME_CANCEL)
    }

    pub fn close() -> Self {
        Self::new(SESSION_FRAME_CLOSE)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut writer = Writer::new();
        if self.protocol_version != 0 {
            writer.write_uint64_field(1, self.protocol_version as u64);
        }
        if self.kind != 0 {
            writer.write_uint64_field(2, self.kind as u64);
        }
        if self.id != 0 {
            writer.write_uint64_field(3, self.id);
        }
        if !self.op.is_empty() {
            writer.write_bytes_field(4, &self.op);
        }
        if !self.inputs.is_empty() {
            writer.write_bytes_field(5, &self.inputs);
        }
        if self.status != 0 {
            writer.write_int32_field(6, self.status);
        }
        if !self.outputs.is_empty() {
            writer.write_bytes_field(7, &self.outputs);
        }
        if !self.error_type.is_empty() {
            writer.write_string_field(8, &self.error_type);
        }
        if !self.error_code.is_empty() {
            writer.write_string_field(9, &self.error_code);
        }
        if !self.error_message.is_empty() {
            writer.write_string_field(10, &self.error_message);
        }
        if !self.error_stack.is_empty() {
            writer.write_string_field(11, &self.error_stack);
        }
        writer.into_bytes()
    }

    pub fn decode(data: &[u8]) -> Result<Self, WorkerProtocolError> {
        check_message_size(data)?;
        let mut reader = Reader::new(data);
        let mut frame = Self::default();
        while let Some((field, wire)) = reader.read_tag().map_err(protocol_from_proto)? {
            match field {
                1 => {
                    frame.protocol_version =
                        read_u32(&mut reader, wire, "SessionFrame.protocol_version")?
                }
                2 => frame.kind = read_u32(&mut reader, wire, "SessionFrame.kind")?,
                3 => frame.id = read_varint_field(&mut reader, wire, "SessionFrame.id")?,
                4 => frame.op = read_bytes(&mut reader, wire, "SessionFrame.op")?.to_vec(),
                5 => frame.inputs = read_bytes(&mut reader, wire, "SessionFrame.inputs")?.to_vec(),
                6 => {
                    let raw = read_varint_field(&mut reader, wire, "SessionFrame.status")?;
                    frame.status = raw as i64 as i32;
                }
                7 => {
                    frame.outputs =
                        read_bytes(&mut reader, wire, "SessionFrame.outputs")?.to_vec()
                }
                8 => {
                    frame.error_type =
                        read_string(&mut reader, wire, "SessionFrame.error_type")?
                }
                9 => {
                    frame.error_code =
                        read_string(&mut reader, wire, "SessionFrame.error_code")?
                }
                10 => {
                    frame.error_message =
                        read_string(&mut reader, wire, "SessionFrame.error_message")?
                }
                11 => {
                    frame.error_stack =
                        read_string(&mut reader, wire, "SessionFrame.error_stack")?
                }
                _ => reader.skip(wire).map_err(protocol_from_proto)?,
            }
        }
        Ok(frame)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerProtocolError {
    pub message: String,
}

impl WorkerProtocolError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for WorkerProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for WorkerProtocolError {}

fn protocol_from_proto(error: crate::proto::ProtoError) -> WorkerProtocolError {
    WorkerProtocolError::new(error.message)
}

fn check_message_size(data: &[u8]) -> Result<(), WorkerProtocolError> {
    if data.len() > MAX_MESSAGE_BYTES {
        return Err(WorkerProtocolError::new(format!(
            "protobuf message exceeds {MAX_MESSAGE_BYTES} bytes"
        )));
    }
    Ok(())
}

fn read_varint_field(
    reader: &mut Reader<'_>,
    wire: u8,
    field_name: &str,
) -> Result<u64, WorkerProtocolError> {
    if wire != WIRE_VARINT {
        return Err(WorkerProtocolError::new(format!(
            "{field_name} must be a varint (got wire type {wire})"
        )));
    }
    reader.read_varint().map_err(protocol_from_proto)
}

fn read_u32(
    reader: &mut Reader<'_>,
    wire: u8,
    field_name: &str,
) -> Result<u32, WorkerProtocolError> {
    let raw = read_varint_field(reader, wire, field_name)?;
    u32::try_from(raw).map_err(|_| {
        WorkerProtocolError::new(format!("{field_name} is outside the uint32 range"))
    })
}

fn read_bytes<'a>(
    reader: &mut Reader<'a>,
    wire: u8,
    field_name: &str,
) -> Result<&'a [u8], WorkerProtocolError> {
    if wire != WIRE_LENGTH_DELIMITED {
        return Err(WorkerProtocolError::new(format!(
            "{field_name} must be length-delimited (got wire type {wire})"
        )));
    }
    reader.read_len().map_err(protocol_from_proto)
}

fn read_string(
    reader: &mut Reader<'_>,
    wire: u8,
    field_name: &str,
) -> Result<String, WorkerProtocolError> {
    let bytes = read_bytes(reader, wire, field_name)?;
    String::from_utf8(bytes.to_vec())
        .map_err(|error| WorkerProtocolError::new(format!("{field_name}: invalid UTF-8: {error}")))
}

fn encode_pin(pin: &PinContract) -> Vec<u8> {
    let mut writer = Writer::new();
    if !pin.name.is_empty() {
        writer.write_string_field(1, &pin.name);
    }
    if !pin.type_name.is_empty() {
        writer.write_string_field(2, &pin.type_name);
    }
    writer.into_bytes()
}

fn decode_pin(data: &[u8]) -> Result<PinContract, WorkerProtocolError> {
    let mut reader = Reader::new(data);
    let mut name = String::new();
    let mut type_name = String::new();
    while let Some((field, wire)) = reader.read_tag().map_err(protocol_from_proto)? {
        match field {
            1 => name = read_string(&mut reader, wire, "PinSpec.name")?,
            2 => type_name = read_string(&mut reader, wire, "PinSpec.type")?,
            _ => reader.skip(wire).map_err(protocol_from_proto)?,
        }
    }
    Ok(PinContract { name, type_name })
}

fn encode_contract(contract: &NodeContract) -> Vec<u8> {
    let mut writer = Writer::new();
    for pin in &contract.inputs {
        writer.write_bytes_field(1, &encode_pin(pin));
    }
    for pin in &contract.outputs {
        writer.write_bytes_field(2, &encode_pin(pin));
    }
    writer.into_bytes()
}

fn decode_contract(data: &[u8]) -> Result<NodeContract, WorkerProtocolError> {
    let mut reader = Reader::new(data);
    let mut contract = NodeContract::default();
    while let Some((field, wire)) = reader.read_tag().map_err(protocol_from_proto)? {
        match field {
            1 => {
                let bytes = read_bytes(&mut reader, wire, "NodeContract.inputs")?;
                contract.inputs.push(decode_pin(bytes)?);
            }
            2 => {
                let bytes = read_bytes(&mut reader, wire, "NodeContract.outputs")?;
                contract.outputs.push(decode_pin(bytes)?);
            }
            _ => reader.skip(wire).map_err(protocol_from_proto)?,
        }
    }
    Ok(contract)
}

#[derive(Debug)]
pub enum FrameError {
    Io(std::io::Error),
    TooLarge { length: usize, maximum: usize },
    Protocol(String),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{error}"),
            Self::TooLarge { length, maximum } => {
                write!(f, "frame of {length} bytes exceeds maximum {maximum}")
            }
            Self::Protocol(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for FrameError {}

impl From<std::io::Error> for FrameError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// Wrap a protobuf body in the 4-byte big-endian length prefix.
pub fn encode_frame(payload: &[u8]) -> Result<Vec<u8>, FrameError> {
    if payload.len() > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge {
            length: payload.len(),
            maximum: MAX_FRAME_BYTES,
        });
    }
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    frame.extend_from_slice(payload);
    Ok(frame)
}

/// Write one length-prefixed frame.
pub fn write_frame<W: Write>(writer: &mut W, payload: &[u8]) -> Result<(), FrameError> {
    if payload.len() > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge {
            length: payload.len(),
            maximum: MAX_FRAME_BYTES,
        });
    }
    writer.write_all(&(payload.len() as u32).to_be_bytes())?;
    writer.write_all(payload)?;
    Ok(())
}

/// Read one length-prefixed frame. Returns `Ok(None)` on clean EOF at a frame
/// boundary, and an error for a truncated header or body.
pub fn read_frame<R: Read>(reader: &mut R) -> Result<Option<Vec<u8>>, FrameError> {
    let mut header = [0u8; 4];
    let mut read = 0usize;
    while read < 4 {
        match reader.read(&mut header[read..]) {
            Ok(0) if read == 0 => return Ok(None),
            Ok(0) => {
                return Err(FrameError::Io(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "truncated frame header",
                )))
            }
            Ok(count) => read += count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(FrameError::Io(error)),
        }
    }
    let length = u32::from_be_bytes(header) as usize;
    if length > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge {
            length,
            maximum: MAX_FRAME_BYTES,
        });
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    Ok(Some(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contract() -> NodeContract {
        NodeContract::new(
            vec![
                PinContract::new("flag", "bool"),
                PinContract::new("items", "list<map<string, int>>"),
            ],
            vec![PinContract::new("out", "Value")],
        )
    }

    #[test]
    fn request_roundtrip() {
        let request = WorkerRequest::new("node", contract(), vec![1, 2, 3])
            .with_request_id(42)
            .with_language("python")
            .with_language_version("3.14")
            .with_catalog_root("/tmp/project")
            .with_script_path("scripts/node.py")
            .with_files(vec!["scripts/helpers.py".to_string()])
            .with_timeout_ms(1500);
        let encoded = request.encode();
        let decoded = WorkerRequest::decode(&encoded).unwrap();
        assert_eq!(decoded, request);
        assert_eq!(decoded.protocol_version, WORKER_PROTOCOL_VERSION);
    }

    #[test]
    fn response_roundtrip() {
        let ok = WorkerResponse::ok(7, vec![0xde, 0xad]);
        assert_eq!(WorkerResponse::decode(&ok.encode()).unwrap(), ok);

        let err = WorkerResponse::error(8, 2, "ProtocolError", "bad frame", "stack");
        assert_eq!(WorkerResponse::decode(&err.encode()).unwrap(), err);
    }

    #[test]
    fn missing_protocol_version_decodes_as_zero() {
        let decoded = WorkerRequest::decode(&[]).unwrap();
        assert_eq!(decoded.protocol_version, 0);
    }

    #[test]
    fn old_protocol_version_two_is_not_current() {
        assert_eq!(WORKER_PROTOCOL_VERSION, 4);
        // Field 1 varint = 2.
        let decoded = WorkerRequest::decode(&[0x08, 0x02]).unwrap();
        assert_eq!(decoded.protocol_version, 2);
        assert_ne!(decoded.protocol_version, WORKER_PROTOCOL_VERSION);
    }

    #[test]
    fn persistent_request_roundtrip() {
        let request = WorkerRequest::new("node", contract(), vec![9])
            .with_request_id(5)
            .with_invocation(InvocationMode::Persistent);
        let decoded = WorkerRequest::decode(&request.encode()).unwrap();
        assert_eq!(decoded, request);
        assert_eq!(decoded.invocation, InvocationMode::Persistent);
        assert_eq!(
            WorkerRequest::decode(&WorkerRequest::new("n", contract(), vec![]).encode())
                .unwrap()
                .invocation,
            InvocationMode::Stateless
        );
    }

    #[test]
    fn session_frame_roundtrip() {
        let trigger = SessionFrame::trigger(11, vec![1, 2], vec![3, 4]);
        assert_eq!(SessionFrame::decode(&trigger.encode()).unwrap(), trigger);
        let reply = SessionFrame::reply_error(
            12,
            1,
            "HandlerError",
            "handler.error",
            "nope",
            "trace",
        );
        assert_eq!(SessionFrame::decode(&reply.encode()).unwrap(), reply);
        let complete = SessionFrame::complete_ok(11, vec![7]);
        assert_eq!(SessionFrame::decode(&complete.encode()).unwrap(), complete);
        let cancel = SessionFrame::cancel();
        assert_eq!(SessionFrame::decode(&cancel.encode()).unwrap(), cancel);
    }

    #[test]
    fn frame_roundtrip_and_limits() {
        let frame = encode_frame(b"hello").unwrap();
        assert_eq!(&frame[..4], &[0, 0, 0, 5]);
        let mut reader = std::io::Cursor::new(frame.clone());
        assert_eq!(read_frame(&mut reader).unwrap(), Some(b"hello".to_vec()));
        assert_eq!(read_frame(&mut reader).unwrap(), None);

        let empty = encode_frame(b"").unwrap();
        let mut reader = std::io::Cursor::new(empty);
        assert_eq!(read_frame(&mut reader).unwrap(), Some(Vec::new()));

        let mut writer = Vec::new();
        write_frame(&mut writer, b"abc").unwrap();
        assert_eq!(writer, encode_frame(b"abc").unwrap());

        let mut truncated = std::io::Cursor::new(vec![0, 0]);
        assert!(matches!(read_frame(&mut truncated), Err(FrameError::Io(_))));

        let oversized_header = [0xff, 0xff, 0xff, 0xff];
        let mut reader = std::io::Cursor::new(oversized_header.to_vec());
        assert!(matches!(
            read_frame(&mut reader),
            Err(FrameError::TooLarge { .. })
        ));
    }

    #[test]
    fn rejects_bad_envelope_wire_types() {
        // protocol_version field 1 with length-delimited wire type.
        let encoded = [0x0a, 0x01, 0x00];
        let err = WorkerRequest::decode(&encoded).unwrap_err();
        assert!(err.message.contains("varint"));
    }
}
