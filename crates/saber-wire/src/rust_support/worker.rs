// Worker envelope framing, request dispatch, and transport setup.
fn __validate_worker_contract(data: &[u8]) -> Result<(), String> {
    let mut reader = __SaberReader::new(data);
    while let Some((field, wire)) = reader.next_field()? {
        match field {
            1 | 2 => {
                if wire != __WIRE_LENGTH_DELIMITED {
                    return Err(format!(
                        "NodeContract field {field} must be length-delimited"
                    ));
                }
                let pin = reader.read_len()?;
                let mut pin_reader = __SaberReader::new(pin);
                while let Some((pin_field, pin_wire)) = pin_reader.next_field()? {
                    match pin_field {
                        1 => {
                            let _ = __read_string_field(
                                &mut pin_reader,
                                pin_wire,
                                "PinSpec.name",
                            )?;
                        }
                        2 => {
                            let _ = __read_string_field(
                                &mut pin_reader,
                                pin_wire,
                                "PinSpec.type",
                            )?;
                        }
                        3 => {
                            if pin_wire != __WIRE_VARINT {
                                return Err(format!(
                                    "PinSpec.output_group must be a varint (got wire type {pin_wire})"
                                ));
                            }
                            let _ = pin_reader.read_varint()?;
                        }
                        _ => pin_reader.skip(pin_wire)?,
                    }
                }
            }
            3 | 4 => {
                let _ = __read_string_field(&mut reader, wire, "NodeContract.exec_names")?;
            }
            _ => reader.skip(wire)?,
        }
    }
    Ok(())
}

fn __decode_worker_request(
    data: &[u8],
) -> Result<(u32, u64, String, Vec<u8>, bool), String> {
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
    let mut event_component = false;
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
                let contract = reader.read_len()?;
                __validate_worker_contract(contract)?;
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
            12 => {
                if wire != __WIRE_VARINT {
                    return Err(format!(
                        "WorkerRequest.event_component must be a varint (got wire type {wire})"
                    ));
                }
                let raw = reader.read_varint()?;
                event_component = match raw {
                    0 => false,
                    1 => true,
                    other => {
                        return Err(format!(
                            "WorkerRequest.event_component has invalid boolean value {other}"
                        ))
                    }
                };
            }
            13 => {
                let _ = __read_string_field(&mut reader, wire, "WorkerRequest.function_name")?;
            }
            _ => reader.skip(wire)?,
        }
    }
    Ok((protocol_version, request_id, node_name, inputs, event_component))
}

fn __encode_queue_batch(
    pin_name: &str,
    pin_ordinal: u32,
    items: &[Vec<u8>],
    closed: bool,
) -> Vec<u8> {
    let mut batch = Vec::new();
    if !pin_name.is_empty() {
        __write_string_field(&mut batch, 1, pin_name);
    }
    if pin_ordinal != 0 {
        __write_uint64_field(&mut batch, 2, pin_ordinal as u64);
    }
    for item in items {
        __write_bytes_field(&mut batch, 3, item);
    }
    if closed {
        __write_bool_field(&mut batch, 4, true);
    }
    batch
}

#[allow(clippy::too_many_arguments)]
fn __encode_session_frame(
    kind: u32,
    exec_ordinal: u32,
    exec_name: &str,
    queues: &[Vec<u8>],
    payload: &[u8],
    status: i32,
    error_type: &str,
    error_code: &str,
    error_message: &str,
    error_stack: &str,
) -> Vec<u8> {
    let mut frame = Vec::new();
    __write_uint64_field(&mut frame, 1, __SABER_WORKER_PROTOCOL_VERSION as u64);
    __write_uint64_field(&mut frame, 2, kind as u64);
    if exec_ordinal != 0 {
        __write_uint64_field(&mut frame, 3, exec_ordinal as u64);
    }
    if !exec_name.is_empty() {
        __write_string_field(&mut frame, 4, exec_name);
    }
    for queue in queues {
        __write_bytes_field(&mut frame, 5, queue);
    }
    if !payload.is_empty() {
        __write_len_field(&mut frame, 6, payload);
    }
    if status != 0 {
        __write_int32_field(&mut frame, 7, status);
    }
    if !error_type.is_empty() {
        __write_string_field(&mut frame, 8, error_type);
    }
    if !error_code.is_empty() {
        __write_string_field(&mut frame, 9, error_code);
    }
    if !error_message.is_empty() {
        __write_string_field(&mut frame, 10, error_message);
    }
    if !error_stack.is_empty() {
        __write_string_field(&mut frame, 11, error_stack);
    }
    frame
}

struct __SaberIncomingQueueBatch {
    pin_name: String,
    pin_ordinal: u32,
    items: Vec<Vec<u8>>,
    closed: bool,
}

fn __decode_incoming_queue_batch(data: &[u8]) -> Result<__SaberIncomingQueueBatch, String> {
    let mut reader = __SaberReader::new(data);
    let mut batch = __SaberIncomingQueueBatch {
        pin_name: String::new(),
        pin_ordinal: 0,
        items: Vec::new(),
        closed: false,
    };
    while let Some((field, wire)) = reader.next_field()? {
        match field {
            1 => batch.pin_name = __read_string_field(&mut reader, wire, "QueueBatch.pin_name")?,
            2 => {
                if wire != __WIRE_VARINT {
                    return Err(format!(
                        "QueueBatch.pin_ordinal must be a varint (got wire type {wire})"
                    ));
                }
                let raw = reader.read_varint()?;
                batch.pin_ordinal = u32::try_from(raw).map_err(|_| {
                    "QueueBatch.pin_ordinal is outside the uint32 range".to_string()
                })?;
            }
            3 => {
                if wire != __WIRE_LENGTH_DELIMITED {
                    return Err(format!(
                        "QueueBatch.items must be length-delimited (got wire type {wire})"
                    ));
                }
                batch.items.push(reader.read_len()?.to_vec());
            }
            4 => {
                batch.closed = __read_bool_field(&mut reader, wire, "QueueBatch.closed")?;
            }
            _ => reader.skip(wire)?,
        }
    }
    Ok(batch)
}

struct __SaberIncomingSessionFrame {
    protocol_version: u32,
    kind: u32,
    exec_ordinal: u32,
    exec_name: String,
    queues: Vec<__SaberIncomingQueueBatch>,
    payload: Vec<u8>,
}

fn __decode_session_frame(data: &[u8]) -> Result<__SaberIncomingSessionFrame, String> {
    if data.len() > __SABER_MAX_MESSAGE_BYTES {
        return Err(format!(
            "protobuf message exceeds {__SABER_MAX_MESSAGE_BYTES} bytes"
        ));
    }
    let mut reader = __SaberReader::new(data);
    let mut frame = __SaberIncomingSessionFrame {
        protocol_version: 0,
        kind: 0,
        exec_ordinal: 0,
        exec_name: String::new(),
        queues: Vec::new(),
        payload: Vec::new(),
    };
    while let Some((field, wire)) = reader.next_field()? {
        match field {
            1 => {
                if wire != __WIRE_VARINT {
                    return Err(format!(
                        "SessionFrame.protocol_version must be a varint (got wire type {wire})"
                    ));
                }
                let raw = reader.read_varint()?;
                frame.protocol_version = u32::try_from(raw).map_err(|_| {
                    "SessionFrame.protocol_version is outside the uint32 range".to_string()
                })?;
            }
            2 => {
                if wire != __WIRE_VARINT {
                    return Err(format!(
                        "SessionFrame.kind must be a varint (got wire type {wire})"
                    ));
                }
                let raw = reader.read_varint()?;
                frame.kind = u32::try_from(raw)
                    .map_err(|_| "SessionFrame.kind is outside the uint32 range".to_string())?;
            }
            3 => {
                if wire != __WIRE_VARINT {
                    return Err(format!(
                        "SessionFrame.exec_ordinal must be a varint (got wire type {wire})"
                    ));
                }
                let raw = reader.read_varint()?;
                frame.exec_ordinal = u32::try_from(raw).map_err(|_| {
                    "SessionFrame.exec_ordinal is outside the uint32 range".to_string()
                })?;
            }
            4 => {
                frame.exec_name =
                    __read_string_field(&mut reader, wire, "SessionFrame.exec_name")?;
            }
            5 => {
                if wire != __WIRE_LENGTH_DELIMITED {
                    return Err(format!(
                        "SessionFrame.queues must be length-delimited (got wire type {wire})"
                    ));
                }
                let batch = reader.read_len()?;
                frame.queues.push(__decode_incoming_queue_batch(batch)?);
            }
            6 => {
                if wire != __WIRE_LENGTH_DELIMITED {
                    return Err(format!(
                        "SessionFrame.payload must be length-delimited (got wire type {wire})"
                    ));
                }
                frame.payload = reader.read_len()?.to_vec();
            }
            _ => reader.skip(wire)?,
        }
    }
    Ok(frame)
}

fn __read_session_frame_bytes(
    reader: &mut dyn Read,
) -> Result<Option<Vec<u8>>, String> {
    let mut header = [0u8; 4];
    let mut read = 0usize;
    while read < 4 {
        match reader.read(&mut header[read..]) {
            Ok(0) if read == 0 => return Ok(None),
            Ok(0) => return Err("truncated session frame header".to_string()),
            Ok(count) => read += count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(format!("failed to read session frame header: {error}")),
        }
    }
    let length = u32::from_be_bytes(header) as usize;
    if length > __SABER_MAX_MESSAGE_BYTES {
        return Err("session frame is too large".to_string());
    }
    let mut body = vec![0u8; length];
    reader
        .read_exact(&mut body)
        .map_err(|error| format!("failed to read session frame body: {error}"))?;
    Ok(Some(body))
}

fn __saber_write_raw_frame(output: &__SaberSharedWriter, payload: &[u8]) -> bool {
    let mut raw = Vec::with_capacity(4 + payload.len());
    raw.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    raw.extend_from_slice(payload);
    let mut guard = match output.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    match guard.write_all(&raw).and_then(|_| guard.flush()) {
        Ok(()) => true,
        Err(error) => {
            eprintln!("saber rust worker: failed to write session frame: {error}");
            false
        }
    }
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

#[allow(clippy::too_many_arguments)]
pub fn __saber_worker_main<D, C, E>(
    prepare: E,
    expected_node: &str,
    input_pins: &'static [(&'static str, &'static __SaberType)],
    _output_pins: &'static [(&'static str, &'static __SaberType)],
    dispatch: D,
    component_start: C,
    exec_out_names: &'static [&'static str],
    output_groups: &'static [&'static [(&'static str, &'static __SaberType)]],
) -> i32
where
    D: Fn(&[u8]) -> Result<Vec<u8>, (u8, String, String)>,
    C: Fn(&mut ComponentContext) -> Result<Vec<u8>, (u8, String, String)>,
    E: FnOnce() -> Result<__SaberTransport, String>,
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

        let decoded = __decode_worker_request(&request_bytes);
        let (request_id, response) = match decoded {
            Err(message) => (
                0u64,
                __encode_worker_response(0, 2, &[], "ProtocolError", &message, &message),
            ),
            Ok((version, request_id, node_name, inputs, event_component)) => {
                let start_error = if version != __SABER_WORKER_PROTOCOL_VERSION {
                    Some((
                        "ProtocolError",
                        format!(
                            "unsupported worker protocol version {version}; expected {__SABER_WORKER_PROTOCOL_VERSION}"
                        ),
                    ))
                } else if node_name != expected_node {
                    Some((
                        "ProtocolError",
                        format!(
                            "worker is compiled for node '{expected_node}', got request for node '{node_name}'"
                        ),
                    ))
                } else {
                    None
                };
                if let Some((error_type, message)) = start_error {
                    if event_component {
                        let frame = __encode_session_frame(
                            3,
                            0,
                            "",
                            &[],
                            &[],
                            2,
                            error_type,
                            "",
                            &message,
                            &message,
                        );
                        let mut raw = Vec::with_capacity(4 + frame.len());
                        raw.extend_from_slice(&(frame.len() as u32).to_be_bytes());
                        raw.extend_from_slice(&frame);
                        if let Err(error) =
                            output.write_all(&raw).and_then(|_| output.flush())
                        {
                            eprintln!(
                                "saber rust worker: failed to write session frame: {error}"
                            );
                            return 1;
                        }
                        return 0;
                    }
                    (
                        request_id,
                        __encode_worker_response(
                            request_id,
                            2,
                            &[],
                            error_type,
                            &message,
                            &message,
                        ),
                    )
                } else if event_component {
                    return __saber_run_component_session(
                        input,
                        output,
                        expected_node,
                        input_pins,
                        exec_out_names,
                        output_groups,
                        component_start,
                    );
                } else {
                    let outcome = catch_unwind(AssertUnwindSafe(|| dispatch(&inputs)));
                    let response = match outcome {
                        Ok(Ok(outputs)) => {
                            __encode_worker_response(request_id, 0, &outputs, "", "", "")
                        }
                        Ok(Err((status, error_type, message))) => {
                            let stack = if error_type == "NodePayloadError" {
                                "TypeError".to_string()
                            } else {
                                message.clone()
                            };
                            __encode_worker_response(
                                request_id,
                                status as i32,
                                &[],
                                &error_type,
                                &message,
                                &stack,
                            )
                        }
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

pub type __SaberTransport = (Box<dyn Read + Send>, Box<dyn Write + Send>);

#[cfg(unix)]
pub fn __saber_open_transport() -> Result<__SaberTransport, String> {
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
pub fn __saber_open_transport() -> Result<__SaberTransport, String> {
    Ok((Box::new(std::io::stdin()), Box::new(std::io::stdout())))
}
