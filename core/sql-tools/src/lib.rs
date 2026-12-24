//! SQL text helpers shared by autocomplete and the editor: a tolerant lexer, scope detection,
//! completion and highlighting. Everything here is pure and synchronous (no I/O).

pub mod changes;
pub mod complete;
pub mod highlight;
pub mod lexer;
pub mod scope;
pub mod session;

pub use complete::{CompletionRequest, Suggestion, SuggestionKind, SuggestionSource, complete};
pub use highlight::{Span, SyntaxClass, highlight};
pub use lexer::{KeywordSet, Token, TokenKind, tokenize};
pub use session::{SessionEffect, session_effect};

use domain::Dialect;

/// Whether the SQL contains a statement that changes the schema (so cached metadata is stale).
pub fn changes_schema(sql: &str, dialect: &Dialect) -> bool {
    const DDL: &[&str] = &["CREATE", "ALTER", "DROP", "TRUNCATE", "RENAME"];
    let tokens = tokenize(sql, dialect);
    let mut at_statement_start = true;
    for t in tokens.iter().filter(|t| t.is_significant()) {
        let text = t.text(sql);
        if text == ";" {
            at_statement_start = true;
        } else if at_statement_start {
            at_statement_start = false;
            if t.kind == TokenKind::Word && DDL.iter().any(|k| text.eq_ignore_ascii_case(k)) {
                return true;
            }
        }
    }
    false
}

/// The significant tokens of each statement, as text.
fn statements<'a>(sql: &'a str, dialect: &Dialect) -> Vec<Vec<(&'a str, Token)>> {
    let mut statements = vec![Vec::new()];
    for t in tokenize(sql, dialect) {
        if !t.is_significant() {
            continue;
        }
        let text = t.text(sql);
        if text == ";" {
            statements.push(Vec::new());
        } else if let Some(last) = statements.last_mut() {
            last.push((text, t));
        }
    }
    statements.retain(|s| !s.is_empty());
    statements
}

/// The database named by SQL that is exactly one `USE <name>` statement.
pub fn use_database(sql: &str, dialect: &Dialect) -> Option<String> {
    let statements = statements(sql, dialect);
    let [statement] = statements.as_slice() else {
        return None;
    };
    let name = match statement.as_slice() {
        [(verb, _), name] if verb.eq_ignore_ascii_case("USE") => name,
        [(verb, _), (noun, _), name]
            if verb.eq_ignore_ascii_case("USE") && noun.eq_ignore_ascii_case("DATABASE") =>
        {
            name
        }
        _ => return None,
    };
    let (text, token) = name;
    matches!(token.kind, TokenKind::Word | TokenKind::QuotedIdent)
        .then(|| lexer::identifier_text(text, token, dialect))
}

/// Whether any statement starts with `USE`, so the session may end up in another database.
pub fn uses_database(sql: &str, dialect: &Dialect) -> bool {
    statements(sql, dialect).iter().any(|s| {
        s.first()
            .is_some_and(|(w, _)| w.eq_ignore_ascii_case("USE"))
    })
}

/// Whether the SQL may change the list of databases or the session's database: a statement that
/// starts with `USE`, or creates, drops or renames a database.
pub fn changes_databases(sql: &str, dialect: &Dialect) -> bool {
    const VERBS: &[&str] = &["CREATE", "DROP", "RENAME"];
    const NOUNS: &[&str] = &["DATABASE", "SCHEMA"];
    let one_of = |word: &str, list: &[&str]| list.iter().any(|k| word.eq_ignore_ascii_case(k));
    uses_database(sql, dialect)
        || statements(sql, dialect).iter().any(|s| {
            let Some(((verb, _), rest)) = s.split_first() else {
                return false;
            };
            // `CREATE OR REPLACE DATABASE` (MariaDB) puts two words in between.
            let noun = match rest {
                [(or, _), (replace, _), (noun, _), ..]
                    if or.eq_ignore_ascii_case("OR") && replace.eq_ignore_ascii_case("REPLACE") =>
                {
                    Some(noun)
                }
                [(noun, _), ..] => Some(noun),
                [] => None,
            };
            one_of(verb, VERBS) && noun.is_some_and(|n| one_of(n, NOUNS))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lone_use_statement_names_its_database() {
        let d = Dialect {
            identifier_quote: '`',
            ..Dialect::ANSI
        };
        for sql in [
            "USE shop",
            "use shop;",
            "  -- go\n USE `shop` ;",
            "USE DATABASE shop",
        ] {
            assert_eq!(use_database(sql, &d).as_deref(), Some("shop"), "{sql}");
        }
        for sql in ["USE", "USE a; SELECT 1", "SELECT 1", "USE 'a'", "USE a b"] {
            assert_eq!(use_database(sql, &d), None, "{sql}");
        }
    }

    #[test]
    fn statements_that_touch_databases_are_recognised() {
        let d = Dialect::ANSI;
        for sql in [
            "USE a; SELECT 1",
            "select 1; use a",
            "CREATE DATABASE x",
            "drop database if exists x",
            "CREATE OR REPLACE DATABASE x",
            "DROP SCHEMA x",
        ] {
            assert!(changes_databases(sql, &d), "{sql}");
        }
        for sql in [
            "CREATE TABLE database (id int)",
            "SELECT 'USE x'",
            "DROP TABLE t",
        ] {
            assert!(!changes_databases(sql, &d), "{sql}");
        }
    }
}
