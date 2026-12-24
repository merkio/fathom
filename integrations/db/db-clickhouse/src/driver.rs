use async_trait::async_trait;
use clickhouse::Client;
use domain::{ConnectionProfile, DatabaseModel, Dialect, DriverKind, Function, LimitStyle};
use ports::{DatabaseDriver, DbError, DbSession};
use secrecy::{ExposeSecret, SecretString};

use crate::error::map_error;
use crate::session::ClickHouseSession;

pub(crate) const CLICKHOUSE_DIALECT: Dialect = Dialect {
    name: "clickhouse",
    identifier_quote: '`',
    // Identifiers are case-sensitive.
    quote_mixed_case: true,
    limit_style: LimitStyle::Limit,
    databases: DatabaseModel::Shared,
    keywords: &[
        "SELECT",
        "FROM",
        "WHERE",
        "PREWHERE",
        "GROUP BY",
        "HAVING",
        "ORDER BY",
        "LIMIT",
        "OFFSET",
        "LIMIT BY",
        "WITH",
        "WITH TOTALS",
        "FINAL",
        "SAMPLE",
        "ARRAY JOIN",
        "LEFT ARRAY JOIN",
        "JOIN",
        "INNER JOIN",
        "LEFT JOIN",
        "RIGHT JOIN",
        "FULL JOIN",
        "CROSS JOIN",
        "ASOF JOIN",
        "ANY JOIN",
        "GLOBAL IN",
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
        "ILIKE",
        "IS NULL",
        "IS NOT NULL",
        "DISTINCT",
        "UNION ALL",
        "UNION DISTINCT",
        "INTERSECT",
        "EXCEPT",
        "SETTINGS",
        "FORMAT",
        "CASE",
        "WHEN",
        "THEN",
        "ELSE",
        "END",
        "INSERT INTO",
        "VALUES",
        "ALTER TABLE",
        "UPDATE",
        "DELETE",
        "CREATE TABLE",
        "CREATE VIEW",
        "CREATE MATERIALIZED VIEW",
        "DROP TABLE",
        "TRUNCATE TABLE",
        "OPTIMIZE TABLE",
        "ENGINE",
        "PARTITION BY",
        "PRIMARY KEY",
        "TTL",
        "DESCRIBE",
        "EXPLAIN",
        "SHOW TABLES",
        "SHOW DATABASES",
        "ASC",
        "DESC",
        "NULLS FIRST",
        "NULLS LAST",
        "OVER",
        "WINDOW",
        "QUALIFY",
        "WITH RECURSIVE",
        "GLOBAL JOIN",
        "LEFT ANY JOIN",
        "LEFT SEMI JOIN",
        "LEFT ANTI JOIN",
        "GLOBAL NOT IN",
        "NOT IN",
        "NOT EXISTS",
        "INTERVAL",
        "TRUE",
        "FALSE",
        "NULL",
        "ON CLUSTER",
        "DROP VIEW",
        "ADD COLUMN",
        "DROP COLUMN",
        "MODIFY COLUMN",
        "RENAME TABLE",
        "SHOW CREATE TABLE",
        "USE",
        "SYSTEM",
        "KILL QUERY",
        "SAMPLE BY",
        "DEFAULT",
        "IF NOT EXISTS",
    ],
    functions: &[
        Function::new("count", &["[expression]"], "UInt64"),
        Function::new("sum", &["expression"], "numeric"),
        Function::new("avg", &["expression"], "Float64"),
        Function::new("min", &["expression"], "same as argument"),
        Function::new("max", &["expression"], "same as argument"),
        Function::new("uniq", &["value..."], "UInt64"),
        Function::new("uniqExact", &["value..."], "UInt64"),
        Function::new("uniqCombined", &["value..."], "UInt64"),
        Function::new("any", &["value"], "same as value"),
        Function::new("anyLast", &["value"], "same as value"),
        Function::new("argMin", &["arg", "val"], "type of arg"),
        Function::new("argMax", &["arg", "val"], "type of arg"),
        Function::new("groupArray", &["value"], "Array"),
        Function::new("groupUniqArray", &["value"], "Array"),
        Function::new("quantile", &["expression"], "Float64"),
        Function::new("quantiles", &["expression"], "Array(Float64)"),
        Function::new("median", &["expression"], "Float64"),
        Function::new("topK", &["value"], "Array"),
        Function::new("if", &["condition", "then", "else"], "same as branches"),
        Function::new(
            "multiIf",
            &["condition", "then", "...", "else"],
            "same as branches",
        ),
        Function::new("ifNull", &["value", "alternative"], "same as arguments"),
        Function::new("coalesce", &["value..."], "same as arguments"),
        Function::new("nullIf", &["value", "other"], "Nullable"),
        Function::new("toString", &["value"], "String"),
        Function::new("toInt32", &["value"], "Int32"),
        Function::new("toInt64", &["value"], "Int64"),
        Function::new("toUInt32", &["value"], "UInt32"),
        Function::new("toUInt64", &["value"], "UInt64"),
        Function::new("toFloat64", &["value"], "Float64"),
        Function::new("toDate", &["value", "[time_zone]"], "Date"),
        Function::new("toDateTime", &["value", "[time_zone]"], "DateTime"),
        Function::new(
            "toDateTime64",
            &["value", "scale", "[time_zone]"],
            "DateTime64",
        ),
        Function::new("toStartOfDay", &["datetime"], "DateTime"),
        Function::new("toStartOfHour", &["datetime"], "DateTime"),
        Function::new("toStartOfMonth", &["datetime"], "Date"),
        Function::new("toStartOfWeek", &["datetime", "[mode]"], "Date"),
        Function::new("toYYYYMM", &["datetime"], "UInt32"),
        Function::new("now", &["[time_zone]"], "DateTime"),
        Function::new("today", &[], "Date"),
        Function::new(
            "dateDiff",
            &["unit", "start", "end", "[time_zone]"],
            "Int64",
        ),
        Function::new("dateAdd", &["unit", "value", "date"], "Date or DateTime"),
        Function::new(
            "formatDateTime",
            &["datetime", "format", "[time_zone]"],
            "String",
        ),
        Function::new("length", &["value"], "UInt64"),
        Function::new("lower", &["string"], "String"),
        Function::new("upper", &["string"], "String"),
        Function::new("substring", &["string", "offset", "[length]"], "String"),
        Function::new("concat", &["value", "value..."], "String"),
        Function::new(
            "replaceAll",
            &["haystack", "pattern", "replacement"],
            "String",
        ),
        Function::new("splitByChar", &["separator", "string"], "Array(String)"),
        Function::new("position", &["haystack", "needle", "[start]"], "UInt64"),
        Function::new("match", &["haystack", "pattern"], "UInt8"),
        Function::new("arrayJoin", &["array"], "element"),
        Function::new("arrayMap", &["func", "array..."], "Array"),
        Function::new("arrayFilter", &["func", "array..."], "Array"),
        Function::new("has", &["array", "element"], "UInt8"),
        Function::new("empty", &["value"], "UInt8"),
        Function::new("notEmpty", &["value"], "UInt8"),
        Function::new("JSONExtractString", &["json", "key..."], "String"),
        Function::new("JSONExtractInt", &["json", "key..."], "Int64"),
        Function::new("JSONExtract", &["json", "key...", "type"], "type"),
        Function::new("round", &["number", "[digits]"], "numeric"),
        Function::new("floor", &["number", "[digits]"], "numeric"),
        Function::new("ceil", &["number", "[digits]"], "numeric"),
        Function::new("abs", &["number"], "numeric"),
        Function::new("cityHash64", &["value..."], "UInt64"),
        Function::new("generateUUIDv4", &[], "UUID"),
        Function::new("sleep", &["seconds"], "UInt8"),
        Function::new("countIf", &["condition"], "UInt64"),
        Function::new("sumIf", &["expression", "condition"], "numeric"),
        Function::new("avgIf", &["expression", "condition"], "Float64"),
        Function::new("minIf", &["expression", "condition"], "same as argument"),
        Function::new("maxIf", &["expression", "condition"], "same as argument"),
        Function::new("toStartOfMinute", &["datetime"], "DateTime"),
        Function::new("toStartOfYear", &["datetime"], "Date"),
        Function::new(
            "toStartOfInterval",
            &["datetime", "INTERVAL value unit", "[time_zone]"],
            "DateTime",
        ),
        Function::new("toYear", &["datetime"], "UInt16"),
        Function::new("toMonth", &["datetime"], "UInt8"),
        Function::new("toHour", &["datetime"], "UInt8"),
        Function::new("toUnixTimestamp", &["datetime", "[time_zone]"], "UInt32"),
        Function::new("toDecimal64", &["value", "scale"], "Decimal64"),
        Function::new("toUUID", &["string"], "UUID"),
        Function::new("toIPv4", &["string"], "IPv4"),
        Function::new("toLowCardinality", &["value"], "LowCardinality"),
        Function::new("assumeNotNull", &["value"], "non-Nullable"),
        Function::new("isNull", &["value"], "UInt8"),
        Function::new("isNotNull", &["value"], "UInt8"),
        Function::new("greatest", &["value", "value..."], "same as arguments"),
        Function::new("least", &["value", "value..."], "same as arguments"),
        Function::new("startsWith", &["string", "prefix"], "UInt8"),
        Function::new("endsWith", &["string", "suffix"], "UInt8"),
        Function::new("like", &["haystack", "pattern"], "UInt8"),
        Function::new("splitByString", &["separator", "string"], "Array(String)"),
        Function::new("arraySort", &["[func]", "array"], "Array"),
        Function::new("arrayStringConcat", &["array", "[separator]"], "String"),
        Function::new("arraySum", &["[func]", "array"], "numeric"),
        Function::new("mapKeys", &["map"], "Array"),
        Function::new(
            "dictGet",
            &["dictionary", "attribute", "key"],
            "attribute type",
        ),
        Function::new("row_number", &[], "UInt64"),
        Function::new("rank", &[], "UInt64"),
        Function::new("dense_rank", &[], "UInt64"),
        Function::new(
            "lagInFrame",
            &["value", "[offset]", "[default]"],
            "same as value",
        ),
        Function::new(
            "leadInFrame",
            &["value", "[offset]", "[default]"],
            "same as value",
        ),
    ],
};

#[derive(Debug, Default, Clone, Copy)]
pub struct ClickHouseDriver;

impl ClickHouseDriver {
    pub fn new() -> Self {
        Self
    }
}

/// HTTPS when the profile asks for TLS: `secure=true`, or a `sslmode` that requires it.
fn use_tls(profile: &ConnectionProfile) -> Result<bool, DbError> {
    let secure = profile
        .options
        .get("secure")
        .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "true" | "1" | "yes"));
    let by_mode = match profile.options.get("sslmode").map(String::as_str) {
        None | Some("disable" | "prefer" | "allow") => false,
        Some("require" | "verify-ca" | "verify-full" | "verify-identity") => true,
        Some(other) => return Err(DbError::Unsupported(format!("sslmode `{other}`"))),
    };
    Ok(secure || by_mode)
}

fn url(profile: &ConnectionProfile, tls: bool) -> String {
    let port = profile.port.unwrap_or(if tls { 8443 } else { 8123 });
    let host = profile.host.trim();
    // An IPv6 literal needs brackets in a URL.
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    format!("{}://{host}:{port}", if tls { "https" } else { "http" })
}

pub(crate) fn client(
    profile: &ConnectionProfile,
    secret: Option<SecretString>,
) -> Result<Client, DbError> {
    let tls = use_tls(profile)?;
    let mut client = Client::default()
        .with_url(url(profile, tls))
        .with_user(if profile.username.trim().is_empty() {
            "default"
        } else {
            profile.username.trim()
        })
        .with_product_info("Fathom", env!("CARGO_PKG_VERSION"));
    if let Some(db) = profile
        .database
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
    {
        client = client.with_database(db);
    }
    if let Some(secret) = secret {
        client = client.with_password(secret.expose_secret());
    }
    Ok(client)
}

#[async_trait]
impl DatabaseDriver for ClickHouseDriver {
    fn kind(&self) -> DriverKind {
        DriverKind::new("clickhouse")
    }

    fn dialect(&self) -> Dialect {
        CLICKHOUSE_DIALECT
    }

    async fn connect(
        &self,
        profile: &ConnectionProfile,
        secret: Option<SecretString>,
    ) -> Result<Box<dyn DbSession>, DbError> {
        let client = client(profile, secret)?;
        // The HTTP client connects lazily: ask the server something so a wrong address, user or
        // password fails here and not on the first query.
        let mut cursor = client
            .query("SELECT 1")
            .fetch_bytes("TabSeparated")
            .map_err(map_error)?;
        cursor.collect().await.map_err(map_error)?;
        Ok(Box::new(ClickHouseSession::new(client)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(options: &[(&str, &str)]) -> ConnectionProfile {
        let mut p = ConnectionProfile::new("t", DriverKind::new("clickhouse"), "ch.internal");
        for (k, v) in options {
            p.options.insert((*k).into(), (*v).into());
        }
        p
    }

    #[test]
    fn identity_and_dialect() {
        let d = ClickHouseDriver::new();
        assert_eq!(d.kind().as_str(), "clickhouse");
        assert_eq!(d.dialect().name, "clickhouse");
        assert!(d.dialect().quote_mixed_case);
        assert_eq!(d.dialect().quote_identifier("Weird name"), "`Weird name`");
    }

    #[test]
    fn plain_http_is_the_default_on_port_8123() {
        let p = profile(&[]);
        assert_eq!(use_tls(&p), Ok(false));
        assert_eq!(url(&p, false), "http://ch.internal:8123");
    }

    #[test]
    fn tls_options_switch_to_https_on_8443() {
        for options in [
            vec![("secure", "true")],
            vec![("secure", "TRUE")],
            vec![("sslmode", "require")],
            vec![("sslmode", "verify-full")],
        ] {
            let p = profile(&options);
            assert_eq!(use_tls(&p), Ok(true), "{options:?}");
            assert_eq!(url(&p, true), "https://ch.internal:8443");
        }
        assert_eq!(use_tls(&profile(&[("sslmode", "disable")])), Ok(false));
    }

    #[test]
    fn unknown_sslmode_is_rejected_and_explicit_ports_win() {
        assert!(matches!(
            use_tls(&profile(&[("sslmode", "bogus")])),
            Err(DbError::Unsupported(_))
        ));
        let mut p = profile(&[]);
        p.port = Some(9000);
        assert_eq!(url(&p, false), "http://ch.internal:9000");
    }

    #[test]
    fn ipv6_literals_get_brackets() {
        let mut p = profile(&[]);
        p.host = "::1".into();
        assert_eq!(url(&p, false), "http://[::1]:8123");
        p.host = "[::1]".into();
        assert_eq!(url(&p, false), "http://[::1]:8123");
    }
}
