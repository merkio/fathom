//! SQL scripts on a storage: saving the editor's text as a `.sql` file, browsing for files,
//! opening one in a new tab and deleting one. Opening a script never runs it, and deleting asks
//! first.

use application::ports::{Listing, StoredFile};

use super::{Load, Presenter, Status};
use crate::bridge::{Command, TabId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptMode {
    Save,
    Open,
}

/// The "Save to storage" and "Open from storage" dialog.
#[derive(Debug)]
pub struct ScriptsDialog {
    pub mode: ScriptMode,
    /// The chosen destination's name.
    pub destination: Option<String>,
    /// Saving: the folder inside the destination, and the file name.
    pub folder: String,
    pub name: String,
    /// Saving: the tab whose text is saved.
    tab: Option<TabId>,
    /// Opening: the `.sql` files of the destination.
    pub files: Load<Listing>,
    /// Opening: only files whose path contains this.
    pub filter: String,
    /// A save or an open is under way.
    pub busy: bool,
    /// The file being opened.
    opening: Option<String>,
    /// A file the user asked to delete and has not confirmed yet.
    pub confirm_delete: Option<String>,
    pub error: Option<String>,
}

impl ScriptsDialog {
    fn new(mode: ScriptMode, destination: Option<String>) -> Self {
        Self {
            mode,
            destination,
            folder: String::new(),
            name: String::new(),
            tab: None,
            files: Load::Loading,
            filter: String::new(),
            busy: false,
            opening: None,
            confirm_delete: None,
            error: None,
        }
    }
}

impl Presenter {
    /// The destination a dialog starts with: the one used last for exports, else the first.
    fn script_destination_default(&self) -> Option<String> {
        self.export
            .destination
            .clone()
            .filter(|d| self.destinations.iter().any(|i| &i.name == d))
            .or_else(|| self.destinations.first().map(|d| d.name.clone()))
    }

    /// "Save to storage" for the selected tab.
    pub fn open_save_script(&mut self) {
        let Some(tab) = self.selected_tab() else {
            self.status = Some(Status::Error("There is no SQL to save.".into()));
            return;
        };
        if tab.text.trim().is_empty() {
            self.status = Some(Status::Error("There is no SQL to save.".into()));
            return;
        }
        // A named query keeps its name; "main #1" is not a file name anyone wants.
        let name = if tab.saved.is_some() || tab.title.ends_with(".sql") {
            tab.title.replace(['/', '\\'], "_")
        } else {
            String::new()
        };
        let id = tab.id;
        let mut dialog = ScriptsDialog::new(ScriptMode::Save, self.script_destination_default());
        dialog.tab = Some(id);
        dialog.name = name;
        self.scripts = Some(dialog);
    }

    /// "Open from storage".
    pub fn open_script_browser(&mut self) {
        let destination = self.script_destination_default();
        self.scripts = Some(ScriptsDialog::new(ScriptMode::Open, destination));
        self.refresh_scripts();
    }

    pub fn close_scripts(&mut self) {
        self.scripts = None;
    }

    pub fn choose_script_destination(&mut self, name: &str) {
        if !self.destinations.iter().any(|d| d.name == name) {
            return;
        }
        let Some(dialog) = self.scripts.as_mut() else {
            return;
        };
        if dialog.destination.as_deref() == Some(name) {
            return;
        }
        dialog.destination = Some(name.to_owned());
        dialog.error = None;
        dialog.confirm_delete = None;
        dialog.opening = None;
        dialog.busy = false;
        if dialog.mode == ScriptMode::Open {
            self.refresh_scripts();
        }
    }

    /// Lists the chosen destination again.
    pub fn refresh_scripts(&mut self) {
        let Some(dialog) = self.scripts.as_mut() else {
            return;
        };
        match &dialog.destination {
            Some(destination) => {
                dialog.files = Load::Loading;
                self.outbox.push(Command::ListScripts(destination.clone()));
            }
            None => {
                dialog.files = Load::Failed("No storage is configured.".into());
            }
        }
    }

    /// The listed files that match the filter.
    pub fn script_files(&self) -> Vec<StoredFile> {
        let Some(ScriptsDialog {
            files: Load::Ready(listing),
            filter,
            ..
        }) = &self.scripts
        else {
            return Vec::new();
        };
        let filter = filter.trim().to_lowercase();
        listing
            .files
            .iter()
            .filter(|f| filter.is_empty() || f.path.to_lowercase().contains(&filter))
            .cloned()
            .collect()
    }

    /// Sends the editor's text as it is now.
    pub fn save_script(&mut self) {
        let Some(dialog) = self.scripts.as_ref() else {
            return;
        };
        if dialog.mode != ScriptMode::Save || dialog.busy {
            return;
        }
        let text = dialog
            .tab
            .and_then(|id| self.tabs.iter().find(|t| t.id == id))
            .map(|t| t.text.clone());
        let destination = dialog.destination.clone();
        let (folder, name) = (dialog.folder.clone(), dialog.name.clone());
        let Some(dialog) = self.scripts.as_mut() else {
            return;
        };
        match (destination, text) {
            (Some(destination), Some(text)) => {
                dialog.busy = true;
                dialog.error = None;
                self.outbox.push(Command::SaveScript {
                    destination,
                    folder,
                    name,
                    text,
                });
            }
            (None, _) => dialog.error = Some("Choose a destination.".into()),
            (_, None) => dialog.error = Some("The tab was closed.".into()),
        }
    }

    pub fn open_script(&mut self, path: &str) {
        if self.open.is_empty() {
            self.status = Some(Status::Error(
                "Connect to a database first, then open the script.".into(),
            ));
            return;
        }
        let Some(dialog) = self.scripts.as_mut() else {
            return;
        };
        if dialog.busy {
            return;
        }
        let Some(destination) = dialog.destination.clone() else {
            return;
        };
        dialog.busy = true;
        dialog.error = None;
        dialog.opening = Some(path.to_owned());
        self.outbox.push(Command::OpenScript {
            destination,
            path: path.to_owned(),
        });
    }

    pub fn request_delete_script(&mut self, path: &str) {
        if let Some(dialog) = self.scripts.as_mut() {
            dialog.confirm_delete = Some(path.to_owned());
        }
    }

    pub fn cancel_delete_script(&mut self) {
        if let Some(dialog) = self.scripts.as_mut() {
            dialog.confirm_delete = None;
        }
    }

    pub fn confirm_delete_script(&mut self) {
        let Some(dialog) = self.scripts.as_mut() else {
            return;
        };
        if let (Some(path), Some(destination)) =
            (dialog.confirm_delete.take(), dialog.destination.clone())
        {
            self.outbox
                .push(Command::DeleteScript { destination, path });
        }
    }

    pub(super) fn on_script_saved(&mut self, result: Result<String, String>) {
        match result {
            Ok(location) => {
                if self
                    .scripts
                    .as_ref()
                    .is_some_and(|d| d.mode == ScriptMode::Save)
                {
                    self.scripts = None;
                }
                self.status = Some(Status::Info(format!("Saved the script to {location}")));
            }
            Err(message) => {
                if let Some(dialog) = self.scripts.as_mut() {
                    dialog.busy = false;
                    dialog.error = Some(message.clone());
                }
                self.status = Some(Status::Error(format!("Could not save: {message}")));
            }
        }
    }

    pub(super) fn on_scripts(&mut self, destination: &str, result: Result<Listing, String>) {
        if let Some(dialog) = self.scripts.as_mut()
            && dialog.destination.as_deref() == Some(destination)
        {
            dialog.files = match result {
                Ok(listing) => Load::Ready(listing),
                Err(e) => Load::Failed(e),
            };
        }
    }

    pub(super) fn on_script_opened(
        &mut self,
        destination: &str,
        path: &str,
        result: Result<String, String>,
    ) {
        // Only what the dialog is still waiting for.
        let Some(dialog) = self.scripts.as_mut().filter(|d| {
            d.destination.as_deref() == Some(destination) && d.opening.as_deref() == Some(path)
        }) else {
            return;
        };
        dialog.busy = false;
        dialog.opening = None;
        let text = match result {
            Ok(text) => text,
            Err(message) => {
                dialog.error = Some(message);
                return;
            }
        };
        let session = self
            .selected_tab()
            .and_then(|t| t.session)
            .or_else(|| self.open.first().map(|o| o.session));
        let Some(tab) = session.and_then(|s| self.new_tab(s)) else {
            self.status = Some(Status::Error(
                "Connect to a database first, then open the script.".into(),
            ));
            return;
        };
        if let Some(tab) = self.tab_mut(tab) {
            tab.title = path.rsplit('/').next().unwrap_or(path).to_owned();
            tab.text = text;
        }
        self.scripts = None;
        self.status = Some(Status::Info(format!("Opened `{path}`; it was not run.")));
    }

    pub(super) fn on_script_deleted(
        &mut self,
        destination: &str,
        path: &str,
        result: Result<(), String>,
    ) {
        match result {
            Ok(()) => {
                if let Some(dialog) = self.scripts.as_mut()
                    && dialog.destination.as_deref() == Some(destination)
                    && let Load::Ready(listing) = &mut dialog.files
                {
                    listing.files.retain(|f| f.path != path);
                }
                self.status = Some(Status::Info(format!("Deleted `{path}`")));
            }
            Err(message) => {
                self.status = Some(Status::Error(format!("Could not delete: {message}")));
            }
        }
    }
}
