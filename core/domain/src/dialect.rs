//! Dialect capabilities. Each database adapter supplies its own `Dialect`; no SQL-specific
//! knowledge lives in the UI.

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LimitStyle {
    /// `... LIMIT n`
    Limit,
    /// `... FETCH FIRST n ROWS ONLY`
    FetchFirst,
    /// `SELECT TOP n ...`
    Top,
}

/// How a server's databases relate to one session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum DatabaseModel {
    /// There is exactly one database and nothing to choose (a SQLite file).
    #[default]
    Single,
    /// A session sees only the database it is connected to (PostgreSQL).
    Isolated,
    /// A session sees every database, each as a schema (MySQL, ClickHouse).
    Shared,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dialect {
    pub name: &'static str,
    pub identifier_quote: char,
    /// Identifiers containing uppercase letters must be quoted to keep their case (PostgreSQL
    /// folds unquoted names to lowercase; MySQL does not).
    pub quote_mixed_case: bool,
    pub limit_style: LimitStyle,
    pub databases: DatabaseModel,
    pub keywords: &'static [&'static str],
    pub functions: &'static [&'static str],
}

impl Dialect {
    /// Quotes an identifier, doubling any embedded quote character.
    pub fn quote_identifier(&self, ident: &str) -> String {
        let q = self.identifier_quote;
        let escaped = ident.replace(q, &format!("{q}{q}"));
        format!("{q}{escaped}{q}")
    }

    /// A dialect with ANSI defaults, used by fakes and as a starting point for adapters.
    pub const ANSI: Dialect = Dialect {
        name: "ansi",
        identifier_quote: '"',
        quote_mixed_case: true,
        limit_style: LimitStyle::FetchFirst,
        databases: DatabaseModel::Single,
        keywords: &[
            "SELECT", "FROM", "WHERE", "JOIN", "ON", "GROUP", "ORDER", "BY",
        ],
        functions: &["COUNT", "SUM", "MIN", "MAX", "AVG"],
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_and_escapes_identifiers() {
        assert_eq!(Dialect::ANSI.quote_identifier("users"), "\"users\"");
        assert_eq!(Dialect::ANSI.quote_identifier("we\"ird"), "\"we\"\"ird\"");
        let mysql = Dialect {
            identifier_quote: '`',
            ..Dialect::ANSI
        };
        assert_eq!(mysql.quote_identifier("a`b"), "`a``b`");
    }
}
