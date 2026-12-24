//! What to offer at the cursor, and in which order.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use domain::{Dialect, TableKind};

use super::index::{IndexColumn, IndexTable, SchemaIndex};
use super::matching::{Pattern, Tier};
use super::parse::{Block, Clause, ItemName, Parsed, Source, SourceKind, Tk, is_reserved, parse};
use super::resolve::{Col, Resolver, Visible, names_source};
use super::signature::label;
use super::{CompletionRequest, Engine, Suggestion, SuggestionKind, SuggestionSource, clamp};
use crate::lexer::{KeywordSet, Token, TokenKind, tokenize_editor};

const MAX_RESULTS: usize = 100;
/// Tables that join only by a shared column name; more than this is noise.
const MAX_SAME_NAME: usize = 20;

/// Order among equally good matches.
mod rank {
    pub(super) const BEST: u8 = 0;
    pub(super) const HERE: u8 = 1;
    pub(super) const OUTER: u8 = 2;
    pub(super) const NAMES: u8 = 3;
    pub(super) const FUNCTION: u8 = 4;
    pub(super) const KEYWORD: u8 = 5;
    pub(super) const LAST: u8 = 6;
}

/// Words that need quoting as identifiers, beyond those that structure a statement.
const ALSO_RESERVED: &[&str] = &[
    "CHECK",
    "COLUMN",
    "CONSTRAINT",
    "DEFAULT",
    "DO",
    "FOREIGN",
    "GRANT",
    "KEY",
    "PRIMARY",
    "REFERENCES",
    "TO",
    "UNIQUE",
    "USER",
];

/// Words that start statements.
const STATEMENT_WORDS: &[&str] = &[
    "ADD",
    "ALTER",
    "ANALYZE",
    "ATTACH",
    "BEGIN",
    "CALL",
    "COMMIT",
    "COPY",
    "CREATE",
    "DESCRIBE",
    "DETACH",
    "DROP",
    "EXPLAIN",
    "GRANT",
    "KILL",
    "MODIFY",
    "OPTIMIZE",
    "PRAGMA",
    "RENAME",
    "REVOKE",
    "ROLLBACK",
    "SAVEPOINT",
    "SHOW",
    "START",
    "SYSTEM",
    "TRUNCATE",
    "USE",
    "VACUUM",
];

const POSTGRES_TYPES: &[&str] = &[
    "bigint",
    "boolean",
    "bytea",
    "char",
    "date",
    "double precision",
    "integer",
    "interval",
    "json",
    "jsonb",
    "numeric",
    "real",
    "smallint",
    "text",
    "time",
    "timestamp",
    "timestamptz",
    "uuid",
    "varchar",
];
const MYSQL_TYPES: &[&str] = &[
    "BINARY", "CHAR", "DATE", "DATETIME", "DECIMAL", "DOUBLE", "FLOAT", "JSON", "SIGNED", "TIME",
    "UNSIGNED", "YEAR",
];
const SQLITE_TYPES: &[&str] = &["BLOB", "INTEGER", "NUMERIC", "REAL", "TEXT"];
const CLICKHOUSE_TYPES: &[&str] = &[
    "Array",
    "Bool",
    "Date",
    "Date32",
    "DateTime",
    "DateTime64",
    "Decimal",
    "Float32",
    "Float64",
    "Int16",
    "Int32",
    "Int64",
    "Int8",
    "LowCardinality",
    "Nullable",
    "String",
    "UInt16",
    "UInt32",
    "UInt64",
    "UInt8",
    "UUID",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TableUse {
    From,
    Join,
    Insert,
    /// Update, delete, alter, truncate, index: a table that is changed.
    Change,
    DropView,
}

#[derive(Debug, PartialEq, Eq)]
enum Position {
    Nothing,
    Keyword {
        start: bool,
    },
    Table(TableUse),
    Expression(Clause),
    /// A column of the statement's target.
    ColumnList(Clause),
    Using,
    Type,
    WindowName,
    Call,
    Schemas,
}

struct Candidate {
    key: (Tier, u8, u8, Reverse<u32>, String),
    suggestion: Suggestion,
}

struct Ctx<'a, 'p> {
    engine: &'p Engine,
    request: &'p CompletionRequest,
    dialect: &'p Dialect,
    resolver: Resolver<'a, 'p>,
    pattern: Pattern,
    keywords: KeywordSet,
    /// What has been typed, as written.
    typed: &'p str,
    /// Byte range the suggestions replace.
    range: Range<usize>,
    cursor: usize,
    /// The cursor is inside a quoted identifier: (closing quote present).
    quoted: Option<bool>,
    block: usize,
    out: Vec<Candidate>,
}

pub(super) fn suggest(engine: &Engine, request: &CompletionRequest) -> Vec<Suggestion> {
    let sql = request.sql.as_str();
    let dialect = &engine.dialect;
    let cursor = clamp(sql, request.cursor);
    let tokens = tokenize_editor(sql, dialect);

    // The token being typed, if any.
    let mut token_start = cursor;
    let mut prefix_start = cursor;
    let mut quoted = None;
    for t in &tokens {
        let r = &t.range;
        if r.start >= cursor {
            break;
        }
        let touches = cursor <= r.end;
        let inside = cursor < r.end || (cursor == r.end && !t.terminated);
        match t.kind {
            TokenKind::Word if touches => {
                token_start = r.start;
                prefix_start = r.start;
            }
            TokenKind::Number if touches => return Vec::new(),
            TokenKind::String | TokenKind::Comment if inside => return Vec::new(),
            TokenKind::QuotedIdent if inside => {
                token_start = r.start;
                prefix_start = r.start + dialect.identifier_quote.len_utf8();
                quoted = Some(t.terminated);
            }
            _ => {}
        }
    }
    let typed = &sql[prefix_start..cursor];
    // Parameters and variables are not ours to complete.
    let lead = &sql[..token_start];
    if token_start < cursor
        && (lead.ends_with('@')
            || lead.ends_with('$')
            || (lead.ends_with(':') && !lead.ends_with("::")))
    {
        return Vec::new();
    }

    // The statement the cursor is in.
    let semicolon = |t: &&Token| t.kind == TokenKind::Punct && t.text(sql) == ";";
    let statement_start = tokens
        .iter()
        .filter(|t| t.range.end <= token_start)
        .filter(semicolon)
        .map(|t| t.range.end)
        .next_back()
        .unwrap_or(0);
    let statement_end = tokens
        .iter()
        .filter(|t| t.range.start >= cursor)
        .find(semicolon)
        .map_or(sql.len(), |t| t.range.start);
    let statement: Vec<Tk<'_>> = tokens
        .iter()
        .filter(|t| t.is_significant())
        .filter(|t| t.range.start >= statement_start && t.range.end <= statement_end)
        .map(|t| Tk::new(sql, t))
        .collect();
    let before = statement
        .iter()
        .take_while(|t| t.range.end <= token_start)
        .count();

    let parsed = parse(statement, dialect);
    let block = parsed.block_at(token_start);
    let clause = parsed.clause_at(block, token_start);
    let resolver = Resolver::new(
        &parsed,
        engine.index.as_ref(),
        request.options.database.as_deref(),
    );
    let mut ctx = Ctx {
        engine,
        request,
        dialect,
        resolver,
        pattern: Pattern::new(typed),
        keywords: KeywordSet::new(dialect),
        typed,
        range: prefix_start..cursor,
        cursor,
        quoted,
        block,
        out: Vec::new(),
    };

    let qualifier = qualifier_before(&parsed, before, dialect);
    let position = if qualifier.is_empty() {
        position(&parsed, before, clause)
    } else {
        Position::Nothing
    };
    // `*` right before the cursor, standing for columns.
    if typed.is_empty() && before > 0 && parsed.text(before - 1) == "*" {
        ctx.expand(&parsed, before - 1);
    }
    if !qualifier.is_empty() {
        let table_position = matches!(
            clause,
            Clause::From
                | Clause::Join
                | Clause::InsertTarget
                | Clause::UpdateTarget
                | Clause::DeleteTarget
                | Clause::AlterTarget
                | Clause::DropTarget
                | Clause::TruncateTarget
                | Clause::IndexTarget
        );
        ctx.qualified(&qualifier, clause, table_position);
        return ctx.finish();
    }
    match position {
        Position::Nothing => {}
        Position::Keyword { start } => ctx.keyword_position(&parsed, before, start),
        Position::Table(use_) => ctx.table_position(&parsed, use_),
        Position::Expression(clause) => ctx.expression(&parsed, before, clause),
        Position::ColumnList(clause) => ctx.column_list(&parsed, before, clause),
        Position::Using => ctx.using_columns(),
        Position::Type => ctx.types(),
        Position::WindowName => ctx.window_names(&parsed),
        Position::Call => ctx.functions(rank::HERE),
        Position::Schemas => ctx.schema_names(rank::HERE, ""),
    }
    ctx.finish()
}

/// The `a.` or `a.b.` right before the typed word, outermost first.
fn qualifier_before(parsed: &Parsed<'_>, before: usize, dialect: &Dialect) -> Vec<String> {
    let mut parts = Vec::new();
    let mut i = before;
    while i >= 2 && parsed.text(i - 1) == "." && parsed.toks[i - 2].is_name() {
        // `a . b` is one path only when the dot follows its name directly.
        parts.push(parsed.toks[i - 2].name(dialect));
        i -= 2;
    }
    parts.reverse();
    parts
}

/// The innermost parenthesis still open before the cursor.
fn open_paren(parsed: &Parsed<'_>, before: usize) -> Option<usize> {
    let mut depth = 0usize;
    for i in (0..before).rev() {
        match parsed.text(i) {
            ")" => depth += 1,
            "(" if depth == 0 => return Some(i),
            "(" => depth -= 1,
            _ => {}
        }
    }
    None
}

fn is_window_paren(parsed: &Parsed<'_>, open: usize) -> bool {
    open > 0
        && (parsed.up(open - 1) == "OVER"
            || (parsed.up(open - 1) == "AS" && (0..open).any(|i| parsed.up(i) == "WINDOW")))
}

fn position(parsed: &Parsed<'_>, before: usize, clause: Clause) -> Position {
    let Some(last) = before.checked_sub(1) else {
        return Position::Keyword { start: true };
    };
    let text = parsed.text(last);
    let up = parsed.up(last);
    let second = last.checked_sub(1).map_or("", |i| parsed.up(i));
    let open = open_paren(parsed, before);
    if text == ":" && last > 0 && parsed.text(last - 1) == ":" {
        return Position::Type;
    }
    if up == "AS" {
        let cast = open.is_some_and(|o| o > 0 && matches!(parsed.up(o - 1), "CAST" | "TRY_CAST"));
        return if cast {
            Position::Type
        } else {
            Position::Nothing
        };
    }
    if up == "OVER" {
        return Position::WindowName;
    }
    let listing = matches!(text, "(" | ",");
    let keyword = Position::Keyword { start: false };
    match clause {
        Clause::From | Clause::Join | Clause::UpdateTarget | Clause::DeleteTarget => {
            let use_ = match clause {
                Clause::Join => TableUse::Join,
                Clause::From => TableUse::From,
                _ => TableUse::Change,
            };
            // Arguments of a table function are expressions.
            let call = open.is_some_and(|o| o > 0 && parsed.toks[o - 1].is_name());
            if call && listing {
                Position::Expression(Clause::Select)
            } else if matches!(
                up,
                "FROM" | "JOIN" | "LATERAL" | "ONLY" | "UPDATE" | "USING"
            ) || listing
            {
                Position::Table(use_)
            } else {
                keyword
            }
        }
        Clause::InsertTarget => {
            if matches!(up, "INTO" | "TABLE") {
                Position::Table(TableUse::Insert)
            } else {
                keyword
            }
        }
        Clause::InsertColumns | Clause::IndexColumns => {
            if listing {
                Position::ColumnList(clause)
            } else {
                keyword
            }
        }
        Clause::InsertAfter => keyword,
        Clause::AlterTarget => {
            if matches!(up, "TABLE" | "EXISTS" | "ONLY") {
                Position::Table(TableUse::Change)
            } else {
                keyword
            }
        }
        Clause::AlterBody => match up {
            "COLUMN" | "MODIFY" | "AFTER" => Position::ColumnList(clause),
            "EXISTS" if second == "IF" => Position::ColumnList(clause),
            "REFERENCES" => Position::Table(TableUse::Change),
            // `ADD COLUMN name |`
            _ if second == "COLUMN" || second == "ADD" || second == "TYPE" => Position::Type,
            "TYPE" => Position::Type,
            _ if listing => Position::ColumnList(clause),
            _ => keyword,
        },
        Clause::DropTarget => {
            if matches!(up, "TABLE" | "VIEW" | "EXISTS") || text == "," {
                let view = (0..before).any(|i| parsed.up(i) == "VIEW");
                Position::Table(if view {
                    TableUse::DropView
                } else {
                    TableUse::Change
                })
            } else {
                keyword
            }
        }
        Clause::DropSchema => {
            if matches!(up, "DATABASE" | "SCHEMA" | "EXISTS") {
                Position::Schemas
            } else {
                keyword
            }
        }
        Clause::TruncateTarget => {
            if matches!(up, "TRUNCATE" | "TABLE" | "EXISTS") || text == "," {
                Position::Table(TableUse::Change)
            } else {
                keyword
            }
        }
        Clause::IndexTarget => {
            if matches!(up, "ON" | "ONLY") {
                Position::Table(TableUse::Change)
            } else {
                keyword
            }
        }
        Clause::CreateBody => {
            if up == "REFERENCES" {
                return Position::Table(TableUse::Change);
            }
            if open.is_some() && !listing && matches!(parsed.text(last.wrapping_sub(1)), "(" | ",")
            {
                return Position::Type;
            }
            if listing { Position::Nothing } else { keyword }
        }
        Clause::Call => {
            if matches!(up, "CALL" | "EXEC" | "EXECUTE") {
                Position::Call
            } else {
                Position::Expression(Clause::Select)
            }
        }
        Clause::Limit => keyword,
        Clause::Using => {
            if listing {
                Position::Using
            } else {
                keyword
            }
        }
        Clause::Conflict if listing => Position::ColumnList(clause),
        Clause::Set if matches!(up, "SET" | "UPDATE") || (text == "," && open.is_none()) => {
            Position::ColumnList(clause)
        }
        Clause::Values => {
            if listing {
                Position::Expression(clause)
            } else {
                keyword
            }
        }
        Clause::Start => keyword,
        _ => {
            if operand_expected(parsed, last) {
                Position::Expression(clause)
            } else {
                keyword
            }
        }
    }
}

/// Whether what follows token `last` is a column, value or call.
fn operand_expected(parsed: &Parsed<'_>, last: usize) -> bool {
    let text = parsed.text(last);
    match parsed.toks[last].kind {
        TokenKind::Word => matches!(
            parsed.up(last),
            "SELECT"
                | "DISTINCT"
                | "ALL"
                | "WHERE"
                | "ON"
                | "AND"
                | "OR"
                | "NOT"
                | "BY"
                | "HAVING"
                | "WHEN"
                | "THEN"
                | "ELSE"
                | "CASE"
                | "IN"
                | "LIKE"
                | "ILIKE"
                | "BETWEEN"
                | "IS"
                | "RETURNING"
                | "ANY"
                | "EXISTS"
                | "PREWHERE"
                | "QUALIFY"
                | "SET"
                | "USING"
        ),
        TokenKind::Punct => match text {
            ")" | "]" => false,
            // A wildcard is complete; a multiplication is not.
            "*" => !last.checked_sub(1).is_none_or(|i| {
                matches!(parsed.text(i), "," | "." | "(")
                    || matches!(parsed.up(i), "SELECT" | "DISTINCT" | "ALL")
            }),
            _ => true,
        },
        _ => false,
    }
}

fn column_doc(column: &IndexColumn) -> Option<String> {
    let mut parts = Vec::new();
    if column.primary {
        parts.push("primary key".to_owned());
    }
    if let Some(r) = &column.references {
        parts.push(format!("references {r}"));
    }
    if !column.nullable {
        parts.push("not null".to_owned());
    }
    if let Some(d) = &column.default {
        parts.push(format!("default {d}"));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// A short alias from the initials of the words of a name.
fn initials(name: &str) -> String {
    let mut out = String::new();
    let mut previous = '_';
    for c in name.chars() {
        let start = c.is_alphabetic()
            && (!previous.is_alphanumeric() || (c.is_uppercase() && previous.is_lowercase()));
        if start {
            out.extend(c.to_lowercase());
        }
        previous = c;
    }
    if out.is_empty() {
        out.push('t');
    }
    out
}

impl<'a, 'p> Ctx<'a, 'p> {
    fn index(&self) -> Option<&'p SchemaIndex> {
        self.resolver.index
    }

    fn needs_quotes(&self, name: &str) -> bool {
        let plain = name
            .chars()
            .next()
            .is_some_and(|c| c == '_' || c.is_alphabetic())
            && name
                .chars()
                .all(|c| c == '_' || c == '$' || c.is_alphanumeric());
        !plain
            || (self.dialect.quote_mixed_case && name.chars().any(char::is_uppercase))
            || is_reserved(name)
            || ALSO_RESERVED.iter().any(|w| w.eq_ignore_ascii_case(name))
    }

    /// Text to insert for an identifier, quoting it only when needed.
    fn identifier(&self, name: &str) -> String {
        if self.needs_quotes(name) {
            self.dialect.quote_identifier(name)
        } else {
            name.to_owned()
        }
    }

    /// Like [`Self::identifier`] for the word being typed, which may already be inside quotes.
    fn own_identifier(&self, name: &str) -> String {
        match self.quoted {
            Some(closing_present) => {
                let q = self.dialect.identifier_quote;
                let escaped = name.replace(q, &format!("{q}{q}"));
                if closing_present {
                    escaped
                } else {
                    format!("{escaped}{q}")
                }
            }
            None => self.identifier(name),
        }
    }

    fn recency(&self, name: &str) -> u32 {
        self.engine
            .recent
            .get(&name.to_lowercase())
            .copied()
            .unwrap_or(0)
    }

    /// Offers `text` if `name` matches what was typed. `at` is where the name is in the text.
    fn add(
        &mut self,
        name: &str,
        at: usize,
        text: String,
        kind: SuggestionKind,
        rank: (u8, u8),
    ) -> Option<&mut Suggestion> {
        let (tier, ranges) = self.pattern.matches(name)?;
        let mut s = Suggestion::new(self.range.clone(), text, kind, SuggestionSource::Local);
        s.exact = tier == Tier::Exact;
        s.matches = ranges
            .into_iter()
            .map(|r| r.start + at..r.end + at)
            .filter(|r| s.text.get(r.clone()).is_some())
            .collect();
        let boost = match kind {
            SuggestionKind::Keyword | SuggestionKind::Function => 0,
            _ => self.recency(name),
        };
        let lower = name.to_lowercase();
        self.out.push(Candidate {
            key: (tier, rank.0, rank.1, Reverse(boost), lower),
            suggestion: s,
        });
        self.out.last_mut().map(|c| &mut c.suggestion)
    }

    /// Text for a name that is all of what is inserted.
    fn add_name(
        &mut self,
        name: &str,
        kind: SuggestionKind,
        rank: (u8, u8),
    ) -> Option<&mut Suggestion> {
        let text = self.own_identifier(name);
        let at = usize::from(text.starts_with(self.dialect.identifier_quote));
        self.add(name, at, text, kind, rank)
    }

    fn lowercase_typed(&self) -> bool {
        self.typed.chars().next().is_some_and(char::is_lowercase)
    }

    /// A keyword or type name in the case the user types.
    fn cased(&self, word: &str) -> String {
        if self.lowercase_typed() {
            word.to_lowercase()
        } else {
            word.to_uppercase()
        }
    }

    fn keywords(&mut self, rank: u8) {
        if self.quoted.is_some() {
            return;
        }
        for word in self.dialect.keywords {
            let text = self.cased(word);
            self.add(word, 0, text, SuggestionKind::Keyword, (rank, 0));
        }
    }

    fn keyword(&mut self, word: &str, rank: u8) {
        let text = self.cased(word);
        self.add(word, 0, text, SuggestionKind::Keyword, (rank, 0));
    }

    fn functions(&mut self, rank: u8) {
        if self.quoted.is_some() {
            return;
        }
        for f in self.dialect.functions {
            // Names with their own capitals (ClickHouse) are case-sensitive: keep them.
            let fixed = f.name.chars().any(char::is_lowercase);
            let mut text = if fixed {
                f.name.to_owned()
            } else {
                self.cased(f.name)
            };
            text.push('(');
            if let Some(s) = self.add(f.name, 0, text, SuggestionKind::Function, (rank, 0)) {
                s.doc = Some(label(f).0);
            }
        }
    }

    fn schema_names(&mut self, rank: u8, suffix: &str) {
        let Some(index) = self.index() else {
            return;
        };
        for name in &index.schemas {
            let text = format!("{}{suffix}", self.own_identifier(name));
            let at = usize::from(text.starts_with(self.dialect.identifier_quote));
            self.add(name, at, text, SuggestionKind::Schema, (rank, 0));
        }
    }

    fn types(&mut self) {
        let name = self.dialect.name;
        let types = if name.starts_with("postgres") {
            POSTGRES_TYPES
        } else if name.starts_with("mysql") {
            MYSQL_TYPES
        } else if name.starts_with("clickhouse") {
            CLICKHOUSE_TYPES
        } else {
            SQLITE_TYPES
        };
        let fixed = name.starts_with("clickhouse");
        for t in types {
            let text = if fixed {
                (*t).to_owned()
            } else {
                self.cased(t)
            };
            self.add(t, 0, text, SuggestionKind::Type, (rank::HERE, 0));
        }
    }

    fn window_names(&mut self, parsed: &Parsed<'_>) {
        let start = (0..parsed.toks.len()).find(|&i| parsed.up(i) == "WINDOW");
        let Some(start) = start else {
            return;
        };
        for i in start + 1..parsed.toks.len() {
            if parsed.up(i + 1) == "AS" && parsed.toks[i].is_name() {
                let name = parsed.toks[i].name(self.dialect);
                self.add_name(&name, SuggestionKind::Name, (rank::HERE, 0));
            }
        }
    }

    // --- tables ---

    /// The text that refers to a schema table from here: qualified only when needed.
    fn table_text(&self, t: &IndexTable) -> String {
        let Some(index) = self.index() else {
            return self.own_identifier(&t.name);
        };
        let path = &self.resolver.path;
        let same = index.named(&t.name);
        let bare = if path.is_empty() {
            same.len() <= 1
        } else {
            path.iter()
                .find_map(|schema| {
                    same.iter()
                        .map(|&i| &index.tables[i])
                        .find(|other| other.schema.eq_ignore_ascii_case(schema))
                })
                .is_some_and(|first| first.schema == t.schema)
        };
        if bare {
            self.own_identifier(&t.name)
        } else {
            format!(
                "{}.{}",
                self.identifier(&t.schema),
                self.own_identifier(&t.name)
            )
        }
    }

    /// Names that an alias must not repeat.
    fn used_names(&self, parsed: &Parsed<'_>) -> HashSet<String> {
        let mut used: HashSet<String> = parsed
            .blocks
            .iter()
            .flat_map(|b| &b.sources)
            // The word being typed reads as a source; it is not one yet.
            .filter(|s| s.pos != self.range.start)
            .filter_map(|s| s.qualifier())
            .map(str::to_lowercase)
            .collect();
        used.extend(parsed.ctes.iter().map(|c| c.name.to_lowercase()));
        used
    }

    fn alias_for(&self, table: &str, used: &HashSet<String>) -> String {
        let base = initials(table);
        let free = |a: &str| !used.contains(a) && !is_reserved(a) && !self.keywords.contains(a);
        if free(&base) {
            return base;
        }
        (2..)
            .map(|n| format!("{base}{n}"))
            .find(|a| free(a))
            .unwrap_or(base)
    }

    /// Whether an alias may follow a table inserted at the cursor.
    fn wants_alias(&self, parsed: &Parsed<'_>) -> bool {
        if !self.request.options.table_aliases || self.quoted.is_some() {
            return false;
        }
        let after = parsed.toks.iter().find(|t| t.range.start >= self.cursor);
        // Not when one is there already, or the cursor is in the middle of a word.
        let word_follows = self
            .request
            .sql
            .get(self.cursor..)
            .and_then(|rest| rest.chars().next())
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
        !word_follows && after.is_none_or(|t| !t.is_name() && t.up != "AS" && t.text != ".")
    }

    fn table_position(&mut self, parsed: &Parsed<'_>, use_: TableUse) {
        let from = matches!(use_, TableUse::From | TableUse::Join);
        let alias = from && self.wants_alias(parsed);
        let used = self.used_names(parsed);
        // Common table expressions are selected from, never changed.
        if from {
            for &cte in &parsed.blocks[self.block].ctes {
                let name = parsed.ctes[cte].name.clone();
                let mut text = self.own_identifier(&name);
                if alias {
                    text = format!("{text} {}", self.alias_for(&name, &used));
                }
                let at = usize::from(text.starts_with(self.dialect.identifier_quote));
                self.add(&name, at, text, SuggestionKind::Cte, (rank::BEST, 0));
            }
        }
        let Some(index) = self.index() else {
            return;
        };
        let joined: Vec<usize> = self.joinable(parsed).iter().map(|(t, _)| *t).collect();
        let related: HashSet<usize> = joined
            .iter()
            .flat_map(|&t| {
                let table = &index.tables[t];
                table
                    .fks
                    .iter()
                    .map(|f| f.target)
                    .chain(table.referenced_by.iter().copied())
            })
            .collect();
        // Rank every table first and build text only for those that can be shown.
        let mut found: Vec<(Tier, u8, Reverse<u32>, &str, usize)> = index
            .tables
            .iter()
            .enumerate()
            .filter(|(_, t)| use_ != TableUse::DropView || t.kind == TableKind::View)
            .filter_map(|(at, t)| {
                let tier = self.pattern.tier(&t.name)?;
                let fk = u8::from(!(use_ == TableUse::Join && related.contains(&at)));
                let boost = self.engine.recent.get(&t.lower).copied().unwrap_or(0);
                Some((tier, fk, Reverse(boost), t.lower.as_str(), at))
            })
            .collect();
        if found.len() > MAX_RESULTS {
            found.select_nth_unstable(MAX_RESULTS);
            found.truncate(MAX_RESULTS);
        }
        found.sort_unstable();
        for (_, fk, _, _, at) in found {
            let t = &index.tables[at];
            let reference = self.table_text(t);
            let mut text = reference.clone();
            if alias {
                text = format!("{text} {}", self.alias_for(&t.name, &used));
            }
            let offset = reference.rfind(&t.name).unwrap_or(0);
            let kind = match t.kind {
                TableKind::Table => SuggestionKind::Table,
                TableKind::View => SuggestionKind::View,
            };
            if let Some(s) = self.add(&t.name, offset, text, kind, (rank::OUTER, fk)) {
                s.detail = Some(t.schema.clone());
            }
            if use_ == TableUse::Insert && !t.columns.is_empty() {
                let (skeleton, placeholders) = self.insert_skeleton(t, true);
                let text = format!("{reference} {skeleton}");
                let shift = reference.len() + 1;
                if let Some(s) = self.add(
                    &t.name,
                    offset,
                    text,
                    SuggestionKind::Snippet,
                    (rank::LAST, 0),
                ) {
                    s.label = Some(format!("{reference} (columns) VALUES (...)"));
                    s.placeholders = placeholders
                        .into_iter()
                        .map(|r| r.start + shift..r.end + shift)
                        .collect();
                    s.detail = Some(t.schema.clone());
                }
            }
        }
        if use_ == TableUse::Join {
            self.joins(parsed, alias, &used);
        }
        // Schema names help when the prefix is typed (`pub|` -> `public.`).
        if index.schemas.len() > 1 && !self.pattern.is_empty() {
            self.schema_names(rank::NAMES, ".");
        }
    }

    /// The schema tables joined so far in this query, with the name to refer to each by.
    fn joinable(&self, parsed: &Parsed<'_>) -> Vec<(usize, String)> {
        parsed.blocks[self.block]
            .sources
            .iter()
            .filter(|s| s.pos < self.range.start)
            .filter_map(|s| {
                let table = self.resolver.table(self.block, s)?;
                Some((table, self.identifier(s.qualifier()?)))
            })
            .collect()
    }

    /// `orders o ON o.customer_id = c.id`, ready to accept after `JOIN`.
    fn joins(&mut self, parsed: &Parsed<'_>, alias: bool, used: &HashSet<String>) {
        let Some(index) = self.index() else {
            return;
        };
        let others = self.joinable(parsed);
        // `ON` may be there already.
        if parsed
            .toks
            .iter()
            .find(|t| t.range.start >= self.cursor)
            .is_some_and(|t| t.up == "ON" || t.up == "USING" || t.is_name())
        {
            return;
        }
        let mut same_name = 0;
        for (other, other_name) in &others {
            let table = &index.tables[*other];
            let linked: HashSet<usize> = table
                .fks
                .iter()
                .map(|f| f.target)
                .chain(table.referenced_by.iter().copied())
                .collect();
            let mut shared: Vec<usize> = table
                .columns
                .iter()
                .filter(|c| c.lower != "id" && (c.key || c.lower.ends_with("_id")))
                .filter_map(|c| index.key_columns.get(&c.lower))
                .flatten()
                .copied()
                .filter(|t| t != other && !linked.contains(t))
                .collect();
            shared.sort_unstable();
            shared.dedup();
            let mut candidates: Vec<usize> = linked.into_iter().collect();
            candidates.sort_unstable();
            let by_key = candidates.len();
            candidates.append(&mut shared);
            for (n, joined) in candidates.into_iter().enumerate() {
                if n >= by_key && same_name >= MAX_SAME_NAME {
                    break;
                }
                let t = &index.tables[joined];
                if self.pattern.tier(&t.name).is_none() {
                    continue;
                }
                let reference = self.table_text(t);
                let (name, table_part) = if alias {
                    let a = self.alias_for(&t.name, used);
                    let part = format!("{reference} {a}");
                    (a, part)
                } else if others.iter().any(|(o, _)| *o == joined) {
                    // Joining a table to itself needs an alias.
                    continue;
                } else {
                    (self.identifier(&t.name), reference.clone())
                };
                let conditions = if n < by_key {
                    self.key_conditions(joined, &name, *other, other_name)
                } else {
                    same_name += 1;
                    self.same_name_conditions(&t.columns_named(), &name, *other, other_name)
                };
                let offset = reference.rfind(&t.name).unwrap_or(0);
                for condition in conditions {
                    let text = format!("{table_part} ON {condition}");
                    let (order, detail) = if n < by_key {
                        ((rank::HERE, 0), "foreign key")
                    } else {
                        ((rank::FUNCTION, 0), "same column name")
                    };
                    if let Some(s) = self.add(&t.name, offset, text, SuggestionKind::Join, order) {
                        s.detail = Some(detail.to_owned());
                    }
                }
            }
        }
    }

    /// Foreign-key conditions between a joined table and an earlier one, in both directions.
    fn key_conditions(&self, joined: usize, jq: &str, other: usize, oq: &str) -> Vec<String> {
        let Some(index) = self.index() else {
            return Vec::new();
        };
        let pairs = |lq: &str, left: &[String], rq: &str, right: &[String]| {
            left.iter()
                .zip(right)
                .map(|(l, r)| format!("{lq}.{} = {rq}.{}", self.identifier(l), self.identifier(r)))
                .collect::<Vec<_>>()
                .join(" AND ")
        };
        let mut out = Vec::new();
        for fk in &index.tables[joined].fks {
            if fk.target == other {
                out.push(pairs(jq, &fk.columns, oq, &fk.target_columns));
            }
        }
        for fk in &index.tables[other].fks {
            if fk.target == joined {
                out.push(pairs(oq, &fk.columns, jq, &fk.target_columns));
            }
        }
        out
    }

    /// Conditions on columns of the same name that are a key on one side.
    fn same_name_conditions(
        &self,
        joined: &[(&str, bool)],
        jq: &str,
        other: usize,
        oq: &str,
    ) -> Vec<String> {
        let Some(index) = self.index() else {
            return Vec::new();
        };
        index.tables[other]
            .columns
            .iter()
            .filter(|c| c.lower != "id")
            .filter(|c| {
                joined
                    .iter()
                    .any(|(name, key)| name.eq_ignore_ascii_case(&c.name) && (*key || c.key))
            })
            .map(|c| {
                let column = self.identifier(&c.name);
                format!("{oq}.{column} = {jq}.{column}")
            })
            .collect()
    }

    /// `(a, b) VALUES (a, b)` with the values as placeholders.
    fn insert_skeleton(&self, t: &IndexTable, open: bool) -> (String, Vec<Range<usize>>) {
        let names: Vec<String> = t.columns.iter().map(|c| self.identifier(&c.name)).collect();
        let mut text = if open { "(".to_owned() } else { String::new() };
        text.push_str(&names.join(", "));
        text.push_str(") VALUES (");
        let mut placeholders = Vec::new();
        for (i, c) in t.columns.iter().enumerate() {
            if i > 0 {
                text.push_str(", ");
            }
            placeholders.push(text.len()..text.len() + c.name.len());
            text.push_str(&c.name);
        }
        text.push(')');
        (text, placeholders)
    }

    // --- columns ---

    /// Columns of the sources in view, qualified where the bare name would be ambiguous.
    fn columns(&mut self, visible: &[Visible<'_>]) {
        let columns: Vec<_> = visible
            .iter()
            .map(|v| (*v, self.resolver.source_columns(v.block, v.source, 0)))
            .collect();
        let mut occurrences: HashMap<String, usize> = HashMap::new();
        if columns.len() > 1 {
            for (_, set) in &columns {
                for c in &set.cols {
                    *occurrences.entry(c.name.to_lowercase()).or_default() += 1;
                }
            }
        }
        for (v, set) in &columns {
            for col in &set.cols {
                if self.pattern.tier(&col.name).is_none() {
                    continue;
                }
                let ambiguous = occurrences
                    .get(&col.name.to_lowercase())
                    .is_some_and(|n| *n > 1);
                let name = self.own_identifier(&col.name);
                let text = match v.source.qualifier() {
                    Some(q) if ambiguous && self.quoted.is_none() => {
                        format!("{}.{name}", self.identifier(q))
                    }
                    _ => name,
                };
                let from = self.source_label(v.source);
                let order = if v.level == 0 {
                    rank::HERE
                } else {
                    rank::OUTER
                };
                self.column(col, text, order, Some(&from));
            }
        }
    }

    fn source_label(&self, source: &Source) -> String {
        match &source.kind {
            SourceKind::Table { schema, name } => self
                .index()
                .and_then(|i| {
                    i.resolve(schema.as_deref(), name, &self.resolver.path)
                        .map(|t| i.tables[t].name.clone())
                })
                .unwrap_or_else(|| name.clone()),
            SourceKind::Derived(_) => source.alias.clone().unwrap_or_else(|| "subquery".into()),
            SourceKind::Function(name) => name.clone(),
        }
    }

    fn column(&mut self, col: &Col, text: String, order: u8, from: Option<&str>) {
        let at = text.rfind(&col.name).unwrap_or(0);
        let origin = col
            .origin
            .zip(self.index())
            .map(|((t, c), i)| &i.tables[t].columns[c]);
        let doc = origin.and_then(column_doc);
        let fk = u8::from(origin.is_none_or(|c| c.references.is_none()));
        // A key column only matters where rows are matched.
        let fk = if order == rank::BEST { fk } else { 0 };
        let detail = match (&col.data_type, from) {
            (Some(ty), Some(from)) => Some(format!("{ty} ({from})")),
            (Some(ty), None) => Some(ty.clone()),
            (None, Some(from)) => Some(format!("({from})")),
            (None, None) => None,
        };
        let name = col.name.clone();
        if let Some(s) = self.add(&name, at, text, SuggestionKind::Column, (order, fk)) {
            s.detail = detail;
            s.doc = doc;
        }
    }

    /// The statement's target and its columns, for lists of column names.
    fn column_list(&mut self, parsed: &Parsed<'_>, before: usize, clause: Clause) {
        let block = &parsed.blocks[self.block];
        let targets: Vec<&Source> = block
            .sources
            .iter()
            .filter(|s| s.target || block.sources.len() == 1)
            .collect();
        // Already listed or assigned.
        let used: HashSet<String> = match clause {
            Clause::InsertColumns => block
                .insert_columns
                .iter()
                .map(|c| c.to_lowercase())
                .collect(),
            Clause::Set => (0..before)
                .filter(|&i| parsed.text(i + 1) == "=" && parsed.toks[i].is_name())
                .map(|i| parsed.toks[i].name(self.dialect).to_lowercase())
                .collect(),
            _ => HashSet::new(),
        };
        for source in &targets {
            let set = self.resolver.source_columns(self.block, source, 0);
            for col in &set.cols {
                if !used.contains(&col.name.to_lowercase()) {
                    let text = self.own_identifier(&col.name);
                    self.column(col, text, rank::HERE, None);
                }
            }
        }
        // The whole list at once, right after the opening parenthesis.
        if clause == Clause::InsertColumns
            && parsed.text(before.wrapping_sub(1)) == "("
            && let Some(table) = targets.first().and_then(|s| {
                let at = self.resolver.table(self.block, s)?;
                Some(&self.index()?.tables[at])
            })
            && !table.columns.is_empty()
        {
            let closed = parsed.text(before) == ")"
                || parsed
                    .toks
                    .iter()
                    .any(|t| t.range.start >= self.cursor && t.text == ")");
            let (mut text, mut placeholders) = self.insert_skeleton(table, false);
            if closed {
                let names: Vec<String> = table
                    .columns
                    .iter()
                    .map(|c| self.identifier(&c.name))
                    .collect();
                text = names.join(", ");
                placeholders.clear();
            }
            if self.pattern.is_empty() {
                let mut s = Suggestion::new(
                    self.range.clone(),
                    text,
                    SuggestionKind::Snippet,
                    SuggestionSource::Local,
                );
                s.label = Some("all columns".to_owned());
                s.placeholders = placeholders;
                s.detail = Some(table.name.clone());
                self.out.push(Candidate {
                    key: (Tier::Prefix, rank::LAST, 0, Reverse(0), String::new()),
                    suggestion: s,
                });
            }
        }
    }

    fn using_columns(&mut self) {
        let parsed: &Parsed<'_> = self.resolver.parsed;
        let block: &Block = &parsed.blocks[self.block];
        let before: Vec<&Source> = block
            .sources
            .iter()
            .filter(|s| s.pos < self.range.start)
            .collect();
        let Some((joined, earlier)) = before.split_last() else {
            return;
        };
        let right = self.resolver.source_columns(self.block, joined, 0);
        let left: Vec<_> = earlier
            .iter()
            .map(|s| self.resolver.source_columns(self.block, s, 0))
            .collect();
        for col in &right.cols {
            let common = left.iter().any(|set| set.find(&col.name).is_some());
            let listed = joined
                .using
                .iter()
                .any(|u| u.eq_ignore_ascii_case(&col.name));
            if common && !listed {
                let text = self.own_identifier(&col.name);
                self.column(col, text, rank::HERE, None);
            }
        }
    }

    // --- expressions ---

    fn expression(&mut self, parsed: &Parsed<'_>, before: usize, clause: Clause) {
        let block = &parsed.blocks[self.block];
        let visible = self.resolver.visible(self.block, self.range.start, clause);
        let name = self.dialect.name;
        let in_window = open_paren(parsed, before).filter(|&o| is_window_paren(parsed, o));
        if let Some(open) = in_window
            && open + 1 == before
        {
            self.keyword("PARTITION BY", rank::BEST);
            self.keyword("ORDER BY", rank::BEST);
        }
        if clause == Clause::Values {
            self.keyword("DEFAULT", rank::HERE);
            self.keyword("NULL", rank::HERE);
            self.functions(rank::FUNCTION);
            return;
        }
        if clause == Clause::On {
            self.on_conditions(parsed);
        }
        self.columns(&visible);

        // Names given in the select list.
        let aliases_visible = match clause {
            Clause::GroupBy => true,
            Clause::OrderBy => in_window.is_none(),
            Clause::Having => !name.starts_with("postgres"),
            Clause::Where => name.starts_with("clickhouse") || name.starts_with("sqlite"),
            _ => false,
        };
        if aliases_visible {
            // After `UNION`, `ORDER BY` sees the first arm's columns.
            let first = &parsed.blocks[block.first_arm];
            for item in &first.items {
                if let ItemName::Alias(alias) = item {
                    let alias = alias.clone();
                    if let Some(s) = self.add_name(&alias, SuggestionKind::Alias, (rank::HERE, 0)) {
                        s.detail = Some("select list".to_owned());
                    }
                }
            }
            if clause == Clause::OrderBy && block.first_arm != self.block {
                let set = self.resolver.output(block.first_arm, 0);
                for col in &set.cols {
                    let text = self.own_identifier(&col.name);
                    self.column(col, text, rank::HERE, None);
                }
            }
        }
        if !self.pattern.is_empty() {
            for v in &visible {
                if let Some(q) = v.source.qualifier()
                    && v.source.pos != self.range.start
                {
                    let q = q.to_owned();
                    let from = self.source_label(v.source);
                    if let Some(s) = self.add_name(&q, SuggestionKind::Alias, (rank::NAMES, 0)) {
                        s.detail = Some(from);
                    }
                }
            }
        }
        if self.index().is_none() {
            self.statement_names(parsed, before);
        }
        self.functions(rank::FUNCTION);
        if !self.pattern.is_empty() {
            self.keywords(rank::KEYWORD);
        }
    }

    /// While the schema loads: the words of the statement that could be columns.
    fn statement_names(&mut self, parsed: &Parsed<'_>, before: usize) {
        for (i, t) in parsed.toks.iter().enumerate() {
            let typed_now = t.range.start <= self.cursor && self.cursor <= t.range.end;
            if i != before
                && !typed_now
                && t.is_name()
                && !parsed.declared[i]
                && parsed.text(i + 1) != "("
                && !self.keywords.contains(t.text)
            {
                let name = t.name(self.dialect);
                self.add_name(&name, SuggestionKind::Name, (rank::HERE, 0));
            }
        }
    }

    /// Join conditions after `ON`: foreign keys first, then shared key names.
    fn on_conditions(&mut self, parsed: &Parsed<'_>) {
        let block = &parsed.blocks[self.block];
        let cursor = self.cursor;
        let Some(joined) = block.sources.iter().rfind(|s| s.via_join && s.pos < cursor) else {
            return;
        };
        let Some(jq) = joined.qualifier().map(|q| self.identifier(q)) else {
            return;
        };
        let joined_table = self.resolver.table(self.block, joined);
        let joined_columns = self.resolver.source_columns(self.block, joined, 0);
        for other in block.sources.iter().filter(|s| s.pos < joined.pos) {
            let Some(oq) = other.qualifier().map(|q| self.identifier(q)) else {
                continue;
            };
            let other_table = self.resolver.table(self.block, other);
            let by_key = joined_table
                .zip(other_table)
                .map(|(j, o)| self.key_conditions(j, &jq, o, &oq))
                .unwrap_or_default();
            let none = by_key.is_empty();
            for text in by_key {
                self.condition(text, rank::BEST, "foreign key");
            }
            if !none {
                continue;
            }
            let columns: Vec<(&str, bool)> = match joined_table.zip(self.index()) {
                Some((t, i)) => i.tables[t].columns_named(),
                None => joined_columns
                    .cols
                    .iter()
                    .map(|c| (c.name.as_str(), c.name.ends_with("_id")))
                    .collect(),
            };
            if let Some(o) = other_table {
                for text in self.same_name_conditions(&columns, &jq, o, &oq) {
                    self.condition(text, rank::OUTER, "same column name");
                }
            }
        }
    }

    fn condition(&mut self, text: String, order: u8, detail: &str) {
        // Matched as a whole, so that typing its start narrows it down.
        if let Some(s) = self.add(&text.clone(), 0, text, SuggestionKind::Join, (order, 0)) {
            s.detail = Some(detail.to_owned());
        }
    }

    // --- after a qualifier ---

    fn qualified(&mut self, parts: &[String], clause: Clause, table_position: bool) {
        let eq = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        let mut parts = parts;
        // PostgreSQL allows the database's own name before a schema.
        if let Some(index) = self.index()
            && parts.len() > 1
            && eq(&parts[0], &index.catalog)
            && index.schema_named(&parts[0]).is_none()
        {
            parts = &parts[1..];
        }
        let Some((last, schema)) = parts.split_last() else {
            return;
        };
        let schema = schema.last().map(String::as_str);
        if !table_position {
            if schema.is_none() {
                let visible = self.resolver.visible(self.block, self.range.start, clause);
                let found = visible
                    .iter()
                    .find(|v| v.source.alias.as_deref().is_some_and(|a| eq(a, last)))
                    .or_else(|| visible.iter().find(|v| names_source(v.source, last)))
                    .or_else(|| {
                        visible.iter().find(|v| {
                            matches!(&v.source.kind, SourceKind::Table { name, .. } if eq(name, last))
                        })
                    });
                if let Some(v) = found {
                    let set = self.resolver.source_columns(v.block, v.source, 0);
                    self.plain_columns(&set.cols);
                    return;
                }
                // The row an `INSERT` proposed, or the old and new rows.
                if ["excluded", "new", "old"].iter().any(|p| eq(p, last)) {
                    let target = self.resolver.parsed.blocks[self.block]
                        .sources
                        .iter()
                        .find(|s| s.target);
                    if let Some(target) = target {
                        let set = self.resolver.source_columns(self.block, target, 0);
                        self.plain_columns(&set.cols);
                        return;
                    }
                }
                if let Some(cte) = self.resolver.cte(self.block, last) {
                    let set = self.resolver.cte_columns(cte, 0);
                    self.plain_columns(&set.cols);
                    return;
                }
            }
            if let Some(index) = self.index() {
                // `schema.table.`, else any table of that name.
                let is_schema = schema.is_none() && index.schema_named(last).is_some();
                if !is_schema && let Some(at) = index.resolve(schema, last, &self.resolver.path) {
                    let set = self.resolver.table_columns(Some(at));
                    self.plain_columns(&set.cols);
                    return;
                }
            }
        }
        // `schema.` (a database, where one session sees them all).
        if schema.is_none()
            && let Some(index) = self.index()
        {
            for t in index.tables.iter().filter(|t| eq(&t.schema, last)) {
                let kind = match t.kind {
                    TableKind::Table => SuggestionKind::Table,
                    TableKind::View => SuggestionKind::View,
                };
                self.add_name(&t.name, kind, (rank::BEST, 0));
            }
        }
    }

    fn plain_columns(&mut self, cols: &[Col]) {
        for col in cols {
            let text = self.own_identifier(&col.name);
            self.column(col, text, rank::BEST, None);
        }
        // Keys first only matters for joins.
        for c in &mut self.out {
            c.key.2 = 0;
        }
    }

    // --- keywords, snippets, `*` ---

    fn keyword_position(&mut self, parsed: &Parsed<'_>, before: usize, start: bool) {
        self.keywords(rank::HERE);
        if !start {
            // Inside a statement, words that only begin one come after those that continue it.
            for c in &mut self.out {
                let first = c.suggestion.text.split(' ').next().unwrap_or_default();
                if STATEMENT_WORDS
                    .iter()
                    .any(|w| w.eq_ignore_ascii_case(first))
                {
                    c.key.1 = rank::LAST;
                }
            }
        }
        if start && self.request.options.snippets && self.quoted.is_none() {
            self.snippets();
        }
        let block = &parsed.blocks[self.block];
        // `INSERT INTO t |`: the column list with its values.
        if parsed.clause_at(self.block, self.range.start) == Clause::InsertTarget
            && before >= 2
            && parsed.text(before) != "("
            && self.pattern.is_empty()
            && let Some(table) = block.sources.iter().find(|s| s.target).and_then(|s| {
                let at = self.resolver.table(self.block, s)?;
                Some(&self.index()?.tables[at])
            })
            && !table.columns.is_empty()
        {
            let (text, placeholders) = self.insert_skeleton(table, true);
            let mut s = Suggestion::new(
                self.range.clone(),
                text,
                SuggestionKind::Snippet,
                SuggestionSource::Local,
            );
            s.label = Some("(columns) VALUES (...)".to_owned());
            s.detail = Some(table.name.clone());
            s.placeholders = placeholders;
            self.out.push(Candidate {
                key: (Tier::Prefix, rank::BEST, 0, Reverse(0), String::new()),
                suggestion: s,
            });
        }
    }

    fn snippets(&mut self) {
        let clickhouse = self.dialect.name.starts_with("clickhouse");
        let update = if clickhouse {
            "ALTER TABLE ${1:table_name} UPDATE ${2:column_name} = ${3:value} WHERE ${4:condition}"
        } else {
            "UPDATE ${1:table_name} SET ${2:column_name} = ${3:value} WHERE ${4:condition}"
        };
        let snippets = [
            ("sel", "SELECT ${2:*} FROM ${1:table_name}"),
            (
                "selw",
                "SELECT ${2:*} FROM ${1:table_name} WHERE ${3:condition}",
            ),
            ("selc", "SELECT COUNT(*) FROM ${1:table_name}"),
            (
                "ins",
                "INSERT INTO ${1:table_name} (${2:columns}) VALUES (${3:values})",
            ),
            ("upd", update),
            ("del", "DELETE FROM ${1:table_name} WHERE ${2:condition}"),
            (
                "cte",
                "WITH ${1:name} AS (\n    SELECT * FROM ${2:table_name}\n)\nSELECT * FROM ${3:name}",
            ),
        ];
        for (trigger, template) in snippets {
            let lower = self.lowercase_typed();
            let (text, placeholders) = expand_template(template, lower);
            if let Some(s) = self.add(
                trigger,
                0,
                trigger.to_owned(),
                SuggestionKind::Snippet,
                (rank::BEST, 0),
            ) {
                s.label = Some(trigger.to_owned());
                s.detail = Some(text.split_whitespace().collect::<Vec<_>>().join(" "));
                s.text = text;
                s.placeholders = placeholders;
            }
        }
    }

    /// `*` (or `t.*`) replaced by the columns it stands for.
    fn expand(&mut self, parsed: &Parsed<'_>, star: usize) {
        if parsed.toks[star].range.end != self.cursor {
            return;
        }
        let before = star.checked_sub(1).map_or("", |i| parsed.text(i));
        let qualifier = (before == "." && star >= 2 && parsed.toks[star - 2].is_name())
            .then(|| parsed.toks[star - 2].name(self.dialect));
        let head = if qualifier.is_some() { star - 2 } else { star };
        let wildcard = head.checked_sub(1).is_some_and(|i| {
            parsed.text(i) == ","
                || matches!(parsed.up(i), "SELECT" | "DISTINCT" | "ALL" | "RETURNING")
        });
        let clause = parsed.clause_at(self.block, self.range.start);
        if !wildcard || !matches!(clause, Clause::Select | Clause::Returning) {
            return;
        }
        let visible: Vec<Visible<'_>> = self
            .resolver
            .visible(self.block, self.range.start, clause)
            .into_iter()
            .filter(|v| v.level == 0)
            .filter(|v| qualifier.as_ref().is_none_or(|q| names_source(v.source, q)))
            .collect();
        let qualify = qualifier.is_some() || visible.len() > 1;
        let mut names = Vec::new();
        for v in &visible {
            let set = self.resolver.source_columns(v.block, v.source, 0);
            if !set.complete {
                return;
            }
            for col in &set.cols {
                let column = self.identifier(&col.name);
                names.push(match v.source.qualifier() {
                    Some(q) if qualify => format!("{}.{column}", self.identifier(q)),
                    _ => column,
                });
            }
        }
        if names.is_empty() {
            return;
        }
        let range = parsed.toks[head].range.start..self.cursor;
        let mut s = Suggestion::new(
            range,
            names.join(", "),
            SuggestionKind::Expand,
            SuggestionSource::Local,
        );
        s.label = Some(format!("expand * ({} columns)", names.len()));
        s.detail = Some(s.text.clone());
        self.out.push(Candidate {
            key: (Tier::Exact, rank::BEST, 0, Reverse(0), String::new()),
            suggestion: s,
        });
    }

    fn finish(mut self) -> Vec<Suggestion> {
        self.out.sort_by(|a, b| a.key.cmp(&b.key));
        let mut seen = HashSet::new();
        self.out
            .into_iter()
            .filter(|c| seen.insert((c.suggestion.text.clone(), c.suggestion.kind)))
            .take(MAX_RESULTS)
            .map(|c| c.suggestion)
            .collect()
    }
}

impl IndexTable {
    /// Column names with whether each is a key.
    fn columns_named(&self) -> Vec<(&str, bool)> {
        self.columns
            .iter()
            .map(|c| (c.name.as_str(), c.key))
            .collect()
    }
}

/// Fills a `${n:text}` template: the text, and the placeholders in the order of their numbers.
fn expand_template(template: &str, lowercase: bool) -> (String, Vec<Range<usize>>) {
    let mut text = String::new();
    let mut placeholders: Vec<(u32, Range<usize>)> = Vec::new();
    let mut rest = template;
    let plain = |s: &str| {
        if lowercase {
            s.to_lowercase()
        } else {
            s.to_owned()
        }
    };
    while let Some(at) = rest.find("${") {
        text.push_str(&plain(&rest[..at]));
        let inner = &rest[at + 2..];
        let Some((number, tail)) = inner.split_once(':') else {
            break;
        };
        let Some((value, tail)) = tail.split_once('}') else {
            break;
        };
        let start = text.len();
        text.push_str(value);
        placeholders.push((number.parse().unwrap_or(0), start..text.len()));
        rest = tail;
    }
    text.push_str(&plain(rest));
    placeholders.sort_by_key(|p| p.0);
    (text, placeholders.into_iter().map(|p| p.1).collect())
}
