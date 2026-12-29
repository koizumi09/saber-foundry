//! Subprocess worker process transport and framed response reader threads.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use saber_wire::{
    encode_frame, read_frame, WorkerRequest, WorkerResponse, WORKER_PROTOCOL_VERSION,
};

use crate::error::{NodeErrorKind, NodeRuntimeError};
use crate::python_worker::WorkerCommand;

const TAIL_LIMIT: usize = 8192;

#[derive(Debug)]
pub(crate) enum ReaderEvent {
    Frame(Vec<u8>),
    Eof,
    Error(String),
}

#[cfg(unix)]
mod unix_fds {
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

    const F_GETFD: i32 = 1;
    const F_SETFD: i32 = 2;
    const FD_CLOEXEC: i32 = 1;

    extern "C" {
        fn pipe(fds: *mut i32) -> i32;
        fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    }

    pub fn make_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
        let mut fds = [-1i32; 2];
        let result = unsafe { pipe(fds.as_mut_ptr()) };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
        let read = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let write = unsafe { OwnedFd::from_raw_fd(fds[1]) };
        set_cloexec(read.as_raw_fd(), true)?;
        set_cloexec(write.as_raw_fd(), true)?;
        Ok((read, write))
    }

    pub fn set_cloexec(fd: RawFd, enabled: bool) -> io::Result<()> {
        let flags = unsafe { fcntl(fd, F_GETFD) };
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        let new_flags = if enabled {
            flags | FD_CLOEXEC
        } else {
            flags & !FD_CLOEXEC
        };
        if unsafe { fcntl(fd, F_SETFD, new_flags) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn clear_cloexec_raw(fd: RawFd) -> io::Result<()> {
        set_cloexec(fd, false)
    }
}

fn pump_stream<R: Read + Send + 'static>(
    mut stream: R,
    target: &'static str,
    tail: Arc<Mutex<Vec<u8>>>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        loop {
            match stream.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    let chunk = &buffer[..count];
                    if target == "stderr" {
                        if let Ok(mut tail) = tail.lock() {
                            tail.extend_from_slice(chunk);
                            if tail.len() > TAIL_LIMIT {
                                let excess = tail.len() - TAIL_LIMIT;
                                tail.drain(..excess);
                            }
                        }
                    }
                    if crate::output::capture_enabled() {
                        crate::output::capture_chunk(target, chunk);
                    } else {
                        match target {
                            "stdout" => {
                                let mut out = std::io::stdout().lock();
                                let _ = out.write_all(chunk);
                                let _ = out.flush();
                            }
                            "stderr" => {
                                let mut err = std::io::stderr().lock();
                                let _ = err.write_all(chunk);
                                let _ = err.flush();
                            }
                            _ => {}
                        }
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    })
}

pub struct WorkerProcess {
    command: WorkerCommand,
    child: Child,
    request_writer: Option<Box<dyn Write + Send>>,
    response_rx: Receiver<ReaderEvent>,
    reader_thread: Option<JoinHandle<()>>,
    output_threads: Vec<JoinHandle<()>>,
    stderr_tail: Arc<Mutex<Vec<u8>>>,
    dead: bool,
}

impl WorkerProcess {
    pub fn spawn(
        command: &WorkerCommand,
        node_name: &str,
        language: &str,
    ) -> Result<Self, NodeRuntimeError> {
        let mut child_command = Command::new(&command.program);
        child_command.args(&command.args);
        child_command.stdin(Stdio::null());
        child_command.stdout(Stdio::piped());
        child_command.stderr(Stdio::piped());

        #[cfg(unix)]
        let (mut child, request_writer, response_reader) = {
            use std::fs::File;
            use std::os::fd::AsRawFd;
            use std::os::unix::process::CommandExt;

            let (request_r, request_w) = unix_fds::make_pipe().map_err(|error| {
                NodeRuntimeError::setup(
                    format!("cannot create worker request pipe: {error}"),
                    Some(node_name.to_string()),
                    Some(language.to_string()),
                )
            })?;
            let (response_r, response_w) = unix_fds::make_pipe().map_err(|error| {
                NodeRuntimeError::setup(
                    format!("cannot create worker response pipe: {error}"),
                    Some(node_name.to_string()),
                    Some(language.to_string()),
                )
            })?;
            child_command.env("SABER_REQUEST_FD", request_r.as_raw_fd().to_string());
            child_command.env("SABER_RESPONSE_FD", response_w.as_raw_fd().to_string());
            let request_r_fd = request_r.as_raw_fd();
            let response_w_fd = response_w.as_raw_fd();
            unsafe {
                child_command.pre_exec(move || {
                    unix_fds::clear_cloexec_raw(request_r_fd)?;
                    unix_fds::clear_cloexec_raw(response_w_fd)?;
                    Ok(())
                });
            }
            let spawn_result = child_command.spawn();
            let child = match spawn_result {
                Ok(child) => child,
                Err(error) => {
                    return Err(spawn_error(command, node_name, language, error));
                }
            };
            drop(request_r);
            drop(response_w);
            let request = File::from(request_w);
            let response = File::from(response_r);
            (
                child,
                Box::new(request) as Box<dyn Write + Send>,
                Box::new(response) as Box<dyn Read + Send>,
            )
        };

        #[cfg(not(unix))]
        let (mut child, request_writer, response_reader) = {
            let mut child = child_command
                .spawn()
                .map_err(|error| spawn_error(command, node_name, language, error))?;
            let stdin = child.stdin.take().ok_or_else(|| {
                NodeRuntimeError::setup(
                    "worker process has no stdin pipe",
                    Some(node_name.to_string()),
                    Some(language.to_string()),
                )
            })?;
            let stdout = child.stdout.take().ok_or_else(|| {
                NodeRuntimeError::setup(
                    "worker process has no stdout pipe",
                    Some(node_name.to_string()),
                    Some(language.to_string()),
                )
            })?;
            (
                child,
                Box::new(stdin) as Box<dyn Write + Send>,
                Box::new(stdout) as Box<dyn Read + Send>,
            )
        };

        let stderr_tail = Arc::new(Mutex::new(Vec::new()));
        let mut output_threads = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            output_threads.push(pump_stream(stdout, "stdout", stderr_tail.clone()));
        }
        if let Some(stderr) = child.stderr.take() {
            output_threads.push(pump_stream(stderr, "stderr", stderr_tail.clone()));
        }
        let (sender, response_rx) = mpsc::channel();
        let reader_thread = thread::spawn(move || {
            let mut reader = response_reader;
            loop {
                match read_frame(&mut reader) {
                    Ok(Some(frame)) => {
                        if sender.send(ReaderEvent::Frame(frame)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => {
                        let _ = sender.send(ReaderEvent::Eof);
                        break;
                    }
                    Err(error) => {
                        let _ = sender.send(ReaderEvent::Error(error.to_string()));
                        break;
                    }
                }
            }
        });

        Ok(Self {
            command: command.clone(),
            child,
            request_writer: Some(request_writer),
            response_rx,
            reader_thread: Some(reader_thread),
            output_threads,
            stderr_tail,
            dead: false,
        })
    }

    pub fn is_alive(&mut self) -> bool {
        if self.dead {
            return false;
        }
        match self.child.try_wait() {
            Ok(None) => true,
            Ok(Some(_)) | Err(_) => {
                self.dead = true;
                false
            }
        }
    }

    pub fn stderr_tail(&self) -> String {
        self.stderr_tail
            .lock()
            .map(|tail| String::from_utf8_lossy(&tail).trim().to_string())
            .unwrap_or_default()
    }

    fn failure_tail(&self) -> String {
        let tail = self.stderr_tail();
        if tail.is_empty() {
            String::new()
        } else {
            format!("\nworker stderr:\n{tail}")
        }
    }

    pub fn send_request(
        &mut self,
        request: &WorkerRequest,
        node_name: &str,
        language: &str,
    ) -> Result<(), NodeRuntimeError> {
        self.send_frame_payload(&request.encode(), node_name, language)
    }

    /// Write one raw protobuf message as a length-prefixed frame. Used for
    /// event-component start requests, queue command frames, and bidirectional session frames.
    pub(crate) fn send_frame_payload(
        &mut self,
        payload: &[u8],
        node_name: &str,
        language: &str,
    ) -> Result<(), NodeRuntimeError> {
        if self.dead {
            return Err(NodeRuntimeError::setup(
                format!(
                    "{} worker for node '{node_name}' is not running",
                    self.command.label
                ),
                Some(node_name.to_string()),
                Some(language.to_string()),
            ));
        }
        let frame = encode_frame(payload).map_err(|error| {
            NodeRuntimeError::protocol(
                format!("cannot frame worker request for node '{node_name}': {error}"),
                Some(node_name.to_string()),
                Some(language.to_string()),
            )
        })?;
        let result = match self.request_writer.as_mut() {
            Some(writer) => writer.write_all(&frame).and_then(|_| writer.flush()),
            None => Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "request stream is closed",
            )),
        };
        if let Err(error) = result {
            self.kill();
            return Err(NodeRuntimeError::setup(
                format!(
                    "{} worker for node '{node_name}' is not accepting requests: {error}{}",
                    self.command.label,
                    self.failure_tail()
                ),
                Some(node_name.to_string()),
                Some(language.to_string()),
            ));
        }
        Ok(())
    }

    /// Receive the next reader event, waiting at most `timeout`. Returns
    /// `None` on timeout; EOF/disconnection is reported as `ReaderEvent::Eof`.
    pub(crate) fn recv_reader_event_timeout(&mut self, timeout: Duration) -> Option<ReaderEvent> {
        match self.response_rx.recv_timeout(timeout) {
            Ok(event) => Some(event),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(ReaderEvent::Eof),
        }
    }

    pub fn await_response(
        &mut self,
        request_id: u64,
        node_name: &str,
        language: &str,
        deadline: Option<Instant>,
        cancel: Option<&AtomicBool>,
    ) -> Result<WorkerResponse, NodeRuntimeError> {
        if self.dead {
            return Err(NodeRuntimeError::protocol(
                format!(
                    "{} worker for node '{node_name}' is not running",
                    self.command.label
                ),
                Some(node_name.to_string()),
                Some(language.to_string()),
            ));
        }
        loop {
            if cancel
                .map(|flag| flag.load(Ordering::SeqCst))
                .unwrap_or(false)
            {
                self.kill();
                return Err(NodeRuntimeError::cancelled(
                    format!(
                        "{} worker for node '{node_name}' was cancelled",
                        self.command.label
                    ),
                    Some(node_name.to_string()),
                    Some(language.to_string()),
                ));
            }
            if let Some(deadline) = deadline {
                if Instant::now() >= deadline {
                    self.kill();
                    return Err(NodeRuntimeError::timeout(
                        format!(
                            "{} worker for node '{node_name}' exceeded its deadline",
                            self.command.label
                        ),
                        Some(node_name.to_string()),
                        Some(language.to_string()),
                    ));
                }
            }
            let event = match deadline {
                Some(deadline) => {
                    let now = Instant::now();
                    let mut remaining = deadline.saturating_duration_since(now);
                    if cancel.is_some() {
                        remaining = remaining.min(Duration::from_millis(20));
                    }
                    match self.response_rx.recv_timeout(remaining) {
                        Ok(event) => event,
                        Err(RecvTimeoutError::Timeout) => continue,
                        Err(RecvTimeoutError::Disconnected) => {
                            self.mark_dead();
                            return Err(self.exited_error(node_name, language));
                        }
                    }
                }
                None => {
                    if cancel.is_some() {
                        match self.response_rx.recv_timeout(Duration::from_millis(20)) {
                            Ok(event) => event,
                            Err(RecvTimeoutError::Timeout) => continue,
                            Err(RecvTimeoutError::Disconnected) => {
                                self.mark_dead();
                                return Err(self.exited_error(node_name, language));
                            }
                        }
                    } else {
                        match self.response_rx.recv() {
                            Ok(event) => event,
                            Err(_) => {
                                self.mark_dead();
                                return Err(self.exited_error(node_name, language));
                            }
                        }
                    }
                }
            };
            match event {
                ReaderEvent::Eof => {
                    self.mark_dead();
                    return Err(self.exited_error(node_name, language));
                }
                ReaderEvent::Error(message) => {
                    self.mark_dead();
                    return Err(NodeRuntimeError::protocol(
                        format!(
                            "{} worker for node '{node_name}' sent an invalid response frame: {message}{}",
                            self.command.label,
                            self.failure_tail()
                        ),
                        Some(node_name.to_string()),
                        Some(language.to_string()),
                    ));
                }
                ReaderEvent::Frame(bytes) => {
                    let response = match WorkerResponse::decode(&bytes) {
                        Ok(response) => response,
                        Err(error) => {
                            self.mark_dead();
                            return Err(NodeRuntimeError::protocol(
                                format!(
                                    "{} worker for node '{node_name}' returned an invalid response: {error}",
                                    self.command.label
                                ),
                                Some(node_name.to_string()),
                                Some(language.to_string()),
                            ));
                        }
                    };
                    if response.protocol_version != WORKER_PROTOCOL_VERSION {
                        self.mark_dead();
                        return Err(NodeRuntimeError::protocol(
                            format!(
                                "{} worker for node '{node_name}' returned unsupported protocol version {}; expected {}",
                                self.command.label,
                                response.protocol_version,
                                WORKER_PROTOCOL_VERSION
                            ),
                            Some(node_name.to_string()),
                            Some(language.to_string()),
                        )
                        .with_code("protocol.version"));
                    }
                    if response.request_id != request_id {
                        // Stale response from a previous request: discard it.
                        continue;
                    }
                    return Ok(response);
                }
            }
        }
    }

    fn exited_error(&mut self, node_name: &str, language: &str) -> NodeRuntimeError {
        let code = match self.child.try_wait() {
            Ok(Some(status)) => status.code(),
            _ => None,
        };
        NodeRuntimeError::setup(
            format!(
                "{} worker for node '{node_name}' exited before responding{}{}",
                self.command.label,
                code.map(|code| format!(" (exit code {code})"))
                    .unwrap_or_default(),
                self.failure_tail()
            ),
            Some(node_name.to_string()),
            Some(language.to_string()),
        )
    }

    fn mark_dead(&mut self) {
        self.dead = true;
        self.request_writer = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(thread) = self.reader_thread.take() {
            let _ = thread.join();
        }
        for thread in self.output_threads.drain(..) {
            let _ = thread.join();
        }
    }

    pub fn kill(&mut self) {
        if !self.dead {
            self.dead = true;
            self.request_writer = None;
            let _ = self.child.kill();
            let _ = self.child.wait();
            if let Some(thread) = self.reader_thread.take() {
                let _ = thread.join();
            }
            for thread in self.output_threads.drain(..) {
                let _ = thread.join();
            }
        }
    }
}

impl Drop for WorkerProcess {
    fn drop(&mut self) {
        self.kill();
    }
}

fn spawn_error(
    command: &WorkerCommand,
    node_name: &str,
    language: &str,
    error: std::io::Error,
) -> NodeRuntimeError {
    let message = if error.kind() == std::io::ErrorKind::NotFound {
        format!(
            "failed to start {} worker for node '{node_name}': executable '{}' was not found ({error})",
            language, command.program.to_string_lossy()
        )
    } else {
        format!(
            "failed to start {} worker for node '{node_name}' ('{}'): {error}",
            language,
            command.display_command()
        )
    };
    let mut runtime_error = NodeRuntimeError::setup(
        message,
        Some(node_name.to_string()),
        Some(language.to_string()),
    );
    if runtime_error.kind == NodeErrorKind::Setup {
        runtime_error.error_type = "NodeSetupError".to_string();
    }
    runtime_error
}
