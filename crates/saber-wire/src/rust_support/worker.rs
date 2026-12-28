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
                        _ => pin_reader.skip(pin_wire)?,
                    }
                }
            }
            _ => reader.skip(wire)?,
        }
    }
    Ok(())
}

fn __decode_worker_request(
    data: &[u8],
) -> Result<(u32, u64, String, Vec<u8>, u32), String> {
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
    let mut invocation_mode: u32 = 0;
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
                        "WorkerRequest.invocation must be a varint (got wire type {wire})"
                    ));
                }
                let raw = reader.read_varint()?;
                invocation_mode = u32::try_from(raw).map_err(|_| {
                    "WorkerRequest.invocation is outside the uint32 range".to_string()
                })?;
                if invocation_mode > 1 {
                    return Err(format!(
                        "WorkerRequest.invocation has unknown mode {invocation_mode}"
                    ));
                }
            }
            _ => reader.skip(wire)?,
        }
    }
    Ok((protocol_version, request_id, node_name, inputs, invocation_mode))
}

fn __encode_session_frame(
    kind: u64,
    id: u64,
    status: i32,
    error_type: &str,
    error_code: &str,
    error_message: &str,
    error_stack: &str,
) -> Vec<u8> {
    let mut frame = Vec::new();
    __write_uint64_field(&mut frame, 1, __SABER_WORKER_PROTOCOL_VERSION as u64);
    __write_uint64_field(&mut frame, 2, kind);
    if id != 0 {
        __write_uint64_field(&mut frame, 3, id);
    }
    if status != 0 {
        __write_int32_field(&mut frame, 6, status);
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
            Ok((version, request_id, node_name, inputs, invocation_mode)) => {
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
                } else if invocation_mode == 1 {
                    let message =
                        "persistent invocation is not supported for Rust nodes yet".to_string();
                    let frame = __encode_session_frame(
                        3,
                        request_id,
                        2,
                        "NodeSetupError",
                        "persistent.rust_unsupported",
                        &message,
                        &message,
                    );
                    let mut raw = Vec::with_capacity(4 + frame.len());
                    raw.extend_from_slice(&(frame.len() as u32).to_be_bytes());
                    raw.extend_from_slice(&frame);
                    if let Err(error) = output.write_all(&raw).and_then(|_| output.flush()) {
                        eprintln!("saber rust worker: failed to write session frame: {error}");
                        return 1;
                    }
                    return 0;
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

pub type __SaberTransport = (Box<dyn Read>, Box<dyn Write>);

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
