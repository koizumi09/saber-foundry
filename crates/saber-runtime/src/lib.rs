#![allow(clippy::result_large_err)] // structured error context is part of public result contracts

//! Runtime execution, worker protocol, backends, and process pools for Saber Foundry.
//!
//! Contains the single-owner graph scheduler/interpreter, language-neutral
//! worker pipeline (embedded Python worker materialization, host-compiled Rust
//! harness invocation, external worker discovery, framed worker processes),
//! bounded worker pools, tracing, and the `.tests` runner.

pub mod error;
pub mod interpreter;
pub mod invoke;
pub mod literal;
pub mod node_tests;
pub mod output;
pub mod pool;
mod primitive;
pub mod process;
pub mod python_worker;
mod session;
mod task_pool;
pub mod trace;
pub mod value;

pub use error::{ErrorBlame, ErrorCategory, NodeErrorKind, NodeRuntimeError, StructuredError};
pub use pool::{InvocationOptions, WorkerPool};
pub use process::WorkerProcess;
pub use python_worker::{
    external_worker_command, language_worker_command, materialize_python_worker,
    python_worker_command, WorkerCommand,
};

pub use interpreter::{
    run_graph, structured_error_from_semantic, ExecutionError, RunOptions, RunResult,
};
pub use literal::parse_literal_value;
pub use trace::{canonical_to_json, ExecutionRecord, ExecutionTraceEvent, RuntimeWarning};
