//! Keeping the editor tabs of each connection, so they come back when it is opened again.
//!
//! Tabs are saved only after the stored ones were loaded, so a slow or failed load never
//! overwrites them, and never because a connection closed.

use application::usecases::SavedTab;

use super::*;

/// The least time between two saves of one connection's tabs.
const SAVE_EVERY: Duration = Duration::from_secs(2);

#[derive(Debug, Default)]
pub(super) struct TabSync {
    /// What the backend holds, as far as this side knows.
    stored: Vec<SavedTab>,
    written: Option<Instant>,
}

impl Presenter {
    /// The tabs of a connection worth keeping.
    fn tabs_to_keep(&self, connection: ConnectionId) -> impl Iterator<Item = &QueryTab> {
        self.tabs
            .iter()
            .filter(move |t| t.connection == connection && !t.text.trim().is_empty())
    }

    fn differs(&self, connection: ConnectionId, stored: &[SavedTab]) -> bool {
        let mut kept = self.tabs_to_keep(connection);
        let same = stored.iter().all(|s| {
            kept.next().is_some_and(|t| {
                t.title == s.title
                    && t.text == s.text
                    && t.database == s.database
                    && t.saved == s.saved
            })
        });
        !same || kept.next().is_some()
    }

    fn write_tabs(&mut self, connection: ConnectionId, now: Instant) {
        let tabs: Vec<SavedTab> = self
            .tabs_to_keep(connection)
            .map(|t| SavedTab {
                title: t.title.clone(),
                text: t.text.clone(),
                database: t.database.clone(),
                saved: t.saved,
            })
            .collect();
        if let Some(sync) = self.tab_sync.get_mut(&connection) {
            sync.stored = tabs.clone();
            sync.written = Some(now);
            self.outbox.push(Command::SaveTabs { connection, tabs });
        }
    }

    pub(super) fn save_changed_tabs(&mut self, now: Instant) {
        let due: Vec<ConnectionId> = self
            .tab_sync
            .iter()
            .filter(|(_, s)| {
                s.written
                    .is_none_or(|at| now.saturating_duration_since(at) >= SAVE_EVERY)
            })
            .filter(|(c, s)| self.differs(**c, &s.stored))
            .map(|(c, _)| *c)
            .collect();
        for connection in due {
            self.write_tabs(connection, now);
        }
    }

    /// How long until a change to the tabs is due to be saved, so a front end that only draws
    /// on input can wake up for it.
    pub fn tabs_save_in(&self, now: Instant) -> Option<Duration> {
        self.tab_sync
            .iter()
            .filter(|(c, s)| self.differs(**c, &s.stored))
            .map(|(_, s)| {
                s.written.map_or(Duration::ZERO, |at| {
                    SAVE_EVERY.saturating_sub(now.saturating_duration_since(at))
                })
            })
            .min()
    }

    /// Saves what changed, now: the application is quitting.
    pub fn flush_tabs(&mut self) {
        let now = Instant::now();
        let changed: Vec<ConnectionId> = self
            .tab_sync
            .iter()
            .filter(|(c, s)| self.differs(**c, &s.stored))
            .map(|(c, _)| *c)
            .collect();
        for connection in changed {
            self.write_tabs(connection, now);
        }
    }

    /// Saves what changed and stops saving: the connection is about to close.
    pub(super) fn flush_tabs_of(&mut self, connection: ConnectionId) {
        if let Some(sync) = self.tab_sync.get(&connection)
            && self.differs(connection, &sync.stored)
        {
            self.write_tabs(connection, Instant::now());
        }
        self.tab_sync.remove(&connection);
    }

    pub(super) fn on_tabs(
        &mut self,
        connection: ConnectionId,
        result: Result<Vec<SavedTab>, String>,
    ) {
        let Some(primary) = self
            .open
            .iter()
            .find(|o| o.connection == connection)
            .map(|o| o.session)
        else {
            return;
        };
        if self.tab_sync.contains_key(&connection) {
            return;
        }
        let stored = match result {
            Ok(stored) => stored,
            Err(e) => {
                self.error(format!("Could not load the tabs: {e}"));
                return;
            }
        };
        self.tab_sync.insert(
            connection,
            TabSync {
                stored: stored.clone(),
                written: None,
            },
        );
        let initial = self.initial_tabs.remove(&connection);
        if stored.is_empty() {
            return;
        }
        let single = self.model_of(connection) == DatabaseModel::Single;
        let mut first = None;
        for tab in stored {
            let database = tab.database.filter(|_| !single);
            // Without a database it belongs to the connection's first session; with one, it is
            // attached now if that is open, else when it is selected or run.
            let session = match &database {
                None => Some(primary),
                Some(d) => self
                    .open
                    .iter()
                    .find(|o| o.connection == connection && o.database.as_ref() == Some(d))
                    .map(|o| o.session),
            };
            let database = database.or_else(|| {
                self.open
                    .iter()
                    .find(|o| o.session == primary)
                    .and_then(|o| o.database.clone())
            });
            let linked = tab
                .saved
                .and_then(|id| self.saved.iter().find(|q| q.id == id))
                .map(|q| (q.id, q.text.clone()));
            let id = self.add_tab(connection, session, database, tab.title);
            if let Some(t) = self.tab_mut(id) {
                t.text = tab.text;
                if let Some((saved, saved_text)) = linked {
                    t.saved = Some(saved);
                    t.saved_text = saved_text;
                }
            }
            first.get_or_insert(id);
        }
        // The blank tab opened on connect makes way, unless it was used meanwhile.
        let blank = initial.filter(|id| {
            self.tabs.iter().any(|t| {
                t.id == *id
                    && t.text.trim().is_empty()
                    && t.saved.is_none()
                    && matches!(t.state, TabState::Idle)
            })
        });
        if let Some(blank) = blank {
            let was_selected = self.selected == Some(blank);
            self.tabs.retain(|t| t.id != blank);
            if was_selected {
                self.selected = None;
                if let Some(first) = first {
                    self.select_tab(first);
                }
            }
        }
    }
}
