//! `typescript/protocol.ts` is generated from the Rust types; this fails when it is out of date.
#![allow(clippy::expect_used, clippy::panic)] // a test tool

mod support;

/// The frames, and what `sql-wasm` takes and returns.
const ROOTS: &[&str] = &[
    "ClientFrame",
    "ServerFrame",
    "CompletionRequest",
    "Completion",
    "SignatureHelp",
    "Diagnostic",
    "HighlightSpan",
    "SqlClassification",
    "EditableTable",
];

#[test]
fn the_checked_in_types_are_up_to_date() {
    let sources = support::Sources::read();
    let generated = support::typescript(&sources, ROOTS, protocol::VERSION);
    support::golden("backends/protocol/typescript/protocol.ts", &generated);
}
