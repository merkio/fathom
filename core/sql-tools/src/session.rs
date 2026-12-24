//! What running a statement can leave behind in its database session.
//!
//! An export normally runs the tab's query again in a session of its own. That only gives the
//! same data when the tab's session has nothing a new one lacks: settings (`SET`,
//! `search_path`, the current role or database), temporary tables, variables, or an open
//! transaction. This decides it from the text alone, **conservatively**: only what is certainly
//! a plain read is said to leave nothing behind, and only a plain data or schema change is said
//! to leave the session's settings alone. Anything unknown, including a call of a function that
//! is not a well-known built-in one (it may call `set_config`, or set a row-security tenant), is
//! assumed to change the session.

use domain::Dialect;

use crate::lexer::{TokenKind, tokenize};

/// Ordered: a later variant leaves more behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SessionEffect {
    /// A plain read: the session is as it was.
    Nothing,
    /// Changes data. The session may now hold uncommitted changes or remember the last insert,
    /// but its settings are unchanged.
    Writes,
    /// May change how later statements see the database.
    Settings,
}

/// Built-in functions that only compute a value from their arguments, the data or the clock.
const PURE_FUNCTIONS: &[&str] = &[
    "abs",
    "array_agg",
    "array_length",
    "avg",
    "cast",
    "ceil",
    "ceiling",
    "char_length",
    "coalesce",
    "concat",
    "concat_ws",
    "convert",
    "count",
    "curdate",
    "current_date",
    "current_timestamp",
    "date",
    "date_add",
    "date_format",
    "date_sub",
    "date_trunc",
    "datediff",
    "datetime",
    "day",
    "dense_rank",
    "extract",
    "first_value",
    "floor",
    "format",
    "generate_series",
    "greatest",
    "group_concat",
    "hex",
    "hour",
    "if",
    "ifnull",
    "iif",
    "json_agg",
    "json_build_object",
    "json_extract",
    "json_object",
    "jsonb_agg",
    "jsonb_build_object",
    "julianday",
    "lag",
    "last_value",
    "lead",
    "least",
    "left",
    "length",
    "lower",
    "lpad",
    "ltrim",
    "max",
    "md5",
    "min",
    "minute",
    "mod",
    "month",
    "now",
    "ntile",
    "nullif",
    "numbers",
    "position",
    "power",
    "printf",
    "quote",
    "rank",
    "repeat",
    "replace",
    "reverse",
    "right",
    "round",
    "row_number",
    "row_to_json",
    "rpad",
    "rtrim",
    "second",
    "split_part",
    "sqrt",
    "strftime",
    "string_agg",
    "strpos",
    "substr",
    "substring",
    "sum",
    "time",
    "timestampdiff",
    "to_char",
    "to_json",
    "todate",
    "todatetime",
    "toint32",
    "toint64",
    "tostring",
    "total",
    "trim",
    "typeof",
    "uniq",
    "unixepoch",
    "unnest",
    "upper",
    "year",
];

/// Words that may be followed by `(` without being a function call.
const NOT_CALLS: &[&str] = &[
    "all",
    "and",
    "any",
    "array",
    "as",
    "between",
    "by",
    "case",
    "char",
    "cube",
    "decimal",
    "distinct",
    "else",
    "except",
    "exists",
    "filter",
    "from",
    "grouping",
    "having",
    "in",
    "intersect",
    "interval",
    "is",
    "join",
    "lateral",
    "like",
    "limit",
    "not",
    "numeric",
    "on",
    "or",
    "over",
    "returning",
    "rollup",
    "row",
    "select",
    "sets",
    "some",
    "table",
    "then",
    "union",
    "using",
    "values",
    "varchar",
    "when",
    "where",
    "with",
];

/// Words that make a statement more than a plain read, wherever they stand.
const NOT_A_READ: &[&str] = &[
    "alter",
    "create",
    "delete",
    "drop",
    "insert",
    "into",
    "lock",
    "merge",
    "set",
    "temp",
    "temporary",
    "truncate",
    "update",
    "use",
];

fn one_of(word: &str, list: &[&str]) -> bool {
    list.iter().any(|w| word.eq_ignore_ascii_case(w))
}

/// The most any statement of the text may leave behind.
pub fn session_effect(sql: &str, dialect: &Dialect) -> SessionEffect {
    let tokens = tokenize(sql, dialect);
    let tokens: Vec<_> = tokens.iter().filter(|t| t.is_significant()).collect();
    tokens
        .split(|t| t.text(sql) == ";")
        .filter(|statement| !statement.is_empty())
        .map(|statement| {
            let words: Vec<(&str, TokenKind)> =
                statement.iter().map(|t| (t.text(sql), t.kind)).collect();
            effect_of(&words)
        })
        .max()
        .unwrap_or(SessionEffect::Nothing)
}

/// Whether anything in the statement could call unknown code or set a variable.
fn may_set_something(statement: &[(&str, TokenKind)]) -> bool {
    statement.iter().enumerate().any(|(i, (text, kind))| {
        let next = statement.get(i + 1).map(|(t, _)| *t);
        // MySQL's `@x := 1` and `SELECT .. INTO @x`; a lone `:` before `=` is no other SQL.
        if *text == "@" || (*text == ":" && next == Some("=")) {
            return true;
        }
        if next != Some("(") {
            return false;
        }
        let before = |n: usize| i.checked_sub(n).and_then(|j| statement.get(j)).map(|t| t.0);
        // `INSERT INTO name (columns)` is not a call, qualified or not.
        let target = before(1).is_some_and(|w| w.eq_ignore_ascii_case("into"))
            || (before(1) == Some(".")
                && before(3).is_some_and(|w| w.eq_ignore_ascii_case("into")));
        match kind {
            TokenKind::Word if target || one_of(text, NOT_CALLS) => false,
            TokenKind::Word => {
                // `schema.count()` may be anybody's function.
                !one_of(text, PURE_FUNCTIONS) || before(1) == Some(".")
            }
            TokenKind::QuotedIdent => !target,
            _ => false,
        }
    })
}

fn effect_of(statement: &[(&str, TokenKind)]) -> SessionEffect {
    let first = statement
        .iter()
        .map(|(t, _)| *t)
        .find(|t| *t != "(")
        .unwrap_or_default();
    if may_set_something(statement) {
        return SessionEffect::Settings;
    }
    let reads = one_of(
        first,
        &[
            "select", "with", "show", "explain", "describe", "desc", "values", "table",
        ],
    );
    let has = |list: &[&str]| {
        statement.iter().enumerate().any(|(i, (w, k))| {
            // `replace(..)` is a function; `REPLACE INTO` is caught by `into`.
            *k == TokenKind::Word
                && one_of(w, list)
                && statement.get(i + 1).map(|(t, _)| *t) != Some("(")
        })
    };
    if reads {
        if !has(NOT_A_READ) {
            return SessionEffect::Nothing;
        }
        // A data-modifying common table expression, or `EXPLAIN ANALYZE DELETE ..`.
        let only_data = !has(&[
            "alter",
            "create",
            "drop",
            "into",
            "lock",
            "temp",
            "temporary",
            "use",
        ]);
        return if only_data && has(&["delete", "insert", "update", "merge"]) {
            SessionEffect::Writes
        } else {
            SessionEffect::Settings
        };
    }
    let changes_data = one_of(first, &["insert", "update", "delete", "replace", "merge"]);
    if changes_data && !has(&["temp", "temporary"]) {
        SessionEffect::Writes
    } else {
        // `SET`, `RESET`, `USE`, `BEGIN`, `CREATE TEMPORARY`, `PRAGMA`, `ATTACH`, `CALL`, `DO`,
        // any other statement, and whatever is not recognised.
        SessionEffect::Settings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(dialect: &Dialect, expected: SessionEffect, statements: &[&str]) {
        for sql in statements {
            assert_eq!(session_effect(sql, dialect), expected, "{sql}");
        }
    }

    const MYSQL: Dialect = Dialect {
        name: "mysql",
        identifier_quote: '`',
        ..Dialect::ANSI
    };

    #[test]
    fn plain_reads_leave_nothing() {
        check(
            &Dialect::ANSI,
            SessionEffect::Nothing,
            &[
                "",
                "  -- nothing\n",
                "select 1",
                "SELECT * FROM t WHERE a IN (1, 2) AND EXISTS (SELECT 1 FROM u);",
                "select count(*), coalesce(sum(n), 0) from t group by a having count(*) > 1",
                "with x as (select 1) select * from x",
                "(select 1) union all (select 2)",
                "select 'SET search_path = x; delete'",
                "select \"set\", \"delete\" from t",
                "select replace(name, 'a', 'b') from t",
                "select cast(a as varchar(10)), a::numeric(10, 2) from t",
                "show search_path",
                "explain select * from t",
                "values (1), (2)",
                "select 1; select 2",
            ],
        );
        check(
            &MYSQL,
            SessionEffect::Nothing,
            &["select `update` from `t`"],
        );
    }

    #[test]
    fn data_changes_leave_the_settings_alone() {
        check(
            &Dialect::ANSI,
            SessionEffect::Writes,
            &[
                "insert into t (a, b) values (1, 2)",
                "INSERT INTO public.t (a) SELECT a FROM u",
                "update t set a = 1 where b = 2",
                "delete from t returning *",
                "with d as (delete from t returning *) select * from d",
                "explain analyze delete from t",
                "select 1; update t set a = 2",
            ],
        );
    }

    #[test]
    fn whatever_could_change_the_session_is_assumed_to() {
        check(
            &Dialect::ANSI,
            SessionEffect::Settings,
            &[
                "SET search_path = other",
                "set local work_mem = '1MB'",
                "SET ROLE reader",
                "set session authorization bob",
                "RESET ALL",
                "BEGIN",
                "START TRANSACTION",
                "COMMIT",
                "rollback to savepoint a",
                "SAVEPOINT a",
                "create temp table t (a int)",
                "CREATE TEMPORARY TABLE t AS SELECT 1",
                "create table t (a int)",
                "drop table t",
                "select * into temp scratch from t",
                "select set_config('search_path', 'x', false)",
                "select my_tenant(5)",
                "select public.count(1) from t",
                "select \"SetTenant\"(1)",
                "select nextval('s')",
                "select current_setting('app.tenant')",
                "call do_things()",
                "DO $$ BEGIN END $$",
                "insert into t (a) values (set_tenant(1))",
                "PRAGMA case_sensitive_like = 1",
                "ATTACH DATABASE 'x' AS x",
                "prepare p as select 1",
                "discard all",
                "lock table t",
                "select 1; set search_path = x",
                "something unheard of",
            ],
        );
        check(
            &MYSQL,
            SessionEffect::Settings,
            &[
                "USE other",
                "select 1; use other; select * from t",
                "SET @x = 1",
                "select @x := 1",
                "select 1 into @x",
                "SET autocommit = 0",
                "CREATE TEMPORARY TABLE `t` (a int)",
                "select get_lock('a', 1)",
                "insert into t values (@x := 2)",
            ],
        );
    }
}
