//! Persistent invocation session transport.
//!
//! Each persistent session owns a dedicated long-lived worker process driven
//! by a manager thread. The manager thread prepares/spawns the worker, sends
//! the session start request with the first trigger's inputs, forwards FIFO
//! trigger frames from the scheduler, and forwards reply/complete frames back
//! over the scheduler's unified event channel. The scheduler thread never
//! blocks on worker I/O.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use saber_compiler::NodeSpec;
use saber_wire::{
    CanonicalValue, SessionFrame, WORKER_PROTOCOL_VERSION, SESSION_FRAME_COMPLETE,
    SESSION_FRAME_REPLY,
};

use crate::error::NodeRuntimeError;
use crate::interpreter::SchedulerEvent;
use crate::invoke::prepare_persistent;
use crate::pool::InvocationOptions;
use crate::process::{ReaderEvent, WorkerProcess};

pub(crate) enum SessionCommand {
    Trigger(SessionFrame),
    Cancel,
}

pub(crate) enum SessionEvent {
    Reply {
        session_id: u64,
        trigger_id: u64,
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
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_session_thread(
    session_id: u64,
    owner_request_id: u64,
    spec: NodeSpec,
    inputs: Vec<CanonicalValue>,
    command_rx: Receiver<SessionCommand>,
    cancel: Arc<AtomicBool>,
    event_tx: Sender<SchedulerEvent>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let send_event = |event: SessionEvent| {
            let _ = event_tx.send(SchedulerEvent::Session(event));
        };

        let prepared = match prepare_persistent(
            &spec,
            &inputs,
            &InvocationOptions::new(),
            owner_request_id,
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                send_event(SessionEvent::Fatal {
                    session_id,
                    error,
                });
                return;
            }
        };
        let node_name = prepared.node_name.clone();
        let language = prepared.language.clone();
        let mut worker = match WorkerProcess::spawn(&prepared.command, &node_name, &language) {
            Ok(worker) => worker,
            Err(error) => {
                send_event(SessionEvent::Fatal {
                    session_id,
                    error: error.with_language_if_missing(&language),
                });
                return;
            }
        };
        if let Err(error) = worker.send_request(&prepared.request, &node_name, &language) {
            send_event(SessionEvent::Fatal {
                session_id,
                error: error.with_language_if_missing(&language),
            });
            worker.kill();
            return;
        }

        loop {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            let mut disconnected = false;
            loop {
                match command_rx.try_recv() {
                    Ok(SessionCommand::Trigger(frame)) => {
                        let payload = frame.encode();
                        if let Err(error) =
                            worker.send_frame_payload(&payload, &node_name, &language)
                        {
                            send_event(SessionEvent::Fatal {
                                session_id,
                                error: error.with_language_if_missing(&language),
                            });
                            disconnected = true;
                            break;
                        }
                    }
                    Ok(SessionCommand::Cancel) => {
                        disconnected = true;
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
            if disconnected {
                break;
            }
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            let event = worker.recv_reader_event_timeout(Duration::from_millis(2));
            match event {
                None => continue,
                Some(ReaderEvent::Eof) => {
                    send_event(SessionEvent::Fatal {
                        session_id,
                        error: protocol_failure(
                            &node_name,
                            &language,
                            format!(
                                "persistent worker for node '{node_name}' exited before completing its session"
                            ),
                            "session.worker_exited",
                        ),
                    });
                    break;
                }
                Some(ReaderEvent::Error(message)) => {
                    send_event(SessionEvent::Fatal {
                        session_id,
                        error: protocol_failure(
                            &node_name,
                            &language,
                            format!(
                                "persistent worker for node '{node_name}' sent an invalid frame: {message}"
                            ),
                            "protocol.error",
                        ),
                    });
                    break;
                }
                Some(ReaderEvent::Frame(bytes)) => {
                    let frame = match SessionFrame::decode(&bytes) {
                        Ok(frame) => frame,
                        Err(error) => {
                            send_event(SessionEvent::Fatal {
                                session_id,
                                error: protocol_failure(
                                    &node_name,
                                    &language,
                                    format!(
                                        "persistent worker for node '{node_name}' sent an invalid session frame: {error}"
                                    ),
                                    "protocol.error",
                                ),
                            });
                            break;
                        }
                    };
                    if frame.protocol_version != WORKER_PROTOCOL_VERSION {
                        send_event(SessionEvent::Fatal {
                            session_id,
                            error: protocol_failure(
                                &node_name,
                                &language,
                                format!(
                                    "persistent worker for node '{node_name}' used protocol version {}; expected {}",
                                    frame.protocol_version, WORKER_PROTOCOL_VERSION
                                ),
                                "protocol.version",
                            ),
                        });
                        break;
                    }
                    match frame.kind {
                        SESSION_FRAME_REPLY => {
                            let trigger_id = frame.id;
                            send_event(SessionEvent::Reply {
                                session_id,
                                trigger_id,
                                frame,
                            });
                        }
                        SESSION_FRAME_COMPLETE => {
                            send_event(SessionEvent::Complete { session_id, frame });
                            break;
                        }
                        other => {
                            send_event(SessionEvent::Fatal {
                                session_id,
                                error: protocol_failure(
                                    &node_name,
                                    &language,
                                    format!(
                                        "persistent worker for node '{node_name}' sent unexpected session frame kind {other}"
                                    ),
                                    "protocol.error",
                                ),
                            });
                            break;
                        }
                    }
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
