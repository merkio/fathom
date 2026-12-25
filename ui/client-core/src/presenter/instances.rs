//! The "Database instances" dialog: pick which databases of each instance the explorer shows.
//!
//! Hiding a database only changes the explorer; it never disconnects or alters anything.

use std::collections::BTreeSet;

use domain::{ConnectionId, DatabaseModel};

use super::{Load, Presenter};
use crate::bridge::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InstanceTab {
    #[default]
    Databases,
    Connection,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstancesState {
    pub selected: Option<ConnectionId>,
    pub tab: InstanceTab,
    pub search: String,
    /// The databases ticked in the dialog (not saved until "Save visibility").
    pub checked: BTreeSet<String>,
}

/// A database of an open instance, for the checklist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseRow {
    pub name: String,
    pub tables: usize,
    /// `tables` is known (a database that is not open cannot be counted).
    pub counted: bool,
}

impl Presenter {
    pub fn open_instances(&mut self, select: Option<ConnectionId>) {
        let first = select.or_else(|| self.connections.first().map(|c| c.id));
        self.instances = Some(InstancesState::default());
        if let Some(id) = first {
            self.select_instance(id);
        }
    }

    pub fn close_instances(&mut self) {
        self.instances = None;
    }

    pub fn select_instance(&mut self, id: ConnectionId) {
        let checked = self.initial_checked(id);
        if let Some(state) = self.instances.as_mut() {
            state.selected = Some(id);
            state.search.clear();
            state.checked = checked;
        }
    }

    /// The saved choice that applies, if any. On engines with isolated databases, older versions
    /// saved schema names here: when none of the saved names is a database of the server, nothing
    /// counts as chosen. An explicitly empty choice stays empty.
    fn choice(&self, id: ConnectionId) -> Option<&Vec<String>> {
        let saved = self.visibility.get(&id)?;
        if !saved.is_empty()
            && self.model_of(id) == DatabaseModel::Isolated
            && let Some(listed) = self.databases.get(&id)
            && !listed.iter().any(|d| saved.contains(&d.name))
        {
            return None;
        }
        Some(saved)
    }

    /// What starts ticked: the saved choice, or everything when nothing was chosen yet.
    pub(super) fn initial_checked(&self, id: ConnectionId) -> BTreeSet<String> {
        match self.choice(id) {
            Some(saved) => saved.iter().cloned().collect(),
            None => self.databases_of(id).into_iter().map(|d| d.name).collect(),
        }
    }

    /// The databases of an open instance that the dialog lets the user choose from: the server's
    /// user databases, or the loaded schemas of a single-database engine.
    pub fn databases_of(&self, id: ConnectionId) -> Vec<DatabaseRow> {
        let sessions = || self.open.iter().filter(move |o| o.connection == id);
        let model = self.model_of(id);
        if model != DatabaseModel::Single
            && let Some(listed) = self.databases.get(&id)
        {
            // A shared engine's tree omits empty databases.
            let empty = model == DatabaseModel::Shared
                && sessions().any(|o| matches!(o.schema, Load::Ready(_)));
            return listed
                .iter()
                .filter(|d| d.accessible && !d.system)
                .map(|d| {
                    let tables = sessions().find_map(|o| match &o.schema {
                        // A session of an isolated engine only knows its own database.
                        Load::Ready(tree) if model == DatabaseModel::Isolated => {
                            (o.database.as_ref() == Some(&d.name)).then(|| tree.tables().count())
                        }
                        Load::Ready(tree) => tree
                            .catalogs
                            .iter()
                            .flat_map(|c| &c.schemas)
                            .find(|s| s.name == d.name)
                            .map(|s| s.tables.len()),
                        _ => None,
                    });
                    DatabaseRow {
                        name: d.name.clone(),
                        tables: tables.unwrap_or(0),
                        counted: tables.is_some() || empty,
                    }
                })
                .collect();
        }
        // An isolated engine's choice is between databases, never one session's schemas.
        if model == DatabaseModel::Isolated {
            return Vec::new();
        }
        let Some(Load::Ready(tree)) = sessions().next().map(|o| &o.schema) else {
            return Vec::new();
        };
        tree.catalogs
            .iter()
            .flat_map(|c| &c.schemas)
            .map(|s| DatabaseRow {
                name: s.name.clone(),
                tables: s.tables.len(),
                counted: true,
            })
            .collect()
    }

    /// All databases of the instance selected in the dialog.
    pub fn databases_of_selected(&self) -> Vec<DatabaseRow> {
        self.instances
            .as_ref()
            .and_then(|s| s.selected)
            .map(|id| self.databases_of(id))
            .unwrap_or_default()
    }

    /// The checklist rows that match the dialog's search box.
    pub fn visible_database_rows(&self) -> Vec<DatabaseRow> {
        let Some(state) = &self.instances else {
            return Vec::new();
        };
        let Some(id) = state.selected else {
            return Vec::new();
        };
        let needle = state.search.trim().to_lowercase();
        self.databases_of(id)
            .into_iter()
            .filter(|d| needle.is_empty() || d.name.to_lowercase().contains(&needle))
            .collect()
    }

    pub fn toggle_database(&mut self, name: &str) {
        if let Some(state) = self.instances.as_mut()
            && !state.checked.remove(name)
        {
            state.checked.insert(name.to_owned());
        }
    }

    /// Ticks every database that matches the search.
    pub fn select_all_databases(&mut self) {
        let names: Vec<String> = self
            .visible_database_rows()
            .into_iter()
            .map(|d| d.name)
            .collect();
        if let Some(state) = self.instances.as_mut() {
            state.checked.extend(names);
        }
    }

    /// Reloads the database list of the selected instance (when it is open).
    pub fn refresh_instance_databases(&mut self) {
        let session = self
            .instances
            .as_ref()
            .and_then(|s| s.selected)
            .and_then(|id| self.open.iter().find(|o| o.connection == id))
            .map(|o| o.session);
        if let Some(session) = session {
            self.refresh_schema(session);
            self.load_databases(session);
        }
    }

    /// Saves the ticked databases for the selected instance and closes the dialog.
    pub fn save_visibility(&mut self) {
        let Some(state) = self.instances.take() else {
            return;
        };
        let Some(id) = state.selected else {
            return;
        };
        // Keep the server's order, and keep ticks for databases that are not listed right now
        // (an instance that is not connected cannot list them).
        let listed: Vec<String> = self.databases_of(id).into_iter().map(|d| d.name).collect();
        let mut visible: Vec<String> = listed
            .iter()
            .filter(|n| state.checked.contains(*n))
            .cloned()
            .collect();
        visible.extend(
            state
                .checked
                .iter()
                .filter(|n| !listed.contains(*n))
                .cloned(),
        );
        self.visibility.insert(id, visible.clone());
        self.outbox.push(Command::SaveVisibility {
            connection: id,
            visible,
        });
    }

    /// A database Fathom has just made (a restore into a new one) joins the saved choice, or
    /// the explorer would hide what the user asked for. Called while the list is still the one
    /// from before, so a database that was there keeps the choice made about it. An explicitly
    /// empty choice hides everything and stays.
    pub(super) fn show_new_database(&mut self, connection: ConnectionId, database: &str) {
        let is_new = self
            .databases
            .get(&connection)
            .is_some_and(|listed| !listed.iter().any(|d| d.name == database));
        let Some(mut visible) = self.visibility.get(&connection).cloned() else {
            return;
        };
        if !is_new || visible.is_empty() || visible.iter().any(|n| n == database) {
            return;
        }
        visible.push(database.to_owned());
        self.visibility.insert(connection, visible.clone());
        self.outbox.push(Command::SaveVisibility {
            connection,
            visible,
        });
    }

    /// Whether the explorer shows `database` of `connection`.
    pub fn is_database_visible(&self, connection: ConnectionId, database: &str) -> bool {
        self.choice(connection)
            .is_none_or(|v| v.iter().any(|n| n == database))
    }

    /// How many databases of an open instance are shown, and how many there are.
    pub fn shown_databases(&self, connection: ConnectionId) -> Option<(usize, usize)> {
        let all = self.databases_of(connection);
        if all.is_empty() {
            return None;
        }
        let shown = all
            .iter()
            .filter(|d| self.is_database_visible(connection, &d.name))
            .count();
        Some((shown, all.len()))
    }
}
