//! Editor tabs: opening, running and cancelling queries, and the history panel.

use super::*;

impl Presenter {
    pub fn new_tab(&mut self, session: SessionId) -> Option<TabId> {
        let name = self
            .open
            .iter()
            .find(|o| o.session == session)?
            .name
            .clone();
        let id = TabId(self.next_tab);
        self.next_tab += 1;
        let number = self.tabs.iter().filter(|t| t.session == session).count() + 1;
        self.tabs.push(QueryTab {
            id,
            session,
            title: format!("{name} #{number}"),
            text: String::new(),
            executed: String::new(),
            state: TabState::Idle,
            completion: CompletionState::default(),
            grid: GridState::default(),
            saved: None,
            saved_text: String::new(),
        });
        self.select_tab(id);
        Some(id)
    }

    pub fn select_tab(&mut self, id: TabId) {
        if self.selected == Some(id) || !self.tabs.iter().any(|t| t.id == id) {
            return;
        }
        self.selected = Some(id);
        self.request_history();
    }

    pub fn close_tab(&mut self, id: TabId) {
        let Some(pos) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        let tab = self.tabs.remove(pos);
        if matches!(tab.state, TabState::Running) {
            self.outbox.push(Command::Cancel(tab.session));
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
        let Some(connection) = self.tab_connection(id) else {
            return;
        };
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return;
        };
        if matches!(tab.state, TabState::Running) || tab.text.trim().is_empty() {
            return;
        }
        tab.state = TabState::Running;
        tab.executed = tab.text.clone();
        self.outbox.push(Command::Execute {
            tab: id,
            session: tab.session,
            connection,
            text: tab.text.clone(),
        });
    }

    pub fn cancel(&mut self, id: TabId) {
        if let Some(tab) = self.tabs.iter().find(|t| t.id == id)
            && matches!(tab.state, TabState::Running)
        {
            self.outbox.push(Command::Cancel(tab.session));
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
        let tab = self.tabs.iter().find(|t| t.id == id)?;
        self.open
            .iter()
            .find(|o| o.session == tab.session)
            .map(|o| o.connection)
    }

    pub(super) fn request_history(&mut self) {
        if let Some(c) = self.selected.and_then(|id| self.tab_connection(id)) {
            self.outbox.push(Command::LoadHistory(c));
        }
    }
}
