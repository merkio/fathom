//! What JavaScript calls, without the JavaScript glue, so it is tested natively.

use std::ops::Range;

use domain::Dialect;
use serde::{Deserialize, Serialize};
use sql_tools::{
    CompletionRequest, DialectInfo, Engine, SessionEffect, SyntaxClass, changes_databases,
    changes_schema, changes_search_path, highlight, session_effect, use_database, uses_database,
};

use crate::utf16::Utf16Map;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HighlightClass {
    Keyword,
    Function,
    Identifier,
    String,
    Number,
    Comment,
    Punctuation,
}

/// A coloured piece of the text. Whitespace has none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HighlightSpan {
    pub range: Range<usize>,
    pub class: HighlightClass,
}

/// What running a statement can leave behind in its session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionEffectKind {
    /// A plain read.
    Nothing,
    /// Changes data.
    Writes,
    /// May change how later statements see the database.
    Settings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SqlClassification {
    /// The database, when the text is exactly one `USE name`: switch the tab instead of
    /// running it (on engines where a session sees every database).
    pub use_database: Option<String>,
    /// Some statement starts with `USE`.
    pub uses_database: bool,
    /// The list of databases, or the session's one, may change.
    pub changes_databases: bool,
    /// Loaded schema metadata is out of date afterwards.
    pub changes_schema: bool,
    pub changes_search_path: bool,
    /// Judged from the text alone and conservatively.
    pub effect: SessionEffectKind,
}

/// Completion for one connection.
pub struct SqlEngine {
    engine: Engine,
}

fn parse<T: serde::de::DeserializeOwned>(json: &str) -> Result<T, String> {
    serde_json::from_str(json).map_err(|e| e.to_string())
}

fn write<T: Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string(value).map_err(|e| e.to_string())
}

/// The request with its cursor in bytes, and the map back.
fn request(json: &str) -> Result<(CompletionRequest, Utf16Map), String> {
    let mut request: CompletionRequest = parse(json)?;
    let map = Utf16Map::new(&request.sql);
    request.cursor = map.byte(request.cursor);
    Ok((request, map))
}

impl SqlEngine {
    /// `dialect` is a `DialectInfo` from the server's `Welcome`.
    pub fn new(dialect: &str) -> Result<Self, String> {
        let info: DialectInfo = parse(dialect)?;
        let (_, dialect): (_, Dialect) = info.into_dialect();
        Ok(Self {
            engine: Engine::new(None, dialect),
        })
    }

    /// Indexes a `SchemaTree`; `null` while it is loading again.
    pub fn load_schema(&mut self, schema: &str) -> Result<(), String> {
        let schema: Option<domain::SchemaTree> = parse(schema)?;
        self.engine.set_schema(schema.as_ref());
        Ok(())
    }

    /// Recently run statements (a JSON array of strings): names used there rank higher.
    pub fn set_recent(&mut self, queries: &str) -> Result<(), String> {
        let queries: Vec<String> = parse(queries)?;
        self.engine.set_recent(&queries);
        Ok(())
    }

    /// A `CompletionRequest` to a `Completion`.
    pub fn complete(&self, json: &str) -> Result<String, String> {
        let (request, map) = request(json)?;
        let mut completion = self.engine.complete(&request);
        for s in &mut completion.suggestions {
            // Before `range`: these are offsets into the suggestion's own strings.
            let shown = Utf16Map::new(s.display());
            for m in &mut s.matches {
                *m = shown.range(m);
            }
            let text = Utf16Map::new(&s.text);
            for p in &mut s.placeholders {
                *p = text.range(p);
            }
            s.range = map.range(&s.range);
        }
        write(&completion)
    }

    /// A `CompletionRequest` to a `SignatureHelp` or `null`.
    pub fn signature_help(&self, json: &str) -> Result<String, String> {
        let (request, _) = request(json)?;
        let help = self.engine.signature_help(&request).map(|mut help| {
            let label = Utf16Map::new(&help.label);
            for p in &mut help.params {
                *p = label.range(p);
            }
            help
        });
        write(&help)
    }

    /// A `CompletionRequest` to the `Diagnostic`s of the statement at the cursor.
    pub fn diagnose(&self, json: &str) -> Result<String, String> {
        let (request, map) = request(json)?;
        let mut diagnostics = self.engine.diagnose(&request);
        for d in &mut diagnostics {
            d.range = map.range(&d.range);
        }
        write(&diagnostics)
    }

    /// The text's `HighlightSpan`s, in order.
    pub fn highlight(&self, sql: &str) -> Result<String, String> {
        let map = Utf16Map::new(sql);
        let spans: Vec<HighlightSpan> = highlight(sql, self.engine.dialect())
            .into_iter()
            .filter_map(|span| {
                let class = match span.class {
                    SyntaxClass::Keyword => HighlightClass::Keyword,
                    SyntaxClass::Function => HighlightClass::Function,
                    SyntaxClass::Identifier => HighlightClass::Identifier,
                    SyntaxClass::String => HighlightClass::String,
                    SyntaxClass::Number => HighlightClass::Number,
                    SyntaxClass::Comment => HighlightClass::Comment,
                    SyntaxClass::Punctuation => HighlightClass::Punctuation,
                    SyntaxClass::Whitespace => return None,
                };
                Some(HighlightSpan {
                    range: map.range(&span.range),
                    class,
                })
            })
            .collect();
        write(&spans)
    }

    /// The text's `SqlClassification`.
    pub fn classify(&self, sql: &str) -> Result<String, String> {
        let dialect = self.engine.dialect();
        write(&SqlClassification {
            use_database: use_database(sql, dialect),
            uses_database: uses_database(sql, dialect),
            changes_databases: changes_databases(sql, dialect),
            changes_schema: changes_schema(sql, dialect),
            changes_search_path: changes_search_path(sql, dialect),
            effect: match session_effect(sql, dialect) {
                SessionEffect::Nothing => SessionEffectKind::Nothing,
                SessionEffect::Writes => SessionEffectKind::Writes,
                SessionEffect::Settings => SessionEffectKind::Settings,
            },
        })
    }
}
