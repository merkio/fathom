//! The explorer as a tree: which instances, databases, schemas and tables are listed, what is
//! open, and what activating or expanding a row does.

use std::borrow::Cow;

use domain::{
    ConnectionId, ConnectionProfile, DatabaseModel, Schema, SchemaTree, Table, TableKind,
};

use super::labels::place_label;
use super::{DatabaseNode, DatabaseState, Load, OpenConnection, Presenter};
use crate::bridge::SessionId;

/// Said where a connection from the configuration file would have its edit actions.
pub const DECLARED: &str = "Declared in fathom.toml";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GroupKind {
    Tables,
    Views,
}

/// Names one row of the tree for as long as it exists.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ExplorerKey {
    Instance(ConnectionId),
    Database(ConnectionId, String),
    Schema(SessionId, String),
    Group(SessionId, String, GroupKind),
    Table(SessionId, String, String),
    Column(SessionId, String, String, String),
    /// A note under another row ("Loading...", an error, "Open").
    Note(Box<ExplorerKey>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExplorerKind {
    Instance {
        connected: bool,
        connecting: bool,
    },
    Database {
        /// The selected tab is in it.
        current: bool,
        system: bool,
        accessible: bool,
    },
    Schema,
    Group {
        count: usize,
    },
    /// It unfolds to its columns, which are listed only while it is open: a server may have
    /// thousands of tables.
    Table {
        view: bool,
        /// Last opened from here.
        selected: bool,
        /// Ticked to be exported with others.
        picked: bool,
    },
    /// The item's detail is the type, with "not null" where so.
    Column {
        primary: bool,
    },
    Loading,
    /// A remark, or an error.
    Note {
        error: bool,
    },
    /// Activating it opens or retries its database.
    Link,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExplorerItem {
    pub key: ExplorerKey,
    pub label: String,
    /// A second line or a remark beside the label.
    pub detail: Option<String>,
    pub kind: ExplorerKind,
    pub expandable: bool,
    pub expanded: bool,
    pub children: Vec<ExplorerItem>,
}

/// One column of a table, as an unfolded table lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnRow {
    pub name: String,
    pub data_type: String,
    /// Part of the primary key.
    pub primary: bool,
    pub nullable: bool,
}

impl ColumnRow {
    /// The type, saying when the column refuses NULL.
    pub fn detail(&self) -> String {
        if self.nullable {
            self.data_type.clone()
        } else {
            format!("{} not null", self.data_type)
        }
    }

    /// The column in words, for a tooltip or assistive technology.
    pub fn spoken(&self) -> String {
        let key = if self.primary { ", primary key" } else { "" };
        format!("{}, {}{key}", self.name, self.detail())
    }
}

/// One entry of a row's menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExplorerCommand {
    Connect(ConnectionId),
    Disconnect(SessionId),
    NewQuery(SessionId),
    Refresh(ConnectionId),
    Edit(ConnectionId),
    Delete(ConnectionId),
    NewQueryIn(ConnectionId, String),
    RefreshDatabase(ConnectionId, String),
    CloseDatabase(ConnectionId, String),
    OpenTable(SessionId, String, String),
    ExportTable(SessionId, String, String),
    PickTable(SessionId, String, String),
    Backup(ConnectionId, Option<String>),
    Restore(ConnectionId, Option<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuEntry {
    pub label: Cow<'static, str>,
    /// `None`: a remark, not something to do.
    pub command: Option<ExplorerCommand>,
    pub enabled: bool,
}

fn entry(label: impl Into<Cow<'static, str>>, command: ExplorerCommand) -> MenuEntry {
    MenuEntry {
        label: label.into(),
        command: Some(command),
        enabled: true,
    }
}

fn column_rows(table: &Table) -> Vec<ColumnRow> {
    table
        .columns
        .iter()
        .map(|c| ColumnRow {
            name: c.name.clone(),
            data_type: c.data_type.0.clone(),
            primary: table.primary_key.contains(&c.name),
            nullable: c.nullable,
        })
        .collect()
}

/// Whether a table is listed under the "Find an object" text (lower case).
pub fn table_matches(table: &Table, filter: &str) -> bool {
    filter.is_empty() || table.name.to_lowercase().contains(filter)
}

/// Whether a database is listed: its name or one of its tables matches.
pub fn database_matches(node: &DatabaseNode<'_>, filter: &str) -> bool {
    filter.is_empty()
        || node.name.to_lowercase().contains(filter)
        || node
            .schemas
            .iter()
            .any(|s| s.tables.iter().any(|t| table_matches(t, filter)))
}

/// Whether a schema starts open: when there are few, or when searching.
pub fn schema_open_by_default(schemas: usize, filter: &str) -> bool {
    schemas <= 3 || !filter.is_empty()
}

/// Tables start open; views only while searching.
pub fn group_open_by_default(group: GroupKind, filter: &str) -> bool {
    group == GroupKind::Tables || !filter.is_empty()
}

/// An instance's name, marked when it only allows reads.
pub fn instance_title(c: &ConnectionProfile) -> String {
    if c.read_only() {
        format!("{} (read-only)", c.name)
    } else {
        c.name.clone()
    }
}

fn note(under: &ExplorerKey, label: impl Into<String>, kind: ExplorerKind) -> ExplorerItem {
    ExplorerItem {
        key: ExplorerKey::Note(Box::new(under.clone())),
        label: label.into(),
        detail: None,
        kind,
        expandable: false,
        expanded: false,
        children: Vec::new(),
    }
}

impl Presenter {
    /// The "Find an object" text as it is matched.
    pub fn explorer_needle(&self) -> String {
        self.explorer_filter.trim().to_lowercase()
    }

    /// The second line of an instance.
    pub fn instance_status(&self, c: &ConnectionProfile) -> String {
        if self.open.iter().any(|o| o.connection == c.id) {
            let place = place_label(c);
            if place.is_empty() {
                c.driver_kind.as_str().to_owned()
            } else {
                place
            }
        } else if self.connecting.contains(&c.id) {
            "Connecting...".to_owned()
        } else {
            format!("{} \u{00B7} Disconnected", c.driver_kind.as_str())
        }
    }

    /// Whether the selected tab is in this database.
    pub fn is_current_database(&self, connection: ConnectionId, database: &str) -> bool {
        self.selected_tab()
            .is_some_and(|t| t.connection == connection && t.database.as_deref() == Some(database))
    }

    /// Whether a database starts open: the current one, and those found by a search, once they
    /// are on their way. A closed one is never opened just by drawing it.
    pub fn database_open_by_default(
        &self,
        connection: ConnectionId,
        node: &DatabaseNode<'_>,
        filter: &str,
    ) -> bool {
        node.state != DatabaseState::Closed
            && (self.is_current_database(connection, &node.name) || !filter.is_empty())
    }

    /// The user unfolded a database: a closed one is opened.
    pub fn expand_database(&mut self, connection: ConnectionId, database: &str) {
        let closed = self.explorer_databases(connection).is_some_and(|nodes| {
            nodes
                .iter()
                .any(|n| n.name == database && n.accessible && n.state == DatabaseState::Closed)
        });
        if closed {
            self.open_database(connection, database);
        }
    }

    /// The schemas listed directly under an instance (engines whose databases are not listed).
    pub fn listed_schemas<'a>(
        &self,
        open: &OpenConnection,
        tree: &'a SchemaTree,
    ) -> Vec<&'a Schema> {
        // Where databases are isolated, the visibility choice is about them, not about the
        // schemas of one.
        let isolated = open.dialect.databases == DatabaseModel::Isolated;
        tree.catalogs
            .iter()
            .flat_map(|c| &c.schemas)
            .filter(|s| isolated || self.is_database_visible(open.connection, &s.name))
            .collect()
    }

    /// Whether a row is unfolded: what the user last did to it, else its default, which may
    /// change (the database the selected tab is in starts open).
    pub fn is_explorer_expanded(&self, key: &ExplorerKey, default: bool) -> bool {
        self.explorer_expansion.get(key).copied().unwrap_or(default)
    }

    fn folder(
        &self,
        key: ExplorerKey,
        label: String,
        kind: ExplorerKind,
        default_open: bool,
        children: Vec<ExplorerItem>,
    ) -> ExplorerItem {
        ExplorerItem {
            expanded: self.is_explorer_expanded(&key, default_open),
            key,
            label,
            detail: None,
            kind,
            expandable: true,
            children,
        }
    }

    /// The whole tree, one root per saved connection.
    pub fn explorer_tree(&self) -> Vec<ExplorerItem> {
        let filter = self.explorer_needle();
        self.connections
            .iter()
            .map(|c| self.instance_item(c, &filter))
            .collect()
    }

    fn instance_item(&self, c: &ConnectionProfile, filter: &str) -> ExplorerItem {
        let key = ExplorerKey::Instance(c.id);
        let open = self.open.iter().find(|o| o.connection == c.id);
        let kind = ExplorerKind::Instance {
            connected: open.is_some(),
            connecting: self.connecting.contains(&c.id),
        };
        let children = open.map_or_else(Vec::new, |o| self.instance_children(&key, o, filter));
        let mut item = self.folder(key, instance_title(c), kind, true, children);
        item.detail = Some(self.instance_status(c));
        item.expandable = open.is_some();
        item
    }

    fn instance_children(
        &self,
        key: &ExplorerKey,
        open: &OpenConnection,
        filter: &str,
    ) -> Vec<ExplorerItem> {
        let id = open.connection;
        if let Some(nodes) = self.explorer_databases(id) {
            if nodes.is_empty() {
                return vec![note(
                    key,
                    "No databases shown.",
                    ExplorerKind::Note { error: false },
                )];
            }
            return nodes
                .iter()
                .filter(|n| database_matches(n, filter))
                .map(|n| self.database_item(id, n, filter))
                .collect();
        }
        match &open.schema {
            Load::Loading => vec![note(key, "Loading schema...", ExplorerKind::Loading)],
            Load::Failed(e) => vec![note(key, e.clone(), ExplorerKind::Note { error: true })],
            Load::Ready(tree) => {
                let shown = self.listed_schemas(open, tree);
                self.schema_items(open.session, &shown, filter)
            }
        }
    }

    fn database_item(
        &self,
        connection: ConnectionId,
        node: &DatabaseNode<'_>,
        filter: &str,
    ) -> ExplorerItem {
        let key = ExplorerKey::Database(connection, node.name.clone());
        let kind = ExplorerKind::Database {
            current: self.is_current_database(connection, &node.name),
            system: node.system,
            accessible: node.accessible,
        };
        let children = match &node.state {
            DatabaseState::Closed if !node.accessible => vec![note(
                &key,
                "You may not open this database.",
                ExplorerKind::Note { error: false },
            )],
            DatabaseState::Closed => vec![note(&key, "Open", ExplorerKind::Link)],
            DatabaseState::Opening => vec![note(&key, "Opening...", ExplorerKind::Loading)],
            DatabaseState::Loading => vec![note(&key, "Loading schema...", ExplorerKind::Loading)],
            DatabaseState::Failed(e) => vec![
                note(&key, e.clone(), ExplorerKind::Note { error: true }),
                ExplorerItem {
                    key: ExplorerKey::Note(Box::new(ExplorerKey::Note(Box::new(key.clone())))),
                    ..note(&key, "Retry", ExplorerKind::Link)
                },
            ],
            DatabaseState::Ready => match node.session {
                None => Vec::new(),
                Some(_) if node.schemas.iter().all(|s| s.tables.is_empty()) => vec![note(
                    &key,
                    "No tables.",
                    ExplorerKind::Note { error: false },
                )],
                // Where the database is the schema there is no level in between.
                Some(session) if self.model_of(connection) == DatabaseModel::Shared => node
                    .schemas
                    .iter()
                    .flat_map(|s| self.group_items(session, s, filter))
                    .collect(),
                Some(session) => self.schema_items(session, &node.schemas, filter),
            },
        };
        let default = self.database_open_by_default(connection, node, filter);
        let mut item = self.folder(key, node.name.clone(), kind, default, children);
        item.detail = if !node.accessible {
            Some("no access".to_owned())
        } else {
            node.system.then(|| "system".to_owned())
        };
        item
    }

    fn schema_items(
        &self,
        session: SessionId,
        schemas: &[&Schema],
        filter: &str,
    ) -> Vec<ExplorerItem> {
        let count = schemas.len();
        schemas
            .iter()
            .filter(|s| filter.is_empty() || s.tables.iter().any(|t| table_matches(t, filter)))
            .map(|s| {
                let key = ExplorerKey::Schema(session, s.name.clone());
                self.folder(
                    key,
                    s.name.clone(),
                    ExplorerKind::Schema,
                    schema_open_by_default(count, filter),
                    self.group_items(session, s, filter),
                )
            })
            .collect()
    }

    fn group_items(&self, session: SessionId, schema: &Schema, filter: &str) -> Vec<ExplorerItem> {
        [
            (GroupKind::Tables, "Tables", TableKind::Table),
            (GroupKind::Views, "Views", TableKind::View),
        ]
        .into_iter()
        .filter_map(|(group, title, kind)| {
            let tables: Vec<ExplorerItem> = schema
                .tables
                .iter()
                .filter(|t| t.kind == kind && table_matches(t, filter))
                .map(|t| self.table_item(session, &schema.name, t))
                .collect();
            // "Tables" is listed even when empty; "Views" only when there are some.
            if group == GroupKind::Views && tables.is_empty() {
                return None;
            }
            let mut item = self.folder(
                ExplorerKey::Group(session, schema.name.clone(), group),
                title.to_owned(),
                ExplorerKind::Group {
                    count: tables.len(),
                },
                group_open_by_default(group, filter),
                tables,
            );
            item.detail = Some(item.children.len().to_string());
            Some(item)
        })
        .collect()
    }

    fn table_item(&self, session: SessionId, schema: &str, table: &Table) -> ExplorerItem {
        let selected = self
            .explorer_selected
            .as_ref()
            .is_some_and(|(s, sc, t)| *s == session && sc == schema && *t == table.name);
        let key = ExplorerKey::Table(session, schema.to_owned(), table.name.clone());
        let expandable = !table.columns.is_empty();
        let expanded = expandable && self.is_explorer_expanded(&key, false);
        let children = if expanded {
            column_rows(table)
                .into_iter()
                .map(|c| ExplorerItem {
                    key: ExplorerKey::Column(
                        session,
                        schema.to_owned(),
                        table.name.clone(),
                        c.name.clone(),
                    ),
                    detail: Some(c.detail()),
                    kind: ExplorerKind::Column { primary: c.primary },
                    label: c.name,
                    expandable: false,
                    expanded: false,
                    children: Vec::new(),
                })
                .collect()
        } else {
            Vec::new()
        };
        ExplorerItem {
            key,
            label: table.name.clone(),
            detail: None,
            kind: ExplorerKind::Table {
                view: table.kind == TableKind::View,
                selected,
                picked: self.is_picked(session, schema, &table.name),
            },
            expandable,
            expanded,
            children,
        }
    }

    fn table(&self, session: SessionId, schema: &str, table: &str) -> Option<&Table> {
        let tree = self.open.iter().find(|o| o.session == session);
        let Some(Load::Ready(tree)) = tree.map(|o| &o.schema) else {
            return None;
        };
        tree.tables()
            .find(|(s, t)| *s == schema && t.name == table)
            .map(|(_, t)| t)
    }

    /// The columns of a table, for its unfolded row and its tooltip.
    pub fn table_columns(&self, session: SessionId, schema: &str, table: &str) -> Vec<ColumnRow> {
        self.table(session, schema, table)
            .map_or_else(Vec::new, column_rows)
    }

    /// Whether a table is unfolded to its columns.
    pub fn is_table_expanded(&self, session: SessionId, schema: &str, table: &str) -> bool {
        let key = ExplorerKey::Table(session, schema.to_owned(), table.to_owned());
        self.is_explorer_expanded(&key, false)
    }

    /// The user folded or unfolded a row.
    pub fn set_explorer_expanded(&mut self, key: &ExplorerKey, expanded: bool) {
        self.explorer_expansion.insert(key.clone(), expanded);
        if expanded && let ExplorerKey::Database(connection, database) = key {
            self.expand_database(*connection, database);
        }
    }

    /// A click or Enter on a row.
    pub fn activate_explorer(&mut self, item: &ExplorerItem) {
        match &item.key {
            ExplorerKey::Instance(id) if !self.open.iter().any(|o| o.connection == *id) => {
                self.connect(*id);
            }
            ExplorerKey::Table(session, schema, table) => {
                self.open_table(*session, schema, table);
            }
            ExplorerKey::Note(under) if item.kind == ExplorerKind::Link => {
                // "Retry" is noted under the error, "Open" under the database itself.
                let (under, retry) = match under.as_ref() {
                    ExplorerKey::Note(database) => (database.as_ref(), true),
                    database => (database, false),
                };
                if let ExplorerKey::Database(connection, database) = under {
                    if retry {
                        self.refresh_database(*connection, database);
                    } else {
                        self.open_database(*connection, database);
                    }
                }
            }
            key if item.expandable => self.set_explorer_expanded(key, !item.expanded),
            _ => {}
        }
    }

    /// The menu of a row.
    pub fn explorer_menu(&self, key: &ExplorerKey) -> Vec<MenuEntry> {
        match key {
            ExplorerKey::Instance(id) => {
                let id = *id;
                let Some(profile) = self.connections.iter().find(|c| c.id == id) else {
                    return Vec::new();
                };
                let mut entries = match self.open.iter().find(|o| o.connection == id) {
                    Some(o) => vec![
                        entry("New query", ExplorerCommand::NewQuery(o.session)),
                        entry("Refresh schema", ExplorerCommand::Refresh(id)),
                        entry("Disconnect", ExplorerCommand::Disconnect(o.session)),
                    ],
                    None => vec![MenuEntry {
                        enabled: !self.connecting.contains(&id),
                        ..entry("Connect", ExplorerCommand::Connect(id))
                    }],
                };
                if self.features.backup {
                    if let Some(o) = self.open.iter().find(|o| o.connection == id) {
                        entries.push(entry(
                            "Back up...",
                            ExplorerCommand::Backup(o.connection, None),
                        ));
                    }
                    entries.push(entry(
                        "Restore a backup...",
                        ExplorerCommand::Restore(id, None),
                    ));
                }
                if profile.declared() {
                    entries.push(MenuEntry {
                        label: DECLARED.into(),
                        command: None,
                        enabled: false,
                    });
                } else {
                    entries.push(entry("Edit...", ExplorerCommand::Edit(id)));
                    entries.push(entry("Delete", ExplorerCommand::Delete(id)));
                }
                entries
            }
            ExplorerKey::Database(connection, database) => {
                let (connection, db) = (*connection, database.clone());
                let Some(system) = self.explorer_databases(connection).and_then(|nodes| {
                    nodes
                        .iter()
                        .find(|n| n.name == db && n.accessible)
                        .map(|n| n.system)
                }) else {
                    return Vec::new();
                };
                let mut entries = vec![
                    entry(
                        "New query here",
                        ExplorerCommand::NewQueryIn(connection, db.clone()),
                    ),
                    entry(
                        "Refresh",
                        ExplorerCommand::RefreshDatabase(connection, db.clone()),
                    ),
                    MenuEntry {
                        enabled: self.can_close_database(connection, &db),
                        ..entry(
                            "Close",
                            ExplorerCommand::CloseDatabase(connection, db.clone()),
                        )
                    },
                ];
                if self.features.backup {
                    entries.push(entry(
                        "Back up...",
                        ExplorerCommand::Backup(connection, Some(db.clone())),
                    ));
                    if !system {
                        entries.push(entry(
                            "Restore into...",
                            ExplorerCommand::Restore(connection, Some(db)),
                        ));
                    }
                }
                entries
            }
            ExplorerKey::Table(session, schema, table) => {
                let what = || (*session, schema.clone(), table.clone());
                let (s, sc, t) = what();
                let mut entries = vec![entry(
                    "Open in the editor",
                    ExplorerCommand::OpenTable(s, sc, t),
                )];
                if self.features.export {
                    let n = self.export_table_count(*session, schema, table);
                    let label: Cow<'static, str> = if n > 1 {
                        format!("Export {n} tables...").into()
                    } else {
                        "Export...".into()
                    };
                    let (s, sc, t) = what();
                    entries.push(entry(label, ExplorerCommand::ExportTable(s, sc, t)));
                    let pick = if self.is_picked(*session, schema, table) {
                        "Remove from the export selection"
                    } else {
                        "Select for export"
                    };
                    let (s, sc, t) = what();
                    entries.push(entry(pick, ExplorerCommand::PickTable(s, sc, t)));
                }
                entries
            }
            _ => Vec::new(),
        }
    }

    pub fn run_explorer(&mut self, command: ExplorerCommand) {
        match command {
            ExplorerCommand::Connect(id) => self.connect(id),
            ExplorerCommand::Disconnect(session) => self.disconnect(session),
            ExplorerCommand::NewQuery(session) => {
                self.new_tab(session);
            }
            ExplorerCommand::Refresh(id) => self.refresh_connection(id),
            ExplorerCommand::Edit(id) => self.edit_connection(id),
            ExplorerCommand::Delete(id) => self.request_delete_connection(id),
            ExplorerCommand::NewQueryIn(connection, db) => {
                self.new_query_in(connection, &db);
            }
            ExplorerCommand::RefreshDatabase(connection, db) => {
                self.refresh_database(connection, &db);
            }
            ExplorerCommand::CloseDatabase(connection, db) => {
                self.close_database(connection, &db);
            }
            ExplorerCommand::OpenTable(session, schema, table) => {
                self.open_table(session, &schema, &table);
            }
            ExplorerCommand::ExportTable(session, schema, table) => {
                self.export_tables(session, &schema, &table);
            }
            ExplorerCommand::PickTable(session, schema, table) => {
                self.toggle_picked_table(session, &schema, &table);
            }
            ExplorerCommand::Backup(connection, db) => {
                self.open_backup_dialog(Some(connection), db.as_deref());
            }
            ExplorerCommand::Restore(connection, db) => {
                self.open_restore_dialog(Some(connection), db.as_deref());
            }
        }
    }
}
