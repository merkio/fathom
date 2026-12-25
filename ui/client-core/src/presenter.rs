//! Presenter: all UI state and behaviour, free of any UI framework. Views read the public fields
//! and call the methods; a `Client` drains `take_commands` into the gateway and feeds events to
//! `handle`. The state lives here; behaviour is split by feature into the child modules.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use application::ports::HistoryEntry;
use application::usecases::{
    AiSettings, FormField, HostInfo, InlineSettings, ThemePreference, UiPrefs, form_under,
};
use domain::{
    ConnectionId, ConnectionProfile, DatabaseInfo, DatabaseModel, Dialect, DriverKind, ModelId,
    ProviderId, QueryResult, SchemaTree,
};
use sql_tools::{Engine, changes_databases, changes_schema, changes_search_path, temporary_tables};

use crate::ai::{AiMode, AiRun, AiRunState, AiState, Followup};
use application::registry::DestinationInfo;

use crate::bridge::{AiAsk, AiTask, Command, Event, ExportDone, SessionId, TabId};
use crate::form::ConnectionForm;
use crate::inline::{Ghost, InlineState, Snapshot};

mod actions;
mod backup;
mod cells;
mod databases;
mod editor_keys;
mod explorer;
mod export;
mod grid;
mod instances;
mod labels;
mod palette;
mod saved;
mod saved_tabs;
mod scripts;
pub use crate::bridge::JobKind;
pub use actions::{Dialog, Features};
pub use backup::{BackupDialog, RestoreDialog};
pub use cells::{CellView, hex_dump};
pub use completion::{CompletionState, SCHEMA_LOADING};
pub use databases::{DatabaseNode, DatabaseState};
pub use editor_keys::{EditorEffect, EditorKey, kind_tag};
pub use explorer::{
    ColumnRow, DECLARED, ExplorerCommand, ExplorerItem, ExplorerKey, ExplorerKind, GroupKind,
    MenuEntry, database_matches, group_open_by_default, instance_title, schema_open_by_default,
    table_matches,
};
pub use export::{ExportJob, ExportUi, JobState, StorageForm, TableRef, TestState};
pub use grid::{GridState, NULL_TEXT, ReviewKind, ReviewLine};
pub use instances::{DatabaseRow, InstanceTab, InstancesState};
pub use labels::{
    BACKUP_LAYOUT, BACKUP_NOT_ENCRYPTED, HOLDS_SESSION, OPTIONS_HELP, RESTORE_WARNING,
    ResultsFooter, ReviewSummary, SECRETS_SAVED, StatusLine, Tone, age_label, cursor_position,
    database_label, destinations_heading, engine_name, instances_heading, kind_label,
    manifest_label, place_label, size_label,
};
pub use palette::{PaletteAction, PaletteItem, PaletteState};
pub use saved::SaveDialog;
pub use scripts::{ScriptMode, ScriptsDialog};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Info(String),
    Error(String),
}

#[derive(Debug)]
pub enum Load<T> {
    Loading,
    Ready(T),
    Failed(String),
}

#[derive(Debug)]
pub struct OpenConnection {
    pub session: SessionId,
    pub connection: ConnectionId,
    pub name: String,
    pub dialect: Dialect,
    pub schema: Load<SchemaTree>,
    /// The database of the server this session is in (`None` for single-database engines, and
    /// until the server said which one when the profile names none).
    pub database: Option<String>,
    /// `LoadDatabases` commands not yet answered.
    lists_in_flight: u32,
    /// A script with `USE` was run here, so the database is not known for sure until the
    /// server says it again. Nothing runs meanwhile.
    use_pending: bool,
    /// Completion over this session's schema, indexed once per load.
    engine: Engine,
    /// Temporary tables made by statements run here, which introspection does not list.
    temporary_tables: Vec<String>,
}

#[derive(Debug)]
pub enum TabState {
    Idle,
    Running,
    Done(QueryResult),
    Failed(String),
}

/// Position of a tab's text and cursor, used to tell when the popup state is stale.
type Anchor = (usize, usize);

#[derive(Debug)]
pub struct QueryTab {
    pub id: TabId,
    pub connection: ConnectionId,
    /// The session it runs in; `None` while its database is not open.
    pub session: Option<SessionId>,
    /// The database it shows. SQL never runs in another one.
    pub database: Option<String>,
    /// The database the user asked to switch to, while it is being opened.
    pub switching: Option<String>,
    /// The database the statement last sent for execution ran in.
    ran_in: Option<String>,
    pub title: String,
    pub text: String,
    /// The statement last sent for execution (the text may be edited while it runs).
    executed: String,
    pub state: TabState,
    /// Counts the results the tab has been given, so a view can tell a new one from the old.
    pub result_revision: u64,
    pub completion: CompletionState,
    /// Staged row edits for the current result.
    pub grid: GridState,
    /// The saved query this tab shows, and its text as saved (for the unsaved-changes marker).
    pub saved: Option<domain::SavedQueryId>,
    pub saved_text: String,
}

/// Which panel is shown on the right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightPanel {
    History,
    Ai,
}

/// Said where a password or key is typed and it will not survive a restart.
pub const SECRETS_IN_MEMORY: &str =
    "Passwords and keys are kept in memory only: they must be typed again after a restart.";

/// At most this many result rows are ever shared with an AI provider, and only on request.
const MAX_SHARED_ROWS: usize = 5;

pub struct Presenter {
    pub connections: Vec<ConnectionProfile>,
    /// What was wrong with the connections declared in `fathom.toml`.
    pub connection_problems: Vec<String>,
    /// What the backend's machine allows (empty until a shell says, with the desktop's
    /// defaults).
    pub host: Option<HostInfo>,
    pub connecting: HashSet<ConnectionId>,
    pub open: Vec<OpenConnection>,
    pub tabs: Vec<QueryTab>,
    pub selected: Option<TabId>,
    pub history: Vec<HistoryEntry>,
    /// Texts of `history`, kept for completion ranking.
    history_texts: Vec<String>,
    pub form: Option<ConnectionForm>,
    pub testing: bool,
    pub status: Option<Status>,
    pub right_panel: RightPanel,
    pub ai: AiState,
    pub inline: InlineState,
    pub export: ExportUi,
    /// The jobs (exports, backups, restores), oldest first.
    pub jobs: Vec<ExportJob>,
    /// The backup dialog, when open.
    pub backup_dialog: Option<BackupDialog>,
    /// The restore dialog with the list of backups, when open.
    pub restore_dialog: Option<RestoreDialog>,
    /// What to add to the message of the restore that is ending.
    reconnected: Option<String>,
    /// The backups made from this installation, when showing.
    pub backup_history: Option<Load<Vec<application::ports::BackupRecord>>>,
    /// The list of export jobs is showing.
    pub jobs_open: bool,
    next_job: u64,
    /// Changes whenever cached completions may be out of date.
    completion_generation: u64,
    /// Tables picked in the explorer, to be exported together.
    pub picked_tables: Vec<TableRef>,
    /// "Save to storage" or "Open from storage", when open.
    pub scripts: Option<ScriptsDialog>,
    /// The configured export destinations (from the configuration file).
    pub destinations: Vec<DestinationInfo>,
    /// The saved queries (sidebar), by name.
    pub saved: Vec<domain::SavedQuery>,
    pub save_dialog: Option<SaveDialog>,
    /// A saved query the user asked to delete and has not confirmed yet.
    pub confirm_delete: Option<domain::SavedQueryId>,
    /// A connection the user asked to delete and has not confirmed yet.
    pub deleting_connection: Option<ConnectionId>,
    /// A storage connection the user asked to delete and has not confirmed yet.
    pub deleting_storage: Option<String>,
    /// The settings dialog is open (front ends that draw one).
    pub settings_open: bool,
    /// The result cell shown in full.
    pub viewer: Option<CellView>,
    /// Things wrong with the export configuration, for the Storage connections dialog.
    pub destination_problems: Vec<String>,
    pub destination_tests: std::collections::HashMap<String, TestState>,
    /// The Storage connections dialog, when open (the selected destination's name).
    pub storage_dialog: Option<Option<String>>,
    /// The add/edit form inside the Storage connections dialog, when open.
    pub storage_form: Option<StorageForm>,
    /// The adapter kinds that may be added in the form.
    pub storage_kinds: Vec<String>,
    /// The parts of Fathom the front end draws (all of them unless it says otherwise).
    pub features: Features,
    /// Rows of the explorer the user folded or unfolded.
    explorer_expansion: HashMap<ExplorerKey, bool>,
    /// Theme and panel visibility (saved; loaded at start-up).
    pub prefs: UiPrefs,
    /// The key bindings in force (defaults plus `[keys]` from `fathom.toml`).
    pub keymap: crate::keymap::Keymap,
    /// The actions whose shortcuts were pressed this frame.
    pub fired: Vec<crate::keymap::Action>,
    /// The Keyboard shortcuts dialog is open.
    pub shortcuts_dialog: bool,
    /// The command palette, when open.
    pub palette: Option<PaletteState>,
    /// The "Database instances" dialog, when open.
    pub instances: Option<InstancesState>,
    /// Saved explorer choices (instances without an entry show everything).
    pub visibility: std::collections::HashMap<ConnectionId, Vec<String>>,
    /// Set by "Connect & choose databases": open the dialog once this connection is up.
    choose_after_connect: Option<ConnectionId>,
    /// Set while a save started by "Connect & choose databases" is in flight.
    connect_after_save: bool,
    /// Text in the explorer's "Find an object" box (filters tables by name).
    pub explorer_filter: String,
    /// The table last clicked in the explorer (session, schema, table), highlighted there.
    pub explorer_selected: Option<(SessionId, String, String)>,
    /// Where the editor cursor was last drawn (tab, byte offset), for the status bar.
    last_cursor: Option<(TabId, usize)>,
    /// The databases of each connected server.
    databases: HashMap<ConnectionId, Vec<DatabaseInfo>>,
    /// Connections asked to disconnect and not yet gone: nothing more is opened on them.
    closing: HashSet<ConnectionId>,
    /// Databases being opened.
    opening: HashSet<(ConnectionId, String)>,
    /// Databases that could not be opened, with why.
    open_errors: HashMap<(ConnectionId, String), String>,
    /// A switch waiting for the user to confirm that staged row edits may be dropped.
    pub confirm_switch: Option<(TabId, String)>,
    /// Connections whose stored tabs have been loaded (only those are ever saved).
    tab_sync: HashMap<ConnectionId, saved_tabs::TabSync>,
    /// The blank tab opened on connect, replaced by the stored ones.
    initial_tabs: HashMap<ConnectionId, TabId>,
    dialects: Vec<(DriverKind, Dialect)>,
    next_tab: u64,
    outbox: Vec<Command>,
}

impl QueryTab {
    /// The statement this tab last ran.
    pub fn executed_text(&self) -> &str {
        &self.executed
    }
}

mod assistant;
mod completion;
mod connections;
mod events;
mod inline;
mod prefs;
mod tabs;
#[cfg(test)]
mod tests;
impl Presenter {
    pub fn new(
        dialects: Vec<(DriverKind, Dialect)>,
        llm_providers: Vec<(ProviderId, bool)>,
    ) -> Self {
        let mut outbox = vec![
            Command::LoadConnections,
            Command::LoadAiSettings,
            Command::LoadInlineSettings,
        ];
        outbox.extend(
            llm_providers
                .iter()
                .filter(|(_, needs_key)| *needs_key)
                .map(|(id, _)| Command::LoadApiKeyStatus(id.clone())),
        );
        outbox.push(Command::LoadUiPrefs);
        outbox.push(Command::LoadDestinations);
        outbox.push(Command::LoadSavedQueries);
        Self {
            connections: Vec::new(),
            connection_problems: Vec::new(),
            host: None,
            connecting: HashSet::new(),
            open: Vec::new(),
            tabs: Vec::new(),
            selected: None,
            history: Vec::new(),
            history_texts: Vec::new(),
            form: None,
            testing: false,
            status: None,
            right_panel: RightPanel::History,
            ai: AiState::new(llm_providers),
            inline: InlineState::new(),
            export: ExportUi::default(),
            jobs: Vec::new(),
            backup_dialog: None,
            restore_dialog: None,
            backup_history: None,
            reconnected: None,
            jobs_open: false,
            // Random, so that jobs of different front ends of one server do not share ids;
            // below 2^53, which JavaScript holds exactly.
            next_job: (ConnectionId::new().0.as_u128() as u64) >> 16,
            completion_generation: 0,
            picked_tables: Vec::new(),
            scripts: None,
            destinations: Vec::new(),
            saved: Vec::new(),
            save_dialog: None,
            confirm_delete: None,
            deleting_connection: None,
            deleting_storage: None,
            settings_open: false,
            viewer: None,
            destination_problems: Vec::new(),
            destination_tests: std::collections::HashMap::new(),
            storage_dialog: None,
            storage_form: None,
            storage_kinds: Vec::new(),
            features: Features::default(),
            explorer_expansion: HashMap::new(),
            prefs: UiPrefs::default(),
            keymap: crate::keymap::Keymap::default(),
            fired: Vec::new(),
            shortcuts_dialog: false,
            palette: None,
            instances: None,
            visibility: std::collections::HashMap::new(),
            choose_after_connect: None,
            connect_after_save: false,
            explorer_filter: String::new(),
            explorer_selected: None,
            last_cursor: None,
            databases: HashMap::new(),
            closing: HashSet::new(),
            opening: HashSet::new(),
            open_errors: HashMap::new(),
            confirm_switch: None,
            tab_sync: HashMap::new(),
            initial_tabs: HashMap::new(),
            dialects,
            next_tab: 1,
            outbox,
        }
    }

    /// What the backend's machine allows, from the shell (in process) or its `Welcome`.
    pub fn set_host(&mut self, host: HostInfo) {
        self.host = Some(host);
    }

    /// The inputs of the form of a storage kind, as the backend accepts them.
    pub fn storage_fields(&self, kind: &str) -> Vec<FormField> {
        self.host
            .iter()
            .flat_map(|h| &h.storage_kinds)
            .find(|k| k.kind == kind)
            .cloned()
            .unwrap_or_else(|| form_under(Default::default(), kind))
            .fields
    }

    /// What to say beside a password or key field.
    pub fn secrets_note(&self) -> Option<&'static str> {
        self.host
            .as_ref()
            .filter(|h| !h.secrets_persist)
            .map(|_| SECRETS_IN_MEMORY)
    }

    pub fn driver_kinds(&self) -> Vec<DriverKind> {
        self.dialects.iter().map(|(k, _)| k.clone()).collect()
    }

    /// Commands produced since the last call.
    /// Replaces the key bindings (from `fathom.toml`).
    pub fn set_keymap(&mut self, keymap: crate::keymap::Keymap) {
        self.keymap = keymap;
    }

    /// Whether the shortcut of `action` was pressed this frame.
    pub fn fired(&self, action: crate::keymap::Action) -> bool {
        self.fired.contains(&action)
    }

    pub fn take_commands(&mut self) -> Vec<Command> {
        self.take_commands_at(Instant::now())
    }

    /// [`Self::take_commands`] at a given time, which paces the saving of the tabs.
    pub fn take_commands_at(&mut self, now: Instant) -> Vec<Command> {
        self.save_changed_tabs(now);
        std::mem::take(&mut self.outbox)
    }
}
