//! Shared canonical types and wire protocol for Saber Foundry.
//!
//! This crate is the Rust counterpart of the Python `types.py` and
//! `canonical.py` boundary rules. It owns the canonical pin type grammar,
//! canonical value validation/coercion, the schema-aware protobuf codec for
//! node payloads, and the worker envelope/framing.

pub mod canonical;
pub mod envelope;
pub mod error;
pub mod nominal;
pub mod payload;
pub mod proto;
pub mod repr;
pub mod rust_support;
pub mod semantics;
pub mod types;

/// Shared standalone Rust worker support source embedded into generated node
/// harnesses (rustc and staged Cargo builds).
pub const RUST_WORKER_SUPPORT_SOURCE: &str = concat!(
    "#![allow(dead_code, unused_imports, non_snake_case)]\n",
    include_str!("rust_support/prelude.rs"),
    include_str!("rust_support/types.rs"),
    include_str!("rust_support/wire.rs"),
    include_str!("rust_support/decode.rs"),
    include_str!("rust_support/coerce.rs"),
    include_str!("rust_support/encode.rs"),
    include_str!("rust_support/convert.rs"),
    include_str!("rust_support/session.rs"),
    include_str!("rust_support/worker.rs"),
);

pub use canonical::{coerce_canonical_value, coerce_json_value, CanonicalError, CanonicalValue};
pub use envelope::{
    encode_frame, read_frame, write_frame, FrameError, InvocationMode, NodeContract, PinContract,
    SessionFrame, WorkerRequest, WorkerResponse, WORKER_PROTOCOL_VERSION, SESSION_FRAME_CANCEL,
    SESSION_FRAME_CLOSE, SESSION_FRAME_COMPLETE, SESSION_FRAME_REPLY, SESSION_FRAME_TRIGGER,
};
pub use error::{SemanticCategory, SemanticError};
pub use nominal::{
    checked_cast, NominalEntry, NominalRegistry, NominalType, MAX_VALIDATION_DEPTH,
};
pub use payload::{
    decode_canonical_value, encode_canonical_value, NodePayloadSchema, PayloadError, PinSchema,
};
pub use semantics::{values_equal, FloorProvider, IntrinsicProvider};
pub use types::{
    format_type, parse_type, TypeContext, TypeParseError, TypeSpec, ValueClass,
};
