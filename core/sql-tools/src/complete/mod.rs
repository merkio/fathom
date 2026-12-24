//! Schema-aware, offline, synchronous SQL completion, signature help and diagnostics.
//!
//! An [`Engine`] is built once per loaded schema (indexing it) and then answers requests on every
//! keystroke. Requests and answers are plain serialisable data and nothing here does I/O, starts
//! threads or uses platform code, so the engine also compiles to WebAssembly. Incomplete and
//! invalid SQL is the normal input: nothing assumes a statement is valid.

mod diagnose;
mod index;
mod matching;
mod parse;
mod resolve;
mod signature;
mod suggest;

use std::collections::HashMap;
use std::ops::Range;

use domain::{Dialect, SchemaTree};

use crate::lexer::{TokenKind, identifier_text, tokenize_editor};
use index::SchemaIndex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum SuggestionKind {
    Keyword,
    Function,
    Schema,
    Table,
    View,
    Column,
    /// A ready-made join: a condition, or a table with its condition.
    Join,
    /// Free-form text from an LLM (inline suggestions).
    Inline,
    /// A common table expression of the statement.
    Cte,
    /// A table alias, table name or output column name used in the statement.
    Alias,
    Snippet,
    /// Replaces `*` with the column list.
    Expand,
    /// A type name.
    Type,
    /// A name that occurs in the statement, offered while the schema is not loaded.
    Name,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SuggestionSource {
    /// Computed on this machine from the cached schema.
    Local,
    /// Produced by an LLM (inline suggestions, M7b).
    Llm,
}

/// One completion. Editors replace `range` with `text`; both completion sources share this type.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Suggestion {
    /// Byte range of the input to replace.
    pub range: Range<usize>,
    pub text: String,
    pub kind: SuggestionKind,
    pub source: SuggestionSource,
    /// Extra information for display, such as a column's type or its table.
    pub detail: Option<String>,
    /// What to show instead of `text` (snippets).
    #[serde(default)]
    pub label: Option<String>,
    /// Byte ranges of the label (or text) that matched what was typed.
    #[serde(default)]
    pub matches: Vec<Range<usize>>,
    /// Longer description: key, default, referenced table, signature.
    #[serde(default)]
    pub doc: Option<String>,
    /// Byte ranges within `text` for the editor to step through with Tab, in order.
    #[serde(default)]
    pub placeholders: Vec<Range<usize>>,
    /// The typed word is this suggestion's whole name.
    #[serde(default)]
    pub exact: bool,
}

impl Suggestion {
    pub fn new(
        range: Range<usize>,
        text: impl Into<String>,
        kind: SuggestionKind,
        source: SuggestionSource,
    ) -> Self {
        Self {
            range,
            text: text.into(),
            kind,
            source,
            detail: None,
            label: None,
            matches: Vec::new(),
            doc: None,
            placeholders: Vec::new(),
            exact: false,
        }
    }

    /// The text to show in a list.
    pub fn display(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.text)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Options {
    /// Add an alias to table suggestions after `FROM` and `JOIN`.
    pub table_aliases: bool,
    /// Offer snippets at the start of a statement.
    pub snippets: bool,
    /// The database the session is in, where that decides what an unqualified name means
    /// (engines on which one session sees every database). Overrides the schema's search path.
    pub database: Option<String>,
    /// Tables that exist in the session although the schema does not list them (temporary
    /// tables). Diagnostics never report them.
    pub known_tables: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CompletionRequest {
    pub sql: String,
    /// Byte offset of the cursor.
    pub cursor: usize,
    #[serde(default)]
    pub options: Options,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Completion {
    pub suggestions: Vec<Suggestion>,
    /// The schema is not loaded, so tables and columns are missing.
    pub schema_loading: bool,
}

/// The call the cursor is in.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SignatureHelp {
    /// For example `substring(string, [start]) -> text`.
    pub label: String,
    /// Byte ranges of the parameters within `label`.
    pub params: Vec<Range<usize>>,
    /// The parameter the cursor is at.
    pub active: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DiagnosticKind {
    UnknownTable,
    UnknownColumn,
    UnknownAlias,
    AmbiguousColumn,
}

/// A name that does not exist, or that could mean several things.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Diagnostic {
    /// Byte range of the name.
    pub range: Range<usize>,
    pub kind: DiagnosticKind,
    pub message: String,
    /// Names that exist and are close to it.
    pub suggestions: Vec<String>,
}

/// Completion for one connection: the dialect, the indexed schema and the names used recently.
#[derive(Debug)]
pub struct Engine {
    dialect: Dialect,
    index: Option<SchemaIndex>,
    recent: HashMap<String, u32>,
}

impl Engine {
    /// `schema` is `None` while it is loading.
    pub fn new(schema: Option<&SchemaTree>, dialect: Dialect) -> Self {
        Self {
            dialect,
            index: schema.map(SchemaIndex::new),
            recent: HashMap::new(),
        }
    }

    /// Indexes a newly loaded schema (or forgets the old one).
    pub fn set_schema(&mut self, schema: Option<&SchemaTree>) {
        self.index = schema.map(SchemaIndex::new);
    }

    /// Recently executed statements; names used there rank higher.
    pub fn set_recent(&mut self, queries: &[String]) {
        let mut counts = HashMap::new();
        for query in queries {
            for t in tokenize_editor(query, &self.dialect) {
                if matches!(t.kind, TokenKind::Word | TokenKind::QuotedIdent) {
                    let name = identifier_text(t.text(query), &t, &self.dialect).to_lowercase();
                    *counts.entry(name).or_default() += 1;
                }
            }
        }
        self.recent = counts;
    }

    pub fn dialect(&self) -> &Dialect {
        &self.dialect
    }

    pub fn complete(&self, request: &CompletionRequest) -> Completion {
        Completion {
            suggestions: suggest::suggest(self, request),
            schema_loading: self.index.is_none(),
        }
    }

    /// The signature of the function call around the cursor.
    pub fn signature_help(&self, request: &CompletionRequest) -> Option<SignatureHelp> {
        signature::signature_help(self, request)
    }

    /// Unknown and ambiguous names in the statement at the cursor. Empty whenever that cannot be
    /// said for sure.
    pub fn diagnose(&self, request: &CompletionRequest) -> Vec<Diagnostic> {
        diagnose::diagnose(self, request)
    }
}

/// The largest offset not past `cursor` that is a character boundary of `sql`.
fn clamp(sql: &str, cursor: usize) -> usize {
    let mut cursor = cursor.min(sql.len());
    while !sql.is_char_boundary(cursor) {
        cursor -= 1;
    }
    cursor
}
