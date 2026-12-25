//! The command palette: a searchable list of commands, panel toggles, themes and tables.
//!
//! Pure state and logic; the view only draws `items()` and forwards keys. Choosing a table opens
//! a new tab with a `SELECT` for it but never runs it.

use application::usecases::ThemePreference;

use domain::DatabaseModel;

use super::Presenter;
use crate::bridge::SessionId;
use crate::keymap::Action;

/// Tables shown for a query, so a large schema does not flood the list.
const MAX_TABLE_RESULTS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteAction {
    FocusMode,
    ToggleExplorer,
    ToggleResults,
    ToggleInlineAi,
    ToggleSidePanel,
    ToggleTableAliases,
    ToggleDiagnostics,
    Theme(ThemePreference),
    NewQuery,
    ManageInstances,
    ExportResults,
    SaveQuery,
    SaveQueryAs,
    OpenSaved(domain::SavedQueryId),
    StorageConnections,
    SaveScript,
    OpenScript,
    ExportJobs,
    BackupDatabases,
    RestoreBackup,
    BackupHistory,
    ResetLayout,
    KeyboardShortcuts,
    Settings,
    OpenTable {
        session: SessionId,
        schema: String,
        table: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteItem {
    pub action: PaletteAction,
    pub section: &'static str,
    pub title: String,
    pub subtitle: String,
    pub shortcut: Option<String>,
    /// `Some(on)` for items that are switches.
    pub toggle: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaletteState {
    pub query: String,
    pub selected: usize,
}

fn item(
    action: PaletteAction,
    section: &'static str,
    title: &str,
    subtitle: &str,
    shortcut: Option<String>,
    toggle: Option<bool>,
) -> PaletteItem {
    PaletteItem {
        action,
        section,
        title: title.to_owned(),
        subtitle: subtitle.to_owned(),
        shortcut,
        toggle,
    }
}

/// Every word of `query` must occur (case-insensitively) in the item's title or subtitle.
fn matches(query: &str, it: &PaletteItem) -> bool {
    let hay = format!("{} {}", it.title, it.subtitle).to_lowercase();
    query
        .split_whitespace()
        .all(|word| hay.contains(&word.to_lowercase()))
}

fn title_matches(query: &str, it: &PaletteItem) -> bool {
    let title = it.title.to_lowercase();
    query
        .split_whitespace()
        .all(|word| title.contains(&word.to_lowercase()))
}

impl Presenter {
    pub fn open_palette(&mut self) {
        self.palette = Some(PaletteState::default());
    }

    pub fn close_palette(&mut self) {
        self.palette = None;
    }

    pub fn set_palette_query(&mut self, query: String) {
        if let Some(state) = self.palette.as_mut()
            && state.query != query
        {
            state.query = query;
            state.selected = 0;
        }
    }

    /// The commands (and, for a non-empty query, tables) that match the palette's query.
    pub fn palette_items(&self) -> Vec<PaletteItem> {
        let Some(state) = &self.palette else {
            return Vec::new();
        };
        let inline_on = self.inline.settings.enabled;
        let mut items = vec![
            item(
                PaletteAction::FocusMode,
                "Workspace",
                "Enter focus mode",
                "Hide distractions. Keep your query and results.",
                self.keymap.hint(Action::FocusMode),
                None,
            ),
            item(
                PaletteAction::ToggleExplorer,
                "Workspace",
                "Explorer",
                "Instances and schema tree",
                self.keymap.hint(Action::ToggleExplorer),
                Some(self.prefs.explorer),
            ),
            item(
                PaletteAction::ToggleResults,
                "Workspace",
                "Results panel",
                "The grid under the editor",
                self.keymap.hint(Action::ToggleResults),
                Some(self.prefs.results),
            ),
            item(
                PaletteAction::ToggleInlineAi,
                "Workspace",
                "Inline AI",
                "Suggestions while you type (needs a provider and model)",
                None,
                Some(inline_on),
            ),
            item(
                PaletteAction::ToggleSidePanel,
                "Workspace",
                "Query history",
                "The panel with history and the AI assistant",
                self.keymap.hint(Action::ToggleSidePanel),
                Some(self.prefs.side_panel),
            ),
            item(
                PaletteAction::ToggleTableAliases,
                "Editor",
                "Table aliases in completion",
                "Add an alias to a table suggested after FROM or JOIN",
                None,
                Some(self.prefs.table_aliases),
            ),
            item(
                PaletteAction::ToggleDiagnostics,
                "Editor",
                "Underline unknown names",
                "Mark tables and columns that do not exist, and ambiguous ones",
                None,
                Some(self.prefs.diagnostics),
            ),
            item(
                PaletteAction::NewQuery,
                "Workspace",
                "New query",
                "Open an empty tab on the current connection",
                None,
                None,
            ),
            item(
                PaletteAction::ManageInstances,
                "Workspace",
                "Database instances",
                "Choose which databases the explorer shows",
                None,
                None,
            ),
            item(
                PaletteAction::SaveQuery,
                "Workspace",
                "Save query",
                "Keep this SQL under a name",
                self.keymap.hint(Action::SaveQuery),
                None,
            ),
            item(
                PaletteAction::SaveQueryAs,
                "Workspace",
                "Save query as...",
                "Save a copy under another name",
                None,
                None,
            ),
            item(
                PaletteAction::ExportResults,
                "Workspace",
                "Export results...",
                "Save the results as a file in an export destination",
                self.keymap.hint(Action::ExportData),
                None,
            ),
            item(
                PaletteAction::SaveScript,
                "Workspace",
                "Save to storage...",
                "Write this SQL as a .sql file to a storage",
                None,
                None,
            ),
            item(
                PaletteAction::OpenScript,
                "Workspace",
                "Open from storage...",
                "Browse a storage for .sql files",
                None,
                None,
            ),
            item(
                PaletteAction::ExportJobs,
                "Workspace",
                "Export jobs",
                "Running and finished exports, backups and restores",
                None,
                None,
            ),
            item(
                PaletteAction::BackupDatabases,
                "Workspace",
                "Back up databases...",
                "Save databases of the server to a storage",
                None,
                None,
            ),
            item(
                PaletteAction::RestoreBackup,
                "Workspace",
                "Restore a backup...",
                "Restore from a storage, or delete a backup",
                None,
                None,
            ),
            item(
                PaletteAction::BackupHistory,
                "Workspace",
                "Backup history",
                "The backups made from this computer",
                None,
                None,
            ),
            item(
                PaletteAction::ResetLayout,
                "Workspace",
                "Reset layout",
                "Explorer and results on, history and AI panel off",
                self.keymap.hint(Action::ResetLayout),
                None,
            ),
            item(
                PaletteAction::KeyboardShortcuts,
                "Workspace",
                "Keyboard shortcuts",
                "See and change the key bindings",
                None,
                None,
            ),
            item(
                PaletteAction::Settings,
                "Workspace",
                "Settings",
                "Appearance, the editor and the AI assistant",
                None,
                None,
            ),
            item(
                PaletteAction::StorageConnections,
                "Workspace",
                "Storage connections",
                "Where exports can be written",
                None,
                None,
            ),
            item(
                PaletteAction::Theme(ThemePreference::Light),
                "Appearance",
                "Theme: light",
                "",
                None,
                Some(self.prefs.theme == ThemePreference::Light),
            ),
            item(
                PaletteAction::Theme(ThemePreference::Dark),
                "Appearance",
                "Theme: dark",
                "",
                None,
                Some(self.prefs.theme == ThemePreference::Dark),
            ),
            item(
                PaletteAction::Theme(ThemePreference::System),
                "Appearance",
                "Theme: follow the system",
                "",
                None,
                Some(self.prefs.theme == ThemePreference::System),
            ),
        ];
        items.retain(|it| self.draws(&it.action) && matches(&state.query, it));
        // Matches in the title come before matches that are only in the description.
        items.sort_by_key(|it| !title_matches(&state.query, it));

        if !state.query.trim().is_empty() {
            let saved: Vec<PaletteItem> = self
                .saved
                .iter()
                .map(|q| {
                    item(
                        PaletteAction::OpenSaved(q.id),
                        "Saved queries",
                        &q.name,
                        q.text.lines().next().unwrap_or_default(),
                        None,
                        None,
                    )
                })
                .filter(|it| matches(&state.query, it))
                .take(MAX_TABLE_RESULTS)
                .collect();
            items.extend(saved);
            // The selected tab's session first: on a shared engine every session lists the
            // same tables, and each is shown once.
            let current = self.selected_tab().and_then(|t| t.session);
            let mut sessions: Vec<_> = self.open.iter().collect();
            sessions.sort_by_key(|o| Some(o.session) != current);
            let mut seen = std::collections::HashSet::new();
            let mut tables = Vec::new();
            for o in sessions {
                let super::Load::Ready(tree) = &o.schema else {
                    continue;
                };
                let isolated = o.dialect.databases == DatabaseModel::Isolated;
                let database = o.database.as_deref().filter(|_| isolated);
                for (schema, t) in tree.tables() {
                    if !seen.insert((o.connection, database, schema, t.name.as_str())) {
                        continue;
                    }
                    let place = match database {
                        Some(db) => format!("{} / {db}", o.name),
                        None => o.name.clone(),
                    };
                    tables.push(item(
                        PaletteAction::OpenTable {
                            session: o.session,
                            schema: schema.to_owned(),
                            table: t.name.clone(),
                        },
                        "Tables",
                        &t.name,
                        &format!("{schema} \u{00B7} {place}"),
                        None,
                        None,
                    ));
                }
            }
            items.extend(
                tables
                    .into_iter()
                    .filter(|it| matches(&state.query, it))
                    .take(MAX_TABLE_RESULTS),
            );
        }
        items
    }

    /// Whether the front end draws what a command leads to.
    fn draws(&self, action: &PaletteAction) -> bool {
        use PaletteAction::*;
        let f = self.features;
        match action {
            ExportResults | ExportJobs => f.export,
            SaveScript | OpenScript | StorageConnections => f.storage,
            BackupDatabases | RestoreBackup | BackupHistory => f.backup,
            ToggleInlineAi => f.ai,
            Settings => f.settings,
            _ => true,
        }
    }

    /// Moves the highlight (wrapping) within the current results.
    pub fn palette_move(&mut self, delta: isize) {
        let n = self.palette_items().len();
        if let Some(state) = self.palette.as_mut()
            && n > 0
        {
            state.selected = (state.selected as isize + delta).rem_euclid(n as isize) as usize;
        }
    }

    /// Runs the highlighted item and closes the palette.
    pub fn palette_accept(&mut self) {
        let items = self.palette_items();
        let Some(selected) = self.palette.as_ref().map(|s| s.selected) else {
            return;
        };
        if let Some(it) = items.get(selected) {
            let action = it.action.clone();
            self.run_palette(action);
        }
    }

    pub fn run_palette(&mut self, action: PaletteAction) {
        self.palette = None;
        match action {
            PaletteAction::FocusMode => self.focus_mode(),
            PaletteAction::ToggleExplorer => self.toggle_explorer(),
            PaletteAction::ToggleResults => self.toggle_results(),
            PaletteAction::ToggleInlineAi => {
                let on = !self.inline.settings.enabled;
                self.inline_set_enabled(on);
            }
            PaletteAction::ToggleSidePanel => self.toggle_side_panel(),
            PaletteAction::ToggleTableAliases => self.toggle_table_aliases(),
            PaletteAction::ToggleDiagnostics => self.toggle_diagnostics(),
            PaletteAction::Theme(theme) => self.set_theme(theme),
            PaletteAction::ManageInstances => self.open_instances(None),
            PaletteAction::ExportResults => self.open_export_dialog(),
            PaletteAction::SaveQuery => self.save_current(),
            PaletteAction::SaveQueryAs => self.open_save_dialog(true),
            PaletteAction::OpenSaved(id) => self.open_saved(id),
            PaletteAction::StorageConnections => self.open_storage_dialog(),
            PaletteAction::SaveScript => self.open_save_script(),
            PaletteAction::OpenScript => self.open_script_browser(),
            PaletteAction::ExportJobs => self.jobs_open = true,
            PaletteAction::BackupDatabases => self.open_backup_dialog(None, None),
            PaletteAction::RestoreBackup => self.open_restore_dialog(None, None),
            PaletteAction::BackupHistory => self.open_backup_history(),
            PaletteAction::ResetLayout => self.reset_layout(),
            PaletteAction::KeyboardShortcuts => self.shortcuts_dialog = true,
            PaletteAction::Settings => self.settings_open = true,
            PaletteAction::NewQuery => {
                self.new_query();
            }
            PaletteAction::OpenTable {
                session,
                schema,
                table,
            } => self.open_table(session, &schema, &table),
        }
    }

    /// Explorer and results on, history/AI panel off: the layout a fresh install has.
    pub fn reset_layout(&mut self) {
        let fresh = application::usecases::UiPrefs {
            theme: self.prefs.theme,
            // Which databases are listed is not part of the layout.
            all_databases: self.prefs.all_databases,
            // Nor is how the editor behaves.
            table_aliases: self.prefs.table_aliases,
            diagnostics: self.prefs.diagnostics,
            ..application::usecases::UiPrefs::default()
        };
        if fresh != self.prefs {
            self.prefs = fresh;
            self.outbox
                .push(crate::bridge::Command::SaveUiPrefs(self.prefs));
        }
    }

    /// Hides the explorer and the side panel; the query and results stay.
    pub fn focus_mode(&mut self) {
        if self.prefs.explorer || self.prefs.side_panel {
            self.prefs.explorer = false;
            self.prefs.side_panel = false;
            self.outbox
                .push(crate::bridge::Command::SaveUiPrefs(self.prefs));
        }
    }

    /// Opens a tab holding `SELECT * FROM <table> LIMIT 100`. It is not executed.
    pub fn open_table(&mut self, session: SessionId, schema: &str, table: &str) {
        let Some(dialect) = self
            .open
            .iter()
            .find(|o| o.session == session)
            .map(|o| o.dialect)
        else {
            return;
        };
        let quoted = format!(
            "{}.{}",
            dialect.quote_identifier(schema),
            dialect.quote_identifier(table)
        );
        self.explorer_selected = Some((session, schema.to_owned(), table.to_owned()));
        let text = format!("SELECT * FROM {quoted} LIMIT 100;");
        // An empty editor of the same instance is filled in; otherwise a new tab is opened.
        let reuse = self
            .selected_tab()
            .filter(|t| t.session == Some(session) && t.text.trim().is_empty() && t.saved.is_none())
            .map(|t| t.id);
        let id = reuse.or_else(|| self.new_tab(session));
        if let Some(tab) = id.and_then(|id| self.tab_mut(id)) {
            tab.text = text;
        }
    }
}
