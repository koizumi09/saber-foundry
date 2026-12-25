//! Bounded worker process pool and request dispatch.

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use saber_wire::{WorkerRequest, WorkerResponse};

use crate::error::NodeRuntimeError;
use crate::process::WorkerProcess;
use crate::python_worker::WorkerCommand;

#[derive(Debug, Clone)]
pub struct InvocationOptions {
    /// Advisory timeout sent in the worker request (`0` = none).
    pub timeout_ms: u64,
    /// Authoritative host deadline. On expiry the worker process is killed.
    pub deadline: Option<Instant>,
    /// External cooperative cancellation signal. When set, the worker process
    /// is hard-killed and a replacement is spawned lazily for the next call.
    pub cancel: Option<Arc<AtomicBool>>,
}

impl Default for InvocationOptions {
    fn default() -> Self {
        Self {
            timeout_ms: 0,
            deadline: None,
            cancel: None,
        }
    }
}

impl InvocationOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = timeout_ms;
        self
    }

    pub fn with_deadline(mut self, deadline: Instant) -> Self {
        self.deadline = Some(deadline);
        self
    }

    pub fn with_cancel_flag(mut self, cancel: Arc<AtomicBool>) -> Self {
        self.cancel = Some(cancel);
        self
    }
}

pub struct WorkerPool {
    max_workers: usize,
    next_request_id: u64,
    idle: HashMap<WorkerCommand, Vec<WorkerProcess>>,
    idle_count: usize,
}

impl Default for WorkerPool {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkerPool {
    pub fn new() -> Self {
        let max_workers = std::env::var("SABER_THREADS")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|value| *value > 0)
            .or_else(|| std::thread::available_parallelism().ok().map(|value| value.get()))
            .unwrap_or(4);
        Self::with_max_workers(max_workers)
    }

    pub fn with_max_workers(max_workers: usize) -> Self {
        Self {
            max_workers: max_workers.max(1),
            next_request_id: 0,
            idle: HashMap::new(),
            idle_count: 0,
        }
    }

    pub fn max_workers(&self) -> usize {
        self.max_workers
    }

    pub fn idle_worker_count(&self) -> usize {
        self.idle_count
    }

    pub(crate) fn next_id(&mut self) -> u64 {
        self.next_request_id = self.next_request_id.wrapping_add(1);
        if self.next_request_id == 0 {
            self.next_request_id = 1;
        }
        self.next_request_id
    }

    fn take_idle(&mut self, command: &WorkerCommand) -> Option<WorkerProcess> {
        let workers = self.idle.get_mut(command)?;
        while let Some(mut worker) = workers.pop() {
            self.idle_count = self.idle_count.saturating_sub(1);
            if worker.is_alive() {
                return Some(worker);
            }
        }
        None
    }

    fn release_idle(&mut self, command: WorkerCommand, worker: WorkerProcess) {
        if self.max_workers == 0 {
            return;
        }
        while self.idle_count >= self.max_workers {
            let Some(key) = self
                .idle
                .iter()
                .find(|(_, workers)| !workers.is_empty())
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(workers) = self.idle.get_mut(&key) {
                if workers.pop().is_some() {
                    self.idle_count = self.idle_count.saturating_sub(1);
                }
            }
            if self
                .idle
                .get(&key)
                .map(|workers| workers.is_empty())
                .unwrap_or(false)
            {
                self.idle.remove(&key);
            }
        }
        self.idle.entry(command).or_default().push(worker);
        self.idle_count += 1;
    }

    pub(crate) fn acquire_worker(
        &mut self,
        command: &WorkerCommand,
        node_name: &str,
        language: &str,
    ) -> Result<WorkerProcess, NodeRuntimeError> {
        match self.take_idle(command) {
            Some(worker) => Ok(worker),
            None => WorkerProcess::spawn(command, node_name, language)
                .map_err(|err| err.with_language_if_missing(language)),
        }
    }

    pub(crate) fn release_worker(&mut self, command: &WorkerCommand, worker: WorkerProcess) {
        self.release_idle(command.clone(), worker);
    }

    pub fn warm_worker(
        &mut self,
        command: &WorkerCommand,
        node_name: &str,
        language: &str,
    ) -> Result<(), NodeRuntimeError> {
        if let Some(worker) = self.take_idle(command) {
            self.release_idle(command.clone(), worker);
            return Ok(());
        }
        let worker = WorkerProcess::spawn(command, node_name, language)
            .map_err(|err| err.with_language_if_missing(language))?;
        self.release_idle(command.clone(), worker);
        Ok(())
    }

    pub fn invoke_request(
        &mut self,
        command: &WorkerCommand,
        request: &WorkerRequest,
        options: &InvocationOptions,
        node_name: &str,
        language: &str,
    ) -> Result<WorkerResponse, NodeRuntimeError> {
        let mut worker = self.acquire_worker(command, node_name, language)?;
        let request_id = self.next_id();
        let mut request = request.clone();
        request.request_id = request_id;
        if request.timeout_ms == 0 && options.timeout_ms != 0 {
            request.timeout_ms = options.timeout_ms;
        }
        if let Err(error) = worker.send_request(&request, node_name, language) {
            return Err(error.with_language_if_missing(language));
        }
        let cancel = options.cancel.as_deref();
        match worker.await_response(
            request_id,
            node_name,
            language,
            options.deadline,
            cancel,
        ) {
            Ok(response) => {
                if worker.is_alive() {
                    self.release_idle(command.clone(), worker);
                }
                Ok(response)
            }
            Err(error) => {
                // `await_response` marks timeout/cancel/protocol failures dead;
                // dropping the process ensures it is killed before a later
                // lazy respawn.
                drop(worker);
                Err(error.with_language_if_missing(language))
            }
        }
    }

    pub fn shutdown(&mut self) {
        self.idle.clear();
        self.idle_count = 0;
    }
}
