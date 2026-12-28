#![allow(dead_code, unused_imports, non_snake_case)]

//! Standalone Rust worker support source.
//!
//! This file is compiled as part of `saber-wire` (to catch syntax/type errors)
//! and is also embedded verbatim into generated Rust node harnesses.  It must
//! therefore only depend on `std`.

include!("rust_support/prelude.rs");
include!("rust_support/types.rs");
include!("rust_support/wire.rs");
include!("rust_support/decode.rs");
include!("rust_support/coerce.rs");
include!("rust_support/encode.rs");
include!("rust_support/convert.rs");
include!("rust_support/session.rs");
include!("rust_support/worker.rs");
