//! LLM inline suggestions (ghost text), off by default.

use super::*;

impl Presenter {
    /// Whether inline suggestions are on for this connection: its own override if it has one,
    /// else the global switch, and only with a provider and model chosen. (The use case checks
    /// again before anything is sent.)
    pub fn inline_enabled_for(&self, connection: ConnectionId) -> bool {
        let s = &self.inline.settings;
        let on = self
            .connections
            .iter()
            .find(|p| p.id == connection)
            .and_then(ConnectionProfile::inline_ai)
            .unwrap_or(s.enabled);
        on && s.provider.is_some() && s.model.is_some()
    }

    /// Drives the debounce for the focused editor. Returns when to check again, so the view can
    /// ask for a repaint at that moment (egui only repaints on events otherwise).
    pub fn inline_tick(
        &mut self,
        now: Instant,
        tab: TabId,
        cursor: usize,
        focused: bool,
        popup_open: bool,
    ) -> Option<Duration> {
        let (session, connection, text) = {
            let t = self.tabs.iter().find(|t| t.id == tab)?;
            let connection = self
                .open
                .iter()
                .find(|o| o.session == t.session)?
                .connection;
            (t.session, connection, t.text.clone())
        };
        // A completion popup has priority: ghost text only shows when no popup is open.
        let enabled = focused && !popup_open && self.inline_enabled_for(connection);
        let snapshot = Snapshot::new(tab, cursor, &text);
        let eligible = InlineState::eligible(&text, cursor);
        let tick = self.inline.tick(now, enabled, snapshot, eligible);
        if let Some(id) = tick.cancel {
            self.outbox.push(Command::InlineCancel(id));
        }
        if let Some(id) = tick.request {
            self.outbox.push(Command::InlineSuggest {
                id,
                session,
                text,
                cursor,
            });
        }
        tick.wake_in
    }

    /// The ghost text to draw at the cursor, if one was made for exactly this position.
    pub fn inline_ghost(&self, tab: TabId, cursor: usize) -> Option<&Ghost> {
        let text = &self.tabs.iter().find(|t| t.id == tab)?.text;
        self.inline.ghost_for(Snapshot::new(tab, cursor, text))
    }

    /// Tab: inserts the ghost text at the cursor and returns the new cursor (byte offset). The
    /// text only lands in the editor; running it is still the user's call.
    pub fn inline_accept(&mut self, tab: TabId, cursor: usize) -> Option<usize> {
        let text = self.tabs.iter().find(|t| t.id == tab)?.text.clone();
        let ghost = self.inline.take_ghost(Snapshot::new(tab, cursor, &text))?;
        let t = self.tab_mut(tab)?;
        if !t.text.is_char_boundary(cursor) {
            return None;
        }
        t.text.insert_str(cursor, &ghost.text);
        t.completion = CompletionState::default();
        Some(cursor + ghost.text.len())
    }

    /// Records the editor cursor of `tab` (called by the editor view every frame).
    pub fn note_cursor(&mut self, tab: TabId, byte: usize) {
        self.last_cursor = Some((tab, byte));
    }

    /// The last known cursor of `tab` (start of the text when unknown).
    pub fn cursor_of(&self, tab: TabId) -> usize {
        self.last_cursor
            .filter(|(t, _)| *t == tab)
            .map_or(0, |(_, c)| c)
    }

    /// The master switch. Turning it off also cancels anything in flight and hides ghost text.
    pub fn inline_set_enabled(&mut self, enabled: bool) {
        self.inline.settings.enabled = enabled;
        if !enabled && let Some(id) = self.inline.reset() {
            self.outbox.push(Command::InlineCancel(id));
        }
        self.save_inline_settings();
    }

    pub fn inline_select_provider(&mut self, id: ProviderId) {
        if self.inline.settings.provider.as_ref() == Some(&id) {
            return;
        }
        self.inline.settings = InlineSettings {
            provider: Some(id.clone()),
            model: None,
            ..self.inline.settings.clone()
        };
        self.outbox.push(Command::ListModels(id));
        self.save_inline_settings();
    }

    pub fn inline_select_model(&mut self, id: ModelId) {
        self.inline.settings.model = Some(id);
        self.save_inline_settings();
    }
}
