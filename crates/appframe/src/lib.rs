//! Modular Rust backend framework: `schema`, `state`, `db`, `api`, `http`, `crud`, and `sdk`; see `docs/architecture.md`.

pub mod api;
pub mod crud;
pub mod db;
pub mod http;
pub mod schema;
pub mod sdk;
pub mod state;
pub mod validation;
#[cfg(feature = "ws")]
pub mod ws;

#[doc(hidden)]
pub use serde;
