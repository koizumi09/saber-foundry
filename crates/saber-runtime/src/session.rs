//! Event-component session transport (worker protocol v6).
//!
//! Each live event component owns a dedicated long-lived worker process driven
//! by a manager thread. The manager thread prepares/spawns the worker, sends
//! the start request with `event_component = true`, forwards host `COMMAND`
//! frames, and forwards worker `EVENT`/`COMPLETE`/fatal outcomes back over the
//! scheduler's unified event channel. The scheduler thread never blocks on
//! worker I/O.
//!
//! Session transport writes are cancellation-aware (non-blocking pipe writes
//! with cancellation checks) so tearing down a session never deadlocks joining
//! a manager stuck writing a large frame to a worker that is not reading.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use saber_compiler::NodeSpec;
use saber_wire::{
    encode_frame, read_frame, SessionFrame, SESSION_FRAME_COMPLETE, SESSION_FRAME_EVENT,
    WORKER_PROTOCOL_VERSION,
};

use crate::error::NodeRuntimeError;
use crate::interpreter::SchedulerEvent;
use crate::invoke::prepare_component_session;
use crate::process::ReaderEvent;
use crate::python_worker::WorkerCommand;

const TAIL_LIMIT: usize = 8192;

pub(crate) enum SessionCommand {
    Command { seq: u64, frame: SessionFrame },
    Cancel,
}

pub(crate) enum SessionEvent {
    Event {
        session_id: u64,
        frame: SessionFrame,
    },
    Complete {
        session_id: u64,
        frame: SessionFrame,
    },
    Fatal {
        session_id: u64,
        error: NodeRuntimeError,
    },
    CommandDelivered {
        session_id: u64,
        seq: u64,
    },
}

#[cfg(unix)]
mod unix_fds {
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

    const F_GETFD: i32 = 1;
    const F_SETFD: i32 = 2;
    const FD_CLOEXEC: i32 = 1;
    const F_GETFL: i32 = 3;
    const F_SETFL: i32 = 4;
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
    const O_NONBLOCK: i32 = 0x0004;
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "freebsd")))]
    const O_NONBLOCK: i32 = 0o4000;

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

    fn set_cloexec(fd: RawFd, enabled: bool) -> io::Result<()> {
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

    pub fn set_nonblocking(fd: RawFd) -> io::Result<()> {
        let flags = unsafe { fcntl(fd, F_GETFL) };
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        if unsafe { fcntl(fd, F_SETFL, flags | O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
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

/// Session-scoped worker process with cancellable non-blocking frame writes.
struct SessionWorker {
    command: WorkerCommand,
    child: Child,
    request_writer: Option<Box<dyn Write + Send>>,
    response_rx: Receiver<ReaderEvent>,
    reader_thread: Option<JoinHandle<()>>,
    output_threads: Vec<JoinHandle<()>>,
    stderr_tail: Arc<Mutex<Vec<u8>>>,
    dead: bool,
}

impl SessionWorker {
    fn spawn(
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
            let mut child = match spawn_result {
                Ok(child) => child,
                Err(error) => {
                    return Err(spawn_error(command, node_name, language, error));
                }
            };
            drop(request_r);
            drop(response_w);
            let request = File::from(request_w);
            unix_fds::set_nonblocking(request.as_raw_fd()).map_err(|error| {
                let mut setup = NodeRuntimeError::setup(
                    format!("cannot configure worker request pipe: {error}"),
                    Some(node_name.to_string()),
                    Some(language.to_string()),
                );
                let _ = child.kill();
                setup.message = format!(
                    "failed to start {} worker for node '{node_name}': cannot configure request pipe: {error}",
                    language
                );
                setup
            })?;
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

    fn stderr_tail(&self) -> String {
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

    /// Write one complete length-prefixed frame. Partial writes are retried
    /// while the cancel flag is clear; cancellation or an I/O error kills the
    /// worker rather than leaving a half-written protocol stream behind.
    fn send_frame_payload(
        &mut self,
        payload: &[u8],
        node_name: &str,
        language: &str,
        cancel: &AtomicBool,
    ) -> Result<(), NodeRuntimeError> {
        if cancel.load(Ordering::SeqCst) {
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
        let Some(mut writer) = self.request_writer.take() else {
            self.kill();
            return Err(NodeRuntimeError::setup(
                format!(
                    "{} worker for node '{node_name}' is not accepting requests: request stream is closed",
                    self.command.label
                ),
                Some(node_name.to_string()),
                Some(language.to_string()),
            ));
        };
        let mut offset = 0usize;
        let mut write_error = None;
        while offset < frame.len() {
            if cancel.load(Ordering::SeqCst) {
                drop(writer);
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
            match writer.write(&frame[offset..]) {
                Ok(0) => {
                    write_error = Some(std::io::Error::new(
                        std::io::ErrorKind::WriteZero,
                        "failed to write whole buffer",
                    ));
                    break;
                }
                Ok(count) => offset += count,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    thread::sleep(Duration::from_millis(2));
                }
                Err(error) => {
                    write_error = Some(error);
                    break;
                }
            }
        }
        if write_error.is_none() {
            loop {
                match writer.flush() {
                    Ok(()) => break,
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                        ) =>
                    {
                        if cancel.load(Ordering::SeqCst) {
                            write_error = Some(std::io::Error::new(
                                std::io::ErrorKind::Interrupted,
                                "cancelled",
                            ));
                            break;
                        }
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(error) => {
                        write_error = Some(error);
                        break;
                    }
                }
            }
        }
        if let Some(error) = write_error {
            drop(writer);
            let tail = self.failure_tail();
            self.kill();
            return Err(NodeRuntimeError::setup(
                format!(
                    "{} worker for node '{node_name}' is not accepting requests: {error}{tail}",
                    self.command.label
                ),
                Some(node_name.to_string()),
                Some(language.to_string()),
            ));
        }
        self.request_writer = Some(writer);
        Ok(())
    }

    fn recv_reader_event_timeout(&mut self, timeout: Duration) -> Option<ReaderEvent> {
        match self.response_rx.recv_timeout(timeout) {
            Ok(event) => Some(event),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(ReaderEvent::Eof),
        }
    }

    fn kill(&mut self) {
        if self.dead {
            return;
        }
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

impl Drop for SessionWorker {
    fn drop(&mut self) {
        self.kill();
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_session_thread(
    session_id: u64,
    spec: NodeSpec,
    initial_command: Option<SessionFrame>,
    command_rx: Receiver<SessionCommand>,
    cancel: Arc<AtomicBool>,
    event_tx: mpsc::Sender<SchedulerEvent>,
) -> JoinHandle<()> {
    // Reference the shared timeout reader helper so the process transport
    // module retains a single public surface for both one-shot and session
    // workers even though sessions use the cancellable writer below.
    let _ = crate::process::WorkerProcess::recv_reader_event_timeout;
    thread::spawn(move || {
        let send_event = |event: SessionEvent| {
            let _ = event_tx.send(SchedulerEvent::Session(event));
        };

        let prepared = match prepare_component_session(&spec) {
            Ok(prepared) => prepared,
            Err(error) => {
                if !cancel.load(Ordering::SeqCst) {
                    send_event(SessionEvent::Fatal { session_id, error });
                }
                return;
            }
        };
        let node_name = prepared.node_name.clone();
        let language = prepared.language.clone();
        let mut worker = match SessionWorker::spawn(&prepared.command, &node_name, &language) {
            Ok(worker) => worker,
            Err(error) => {
                if !cancel.load(Ordering::SeqCst) {
                    send_event(SessionEvent::Fatal {
                        session_id,
                        error: error.with_language_if_missing(&language),
                    });
                }
                return;
            }
        };
        if let Err(error) =
            worker.send_frame_payload(&prepared.request.encode(), &node_name, &language, &cancel)
        {
            if !cancel.load(Ordering::SeqCst) {
                send_event(SessionEvent::Fatal {
                    session_id,
                    error: error.with_language_if_missing(&language),
                });
            }
            worker.kill();
            return;
        }
        if let Some(frame) = initial_command {
            let payload = frame.encode();
            if let Err(error) = worker.send_frame_payload(&payload, &node_name, &language, &cancel)
            {
                if !cancel.load(Ordering::SeqCst) {
                    send_event(SessionEvent::Fatal {
                        session_id,
                        error: error.with_language_if_missing(&language),
                    });
                }
                worker.kill();
                return;
            }
            send_event(SessionEvent::CommandDelivered { session_id, seq: 0 });
        }

        'session: loop {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            match worker.recv_reader_event_timeout(Duration::from_millis(2)) {
                None => {}
                Some(ReaderEvent::Eof) => {
                    if !cancel.load(Ordering::SeqCst) {
                        send_event(SessionEvent::Fatal {
                            session_id,
                            error: protocol_failure(
                                &node_name,
                                &language,
                                format!(
                                    "event component worker for node '{node_name}' exited before completing its session"
                                ),
                                "session.worker_exited",
                            ),
                        });
                    }
                    break;
                }
                Some(ReaderEvent::Error(message)) => {
                    if !cancel.load(Ordering::SeqCst) {
                        send_event(SessionEvent::Fatal {
                            session_id,
                            error: protocol_failure(
                                &node_name,
                                &language,
                                format!(
                                    "event component worker for node '{node_name}' sent an invalid frame: {message}"
                                ),
                                "protocol.error",
                            ),
                        });
                    }
                    break;
                }
                Some(ReaderEvent::Frame(bytes)) => {
                    let frame = match SessionFrame::decode(&bytes) {
                        Ok(frame) => frame,
                        Err(error) => {
                            if !cancel.load(Ordering::SeqCst) {
                                send_event(SessionEvent::Fatal {
                                    session_id,
                                    error: protocol_failure(
                                        &node_name,
                                        &language,
                                        format!(
                                            "event component worker for node '{node_name}' sent an invalid session frame: {error}"
                                        ),
                                        "protocol.error",
                                    ),
                                });
                            }
                            break;
                        }
                    };
                    if frame.protocol_version != WORKER_PROTOCOL_VERSION {
                        if !cancel.load(Ordering::SeqCst) {
                            send_event(SessionEvent::Fatal {
                                session_id,
                                error: protocol_failure(
                                    &node_name,
                                    &language,
                                    format!(
                                        "event component worker for node '{node_name}' used protocol version {}; expected {}",
                                        frame.protocol_version, WORKER_PROTOCOL_VERSION
                                    ),
                                    "protocol.version",
                                ),
                            });
                        }
                        break;
                    }
                    match frame.kind {
                        SESSION_FRAME_EVENT => {
                            send_event(SessionEvent::Event { session_id, frame });
                        }
                        SESSION_FRAME_COMPLETE => {
                            send_event(SessionEvent::Complete { session_id, frame });
                            break;
                        }
                        other => {
                            if !cancel.load(Ordering::SeqCst) {
                                send_event(SessionEvent::Fatal {
                                    session_id,
                                    error: protocol_failure(
                                        &node_name,
                                        &language,
                                        format!(
                                            "event component worker for node '{node_name}' sent unexpected session frame kind {other}"
                                        ),
                                        "protocol.error",
                                    ),
                                });
                            }
                            break;
                        }
                    }
                }
            }
            loop {
                match command_rx.try_recv() {
                    Ok(SessionCommand::Command { seq, frame }) => {
                        let payload = frame.encode();
                        if let Err(error) =
                            worker.send_frame_payload(&payload, &node_name, &language, &cancel)
                        {
                            if !cancel.load(Ordering::SeqCst) {
                                send_event(SessionEvent::Fatal {
                                    session_id,
                                    error: error.with_language_if_missing(&language),
                                });
                            }
                            break 'session;
                        }
                        send_event(SessionEvent::CommandDelivered { session_id, seq });
                    }
                    Ok(SessionCommand::Cancel) => break 'session,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => break 'session,
                }
            }
        }
        // `Drop` hard-kills and reaps the dedicated worker process.
        drop(worker);
    })
}

fn protocol_failure(
    node_name: &str,
    language: &str,
    message: String,
    code: &str,
) -> NodeRuntimeError {
    NodeRuntimeError::protocol(
        message,
        Some(node_name.to_string()),
        Some(language.to_string()),
    )
    .with_code(code)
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
            language,
            command.program.to_string_lossy()
        )
    } else {
        format!(
            "failed to start {} worker for node '{node_name}' ('{}'): {error}",
            language,
            command.display_command()
        )
    };
    NodeRuntimeError::setup(
        message,
        Some(node_name.to_string()),
        Some(language.to_string()),
    )
}
