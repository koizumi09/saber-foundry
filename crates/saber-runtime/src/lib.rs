//! Runtime worker protocol, backends, and process pools for Saber Foundry.
//!
//! Phase 3 implements the language-neutral worker pipeline: embedded Python
//! worker materialization, host-compiled Rust harness invocation, external
//! worker discovery, framed worker processes, and bounded lazy pools.

pub mod error;
pub mod interpreter;
pub mod invoke;
pub mod literal;
pub mod node_tests;
pub mod output;
pub mod pool;
pub mod process;
pub mod python_worker;
pub mod trace;
pub mod value;

pub use error::{NodeErrorKind, NodeRuntimeError};
pub use pool::{InvocationOptions, WorkerPool};
pub use process::WorkerProcess;
pub use python_worker::{
    external_worker_command, language_worker_command, materialize_python_worker,
    python_worker_command, WorkerCommand,
};

pub use interpreter::{run_graph, ExecutionError, RunOptions, RunResult};
pub use literal::parse_literal_value;
pub use trace::{canonical_to_json, ExecutionRecord, ExecutionTraceEvent, RuntimeWarning};
