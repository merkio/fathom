//! What is visible where, and which columns each source has.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::index::SchemaIndex;
use super::parse::{Block, Clause, ItemName, Link, Parsed, Source, SourceKind};

const MAX_DEPTH: usize = 16;
/// More columns than this from `*` are not tracked.
const MAX_COLUMNS: usize = 5000;

#[derive(Clone)]
pub(super) struct Col {
    pub name: String,
    pub data_type: Option<String>,
    /// The schema table and column it comes from, when it is one unchanged.
    pub origin: Option<(usize, usize)>,
}

#[derive(Default)]
pub(super) struct Columns {
    pub cols: Vec<Col>,
    /// Every column is in `cols`.
    pub complete: bool,
}

impl Columns {
    pub(super) fn find(&self, name: &str) -> Option<&Col> {
        self.cols.iter().find(|c| c.name.eq_ignore_ascii_case(name))
    }
}

/// A source that can be referred to at the cursor.
#[derive(Clone, Copy)]
pub(super) struct Visible<'p> {
    /// 0 for the query itself, more for each enclosing query (correlation).
    pub level: usize,
    pub block: usize,
    pub source: &'p Source,
}

pub(super) struct Resolver<'a, 'p> {
    pub parsed: &'p Parsed<'a>,
    pub index: Option<&'p SchemaIndex>,
    /// The schemas unqualified names are looked up in; empty when unknown.
    pub path: Vec<String>,
    outputs: RefCell<HashMap<usize, Rc<Columns>>>,
    visiting: RefCell<HashSet<usize>>,
}

impl<'a, 'p> Resolver<'a, 'p> {
    pub(super) fn new(
        parsed: &'p Parsed<'a>,
        index: Option<&'p SchemaIndex>,
        database: Option<&str>,
    ) -> Self {
        let path = match database {
            Some(d) => vec![d.to_owned()],
            None => index.map(|i| i.search_path.clone()).unwrap_or_default(),
        };
        Self {
            parsed,
            index,
            path,
            outputs: RefCell::default(),
            visiting: RefCell::default(),
        }
    }

    /// The common table expression a name means in `block`.
    pub(super) fn cte(&self, block: usize, name: &str) -> Option<usize> {
        self.parsed.blocks[block]
            .ctes
            .iter()
            .rev()
            .copied()
            .find(|&c| self.parsed.ctes[c].name.eq_ignore_ascii_case(name))
    }

    /// The schema table a source means (not a common table expression).
    pub(super) fn table(&self, block: usize, source: &Source) -> Option<usize> {
        let SourceKind::Table { schema, name } = &source.kind else {
            return None;
        };
        if schema.is_none() && self.cte(block, name).is_some() {
            return None;
        }
        self.index?.resolve(schema.as_deref(), name, &self.path)
    }

    pub(super) fn source_columns(
        &self,
        block: usize,
        source: &Source,
        depth: usize,
    ) -> Rc<Columns> {
        let columns = match &source.kind {
            SourceKind::Table { schema, name } => {
                match schema.is_none().then(|| self.cte(block, name)).flatten() {
                    Some(cte) => self.cte_columns(cte, depth + 1),
                    None => self.table_columns(self.table(block, source)),
                }
            }
            SourceKind::Derived(child) => self.output(*child, depth + 1),
            // A set-returning function's columns are its alias, or unknown.
            SourceKind::Function(_) => Rc::new(Columns {
                cols: source
                    .alias
                    .iter()
                    .filter(|_| source.column_aliases.is_empty())
                    .map(|a| Col {
                        name: a.clone(),
                        data_type: None,
                        origin: None,
                    })
                    .collect(),
                complete: false,
            }),
        };
        if source.column_aliases.is_empty() {
            return columns;
        }
        Rc::new(renamed(&columns, &source.column_aliases))
    }

    pub(super) fn table_columns(&self, table: Option<usize>) -> Rc<Columns> {
        let Some((index, at)) = self.index.zip(table) else {
            return Rc::default();
        };
        Rc::new(Columns {
            cols: index.tables[at]
                .columns
                .iter()
                .enumerate()
                .map(|(n, c)| Col {
                    name: c.name.clone(),
                    data_type: Some(c.data_type.clone()),
                    origin: Some((at, n)),
                })
                .collect(),
            // A table listed without columns says nothing about them.
            complete: !index.tables[at].columns.is_empty(),
        })
    }

    pub(super) fn cte_columns(&self, cte: usize, depth: usize) -> Rc<Columns> {
        let cte = &self.parsed.ctes[cte];
        let body = cte.body.map_or_else(Rc::default, |b| self.output(b, depth));
        if cte.columns.is_empty() {
            return body;
        }
        let mut columns = renamed(&body, &cte.columns);
        // The list names the columns even when the body cannot be read.
        for name in cte.columns.iter().skip(columns.cols.len()) {
            columns.cols.push(Col {
                name: name.clone(),
                data_type: None,
                origin: None,
            });
        }
        if cte.columns.len() >= body.cols.len() {
            columns.complete = true;
        }
        Rc::new(columns)
    }

    /// The columns a query returns, from the select list of its first arm.
    pub(super) fn output(&self, block: usize, depth: usize) -> Rc<Columns> {
        let block = self.parsed.blocks[block].first_arm;
        if let Some(done) = self.outputs.borrow().get(&block) {
            return done.clone();
        }
        if depth > MAX_DEPTH || !self.visiting.borrow_mut().insert(block) {
            return Rc::default();
        }
        let b = &self.parsed.blocks[block];
        let mut out = Columns {
            cols: Vec::new(),
            complete: !b.items.is_empty(),
        };
        for item in &b.items {
            match item {
                ItemName::Alias(name) => out.cols.push(Col {
                    name: name.clone(),
                    data_type: None,
                    origin: None,
                }),
                ItemName::Column(parts) => {
                    let Some((name, qualifier)) = parts.split_last() else {
                        continue;
                    };
                    let found = b
                        .sources
                        .iter()
                        .filter(|s| qualifier.last().is_none_or(|q| names_source(s, q)))
                        .find_map(|s| self.source_columns(block, s, depth + 1).find(name).cloned());
                    out.cols.push(found.unwrap_or(Col {
                        name: name.clone(),
                        data_type: None,
                        origin: None,
                    }));
                }
                ItemName::Star | ItemName::QualifiedStar(_) => {
                    let qualifier = match item {
                        ItemName::QualifiedStar(parts) => parts.last(),
                        _ => None,
                    };
                    let mut matched = false;
                    for s in &b.sources {
                        if qualifier.is_some_and(|q| !names_source(s, q)) {
                            continue;
                        }
                        matched = true;
                        let columns = self.source_columns(block, s, depth + 1);
                        out.complete &= columns.complete;
                        if out.cols.len() < MAX_COLUMNS {
                            out.cols.extend(columns.cols.iter().cloned());
                        } else {
                            out.complete = false;
                        }
                    }
                    out.complete &= matched;
                }
                ItemName::Unnamed => out.complete = false,
            }
        }
        out.complete &= !b.unsure;
        self.visiting.borrow_mut().remove(&block);
        let out = Rc::new(out);
        self.outputs.borrow_mut().insert(block, out.clone());
        out
    }

    /// The sources that can be referred to from `block` at byte offset `at`, innermost first.
    pub(super) fn visible(&self, block: usize, at: usize, clause: Clause) -> Vec<Visible<'p>> {
        let parsed: &'p Parsed<'a> = self.parsed;
        let mut out = Vec::new();
        let mut current = block;
        let mut level = 0;
        // In a join condition, only what has been joined so far.
        let mut before = (clause == Clause::On).then_some(at);
        let mut skip = false;
        loop {
            let b: &'p Block = &parsed.blocks[current];
            if !skip {
                out.extend(
                    b.sources
                        .iter()
                        .filter(|s| before.is_none_or(|limit| s.pos < limit))
                        .map(|source| Visible {
                            level,
                            block: current,
                            source,
                        }),
                );
            }
            let Some(parent) = b.parent else { break };
            (before, skip) = match b.link {
                Link::Expression => (None, false),
                // Only `LATERAL` sees the sources before it; both see further out.
                Link::Derived { lateral, source } => {
                    let limit = parsed.blocks[parent].sources.get(source).map(|s| s.pos);
                    let limit = limit.or_else(|| {
                        parsed
                            .toks
                            .iter()
                            .map(|t| t.range.start)
                            .find(|&s| s >= b.start)
                    });
                    (limit, !lateral)
                }
                Link::Root | Link::CteBody | Link::Detached => break,
            };
            current = parent;
            level += 1;
        }
        out
    }
}

/// Whether `qualifier` refers to the source: its alias, or its name when it has none.
pub(super) fn names_source(source: &Source, qualifier: &str) -> bool {
    source
        .qualifier()
        .is_some_and(|q| q.eq_ignore_ascii_case(qualifier))
}

fn renamed(columns: &Columns, names: &[String]) -> Columns {
    let mut cols = columns.cols.clone();
    for (col, name) in cols.iter_mut().zip(names) {
        col.name.clone_from(name);
    }
    for name in names.iter().skip(cols.len()) {
        cols.push(Col {
            name: name.clone(),
            data_type: None,
            origin: None,
        });
    }
    Columns {
        cols,
        complete: columns.complete,
    }
}
