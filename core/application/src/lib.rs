//! Use cases and ports (traits). Adapters implement the ports; only `app` wires concrete types.

pub mod backup;
pub mod declared;
pub mod error;
pub mod error_text;
pub mod export;
mod gate;
pub mod llm;
pub mod policy;
pub mod redact;
pub mod secret_wire;
pub mod usecases;

// Ports live in the `ports` crate; these re-exports keep one import path for the UI and `app`.
pub use ports;
pub use ports::{registry, streaming};
