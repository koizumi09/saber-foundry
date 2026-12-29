use super::*;

#[test]
fn external_worker_discovery_stale_response_and_protocol_mismatch() {
    init_test_cache();
    let tmp = TempDir::new();
    let worker_path = materialize_python_worker().unwrap();
    let wire_dir = worker_path.parent().unwrap();
    let script_path = tmp.write("dummy.py", "def anything():\n    return 1\n");

    // Build the fake workers with straightforward os.read/os.write loops.
    let fake_worker = format!(
        "#!/usr/bin/env python3\nimport os, sys\nsys.path.insert(0, {wire_dir:?})\nimport saber_wire\n\ndef read_exact(fd, n):\n    b = bytearray()\n    while len(b) < n:\n        c = os.read(fd, n - len(b))\n        if not c: return None\n        b.extend(c)\n    return bytes(b)\n\ndef write_frame(fd, data):\n    frame = len(data).to_bytes(4, 'big') + data\n    off = 0\n    while off < len(frame):\n        off += os.write(fd, frame[off:])\n\ninfd = int(os.environ['SABER_REQUEST_FD'])\noutfd = int(os.environ['SABER_RESPONSE_FD'])\nwhile True:\n    h = read_exact(infd, 4)\n    if h is None: break\n    n = int.from_bytes(h, 'big')\n    body = read_exact(infd, n)\n    if body is None: break\n    req = saber_wire.decode_worker_request(body)\n    values = saber_wire.decode_pins(req.inputs_pins, req.input_bytes, 'input')\n    outputs = saber_wire.encode_pins(req.output_pins, [values[0] * 2], 'output')\n    stale = saber_wire.encode_worker_response(req.request_id + 999, 0, outputs=outputs)\n    write_frame(outfd, stale)\n    real = saber_wire.encode_worker_response(req.request_id, 0, outputs=outputs)\n    write_frame(outfd, real)\n",
        wire_dir = wire_dir.to_string_lossy()
    );
    let worker = tmp.write("fake_worker.py", &fake_worker);
    let mut perms = fs::metadata(&worker).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&worker, perms).unwrap();

    let language = "fakelang";
    let env_key = "SABER_WORKER_FAKELANG";
    std::env::set_var(env_key, &worker);
    let spec = script_spec(
        tmp.path(),
        "double",
        language,
        &script_path,
        Vec::new(),
        vec![pin("x", "int")],
        vec![pin("out", "int")],
    );
    let mut pool = WorkerPool::with_max_workers(2);
    let result = invoke(&mut pool, &spec, &[CanonicalValue::Int(21)]);
    std::env::remove_var(env_key);
    assert_eq!(result.unwrap(), vec![CanonicalValue::Int(42)]);

    let mismatch_worker = format!(
        "#!/usr/bin/env python3\nimport os, sys\nsys.path.insert(0, {wire_dir:?})\nimport saber_wire\n\ndef read_exact(fd, n):\n    b = bytearray()\n    while len(b) < n:\n        c = os.read(fd, n - len(b))\n        if not c: return None\n        b.extend(c)\n    return bytes(b)\n\ninfd = int(os.environ['SABER_REQUEST_FD'])\noutfd = int(os.environ['SABER_RESPONSE_FD'])\nwhile True:\n    h = read_exact(infd, 4)\n    if h is None: break\n    body = read_exact(infd, int.from_bytes(h, 'big'))\n    if body is None: break\n    req = saber_wire.decode_worker_request(body)\n    payload = bytearray()\n    saber_wire.write_varint_field(payload, 1, 1)\n    if req.request_id: saber_wire.write_varint_field(payload, 2, req.request_id)\n    frame = len(payload).to_bytes(4, 'big') + bytes(payload)\n    os.write(outfd, frame)\n",
        wire_dir = wire_dir.to_string_lossy()
    );
    let mismatch = tmp.write("mismatch_worker.py", &mismatch_worker);
    let mut perms = fs::metadata(&mismatch).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&mismatch, perms).unwrap();
    let language2 = "mismatchlang";
    std::env::set_var("SABER_WORKER_MISMATCHLANG", &mismatch);
    let spec2 = script_spec(
        tmp.path(),
        "anything",
        language2,
        &script_path,
        Vec::new(),
        vec![],
        vec![pin("out", "int")],
    );
    let err = invoke(&mut pool, &spec2, &[]).unwrap_err();
    std::env::remove_var("SABER_WORKER_MISMATCHLANG");
    assert_eq!(err.kind, NodeErrorKind::Protocol);
    assert!(err.message.contains("protocol version"), "{}", err.message);

    let missing_spec = script_spec(
        tmp.path(),
        "anything",
        "nonexistentlang",
        &script_path,
        Vec::new(),
        vec![],
        vec![pin("out", "int")],
    );
    let err = invoke(&mut pool, &missing_spec, &[]).unwrap_err();
    assert_eq!(err.kind, NodeErrorKind::Setup);
    assert!(
        err.message.contains("was not found") || err.message.contains("failed to start"),
        "{}",
        err.message
    );
}

#[test]
fn external_worker_decode_error_maps_to_boundary_type_mismatch() {
    init_test_cache();
    let tmp = TempDir::new();
    let worker_path = materialize_python_worker().unwrap();
    let wire_dir = worker_path.parent().unwrap();
    let fake_worker = format!(
        "#!/usr/bin/env python3\nimport os, sys\nsys.path.insert(0, {wire_dir:?})\nimport saber_wire\n\ndef read_exact(fd, n):\n    b = bytearray()\n    while len(b) < n:\n        c = os.read(fd, n - len(b))\n        if not c: return None\n        b.extend(c)\n    return bytes(b)\n\ninfd = int(os.environ['SABER_REQUEST_FD'])\noutfd = int(os.environ['SABER_RESPONSE_FD'])\nh = read_exact(infd, 4)\nn = int.from_bytes(h, 'big')\nbody = read_exact(infd, n)\nreq = saber_wire.decode_worker_request(body)\nmessage = \"input 'x' expects int, got str\"\nresponse = saber_wire.encode_worker_response(\n    req.request_id,\n    2,\n    error_type='DecodeError',\n    error_message=message,\n    error_stack=message,\n)\nos.write(outfd, len(response).to_bytes(4, 'big') + response)\n",
        wire_dir = wire_dir.to_string_lossy()
    );
    let worker = tmp.write("decode_error_worker.py", &fake_worker);
    let mut perms = fs::metadata(&worker).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&worker, perms).unwrap();
    let script_path = tmp.write("dummy.py", "def decoded(x):\n    return x\n");
    let language = "decodeerrorlang";
    std::env::set_var("SABER_WORKER_DECODEERRORLANG", &worker);
    let spec = script_spec(
        tmp.path(),
        "decoded",
        language,
        &script_path,
        Vec::new(),
        vec![pin("x", "int")],
        vec![pin("out", "int")],
    );
    let mut pool = WorkerPool::with_max_workers(1);
    let error = invoke(&mut pool, &spec, &[CanonicalValue::Int(7)]).unwrap_err();
    std::env::remove_var("SABER_WORKER_DECODEERRORLANG");
    assert_eq!(error.kind, NodeErrorKind::Payload);
    assert_eq!(error.code.as_deref(), Some("type.mismatch"));
    assert_eq!(error.error_type, "TypeError");
    assert_eq!(error.pin.as_deref(), Some("x"));
    assert!(
        error.message.contains("input 'x' expects int"),
        "{}",
        error.message
    );
}
