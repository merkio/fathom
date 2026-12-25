//! Backup and restore jobs, and what happens to the sessions on a database that is overwritten:
//! they are closed just before it is changed and opened again, under the same ids, afterwards,
//! so tabs keep working.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use application::error::UseCaseError;
use application::ports::FileStorage;
use application::usecases::{
    BackupRequest, CancelSignal, PROGRESS_INTERVAL, RestoreHooks, RestorePhase, RestoreRequest,
};
use async_trait::async_trait;
use client_core::{
    BackupOutcome, Event, JobId, JobInfo, JobKind, JobStatus, RestoreOutcome, SessionId,
};
use domain::ConnectionId;

use super::jobs_log::ClientId;
use super::{SESSION_WAIT, Shared, close_busy, text};

const HISTORY_LIMIT: usize = 200;

pub(super) fn being_restored(database: &str) -> String {
    format!("`{database}` is being restored; wait until that has finished.")
}

#[derive(Default)]
struct State {
    /// Databases being restored into.
    databases: Vec<(ConnectionId, String)>,
    /// Sessions closed for a restore, with their database and front end.
    sessions: HashMap<SessionId, (String, ClientId)>,
}

#[derive(Default)]
pub(super) struct Restoring(Mutex<State>);

impl Restoring {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn session(&self, id: SessionId, client: ClientId) -> Option<String> {
        self.lock()
            .sessions
            .get(&id)
            .filter(|(_, owner)| *owner == client)
            .map(|(database, _)| database.clone())
    }

    /// The front end disconnected a session that is closed for a restore: it stays closed.
    pub(super) fn forget(&self, id: SessionId, client: ClientId) {
        self.lock()
            .sessions
            .retain(|s, (_, owner)| *s != id || *owner != client);
    }

    pub(super) fn forget_client(&self, client: ClientId) {
        self.lock()
            .sessions
            .retain(|_, (_, owner)| *owner != client);
    }

    pub(super) fn database(
        &self,
        connection: ConnectionId,
        database: Option<&str>,
    ) -> Option<String> {
        let database = database?;
        self.lock()
            .databases
            .iter()
            .any(|(c, d)| *c == connection && d == database)
            .then(|| database.to_owned())
    }
}

/// Closes the sessions on the database about to be changed.
struct CloseSessions<'a> {
    sh: &'a Shared,
    closed: tokio::sync::Mutex<Vec<(SessionId, ClientId)>>,
}

#[async_trait]
impl RestoreHooks for CloseSessions<'_> {
    async fn before_change(&self, connection: ConnectionId, database: &str) {
        let sh = self.sh;
        sh.jobs.cancel_readers(connection, database);
        sh.restoring
            .lock()
            .databases
            .push((connection, database.to_owned()));
        let candidates: Vec<(SessionId, Arc<super::OpenSession>)> = sh
            .sessions
            .lock()
            .await
            .iter()
            .filter(|(_, open)| open.connection == connection)
            .map(|(id, open)| (*id, open.clone()))
            .collect();
        for (id, open) in candidates {
            let current = match &open.database {
                Some(database) => Some(database.clone()),
                // Opened without naming one: ask, unless it is busy.
                None => tokio::time::timeout(SESSION_WAIT, open.session.list_databases())
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .and_then(|list| list.current),
            };
            if current.as_deref() != Some(database) {
                continue;
            }
            sh.restoring
                .lock()
                .sessions
                .insert(id, (database.to_owned(), open.client));
            sh.sessions.lock().await.remove(&id);
            self.closed.lock().await.push((id, open.client));
            close_busy(sh, open).await;
        }
    }
}

/// Opens again, under the same ids, the sessions a restore closed, for the front ends that are
/// still there.
async fn reopen(
    sh: &Arc<Shared>,
    connection: ConnectionId,
    database: &str,
    closed: Vec<(SessionId, ClientId)>,
) {
    {
        let mut state = sh.restoring.lock();
        state
            .databases
            .retain(|(c, d)| !(*c == connection && d == database));
    }
    let mut reopened: HashMap<ClientId, Vec<SessionId>> = HashMap::new();
    for (id, client) in closed {
        if sh.restoring.session(id, client).is_none() {
            continue; // disconnected meanwhile
        }
        let open = super::new_session(sh, client, connection, Some(database.to_owned())).await;
        // Looked at under the sessions' lock, which a front end that goes takes too.
        let mut sessions = sh.sessions.lock().await;
        let wanted = sh.restoring.lock().sessions.remove(&id).is_some();
        match open {
            Ok(open) if wanted => {
                sessions.insert(id, Arc::new(open));
                reopened.entry(client).or_default().push(id);
            }
            Ok(open) => {
                drop(sessions);
                sh.use_cases.close_session.execute(open.session).await;
            }
            Err(_) if wanted => sh.board.send_to(client, Event::SessionClosed(id)),
            Err(_) => {}
        }
    }
    for (client, sessions) in reopened {
        sh.board.send_to(
            client,
            Event::SessionsReopened {
                database: database.to_owned(),
                sessions,
            },
        );
    }
}

fn storage(sh: &Shared, name: &str) -> Result<Arc<dyn FileStorage>, String> {
    sh.use_cases
        .destinations
        .get(name)
        .ok_or_else(|| format!("`{name}` is not a configured destination."))
}

pub(super) async fn options(sh: &Shared, connection: ConnectionId, database: String) {
    let result = sh
        .use_cases
        .backups
        .options(connection, &database)
        .await
        .map_err(text);
    sh.emit(Event::BackupOptions {
        connection,
        database,
        result,
    });
}

/// Reports progress at most every [`PROGRESS_INTERVAL`], and every change of phase.
fn reporter(
    sh: &Arc<Shared>,
    job: JobId,
) -> impl FnMut(Option<RestorePhase>, u64, Option<u64>) + Send {
    let sh = sh.clone();
    let mut last: Option<(Instant, Option<RestorePhase>)> = None;
    move |phase, bytes, total| {
        let due = last.is_none_or(|(at, was)| was != phase || at.elapsed() >= PROGRESS_INTERVAL);
        if due {
            last = Some((Instant::now(), phase));
            sh.emit(Event::JobProgress {
                job,
                phase,
                bytes,
                total,
            });
        }
    }
}

/// Runs a job's work once there is a free slot.
async fn in_slot<T>(
    sh: &Arc<Shared>,
    job: JobId,
    cancel: &CancelSignal,
    work: impl Future<Output = T>,
) -> Option<T> {
    let slot = tokio::select! {
        slot = sh.export_slots.acquire() => slot.ok(),
        () = cancel.cancelled() => None,
    };
    let _slot = slot?;
    if cancel.is_cancelled() {
        return None;
    }
    sh.emit(Event::JobRunning { job });
    Some(work.await)
}

/// A backup or restore that waits for its slot.
fn queued(
    job: JobId,
    kind: JobKind,
    connection: ConnectionId,
    database: &str,
    destination: &str,
) -> JobInfo {
    JobInfo {
        job,
        kind,
        connection,
        database: Some(database.to_owned()),
        destination: destination.to_owned(),
        label: database.to_owned(),
        status: JobStatus::Queued,
        rows: 0,
        bytes: 0,
        total: None,
        phase: None,
    }
}

pub(super) fn start_backup(sh: &Arc<Shared>, job: JobId, request: BackupRequest) {
    let registered = sh.jobs.register(
        sh.client,
        job,
        request.connection,
        Some(request.database.clone()),
        false,
    );
    let cancel = match registered {
        Ok(Some(cancel)) => cancel,
        Ok(None) => return,
        Err(why) => {
            let outcome = BackupOutcome::Failed(why);
            sh.reply(Event::BackupFinished { job, outcome });
            return;
        }
    };
    sh.board.add(
        queued(
            job,
            JobKind::Backup,
            request.connection,
            &request.database,
            &request.destination,
        ),
        sh.client,
    );
    let sh = sh.clone();
    tokio::spawn(async move {
        let started = Instant::now();
        let work = async {
            let storage = storage(&sh, &request.destination).map_err(UseCaseError::Blocked)?;
            let mut report = reporter(&sh, job);
            let mut progress = move |bytes| report(None, bytes, None);
            sh.use_cases
                .backups
                .backup(storage.as_ref(), &request, &cancel, &mut progress)
                .await
        };
        let outcome = match in_slot(&sh, job, &cancel, work).await {
            Some(Ok(done)) => BackupOutcome::Done(done),
            None | Some(Err(UseCaseError::Cancelled)) => BackupOutcome::Cancelled,
            Some(Err(_)) if cancel.is_cancelled() => BackupOutcome::Cancelled,
            Some(Err(e)) => BackupOutcome::Failed(text(e)),
        };
        // No names of databases or places.
        let elapsed_ms = started.elapsed().as_millis() as u64;
        match &outcome {
            BackupOutcome::Done(done) => {
                tracing::info!(
                    job = job.0,
                    bytes = done.size,
                    elapsed_ms,
                    "backup finished"
                );
            }
            BackupOutcome::Cancelled => {
                tracing::info!(job = job.0, elapsed_ms, "backup cancelled");
            }
            BackupOutcome::Failed(_) => {
                tracing::warn!(job = job.0, elapsed_ms, "backup failed");
            }
        }
        sh.jobs
            .finish(job, || sh.emit(Event::BackupFinished { job, outcome }));
    });
}

pub(super) fn start_restore(sh: &Arc<Shared>, job: JobId, request: RestoreRequest) {
    let (connection, database) = (request.connection, request.database.clone());
    let registered = sh
        .jobs
        .register(sh.client, job, connection, Some(database.clone()), true);
    let cancel = match registered {
        Ok(Some(cancel)) => cancel,
        Ok(None) => return,
        Err(why) => {
            sh.reply(Event::RestoreFinished {
                job,
                connection,
                database,
                outcome: RestoreOutcome::Failed(why),
            });
            return;
        }
    };
    sh.board.add(
        queued(
            job,
            JobKind::Restore,
            connection,
            &database,
            &request.destination,
        ),
        sh.client,
    );
    let sh = sh.clone();
    tokio::spawn(async move {
        let started = Instant::now();
        let hooks = CloseSessions {
            sh: &sh,
            closed: tokio::sync::Mutex::new(Vec::new()),
        };
        let work = async {
            let storage = match storage(&sh, &request.destination) {
                Ok(storage) => storage,
                Err(e) => return RestoreOutcome::Failed(e),
            };
            let mut report = reporter(&sh, job);
            let mut progress = move |phase, done, total| report(Some(phase), done, Some(total));
            match sh
                .use_cases
                .backups
                .restore(storage.as_ref(), &request, &hooks, &cancel, &mut progress)
                .await
            {
                Ok(done) => RestoreOutcome::Done(done),
                Err(failed) if failed.cancelled => RestoreOutcome::Cancelled(failed.message),
                Err(failed) => RestoreOutcome::Failed(failed.message),
            }
        };
        let outcome = in_slot(&sh, job, &cancel, work)
            .await
            .unwrap_or_else(|| RestoreOutcome::Cancelled("The restore was cancelled.".into()));
        let elapsed_ms = started.elapsed().as_millis() as u64;
        tracing::info!(
            job = job.0,
            ok = matches!(outcome, RestoreOutcome::Done(_)),
            elapsed_ms,
            "restore finished"
        );
        let closed = hooks.closed.into_inner();
        reopen(&sh, connection, &database, closed).await;
        sh.jobs.finish(job, || {
            sh.emit(Event::RestoreFinished {
                job,
                connection,
                database,
                outcome,
            });
        });
    });
}

pub(super) async fn list(sh: &Shared, destination: String) {
    let result = match storage(sh, &destination) {
        Ok(s) => sh
            .use_cases
            .backups
            .list(s.as_ref(), "")
            .await
            .map_err(text),
        Err(e) => Err(e),
    };
    tracing::info!(ok = result.is_ok(), "backups listed");
    sh.emit(Event::Backups {
        destination,
        result,
    });
}

pub(super) async fn check(sh: &Shared, request: RestoreRequest) {
    let result = match storage(sh, &request.destination) {
        Ok(s) => sh
            .use_cases
            .backups
            .check_restore(s.as_ref(), &request)
            .await
            .map(Box::new)
            .map_err(text),
        Err(e) => Err(e),
    };
    sh.emit(Event::RestoreChecked { request, result });
}

pub(super) async fn delete(sh: &Shared, destination: String, path: String) {
    let result = match storage(sh, &destination) {
        Ok(s) => sh
            .use_cases
            .backups
            .delete(s.as_ref(), &destination, &path)
            .await
            .map_err(text),
        Err(e) => Err(e),
    };
    tracing::info!(ok = result.is_ok(), "backup deleted");
    sh.emit(Event::BackupDeleted {
        destination,
        path,
        result,
    });
}

pub(super) async fn history(sh: &Shared) {
    let result = sh
        .use_cases
        .backups
        .history(HISTORY_LIMIT)
        .await
        .map_err(text);
    sh.emit(Event::BackupHistory(result));
}
