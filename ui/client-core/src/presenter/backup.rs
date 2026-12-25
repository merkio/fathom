//! Backing up and restoring: the two dialogs, the backup history, and what a restore changes.
//!
//! A backup is one job per database. A restore is reviewed first: the backend says what it
//! would meet (and what is refused), and only then, with the database's name typed where it is
//! about to be overwritten, can it be started. The use case checks all of it again.

use std::collections::BTreeSet;

use application::ports::BackupRecord;
use application::usecases::{
    BackupDone, BackupList, BackupOptions, BackupRequest, RestoreCheck, RestoreMode, RestorePhase,
    RestoreRequest,
};
use domain::{BackupContent, ConnectionId, DatabaseModel, TableName};

use super::{ExportDone, ExportJob, JobKind, JobState, Load, Presenter, Status};
use crate::bridge::{BackupOutcome, Command, JobId, RestoreOutcome, SessionId};

#[derive(Debug)]
pub struct BackupDialog {
    pub connection: ConnectionId,
    /// The databases that can be backed up, and whether each is ticked.
    pub databases: Vec<(String, bool)>,
    /// What the engine supports, and the tables of the one ticked database.
    pub options: Load<BackupOptions>,
    /// The database the options (and so the tables) were asked for.
    options_for: String,
    pub content: BackupContent,
    /// A [`domain::DumpFormat::id`].
    pub format: String,
    /// Only the tables in `tables`.
    pub choose_tables: bool,
    pub tables: BTreeSet<TableName>,
    pub destination: Option<String>,
    pub folder: String,
    pub error: Option<String>,
}

impl BackupDialog {
    pub fn picked(&self) -> Vec<&str> {
        self.databases
            .iter()
            .filter(|(_, picked)| *picked)
            .map(|(name, _)| name.as_str())
            .collect()
    }

    /// Tables can be chosen: the engine allows it and one database is ticked.
    pub fn can_choose_tables(&self) -> bool {
        matches!(&self.options, Load::Ready(o) if o.capabilities.choose_tables)
            && self.picked() == [self.options_for.as_str()]
    }
}

#[derive(Debug)]
pub struct RestoreDialog {
    pub destination: Option<String>,
    pub list: Load<BackupList>,
    /// The chosen backup's folder.
    pub selected: Option<String>,
    pub connection: Option<ConnectionId>,
    pub mode: RestoreMode,
    pub database: String,
    /// What the user typed to allow overwriting.
    pub confirmation: String,
    pub owners: bool,
    /// What the last review found; `None` until one is asked for.
    pub check: Option<Load<RestoreCheck>>,
    /// Deleting the chosen backup, waiting for confirmation.
    pub confirm_delete: bool,
    /// The restore started from the dialog.
    pub job: Option<JobId>,
}

impl RestoreDialog {
    /// The request as the dialog's fields say it, when they say enough.
    fn request(&self) -> Option<RestoreRequest> {
        let database = self.database.clone();
        if database.trim().is_empty() {
            return None;
        }
        Some(RestoreRequest {
            destination: self.destination.clone()?,
            path: self.selected.clone()?,
            connection: self.connection?,
            database,
            mode: self.mode,
            confirmation: None,
            owners: self.owners,
        })
    }

    /// The reviewed restore may be started: nothing refuses it, and what has to be typed is.
    pub fn ready(&self) -> bool {
        match &self.check {
            Some(Load::Ready(check)) => {
                self.job.is_none()
                    && check.refusal.is_none()
                    && check
                        .confirm
                        .as_ref()
                        .is_none_or(|name| *name == self.confirmation)
            }
            _ => false,
        }
    }
}

impl Presenter {
    /// Whether there is a connection whose databases could be backed up now.
    fn backup_connection(&self) -> Option<ConnectionId> {
        self.selected_tab()
            .map(|t| t.connection)
            .or_else(|| self.open.first().map(|o| o.connection))
    }

    /// The databases of a connection that the backup dialog offers.
    fn backup_candidates(&self, connection: ConnectionId) -> Vec<String> {
        let profile = self.connections.iter().find(|p| p.id == connection);
        let single = self.model_of(connection) == DatabaseModel::Single;
        let listed = self.databases.get(&connection).filter(|_| !single);
        match listed {
            Some(list) => list
                .iter()
                .filter(|d| d.accessible && (!d.system || self.prefs.all_databases))
                .map(|d| d.name.clone())
                .collect(),
            None => profile
                .and_then(|p| p.database.clone())
                .filter(|d| !d.is_empty())
                .into_iter()
                .collect(),
        }
    }

    fn database_of_selected(&self, connection: ConnectionId) -> Option<String> {
        self.selected_tab()
            .filter(|t| t.connection == connection)
            .and_then(|t| t.database.clone())
            .or_else(|| {
                self.connections
                    .iter()
                    .find(|p| p.id == connection)
                    .and_then(|p| p.database.clone())
            })
    }

    /// Opens the backup dialog for a server, with `database` (else the current one) ticked.
    pub fn open_backup_dialog(&mut self, connection: Option<ConnectionId>, database: Option<&str>) {
        let Some(connection) = connection.or_else(|| self.backup_connection()) else {
            self.status = Some(Status::Error("Connect to a server first.".into()));
            return;
        };
        let wanted = database
            .map(str::to_owned)
            .or_else(|| self.database_of_selected(connection));
        let mut names = self.backup_candidates(connection);
        if let Some(wanted) = &wanted
            && !names.contains(wanted)
            && database.is_some()
        {
            names.push(wanted.clone());
        }
        if names.is_empty() {
            self.status = Some(Status::Error(
                "The databases of this server are not known yet; connect to it first.".into(),
            ));
            return;
        }
        let pick = wanted
            .filter(|w| names.contains(w))
            .or_else(|| (names.len() == 1).then(|| names[0].clone()));
        let databases = names
            .into_iter()
            .map(|name| {
                let picked = Some(&name) == pick.as_ref();
                (name, picked)
            })
            .collect();
        let destination = self.destinations.first().map(|d| d.name.clone());
        self.backup_dialog = Some(BackupDialog {
            connection,
            databases,
            options: Load::Loading,
            options_for: String::new(),
            content: BackupContent::Full,
            format: String::new(),
            choose_tables: false,
            tables: BTreeSet::new(),
            destination,
            folder: String::new(),
            error: None,
        });
        self.load_backup_options();
    }

    /// Asks what the engine supports (and the tables), for the first ticked database.
    fn load_backup_options(&mut self) {
        let Some(dialog) = self.backup_dialog.as_mut() else {
            return;
        };
        let database = dialog
            .picked()
            .first()
            .map(|d| (*d).to_owned())
            .or_else(|| dialog.databases.first().map(|d| d.0.clone()))
            .unwrap_or_default();
        // What the engine supports holds for the whole server; only the tables depend on the
        // database, and they are offered for one.
        if database == dialog.options_for
            || (dialog.picked().len() != 1 && !dialog.options_for.is_empty())
        {
            return;
        }
        dialog.options_for.clone_from(&database);
        dialog.tables.clear();
        dialog.options = Load::Loading;
        let connection = dialog.connection;
        self.outbox.push(Command::LoadBackupOptions {
            connection,
            database,
        });
    }

    pub fn toggle_backup_database(&mut self, name: &str) {
        let Some(dialog) = self.backup_dialog.as_mut() else {
            return;
        };
        if let Some(entry) = dialog.databases.iter_mut().find(|d| d.0 == name) {
            entry.1 = !entry.1;
        }
        if dialog.picked().len() != 1 {
            dialog.choose_tables = false;
        }
        self.load_backup_options();
    }

    pub fn toggle_backup_table(&mut self, table: &TableName) {
        if let Some(dialog) = self.backup_dialog.as_mut()
            && !dialog.tables.remove(table)
        {
            dialog.tables.insert(table.clone());
        }
    }

    pub fn close_backup_dialog(&mut self) {
        self.backup_dialog = None;
    }

    pub(super) fn on_backup_options(
        &mut self,
        connection: ConnectionId,
        database: &str,
        result: Result<BackupOptions, String>,
    ) {
        let Some(dialog) = self
            .backup_dialog
            .as_mut()
            .filter(|d| d.connection == connection && d.options_for == database)
        else {
            return;
        };
        match result {
            Ok(options) => {
                let capabilities = &options.capabilities;
                if !capabilities.contents.contains(&dialog.content) {
                    dialog.content = BackupContent::Full;
                }
                if !capabilities.formats.iter().any(|f| f.id == dialog.format) {
                    dialog.format = capabilities
                        .formats
                        .first()
                        .map(|f| f.id.clone())
                        .unwrap_or_default();
                }
                dialog.options = Load::Ready(options);
            }
            Err(e) => dialog.options = Load::Failed(e),
        }
    }

    /// Starts one backup per ticked database and closes the dialog; the jobs list shows them.
    pub fn start_backup(&mut self) {
        let Some(dialog) = self.backup_dialog.as_mut() else {
            return;
        };
        let databases: Vec<String> = dialog.picked().iter().map(|d| (*d).to_owned()).collect();
        let tables: Vec<TableName> = if dialog.choose_tables && dialog.can_choose_tables() {
            dialog.tables.iter().cloned().collect()
        } else {
            Vec::new()
        };
        let problem = if databases.is_empty() {
            Some("Tick at least one database.")
        } else if dialog.destination.is_none() {
            Some("Choose a storage connection.")
        } else if !matches!(dialog.options, Load::Ready(_)) {
            Some("Wait until the database has answered.")
        } else if dialog.choose_tables && tables.is_empty() {
            Some("Tick at least one table, or back up the whole database.")
        } else {
            None
        };
        if let Some(problem) = problem {
            dialog.error = Some(problem.to_owned());
            return;
        }
        let Some(destination) = dialog.destination.clone() else {
            return;
        };
        let (connection, folder, content, format) = (
            dialog.connection,
            dialog.folder.clone(),
            dialog.content,
            dialog.format.clone(),
        );
        self.backup_dialog = None;
        for database in databases {
            let request = BackupRequest {
                connection,
                database: database.clone(),
                destination: destination.clone(),
                folder: folder.clone(),
                content,
                tables: tables.clone(),
                format: format.clone(),
            };
            let job = self.add_job(JobKind::Backup, connection, &database, &destination);
            self.outbox.push(Command::StartBackup { job, request });
        }
        self.jobs_open = true;
    }

    fn add_job(
        &mut self,
        kind: JobKind,
        connection: ConnectionId,
        what: &str,
        destination: &str,
    ) -> JobId {
        let job = JobId(self.next_job);
        self.next_job += 1;
        self.jobs.push(ExportJob {
            id: job,
            kind,
            connection,
            file: what.to_owned(),
            destination: destination.to_owned(),
            rows: 0,
            bytes: 0,
            total: None,
            phase: None,
            note: None,
            state: JobState::Queued,
            session: SessionId(0),
            holds_session: false,
        });
        job
    }

    pub(super) fn on_job_running(&mut self, id: JobId) {
        if let Some(job) = self.job_mut(id)
            && job.state == JobState::Queued
        {
            job.state = JobState::Running;
        }
    }

    pub(super) fn on_job_progress(
        &mut self,
        id: JobId,
        phase: Option<RestorePhase>,
        bytes: u64,
        total: Option<u64>,
    ) {
        if let Some(job) = self.job_mut(id)
            && job.state.is_active()
        {
            job.phase = phase;
            job.bytes = bytes;
            job.total = total;
        }
    }

    pub(super) fn on_backup_finished(&mut self, id: JobId, outcome: BackupOutcome) {
        let Some(job) = self.job_mut(id) else { return };
        let database = job.file.clone();
        let status = match outcome {
            BackupOutcome::Done(BackupDone {
                location,
                size,
                warnings,
                ..
            }) => {
                job.bytes = size;
                job.note = (!warnings.is_empty()).then(|| warnings.join("\n"));
                job.state = JobState::Done(ExportDone {
                    location: location.clone(),
                    rows: 0,
                    bytes: size,
                    truncated: false,
                });
                let more = if warnings.is_empty() {
                    ""
                } else {
                    " (with warnings, see the jobs list)"
                };
                Status::Info(format!("Backed up `{database}` to {location}{more}"))
            }
            BackupOutcome::Cancelled => {
                job.state = JobState::Cancelled;
                Status::Info(format!("Backup of `{database}` cancelled"))
            }
            BackupOutcome::Failed(message) => {
                job.state = JobState::Failed(message.clone());
                Status::Error(format!("Backup of `{database}` failed: {message}"))
            }
        };
        self.status = Some(status);
        self.drop_old_jobs();
        // The list and the history, where they are showing, are out of date.
        self.refresh_backups();
        if self.backup_history.is_some() {
            self.outbox.push(Command::LoadBackupHistory);
        }
    }

    // ---- restore ------------------------------------------------------------------------------

    /// Opens the restore dialog; with a database, to restore into that one.
    pub fn open_restore_dialog(
        &mut self,
        connection: Option<ConnectionId>,
        database: Option<&str>,
    ) {
        let connection = connection
            .or_else(|| self.backup_connection())
            .or_else(|| self.connections.first().map(|c| c.id));
        self.restore_dialog = Some(RestoreDialog {
            destination: self.destinations.first().map(|d| d.name.clone()),
            list: Load::Loading,
            selected: None,
            connection,
            mode: if database.is_some() {
                RestoreMode::Existing
            } else {
                RestoreMode::NewDatabase
            },
            database: database.unwrap_or_default().to_owned(),
            confirmation: String::new(),
            owners: false,
            check: None,
            confirm_delete: false,
            job: None,
        });
        self.refresh_backups();
    }

    pub fn close_restore_dialog(&mut self) {
        self.restore_dialog = None;
    }

    /// Reads the list of backups again.
    pub fn refresh_backups(&mut self) {
        let Some(dialog) = self.restore_dialog.as_mut() else {
            return;
        };
        match dialog.destination.clone() {
            Some(destination) => {
                dialog.list = Load::Loading;
                self.outbox.push(Command::ListBackups(destination));
            }
            None => {
                dialog.list = Load::Failed("Add a storage connection first.".into());
            }
        }
    }

    pub fn choose_backup_storage(&mut self, name: &str) {
        if let Some(dialog) = self.restore_dialog.as_mut()
            && dialog.destination.as_deref() != Some(name)
        {
            dialog.destination = Some(name.to_owned());
            dialog.selected = None;
            dialog.check = None;
            self.refresh_backups();
        }
    }

    /// A name for a new database that the server does not have yet.
    fn free_name(&self, connection: ConnectionId, wanted: &str) -> String {
        let taken = |name: &str| {
            self.databases
                .get(&connection)
                .is_some_and(|list| list.iter().any(|d| d.name == name))
        };
        if !taken(wanted) {
            return wanted.to_owned();
        }
        let mut name = format!("{wanted}_restored");
        let mut n = 2;
        while taken(&name) {
            name = format!("{wanted}_restored_{n}");
            n += 1;
        }
        name
    }

    pub fn select_backup(&mut self, path: &str) {
        let Some(dialog) = self.restore_dialog.as_ref() else {
            return;
        };
        let Load::Ready(list) = &dialog.list else {
            return;
        };
        let database = list
            .entries
            .iter()
            .find(|e| e.path == path)
            .and_then(|e| e.manifest.as_ref().ok())
            .map(|m| m.database.clone());
        // A SQLite database is a file: the backup only knows its name, not where to put it.
        let suggested = database.zip(dialog.connection).and_then(|(name, c)| {
            (dialog.mode == RestoreMode::NewDatabase && self.model_of(c) != DatabaseModel::Single)
                .then(|| self.free_name(c, &name))
        });
        if let Some(dialog) = self.restore_dialog.as_mut() {
            dialog.selected = Some(path.to_owned());
            if let Some(name) = suggested {
                dialog.database = name;
            }
            dialog.confirmation.clear();
            dialog.check = None;
            dialog.confirm_delete = false;
        }
    }

    /// Changes one of the dialog's choices; what was reviewed no longer counts.
    pub fn edit_restore(&mut self, change: impl FnOnce(&mut RestoreDialog)) {
        if let Some(dialog) = self.restore_dialog.as_mut() {
            change(dialog);
            dialog.check = None;
            dialog.confirmation.clear();
        }
        self.fill_existing_file();
    }

    /// Where a database is a file, the connection's own file is the usual one to restore over.
    fn fill_existing_file(&mut self) {
        let Some(dialog) = self.restore_dialog.as_ref() else {
            return;
        };
        let Some(connection) = dialog.connection else {
            return;
        };
        if dialog.mode != RestoreMode::Existing
            || !dialog.database.is_empty()
            || self.model_of(connection) != DatabaseModel::Single
        {
            return;
        }
        let file = self
            .connections
            .iter()
            .find(|p| p.id == connection)
            .and_then(|p| p.database.clone());
        if let (Some(dialog), Some(file)) = (self.restore_dialog.as_mut(), file) {
            dialog.database = file;
        }
    }

    /// Asks what the restore would meet. Changes nothing.
    pub fn review_restore(&mut self) {
        let Some(dialog) = self.restore_dialog.as_mut() else {
            return;
        };
        match dialog.request() {
            Some(request) => {
                dialog.check = Some(Load::Loading);
                dialog.confirmation.clear();
                self.outbox.push(Command::CheckRestore(request));
            }
            None => {
                dialog.check = Some(Load::Failed(
                    "Choose a backup, a connection and a database name.".into(),
                ));
            }
        }
    }

    pub(super) fn on_restore_checked(
        &mut self,
        request: &RestoreRequest,
        result: Result<Box<RestoreCheck>, String>,
    ) {
        // An answer to fields that have changed since is dropped.
        let Some(dialog) = self
            .restore_dialog
            .as_mut()
            .filter(|d| d.request().as_ref() == Some(request) && d.check.is_some())
        else {
            return;
        };
        dialog.check = Some(match result {
            Ok(check) => Load::Ready(*check),
            Err(e) => Load::Failed(e),
        });
    }

    /// The user's explicit action after the review.
    pub fn start_restore(&mut self) {
        let Some(dialog) = self.restore_dialog.as_ref().filter(|d| d.ready()) else {
            return;
        };
        let Some(mut request) = dialog.request() else {
            return;
        };
        if let Some(Load::Ready(check)) = &dialog.check
            && check.confirm.is_some()
        {
            request.confirmation = Some(dialog.confirmation.clone());
        }
        let job = self.add_job(
            JobKind::Restore,
            request.connection,
            &request.database,
            &request.destination,
        );
        if let Some(dialog) = self.restore_dialog.as_mut() {
            dialog.job = Some(job);
        }
        self.outbox.push(Command::StartRestore { job, request });
    }

    pub(super) fn on_restore_finished(
        &mut self,
        id: JobId,
        connection: ConnectionId,
        database: &str,
        outcome: RestoreOutcome,
    ) {
        if matches!(outcome, RestoreOutcome::Done(_)) {
            self.show_new_database(connection, database);
        }
        let (state, note, status) = match outcome {
            RestoreOutcome::Done(done) => {
                let note = (!done.warnings.is_empty()).then(|| done.warnings.join("\n"));
                (
                    JobState::Done(ExportDone {
                        location: database.to_owned(),
                        rows: 0,
                        bytes: 0,
                        truncated: false,
                    }),
                    note,
                    Status::Info(format!("Restored into `{database}`")),
                )
            }
            RestoreOutcome::Cancelled(message) => (
                JobState::Cancelled,
                Some(message.clone()),
                Status::Error(message),
            ),
            RestoreOutcome::Failed(message) => (
                JobState::Failed(message.clone()),
                None,
                Status::Error(message),
            ),
        };
        if let Some(job) = self.job_mut(id) {
            if let JobState::Done(_) = state {
                job.bytes = job.total.unwrap_or(job.bytes);
            }
            job.state = state.clone();
            job.note = note;
        }
        self.status = Some(match (status, self.reconnected.take()) {
            (Status::Info(m), Some(note)) => Status::Info(format!("{m}. {note}")),
            (Status::Error(m), Some(note)) => Status::Error(format!("{m}\n{note}")),
            (status, None) => status,
        });
        self.drop_old_jobs();
        if let Some(dialog) = self.restore_dialog.as_mut()
            && dialog.job == Some(id)
        {
            dialog.job = None;
            dialog.confirmation.clear();
            dialog.check = match state {
                JobState::Failed(message) => Some(Load::Failed(message)),
                _ => None,
            };
            if matches!(self.job(id).map(|j| &j.state), Some(JobState::Done(_))) {
                self.restore_dialog = None;
            }
        }
        self.after_restore(connection, database);
    }

    /// The server changed, whether the restore worked or not.
    fn after_restore(&mut self, connection: ConnectionId, database: &str) {
        let shared = self.model_of(connection) != DatabaseModel::Isolated;
        let sessions: Vec<(SessionId, bool)> = self
            .open
            .iter()
            .filter(|o| o.connection == connection)
            .map(|o| (o.session, shared || o.database.as_deref() == Some(database)))
            .collect();
        if let Some((first, _)) = sessions.first() {
            self.load_databases(*first);
        }
        for (session, shows_it) in sessions {
            if shows_it {
                self.refresh_schema(session);
            }
        }
    }

    /// Sent just before the restore's end, whose message then says it too.
    pub(super) fn on_sessions_reopened(&mut self, database: &str, sessions: &[SessionId]) {
        for session in sessions {
            self.refresh_schema(*session);
        }
        self.reconnected = Some(format!(
            "Sessions on `{database}` were reconnected: temporary tables and open transactions \
             in them are gone."
        ));
    }

    /// A session the backend closed and could not open again.
    pub(super) fn on_session_closed(&mut self, session: SessionId) {
        let Some(connection) = self
            .open
            .iter()
            .find(|o| o.session == session)
            .map(|o| o.connection)
        else {
            return;
        };
        if self
            .open
            .iter()
            .filter(|o| o.connection == connection)
            .count()
            == 1
        {
            self.on_disconnected(session);
            return;
        }
        for tab in &mut self.tabs {
            if tab.session == Some(session) {
                tab.session = None;
                tab.grid = Default::default();
            }
        }
        self.open.retain(|o| o.session != session);
    }

    // ---- deleting and history -----------------------------------------------------------------

    pub fn request_delete_backup(&mut self) {
        if let Some(dialog) = self.restore_dialog.as_mut()
            && dialog.selected.is_some()
        {
            dialog.confirm_delete = true;
        }
    }

    pub fn cancel_delete_backup(&mut self) {
        if let Some(dialog) = self.restore_dialog.as_mut() {
            dialog.confirm_delete = false;
        }
    }

    pub fn confirm_delete_backup(&mut self) {
        let Some(dialog) = self.restore_dialog.as_mut().filter(|d| d.confirm_delete) else {
            return;
        };
        dialog.confirm_delete = false;
        if let (Some(destination), Some(path)) =
            (dialog.destination.clone(), dialog.selected.clone())
        {
            self.outbox
                .push(Command::DeleteBackup { destination, path });
        }
    }

    pub(super) fn on_backups(&mut self, destination: &str, result: Result<BackupList, String>) {
        if let Some(dialog) = self
            .restore_dialog
            .as_mut()
            .filter(|d| d.destination.as_deref() == Some(destination))
        {
            if let Ok(list) = &result
                && !dialog
                    .selected
                    .as_ref()
                    .is_some_and(|s| list.entries.iter().any(|e| &e.path == s))
            {
                dialog.selected = None;
                dialog.check = None;
            }
            dialog.list = match result {
                Ok(list) => Load::Ready(list),
                Err(e) => Load::Failed(e),
            };
        }
    }

    pub(super) fn on_backup_deleted(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => self.status = Some(Status::Info("Backup deleted".into())),
            Err(e) => self.status = Some(Status::Error(format!("Could not delete: {e}"))),
        }
        self.refresh_backups();
        if self.backup_history.is_some() {
            self.outbox.push(Command::LoadBackupHistory);
        }
    }

    pub fn open_backup_history(&mut self) {
        self.backup_history = Some(Load::Loading);
        self.outbox.push(Command::LoadBackupHistory);
    }

    pub fn close_backup_history(&mut self) {
        self.backup_history = None;
    }

    pub(super) fn on_backup_history(&mut self, result: Result<Vec<BackupRecord>, String>) {
        if self.backup_history.is_some() {
            self.backup_history = Some(match result {
                Ok(records) => Load::Ready(records),
                Err(e) => Load::Failed(e),
            });
        }
    }
}
