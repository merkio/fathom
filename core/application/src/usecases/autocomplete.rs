//! Local, schema-aware SQL autocomplete.
//!
//! Pure and synchronous: it works over an [`Engine`] that indexed an already loaded schema, never
//! touches the network or the database, and is fast enough to run on every keystroke.

use sql_tools::{Completion, CompletionRequest, Diagnostic, Engine, SignatureHelp};

#[derive(Debug, Default, Clone, Copy)]
pub struct CompleteSql;

impl CompleteSql {
    pub fn execute(&self, engine: &Engine, request: &CompletionRequest) -> Completion {
        engine.complete(request)
    }

    pub fn signature_help(
        &self,
        engine: &Engine,
        request: &CompletionRequest,
    ) -> Option<SignatureHelp> {
        engine.signature_help(request)
    }

    pub fn diagnose(&self, engine: &Engine, request: &CompletionRequest) -> Vec<Diagnostic> {
        engine.diagnose(request)
    }
}
