//! What a shortcut or a menu item does, which parts of Fathom a front end draws, and which
//! dialog is on top: the rules every front end follows, so that no view decides them.

use application::usecases::ThemePreference;

use super::Presenter;
use crate::keymap::Action;

/// The parts of Fathom a front end draws. One that does not draw a part yet switches it off,
/// and nothing offers it: no palette entry, no shortcut, no menu item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Features {
    /// Exports and their jobs.
    pub export: bool,
    /// Storage connections and `.sql` scripts on them.
    pub storage: bool,
    /// Backup and restore.
    pub backup: bool,
    /// The AI assistant and inline suggestions.
    pub ai: bool,
    /// A dialog that gathers the settings. Without one they are only where they are used.
    pub settings: bool,
}

impl Default for Features {
    fn default() -> Self {
        Self {
            export: true,
            storage: true,
            backup: true,
            ai: true,
            settings: false,
        }
    }
}

/// A dialog the presenter holds open, in stacking order from the bottom. A front end draws
/// them in this order, and Escape closes the last one only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Dialog {
    Review,
    SwitchDatabase,
    DeleteConnection,
    CellViewer,
    SaveQuery,
    Settings,
    Shortcuts,
    Instances,
    ConnectionForm,
    AiPreview,
    Export,
    Scripts,
    Backup,
    Restore,
    BackupHistory,
    Jobs,
    Storage,
    DeleteStorage,
    Palette,
}

impl Presenter {
    /// Whether a shortcut's action belongs to a part this front end draws.
    pub fn offers(&self, action: Action) -> bool {
        match action {
            Action::ExportData => self.features.export,
            Action::AskAi => self.features.ai,
            _ => true,
        }
    }

    /// Every action this front end has, for its list of shortcuts.
    pub fn actions(&self) -> impl Iterator<Item = Action> + '_ {
        Action::ALL.into_iter().filter(|a| self.offers(*a))
    }

    /// Does what a shortcut means wherever the keyboard is. `Autocomplete`, `AskAi` and
    /// `StageDeletion` depend on what has the keyboard, which only the view knows: it calls
    /// [`Self::request_popup`] or [`Self::stage_delete_selected`] itself.
    pub fn perform(&mut self, action: Action) {
        if !self.offers(action) {
            return;
        }
        match action {
            Action::CommandPalette => {
                if self.palette.is_some() {
                    self.close_palette();
                } else {
                    self.open_palette();
                }
            }
            Action::RunQuery => {
                // A dialog is in front of the editor: its statement is not run unseen. The
                // list of jobs and the preview of an AI request only report, and a front end
                // may draw them beside the editor.
                if self
                    .dialogs()
                    .iter()
                    .all(|d| matches!(d, Dialog::Jobs | Dialog::AiPreview))
                    && let Some(tab) = self.selected
                {
                    self.run(tab);
                }
            }
            Action::FocusMode => self.focus_mode(),
            Action::ExportData => self.open_export_dialog(),
            Action::SaveQuery => self.save_current(),
            Action::ReviewChanges => {
                if let Some(tab) = self.selected {
                    self.open_review(tab);
                }
            }
            Action::ToggleExplorer => self.toggle_explorer(),
            Action::ToggleResults => self.toggle_results(),
            Action::ToggleSidePanel => self.toggle_side_panel(),
            Action::ResetLayout => self.reset_layout(),
            Action::AskAi | Action::Autocomplete | Action::StageDeletion => {}
        }
    }

    fn is_dialog_open(&self, dialog: Dialog) -> bool {
        match dialog {
            Dialog::Review => self.selected_tab().is_some_and(|t| t.grid.review_open),
            Dialog::SwitchDatabase => self.confirm_switch.is_some(),
            Dialog::DeleteConnection => self.deleting_connection.is_some(),
            Dialog::CellViewer => self.viewer.is_some(),
            Dialog::SaveQuery => self.save_dialog.is_some(),
            Dialog::Shortcuts => self.shortcuts_dialog,
            Dialog::Instances => self.instances.is_some(),
            Dialog::ConnectionForm => self.form.is_some(),
            Dialog::Settings => self.settings_open,
            Dialog::AiPreview => self.ai.preview.is_some(),
            Dialog::Export => self.export.dialog_open,
            Dialog::Scripts => self.scripts.is_some(),
            Dialog::Backup => self.backup_dialog.is_some(),
            Dialog::Restore => self.restore_dialog.is_some(),
            Dialog::BackupHistory => self.backup_history.is_some(),
            Dialog::Jobs => self.jobs_open,
            Dialog::Storage => self.storage_dialog.is_some(),
            Dialog::DeleteStorage => self.deleting_storage.is_some(),
            Dialog::Palette => self.palette.is_some(),
        }
    }

    /// The open dialogs, bottom first.
    pub fn dialogs(&self) -> Vec<Dialog> {
        use Dialog::*;
        [
            Review,
            SwitchDatabase,
            DeleteConnection,
            CellViewer,
            SaveQuery,
            Settings,
            Shortcuts,
            Instances,
            ConnectionForm,
            AiPreview,
            Export,
            Scripts,
            Backup,
            Restore,
            BackupHistory,
            Jobs,
            Storage,
            DeleteStorage,
            Palette,
        ]
        .into_iter()
        .filter(|d| self.is_dialog_open(*d))
        .collect()
    }

    /// The dialog that has the keyboard.
    pub fn top_dialog(&self) -> Option<Dialog> {
        self.dialogs().pop()
    }

    /// Escape, or a dialog's Cancel: closes it without doing what it asks about.
    pub fn close_dialog(&mut self, dialog: Dialog) {
        match dialog {
            Dialog::Review => {
                if let Some(tab) = self.selected {
                    self.close_review(tab);
                }
            }
            Dialog::SwitchDatabase => self.cancel_database_switch(),
            Dialog::DeleteConnection => self.cancel_delete_connection(),
            Dialog::CellViewer => self.close_viewer(),
            Dialog::SaveQuery => self.cancel_save_dialog(),
            Dialog::Shortcuts => self.shortcuts_dialog = false,
            Dialog::Instances => self.close_instances(),
            Dialog::ConnectionForm => self.cancel_form(),
            Dialog::Settings => self.settings_open = false,
            Dialog::AiPreview => self.ai.preview = None,
            Dialog::Export => self.close_export_dialog(),
            // Inside these, Escape first takes back the question or form on top.
            Dialog::Scripts => {
                if self
                    .scripts
                    .as_ref()
                    .is_some_and(|d| d.confirm_delete.is_some())
                {
                    self.cancel_delete_script();
                } else {
                    self.close_scripts();
                }
            }
            Dialog::Backup => self.close_backup_dialog(),
            Dialog::Restore => {
                if self
                    .restore_dialog
                    .as_ref()
                    .is_some_and(|d| d.confirm_delete)
                {
                    self.cancel_delete_backup();
                } else {
                    self.close_restore_dialog();
                }
            }
            Dialog::BackupHistory => self.close_backup_history(),
            Dialog::Jobs => self.jobs_open = false,
            Dialog::Storage => {
                if self.storage_form.is_some() {
                    self.cancel_storage_form();
                } else {
                    self.close_storage_dialog();
                }
            }
            Dialog::DeleteStorage => self.cancel_delete_storage(),
            Dialog::Palette => self.close_palette(),
        }
    }

    /// The header's theme button: system, light, dark, system.
    pub fn cycle_theme(&mut self) {
        self.set_theme(match self.prefs.theme {
            ThemePreference::System => ThemePreference::Light,
            ThemePreference::Light => ThemePreference::Dark,
            ThemePreference::Dark => ThemePreference::System,
        });
    }

    /// What the theme button says when pointed at.
    pub fn theme_hint(&self) -> &'static str {
        match self.prefs.theme {
            ThemePreference::System => "Theme: follows the system (click to change)",
            ThemePreference::Light => "Theme: light (click to change)",
            ThemePreference::Dark => "Theme: dark (click to change)",
        }
    }
}
