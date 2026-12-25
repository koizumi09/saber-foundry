//! Shared canonical types and wire protocol for Saber Foundry.
//!
//! This crate is the Rust counterpart of the Python `types.py` and
//! `canonical.py` boundary rules. It owns the canonical pin type grammar,
//! canonical value validation/coercion, the schema-aware protobuf codec for
//! node payloads, and the worker envelope/framing.

pub mod canonical;
pub mod envelope;
pub mod payload;
pub mod proto;
pub mod rust_support;
pub mod types;

/// Shared standalone Rust worker support source embedded into generated node
/// harnesses (rustc and staged Cargo builds).
pub const RUST_WORKER_SUPPORT_SOURCE: &str = include_str!("rust_support.rs");

pub use canonical::{coerce_canonical_value, coerce_json_value, CanonicalError, CanonicalValue};
pub use envelope::{
    encode_frame, read_frame, write_frame, FrameError, NodeContract, PinContract, WorkerRequest,
    WorkerResponse, WORKER_PROTOCOL_VERSION,
};
pub use payload::{NodePayloadSchema, PayloadError, PinSchema};
pub use types::{format_type, parse_type, TypeParseError, TypeSpec};
