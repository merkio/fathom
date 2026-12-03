//! Events from the backend: how each one changes the state.

use super::*;

impl Presenter {
    pub fn handle(&mut self, event: Event) {
        match event {
            Event::Exported { result, .. } => self.on_exported(result),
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
            Event::Connected { connection, result } => {
                self.connecting.remove(&connection);
                match result {
                    Ok(session) => self.on_connected(connection, session),
                    Err(e) => self.error(e),
                }
            }
            Event::Disconnected(session) => self.on_disconnected(session),
            Event::Schema { session, result } => {
                if let Some(open) = self.open.iter_mut().find(|o| o.session == session) {
                    open.schema = match result {
                        Ok(tree) => Load::Ready(tree),
                        Err(e) => Load::Failed(e),
                    };
                }
            }
            Event::QueryFinished { tab, result } => self.on_query_finished(tab, result),
            Event::History { connection, result } => {
                let current = self.selected.and_then(|id| self.tab_connection(id));
                if current == Some(connection) {
                    match result {
                        Ok(entries) => {
                            self.history_texts = entries.iter().map(|e| e.text.clone()).collect();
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
        let name = self
            .connections
            .iter()
            .find(|p| p.id == connection)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "connection".into());
        let dialect = self
            .connections
            .iter()
            .find(|p| p.id == connection)
            .and_then(|p| self.dialects.iter().find(|(k, _)| *k == p.driver_kind))
            .map_or(Dialect::ANSI, |(_, d)| *d);
        self.open.push(OpenConnection {
            session,
            connection,
            name: name.clone(),
            dialect,
            schema: Load::Loading,
        });
        self.outbox.push(Command::LoadSchema(session));
        self.new_tab(session);
        self.outbox.push(Command::LoadVisibility(connection));
        if self.choose_after_connect == Some(connection) {
            self.choose_after_connect = None;
            self.open_instances(Some(connection));
        }
        self.status = Some(Status::Info(format!("Connected to `{name}`")));
    }

    pub(super) fn on_disconnected(&mut self, session: SessionId) {
        self.open.retain(|o| o.session != session);
        let closing: Vec<TabId> = self
            .tabs
            .iter()
            .filter(|t| t.session == session)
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
        let stale_schema = result.is_ok()
            && self
                .open
                .iter()
                .find(|o| o.session == session)
                .is_some_and(|o| changes_schema(&executed, &o.dialect));
        let Some(tab) = self.tab_mut(id) else { return };
        tab.state = match result {
            Ok(r) => TabState::Done(r),
            Err(e) => TabState::Failed(e),
        };
        // A new result: whatever was staged for the old one no longer applies.
        tab.grid = GridState::default();
        if stale_schema {
            // The statement changed the schema, so the cached metadata (and with it the
            // autocomplete data) is out of date.
            self.refresh_schema(session);
        }
        if let Some(connection) = self.tab_connection(id)
            && self.selected.and_then(|s| self.tab_connection(s)) == Some(connection)
        {
            self.outbox.push(Command::LoadHistory(connection));
        }
    }
}
