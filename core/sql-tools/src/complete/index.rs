//! The schema, arranged for lookups. Built once per loaded schema.

use std::collections::HashMap;

use domain::{SchemaTree, TableKind};

pub(super) struct IndexColumn {
    pub name: String,
    pub lower: String,
    pub data_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub primary: bool,
    /// Part of the primary key or of a foreign key.
    pub key: bool,
    /// `table(column)` this column refers to.
    pub references: Option<String>,
}

pub(super) struct IndexFk {
    pub columns: Vec<String>,
    pub target: usize,
    pub target_columns: Vec<String>,
}

pub(super) struct IndexTable {
    pub schema: String,
    pub name: String,
    pub lower: String,
    pub kind: TableKind,
    pub columns: Vec<IndexColumn>,
    pub fks: Vec<IndexFk>,
    /// Tables with a foreign key to this one.
    pub referenced_by: Vec<usize>,
}

pub(super) struct SchemaIndex {
    pub tables: Vec<IndexTable>,
    /// Schema names in the order of the tree.
    pub schemas: Vec<String>,
    pub search_path: Vec<String>,
    /// The catalog name, which PostgreSQL allows before a schema.
    pub catalog: String,
    by_name: HashMap<String, Vec<usize>>,
    /// Tables that have a key column of this name.
    pub key_columns: HashMap<String, Vec<usize>>,
}

impl std::fmt::Debug for SchemaIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SchemaIndex({} tables)", self.tables.len())
    }
}

impl SchemaIndex {
    pub(super) fn new(tree: &SchemaTree) -> Self {
        let mut tables: Vec<IndexTable> = Vec::new();
        let mut schemas = Vec::new();
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_full: HashMap<(String, String), usize> = HashMap::new();
        for schema in tree.catalogs.iter().flat_map(|c| &c.schemas) {
            schemas.push(schema.name.clone());
            for t in &schema.tables {
                let at = tables.len();
                let lower = t.name.to_lowercase();
                by_name.entry(lower.clone()).or_default().push(at);
                by_full.insert((schema.name.to_lowercase(), lower.clone()), at);
                let columns = t
                    .columns
                    .iter()
                    .map(|c| {
                        let primary = t.primary_key.contains(&c.name);
                        IndexColumn {
                            name: c.name.clone(),
                            lower: c.name.to_lowercase(),
                            data_type: c.data_type.0.clone(),
                            nullable: c.nullable,
                            default: c.default.clone(),
                            primary,
                            key: primary,
                            references: None,
                        }
                    })
                    .collect();
                tables.push(IndexTable {
                    schema: schema.name.clone(),
                    name: t.name.clone(),
                    lower,
                    kind: t.kind,
                    columns,
                    fks: Vec::new(),
                    referenced_by: Vec::new(),
                });
            }
        }
        // Foreign keys, now that every table has its place.
        let source = tree
            .catalogs
            .iter()
            .flat_map(|c| &c.schemas)
            .flat_map(|s| &s.tables);
        for (at, t) in source.enumerate() {
            for fk in &t.foreign_keys {
                let name = fk.referenced_table.to_lowercase();
                let schema = fk
                    .referenced_schema
                    .as_deref()
                    .unwrap_or(&tables[at].schema)
                    .to_lowercase();
                let target = by_full
                    .get(&(schema, name.clone()))
                    .copied()
                    .or_else(|| by_name.get(&name).and_then(|v| v.first().copied()));
                let Some(target) = target else {
                    continue;
                };
                // SQLite leaves the columns out when the key refers to the primary key.
                let mut target_columns = fk.referenced_columns.clone();
                if target_columns.iter().all(String::is_empty) {
                    target_columns = tables[target]
                        .columns
                        .iter()
                        .filter(|c| c.primary)
                        .map(|c| c.name.clone())
                        .collect();
                }
                if target_columns.len() != fk.columns.len() {
                    continue;
                }
                let target_name = tables[target].name.clone();
                for (column, referenced) in fk.columns.iter().zip(&target_columns) {
                    if let Some(c) = tables[at].columns.iter_mut().find(|c| &c.name == column) {
                        c.key = true;
                        c.references = Some(format!("{target_name}({referenced})"));
                    }
                }
                tables[at].fks.push(IndexFk {
                    columns: fk.columns.clone(),
                    target,
                    target_columns,
                });
                if !tables[target].referenced_by.contains(&at) {
                    tables[target].referenced_by.push(at);
                }
            }
        }
        let mut key_columns: HashMap<String, Vec<usize>> = HashMap::new();
        for (at, t) in tables.iter().enumerate() {
            for c in t.columns.iter().filter(|c| c.key) {
                key_columns.entry(c.lower.clone()).or_default().push(at);
            }
        }
        Self {
            tables,
            schemas,
            search_path: tree.search_path.clone(),
            catalog: tree
                .catalogs
                .first()
                .map(|c| c.name.clone())
                .unwrap_or_default(),
            by_name,
            key_columns,
        }
    }

    /// Tables with this name, in any schema.
    pub(super) fn named(&self, name: &str) -> &[usize] {
        self.by_name
            .get(&name.to_lowercase())
            .map_or(&[], Vec::as_slice)
    }

    pub(super) fn schema_named(&self, name: &str) -> Option<&str> {
        self.schemas
            .iter()
            .find(|s| s.eq_ignore_ascii_case(name))
            .map(String::as_str)
    }

    /// The table a reference means. Without a schema the search path decides; a name found only
    /// outside it is still returned, so that completion keeps working for it.
    pub(super) fn resolve(
        &self,
        schema: Option<&str>,
        name: &str,
        path: &[String],
    ) -> Option<usize> {
        let found = self.named(name);
        let exact = |at: &&usize| self.tables[**at].name == name;
        let in_schema = |s: &str| {
            let here = |at: &&usize| self.tables[**at].schema.eq_ignore_ascii_case(s);
            found
                .iter()
                .filter(here)
                .find(exact)
                .or_else(|| found.iter().find(here))
                .copied()
        };
        match schema {
            Some(s) => in_schema(s),
            None => path
                .iter()
                .find_map(|s| in_schema(s))
                .or_else(|| found.iter().find(exact).copied())
                .or_else(|| found.first().copied()),
        }
    }

    /// Whether an unqualified name finds a table: in the search path when it is known.
    pub(super) fn reachable(&self, name: &str, path: &[String]) -> bool {
        self.named(name).iter().any(|&at| {
            path.is_empty()
                || path
                    .iter()
                    .any(|s| self.tables[at].schema.eq_ignore_ascii_case(s))
        })
    }
}
