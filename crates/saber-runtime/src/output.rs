//! Optional process-wide capture of worker stdout/stderr for `saber run --json`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

static CAPTURE_ENABLED: AtomicBool = AtomicBool::new(false);
static CAPTURED_STDOUT: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static CAPTURED_STDERR: Mutex<Vec<u8>> = Mutex::new(Vec::new());

pub fn enable_capture() {
    if let Ok(mut stdout) = CAPTURED_STDOUT.lock() {
        stdout.clear();
    }
    if let Ok(mut stderr) = CAPTURED_STDERR.lock() {
        stderr.clear();
    }
    CAPTURE_ENABLED.store(true, Ordering::SeqCst);
}

pub fn disable_capture() -> (String, String) {
    CAPTURE_ENABLED.store(false, Ordering::SeqCst);
    let stdout = CAPTURED_STDOUT
        .lock()
        .map(|buffer| String::from_utf8_lossy(&buffer).to_string())
        .unwrap_or_default();
    let stderr = CAPTURED_STDERR
        .lock()
        .map(|buffer| String::from_utf8_lossy(&buffer).to_string())
        .unwrap_or_default();
    (stdout, stderr)
}

pub fn capture_enabled() -> bool {
    CAPTURE_ENABLED.load(Ordering::SeqCst)
}

pub fn capture_chunk(target: &str, chunk: &[u8]) {
    let buffer = if target == "stderr" {
        &CAPTURED_STDERR
    } else {
        &CAPTURED_STDOUT
    };
    if let Ok(mut buffer) = buffer.lock() {
        buffer.extend_from_slice(chunk);
    }
}
