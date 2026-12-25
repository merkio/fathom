//! Editor tabs: opening, running and cancelling queries, and the history panel.

use super::*;

impl Presenter {
    pub fn new_tab(&mut self, session: SessionId) -> Option<TabId> {
        let open = self.open.iter().find(|o| o.session == session)?;
        let (connection, database) = (open.connection, open.database.clone());
        self.push_tab(connection, Some(session), database)
    }

    /// A new tab where the selected one is (the "+" button), else on the first open connection.
    pub fn new_query(&mut self) -> Option<TabId> {
        match self.selected_tab() {
            Some(t) => match (t.session, t.database.clone()) {
                (Some(session), _) => self.new_tab(session),
                (None, Some(database)) => {
                    let connection = t.connection;
                    self.new_query_in(connection, &database)
                }
                (None, None) => None,
            },
            None => {
                let session = self.open.first()?.session;
                self.new_tab(session)
            }
        }
    }

    /// Adds a tab, without selecting it.
    pub(super) fn add_tab(
        &mut self,
        connection: ConnectionId,
        session: Option<SessionId>,
        database: Option<String>,
        title: String,
    ) -> TabId {
        let id = TabId(self.next_tab);
        self.next_tab += 1;
        self.tabs.push(QueryTab {
            id,
            connection,
            session,
            database,
            switching: None,
            ran_in: None,
            title,
            text: String::new(),
            executed: String::new(),
            state: TabState::Idle,
            result_revision: 0,
            completion: CompletionState::default(),
            grid: GridState::default(),
            saved: None,
            saved_text: String::new(),
        });
        id
    }

    /// Adds a numbered tab of the connection and selects it.
    pub(super) fn push_tab(
        &mut self,
        connection: ConnectionId,
        session: Option<SessionId>,
        database: Option<String>,
    ) -> Option<TabId> {
        let name = self
            .open
            .iter()
            .find(|o| o.connection == connection)?
            .name
            .clone();
        let mut number = self
            .tabs
            .iter()
            .filter(|t| t.connection == connection)
            .count()
            + 1;
        // Restored tabs keep their titles; do not repeat one of them.
        while self
            .tabs
            .iter()
            .any(|t| t.title == format!("{name} #{number}"))
        {
            number += 1;
        }
        let id = self.add_tab(connection, session, database, format!("{name} #{number}"));
        self.select_tab(id);
        Some(id)
    }

    pub fn select_tab(&mut self, id: TabId) {
        if self.selected == Some(id) || !self.tabs.iter().any(|t| t.id == id) {
            return;
        }
        self.selected = Some(id);
        self.request_history();
        self.open_tab_database(id);
    }

    pub fn close_tab(&mut self, id: TabId) {
        let Some(pos) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        let tab = self.tabs.remove(pos);
        if self.confirm_switch.as_ref().is_some_and(|(t, _)| *t == id) {
            self.confirm_switch = None;
        }
        if matches!(tab.state, TabState::Running)
            && let Some(session) = tab.session
        {
            self.outbox.push(Command::Cancel { session, tab: id });
        }
        if self.selected == Some(id) {
            self.selected = None;
            if let Some(next) = self.tabs.get(pos.min(self.tabs.len().saturating_sub(1))) {
                let next = next.id;
                self.select_tab(next);
            } else {
                self.history.clear();
                self.history_texts.clear();
            }
        }
    }

    pub fn selected_tab(&self) -> Option<&QueryTab> {
        self.tabs.iter().find(|t| Some(t.id) == self.selected)
    }

    pub fn tab_mut(&mut self, id: TabId) -> Option<&mut QueryTab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn run(&mut self, id: TabId) {
        let Some(tab) = self.tabs.iter().find(|t| t.id == id) else {
            return;
        };
        if matches!(tab.state, TabState::Running) || tab.text.trim().is_empty() {
            return;
        }
        let (connection, text) = (tab.connection, tab.text.clone());
        let Some(session) = self.runnable_session(id) else {
            return;
        };
        if !self.prepare_use(id, session, &text) {
            return;
        }
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return;
        };
        tab.state = TabState::Running;
        tab.executed = text.clone();
        tab.ran_in = tab.database.clone();
        self.outbox.push(Command::Execute {
            tab: id,
            session,
            connection,
            text,
        });
        if self.session_is_held(session) {
            self.status_info("Waiting for the export that is using this session.");
        }
    }

    pub fn cancel(&mut self, id: TabId) {
        if let Some(tab) = self.tabs.iter().find(|t| t.id == id)
            && matches!(tab.state, TabState::Running)
            && let Some(session) = tab.session
        {
            self.outbox.push(Command::Cancel { session, tab: id });
        }
    }

    /// Puts a history entry's SQL into the selected tab.
    pub fn use_history(&mut self, index: usize) {
        let Some(text) = self.history.get(index).map(|e| e.text.clone()) else {
            return;
        };
        if let Some(id) = self.selected
            && let Some(tab) = self.tab_mut(id)
        {
            tab.text = text;
        }
    }

    pub(super) fn tab_connection(&self, id: TabId) -> Option<ConnectionId> {
        self.tabs.iter().find(|t| t.id == id).map(|t| t.connection)
    }

    pub(super) fn request_history(&mut self) {
        if let Some(c) = self.selected.and_then(|id| self.tab_connection(id)) {
            self.outbox.push(Command::LoadHistory(c));
        }
    }
}
