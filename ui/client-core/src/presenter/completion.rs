//! Offline autocomplete in the editor (never touches the network).

use super::*;

impl Presenter {
    /// Local completions for the tab's text at a byte offset. Empty until the schema is loaded.
    /// Pure and synchronous, so the editor can call it on every keystroke.
    pub fn suggestions(&self, id: TabId, cursor: usize) -> Vec<Suggestion> {
        let Some(tab) = self.tabs.iter().find(|t| t.id == id) else {
            return Vec::new();
        };
        let Some(open) = self.open.iter().find(|o| Some(o.session) == tab.session) else {
            return Vec::new();
        };
        let Load::Ready(schema) = &open.schema else {
            return Vec::new();
        };
        let recent: &[String] = if self.selected == Some(id) {
            &self.history_texts
        } else {
            &[]
        };
        CompleteSql.execute(&CompletionRequest {
            sql: &tab.text,
            cursor,
            schema,
            dialect: &open.dialect,
            recent_queries: recent,
        })
    }

    /// The suggestions the popup should show right now (possibly none). Applies the display
    /// rules: only while typing a name (or after `.`, or when requested with Ctrl+Space), not
    /// after Esc, and not when the only candidate is exactly what is typed already.
    pub fn popup(&mut self, id: TabId, cursor: usize) -> Vec<Suggestion> {
        let suggestions = self.suggestions(id, cursor);
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else {
            return Vec::new();
        };
        let anchor = (cursor, tab.text.len());
        if tab.completion.selected_for != Some(anchor) {
            tab.completion.selected = 0;
            tab.completion.selected_for = Some(anchor);
        }
        let Some(first) = suggestions.first() else {
            return Vec::new();
        };
        let typing = first.range.start < first.range.end
            || tab
                .text
                .get(..cursor)
                .is_some_and(|before| before.ends_with('.'));
        let requested = tab.completion.requested == Some(anchor);
        let exact =
            suggestions.len() == 1 && tab.text.get(first.range.clone()) == Some(&first.text);
        if tab.completion.dismissed == Some(anchor) || !(typing || requested) || exact {
            return Vec::new();
        }
        tab.completion.selected = tab.completion.selected.min(suggestions.len() - 1);
        suggestions
    }

    /// Moves the highlighted popup row, wrapping around.
    pub fn move_selection(&mut self, id: TabId, delta: isize, len: usize) {
        if len == 0 {
            return;
        }
        if let Some(tab) = self.tab_mut(id) {
            let current = tab.completion.selected.min(len - 1) as isize;
            tab.completion.selected = (current + delta).rem_euclid(len as isize) as usize;
        }
    }

    /// Esc: close the popup until the text or cursor changes.
    pub fn dismiss_popup(&mut self, id: TabId, cursor: usize) {
        if let Some(tab) = self.tab_mut(id) {
            tab.completion.dismissed = Some((cursor, tab.text.len()));
        }
    }

    /// Ctrl+Space: show the popup even though nothing has been typed yet.
    pub fn request_popup(&mut self, id: TabId, cursor: usize) {
        if let Some(tab) = self.tab_mut(id) {
            tab.completion.dismissed = None;
            tab.completion.requested = Some((cursor, tab.text.len()));
        }
    }

    /// Applies a suggestion to the tab's text and returns the new cursor (byte offset).
    pub fn accept_suggestion(&mut self, id: TabId, suggestion: &Suggestion) -> Option<usize> {
        let tab = self.tab_mut(id)?;
        let r = suggestion.range.clone();
        let valid = r.start <= r.end
            && r.end <= tab.text.len()
            && tab.text.is_char_boundary(r.start)
            && tab.text.is_char_boundary(r.end);
        if !valid {
            return None;
        }
        tab.text.replace_range(r.clone(), &suggestion.text);
        tab.completion = CompletionState::default();
        Some(r.start + suggestion.text.len())
    }

    /// The dialect of the connection a tab belongs to (for highlighting).
    pub fn tab_dialect(&self, id: TabId) -> Dialect {
        self.tabs
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| self.open.iter().find(|o| o.connection == t.connection))
            .map_or(Dialect::ANSI, |o| o.dialect)
    }
}
