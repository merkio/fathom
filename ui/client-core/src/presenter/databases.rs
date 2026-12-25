//! The databases of a server: which one each tab is in, switching, the default, and the
//! explorer's list.
//!
//! There is one session per (connection, database), opened when first needed. A tab only ever
//! runs SQL in a session whose database is the one the tab shows.

use domain::{DatabaseInfo, DatabaseList, Schema};
use sql_tools::{use_database, uses_database};

use super::*;

/// Where one database of the explorer stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DatabaseState {
    /// Not open; expanding it opens it.
    Closed,
    Opening,
    /// Open, its schema still loading.
    Loading,
    Failed(String),
    Ready,
}

/// One database under an instance in the explorer.
#[derive(Debug)]
pub struct DatabaseNode<'a> {
    pub name: String,
    pub system: bool,
    pub accessible: bool,
    pub state: DatabaseState,
    /// The session its tables are opened in, when `Ready`.
    pub session: Option<SessionId>,
    /// It has a session of its own that may be closed.
    pub closable: bool,
    /// Isolated engines: the database's schemas. Shared engines: the database itself, or
    /// nothing when it is empty.
    pub schemas: Vec<&'a Schema>,
}

fn schemas_of(tree: &SchemaTree) -> impl Iterator<Item = &Schema> {
    tree.catalogs.iter().flat_map(|c| &c.schemas)
}

impl Presenter {
    pub(super) fn dialect_of(&self, kind: &DriverKind) -> Dialect {
        self.dialects
            .iter()
            .find(|(k, _)| k == kind)
            .map_or(Dialect::ANSI, |(_, d)| *d)
    }

    /// How the databases of a connection relate to its sessions.
    pub fn model_of(&self, connection: ConnectionId) -> DatabaseModel {
        if let Some(open) = self.open.iter().find(|o| o.connection == connection) {
            return open.dialect.databases;
        }
        self.connections
            .iter()
            .find(|p| p.id == connection)
            .map_or(DatabaseModel::Single, |p| {
                self.dialect_of(&p.driver_kind).databases
            })
    }

    /// The first session of a connection that is in `database`.
    fn session_in(&self, connection: ConnectionId, database: &str) -> Option<SessionId> {
        self.open
            .iter()
            .find(|o| o.connection == connection && o.database.as_deref() == Some(database))
            .map(|o| o.session)
    }

    pub(super) fn load_databases(&mut self, session: SessionId) {
        if let Some(open) = self.open.iter_mut().find(|o| o.session == session) {
            open.lists_in_flight += 1;
            self.outbox.push(Command::LoadDatabases(session));
        }
    }

    /// Opens a database of a connected server, unless it is open or on its way.
    pub fn open_database(&mut self, connection: ConnectionId, database: &str) {
        if self.closing.contains(&connection)
            || !self.open.iter().any(|o| o.connection == connection)
            || self.session_in(connection, database).is_some()
        {
            return;
        }
        let key = (connection, database.to_owned());
        self.open_errors.remove(&key);
        if self.opening.insert(key) {
            self.outbox.push(Command::OpenDatabase {
                connection,
                database: database.to_owned(),
            });
        }
    }

    /// Gets a session for a tab that has none (a restored tab, or one whose database was
    /// closed): the one already in its database, or a new one.
    pub(super) fn open_tab_database(&mut self, id: TabId) {
        let Some(tab) = self.tabs.iter().find(|t| t.id == id) else {
            return;
        };
        let (None, None, Some(database)) = (tab.session, &tab.switching, tab.database.clone())
        else {
            return;
        };
        let connection = tab.connection;
        if let Some(session) = self.session_in(connection, &database) {
            self.attach(id, session);
            return;
        }
        // A session that has not said yet which database it is in may be the one.
        let unknown = self
            .open
            .iter()
            .any(|o| o.connection == connection && o.database.is_none() && o.lists_in_flight > 0);
        if !unknown {
            self.open_database(connection, &database);
        }
    }

    /// Puts a tab in a session. In another database, the old result and staged edits are gone.
    fn attach(&mut self, id: TabId, session: SessionId) {
        let Some(database) = self
            .open
            .iter()
            .find(|o| o.session == session)
            .map(|o| o.database.clone())
        else {
            return;
        };
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return;
        };
        if tab.database != database {
            tab.state = TabState::Idle;
            tab.result_revision += 1;
            tab.executed.clear();
            tab.ran_in = None;
            tab.grid = GridState::default();
            tab.completion = CompletionState::default();
        }
        tab.session = Some(session);
        tab.database = database;
        tab.switching = None;
    }

    pub(super) fn is_switching(&self, id: TabId) -> bool {
        self.tabs
            .iter()
            .any(|t| t.id == id && t.switching.is_some())
    }

    /// The session a statement of this tab may run in now. Otherwise says why not (and opens
    /// the tab's database when that is what is missing).
    pub(super) fn runnable_session(&mut self, id: TabId) -> Option<SessionId> {
        let tab = self.tabs.iter().find(|t| t.id == id)?;
        if let Some(database) = &tab.switching {
            self.status_info(format!("Still opening `{database}`; nothing was run."));
            return None;
        }
        let Some(session) = tab.session else {
            let database = tab.database.clone().unwrap_or_default();
            self.open_tab_database(id);
            // Attaching may have been all it took.
            let attached = self.tabs.iter().find(|t| t.id == id)?.session;
            if attached.is_none() {
                self.status_info(format!("Opening `{database}`; run again when it is open."));
            }
            return attached;
        };
        let open = self.open.iter().find(|o| o.session == session)?;
        if open.use_pending {
            let (idle, asked) = (!self.is_busy(session), open.lists_in_flight > 0);
            if idle && !asked {
                self.load_databases(session);
            }
            self.status_info(
                "Waiting to learn which database this session is in; nothing was run.",
            );
            return None;
        }
        Some(session)
    }

    /// Whether a statement is running in the session.
    fn is_busy(&self, session: SessionId) -> bool {
        self.tabs
            .iter()
            .any(|t| t.session == Some(session) && matches!(t.state, TabState::Running))
    }

    /// Handles `USE` before a run on a shared engine, where tabs share a session. A lone
    /// `USE name` switches the tab instead. Returns whether the SQL should be run.
    pub(super) fn prepare_use(&mut self, id: TabId, session: SessionId, text: &str) -> bool {
        let Some(dialect) = self
            .open
            .iter()
            .find(|o| o.session == session)
            .map(|o| o.dialect)
        else {
            return false;
        };
        if dialect.databases != DatabaseModel::Shared {
            return true;
        }
        if let Some(database) = use_database(text, &dialect) {
            self.switch_database(id, &database);
            return false;
        }
        if uses_database(text, &dialect) {
            // It would move the session under another tab's running statement.
            if self.is_busy(session) {
                self.status_info("Wait for the other query of this session, then run the USE.");
                return false;
            }
            if let Some(open) = self.open.iter_mut().find(|o| o.session == session) {
                open.use_pending = true;
            }
        }
        true
    }

    /// Moves a tab to another database of its server. Asks first when row edits are staged.
    pub fn switch_database(&mut self, id: TabId, database: &str) {
        self.request_switch(id, database, false);
    }

    fn request_switch(&mut self, id: TabId, database: &str, confirmed: bool) {
        let Some(tab) = self.tabs.iter().find(|t| t.id == id) else {
            return;
        };
        let connection = tab.connection;
        if self.model_of(connection) == DatabaseModel::Single {
            return;
        }
        if matches!(tab.state, TabState::Running) || tab.grid.applying {
            self.error("Wait for the query to finish before switching databases.".into());
            return;
        }
        if tab.session.is_some() && tab.database.as_deref() == Some(database) {
            // Already there: this takes back a switch still on its way.
            if let Some(t) = self.tab_mut(id) {
                t.switching = None;
            }
            self.status_info(format!("Already in `{database}`"));
            return;
        }
        if tab.grid.has_pending() && !confirmed {
            self.confirm_switch = Some((id, database.to_owned()));
            return;
        }
        match self.session_in(connection, database) {
            Some(session) => self.attach(id, session),
            None => {
                if let Some(t) = self.tab_mut(id) {
                    t.switching = Some(database.to_owned());
                }
                self.open_database(connection, database);
            }
        }
    }

    /// The user agreed to drop the staged edits.
    pub fn confirm_database_switch(&mut self) {
        if let Some((id, database)) = self.confirm_switch.take() {
            self.request_switch(id, &database, true);
        }
    }

    pub fn cancel_database_switch(&mut self) {
        self.confirm_switch = None;
    }

    pub(super) fn on_database_opened(
        &mut self,
        connection: ConnectionId,
        database: String,
        result: Result<SessionId, String>,
    ) {
        if !self.opening.remove(&(connection, database.clone())) {
            // The connection was closed meanwhile.
            if let Ok(session) = result {
                self.outbox.push(Command::Disconnect(session));
            }
            return;
        }
        let session = match result {
            Ok(session) => session,
            Err(e) => {
                for t in &mut self.tabs {
                    if t.connection == connection && t.switching.as_deref() == Some(&database) {
                        t.switching = None;
                    }
                }
                self.open_errors
                    .insert((connection, database.clone()), e.clone());
                self.error(format!("Could not open `{database}`: {e}"));
                return;
            }
        };
        let Some(primary) = self.open.iter().find(|o| o.connection == connection) else {
            self.outbox.push(Command::Disconnect(session));
            return;
        };
        let (name, dialect) = (primary.name.clone(), primary.dialect);
        self.open.push(OpenConnection {
            session,
            connection,
            name,
            dialect,
            schema: Load::Loading,
            database: Some(database.clone()),
            lists_in_flight: 0,
            use_pending: false,
            engine: Engine::new(None, dialect),
            temporary_tables: Vec::new(),
        });
        self.outbox.push(Command::LoadSchema(session));
        self.load_databases(session);
        let waiting: Vec<TabId> = self
            .tabs
            .iter()
            .filter(|t| t.connection == connection)
            .filter(|t| match &t.switching {
                Some(target) => *target == database,
                None => t.session.is_none() && t.database.as_deref() == Some(&database),
            })
            .map(|t| t.id)
            .collect();
        for id in waiting {
            self.attach(id, session);
        }
    }

    pub(super) fn on_databases(
        &mut self,
        session: SessionId,
        result: Result<DatabaseList, String>,
    ) {
        let busy = self.is_busy(session);
        let Some(open) = self.open.iter_mut().find(|o| o.session == session) else {
            return;
        };
        open.lists_in_flight = open.lists_in_flight.saturating_sub(1);
        let connection = open.connection;
        let single = open.dialect.databases == DatabaseModel::Single;
        match result {
            Ok(list) => {
                if !single {
                    open.database = list.current;
                    // Only an answer asked for after the script finished settles it.
                    if open.lists_in_flight == 0 && !busy {
                        open.use_pending = false;
                    }
                    let database = open.database.clone();
                    for t in &mut self.tabs {
                        if t.session == Some(session) {
                            t.database = database.clone();
                        }
                    }
                }
                let first = self.databases.insert(connection, list.databases).is_none();
                if first {
                    self.tick_unlisted_instance(connection);
                }
                self.retick_instances(connection);
            }
            Err(e) => self.error(format!("Could not list the databases: {e}")),
        }
        // Restored tabs waiting to learn which database this session is in.
        let detached: Vec<TabId> = self
            .tabs
            .iter()
            .filter(|t| t.connection == connection && t.session.is_none())
            // A switch the user asked for decides where those go.
            .filter(|t| t.switching.is_none())
            .map(|t| t.id)
            .collect();
        for id in detached {
            let database = self
                .tabs
                .iter()
                .find(|t| t.id == id)
                .and_then(|t| t.database.clone());
            if let Some(session) = database.and_then(|d| self.session_in(connection, &d)) {
                self.attach(id, session);
            } else if self.selected == Some(id) {
                self.open_tab_database(id);
            }
        }
    }

    /// The dialog opened while there was nothing to list yet (right after "Connect & choose
    /// databases"): now that there is, tick what would have been ticked.
    pub(super) fn tick_unlisted_instance(&mut self, connection: ConnectionId) {
        if self
            .instances
            .as_ref()
            .is_some_and(|s| s.selected == Some(connection) && s.checked.is_empty())
        {
            let checked = self.initial_checked(connection);
            if let Some(state) = self.instances.as_mut() {
                state.checked = checked;
            }
        }
    }

    /// The dialog opened before the list arrived, ticking a saved choice that turns out not to
    /// apply (schema names from an older version): tick everything, unless the user has changed
    /// the ticks meanwhile.
    fn retick_instances(&mut self, connection: ConnectionId) {
        let untouched = self.visibility.get(&connection).is_some_and(|saved| {
            self.instances.as_ref().is_some_and(|s| {
                s.selected == Some(connection)
                    && !saved.is_empty()
                    && s.checked == saved.iter().cloned().collect()
            })
        });
        if untouched && self.model_of(connection) == DatabaseModel::Isolated {
            let checked = self.initial_checked(connection);
            if let Some(state) = self.instances.as_mut() {
                state.checked = checked;
            }
        }
    }

    /// The databases a tab can switch to. System and inaccessible ones only when
    /// `prefs.all_databases` is on. Empty for single-database engines.
    pub fn databases_for_tab(&self, id: TabId) -> Vec<DatabaseInfo> {
        let Some(tab) = self.tabs.iter().find(|t| t.id == id) else {
            return Vec::new();
        };
        if self.model_of(tab.connection) == DatabaseModel::Single {
            return Vec::new();
        }
        self.databases
            .get(&tab.connection)
            .into_iter()
            .flatten()
            .filter(|d| self.prefs.all_databases || (d.accessible && !d.system))
            .cloned()
            .collect()
    }

    /// Whether "Set as default" makes sense for the tab: its engine has databases to choose
    /// from and it is in one that is not the default already.
    pub fn can_set_default(&self, id: TabId) -> bool {
        self.tabs.iter().find(|t| t.id == id).is_some_and(|t| {
            self.model_of(t.connection) != DatabaseModel::Single
                && t.database.is_some()
                && self
                    .connections
                    .iter()
                    .any(|p| p.id == t.connection && !p.declared() && p.database != t.database)
        })
    }

    /// Makes the tab's database the one its connection starts in.
    pub fn set_default_database(&mut self, id: TabId) {
        if !self.can_set_default(id) {
            return;
        }
        if let Some(t) = self.tabs.iter().find(|t| t.id == id)
            && let Some(database) = t.database.clone()
        {
            self.outbox.push(Command::SetDefaultDatabase {
                connection: t.connection,
                database,
            });
        }
    }

    pub(super) fn on_default_saved(&mut self, result: Result<ConnectionProfile, String>) {
        match result {
            Ok(profile) => {
                self.status_info(format!(
                    "`{}` now starts in `{}`",
                    profile.name,
                    profile.database.as_deref().unwrap_or_default()
                ));
                if let Some(p) = self.connections.iter_mut().find(|p| p.id == profile.id) {
                    *p = profile;
                }
            }
            Err(e) => self.error(format!("Could not save the default database: {e}")),
        }
    }

    /// "New query here": a tab in the database, opening it if needed.
    pub fn new_query_in(&mut self, connection: ConnectionId, database: &str) -> Option<TabId> {
        match self.session_in(connection, database) {
            Some(session) => self.new_tab(session),
            None => self.push_tab(connection, None, Some(database.to_owned())),
        }
    }

    /// Reloads one database (or retries opening it).
    pub fn refresh_database(&mut self, connection: ConnectionId, database: &str) {
        let shared = self.model_of(connection) == DatabaseModel::Shared;
        let session = self.session_in(connection, database).or_else(|| {
            self.open
                .iter()
                .find(|o| shared && o.connection == connection)
                .map(|o| o.session)
        });
        match session {
            Some(session) => {
                self.refresh_schema(session);
                self.load_databases(session);
            }
            None => self.open_database(connection, database),
        }
    }

    /// Whether the database has a session that can be closed without disconnecting the server.
    pub fn can_close_database(&self, connection: ConnectionId, database: &str) -> bool {
        let mine = |o: &&OpenConnection| o.connection == connection;
        self.session_in(connection, database).is_some()
            && self
                .open
                .iter()
                .filter(mine)
                .any(|o| o.database.as_deref() != Some(database))
    }

    /// Closes the sessions of one database. Its tabs stay and reopen it when used.
    pub fn close_database(&mut self, connection: ConnectionId, database: &str) {
        if !self.can_close_database(connection, database) {
            return;
        }
        let sessions: Vec<SessionId> = self
            .open
            .iter()
            .filter(|o| o.connection == connection && o.database.as_deref() == Some(database))
            .map(|o| o.session)
            .collect();
        let in_use = self.tabs.iter().any(|t| {
            t.session.is_some_and(|s| sessions.contains(&s))
                && (matches!(t.state, TabState::Running) || t.grid.applying || t.grid.has_pending())
        });
        if in_use {
            self.error(format!(
                "A tab in `{database}` has a running query or staged edits; finish those first."
            ));
            return;
        }
        for t in &mut self.tabs {
            if t.session.is_some_and(|s| sessions.contains(&s)) {
                t.session = None;
                t.grid = GridState::default();
            }
        }
        self.open.retain(|o| !sessions.contains(&o.session));
        self.outbox
            .extend(sessions.into_iter().map(Command::Disconnect));
    }

    /// Shows or hides system and inaccessible databases.
    pub fn toggle_all_databases(&mut self) {
        self.prefs.all_databases = !self.prefs.all_databases;
        self.save_prefs();
    }

    /// The databases under an open instance, or `None` when the explorer shows schemas
    /// directly (single-database engines, or the list is not known).
    pub fn explorer_databases(&self, connection: ConnectionId) -> Option<Vec<DatabaseNode<'_>>> {
        let model = self.model_of(connection);
        if model == DatabaseModel::Single {
            return None;
        }
        let listed = self.databases.get(&connection)?;
        // An explicitly empty choice hides everything, system databases included.
        let hide_all = self.visibility.get(&connection).is_some_and(Vec::is_empty);
        Some(
            listed
                .iter()
                .filter(|d| {
                    if d.system || !d.accessible {
                        self.prefs.all_databases && !hide_all
                    } else {
                        self.is_database_visible(connection, &d.name)
                    }
                })
                .map(|d| self.database_node(connection, model, d))
                .collect(),
        )
    }

    fn database_node(
        &self,
        connection: ConnectionId,
        model: DatabaseModel,
        info: &DatabaseInfo,
    ) -> DatabaseNode<'_> {
        let sessions = || self.open.iter().filter(move |o| o.connection == connection);
        let own = sessions().find(|o| o.database.as_deref() == Some(&info.name));
        let mut node = DatabaseNode {
            name: info.name.clone(),
            system: info.system,
            accessible: info.accessible,
            state: DatabaseState::Closed,
            session: own.map(|o| o.session),
            closable: self.can_close_database(connection, &info.name),
            schemas: Vec::new(),
        };
        let key = (connection, info.name.clone());
        let pending = |node: &mut DatabaseNode<'_>| {
            if self.opening.contains(&key) {
                node.state = DatabaseState::Opening;
            } else if let Some(e) = self.open_errors.get(&key) {
                node.state = DatabaseState::Failed(e.clone());
            }
        };
        if model == DatabaseModel::Isolated {
            match own.map(|o| &o.schema) {
                Some(Load::Loading) => node.state = DatabaseState::Loading,
                Some(Load::Failed(e)) => node.state = DatabaseState::Failed(e.clone()),
                Some(Load::Ready(tree)) => {
                    node.state = DatabaseState::Ready;
                    node.schemas = schemas_of(tree).collect();
                }
                None => pending(&mut node),
            }
            return node;
        }
        // Shared: any session reads every user database. Prefer the selected tab's, so opening
        // a table stays where the user is.
        let current = self.selected_tab().and_then(|t| t.session);
        let mut ordered: Vec<&OpenConnection> = sessions().collect();
        ordered.sort_by_key(|o| {
            (
                o.database.as_deref() != Some(&info.name),
                Some(o.session) != current,
            )
        });
        let found = ordered.iter().find_map(|o| match &o.schema {
            Load::Ready(tree) => schemas_of(tree)
                .find(|s| s.name == info.name)
                .map(|s| (o.session, s)),
            _ => None,
        });
        if let Some((session, schema)) = found {
            node.state = DatabaseState::Ready;
            node.session = Some(session);
            node.schemas = vec![schema];
            return node;
        }
        // Not in any tree: empty, or a system database that only its own session reads.
        let readers: Vec<_> = ordered
            .iter()
            .filter(|o| !info.system || o.database.as_deref() == Some(&info.name))
            .collect();
        if let Some(o) = readers.iter().find(|o| matches!(o.schema, Load::Ready(_))) {
            node.state = DatabaseState::Ready;
            node.session = Some(o.session);
        } else if readers.iter().any(|o| matches!(o.schema, Load::Loading)) {
            node.state = DatabaseState::Loading;
        } else if let Some(e) = readers.iter().find_map(|o| match &o.schema {
            Load::Failed(e) => Some(e),
            _ => None,
        }) {
            node.state = DatabaseState::Failed(e.clone());
        } else {
            pending(&mut node);
        }
        node
    }
}
