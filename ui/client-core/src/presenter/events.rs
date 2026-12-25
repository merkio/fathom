//! Events from the backend: how each one changes the state.

use super::*;

impl Presenter {
    pub fn handle(&mut self, event: Event) {
        // Any event may change what completion knows (schema, database, history, ...).
        self.completion_generation += 1;
        match event {
            Event::Jobs(jobs) => self.on_jobs(jobs),
            Event::ConnectionProblems(problems) => {
                if problems != self.connection_problems {
                    self.status = Some(Status::Error(problems.join("\n")));
                }
                self.connection_problems = problems;
            }
            Event::ExportStarted { job, holds_session } => {
                self.on_export_started(job, holds_session);
            }
            Event::ExportProgress { job, rows, bytes } => {
                self.on_export_progress(job, rows, bytes);
            }
            Event::ExportFinished { job, outcome } => self.on_export_finished(job, outcome),
            Event::BackupOptions {
                connection,
                database,
                result,
            } => self.on_backup_options(connection, &database, result),
            Event::JobRunning { job } => self.on_job_running(job),
            Event::JobProgress {
                job,
                phase,
                bytes,
                total,
            } => self.on_job_progress(job, phase, bytes, total),
            Event::BackupFinished { job, outcome } => self.on_backup_finished(job, outcome),
            Event::RestoreFinished {
                job,
                connection,
                database,
                outcome,
            } => self.on_restore_finished(job, connection, &database, outcome),
            Event::SessionsReopened { database, sessions } => {
                self.on_sessions_reopened(&database, &sessions);
            }
            Event::SessionClosed(session) => self.on_session_closed(session),
            Event::Backups {
                destination,
                result,
            } => self.on_backups(&destination, result),
            Event::RestoreChecked { request, result } => {
                self.on_restore_checked(&request, result);
            }
            Event::BackupDeleted { result, .. } => self.on_backup_deleted(result),
            Event::BackupHistory(result) => self.on_backup_history(result),
            Event::ScriptSaved(result) => self.on_script_saved(result),
            Event::Scripts {
                destination,
                result,
            } => self.on_scripts(&destination, result),
            Event::ScriptOpened {
                destination,
                path,
                result,
            } => self.on_script_opened(&destination, &path, result),
            Event::ScriptDeleted {
                destination,
                path,
                result,
            } => self.on_script_deleted(&destination, &path, result),
            Event::SavedQueries(result) => self.on_saved_queries(result),
            Event::QuerySaved { tab, result } => self.on_query_saved(tab, result),
            Event::Destinations {
                items,
                problems,
                kinds,
            } => self.on_destinations(items, problems, kinds),
            Event::StorageSaved(result) => self.on_storage_saved(result),
            Event::DestinationTested { name, result } if name.is_empty() => {
                if let Some(form) = self.storage_form.as_mut() {
                    form.test = Some(match result {
                        Ok(()) => TestState::Ok,
                        Err(e) => TestState::Failed(e),
                    });
                }
            }
            Event::DestinationTested { name, result } => {
                self.destination_tests.insert(
                    name,
                    match result {
                        Ok(()) => TestState::Ok,
                        Err(e) => TestState::Failed(e),
                    },
                );
            }
            Event::InlineText { id, completion } => {
                self.inline
                    .on_text(id, completion.suggestion.text, completion.safety);
            }
            Event::InlineDone { id, error } => self.inline.on_done(id, error),
            Event::InlineSettings(Ok(settings)) => {
                if let Some(provider) = settings.provider.clone() {
                    self.outbox.push(Command::ListModels(provider));
                }
                self.inline.settings = settings;
            }
            Event::InlineSettings(Err(e)) => {
                self.error(format!("Could not load inline settings: {e}"))
            }
            Event::ChangesApplied { tab, result } => self.on_changes_applied(tab, result),
            Event::Visibility {
                connection,
                result: Ok(choice),
            } => {
                match choice {
                    Some(names) => self.visibility.insert(connection, names),
                    None => self.visibility.remove(&connection),
                };
            }
            Event::Visibility { result: Err(e), .. } => {
                self.error(format!("Could not load the explorer choice: {e}"))
            }
            Event::UiPrefs(Ok(prefs)) => self.prefs = prefs,
            Event::UiPrefs(Err(e)) => self.error(format!("Could not load layout settings: {e}")),
            Event::Notice(Ok(message)) => self.status = Some(Status::Info(message)),
            Event::Notice(Err(message)) => self.error(message),
            e @ (Event::AiText { .. }
            | Event::AiFinished { .. }
            | Event::AiPreview(_)
            | Event::AiSettings(_)
            | Event::ApiKeyStatus { .. }
            | Event::Models { .. }) => {
                if let Event::AiFinished {
                    result: Err(message),
                    ..
                } = &e
                {
                    self.status = Some(Status::Error(format!("AI request failed: {message}")));
                }
                for follow in self.ai.handle(e) {
                    match follow {
                        Followup::ListModels(provider) => {
                            self.outbox.push(Command::ListModels(provider))
                        }
                    }
                }
            }
            Event::Connections(Ok(list)) => self.connections = list,
            Event::Connections(Err(e)) => self.error(format!("Could not load connections: {e}")),
            Event::Saved(Ok(profile)) => {
                self.form = None;
                self.status = Some(Status::Info(format!("Saved `{}`", profile.name)));
                self.outbox.push(Command::LoadConnections);
                if std::mem::take(&mut self.connect_after_save) {
                    self.choose_after_connect = Some(profile.id);
                    self.connect(profile.id);
                }
            }
            Event::Saved(Err(e)) => {
                self.connect_after_save = false;
                self.error(format!("Could not save: {e}"));
            }
            Event::Deleted(Ok(_)) => self.outbox.push(Command::LoadConnections),
            Event::Deleted(Err(e)) => self.error(format!("Could not delete: {e}")),
            Event::TestFinished(result) => {
                self.testing = false;
                self.status = Some(match result {
                    Ok(()) => Status::Info("Connection successful".into()),
                    // The message already says what failed (see `describe`).
                    Err(e) => Status::Error(e),
                });
            }
            Event::DatabaseOpened {
                connection,
                database,
                result,
            } => self.on_database_opened(connection, database, result),
            Event::Databases { session, result } => self.on_databases(session, result),
            Event::DefaultDatabaseSaved(result) => self.on_default_saved(result),
            Event::Tabs { connection, result } => self.on_tabs(connection, result),
            Event::Connected { connection, result } => {
                self.connecting.remove(&connection);
                match result {
                    Ok(session) => self.on_connected(connection, session),
                    Err(e) => self.error(e),
                }
            }
            Event::Disconnected(session) => self.on_disconnected(session),
            Event::Schema { session, result } => {
                let mut single = None;
                if let Some(open) = self.open.iter_mut().find(|o| o.session == session) {
                    open.schema = match result {
                        Ok(tree) => {
                            open.engine.set_schema(Some(&tree));
                            // A single database's dialog lists the schemas of the tree.
                            if open.dialect.databases == DatabaseModel::Single
                                && matches!(open.schema, Load::Loading)
                            {
                                single = Some(open.connection);
                            }
                            Load::Ready(tree)
                        }
                        Err(e) => Load::Failed(e),
                    };
                }
                if let Some(connection) = single {
                    self.tick_unlisted_instance(connection);
                }
            }
            Event::QueryFinished { tab, result } => self.on_query_finished(tab, result),
            Event::History { connection, result } => {
                let current = self.selected.and_then(|id| self.tab_connection(id));
                if current == Some(connection) {
                    match result {
                        Ok(entries) => {
                            let texts: Vec<String> =
                                entries.iter().map(|e| e.text.clone()).collect();
                            for open in &mut self.open {
                                if open.connection == connection {
                                    open.engine.set_recent(&texts);
                                }
                            }
                            self.history_texts = texts;
                            self.history = entries;
                        }
                        Err(e) => self.error(format!("Could not load history: {e}")),
                    }
                }
            }
        }
    }

    /// Shows a short note in the status bar.
    pub fn status_info(&mut self, message: impl Into<String>) {
        self.status = Some(Status::Info(message.into()));
    }

    pub(super) fn error(&mut self, message: String) {
        self.status = Some(Status::Error(message));
    }

    pub(super) fn on_connected(&mut self, connection: ConnectionId, session: SessionId) {
        let profile = self.connections.iter().find(|p| p.id == connection);
        let name = profile.map_or_else(|| "connection".into(), |p| p.name.clone());
        let dialect = profile.map_or(Dialect::ANSI, |p| self.dialect_of(&p.driver_kind));
        let database = profile
            .filter(|_| dialect.databases != DatabaseModel::Single)
            .and_then(|p| p.database.clone())
            .filter(|d| !d.is_empty());
        self.open.push(OpenConnection {
            session,
            connection,
            name: name.clone(),
            dialect,
            schema: Load::Loading,
            database,
            lists_in_flight: 0,
            use_pending: false,
            engine: Engine::new(None, dialect),
            temporary_tables: Vec::new(),
        });
        self.outbox.push(Command::LoadSchema(session));
        if let Some(tab) = self.new_tab(session) {
            self.initial_tabs.insert(connection, tab);
        }
        self.outbox.push(Command::LoadVisibility(connection));
        self.load_databases(session);
        self.outbox.push(Command::LoadTabs(connection));
        if self.choose_after_connect == Some(connection) {
            self.choose_after_connect = None;
            self.open_instances(Some(connection));
        }
        self.status = Some(Status::Info(format!("Connected to `{name}`")));
    }

    pub(super) fn on_disconnected(&mut self, session: SessionId) {
        // A session closed on its own (one database) is already gone from `open`.
        let Some(connection) = self
            .open
            .iter()
            .find(|o| o.session == session)
            .map(|o| o.connection)
        else {
            return;
        };
        self.closing.remove(&connection);
        self.tab_sync.remove(&connection);
        self.initial_tabs.remove(&connection);
        self.databases.remove(&connection);
        self.opening.retain(|(c, _)| *c != connection);
        self.open_errors.retain(|(c, _), _| *c != connection);
        self.open.retain(|o| o.connection != connection);
        let open = &self.open;
        self.picked_tables
            .retain(|t| open.iter().any(|o| o.session == t.session));
        let closing: Vec<TabId> = self
            .tabs
            .iter()
            .filter(|t| t.connection == connection)
            .map(|t| t.id)
            .collect();
        for id in closing {
            // The session is already gone; skip the cancel that `close_tab` would send.
            if let Some(t) = self.tab_mut(id) {
                t.state = TabState::Idle;
            }
            self.close_tab(id);
        }
    }

    pub(super) fn on_query_finished(&mut self, id: TabId, result: Result<QueryResult, String>) {
        let Some(tab) = self.tab_mut(id) else { return };
        let session = tab.session;
        let executed = tab.executed.clone();
        let succeeded = result.is_ok();
        tab.state = match result {
            Ok(r) => TabState::Done(r),
            Err(e) => TabState::Failed(e),
        };
        tab.result_revision += 1;
        // A new result: whatever was staged for the old one no longer applies.
        tab.grid = GridState::default();
        if let Some(open) = self.open.iter().find(|o| Some(o.session) == session) {
            let (session, dialect) = (open.session, open.dialect);
            if succeeded && let Some(open) = self.open.iter_mut().find(|o| o.session == session) {
                for name in temporary_tables(&executed, &dialect) {
                    if !open.temporary_tables.contains(&name) {
                        open.temporary_tables.push(name);
                    }
                }
            }
            if succeeded
                && (changes_schema(&executed, &dialect) || changes_search_path(&executed, &dialect))
            {
                // The statement changed the schema, so the cached metadata (and with it the
                // autocomplete data) is out of date.
                self.refresh_schema(session);
            }
            // Also after a failure: the statements before it did run.
            if dialect.databases != DatabaseModel::Single && changes_databases(&executed, &dialect)
            {
                self.load_databases(session);
            }
        }
        if let Some(connection) = self.tab_connection(id)
            && self.selected.and_then(|s| self.tab_connection(s)) == Some(connection)
        {
            self.outbox.push(Command::LoadHistory(connection));
        }
    }
}
