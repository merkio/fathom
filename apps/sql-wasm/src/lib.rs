//! `sql-tools` for JavaScript editors: completion, signature help, diagnostics, highlighting and
//! the classification of `USE` and reads.
//!
//! Load a schema once into a [`SqlEngine`], then ask it on every keystroke. Messages are JSON
//! with the types of the wire protocol (`protocol.ts`). **Every offset that crosses this
//! boundary counts UTF-16 code units**, as JavaScript strings and their editors do.

mod api;
#[cfg(target_arch = "wasm32")]
mod js;
mod utf16;

pub use api::{
    EditableTable, HighlightClass, HighlightSpan, SessionEffectKind, SqlClassification, SqlEngine,
};
pub use utf16::Utf16Map;
