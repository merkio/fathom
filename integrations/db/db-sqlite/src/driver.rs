use async_trait::async_trait;
use domain::{ConnectionProfile, DatabaseModel, Dialect, DriverKind, Function, LimitStyle};
use ports::{DatabaseDriver, DbError, DbSession};
use rusqlite::{Connection, OpenFlags};
use secrecy::SecretString;

use crate::session::SqliteSession;

pub(crate) const SQLITE_DIALECT: Dialect = Dialect {
    name: "sqlite",
    identifier_quote: '"',
    // SQLite compares identifiers case-insensitively, so mixed case needs no quoting.
    quote_mixed_case: false,
    limit_style: LimitStyle::Limit,
    databases: DatabaseModel::Single,
    keywords: &[
        "SELECT",
        "FROM",
        "WHERE",
        "GROUP BY",
        "HAVING",
        "ORDER BY",
        "LIMIT",
        "OFFSET",
        "JOIN",
        "INNER JOIN",
        "LEFT JOIN",
        "CROSS JOIN",
        "ON",
        "USING",
        "AS",
        "AND",
        "OR",
        "NOT",
        "IN",
        "EXISTS",
        "BETWEEN",
        "LIKE",
        "GLOB",
        "IS NULL",
        "IS NOT NULL",
        "DISTINCT",
        "UNION",
        "UNION ALL",
        "INTERSECT",
        "EXCEPT",
        "WITH",
        "RETURNING",
        "CASE",
        "WHEN",
        "THEN",
        "ELSE",
        "END",
        "INSERT INTO",
        "VALUES",
        "UPDATE",
        "SET",
        "DELETE FROM",
        "CREATE TABLE",
        "ALTER TABLE",
        "DROP TABLE",
        "CREATE INDEX",
        "EXPLAIN",
        "PRAGMA",
        "NATURAL JOIN",
        "LEFT OUTER JOIN",
        "RIGHT JOIN",
        "FULL JOIN",
        "ASC",
        "DESC",
        "NULLS FIRST",
        "NULLS LAST",
        "OVER",
        "PARTITION BY",
        "WINDOW",
        "FILTER",
        "ON CONFLICT",
        "DO NOTHING",
        "DO UPDATE SET",
        "INSERT OR REPLACE INTO",
        "INSERT OR IGNORE INTO",
        "REPLACE INTO",
        "WITH RECURSIVE",
        "CREATE VIEW",
        "DROP VIEW",
        "DROP INDEX",
        "BEGIN",
        "COMMIT",
        "ROLLBACK",
        "SAVEPOINT",
        "VACUUM",
        "ANALYZE",
        "ATTACH DATABASE",
        "DETACH DATABASE",
        "PRIMARY KEY",
        "FOREIGN KEY",
        "REFERENCES",
        "DEFAULT",
        "NOT NULL",
        "UNIQUE",
        "CHECK",
        "CONSTRAINT",
        "ADD COLUMN",
        "DROP COLUMN",
        "RENAME TO",
        "TRUE",
        "FALSE",
        "NULL",
        "NOT IN",
        "NOT EXISTS",
        "EXPLAIN QUERY PLAN",
    ],
    functions: &[
        Function::new("COUNT", &["expression"], "bigint"),
        Function::new("SUM", &["expression"], "numeric"),
        Function::new("AVG", &["expression"], "numeric"),
        Function::new("MIN", &["expression"], "same as argument"),
        Function::new("MAX", &["expression"], "same as argument"),
        Function::new("TOTAL", &["expression"], "real"),
        Function::new("COALESCE", &["value", "value..."], "same as arguments"),
        Function::new("IFNULL", &["value", "fallback"], "same as arguments"),
        Function::new("NULLIF", &["value", "other"], "same as value"),
        Function::new("LENGTH", &["value"], "integer"),
        Function::new("LOWER", &["string"], "text"),
        Function::new("UPPER", &["string"], "text"),
        Function::new("SUBSTR", &["string", "start", "[length]"], "text"),
        Function::new("TRIM", &["string", "[characters]"], "text"),
        Function::new("REPLACE", &["string", "from", "to"], "text"),
        Function::new("ROUND", &["number", "[digits]"], "real"),
        Function::new("ABS", &["number"], "same as number"),
        Function::new("DATE", &["time_value", "modifier..."], "text"),
        Function::new("TIME", &["time_value", "modifier..."], "text"),
        Function::new("DATETIME", &["time_value", "modifier..."], "text"),
        Function::new("STRFTIME", &["format", "time_value", "modifier..."], "text"),
        Function::new("GROUP_CONCAT", &["value", "[separator]"], "text"),
        Function::new("JSON_EXTRACT", &["document", "path..."], "value"),
        Function::new("RANDOM", &[], "integer"),
        Function::new("CAST", &["value AS type"], "type"),
        Function::new("ROW_NUMBER", &[], "integer"),
        Function::new("RANK", &[], "integer"),
        Function::new("DENSE_RANK", &[], "integer"),
        Function::new("LAG", &["value", "[offset]", "[default]"], "same as value"),
        Function::new("LEAD", &["value", "[offset]", "[default]"], "same as value"),
        Function::new("FIRST_VALUE", &["value"], "same as value"),
        Function::new("LAST_VALUE", &["value"], "same as value"),
        Function::new("IIF", &["condition", "then", "else"], "same as branches"),
        Function::new("INSTR", &["string", "substring"], "integer"),
        Function::new("PRINTF", &["format", "value..."], "text"),
        Function::new("FORMAT", &["format", "value..."], "text"),
        Function::new("JULIANDAY", &["time_value", "modifier..."], "real"),
        Function::new("UNIXEPOCH", &["time_value", "modifier..."], "integer"),
        Function::new("TYPEOF", &["value"], "text"),
        Function::new("HEX", &["blob"], "text"),
        Function::new("QUOTE", &["value"], "text"),
        Function::new("LTRIM", &["string", "[characters]"], "text"),
        Function::new("RTRIM", &["string", "[characters]"], "text"),
        Function::new("JSON", &["document"], "text"),
        Function::new("JSON_OBJECT", &["key", "value", "..."], "text"),
        Function::new("JSON_GROUP_ARRAY", &["value"], "text"),
        Function::new("LAST_INSERT_ROWID", &[], "integer"),
        Function::new("CHANGES", &[], "integer"),
    ],
};

#[derive(Debug, Default, Clone, Copy)]
pub struct SqliteDriver;

impl SqliteDriver {
    pub fn new() -> Self {
        Self
    }
}

fn option_is(profile: &ConnectionProfile, key: &str, value: &str) -> bool {
    profile
        .options
        .get(key)
        .is_some_and(|v| v.eq_ignore_ascii_case(value))
}

#[async_trait]
impl DatabaseDriver for SqliteDriver {
    fn kind(&self) -> DriverKind {
        DriverKind::new("sqlite")
    }

    fn dialect(&self) -> Dialect {
        SQLITE_DIALECT
    }

    async fn connect(
        &self,
        profile: &ConnectionProfile,
        _secret: Option<SecretString>,
    ) -> Result<Box<dyn DbSession>, DbError> {
        let Some(path) = profile.database.clone().filter(|p| !p.trim().is_empty()) else {
            return Err(DbError::Connection(
                "No database file: enter the path of the SQLite file in the Database field".into(),
            ));
        };
        let mut flags = OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_URI;
        flags |= if option_is(profile, "mode", "ro") {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        };
        if option_is(profile, "create", "true") {
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        }
        // Opening touches the disk, so keep it off the async threads.
        let opened = tokio::task::spawn_blocking(move || {
            let conn = Connection::open_with_flags(&path, flags)
                .map_err(|e| DbError::Connection(format!("{path}: {e}")))?;
            // Opening is lazy: read the schema header so a file that is not a database fails now.
            conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
                r.get::<_, i64>(0)
            })
            .map_err(|e| DbError::Connection(format!("{path}: {e}")))?;
            Ok::<_, DbError>(conn)
        })
        .await
        .map_err(|e| DbError::Connection(e.to_string()))??;
        Ok(Box::new(SqliteSession::new(opened)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_and_dialect() {
        let d = SqliteDriver::new();
        assert_eq!(d.kind().as_str(), "sqlite");
        assert_eq!(d.dialect().name, "sqlite");
        assert!(!d.dialect().quote_mixed_case);
    }
}
