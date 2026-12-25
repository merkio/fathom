//! Messages exchanged between the UI thread and the background runtime.
//!
//! Errors cross the bridge as display strings: the UI only shows them.

use application::export::ExportFormat;
use application::ports::{BackupRecord, HistoryEntry, Listing, ModelInfo};
use application::usecases::{
    AiSettings, AssistReply, AssistTask, BackupDone, BackupList, BackupOptions, BackupRequest,
    InlineCompletion, InlineSettings, PromptPreview, RestoreCheck, RestoreDone, RestorePhase,
    RestoreRequest, SavedTab, UiPrefs,
};
use domain::{
    ChatMessage, ConnectionId, ConnectionProfile, DatabaseList, DriverKind, ModelId, ProviderId,
    QueryResult, SchemaTree,
};
use secrecy::SecretString;
use serde::{Deserialize, Serialize};

/// An open database session, as known to the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SessionId(pub u64);

/// An editor tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TabId(pub u64);

/// One job (an export, a backup or a restore), chosen by the front end that starts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct JobId(pub u64);

/// What a job does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobKind {
    Export,
    Backup,
    Restore,
}

/// Where a job is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobStatus {
    /// Waiting for a free slot.
    Queued,
    Running {
        /// An export that runs in a tab's session, and ends if that session does.
        holds_session: bool,
    },
    Exported(ExportOutcome),
    BackedUp(BackupOutcome),
    Restored(RestoreOutcome),
}

/// One job as the backend knows it. On a server jobs outlive the page that started them, so a
/// new connection is told about them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobInfo {
    pub job: JobId,
    pub kind: JobKind,
    pub connection: ConnectionId,
    /// The database it works on, when known.
    pub database: Option<String>,
    pub destination: String,
    /// The file of an export, the database of a backup or restore.
    pub label: String,
    pub status: JobStatus,
    /// Progress so far.
    #[serde(with = "domain::wire::text")]
    pub rows: u64,
    #[serde(with = "domain::wire::text")]
    pub bytes: u64,
    #[serde(with = "domain::wire::optional_text")]
    pub total: Option<u64>,
    pub phase: Option<RestorePhase>,
}

/// One AI request, from the click on "Ask" to its finished reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AiId(pub u64);

/// What the user asked the assistant to do, with owned data so it can cross threads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiTask {
    Generate {
        question: String,
        current_sql: Option<String>,
    },
    Explain {
        sql: String,
    },
    Optimize {
        sql: String,
    },
    Fix {
        sql: String,
        error: String,
    },
    Chat {
        history: Vec<ChatMessage>,
        question: String,
    },
}

impl AiTask {
    pub fn as_task(&self) -> AssistTask<'_> {
        match self {
            AiTask::Generate {
                question,
                current_sql,
            } => AssistTask::Generate {
                question,
                current_sql: current_sql.as_deref(),
            },
            AiTask::Explain { sql } => AssistTask::Explain { sql },
            AiTask::Optimize { sql } => AssistTask::Optimize { sql },
            AiTask::Fix { sql, error } => AssistTask::Fix { sql, error },
            AiTask::Chat { history, question } => AssistTask::Chat { history, question },
        }
    }
}

/// Everything a request needs. The schema is metadata only; `sample_rows` is `Some` only when
/// the user opted in for this single request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiAsk {
    pub id: AiId,
    pub provider: ProviderId,
    pub model: ModelId,
    /// The kind of database the query is for; the backend resolves its dialect.
    pub driver: DriverKind,
    pub schema: SchemaTree,
    pub task: AiTask,
    pub sample_rows: Option<QueryResult>,
}

/// UI to backend. `Debug` is safe: `SecretString` redacts itself.
#[derive(Debug, Serialize, Deserialize)]
pub enum Command {
    LoadConnections,
    SaveConnection {
        profile: ConnectionProfile,
        #[serde(with = "application::secret_wire::option")]
        password: Option<SecretString>,
    },
    DeleteConnection(ConnectionId),
    TestConnection {
        profile: ConnectionProfile,
        #[serde(with = "application::secret_wire::option")]
        password: Option<SecretString>,
    },
    Connect(ConnectionId),
    /// Opens another session of a connection, in the named database.
    OpenDatabase {
        connection: ConnectionId,
        database: String,
    },
    Disconnect(SessionId),
    LoadSchema(SessionId),
    /// Lists the databases of the session's server.
    LoadDatabases(SessionId),
    /// Makes `database` the one the connection starts in.
    SetDefaultDatabase {
        connection: ConnectionId,
        database: String,
    },
    /// The editor tabs a connection had when it was last open.
    LoadTabs(ConnectionId),
    SaveTabs {
        connection: ConnectionId,
        tabs: Vec<SavedTab>,
    },
    Execute {
        tab: TabId,
        session: SessionId,
        connection: ConnectionId,
        text: String,
    },
    /// Cancels the tab's statement, whether it runs or still waits for the session. Nothing
    /// else running in the session is stopped.
    Cancel {
        session: SessionId,
        tab: TabId,
    },
    LoadHistory(ConnectionId),
    /// Starts an AI request; the reply streams back as `AiText` events.
    AiAsk(Box<AiAsk>),
    /// Stops a running AI request; the partial reply is delivered as `AiFinished`.
    AiStop(AiId),
    /// Builds the exact prompt a request would send, without sending anything.
    AiPreview(Box<AiAsk>),
    LoadAiSettings,
    SaveAiSettings(AiSettings),
    SaveApiKey {
        provider: ProviderId,
        #[serde(with = "application::secret_wire::one")]
        key: SecretString,
    },
    ClearApiKey(ProviderId),
    LoadApiKeyStatus(ProviderId),
    ListModels(ProviderId),
    /// Asks for an inline completion at `cursor` (byte offset) of `text`. The use case refuses,
    /// without contacting any provider, unless inline suggestions are enabled.
    InlineSuggest {
        id: AiId,
        session: SessionId,
        text: String,
        cursor: usize,
    },
    /// Cancels a pending or running inline request (it became stale).
    InlineCancel(AiId),
    LoadInlineSettings,
    SaveInlineSettings(InlineSettings),
    LoadUiPrefs,
    SaveUiPrefs(UiPrefs),
    /// Which databases of an instance the explorer shows.
    LoadVisibility(ConnectionId),
    /// Applies the user's reviewed row edits (never sent without their explicit action).
    ApplyChanges {
        tab: TabId,
        session: SessionId,
        changes: domain::TableChanges,
    },
    SaveVisibility {
        connection: ConnectionId,
        visible: Vec<String>,
    },
    /// Writes data to a new file in a configured destination, as a job of its own: it reports
    /// with `ExportStarted`, `ExportProgress` and `ExportFinished`. Existing files are never
    /// overwritten. Closing the connection cancels it.
    StartExport {
        job: JobId,
        /// The session of the tab (or of the explorer's database). The export uses a session
        /// of its own, unless this one may hold state a new one lacks; then it runs in this one
        /// and other work on it waits.
        session: SessionId,
        /// The tab whose result is exported (`None` for a whole table).
        tab: Option<TabId>,
        /// The user confirmed that a statement Fathom cannot understand is executed again.
        confirmed: bool,
        connection: ConnectionId,
        /// The database of the server the data is in (`None`: the connection's default).
        database: Option<String>,
        source: ExportSource,
        /// The configured destination's name.
        destination: String,
        /// Folder inside the destination (may be empty).
        folder: String,
        /// File name (empty: a default; a missing extension is added).
        name: String,
        format: ExportFormat,
        /// The table the rows came from, for the SQL format.
        table: Option<String>,
    },
    /// Cancels a job of any kind.
    CancelExport(JobId),
    /// The running and recently finished jobs.
    LoadJobs,
    /// What can be backed up of one database, for the dialog.
    LoadBackupOptions {
        connection: ConnectionId,
        database: String,
    },
    /// Backs up one database, as a job: `JobRunning`, `JobProgress`, `BackupFinished`.
    StartBackup {
        job: JobId,
        request: BackupRequest,
    },
    /// The backups in a storage connection, found by their manifests.
    ListBackups(String),
    /// What a restore would meet. Changes nothing.
    CheckRestore(RestoreRequest),
    /// Restores a backup, as a job: `JobRunning`, `JobProgress`, `RestoreFinished`. Only sent
    /// by the user's explicit action.
    StartRestore {
        job: JobId,
        request: RestoreRequest,
    },
    /// Deletes a backup (only sent after the user confirmed it).
    DeleteBackup {
        destination: String,
        path: String,
    },
    LoadBackupHistory,
    /// Saves the text as a new `.sql` file in a destination.
    SaveScript {
        destination: String,
        folder: String,
        name: String,
        text: String,
    },
    /// Lists the `.sql` files of a destination.
    ListScripts(String),
    /// Reads a script. It is never run.
    OpenScript {
        destination: String,
        path: String,
    },
    /// Deletes a script (only sent after the user confirmed it).
    DeleteScript {
        destination: String,
        path: String,
    },
    /// Lists the configured export destinations.
    LoadDestinations,
    LoadSavedQueries,
    /// Saves a query under a name (`id`: update that one; `None`: a new one).
    SaveQuery {
        tab: TabId,
        draft: application::usecases::SaveDraft,
    },
    DeleteSavedQuery(domain::SavedQueryId),
    /// Checks that a destination can be written to.
    TestDestination(String),
    /// Saves a storage connection from the form (new or edited), then re-sends the list.
    SaveStorage(application::usecases::ConnectionDraft),
    DeleteStorage(String),
    /// Tests the form's values without saving.
    TestStorageDraft(application::usecases::ConnectionDraft),
}

/// Which rows an export holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ExportSource {
    /// Run this statement again, without the grid's row limit (may hold more than the grid).
    Query(String),
    /// Every row of a table or view.
    Table { schema: String, table: String },
    /// Exactly these rows, already on screen (the user's selection).
    Rows(domain::QueryResult),
}

impl Command {
    /// Commands that write settings or keys, or register and cancel jobs. The backend runs them
    /// one after another in the order they were sent; every other command runs concurrently as
    /// its own task.
    pub fn is_ordered(&self) -> bool {
        matches!(
            self,
            // A job is registered before a later cancel or disconnect is looked at.
            Command::StartExport { .. }
                | Command::StartBackup { .. }
                | Command::StartRestore { .. }
                | Command::CancelExport(_)
                | Command::SaveAiSettings(_)
                | Command::SaveInlineSettings(_)
                | Command::SaveUiPrefs(_)
                | Command::SaveVisibility { .. }
                | Command::SetDefaultDatabase { .. }
                | Command::SaveTabs { .. }
                | Command::SaveQuery { .. }
                | Command::DeleteSavedQuery(_)
                | Command::SaveApiKey { .. }
                | Command::ClearApiKey(_)
        )
    }
}

/// A finished export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportDone {
    /// Where the file ended up (a path, an `s3://` URL, ...), for display.
    pub location: String,
    #[serde(with = "domain::wire::text")]
    pub rows: u64,
    #[serde(with = "domain::wire::text")]
    pub bytes: u64,
    /// More rows existed than the configured cap allowed.
    pub truncated: bool,
}

/// How an export ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportOutcome {
    Done(ExportDone),
    /// Stopped on request (or because its connection was closed); no file was left.
    Cancelled,
    /// Failed; no file was left.
    Failed(String),
}

/// How a backup ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackupOutcome {
    Done(BackupDone),
    /// No file was left.
    Cancelled,
    Failed(String),
}

/// How a restore ended. The messages say what was left behind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RestoreOutcome {
    Done(RestoreDone),
    Cancelled(String),
    Failed(String),
}

/// Backend to UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Event {
    /// Jobs the front end may not know of: sent to a new connection, to others when one starts
    /// a job, and as the answer to `LoadJobs`.
    Jobs(Vec<JobInfo>),
    /// What was wrong with connections declared in `fathom.toml`.
    ConnectionProblems(Vec<String>),
    Connections(Result<Vec<ConnectionProfile>, String>),
    Saved(Result<ConnectionProfile, String>),
    Deleted(Result<ConnectionId, String>),
    TestFinished(Result<(), String>),
    Connected {
        connection: ConnectionId,
        result: Result<SessionId, String>,
    },
    DatabaseOpened {
        connection: ConnectionId,
        database: String,
        result: Result<SessionId, String>,
    },
    Disconnected(SessionId),
    Databases {
        session: SessionId,
        result: Result<DatabaseList, String>,
    },
    /// The connection with its new default database.
    DefaultDatabaseSaved(Result<ConnectionProfile, String>),
    Tabs {
        connection: ConnectionId,
        result: Result<Vec<SavedTab>, String>,
    },
    Schema {
        session: SessionId,
        result: Result<SchemaTree, String>,
    },
    QueryFinished {
        tab: TabId,
        result: Result<QueryResult, String>,
    },
    History {
        connection: ConnectionId,
        result: Result<Vec<HistoryEntry>, String>,
    },
    /// A piece of a streaming AI reply.
    AiText {
        id: AiId,
        text: String,
    },
    /// The AI request ended: the parsed reply, or an error (text already streamed stays).
    AiFinished {
        id: AiId,
        result: Result<AssistReply, String>,
    },
    AiPreview(PromptPreview),
    AiSettings(Result<AiSettings, String>),
    /// Whether a key is stored for the provider (`None`: it needs none).
    ApiKeyStatus {
        provider: ProviderId,
        set: Option<bool>,
    },
    Models {
        provider: ProviderId,
        result: Result<Vec<ModelInfo>, String>,
    },
    /// Plain confirmation or failure of a settings action.
    Notice(Result<String, String>),
    /// The inline completion as it grows.
    InlineText {
        id: AiId,
        completion: InlineCompletion,
    },
    /// The inline request ended. `error` is `None` for success and for "suggestions are off".
    InlineDone {
        id: AiId,
        error: Option<String>,
    },
    InlineSettings(Result<InlineSettings, String>),
    UiPrefs(Result<UiPrefs, String>),
    ChangesApplied {
        tab: TabId,
        result: Result<domain::ApplyOutcome, String>,
    },
    /// `None`: the user has not chosen yet (everything is shown).
    Visibility {
        connection: ConnectionId,
        result: Result<Option<Vec<String>>, String>,
    },
    SavedQueries(Result<Vec<domain::SavedQuery>, String>),
    QuerySaved {
        tab: TabId,
        result: Result<domain::SavedQuery, String>,
    },
    Destinations {
        items: Vec<application::registry::DestinationInfo>,
        problems: Vec<String>,
        /// The adapter kinds the user may add.
        kinds: Vec<String>,
    },
    /// Result of saving a storage connection from the form.
    StorageSaved(Result<(), String>),
    DestinationTested {
        name: String,
        result: Result<(), String>,
    },
    /// The export left the queue and is running.
    ExportStarted {
        job: JobId,
        /// It runs in the tab's session: other statements there wait until it is done.
        holds_session: bool,
    },
    ExportProgress {
        job: JobId,
        #[serde(with = "domain::wire::text")]
        rows: u64,
        #[serde(with = "domain::wire::text")]
        bytes: u64,
    },
    ExportFinished {
        job: JobId,
        outcome: ExportOutcome,
    },
    BackupOptions {
        connection: ConnectionId,
        database: String,
        result: Result<BackupOptions, String>,
    },
    /// A backup or restore left the queue and is running.
    JobRunning {
        job: JobId,
    },
    JobProgress {
        job: JobId,
        /// For a restore: whether it still checks the file or restores it.
        phase: Option<RestorePhase>,
        #[serde(with = "domain::wire::text")]
        bytes: u64,
        /// The size of the data file, when it is known.
        #[serde(with = "domain::wire::optional_text")]
        total: Option<u64>,
    },
    BackupFinished {
        job: JobId,
        outcome: BackupOutcome,
    },
    RestoreFinished {
        job: JobId,
        connection: ConnectionId,
        database: String,
        outcome: RestoreOutcome,
    },
    /// Sessions on an overwritten database were closed and opened again.
    SessionsReopened {
        database: String,
        sessions: Vec<SessionId>,
    },
    /// A session closed for a restore could not be opened again.
    SessionClosed(SessionId),
    Backups {
        destination: String,
        result: Result<BackupList, String>,
    },
    RestoreChecked {
        request: RestoreRequest,
        /// Boxed: it carries a whole manifest, far more than other events.
        result: Result<Box<RestoreCheck>, String>,
    },
    BackupDeleted {
        destination: String,
        path: String,
        result: Result<(), String>,
    },
    BackupHistory(Result<Vec<BackupRecord>, String>),
    /// Where the saved script is.
    ScriptSaved(Result<String, String>),
    Scripts {
        destination: String,
        result: Result<Listing, String>,
    },
    ScriptOpened {
        destination: String,
        path: String,
        result: Result<String, String>,
    },
    ScriptDeleted {
        destination: String,
        path: String,
        result: Result<(), String>,
    },
}
