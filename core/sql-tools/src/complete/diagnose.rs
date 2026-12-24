//! Names in a statement that do not exist, or could mean several things.
//!
//! Conservative by design: a wrong mark is worse than a missing one. Nothing is reported while
//! the schema loads, for statements other than queries and row changes, or wherever what a name
//! could refer to is not fully known.

use std::collections::HashSet;

use super::parse::{
    BlockKind, Clause, ItemName, Parsed, Source, SourceKind, Tk, is_reserved, parse,
};
use super::resolve::{Resolver, Visible, names_source};
use super::{CompletionRequest, Diagnostic, DiagnosticKind, Engine, clamp};
use crate::lexer::{TokenKind, tokenize_editor};

const MAX_DIAGNOSTICS: usize = 50;
const MAX_CLOSE: usize = 3;

/// Schemas and relations of the server itself, which introspection leaves out.
const SYSTEM_SCHEMAS: &[&str] = &[
    "information_schema",
    "pg_catalog",
    "pg_toast",
    "mysql",
    "performance_schema",
    "sys",
    "system",
    "temp",
    "pg_temp",
];

/// Unquoted words that have a meaning of their own somewhere, so they are never reported.
const SOFT_WORDS: &str = "
    against array asc at binary boolean both bytea char cube current current_catalog current_date
    current_role current_schema current_time current_timestamp current_user data date datetime
    day day_hour day_microsecond day_minute day_second dayofweek dayofyear decade default desc
    distinctrow div dow doy duration epoch escape exclude excluding expansion false filter final
    first float following for force format from global glob grouping groups high_priority hour
    hour_microsecond hour_minute hour_second ignore including int integer interval isodow
    isoyear json jsonb julian key language last lateral leading local localtime
    localtimestamp locked low_priority match materialized maxvalue microsecond
    microseconds millennium millisecond milliseconds minute minute_microsecond minute_second
    mode mod month natural new next no nowait null nulls numeric of old only ordinality others
    over overlaps partition placing preceding precision prior quarter query range real
    recursive regexp respect returning rlike rollup row rows sample second second_microsecond
    semi session_user sets settings share signed similar skip some sounds sql_calc_found_rows
    symmetric sysdate tablesample text ties time timestamp timestamptz timezone timezone_hour
    timezone_minute to totals trailing true unbounded unknown unsigned user using utc_date
    utc_time utc_timestamp uuid value values varchar varying week window with within without
    work xor year year_month zone anti asof any all exists nan infinity excluded conflict do
    nothing constraint duplicate quick delayed straight_join use index indexed offset fetch
    limit top percent cross join inner outer left right full separator nextval
";

pub(super) fn diagnose(engine: &Engine, request: &CompletionRequest) -> Vec<Diagnostic> {
    let Some(index) = engine.index.as_ref() else {
        return Vec::new();
    };
    let sql = request.sql.as_str();
    let dialect = &engine.dialect;
    let cursor = clamp(sql, request.cursor);
    let tokens = tokenize_editor(sql, dialect);
    let significant: Vec<Tk<'_>> = tokens
        .iter()
        .filter(|t| t.is_significant())
        .map(|t| Tk::new(sql, t))
        .collect();
    // An unfinished string, name or comment makes everything after it unreadable.
    let unterminated = tokens.last().is_some_and(|t| {
        !t.terminated && matches!(t.kind, TokenKind::String | TokenKind::QuotedIdent)
    }) || tokens.last().is_some_and(|t| {
        t.kind == TokenKind::Comment && !t.terminated && t.text(sql).starts_with("/*")
    });
    if unterminated {
        return Vec::new();
    }

    let statements: Vec<&[Tk<'_>]> = significant.split(|t| t.text == ";").collect();
    // The statement at the cursor: the last one that starts before it.
    let current = statements
        .iter()
        .rposition(|s| s.first().is_some_and(|t| t.range.start <= cursor));
    let Some(current) = current.or_else(|| statements.iter().position(|s| !s.is_empty())) else {
        return Vec::new();
    };
    let mut created: HashSet<String> = request
        .options
        .known_tables
        .iter()
        .map(|t| t.to_lowercase())
        .collect();
    let mut altered = HashSet::new();
    for statement in &statements[..current] {
        if !earlier(statement, dialect, &mut created, &mut altered) {
            return Vec::new();
        }
    }

    let statement = statements[current];
    let balance = statement.iter().try_fold(0i32, |depth, t| match t.text {
        "(" => Some(depth + 1),
        ")" => (depth > 0).then(|| depth - 1),
        _ => Some(depth),
    });
    if balance != Some(0) {
        return Vec::new();
    }
    let clickhouse = dialect.name.starts_with("clickhouse");
    let lambdas = clickhouse
        && statement
            .windows(2)
            .any(|w| w[0].text == "-" && w[1].text == ">");
    let odd = statement
        .iter()
        .any(|t| matches!(t.text, "[" | "{" | "`" | "\\"));
    let copied = statement
        .iter()
        .map(|t| Tk {
            kind: t.kind,
            range: t.range.clone(),
            text: t.text,
            up: t.up.clone(),
        })
        .collect();
    let parsed = parse(copied, dialect);
    if !matches!(
        parsed.blocks[parsed.root()].kind,
        BlockKind::Select | BlockKind::Insert | BlockKind::Update | BlockKind::Delete
    ) {
        return Vec::new();
    }
    let resolver = Resolver::new(&parsed, Some(index), request.options.database.as_deref());
    let mut check = Check {
        engine,
        parsed: &parsed,
        resolver,
        created,
        altered,
        cursor,
        out: Vec::new(),
    };
    check.tables();
    if !lambdas && !odd {
        check.columns();
    }
    let mut out = check.out;
    out.sort_by_key(|d| d.range.start);
    out.dedup_by(|a, b| a.range == b.range);
    out.truncate(MAX_DIAGNOSTICS);
    out
}

/// Notes what an earlier statement of the script creates or changes. False when it changes what
/// names mean altogether.
fn earlier(
    statement: &[Tk<'_>],
    dialect: &domain::Dialect,
    created: &mut HashSet<String>,
    altered: &mut HashSet<String>,
) -> bool {
    let Some(first) = statement.first() else {
        return true;
    };
    let has = |word: &str| statement.iter().any(|t| t.up == word);
    // The last part of the name starting at `i`.
    let name_at = |mut i: usize| {
        while statement
            .get(i)
            .is_some_and(|t| matches!(t.up.as_str(), "IF" | "NOT" | "EXISTS" | "ONLY" | "TABLE"))
        {
            i += 1;
        }
        while statement.get(i + 1).is_some_and(|t| t.text == ".") {
            i += 2;
        }
        statement.get(i).map(|t| t.name(dialect).to_lowercase())
    };
    match first.up.as_str() {
        "USE" | "ATTACH" | "DETACH" => return false,
        "SET" if has("SEARCH_PATH") || has("SCHEMA") => return false,
        "SELECT" if statement.iter().any(|t| t.text.contains("search_path")) => return false,
        "ALTER" => {
            altered.extend(name_at(1));
        }
        _ => {}
    }
    for (i, t) in statement.iter().enumerate() {
        let creates = match t.up.as_str() {
            "TABLE" | "VIEW" => first.up == "CREATE",
            // `SELECT ... INTO new_table`, and `RENAME TO new_name`.
            "INTO" => matches!(first.up.as_str(), "SELECT" | "WITH"),
            "TO" => has("RENAME"),
            _ => false,
        };
        if creates {
            let mut at = i + 1;
            while statement
                .get(at)
                .is_some_and(|t| matches!(t.up.as_str(), "TEMP" | "TEMPORARY" | "UNLOGGED"))
            {
                at += 1;
            }
            created.extend(name_at(at));
        }
    }
    true
}

struct Check<'a, 'p> {
    engine: &'p Engine,
    parsed: &'p Parsed<'a>,
    resolver: Resolver<'a, 'p>,
    /// Tables the schema does not list but that exist, lowercased.
    created: HashSet<String>,
    altered: HashSet<String>,
    cursor: usize,
    out: Vec<Diagnostic>,
}

/// The names closest to `name`, best first.
fn close<'n>(name: &str, candidates: impl Iterator<Item = &'n str>) -> Vec<String> {
    let name = name.to_lowercase();
    let limit = (name.chars().count() / 3).clamp(1, 3);
    let mut found: Vec<(usize, &str)> = candidates
        .filter_map(|c| {
            let lower = c.to_lowercase();
            if lower == name {
                return Some((0, c));
            }
            if lower.len().abs_diff(name.len()) <= limit {
                let distance = distance(&name, &lower);
                if distance <= limit {
                    return Some((distance, c));
                }
            }
            (name.len() >= 3 && lower.starts_with(&name)).then_some((limit + 1, c))
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    found
        .into_iter()
        .take(MAX_CLOSE)
        .map(|f| f.1.to_owned())
        .collect()
}

/// Edit distance, where swapping two neighbours counts once.
fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().take(64).collect();
    let b: Vec<char> = b.chars().take(64).collect();
    let mut rows = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in rows[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let substitution = rows[i - 1][j - 1] + usize::from(a[i - 1] != b[j - 1]);
            let mut best = substitution.min(rows[i - 1][j] + 1).min(rows[i][j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = best;
        }
    }
    rows[a.len()][b.len()]
}

impl<'a, 'p> Check<'a, 'p> {
    fn report(&mut self, token: usize, kind: DiagnosticKind, message: String, close: Vec<String>) {
        let range = self.parsed.toks[token].range.clone();
        // Still being typed.
        if range.end == self.cursor || self.out.len() > MAX_DIAGNOSTICS * 2 {
            return;
        }
        self.out.push(Diagnostic {
            range,
            kind,
            message,
            suggestions: close,
        });
    }

    fn tables(&mut self) {
        let Some(index) = self.engine.index.as_ref() else {
            return;
        };
        let parsed = self.parsed;
        for (b, block) in parsed.blocks.iter().enumerate() {
            for source in &block.sources {
                let SourceKind::Table { schema, name } = &source.kind else {
                    continue;
                };
                let lower = name.to_lowercase();
                if schema.is_none() && self.resolver.cte(b, name).is_some()
                    || self.created.contains(&lower)
                    || lower == "dual"
                    || lower.starts_with("pg_")
                    || lower.starts_with("sqlite_")
                    || lower.ends_with("_seq")
                    // A common table expression seen before it is defined.
                    || parsed.ctes.iter().any(|c| c.name.eq_ignore_ascii_case(name))
                {
                    continue;
                }
                let (found, suggestions) = match schema {
                    Some(schema) => {
                        // Only a schema we know can be said not to hold the table.
                        if SYSTEM_SCHEMAS
                            .iter()
                            .any(|s| s.eq_ignore_ascii_case(schema))
                            || index.schema_named(schema).is_none()
                        {
                            continue;
                        }
                        let inside = index
                            .tables
                            .iter()
                            .filter(|t| t.schema.eq_ignore_ascii_case(schema));
                        let found = index
                            .named(name)
                            .iter()
                            .any(|&t| index.tables[t].schema.eq_ignore_ascii_case(schema));
                        (found, close(name, inside.map(|t| t.name.as_str())))
                    }
                    None => {
                        let found = index.reachable(name, &self.resolver.path);
                        let elsewhere: Vec<String> = index
                            .named(name)
                            .iter()
                            .map(|&t| {
                                format!("{}.{}", index.tables[t].schema, index.tables[t].name)
                            })
                            .take(MAX_CLOSE)
                            .collect();
                        let suggestions = if elsewhere.is_empty() {
                            close(name, index.tables.iter().map(|t| t.name.as_str()))
                        } else {
                            elsewhere
                        };
                        (found, suggestions)
                    }
                };
                if !found {
                    let token = source_name_token(parsed, source, name, self.engine);
                    if let Some(token) = token {
                        self.report(
                            token,
                            DiagnosticKind::UnknownTable,
                            format!("Unknown table `{name}`"),
                            suggestions,
                        );
                    }
                }
            }
        }
    }

    fn columns(&mut self) {
        let parsed = self.parsed;
        let dialect = &self.engine.dialect;
        let soft: HashSet<&str> = SOFT_WORDS.split_whitespace().collect();
        let clickhouse = dialect.name.starts_with("clickhouse");
        let sqlite = dialect.name.starts_with("sqlite");
        // ClickHouse lets any expression be named and used anywhere.
        let named: HashSet<String> = if clickhouse {
            (1..parsed.toks.len())
                .filter(|&i| parsed.up(i - 1) == "AS")
                .map(|i| parsed.toks[i].name(dialect).to_lowercase())
                .collect()
        } else {
            HashSet::new()
        };
        let mut i = 0;
        while i < parsed.toks.len() {
            let start = i;
            i += 1;
            if !parsed.toks[start].is_name() || parsed.declared[start] {
                continue;
            }
            // A whole `a.b.c` path.
            let mut chain = vec![start];
            while parsed.text(i) == "." && parsed.toks.get(i + 1).is_some_and(Tk::is_name) {
                chain.push(i + 1);
                i += 2;
            }
            // `a.*`, or a path that is unfinished.
            if parsed.text(i) == "." {
                i += 1;
                continue;
            }
            let previous = start.checked_sub(1).map_or("", |p| parsed.text(p));
            let previous_word = start.checked_sub(1).map_or("", |p| parsed.up(p));
            let operand = matches!(
                previous,
                "," | "("
                    | "="
                    | "<"
                    | ">"
                    | "+"
                    | "-"
                    | "*"
                    | "/"
                    | "%"
                    | "|"
                    | "&"
                    | "^"
                    | "!"
                    | "~"
            ) || matches!(
                previous_word,
                "SELECT"
                    | "DISTINCT"
                    | "ALL"
                    | "WHERE"
                    | "AND"
                    | "OR"
                    | "NOT"
                    | "ON"
                    | "BY"
                    | "HAVING"
                    | "WHEN"
                    | "THEN"
                    | "ELSE"
                    | "CASE"
                    | "SET"
                    | "RETURNING"
                    | "BETWEEN"
                    | "LIKE"
                    | "ILIKE"
                    | "IN"
                    | "PREWHERE"
            );
            // `a * b` multiplies, `SELECT * x` is not an operand.
            if !operand {
                continue;
            }
            let next = parsed.text(i);
            let next_kind = parsed.toks.get(i).map(|t| t.kind);
            // A call, a typed literal, a named argument, or a clause word such as `x FROM`.
            if next == "("
                || next_kind == Some(TokenKind::String)
                || (next == "=" && parsed.text(i + 1) == ">")
                || next == ":" && parsed.text(i + 1) == "="
                || parsed.up(i) == "FROM" && open_call(parsed, start)
            {
                continue;
            }
            // Parameters, variables and casts.
            if matches!(previous, "@" | "$" | ":" | "?" | "#") {
                continue;
            }
            let last = *chain.last().unwrap_or(&start);
            let block = parsed.owner[start];
            let at = parsed.toks[start].range.start;
            let clause = parsed.clause_at(block, at);
            if !matches!(
                clause,
                Clause::Select
                    | Clause::Where
                    | Clause::On
                    | Clause::GroupBy
                    | Clause::Having
                    | Clause::OrderBy
                    | Clause::Set
                    | Clause::Returning
                    | Clause::InsertColumns
                    | Clause::Using
                    | Clause::Join
            ) {
                continue;
            }
            // What follows a join list is read with its condition.
            if clause == Clause::Join {
                continue;
            }
            let quoted = parsed.toks[last].kind == TokenKind::QuotedIdent;
            // SQLite reads an unknown quoted name as a string.
            if sqlite && quoted {
                continue;
            }
            let names: Vec<String> = chain
                .iter()
                .map(|&t| parsed.toks[t].name(dialect))
                .collect();
            let column = names.last().cloned().unwrap_or_default();
            if !quoted && (is_reserved(&column) || soft.contains(column.to_lowercase().as_str())) {
                continue;
            }
            if chain.len() == 1 && named.contains(&column.to_lowercase()) {
                continue;
            }
            self.column(block, clause, &chain, &names);
        }
    }

    fn column(&mut self, block: usize, clause: Clause, chain: &[usize], names: &[String]) {
        let Some(index) = self.engine.index.as_ref() else {
            return;
        };
        let parsed = self.parsed;
        let dialect = &self.engine.dialect;
        let Some((column, qualifiers)) = names.split_last() else {
            return;
        };
        let token = *chain.last().unwrap_or(&0);
        let lower = column.to_lowercase();
        if parsed.blocks[block].unsure {
            return;
        }
        let at = parsed.toks[chain[0]].range.start;
        // A join condition is checked against every table of the query: order errors are rare
        // and a wrong mark is worse.
        let scope = if clause == Clause::On {
            Clause::Where
        } else {
            clause
        };
        let mut visible = self.resolver.visible(block, at, scope);
        if matches!(clause, Clause::InsertColumns | Clause::Set) {
            let targets: Vec<Visible<'_>> = visible
                .iter()
                .copied()
                .filter(|v| v.level == 0 && v.source.target)
                .collect();
            // Only the left side of an assignment has to belong to the target.
            let assigned = parsed.text(token + 1) == "="
                && matches!(parsed.text(chain[0].wrapping_sub(1)), ",")
                || matches!(parsed.up(chain[0].wrapping_sub(1)), "SET")
                || clause == Clause::InsertColumns;
            if assigned && !targets.is_empty() {
                visible = targets;
            }
        }
        let system = system_column(dialect.name, &lower);

        if let Some((qualifier, schema)) = qualifiers.split_last() {
            if qualifiers.len() > 2 {
                return;
            }
            let schema = schema.last();
            let matching = |v: &&Visible<'_>| match schema {
                Some(schema) => matches!(&v.source.kind,
                    SourceKind::Table { name, schema: s }
                        if name.eq_ignore_ascii_case(qualifier)
                            && s.as_ref().is_none_or(|s| s.eq_ignore_ascii_case(schema))),
                None => names_source(v.source, qualifier),
            };
            let Some(found) = visible.iter().find(matching).copied() else {
                let harmless = schema.is_some()
                    || ["excluded", "new", "old", "inserted", "deleted", "values"]
                        .iter()
                        .any(|p| p.eq_ignore_ascii_case(qualifier))
                    || index.schema_named(qualifier).is_some()
                    // A field of a composite or nested column.
                    || visible.iter().any(|v| {
                        let set = self.resolver.source_columns(v.block, v.source, 0);
                        !set.complete || set.find(qualifier).is_some()
                    });
                // The delete list of `DELETE t FROM ...` and the like.
                if !harmless && !visible.is_empty() {
                    let known = visible.iter().filter_map(|v| v.source.qualifier());
                    let suggestions = close_or_all(qualifier, known);
                    self.report(
                        chain[chain.len() - 2],
                        DiagnosticKind::UnknownAlias,
                        format!("Unknown table or alias `{qualifier}`"),
                        suggestions,
                    );
                }
                return;
            };
            let set = self.resolver.source_columns(found.block, found.source, 0);
            if set.complete
                && set.find(column).is_none()
                && !system
                && !self.is_altered(found.source)
            {
                let suggestions = close(column, set.cols.iter().map(|c| c.name.as_str()));
                self.report(
                    token,
                    DiagnosticKind::UnknownColumn,
                    format!("Unknown column `{column}` in `{qualifier}`"),
                    suggestions,
                );
            }
            return;
        }

        // A select-list name may be meant.
        let output_name = parsed.blocks[parsed.blocks[block].first_arm]
            .items
            .iter()
            .any(|item| match item {
                ItemName::Alias(a) => a.eq_ignore_ascii_case(column),
                ItemName::Column(parts) => {
                    clause == Clause::OrderBy
                        && parts.last().is_some_and(|p| p.eq_ignore_ascii_case(column))
                }
                _ => false,
            });
        let may_name_output = matches!(clause, Clause::GroupBy | Clause::OrderBy | Clause::Having)
            || dialect.name.starts_with("clickhouse")
            || dialect.name.starts_with("sqlite") && clause == Clause::Where;
        if output_name && may_name_output {
            return;
        }
        if parsed.blocks[block].first_arm != block && clause == Clause::OrderBy {
            return;
        }

        let mut level = 0;
        let mut complete = true;
        let mut any = false;
        let mut found = 0;
        let mut merged = false;
        for v in &visible {
            if v.level != level {
                if found > 0 {
                    break;
                }
                level = v.level;
            }
            any = true;
            let set = self.resolver.source_columns(v.block, v.source, 0);
            complete &= set.complete && !self.is_altered(v.source);
            if set.find(column).is_some() {
                found += 1;
            }
            merged |= v.source.natural
                || v.source
                    .using
                    .iter()
                    .any(|u| u.eq_ignore_ascii_case(column));
            // The whole row, by the table's name.
            if names_source(v.source, column) {
                return;
            }
        }
        if found > 1 && level_of(&visible, column, &self.resolver) == 0 {
            // ClickHouse takes the leftmost.
            let allowed = merged
                || dialect.name.starts_with("clickhouse")
                || clause == Clause::OrderBy && output_name;
            if !allowed {
                let suggestions = visible
                    .iter()
                    .filter(|v| v.level == 0)
                    .filter(|v| {
                        let set = self.resolver.source_columns(v.block, v.source, 0);
                        set.find(column).is_some()
                    })
                    .filter_map(|v| v.source.qualifier())
                    .map(|q| format!("{q}.{column}"))
                    .take(MAX_CLOSE)
                    .collect();
                self.report(
                    token,
                    DiagnosticKind::AmbiguousColumn,
                    format!("Column `{column}` is ambiguous"),
                    suggestions,
                );
            }
        } else if found == 0 && any && complete && !system {
            let sets: Vec<_> = visible
                .iter()
                .map(|v| self.resolver.source_columns(v.block, v.source, 0))
                .collect();
            let suggestions = close(
                column,
                sets.iter()
                    .flat_map(|s| s.cols.iter().map(|c| c.name.as_str())),
            );
            self.report(
                token,
                DiagnosticKind::UnknownColumn,
                format!("Unknown column `{column}`"),
                suggestions,
            );
        }
    }

    fn is_altered(&self, source: &Source) -> bool {
        matches!(&source.kind, SourceKind::Table { name, .. }
            if self.altered.contains(&name.to_lowercase())
                || self.created.contains(&name.to_lowercase()))
    }
}

/// The level of the innermost source that has the column.
fn level_of(visible: &[Visible<'_>], column: &str, resolver: &Resolver<'_, '_>) -> usize {
    visible
        .iter()
        .find(|v| {
            resolver
                .source_columns(v.block, v.source, 0)
                .find(column)
                .is_some()
        })
        .map_or(0, |v| v.level)
}

fn close_or_all<'n>(name: &str, known: impl Iterator<Item = &'n str>) -> Vec<String> {
    let known: Vec<&str> = known.collect();
    let near = close(name, known.iter().copied());
    if near.is_empty() {
        known
            .into_iter()
            .take(MAX_CLOSE)
            .map(str::to_owned)
            .collect()
    } else {
        near
    }
}

/// Whether the token is inside the parentheses of a call, as in `EXTRACT(x FROM y)`.
fn open_call(parsed: &Parsed<'_>, at: usize) -> bool {
    let mut depth = 0usize;
    for i in (0..at).rev() {
        match parsed.text(i) {
            ")" => depth += 1,
            // Not a subquery.
            "(" if depth == 0 => return !matches!(parsed.up(i + 1), "SELECT" | "WITH"),
            "(" => depth -= 1,
            _ => {}
        }
    }
    false
}

/// Columns every row has without being listed.
fn system_column(dialect: &str, name: &str) -> bool {
    if dialect.starts_with("postgres") {
        matches!(
            name,
            "ctid" | "xmin" | "xmax" | "cmin" | "cmax" | "tableoid" | "oid"
        )
    } else if dialect.starts_with("sqlite") {
        matches!(name, "rowid" | "_rowid_" | "oid" | "rank")
    } else if dialect.starts_with("clickhouse") {
        // Virtual columns.
        name.starts_with('_')
    } else {
        name == "_rowid"
    }
}

fn source_name_token(
    parsed: &Parsed<'_>,
    source: &Source,
    name: &str,
    engine: &Engine,
) -> Option<usize> {
    (0..parsed.toks.len()).find(|&i| {
        let t = &parsed.toks[i];
        t.range.start >= source.pos
            && t.is_name()
            && parsed.text(i + 1) != "."
            && t.name(&engine.dialect).eq_ignore_ascii_case(name)
    })
}
