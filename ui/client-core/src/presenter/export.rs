//! Exporting: the Export dialog's state, choosing rows, whole tables and a destination, the
//! jobs that are running, and the Storage connections dialog.
//!
//! An export writes a new file in one of the configured destinations; it never overwrites. The
//! data is a tab's statement (run again, without the grid's row limit), rows of the grid, or
//! whole tables picked in the explorer (one file each). A statement that writes is never run
//! again, so only its rows on screen can be exported; one that cannot be understood runs again
//! only with the user's confirmation. Each file is a job of its own that keeps going when the
//! dialog is closed.

use application::export::ExportFormat;
use application::registry::DestinationInfo;
use application::usecases::{Rerun, RestorePhase, rerun_of};
use domain::QueryResult;

use super::{Presenter, Status, TabState};
use crate::bridge::{
    BackupOutcome, Command, ExportDone, ExportOutcome, ExportSource, JobId, JobInfo, JobKind,
    JobStatus, RestoreOutcome, SessionId, TabId,
};
use domain::ConnectionId;

/// Finished jobs kept in the list.
const KEPT_JOBS: usize = 50;

/// A table picked in the explorer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRef {
    /// The session of the database the explorer showed it in.
    pub session: SessionId,
    pub schema: String,
    pub table: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobState {
    /// Waiting for a free slot.
    Queued,
    Running,
    /// Cancel was asked for; the job has not said it stopped.
    Cancelling,
    Done(ExportDone),
    Cancelled,
    Failed(String),
}

impl JobState {
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::Cancelling)
    }
}

/// One job (an export, a backup or a restore), running or finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportJob {
    pub id: JobId,
    pub kind: JobKind,
    pub connection: ConnectionId,
    /// The file being written, relative to its destination; for a backup or restore, the
    /// database.
    pub file: String,
    pub destination: String,
    pub rows: u64,
    pub bytes: u64,
    /// The size of the file being restored.
    pub total: Option<u64>,
    /// What a restore is doing.
    pub phase: Option<RestorePhase>,
    /// Warnings of a finished backup or restore, or what a cancelled restore left behind.
    pub note: Option<String>,
    pub state: JobState,
    /// The tab's (or explorer's) session the export was started from.
    pub session: SessionId,
    /// It runs in that session, where other statements wait until it is done.
    pub holds_session: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportUi {
    pub format: ExportFormat,
    /// File name typed by the user (empty: a default name).
    pub name: String,
    /// Folder inside the destination.
    pub folder: String,
    /// The chosen destination's name.
    pub destination: Option<String>,
    /// Export only the rows ticked in the grid.
    pub selected_only: bool,
    /// Export the rows the grid holds instead of running the statement again.
    pub on_screen: bool,
    /// Whether the tab's statement may be run again (set when the dialog opens).
    pub rerun: Rerun,
    /// The user confirmed that a statement Fathom cannot understand is executed again.
    pub confirm_rerun: bool,
    pub dialog_open: bool,
    /// Whole tables to export (empty: the selected tab's result).
    pub tables: Vec<TableRef>,
    /// The jobs started from the dialog, whose progress it shows until they end.
    pub watching: Vec<JobId>,
    /// Why the last export from the dialog did not work.
    pub error: Option<String>,
}

impl Default for ExportUi {
    fn default() -> Self {
        Self {
            format: ExportFormat::Csv,
            name: String::new(),
            folder: String::new(),
            destination: None,
            selected_only: false,
            on_screen: false,
            rerun: Rerun::Allowed,
            confirm_rerun: false,
            dialog_open: false,
            tables: Vec::new(),
            watching: Vec::new(),
            error: None,
        }
    }
}

/// A file name for each table: `table.ext`, with the schema where two tables share a name.
fn table_files(tables: &[TableRef], format: ExportFormat) -> Vec<String> {
    let clean = |s: &str| s.replace(['/', '\\', '\0'], "_");
    let mut taken = std::collections::HashSet::new();
    tables
        .iter()
        .map(|t| {
            let shared = tables
                .iter()
                .any(|other| other.table == t.table && other.schema != t.schema);
            let stem = if shared {
                format!("{}.{}", clean(&t.schema), clean(&t.table))
            } else {
                clean(&t.table)
            };
            let extension = format.extension();
            let mut file = format!("{stem}.{extension}");
            let mut n = 2;
            while !taken.insert(file.to_lowercase()) {
                file = format!("{stem}_{n}.{extension}");
                n += 1;
            }
            file
        })
        .collect()
}

/// The outcome of "Test connection" for a destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestState {
    Testing,
    Ok,
    Failed(String),
}

/// The add/edit form of a storage connection. Typed secrets live here only until submitted.
#[derive(Debug, Clone, Default)]
pub struct StorageForm {
    /// The connection being edited (`None` for a new one).
    pub original: Option<String>,
    pub name: String,
    pub kind: String,
    pub settings: std::collections::BTreeMap<String, String>,
    pub secrets: std::collections::BTreeMap<String, String>,
    /// Secrets already stored for the connection (the form shows "unchanged").
    pub stored_secrets: bool,
    pub test: Option<TestState>,
    pub error: Option<String>,
    pub busy: bool,
}

impl StorageForm {
    fn draft(&self) -> application::usecases::ConnectionDraft {
        application::usecases::ConnectionDraft {
            original_name: self.original.clone(),
            name: self.name.clone(),
            kind: self.kind.clone(),
            settings: self.settings.clone(),
            secrets: self
                .secrets
                .iter()
                .filter(|(_, v)| !v.is_empty())
                .map(|(k, v)| (k.clone(), secrecy::SecretString::from(v.clone())))
                .collect(),
        }
    }
}

impl Presenter {
    /// Opens an empty form for a new connection of `kind`.
    pub fn new_storage_form(&mut self, kind: &str) {
        self.storage_form = Some(StorageForm {
            kind: kind.to_owned(),
            ..StorageForm::default()
        });
    }

    pub fn edit_storage_form(&mut self, name: &str) {
        let Some(d) = self
            .destinations
            .iter()
            .find(|d| d.name == name && d.editable)
        else {
            return;
        };
        self.storage_form = Some(StorageForm {
            original: Some(d.name.clone()),
            name: d.name.clone(),
            kind: d.kind.clone(),
            settings: d.settings.clone(),
            stored_secrets: true,
            ..StorageForm::default()
        });
    }

    pub fn cancel_storage_form(&mut self) {
        self.storage_form = None;
    }

    pub fn submit_storage_form(&mut self) {
        if let Some(form) = self.storage_form.as_mut().filter(|f| !f.busy) {
            form.busy = true;
            form.error = None;
            self.outbox.push(Command::SaveStorage(form.draft()));
        }
    }

    pub fn test_storage_form(&mut self) {
        if let Some(form) = self
            .storage_form
            .as_mut()
            .filter(|f| !matches!(f.test, Some(TestState::Testing)))
        {
            form.test = Some(TestState::Testing);
            self.outbox.push(Command::TestStorageDraft(form.draft()));
        }
    }

    /// Whether a storage connection may be deleted: one made in the app.
    fn deletable_storage(&self, name: &str) -> bool {
        self.destinations
            .iter()
            .any(|d| d.name == name && d.editable)
    }

    /// "Delete" on a storage connection: asks first; nothing is deleted yet.
    pub fn request_delete_storage(&mut self, name: &str) {
        if self.deletable_storage(name) {
            self.deleting_storage = Some(name.to_owned());
        }
    }

    pub fn cancel_delete_storage(&mut self) {
        self.deleting_storage = None;
    }

    /// The user confirmed the question.
    pub fn confirm_delete_storage(&mut self) {
        if let Some(name) = self.deleting_storage.take()
            && self.deletable_storage(&name)
        {
            self.outbox.push(Command::DeleteStorage(name.clone()));
            self.storage_form = None;
            self.destination_tests.remove(&name);
            if self.storage_dialog.is_some() {
                self.storage_dialog = Some(None);
            }
        }
    }

    /// Jobs started elsewhere: by a page that has since been reloaded, or another one. The
    /// ones already listed are kept up to date by their own events.
    pub(super) fn on_jobs(&mut self, jobs: Vec<JobInfo>) {
        for info in jobs {
            if self.jobs.iter().any(|j| j.id == info.job) {
                continue;
            }
            let mut note = None;
            let mut holds_session = false;
            let done = |location: String, rows, bytes, truncated| {
                JobState::Done(ExportDone {
                    location,
                    rows,
                    bytes,
                    truncated,
                })
            };
            let state = match info.status {
                JobStatus::Queued => JobState::Queued,
                JobStatus::Running { holds_session: h } => {
                    holds_session = h;
                    JobState::Running
                }
                JobStatus::Exported(ExportOutcome::Done(d)) => JobState::Done(d),
                JobStatus::BackedUp(BackupOutcome::Done(d)) => {
                    note = (!d.warnings.is_empty()).then(|| d.warnings.join("\n"));
                    done(d.location, 0, d.size, false)
                }
                JobStatus::Restored(RestoreOutcome::Done(d)) => {
                    note = (!d.warnings.is_empty()).then(|| d.warnings.join("\n"));
                    done(info.label.clone(), 0, info.bytes, false)
                }
                JobStatus::Exported(ExportOutcome::Cancelled)
                | JobStatus::BackedUp(BackupOutcome::Cancelled) => JobState::Cancelled,
                JobStatus::Restored(RestoreOutcome::Cancelled(message)) => {
                    note = Some(message);
                    JobState::Cancelled
                }
                JobStatus::Exported(ExportOutcome::Failed(message))
                | JobStatus::BackedUp(BackupOutcome::Failed(message))
                | JobStatus::Restored(RestoreOutcome::Failed(message)) => JobState::Failed(message),
            };
            self.jobs.push(ExportJob {
                id: info.job,
                kind: info.kind,
                connection: info.connection,
                file: info.label,
                destination: info.destination,
                rows: info.rows,
                bytes: info.bytes,
                total: info.total,
                phase: info.phase,
                note,
                state,
                // Not a session of this front end.
                session: SessionId(0),
                holds_session,
            });
        }
        self.drop_old_jobs();
    }

    pub(super) fn on_storage_saved(&mut self, result: Result<(), String>) {
        let Some(form) = self.storage_form.as_mut() else {
            return;
        };
        form.busy = false;
        match result {
            Ok(()) => {
                let name = form.name.trim().to_owned();
                self.storage_form = None;
                self.destination_tests.remove(&name);
                self.storage_dialog = Some(Some(name));
            }
            Err(message) => form.error = Some(message),
        }
    }

    /// Whether the selected tab shows a result that can be exported.
    pub fn can_export(&self) -> bool {
        self.selected_tab().is_some_and(|t| {
            matches!(&t.state, TabState::Done(r) if !r.columns.is_empty())
                && !t.executed_text().trim().is_empty()
        })
    }

    /// Picks the first destination when none, or one that is gone, is chosen.
    fn default_destination(&mut self) {
        if self
            .export
            .destination
            .as_ref()
            .is_none_or(|d| !self.destinations.iter().any(|i| &i.name == d))
        {
            self.export.destination = self.destinations.first().map(|d| d.name.clone());
        }
    }

    fn show_export_dialog(&mut self, tables: Vec<TableRef>) {
        self.default_destination();
        self.export.tables = tables;
        self.export.watching.clear();
        self.export.error = None;
        // Every export is confirmed on its own.
        self.export.confirm_rerun = false;
        self.export.on_screen = false;
        self.export.rerun = Rerun::Allowed;
        self.export.dialog_open = true;
    }

    /// The dialog for the selected tab's result.
    pub fn open_export_dialog(&mut self) {
        if self.can_export() {
            self.show_export_dialog(Vec::new());
            self.export.rerun = self.selected_rerun();
            self.export.on_screen = matches!(self.export.rerun, Rerun::Refused(_));
        }
    }

    /// Whether the selected tab's statement may be run again for an export.
    fn selected_rerun(&self) -> Rerun {
        self.selected
            .map_or(Rerun::Allowed, |tab| self.rerun_of_tab(tab))
    }

    /// Whether the statement a tab last ran may be run again, for an export or a refresh.
    pub(super) fn rerun_of_tab(&self, id: TabId) -> Rerun {
        let Some(tab) = self.tabs.iter().find(|t| t.id == id) else {
            return Rerun::Allowed;
        };
        let dialect = self
            .open
            .iter()
            .find(|o| o.connection == tab.connection)
            .map_or(domain::Dialect::ANSI, |o| o.dialect);
        rerun_of(tab.executed_text(), &dialect)
    }

    /// Adds a table to the explorer's picked ones, or takes it out.
    pub fn toggle_picked_table(&mut self, session: SessionId, schema: &str, table: &str) {
        let picked = TableRef {
            session,
            schema: schema.to_owned(),
            table: table.to_owned(),
        };
        match self.picked_tables.iter().position(|t| *t == picked) {
            Some(at) => {
                self.picked_tables.remove(at);
            }
            None => self.picked_tables.push(picked),
        }
    }

    pub fn is_picked(&self, session: SessionId, schema: &str, table: &str) -> bool {
        self.picked_tables
            .iter()
            .any(|t| t.session == session && t.schema == schema && t.table == table)
    }

    /// How many tables "Export..." on this table would export.
    pub fn export_table_count(&self, session: SessionId, schema: &str, table: &str) -> usize {
        if self.is_picked(session, schema, table) {
            self.picked_tables.len()
        } else {
            1
        }
    }

    /// "Export..." on a table of the explorer: that table, or all picked ones when it is one
    /// of them.
    pub fn export_tables(&mut self, session: SessionId, schema: &str, table: &str) {
        let tables = if self.is_picked(session, schema, table) {
            self.picked_tables.clone()
        } else {
            vec![TableRef {
                session,
                schema: schema.to_owned(),
                table: table.to_owned(),
            }]
        };
        self.show_export_dialog(tables);
    }

    /// The files an export of the dialog's tables would write (without the folder).
    pub fn export_table_files(&self) -> Vec<String> {
        table_files(&self.export.tables, self.export.format)
    }

    /// Closing the dialog never stops an export; see the jobs list for that.
    pub fn close_export_dialog(&mut self) {
        self.export.dialog_open = false;
        self.export.watching.clear();
    }

    pub fn choose_destination(&mut self, name: &str) {
        if self.destinations.iter().any(|d| d.name == name) {
            self.export.destination = Some(name.to_owned());
        }
    }

    /// Rows ticked in the grid of the selected tab.
    pub fn selected_row_count(&self) -> usize {
        self.selected
            .and_then(|id| self.tabs.iter().find(|t| t.id == id))
            .map_or(0, |t| t.grid.selected.len())
    }

    /// Rows an export would hold: the ticked ones, or all the grid has (the real export may hold
    /// more, because the statement is run again).
    pub fn export_row_hint(&self) -> usize {
        self.selected_tab()
            .and_then(|t| match &t.state {
                TabState::Done(r) => Some(r.rows.len()),
                _ => None,
            })
            .unwrap_or(0)
    }

    /// Every row the tab's grid holds.
    fn screen_rows(&self, tab: TabId) -> Option<QueryResult> {
        match &self.tabs.iter().find(|t| t.id == tab)?.state {
            TabState::Done(result) => Some(result.clone()),
            _ => None,
        }
    }

    /// Whether an export can run the selected tab's statement again, and so hold more rows than
    /// the grid.
    pub fn export_can_rerun(&self) -> bool {
        !matches!(self.selected_rerun(), Rerun::Refused(_))
    }

    /// The grid was cut at its row limit, so it does not hold every row of the result.
    pub fn export_screen_truncated(&self) -> bool {
        self.selected_tab()
            .is_some_and(|t| matches!(&t.state, TabState::Done(r) if r.truncated))
    }

    /// The tab's ticked rows as a result of their own.
    fn selected_rows(&self, tab: TabId) -> Option<QueryResult> {
        let t = self.tabs.iter().find(|t| t.id == tab)?;
        let TabState::Done(result) = &t.state else {
            return None;
        };
        let rows: Vec<_> = t
            .grid
            .selected
            .iter()
            .filter_map(|i| result.rows.get(*i).cloned())
            .collect();
        (!rows.is_empty()).then(|| QueryResult {
            columns: result.columns.clone(),
            rows,
            rows_affected: None,
            elapsed: result.elapsed,
            truncated: false,
        })
    }

    /// Starts the export with the dialog's choices: one job, or one per table.
    pub fn start_export(&mut self) {
        // A second click while the first is being exported does nothing.
        if !self.export.watching.is_empty() {
            return;
        }
        if self.export.tables.is_empty() {
            self.start_result_export();
        } else {
            self.start_table_exports();
        }
    }

    fn destination_or_say_why(&mut self) -> Option<String> {
        let chosen = self.export.destination.clone();
        if chosen.is_none() {
            self.status = Some(Status::Error(
                "Choose a destination. Configure destinations in fathom.toml (see the README)."
                    .into(),
            ));
        }
        chosen
    }

    fn start_table_exports(&mut self) {
        let Some(destination) = self.destination_or_say_why() else {
            return;
        };
        let tables = self.export.tables.clone();
        let files = table_files(&tables, self.export.format);
        for (table, file) in tables.into_iter().zip(files) {
            // The connection may have been closed while the dialog was open.
            let Some(open) = self.open.iter().find(|o| o.session == table.session) else {
                self.export.error = Some(format!(
                    "`{}` is no longer connected, so it was not exported.",
                    table.table
                ));
                continue;
            };
            let (connection, database) = (open.connection, open.database.clone());
            self.start_job(
                table.session,
                connection,
                database,
                ExportSource::Table {
                    schema: table.schema,
                    table: table.table,
                },
                &destination,
                file,
                None,
                None,
                false,
            );
        }
        // A table that was not among the picked ones leaves the pick alone.
        if self.export.tables == self.picked_tables {
            self.picked_tables.clear();
        }
    }

    fn start_result_export(&mut self) {
        let Some(id) = self.selected else { return };
        let Some(connection) = self.tab_connection(id) else {
            return;
        };
        if !self.can_export() {
            self.status = Some(Status::Error(
                "Run a query first; the export needs its result.".into(),
            ));
            return;
        }
        let Some(destination) = self.destination_or_say_why() else {
            return;
        };
        // Judged here again, whatever the dialog showed.
        let rerun = self.selected_rerun();
        let from_grid = self.export.on_screen || matches!(rerun, Rerun::Refused(_));
        let source = if self.export.selected_only {
            match self.selected_rows(id) {
                Some(rows) => ExportSource::Rows(rows),
                None => {
                    self.status = Some(Status::Error("No rows are ticked.".into()));
                    return;
                }
            }
        } else if from_grid {
            match self.screen_rows(id) {
                Some(rows) => ExportSource::Rows(rows),
                None => return,
            }
        } else {
            if let Rerun::NeedsConfirmation(why) = &rerun
                && !self.export.confirm_rerun
            {
                self.export.error = Some(why.clone());
                self.status = Some(Status::Error(why.clone()));
                self.export.rerun = rerun;
                return;
            }
            ExportSource::Query(
                self.tabs
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| t.executed_text().to_owned())
                    .unwrap_or_default(),
            )
        };
        let table = self.grid_source(id).map(|s| s.table);
        let database = self
            .tabs
            .iter()
            .find(|t| t.id == id)
            .and_then(|t| t.ran_in.clone().or_else(|| t.database.clone()));
        let Some(session) = self.runnable_session(id) else {
            return;
        };
        let confirmed = self.export.confirm_rerun && matches!(rerun, Rerun::NeedsConfirmation(_));
        self.export.confirm_rerun = false;
        self.start_job(
            session,
            connection,
            database,
            source,
            &destination,
            self.export.name.clone(),
            table,
            Some(id),
            confirmed,
        );
    }

    #[allow(clippy::too_many_arguments)] // the parts of one command
    fn start_job(
        &mut self,
        session: SessionId,
        connection: ConnectionId,
        database: Option<String>,
        source: ExportSource,
        destination: &str,
        name: String,
        table: Option<String>,
        tab: Option<TabId>,
        confirmed: bool,
    ) {
        let job = JobId(self.next_job);
        self.next_job += 1;
        let folder = self.export.folder.clone();
        let format = self.export.format;
        // What the backend will call it; a bad name is refused there.
        let file = application::usecases::export_key(&folder, &name, format)
            .unwrap_or_else(|_| name.clone());
        self.jobs.push(ExportJob {
            id: job,
            kind: JobKind::Export,
            connection,
            file,
            destination: destination.to_owned(),
            rows: 0,
            bytes: 0,
            total: None,
            phase: None,
            note: None,
            state: JobState::Queued,
            session,
            holds_session: false,
        });
        self.export.watching.push(job);
        self.export.error = None;
        self.outbox.push(Command::StartExport {
            job,
            session,
            tab,
            confirmed,
            connection,
            database,
            source,
            destination: destination.to_owned(),
            folder,
            name,
            format,
            table,
        });
    }

    pub(super) fn job_mut(&mut self, id: JobId) -> Option<&mut ExportJob> {
        self.jobs.iter_mut().find(|j| j.id == id)
    }

    pub fn job(&self, id: JobId) -> Option<&ExportJob> {
        self.jobs.iter().find(|j| j.id == id)
    }

    /// Jobs that have not ended.
    pub fn active_jobs(&self) -> usize {
        self.jobs.iter().filter(|j| j.state.is_active()).count()
    }

    pub fn cancel_job(&mut self, id: JobId) {
        if let Some(job) = self.job_mut(id)
            && matches!(job.state, JobState::Queued | JobState::Running)
        {
            job.state = JobState::Cancelling;
            self.outbox.push(Command::CancelExport(id));
        }
    }

    /// Cancels the jobs the dialog is showing.
    pub fn cancel_watched_jobs(&mut self) {
        for id in self.export.watching.clone() {
            self.cancel_job(id);
        }
    }

    pub fn clear_finished_jobs(&mut self) {
        self.jobs.retain(|j| j.state.is_active());
    }

    pub(super) fn on_export_started(&mut self, id: JobId, holds_session: bool) {
        let Some(job) = self.job_mut(id) else { return };
        job.holds_session = holds_session;
        if job.state == JobState::Queued {
            job.state = JobState::Running;
        }
        if holds_session {
            let file = job.file.clone();
            self.status = Some(Status::Info(format!(
                "`{file}` is exported in the tab's own session: other queries of that session \
                 wait until it is done."
            )));
        }
    }

    /// Whether an export is using the session, so that a statement sent to it has to wait.
    pub(super) fn session_is_held(&self, session: SessionId) -> bool {
        self.jobs
            .iter()
            .any(|j| j.session == session && j.holds_session && j.state.is_active())
    }

    pub(super) fn on_export_progress(&mut self, id: JobId, rows: u64, bytes: u64) {
        if let Some(job) = self.job_mut(id)
            && job.state.is_active()
        {
            job.rows = rows;
            job.bytes = bytes;
        }
    }

    pub(super) fn on_export_finished(&mut self, id: JobId, outcome: ExportOutcome) {
        let Some(job) = self.job_mut(id) else { return };
        let file = job.file.clone();
        let (state, status) = match outcome {
            ExportOutcome::Done(done) => {
                job.rows = done.rows;
                job.bytes = done.bytes;
                let more = if done.truncated {
                    " (stopped at the row limit; more rows exist)"
                } else {
                    ""
                };
                let status = Status::Info(format!(
                    "Exported {} row(s) to {}{more}",
                    done.rows, done.location
                ));
                (JobState::Done(done), status)
            }
            ExportOutcome::Cancelled => (
                JobState::Cancelled,
                Status::Info(format!("Export of `{file}` cancelled")),
            ),
            ExportOutcome::Failed(message) => {
                let status = Status::Error(format!("Export failed: {message}"));
                (JobState::Failed(message), status)
            }
        };
        job.state = state;
        self.status = Some(status);
        self.drop_old_jobs();
        self.watched_job_ended();
    }

    pub(super) fn drop_old_jobs(&mut self) {
        while self.jobs.len() > KEPT_JOBS {
            let Some(at) = self.jobs.iter().position(|j| !j.state.is_active()) else {
                break;
            };
            self.jobs.remove(at);
        }
    }

    /// Once everything the dialog started has ended: close it, or show the form again with what
    /// went wrong.
    fn watched_job_ended(&mut self) {
        let watched: Vec<&ExportJob> = self
            .export
            .watching
            .iter()
            .filter_map(|id| self.job(*id))
            .collect();
        if watched.is_empty() || watched.iter().any(|j| j.state.is_active()) {
            return;
        }
        let failed: Vec<String> = watched
            .iter()
            .filter_map(|j| match &j.state {
                JobState::Failed(message) if watched.len() == 1 => Some(message.clone()),
                JobState::Failed(message) => Some(format!("{}: {message}", j.file)),
                _ => None,
            })
            .collect();
        let all_done = watched.iter().all(|j| matches!(j.state, JobState::Done(_)));
        self.export.watching.clear();
        if all_done {
            self.export.dialog_open = false;
            // The next export is a different file; keep destination, folder and format.
            self.export.name.clear();
        } else {
            // The dialog stays open so the name or folder can be fixed.
            self.export.error = (!failed.is_empty()).then(|| failed.join("\n"));
        }
    }

    pub(super) fn on_destinations(
        &mut self,
        items: Vec<DestinationInfo>,
        problems: Vec<String>,
        kinds: Vec<String>,
    ) {
        self.destinations = items;
        self.destination_problems = problems;
        self.storage_kinds = kinds;
        if self
            .deleting_storage
            .as_ref()
            .is_some_and(|d| !self.destinations.iter().any(|i| &i.name == d))
        {
            self.deleting_storage = None;
        }
        if self.storage_dialog == Some(None) {
            self.storage_dialog = Some(self.destinations.first().map(|d| d.name.clone()));
        }
        if self
            .export
            .destination
            .as_ref()
            .is_some_and(|d| !self.destinations.iter().any(|i| &i.name == d))
        {
            self.export.destination = None;
        }
    }

    // ---- Storage connections dialog ----------------------------------------------------------

    pub fn open_storage_dialog(&mut self) {
        self.storage_dialog = Some(self.destinations.first().map(|d| d.name.clone()));
    }

    pub fn close_storage_dialog(&mut self) {
        self.storage_dialog = None;
        self.storage_form = None;
        self.deleting_storage = None;
    }

    pub fn select_storage(&mut self, name: &str) {
        if self.destinations.iter().any(|d| d.name == name) {
            self.storage_dialog = Some(Some(name.to_owned()));
        }
    }

    pub fn test_destination(&mut self, name: &str) {
        if matches!(self.destination_tests.get(name), Some(TestState::Testing)) {
            return;
        }
        if self.destinations.iter().any(|d| d.name == name) {
            self.destination_tests
                .insert(name.to_owned(), TestState::Testing);
            self.outbox.push(Command::TestDestination(name.to_owned()));
        }
    }
}
