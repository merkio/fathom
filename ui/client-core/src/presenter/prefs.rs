//! Saved interface preferences: theme and panel visibility.

use super::*;

impl Presenter {
    /// Changes the theme and saves it.
    pub fn set_theme(&mut self, theme: ThemePreference) {
        if self.prefs.theme != theme {
            self.prefs.theme = theme;
            self.save_prefs();
        }
    }

    pub fn toggle_explorer(&mut self) {
        self.prefs.explorer = !self.prefs.explorer;
        self.save_prefs();
    }

    pub fn toggle_results(&mut self) {
        self.prefs.results = !self.prefs.results;
        self.save_prefs();
    }

    pub fn toggle_side_panel(&mut self) {
        self.prefs.side_panel = !self.prefs.side_panel;
        self.save_prefs();
    }

    pub(super) fn save_prefs(&mut self) {
        self.outbox.push(Command::SaveUiPrefs(self.prefs));
    }

    pub(super) fn save_inline_settings(&mut self) {
        self.outbox
            .push(Command::SaveInlineSettings(self.inline.settings.clone()));
    }
}
