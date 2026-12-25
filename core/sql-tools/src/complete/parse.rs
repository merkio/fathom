//! A forgiving structural reading of one statement: its query blocks, what each selects from,
//! and which clause each part belongs to. It never fails; what it cannot read it marks.

use std::ops::Range;

use domain::Dialect;

use crate::lexer::{Token, TokenKind, identifier_text};

/// Deeper nesting than this is not looked into.
const MAX_DEPTH: usize = 32;
const MAX_BLOCKS: usize = 1000;

/// Words that are never names unless quoted.
const RESERVED: &[&str] = &[
    "ALL",
    "ALTER",
    "AND",
    "AS",
    "ASC",
    "BETWEEN",
    "BY",
    "CASE",
    "CREATE",
    "CROSS",
    "DELETE",
    "DESC",
    "DISTINCT",
    "DROP",
    "ELSE",
    "END",
    "EXCEPT",
    "EXISTS",
    "FALSE",
    "FETCH",
    "FOR",
    "FROM",
    "FULL",
    "GROUP",
    "HAVING",
    "ILIKE",
    "IN",
    "INNER",
    "INSERT",
    "INTERSECT",
    "INTO",
    "IS",
    "JOIN",
    "LATERAL",
    "LEFT",
    "LIKE",
    "LIMIT",
    "NATURAL",
    "NOT",
    "NULL",
    "OFFSET",
    "ON",
    "OR",
    "ORDER",
    "OUTER",
    "PREWHERE",
    "QUALIFY",
    "RENAME",
    "RETURNING",
    "RIGHT",
    "SELECT",
    "SET",
    "TABLE",
    "THEN",
    "TRUE",
    "TRUNCATE",
    "UNION",
    "UPDATE",
    "USING",
    "VALUES",
    "VIEW",
    "WHEN",
    "WHERE",
    "WINDOW",
    "WITH",
];

/// Words that can be names but are not taken as an alias written without `AS`.
const NOT_ALIAS: &[&str] = &[
    "ANTI",
    "ANY",
    "ARRAY",
    "ASOF",
    "FINAL",
    "FORCE",
    "FORMAT",
    "GLOBAL",
    "IGNORE",
    "INDEXED",
    "PARTITION",
    "PIVOT",
    "SAMPLE",
    "SEMI",
    "SETTINGS",
    "STRAIGHT_JOIN",
    "TABLESAMPLE",
    "UNPIVOT",
    "USE",
];

pub(super) fn is_reserved(word: &str) -> bool {
    RESERVED.iter().any(|r| r.eq_ignore_ascii_case(word))
}

/// A significant token.
pub(super) struct Tk<'a> {
    pub kind: TokenKind,
    pub range: Range<usize>,
    pub text: &'a str,
    /// Uppercased text of a word, empty for everything else.
    pub up: String,
}

impl<'a> Tk<'a> {
    pub(super) fn new(sql: &'a str, t: &Token) -> Self {
        let text = t.text(sql);
        Self {
            kind: t.kind,
            range: t.range.clone(),
            text,
            up: if t.kind == TokenKind::Word {
                text.to_uppercase()
            } else {
                String::new()
            },
        }
    }

    /// Can name something: a quoted identifier or a word that is not reserved.
    pub(super) fn is_name(&self) -> bool {
        match self.kind {
            TokenKind::QuotedIdent => true,
            TokenKind::Word => !is_reserved(&self.up),
            _ => false,
        }
    }

    fn is_alias(&self) -> bool {
        self.is_name() && !NOT_ALIAS.contains(&self.up.as_str())
    }

    /// The name without quotes.
    pub(super) fn name(&self, dialect: &Dialect) -> String {
        let token = Token {
            kind: self.kind,
            range: self.range.clone(),
            terminated: self.text.len() > 1 && self.text.ends_with(dialect.identifier_quote),
        };
        identifier_text(self.text, &token, dialect)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Clause {
    Start,
    Select,
    From,
    Join,
    On,
    Using,
    Where,
    GroupBy,
    Having,
    Window,
    OrderBy,
    Limit,
    Set,
    Values,
    Returning,
    /// The columns of `ON CONFLICT (...)` and what follows.
    Conflict,
    InsertTarget,
    InsertColumns,
    InsertAfter,
    UpdateTarget,
    DeleteTarget,
    AlterTarget,
    AlterBody,
    DropTarget,
    DropSchema,
    TruncateTarget,
    IndexTarget,
    IndexColumns,
    CreateBody,
    Call,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BlockKind {
    Select,
    Insert,
    Update,
    Delete,
    Ddl,
    Other,
}

/// How a block hangs under its parent, which decides what it can see.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Link {
    Root,
    CteBody,
    /// A subquery in `FROM`: index of its source in the parent.
    Derived {
        lateral: bool,
        source: usize,
    },
    /// A subquery in an expression: sees everything its parent sees.
    Expression,
    /// The query of `INSERT ... SELECT` or `CREATE ... AS`.
    Detached,
}

pub(super) enum SourceKind {
    Table {
        schema: Option<String>,
        name: String,
    },
    /// A subquery, by its first block.
    Derived(usize),
    Function(String),
}

pub(super) struct Source {
    pub kind: SourceKind,
    pub alias: Option<String>,
    pub column_aliases: Vec<String>,
    /// Introduced by `JOIN`.
    pub via_join: bool,
    pub natural: bool,
    pub using: Vec<String>,
    /// The table a statement writes to or changes.
    pub target: bool,
    /// Byte offset where the reference starts.
    pub pos: usize,
    /// Token range of the name, or of the alias.
    pub name_token: usize,
}

impl Source {
    /// How columns of this source are qualified in the statement.
    pub(super) fn qualifier(&self) -> Option<&str> {
        self.alias.as_deref().or(match &self.kind {
            SourceKind::Table { name, .. } | SourceKind::Function(name) => Some(name),
            SourceKind::Derived(_) => None,
        })
    }
}

pub(super) enum ItemName {
    /// An alias, or nothing to go by but the given name.
    Alias(String),
    /// A plain column reference: its parts.
    Column(Vec<String>),
    Star,
    QualifiedStar(Vec<String>),
    Unnamed,
}

pub(super) struct Block {
    pub kind: BlockKind,
    /// Byte offsets in which the cursor belongs to this block.
    pub start: usize,
    pub end: usize,
    pub depth: usize,
    pub parent: Option<usize>,
    pub link: Link,
    /// The first arm of the set operation this block is part of (itself otherwise).
    pub first_arm: usize,
    /// Where each clause starts: (clause, token index).
    pub clauses: Vec<(Clause, usize)>,
    pub sources: Vec<Source>,
    pub items: Vec<ItemName>,
    /// Common table expressions visible here, outermost first.
    pub ctes: Vec<usize>,
    /// Columns listed by `INSERT INTO t (...)`.
    pub insert_columns: Vec<String>,
    /// Something in `FROM` could not be read, so the sources may be incomplete.
    pub unsure: bool,
}

pub(super) struct Cte {
    pub name: String,
    pub columns: Vec<String>,
    pub body: Option<usize>,
}

pub(super) struct Parsed<'a> {
    pub toks: Vec<Tk<'a>>,
    /// For an opening parenthesis, the index of the closing one (or where it is taken to close).
    pub close: Vec<usize>,
    /// For each token, the block it belongs to.
    pub owner: Vec<usize>,
    /// Tokens that name a source, an alias or a definition (not a column reference).
    pub declared: Vec<bool>,
    pub blocks: Vec<Block>,
    pub ctes: Vec<Cte>,
}

impl Parsed<'_> {
    /// The innermost block the byte offset is in.
    pub(super) fn block_at(&self, at: usize) -> usize {
        self.blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| b.start <= at && at <= b.end)
            .max_by_key(|(_, b)| (b.depth, b.start))
            .map_or_else(|| self.root(), |(i, _)| i)
    }

    /// The block of the statement itself (common table expressions are read before it).
    pub(super) fn root(&self) -> usize {
        self.blocks
            .iter()
            .position(|b| b.link == Link::Root && b.parent.is_none())
            .unwrap_or(0)
    }

    /// The clause of `block` that the offset is in: the last one starting before it.
    pub(super) fn clause_at(&self, block: usize, at: usize) -> Clause {
        self.blocks[block]
            .clauses
            .iter()
            .rfind(|(_, t)| self.toks.get(*t).is_some_and(|t| t.range.end <= at))
            .map_or(Clause::Start, |(c, _)| *c)
    }

    pub(super) fn text(&self, i: usize) -> &str {
        self.toks.get(i).map_or("", |t| t.text)
    }

    pub(super) fn up(&self, i: usize) -> &str {
        self.toks.get(i).map_or("", |t| &t.up)
    }
}

/// Where each parenthesis closes. One that never does, and does not start a subquery, is taken
/// to close before the next clause, so `count(| FROM t` still sees `t`.
fn matching_parens(toks: &[Tk<'_>]) -> Vec<usize> {
    let n = toks.len();
    let mut close = vec![n; n];
    let mut stack = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        match t.text {
            "(" => stack.push(i),
            ")" => {
                if let Some(open) = stack.pop() {
                    close[open] = i;
                }
            }
            _ => {}
        }
    }
    let mut open: Vec<usize> = Vec::new();
    let mut i = 0;
    while i < n {
        if toks[i].text == "(" {
            if close[i] < n {
                i = close[i] + 1;
                continue;
            }
            if !matches!(
                toks.get(i + 1).map(|t| t.up.as_str()),
                Some("SELECT" | "WITH")
            ) {
                open.push(i);
            }
        } else if matches!(
            toks[i].up.as_str(),
            "FROM" | "WHERE" | "GROUP" | "ORDER" | "HAVING" | "UNION" | "LIMIT" | "JOIN"
        ) {
            for o in open.drain(..) {
                close[o] = i;
            }
        }
        i += 1;
    }
    close
}

pub(super) fn parse<'a>(toks: Vec<Tk<'a>>, dialect: &Dialect) -> Parsed<'a> {
    let n = toks.len();
    let close = matching_parens(&toks);
    let mut parser = Parser {
        dialect,
        p: Parsed {
            toks,
            close,
            owner: vec![0; n],
            declared: vec![false; n],
            blocks: Vec::new(),
            ctes: Vec::new(),
        },
    };
    let mut from = 0;
    // `EXPLAIN [ANALYZE] [(options)] statement`.
    if matches!(parser.p.up(0), "EXPLAIN" | "DESCRIBE" | "DESC") {
        from = (1..n)
            .find(|&i| {
                matches!(
                    parser.p.up(i),
                    "SELECT" | "WITH" | "INSERT" | "UPDATE" | "DELETE"
                )
            })
            .unwrap_or(0);
    }
    parser.query(from, n, None, Link::Root, &[], 0);
    if parser.p.blocks.is_empty() {
        parser.new_block(0, n, None, Link::Root, &[], 0);
    }
    parser.p
}

struct Parser<'a, 'd> {
    dialect: &'d Dialect,
    p: Parsed<'a>,
}

/// What a parenthesis the walker is inside of means.
struct Open {
    close: usize,
    /// Only groups joined tables, so clauses are still read inside.
    transparent: bool,
}

impl Parser<'_, '_> {
    fn text(&self, i: usize) -> &str {
        self.p.text(i)
    }

    fn up(&self, i: usize) -> &str {
        self.p.up(i)
    }

    fn is_name(&self, i: usize) -> bool {
        self.p.toks.get(i).is_some_and(Tk::is_name)
    }

    fn name(&self, i: usize) -> String {
        self.p.toks[i].name(self.dialect)
    }

    fn declare(&mut self, i: usize) {
        if let Some(d) = self.p.declared.get_mut(i) {
            *d = true;
        }
    }

    fn starts_query(&self, mut i: usize) -> bool {
        while self.text(i) == "(" {
            i += 1;
        }
        matches!(self.up(i), "SELECT" | "WITH")
    }

    fn new_block(
        &mut self,
        lo: usize,
        hi: usize,
        parent: Option<usize>,
        link: Link,
        ctes: &[usize],
        depth: usize,
    ) -> usize {
        let toks = &self.p.toks;
        let start = lo
            .checked_sub(1)
            .and_then(|i| toks.get(i))
            .map_or(0, |t| t.range.end);
        let end = toks.get(hi).map_or(usize::MAX, |t| t.range.start);
        let id = self.p.blocks.len();
        self.p.blocks.push(Block {
            kind: BlockKind::Other,
            start,
            end,
            depth,
            parent,
            link,
            first_arm: id,
            clauses: Vec::new(),
            sources: Vec::new(),
            items: Vec::new(),
            ctes: ctes.to_vec(),
            insert_columns: Vec::new(),
            unsure: false,
        });
        for o in self.p.owner.iter_mut().take(hi).skip(lo) {
            *o = id;
        }
        id
    }

    /// A query (with its `WITH` and set operations) or a statement in `lo..hi`. Returns its
    /// first block.
    fn query(
        &mut self,
        mut lo: usize,
        mut hi: usize,
        parent: Option<usize>,
        link: Link,
        ctes: &[usize],
        depth: usize,
    ) -> Option<usize> {
        if depth > MAX_DEPTH || self.p.blocks.len() >= MAX_BLOCKS {
            return None;
        }
        // Redundant parentheses around the whole query.
        while lo < hi && self.text(lo) == "(" && self.p.close[lo] + 1 >= hi {
            hi = hi.min(self.p.close[lo]);
            lo += 1;
        }
        let region = lo;
        let mut ctes = ctes.to_vec();
        let mut bodies = Vec::new();
        if self.up(lo) == "WITH" {
            lo = self.with_clause(lo + 1, hi, &mut ctes, &mut bodies, depth);
        }
        // Split at set operators.
        let mut arms = Vec::new();
        let mut from = lo;
        if self.up(lo) == "SELECT" || self.text(lo) == "(" {
            let mut i = lo;
            while i < hi {
                if self.text(i) == "(" {
                    i = self.p.close[i].max(i) + 1;
                    continue;
                }
                let operator = matches!(self.up(i), "UNION" | "INTERSECT" | "EXCEPT")
                    // ClickHouse: `SELECT * EXCEPT (a)`.
                    && self.text(i.wrapping_sub(1)) != "*";
                if operator {
                    arms.push((from, i));
                    i += 1;
                    if matches!(self.up(i), "ALL" | "DISTINCT") {
                        i += 1;
                    }
                    from = i;
                    continue;
                }
                i += 1;
            }
        }
        arms.push((from, hi));
        let mut first = None;
        for (n, (a, b)) in arms.into_iter().enumerate() {
            if self.p.blocks.len() >= MAX_BLOCKS {
                break;
            }
            let block = if self.text(a) == "(" && self.starts_query(a) {
                let inner = self.p.close[a].min(b);
                self.query(a + 1, inner, parent, link, &ctes, depth + 1)
            } else {
                // The first arm owns the `WITH` in front of it.
                let start = if n == 0 { region } else { a };
                let block = self.new_block(start, b, parent, link, &ctes, depth);
                self.body(block, a, b, depth);
                Some(block)
            };
            if let Some(block) = block {
                let head = *first.get_or_insert(block);
                self.p.blocks[block].first_arm = head;
                if n == 0 {
                    // The `WITH` bodies keep their own tokens.
                    for body in &bodies {
                        self.reown(*body);
                        self.p.blocks[*body].parent = Some(block);
                    }
                }
            }
        }
        first
    }

    fn reown(&mut self, block: usize) {
        let (start, end) = (self.p.blocks[block].start, self.p.blocks[block].end);
        for (i, t) in self.p.toks.iter().enumerate() {
            if t.range.start >= start && t.range.end <= end {
                let current = self.p.owner[i];
                if self.p.blocks[current].depth < self.p.blocks[block].depth {
                    self.p.owner[i] = block;
                }
            }
        }
    }

    /// Reads the list after `WITH`; returns where the statement itself starts.
    fn with_clause(
        &mut self,
        mut i: usize,
        hi: usize,
        ctes: &mut Vec<usize>,
        bodies: &mut Vec<usize>,
        depth: usize,
    ) -> usize {
        let recursive = self.up(i) == "RECURSIVE";
        if recursive {
            i += 1;
        }
        // These find themselves without the word.
        let implicit = self.dialect.name.starts_with("sqlite");
        while i < hi && self.is_name(i) {
            let name_at = i;
            let mut j = i + 1;
            let mut columns = Vec::new();
            if self.text(j) == "(" {
                let end = self.p.close[j].min(hi);
                for k in j + 1..end {
                    if self.is_name(k) {
                        columns.push(self.name(k));
                        self.declare(k);
                    }
                }
                j = end + 1;
            }
            if self.up(j) != "AS" {
                break;
            }
            j += 1;
            while matches!(self.up(j), "NOT" | "MATERIALIZED") {
                j += 1;
            }
            if self.text(j) != "(" {
                break;
            }
            let end = self.p.close[j].min(hi);
            self.declare(name_at);
            let id = self.p.ctes.len();
            self.p.ctes.push(Cte {
                name: self.name(name_at),
                columns,
                body: None,
            });
            let mut visible = ctes.clone();
            if recursive || implicit {
                visible.push(id);
            }
            let body = self.query(j + 1, end, None, Link::CteBody, &visible, depth + 1);
            if let Some(body) = body {
                self.p.ctes[id].body = Some(body);
                // Every arm of the body.
                bodies.extend(
                    (body..self.p.blocks.len()).filter(|&b| self.p.blocks[b].first_arm == body),
                );
            }
            ctes.push(id);
            i = end + 1;
            if self.text(i) == "," {
                i += 1;
            } else {
                return i;
            }
        }
        // ClickHouse `WITH expression AS name SELECT ...`, or something unfinished.
        while i < hi && !matches!(self.up(i), "SELECT" | "INSERT" | "UPDATE" | "DELETE") {
            if self.text(i) == "(" {
                if self.starts_query(i + 1) {
                    let end = self.p.close[i].min(hi);
                    self.query(i + 1, end, None, Link::CteBody, ctes, depth + 1);
                }
                i = self.p.close[i].max(i) + 1;
                continue;
            }
            i += 1;
        }
        i
    }

    fn marker(&mut self, block: usize, clause: Clause, token: usize) {
        self.p.blocks[block].clauses.push((clause, token));
    }

    fn current(&self, block: usize) -> Clause {
        self.p.blocks[block]
            .clauses
            .last()
            .map_or(Clause::Start, |c| c.0)
    }

    /// Reads one query block or statement body.
    fn body(&mut self, block: usize, lo: usize, hi: usize, depth: usize) {
        let kind = match self.up(lo) {
            "SELECT" => BlockKind::Select,
            "INSERT" | "REPLACE" => BlockKind::Insert,
            "UPDATE" => BlockKind::Update,
            "DELETE" => BlockKind::Delete,
            "ALTER" | "DROP" | "TRUNCATE" | "CREATE" => BlockKind::Ddl,
            _ => BlockKind::Other,
        };
        self.p.blocks[block].kind = kind;
        let clickhouse = self.dialect.name.starts_with("clickhouse");
        let mut open: Vec<Open> = Vec::new();
        let mut i = lo;
        match self.up(lo) {
            "ALTER" | "DROP" | "TRUNCATE" | "CREATE" => i = self.ddl(block, lo, hi, depth),
            "CALL" | "EXEC" | "EXECUTE" => {
                self.marker(block, Clause::Call, lo);
                i += 1;
            }
            _ => {}
        }
        while i < hi {
            if let Some(last) = open.last()
                && last.close <= i
            {
                let at_paren = last.close == i && self.text(i) == ")";
                open.pop();
                if at_paren {
                    i += 1;
                }
                continue;
            }
            let opaque = open.iter().any(|o| !o.transparent);
            if self.text(i) == "(" {
                let end = self.p.close[i].min(hi);
                if self.starts_query(i + 1) {
                    self.query(
                        i + 1,
                        end,
                        Some(block),
                        Link::Expression,
                        &self.p.blocks[block].ctes.clone(),
                        depth + 1,
                    );
                    i = end + 1;
                } else {
                    open.push(Open {
                        close: end,
                        transparent: false,
                    });
                    i += 1;
                }
                continue;
            }
            if opaque || self.p.toks[i].kind != TokenKind::Word {
                i += 1;
                continue;
            }
            let prev = if i > lo { self.up(i - 1) } else { "" };
            // A clause word used as a name: right after `SELECT`, `,` or an operator.
            let in_operand = i > lo
                && (matches!(
                    self.text(i - 1),
                    "," | "=" | "+" | "-" | "/" | "<" | ">" | "."
                ) || prev == "SELECT");
            match self.p.toks[i].up.as_str() {
                "SELECT" => {
                    if kind == BlockKind::Insert {
                        // The query is its own block, up to what belongs to the insert.
                        let end = self.insert_query_end(i, hi);
                        let ctes = self.p.blocks[block].ctes.clone();
                        self.marker(block, Clause::InsertAfter, i);
                        self.query(i, end, Some(block), Link::Detached, &ctes, depth + 1);
                        i = end.max(i + 1);
                        continue;
                    }
                    // A second statement typed without `;` before it: sources would mix.
                    let again = self.p.blocks[block]
                        .clauses
                        .iter()
                        .any(|c| c.0 == Clause::Select);
                    if again || matches!(kind, BlockKind::Update | BlockKind::Delete) {
                        self.p.blocks[block].unsure = true;
                    }
                    self.marker(block, Clause::Select, i);
                }
                "FROM" => {
                    if !(prev == "DISTINCT" && matches!(self.up(i.wrapping_sub(2)), "IS" | "NOT")) {
                        let target = kind == BlockKind::Delete
                            && !self.p.blocks[block].sources.iter().any(|s| s.target);
                        let clause = if target {
                            Clause::DeleteTarget
                        } else {
                            Clause::From
                        };
                        self.marker(block, clause, i);
                        i = self.source_list(block, i + 1, hi, target, &mut open, depth);
                        continue;
                    }
                }
                "JOIN" => {
                    let array = prev == "ARRAY";
                    let natural =
                        (i.saturating_sub(3)..i).any(|k| k >= lo && self.up(k) == "NATURAL");
                    if array {
                        // `ARRAY JOIN` names columns, not tables.
                        self.p.blocks[block].unsure = true;
                        self.marker(block, Clause::Where, i);
                    } else {
                        self.marker(block, Clause::Join, i);
                        i = self.source(block, i + 1, hi, true, &mut open, depth);
                        if let Some(s) = self.p.blocks[block].sources.last_mut() {
                            s.natural = natural;
                        }
                        continue;
                    }
                }
                "ON" => match self.up(i + 1) {
                    "CONFLICT" => {
                        self.marker(block, Clause::Conflict, i);
                        i += 1;
                    }
                    "DUPLICATE" => {
                        // `ON DUPLICATE KEY UPDATE assignments`.
                        while i < hi && self.up(i) != "UPDATE" {
                            i += 1;
                        }
                        self.marker(block, Clause::Set, i);
                    }
                    "UPDATE" | "DELETE" | "CLUSTER" => {}
                    _ => self.marker(block, Clause::On, i),
                },
                "USING" => {
                    if self.text(i + 1) == "(" {
                        let end = self.p.close[i + 1].min(hi);
                        let columns: Vec<String> = (i + 2..end)
                            .filter(|&k| self.is_name(k))
                            .map(|k| self.name(k))
                            .collect();
                        if let Some(s) = self.p.blocks[block].sources.last_mut() {
                            s.using = columns;
                        }
                        self.marker(block, Clause::Using, i);
                        open.push(Open {
                            close: end,
                            transparent: false,
                        });
                        // Back to the join once the list closes.
                        if end < hi {
                            self.marker(block, Clause::Join, end);
                        }
                        i += 2;
                        continue;
                    }
                    if kind == BlockKind::Delete {
                        self.marker(block, Clause::From, i);
                        i = self.source_list(block, i + 1, hi, false, &mut open, depth);
                        continue;
                    }
                    self.marker(block, Clause::Using, i);
                }
                "UPDATE" => {
                    if i == lo && kind == BlockKind::Update {
                        self.marker(block, Clause::UpdateTarget, i);
                        i = self.source_list(block, i + 1, hi, true, &mut open, depth);
                        continue;
                    }
                    if kind == BlockKind::Ddl {
                        // ClickHouse `ALTER TABLE t UPDATE c = v`.
                        self.marker(block, Clause::Set, i);
                    }
                }
                "SET" => {
                    if matches!(kind, BlockKind::Update | BlockKind::Insert | BlockKind::Ddl) {
                        self.marker(block, Clause::Set, i);
                    }
                }
                "INTO" => {
                    if kind == BlockKind::Insert {
                        self.marker(block, Clause::InsertTarget, i);
                        i = self.insert_target(block, i + 1, hi, &mut open);
                        continue;
                    }
                    self.marker(block, Clause::Other, i);
                }
                "WHERE" | "PREWHERE" => self.marker(block, Clause::Where, i),
                "GROUP" => self.marker(block, Clause::GroupBy, i),
                "ORDER" => self.marker(block, Clause::OrderBy, i),
                "HAVING" | "QUALIFY" => self.marker(block, Clause::Having, i),
                "WINDOW" => self.marker(block, Clause::Window, i),
                "LIMIT" | "OFFSET" | "FETCH" | "FOR" if !in_operand => {
                    self.marker(block, Clause::Limit, i)
                }
                "SETTINGS" | "FORMAT" if clickhouse && !in_operand && self.text(i + 1) != "(" => {
                    self.marker(block, Clause::Other, i)
                }
                "RETURNING" => self.marker(block, Clause::Returning, i),
                "VALUES" if kind == BlockKind::Insert && self.current(block) != Clause::Set => {
                    self.marker(block, Clause::Values, i)
                }
                "PIVOT" | "UNPIVOT" | "MATCH_RECOGNIZE" => self.p.blocks[block].unsure = true,
                _ => {}
            }
            i += 1;
        }
        self.items(block, hi);
    }

    fn insert_query_end(&self, from: usize, hi: usize) -> usize {
        let mut i = from;
        while i < hi {
            if self.text(i) == "(" {
                i = self.p.close[i].max(i) + 1;
                continue;
            }
            if self.up(i) == "RETURNING"
                || (self.up(i) == "ON" && matches!(self.up(i + 1), "CONFLICT" | "DUPLICATE"))
            {
                return i;
            }
            i += 1;
        }
        hi
    }

    /// `name [. name]...` at `i`: the parts and the next index.
    fn name_path(&mut self, mut i: usize, hi: usize) -> (Vec<String>, usize) {
        let mut parts = Vec::new();
        while i < hi && self.is_name(i) {
            parts.push(self.name(i));
            self.declare(i);
            i += 1;
            if self.text(i) == "." && i + 1 < hi {
                i += 1;
            } else {
                break;
            }
        }
        (parts, i)
    }

    fn table_source(&self, mut parts: Vec<String>, pos: usize, name_token: usize) -> Source {
        let name = parts.pop().unwrap_or_default();
        Source {
            kind: SourceKind::Table {
                schema: parts.pop(),
                name,
            },
            alias: None,
            column_aliases: Vec::new(),
            via_join: false,
            natural: false,
            using: Vec::new(),
            target: false,
            pos,
            name_token,
        }
    }

    /// The table of `INSERT INTO`, with its column list.
    fn insert_target(&mut self, block: usize, i: usize, hi: usize, open: &mut Vec<Open>) -> usize {
        let i = if self.up(i) == "TABLE" { i + 1 } else { i };
        let (parts, mut next) = self.name_path(i, hi);
        if parts.is_empty() {
            return i;
        }
        let pos = self.p.toks[i].range.start;
        let mut source = self.table_source(parts, pos, next - 1);
        source.target = true;
        if self.up(next) == "AS" && self.is_name(next + 1) {
            source.alias = Some(self.name(next + 1));
            self.declare(next + 1);
            next += 2;
        }
        self.p.blocks[block].sources.push(source);
        if self.text(next) == "(" && !self.starts_query(next + 1) {
            let end = self.p.close[next].min(hi);
            let columns: Vec<String> = (next + 1..end)
                .filter(|&k| self.is_name(k))
                .map(|k| self.name(k))
                .collect();
            self.p.blocks[block].insert_columns = columns;
            self.marker(block, Clause::InsertColumns, next);
            open.push(Open {
                close: end,
                transparent: false,
            });
            if end < hi {
                self.marker(block, Clause::InsertAfter, end);
            }
            return next + 1;
        }
        next
    }

    fn source_list(
        &mut self,
        block: usize,
        i: usize,
        hi: usize,
        target: bool,
        open: &mut Vec<Open>,
        depth: usize,
    ) -> usize {
        let before = self.p.blocks[block].sources.len();
        let depth_before = open.len();
        let mut next = self.source(block, i, hi, false, open, depth);
        while open.len() == depth_before && next < hi && self.text(next) == "," {
            next = self.source(block, next + 1, hi, false, open, depth);
        }
        if target {
            for s in &mut self.p.blocks[block].sources[before..] {
                s.target = true;
            }
        }
        next
    }

    /// One table, subquery or function in `FROM`, with its alias. Returns the next index.
    fn source(
        &mut self,
        block: usize,
        mut i: usize,
        hi: usize,
        via_join: bool,
        open: &mut Vec<Open>,
        depth: usize,
    ) -> usize {
        let lateral = self.up(i) == "LATERAL";
        while matches!(self.up(i), "LATERAL" | "ONLY") {
            i += 1;
        }
        if i >= hi {
            return i;
        }
        let pos = self.p.toks[i].range.start;
        let (kind, mut next) = if self.text(i) == "(" {
            let end = self.p.close[i].min(hi);
            if !self.starts_query(i + 1) {
                // `(a JOIN b ON ...)`: read on inside.
                open.push(Open {
                    close: end,
                    transparent: true,
                });
                return self.source(block, i + 1, end, via_join, open, depth);
            }
            let ctes = self.p.blocks[block].ctes.clone();
            let link = Link::Derived {
                lateral,
                source: self.p.blocks[block].sources.len(),
            };
            match self.query(i + 1, end, Some(block), link, &ctes, depth + 1) {
                Some(child) => (SourceKind::Derived(child), end + 1),
                None => {
                    self.p.blocks[block].unsure = true;
                    return end + 1;
                }
            }
        } else if self.is_name(i) {
            let (mut parts, next) = self.name_path(i, hi);
            if self.text(next) == "(" {
                let end = self.p.close[next].min(hi);
                let ctes = self.p.blocks[block].ctes.clone();
                let mut k = next + 1;
                while k < end {
                    if self.text(k) == "(" && self.starts_query(k + 1) {
                        let inner = self.p.close[k].min(end);
                        self.query(
                            k + 1,
                            inner,
                            Some(block),
                            Link::Expression,
                            &ctes,
                            depth + 1,
                        );
                        k = inner;
                    }
                    k += 1;
                }
                (
                    SourceKind::Function(parts.pop().unwrap_or_default()),
                    end + 1,
                )
            } else {
                let name = parts.pop().unwrap_or_default();
                (
                    SourceKind::Table {
                        schema: parts.pop(),
                        name,
                    },
                    next,
                )
            }
        } else {
            return i;
        };
        let mut source = self.table_source(Vec::new(), pos, next.saturating_sub(1));
        source.kind = kind;
        source.via_join = via_join;
        if self.up(next) == "AS" {
            next += 1;
            if next < hi && self.is_name(next) {
                source.alias = Some(self.name(next));
            }
        } else if next < hi && self.p.toks[next].is_alias() {
            source.alias = Some(self.name(next));
        }
        if source.alias.is_some() {
            self.declare(next);
            source.name_token = next;
            next += 1;
            // `alias (column, ...)`.
            if self.text(next) == "(" {
                let end = self.p.close[next].min(hi);
                let listed: Vec<usize> = (next + 1..end).filter(|&k| self.text(k) != ",").collect();
                if !listed.is_empty() && listed.iter().all(|&k| self.is_name(k)) {
                    for k in listed {
                        source.column_aliases.push(self.name(k));
                        self.declare(k);
                    }
                    next = end + 1;
                }
            }
        }
        if self.up(next) == "FINAL" {
            next += 1;
        }
        self.p.blocks[block].sources.push(source);
        next
    }

    /// The head of `ALTER`, `DROP`, `TRUNCATE` and `CREATE`. Returns where to read on.
    fn ddl(&mut self, block: usize, lo: usize, hi: usize, depth: usize) -> usize {
        let verb = self.up(lo).to_owned();
        let skip_words = |p: &Self, mut i: usize| {
            while matches!(p.up(i), "IF" | "NOT" | "EXISTS" | "ONLY" | "CONCURRENTLY") {
                i += 1;
            }
            i
        };
        let mut i = lo + 1;
        match verb.as_str() {
            "ALTER" if self.up(i) == "TABLE" => {
                self.marker(block, Clause::AlterTarget, i);
                i = skip_words(self, i + 1);
                let next = self.target_table(block, i, hi);
                if next > i {
                    self.marker(block, Clause::AlterBody, next - 1);
                }
                next
            }
            "TRUNCATE" => {
                self.marker(block, Clause::TruncateTarget, lo);
                if self.up(i) == "TABLE" {
                    i += 1;
                }
                self.target_list(block, skip_words(self, i), hi)
            }
            "DROP" if matches!(self.up(i), "TABLE" | "VIEW" | "MATERIALIZED") => {
                if self.up(i) == "MATERIALIZED" {
                    i += 1;
                }
                self.marker(block, Clause::DropTarget, i);
                self.target_list(block, skip_words(self, i + 1), hi)
            }
            "DROP" if matches!(self.up(i), "DATABASE" | "SCHEMA") => {
                self.marker(block, Clause::DropSchema, i);
                hi
            }
            "CREATE" => {
                while i < hi
                    && !matches!(
                        self.up(i),
                        "INDEX" | "TABLE" | "VIEW" | "DATABASE" | "SCHEMA" | "FUNCTION" | "TRIGGER"
                    )
                {
                    i += 1;
                }
                if self.up(i) == "INDEX" {
                    while i < hi && self.up(i) != "ON" {
                        i += 1;
                    }
                    if i >= hi {
                        return hi;
                    }
                    self.marker(block, Clause::IndexTarget, i);
                    let next = self.target_table(block, skip_words(self, i + 1), hi);
                    let open = (next..hi).find(|&k| self.text(k) == "(");
                    if let Some(open) = open {
                        self.marker(block, Clause::IndexColumns, open);
                        let end = self.p.close[open].min(hi);
                        if end < hi {
                            self.marker(block, Clause::Where, end);
                        }
                        return open + 1;
                    }
                    return next;
                }
                if !matches!(self.up(i), "TABLE" | "VIEW") {
                    return hi;
                }
                // `... AS query`
                let query = (i..hi).find(|&k| {
                    self.up(k) == "AS" && (self.starts_query(k + 1) || self.up(k + 1) == "WITH")
                });
                self.marker(block, Clause::CreateBody, i);
                if let Some(at) = query {
                    let ctes = self.p.blocks[block].ctes.clone();
                    self.query(at + 1, hi, Some(block), Link::Detached, &ctes, depth + 1);
                }
                hi
            }
            _ => hi,
        }
    }

    fn target_table(&mut self, block: usize, i: usize, hi: usize) -> usize {
        let (parts, next) = self.name_path(i, hi);
        if parts.is_empty() {
            return i;
        }
        let pos = self.p.toks[i].range.start;
        let mut source = self.table_source(parts, pos, next - 1);
        source.target = true;
        self.p.blocks[block].sources.push(source);
        next
    }

    fn target_list(&mut self, block: usize, i: usize, hi: usize) -> usize {
        let mut next = self.target_table(block, i, hi);
        while next < hi && self.text(next) == "," {
            next = self.target_table(block, next + 1, hi);
        }
        next
    }

    /// The output columns named by the select list.
    fn items(&mut self, block: usize, hi: usize) {
        let clauses = &self.p.blocks[block].clauses;
        let Some(at) = clauses.iter().position(|c| c.0 == Clause::Select) else {
            return;
        };
        let mut from = clauses[at].1 + 1;
        let end = clauses.get(at + 1).map_or(hi, |c| c.1).max(from);
        loop {
            match self.up(from) {
                "DISTINCT" | "ALL" => from += 1,
                "ON" if self.text(from + 1) == "(" => from = self.p.close[from + 1].min(end) + 1,
                "TOP" => from += 2,
                _ => break,
            }
        }
        let mut items = Vec::new();
        let mut start = from;
        let mut i = from;
        while i <= end {
            if i == end || self.text(i) == "," {
                if start < i {
                    items.push(self.item(start, i));
                }
                start = i + 1;
                i += 1;
            } else if self.text(i) == "(" {
                i = self.p.close[i].max(i).min(end);
                if i < end {
                    i += 1;
                }
            } else {
                i += 1;
            }
        }
        self.p.blocks[block].items = items;
    }

    fn item(&mut self, lo: usize, hi: usize) -> ItemName {
        let last = hi - 1;
        if hi - lo >= 2 && self.up(last - 1) == "AS" {
            let t = &self.p.toks[last];
            if matches!(t.kind, TokenKind::Word | TokenKind::QuotedIdent) {
                let name = self.name(last);
                self.declare(last);
                return ItemName::Alias(name);
            }
        }
        // A plain reference: `a`, `t.a`, `s.t.a`, `*`, `t.*`.
        let chain = (lo..hi).all(|k| {
            if (k - lo).is_multiple_of(2) {
                self.is_name(k) || (k == last && self.text(k) == "*")
            } else {
                self.text(k) == "."
            }
        });
        if chain && !(hi - lo).is_multiple_of(2) {
            let mut parts: Vec<String> = (lo..last).step_by(2).map(|k| self.name(k)).collect();
            if self.text(last) == "*" {
                return if parts.is_empty() {
                    ItemName::Star
                } else {
                    ItemName::QualifiedStar(parts)
                };
            }
            parts.push(self.name(last));
            return ItemName::Column(parts);
        }
        // `expression alias`
        if hi - lo >= 2 && self.p.toks[last].is_alias() {
            let prev = &self.p.toks[last - 1];
            let complete = match prev.kind {
                TokenKind::QuotedIdent | TokenKind::String | TokenKind::Number => true,
                TokenKind::Word => !is_reserved(&prev.up) || prev.up == "END",
                _ => prev.text == ")",
            };
            if complete && !matches!(self.up(last), "END" | "NULL" | "TRUE" | "FALSE") {
                let name = self.name(last);
                self.declare(last);
                return ItemName::Alias(name);
            }
        }
        // PostgreSQL names a bare call after its function; elsewhere the name is the text.
        if self.dialect.name.starts_with("postgres")
            && self.is_name(lo)
            && self.text(lo + 1) == "("
            && self.p.close[lo + 1] == last
        {
            return ItemName::Alias(self.name(lo).to_lowercase());
        }
        ItemName::Unnamed
    }
}
