//! Background runtime: receives `Command`s, runs use cases on a tokio runtime and answers with
//! `Event`s. The UI thread only ever does non-blocking channel operations.
//!
//! A [`Host`] is the use cases with what belongs to the machine: the jobs and their slots. Each
//! front end attached to it has its own sessions, tabs and AI requests, which end with it; jobs
//! go on. The desktop app has a host of its own with one front end ([`Backend::spawn`]).

use std::collections::HashMap;
use std::ops::Deref;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use application::error::UseCaseError;
use application::error_text::describe;
use application::ports::{DbError, DbSession, IntrospectScope, LlmChunk};
use application::redact::redact;
use application::usecases::{AssistRequest, InlineRequest, SavedTab, UiPrefs, UseCases};
use domain::{ConnectionId, Dialect, QueryRequest, SchemaTree};
use futures::StreamExt;
use tokio::sync::{Mutex, Semaphore, mpsc, oneshot, watch};

use client_core::{AiAsk, AiId, Command, Event, Gateway, Notify, SessionId, TabId};

mod backups;
mod exports;
mod jobs_log;
mod scripts;
mod sessions;

use exports::Jobs;
use jobs_log::{Board, ClientId};
use sessions::{Ran, SessionState, Tabs};

const HISTORY_LIMIT: usize = 200;
/// Exports that run at once; further ones wait their turn.
const RUNNING_EXPORTS: usize = 4;
/// How long quitting waits for jobs to stop and clean up.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(5);
/// How long a running statement of a session has to end before the session is let go.
const SESSION_WAIT: Duration = Duration::from_secs(10);

struct OpenSession {
    /// The front end it belongs to.
    client: ClientId,
    connection: ConnectionId,
    /// The database it was opened in (`None`: whichever the server chose).
    database: Option<String>,
    session: Box<dyn DbSession>,
    state: SessionState,
    dialect: Dialect,
    /// Per-connection read-only mode: only plain reads may run.
    read_only: bool,
    /// Per-connection override of inline suggestions.
    inline_override: Option<bool>,
    /// The latest loaded schema, so inline requests need not carry it.
    schema: std::sync::Mutex<Option<Arc<SchemaTree>>>,
}

/// What all front ends of a host share.
struct HostState {
    use_cases: Arc<UseCases>,
    sessions: Mutex<HashMap<SessionId, Arc<OpenSession>>>,
    next_session: AtomicU64,
    next_client: AtomicU64,
    /// Export jobs that have not ended.
    jobs: Jobs,
    export_slots: Semaphore,
    /// Databases being restored into, and the sessions closed for it.
    restoring: backups::Restoring,
    board: Board,
}

impl HostState {
    fn new(use_cases: Arc<UseCases>) -> Arc<Self> {
        Arc::new(Self {
            use_cases,
            sessions: Mutex::new(HashMap::new()),
            next_session: AtomicU64::new(1),
            next_client: AtomicU64::new(1),
            jobs: Jobs::default(),
            export_slots: Semaphore::new(RUNNING_EXPORTS),
            restoring: backups::Restoring::default(),
            board: Board::default(),
        })
    }

    /// Attaches a front end and gives it the channel its events arrive on.
    fn attach(self: &Arc<Self>, notify: Notify) -> (Arc<Shared>, Receiver<Event>) {
        let (events, event_rx) = channel();
        let client = ClientId(self.next_client.fetch_add(1, Ordering::Relaxed));
        self.board.attach(client, events, notify);
        let shared = Arc::new(Shared {
            host: self.clone(),
            client,
            ai_stops: Mutex::new(HashMap::new()),
            tabs: Tabs::default(),
            gone: watch::Sender::new(false),
            stored: Mutex::default(),
        });
        (shared, event_rx)
    }

    /// Stops all jobs and waits (bounded) until they have removed what they left.
    async fn stop_jobs(&self) {
        self.jobs.cancel_all();
        let _ = tokio::time::timeout(SHUTDOWN_WAIT, self.jobs.wait()).await;
    }
}

/// One attached front end.
struct Shared {
    host: Arc<HostState>,
    client: ClientId,
    /// Running AI requests, each with the channel that stops it.
    ai_stops: Mutex<HashMap<AiId, oneshot::Sender<()>>>,
    /// The statements the tabs sent.
    tabs: Tabs,
    /// Set when the front end has gone.
    gone: watch::Sender<bool>,
    /// What this front end last loaded or saved, against which its next save is merged: a
    /// second program (or browser tab) may write the same store.
    stored: Mutex<Stored>,
}

#[derive(Default)]
struct Stored {
    tabs: HashMap<ConnectionId, Vec<SavedTab>>,
    prefs: Option<UiPrefs>,
}

impl Deref for Shared {
    type Target = HostState;

    fn deref(&self) -> &HostState {
        &self.host
    }
}

impl Shared {
    fn emit(&self, event: Event) {
        match event {
            Event::ExportStarted { .. }
            | Event::ExportProgress { .. }
            | Event::ExportFinished { .. }
            | Event::JobRunning { .. }
            | Event::JobProgress { .. }
            | Event::BackupFinished { .. }
            | Event::RestoreFinished { .. } => self.board.publish(event),
            event => self.reply(event),
        }
    }

    /// To this front end only, also for a job event that is about a refused command.
    fn reply(&self, event: Event) {
        self.board.send_to(self.client, event);
    }

    fn is_gone(&self) -> bool {
        *self.gone.borrow()
    }

    async fn session(&self, id: SessionId) -> Result<Arc<OpenSession>, String> {
        if let Some(database) = self.restoring.session(id, self.client) {
            return Err(backups::being_restored(&database));
        }
        self.sessions
            .lock()
            .await
            .get(&id)
            .filter(|open| open.client == self.client)
            .cloned()
            .ok_or_else(|| "session is closed".to_owned())
    }

    /// The front end has gone: its requests stop and its sessions close. Jobs go on, except
    /// exports that run in one of those sessions.
    async fn detach(self: &Arc<Self>) {
        // First, so that a connection still being opened is not kept.
        self.gone.send_replace(true);
        self.board.detach(self.client);
        for (_, stop) in self.ai_stops.lock().await.drain() {
            let _ = stop.send(());
        }
        self.tabs.cancel_all();
        self.jobs.abandon(self.client);
        self.restoring.forget_client(self.client);
        let mine: Vec<Arc<OpenSession>> = {
            let mut sessions = self.sessions.lock().await;
            let ids: Vec<SessionId> = sessions
                .iter()
                .filter(|(_, open)| open.client == self.client)
                .map(|(id, _)| *id)
                .collect();
            ids.iter().filter_map(|id| sessions.remove(id)).collect()
        };
        for open in mine {
            close_busy(self, open).await;
        }
    }
}

/// Closes a session that may still be running something: it is asked to stop, and closed once
/// its last user has let go.
async fn close_busy(sh: &HostState, mut open: Arc<OpenSession>) {
    let deadline = Instant::now() + SESSION_WAIT;
    let _ = open.session.cancel().await;
    loop {
        match Arc::try_unwrap(open) {
            Ok(open) => {
                sh.use_cases.close_session.execute(open.session).await;
                return;
            }
            Err(shared) if Instant::now() < deadline => {
                open = shared;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            // Its connection closes when the last user lets go.
            Err(_) => return,
        }
    }
}

/// Runs the commands of one front end until it drops its end of the channel.
async fn serve(shared: Arc<Shared>, mut commands: mpsc::UnboundedReceiver<Command>) {
    while let Some(command) = commands.recv().await {
        // Noted in arrival order: a cancel must find the statement it means.
        match &command {
            Command::Execute { tab, .. } => shared.tabs.sent(*tab),
            Command::Cancel { tab, .. } => shared.tabs.cancel(*tab),
            _ => {}
        }
        if command.is_ordered() {
            // Quick writes run in arrival order, so a later read or write
            // always sees (or follows) an earlier one.
            handle(shared.clone(), command).await;
        } else {
            tokio::spawn(handle(shared.clone(), command));
        }
    }
}

/// The use cases served to any number of front ends on a tokio runtime. Jobs outlive the front
/// ends; [`Host::shutdown`] stops them.
#[derive(Clone)]
pub struct Host {
    state: Arc<HostState>,
    runtime: tokio::runtime::Handle,
}

impl Host {
    pub fn new(use_cases: Arc<UseCases>, runtime: tokio::runtime::Handle) -> Self {
        Self {
            state: HostState::new(use_cases),
            runtime,
        }
    }

    pub fn use_cases(&self) -> &Arc<UseCases> {
        &self.state.use_cases
    }

    /// A gateway for one front end. Dropping it closes that front end's sessions.
    pub fn connect(&self, notify: Notify) -> LocalGateway {
        let (shared, events) = self.state.attach(notify);
        let (commands, command_rx) = mpsc::unbounded_channel();
        self.runtime.spawn(async move {
            serve(shared.clone(), command_rx).await;
            shared.detach().await;
        });
        LocalGateway {
            backend: Backend {
                commands: Some(commands),
                thread: None,
            },
            events,
        }
    }

    /// Cancels the jobs and waits, a few seconds at most, until they have cleaned up.
    pub async fn shutdown(&self) {
        self.state.stop_jobs().await;
    }
}

/// Handle used by the UI to send commands. Dropping it stops the runtime thread, which first
/// cancels the export jobs.
pub struct Backend {
    commands: Option<mpsc::UnboundedSender<Command>>,
    thread: Option<JoinHandle<()>>,
}

impl Backend {
    /// Starts the runtime thread. `notify` is called after every event (the UI passes
    /// `ctx.request_repaint`). Returns the handle and the event receiver to poll each frame.
    pub fn spawn(
        use_cases: Arc<UseCases>,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> (Self, Receiver<Event>) {
        let (shared, event_rx) = HostState::new(use_cases).attach(Arc::new(notify));
        let (commands, command_rx) = mpsc::unbounded_channel::<Command>();

        let thread = std::thread::Builder::new()
            .name("fathom-runtime".into())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .worker_threads(2)
                    .build()
                else {
                    return;
                };
                runtime.block_on(async move {
                    serve(shared.clone(), command_rx).await;
                    // The front end is gone: stop the jobs so they can remove what they left.
                    shared.stop_jobs().await;
                });
                // A statement that cannot be interrupted must not hold up quitting.
                runtime.shutdown_timeout(Duration::from_secs(1));
            })
            .ok();

        (
            Self {
                commands: Some(commands),
                thread,
            },
            event_rx,
        )
    }

    /// Non-blocking.
    pub fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(command);
        }
    }

    /// Stops the runtime and waits until jobs have cleaned up (bounded).
    pub fn close(&mut self) {
        self.commands = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Message for the user: what happened and what to try, with any secret scrubbed.
fn text(e: UseCaseError) -> String {
    describe(&e).to_text()
}

fn llm_text(e: application::ports::LlmError) -> String {
    text(UseCaseError::Llm(e))
}

async fn handle(sh: Arc<Shared>, command: Command) {
    let uc = &sh.use_cases;
    match command {
        Command::LoadConnections => {
            let result = uc.list_connections.execute().await.map_err(text);
            sh.emit(Event::Connections(result));
            let problems = uc.connection_problems();
            if !problems.is_empty() {
                sh.emit(Event::ConnectionProblems(problems));
            }
        }
        Command::SaveConnection { profile, password } => {
            let result = uc
                .save_connection
                .execute(profile, password)
                .await
                .map_err(text);
            sh.emit(Event::Saved(result));
        }
        Command::DeleteConnection(id) => {
            let declared = uc
                .list_connections
                .execute()
                .await
                .is_ok_and(|all| all.iter().any(|p| p.id == id && p.declared()));
            // A declared connection is not deleted, so nothing of it stops.
            if !declared {
                sh.jobs.cancel_deleted(id);
            }
            let result = uc
                .delete_connection
                .execute(id)
                .await
                .map(|()| id)
                .map_err(text);
            sh.emit(Event::Deleted(result));
        }
        Command::TestConnection { profile, password } => {
            let result = uc
                .test_connection
                .execute(&profile, password)
                .await
                .map_err(text);
            sh.emit(Event::TestFinished(result));
        }
        Command::Connect(connection) => {
            let result = open_session(&sh, connection, None).await;
            sh.emit(Event::Connected { connection, result });
        }
        Command::OpenDatabase {
            connection,
            database,
        } => {
            let result = open_session(&sh, connection, Some(database.clone())).await;
            sh.emit(Event::DatabaseOpened {
                connection,
                database,
                result,
            });
        }
        Command::LoadDatabases(id) => {
            let result = match sh.session(id).await {
                Ok(open) => {
                    let _turn = open.state.turn.read().await;
                    open.session
                        .list_databases()
                        .await
                        .map_err(|e| text(UseCaseError::Db(e)))
                }
                Err(e) => Err(e),
            };
            sh.emit(Event::Databases {
                session: id,
                result,
            });
        }
        Command::SetDefaultDatabase {
            connection,
            database,
        } => {
            let result = uc
                .set_default_database
                .execute(connection, database)
                .await
                .map_err(text);
            sh.emit(Event::DefaultDatabaseSaved(result));
        }
        Command::LoadTabs(connection) => {
            let result = uc
                .tabs
                .load(connection)
                .await
                .map_err(|e| text(UseCaseError::Storage(e)));
            if let Ok(tabs) = &result {
                sh.stored.lock().await.tabs.insert(connection, tabs.clone());
            }
            sh.emit(Event::Tabs { connection, result });
        }
        Command::SaveTabs { connection, tabs } => {
            let mut stored = sh.stored.lock().await;
            let saved = match stored.tabs.get(&connection) {
                Some(base) => uc.tabs.save_merged(connection, base, &tabs).await,
                None => uc.tabs.save(connection, &tabs).await,
            };
            stored.tabs.insert(connection, tabs);
            if let Err(e) = saved {
                sh.emit(Event::Notice(Err(format!("Could not save the tabs: {e}"))));
            }
        }
        Command::Disconnect(id) => {
            sh.restoring.forget(id, sh.client);
            let (removed, closed) = {
                let mut sessions = sh.sessions.lock().await;
                let removed = sessions
                    .get(&id)
                    .is_some_and(|open| open.client == sh.client)
                    .then(|| sessions.remove(&id))
                    .flatten();
                let closed = removed.as_ref().map(|r| r.connection).filter(|c| {
                    // The connection is closed with its last session.
                    !sessions.values().any(|other| other.connection == *c)
                });
                (removed, closed)
            };
            if let Some(connection) = closed {
                sh.jobs.cancel_connection(connection);
            }
            // Exports running in this session end with it.
            sh.jobs.cancel_borrowers(id);
            if let Some(open) = removed {
                match Arc::try_unwrap(open) {
                    Ok(open) => uc.close_session.execute(open.session).await,
                    // Still in use by a running statement: stop it; the connection closes on drop.
                    Err(shared) => {
                        let _ = shared.session.cancel().await;
                    }
                }
            }
            sh.emit(Event::Disconnected(id));
        }
        Command::LoadSchema(id) => {
            let result = match sh.session(id).await {
                Ok(open) => {
                    let _turn = open.state.turn.read().await;
                    let loaded = uc
                        .browse_schema
                        .execute(open.session.as_ref(), IntrospectScope::All)
                        .await
                        .map_err(text);
                    if let Ok(tree) = &loaded
                        && let Ok(mut cache) = open.schema.lock()
                    {
                        *cache = Some(Arc::new(tree.clone()));
                    }
                    loaded
                }
                Err(e) => Err(e),
            };
            sh.emit(Event::Schema {
                session: id,
                result,
            });
        }
        Command::Execute {
            tab,
            session,
            connection,
            text: sql,
        } => {
            let started = std::time::Instant::now();
            let result = run_statement(&sh, tab, session, connection, sql).await;
            sh.tabs.ended(tab);
            // Never log the SQL text: it can contain sensitive literals.
            match &result {
                Ok(r) => tracing::info!(
                    session = session.0,
                    rows = r.rows.len(),
                    truncated = r.truncated,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "query finished"
                ),
                Err(message) => tracing::warn!(
                    session = session.0,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    error = %redact(message),
                    "query failed"
                ),
            }
            sh.emit(Event::QueryFinished { tab, result });
        }
        Command::Cancel { session, tab } => {
            // A statement that only waits was dropped when the command arrived.
            if sh.tabs.is_running(tab)
                && let Ok(open) = sh.session(session).await
            {
                let _ = open.session.cancel().await;
            }
        }
        Command::LoadHistory(connection) => {
            let result = uc
                .query_history
                .recent(connection, HISTORY_LIMIT)
                .await
                .map_err(text);
            sh.emit(Event::History { connection, result });
        }
        Command::AiAsk(ask) => run_ai(&sh, *ask).await,
        Command::AiStop(id) => {
            if let Some(stop) = sh.ai_stops.lock().await.remove(&id) {
                let _ = stop.send(());
            }
        }
        Command::AiPreview(ask) => {
            let dialect = uc.dialect_for(&ask.driver);
            let req = assist_request(&ask, &dialect);
            sh.emit(Event::AiPreview(uc.assistant.preview(&req)));
        }
        Command::LoadAiSettings => {
            let result = uc.ai_settings.load().await.map_err(text);
            sh.emit(Event::AiSettings(result));
        }
        Command::SaveAiSettings(settings) => {
            if let Err(e) = uc.ai_settings.save(&settings).await {
                sh.emit(Event::Notice(Err(format!(
                    "Could not save AI settings: {e}"
                ))));
            }
        }
        Command::SaveApiKey { provider, key } => {
            let result = match uc.api_keys.save(&provider, key).await {
                Ok(()) => Ok(format!("API key for {} saved", provider.as_str())),
                Err(e) => Err(format!("Could not save the API key: {e}")),
            };
            sh.emit(Event::Notice(result));
            let set = uc.api_keys.is_set(&provider).await.ok().flatten();
            sh.emit(Event::ApiKeyStatus { provider, set });
        }
        Command::ClearApiKey(provider) => {
            let result = match uc.api_keys.clear(&provider).await {
                Ok(()) => Ok(format!("API key for {} removed", provider.as_str())),
                Err(e) => Err(format!("Could not remove the API key: {e}")),
            };
            sh.emit(Event::Notice(result));
            let set = uc.api_keys.is_set(&provider).await.ok().flatten();
            sh.emit(Event::ApiKeyStatus { provider, set });
        }
        Command::LoadApiKeyStatus(provider) => {
            let set = uc.api_keys.is_set(&provider).await.ok().flatten();
            sh.emit(Event::ApiKeyStatus { provider, set });
        }
        Command::InlineSuggest {
            id,
            session,
            text: editor,
            cursor,
        } => {
            run_inline(&sh, id, session, editor, cursor).await;
        }
        Command::InlineCancel(id) => {
            if let Some(stop) = sh.ai_stops.lock().await.remove(&id) {
                let _ = stop.send(());
            }
        }
        Command::LoadInlineSettings => {
            let result = uc
                .suggest_inline
                .settings()
                .load()
                .await
                .map_err(|e| text(UseCaseError::Storage(e)));
            sh.emit(Event::InlineSettings(result));
        }
        Command::SaveInlineSettings(settings) => {
            if let Err(e) = uc.suggest_inline.settings().save(&settings).await {
                sh.emit(Event::Notice(Err(format!(
                    "Could not save the inline settings: {e}"
                ))));
            }
        }
        Command::ApplyChanges {
            tab,
            session,
            changes,
        } => {
            let count = changes.changes.len();
            let result = match sh.session(session).await {
                Ok(open) => {
                    let _turn = open.state.turn.read().await;
                    open.state.note(sql_tools::SessionEffect::Writes);
                    uc.apply_changes
                        .apply(open.session.as_ref(), open.read_only, changes)
                        .await
                        .map_err(text)
                }
                Err(e) => Err(e),
            };
            // Counts only: the values and the table contents stay out of the log.
            match &result {
                Ok(outcome) => tracing::info!(
                    session = session.0,
                    applied = outcome.applied,
                    atomic = outcome.atomic,
                    "row changes applied"
                ),
                Err(message) => tracing::warn!(
                    session = session.0,
                    requested = count,
                    error = %redact(message),
                    "row changes failed"
                ),
            }
            sh.emit(Event::ChangesApplied { tab, result });
        }
        Command::LoadVisibility(connection) => {
            let result = uc
                .explorer_visibility
                .load(connection)
                .await
                .map_err(|e| text(UseCaseError::Storage(e)));
            sh.emit(Event::Visibility { connection, result });
        }
        Command::SaveVisibility {
            connection,
            visible,
        } => {
            if let Err(e) = uc.explorer_visibility.save(connection, &visible).await {
                sh.emit(Event::Notice(Err(format!(
                    "Could not save the explorer choice: {e}"
                ))));
            }
        }
        Command::LoadUiPrefs => {
            let result = uc
                .ui_prefs
                .load()
                .await
                .map_err(|e| text(UseCaseError::Storage(e)));
            if let Ok(prefs) = &result {
                sh.stored.lock().await.prefs = Some(*prefs);
            }
            sh.emit(Event::UiPrefs(result));
        }
        Command::SaveUiPrefs(prefs) => {
            let mut stored = sh.stored.lock().await;
            let saved = match stored.prefs.replace(prefs) {
                Some(base) => uc.ui_prefs.save_changes(&base, &prefs).await,
                None => uc.ui_prefs.save(&prefs).await,
            };
            if let Err(e) = saved {
                sh.emit(Event::Notice(Err(format!(
                    "Could not save the layout settings: {e}"
                ))));
            }
        }
        Command::StartExport {
            job,
            session,
            tab,
            confirmed,
            connection,
            database,
            source,
            destination,
            folder,
            name,
            format,
            table,
        } => {
            let request = exports::Request {
                session,
                tab,
                confirmed,
                connection,
                database,
                source,
                destination,
                folder,
                name,
                format,
                table,
            };
            exports::start(&sh, job, request).await;
        }
        Command::CancelExport(job) => exports::cancel(&sh, job),
        Command::LoadJobs => sh.reply(Event::Jobs(sh.board.jobs())),
        Command::LoadBackupOptions {
            connection,
            database,
        } => backups::options(&sh, connection, database).await,
        Command::StartBackup { job, request } => backups::start_backup(&sh, job, request),
        Command::ListBackups(destination) => backups::list(&sh, destination).await,
        Command::CheckRestore(request) => backups::check(&sh, request).await,
        Command::StartRestore { job, request } => backups::start_restore(&sh, job, request),
        Command::DeleteBackup { destination, path } => {
            backups::delete(&sh, destination, path).await
        }
        Command::LoadBackupHistory => backups::history(&sh).await,
        Command::SaveScript {
            destination,
            folder,
            name,
            text,
        } => scripts::save(&sh, &destination, &folder, &name, &text).await,
        Command::ListScripts(destination) => scripts::list(&sh, destination).await,
        Command::OpenScript { destination, path } => scripts::open(&sh, destination, path).await,
        Command::DeleteScript { destination, path } => {
            scripts::delete(&sh, destination, path).await
        }
        Command::LoadSavedQueries => {
            let result = uc.saved_queries.list().await.map_err(text);
            sh.emit(Event::SavedQueries(result));
        }
        Command::SaveQuery { tab, draft } => {
            // Counts only: a saved query's name and SQL can contain sensitive literals.
            let result = uc.saved_queries.save(draft).await.map_err(text);
            tracing::info!(ok = result.is_ok(), "query saved");
            sh.emit(Event::QuerySaved { tab, result });
        }
        Command::DeleteSavedQuery(id) => match uc.saved_queries.delete(id).await {
            Ok(()) => {
                let result = uc.saved_queries.list().await.map_err(text);
                sh.emit(Event::SavedQueries(result));
            }
            Err(e) => sh.emit(Event::Notice(Err(text(e)))),
        },
        Command::LoadDestinations => {
            if let Err(e) = uc.destinations.load().await {
                sh.emit(Event::Notice(Err(text(e))));
            }
            emit_destinations(&sh);
        }
        Command::SaveStorage(draft) => match uc.destinations.save(draft).await {
            Ok(()) => {
                tracing::info!("storage connection saved");
                emit_destinations(&sh);
                sh.emit(Event::StorageSaved(Ok(())));
            }
            Err(e) => sh.emit(Event::StorageSaved(Err(text(e)))),
        },
        Command::DeleteStorage(name) => match uc.destinations.delete(&name).await {
            Ok(()) => emit_destinations(&sh),
            Err(e) => sh.emit(Event::Notice(Err(text(e)))),
        },
        Command::TestStorageDraft(draft) => {
            let result = uc.destinations.test_draft(&draft).await.map_err(text);
            tracing::info!(ok = result.is_ok(), "storage connection form tested");
            // An empty name marks the result of the form's own test.
            sh.emit(Event::DestinationTested {
                name: String::new(),
                result,
            });
        }
        Command::TestDestination(name) => {
            let result = match uc.destinations.get(&name) {
                Some(destination) => destination
                    .test()
                    .await
                    .map_err(|e| text(UseCaseError::Files(e))),
                None => Err(format!("`{name}` is not a configured destination.")),
            };
            tracing::info!(ok = result.is_ok(), "destination tested");
            sh.emit(Event::DestinationTested { name, result });
        }
        Command::ListModels(provider) => {
            let result = uc.list_models.execute(&provider).await.map_err(text);
            sh.emit(Event::Models { provider, result });
        }
    }
}

/// Runs a tab's statement in its session, once it has its turn, and notes what it ran under.
async fn run_statement(
    sh: &Shared,
    tab: TabId,
    session: SessionId,
    connection: ConnectionId,
    sql: String,
) -> Result<domain::QueryResult, String> {
    let open = sh.session(session).await?;
    let Some(_turn) = sh.tabs.turn(tab, &open).await else {
        return Err(text(UseCaseError::Db(DbError::Cancelled)));
    };
    open.state
        .note(sql_tools::session_effect(&sql, &open.dialect));
    let changes = open.state.changes();
    let result = sh
        .use_cases
        .execute_query
        .execute_guarded(
            connection,
            open.session.as_ref(),
            QueryRequest::sql(sql.clone()),
            &open.dialect,
            open.read_only,
        )
        .await
        .map_err(text);
    sh.tabs.record(
        tab,
        Ran {
            session,
            sql,
            had_state: open.state.may_differ(),
            changes,
        },
    );
    result
}

/// Opens a session of a connection, in its default database or the named one.
async fn open_session(
    sh: &Arc<Shared>,
    connection: domain::ConnectionId,
    database: Option<String>,
) -> Result<SessionId, String> {
    const GONE: &str = "the front end has gone";
    if let Some(database) = sh.restoring.database(connection, database.as_deref()) {
        return Err(backups::being_restored(&database));
    }
    let mut gone = sh.gone.subscribe();
    let opened = tokio::select! {
        opened = new_session(sh, sh.client, connection, database) => opened,
        // Dropping the attempt closes what it had opened.
        _ = gone.wait_for(|gone| *gone) => return Err(GONE.into()),
    };
    match opened {
        Ok(open) => {
            let id = SessionId(sh.next_session.fetch_add(1, Ordering::Relaxed));
            let mut sessions = sh.sessions.lock().await;
            // Looked at under the lock: `detach` sets this before it takes the sessions.
            if sh.is_gone() {
                drop(sessions);
                sh.use_cases.close_session.execute(open.session).await;
                return Err(GONE.into());
            }
            sessions.insert(id, Arc::new(open));
            tracing::info!(connection = %connection.0, session = id.0, "connected");
            Ok(id)
        }
        Err(e) => {
            let message = text(e);
            tracing::warn!(connection = %connection.0, error = %redact(&message), "connect failed");
            Err(message)
        }
    }
}

async fn new_session(
    sh: &HostState,
    client: ClientId,
    connection: domain::ConnectionId,
    database: Option<String>,
) -> Result<OpenSession, UseCaseError> {
    let uc = &sh.use_cases;
    let (profile, session) = uc.open_session.execute_in(connection, database).await?;
    Ok(OpenSession {
        client,
        connection,
        database: profile.database.clone(),
        session,
        state: SessionState::default(),
        dialect: uc.dialect_for(&profile.driver_kind),
        read_only: profile.read_only(),
        inline_override: profile.inline_ai(),
        schema: std::sync::Mutex::new(None),
    })
}

fn emit_destinations(sh: &Arc<Shared>) {
    let uc = &sh.use_cases;
    sh.emit(Event::Destinations {
        items: uc.destinations.list(),
        problems: uc.destinations.problems(),
        kinds: uc.destinations.kinds(),
    });
}

fn assist_request<'a>(ask: &'a AiAsk, dialect: &'a Dialect) -> AssistRequest<'a> {
    AssistRequest {
        provider: ask.provider.clone(),
        model: ask.model.clone(),
        dialect,
        schema: &ask.schema,
        task: ask.task.as_task(),
        sample_rows: ask.sample_rows.as_ref(),
        max_tokens: None,
    }
}

/// Streams one AI reply, forwarding text as it arrives. The reply is parsed and classified when
/// the stream ends, or when the user stops it. Nothing here runs SQL.
async fn run_ai(sh: &Arc<Shared>, ask: AiAsk) {
    let uc = &sh.use_cases;
    let id = ask.id;
    // Provider and model only; never the prompt, the schema or any row data.
    tracing::info!(
        provider = ask.provider.as_str(),
        model = ask.model.as_str(),
        "ai request started"
    );
    // The backend knows the dialects; the front end only names the database kind.
    let dialect = uc.dialect_for(&ask.driver);
    let req = assist_request(&ask, &dialect);
    let mut stream = match uc.assistant.stream(&req) {
        Ok(s) => s,
        Err(e) => {
            sh.emit(Event::AiFinished {
                id,
                result: Err(text(e)),
            });
            return;
        }
    };
    let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
    sh.ai_stops.lock().await.insert(id, stop_tx);

    let mut reply = String::new();
    let mut usage = None;
    let mut stopped = false;
    let mut failure = None;
    loop {
        tokio::select! {
            chunk = stream.next() => match chunk {
                Some(Ok(LlmChunk::Text(t))) => {
                    reply.push_str(&t);
                    sh.emit(Event::AiText { id, text: t });
                }
                Some(Ok(LlmChunk::Usage(u))) => usage = Some(u),
                Some(Ok(LlmChunk::Done)) | None => break,
                Some(Err(e)) => {
                    failure = Some(llm_text(e));
                    break;
                }
            },
            _ = &mut stop_rx => {
                stopped = true;
                break;
            }
        }
    }
    // Dropping the stream closes the connection, which cancels the request.
    drop(stream);
    sh.ai_stops.lock().await.remove(&id);

    let result = match failure {
        Some(e) => Err(e),
        None => {
            let mut finished = uc.assistant.finish(&reply, &dialect, usage);
            if stopped {
                let note = "Stopped by you; the reply is incomplete.";
                finished.warning = Some(match finished.warning.take() {
                    Some(w) => format!("{note} {w}"),
                    None => note.to_owned(),
                });
            }
            Ok(finished)
        }
    };
    match &result {
        Ok(reply) => tracing::info!(
            has_sql = reply.sql.is_some(),
            input_tokens = reply.usage.map_or(0, |u| u.input_tokens),
            output_tokens = reply.usage.map_or(0, |u| u.output_tokens),
            "ai request finished"
        ),
        Err(message) => tracing::warn!(error = %redact(message), "ai request failed"),
    }
    sh.emit(Event::AiFinished { id, result });
}

/// Streams one inline completion. Cancelling (a newer keystroke made it stale) drops the stream,
/// which closes the connection. When suggestions are off the use case refuses before any provider
/// is contacted and this reports a quiet "done".
async fn run_inline(sh: &Arc<Shared>, id: AiId, session: SessionId, editor: String, cursor: usize) {
    let uc = &sh.use_cases;
    let Ok(open) = sh.session(session).await else {
        sh.emit(Event::InlineDone { id, error: None });
        return;
    };
    let schema = open.schema.lock().ok().and_then(|g| g.clone());
    let Some(schema) = schema else {
        // No schema yet: nothing useful to ask.
        sh.emit(Event::InlineDone { id, error: None });
        return;
    };
    let request = InlineRequest {
        dialect: &open.dialect,
        schema: &schema,
        text: &editor,
        cursor,
        connection_override: open.inline_override,
    };
    let mut stream = match uc.suggest_inline.start(&request).await {
        Ok(s) => s,
        Err(application::error::UseCaseError::Blocked(_)) => {
            sh.emit(Event::InlineDone { id, error: None });
            return;
        }
        Err(e) => {
            sh.emit(Event::InlineDone {
                id,
                error: Some(text(e)),
            });
            return;
        }
    };
    let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
    sh.ai_stops.lock().await.insert(id, stop_tx);

    let mut failure = None;
    loop {
        tokio::select! {
            item = stream.next() => match item {
                Some(Ok(completion)) => sh.emit(Event::InlineText { id, completion }),
                Some(Err(e)) => {
                    failure = Some(llm_text(e));
                    break;
                }
                None => break,
            },
            _ = &mut stop_rx => break,
        }
    }
    drop(stream);
    sh.ai_stops.lock().await.remove(&id);
    sh.emit(Event::InlineDone { id, error: failure });
}

/// A [`Gateway`] that runs the use cases in this process, on a background runtime.
pub struct LocalGateway {
    backend: Backend,
    events: Receiver<Event>,
}

impl LocalGateway {
    /// Starts the runtime thread. `notify` is called after every event.
    pub fn spawn(use_cases: Arc<UseCases>, notify: Notify) -> Self {
        let (backend, events) = Backend::spawn(use_cases, move || notify());
        Self { backend, events }
    }
}

impl Gateway for LocalGateway {
    fn send(&self, command: Command) {
        self.backend.send(command);
    }

    fn try_recv(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    fn close(&mut self) {
        self.backend.close();
    }
}
