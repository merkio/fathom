//! Backup and restore jobs, and what happens to the sessions on a database that is overwritten:
//! they are closed just before it is changed and opened again, under the same ids, afterwards,
//! so tabs keep working.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use application::error::UseCaseError;
use application::ports::FileStorage;
use application::usecases::{
    BackupRequest, CancelSignal, PROGRESS_INTERVAL, RestoreHooks, RestorePhase, RestoreRequest,
};
use async_trait::async_trait;
use client_core::{BackupOutcome, Event, JobId, RestoreOutcome, SessionId};
use domain::ConnectionId;

use super::{Shared, text};

/// How long a running statement of a session has to end before the restore goes on without
/// having closed it.
const SESSION_WAIT: Duration = Duration::from_secs(10);
const HISTORY_LIMIT: usize = 200;

pub(super) fn being_restored(database: &str) -> String {
    format!("`{database}` is being restored; wait until that has finished.")
}

#[derive(Default)]
struct State {
    /// Databases being restored into.
    databases: Vec<(ConnectionId, String)>,
    /// Sessions closed for a restore, with their database.
    sessions: HashMap<SessionId, String>,
}

#[derive(Default)]
pub(super) struct Restoring(Mutex<State>);

impl Restoring {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn session(&self, id: SessionId) -> Option<String> {
        self.lock().sessions.get(&id).cloned()
    }

    /// The front end disconnected a session that is closed for a restore: it stays closed.
    pub(super) fn forget(&self, id: SessionId) {
        self.lock().sessions.remove(&id);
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
    closed: tokio::sync::Mutex<Vec<SessionId>>,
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
            sh.restoring.lock().sessions.insert(id, database.to_owned());
            sh.sessions.lock().await.remove(&id);
            let _ = open.session.cancel().await;
            self.closed.lock().await.push(id);
            let mut open = open;
            let deadline = Instant::now() + SESSION_WAIT;
            loop {
                match Arc::try_unwrap(open) {
                    Ok(open) => {
                        sh.use_cases.close_session.execute(open.session).await;
                        break;
                    }
                    Err(shared) if Instant::now() < deadline => {
                        open = shared;
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                    // Its connection closes when the last user lets go.
                    Err(_) => break,
                }
            }
        }
    }
}

/// Opens again, under the same ids, the sessions a restore closed.
async fn reopen(sh: &Arc<Shared>, connection: ConnectionId, database: &str, ids: Vec<SessionId>) {
    {
        let mut state = sh.restoring.lock();
        state
            .databases
            .retain(|(c, d)| !(*c == connection && d == database));
    }
    let mut reopened = Vec::new();
    for id in ids {
        if sh.restoring.session(id).is_none() {
            continue; // disconnected meanwhile
        }
        let open = super::new_session(sh, connection, Some(database.to_owned())).await;
        let wanted = sh.restoring.lock().sessions.remove(&id).is_some();
        match open {
            Ok(open) if wanted => {
                sh.sessions.lock().await.insert(id, Arc::new(open));
                reopened.push(id);
            }
            Ok(open) => sh.use_cases.close_session.execute(open.session).await,
            Err(_) if wanted => sh.emit(Event::SessionClosed(id)),
            Err(_) => {}
        }
    }
    if !reopened.is_empty() {
        sh.emit(Event::SessionsReopened {
            database: database.to_owned(),
            sessions: reopened,
        });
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

pub(super) fn start_backup(sh: &Arc<Shared>, job: JobId, request: BackupRequest) {
    let registered = sh.jobs.register(
        job,
        request.connection,
        Some(request.database.clone()),
        false,
    );
    let Ok(Some(cancel)) = registered else {
        return;
    };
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
        .register(job, connection, Some(database.clone()), true);
    let cancel = match registered {
        Ok(Some(cancel)) => cancel,
        Ok(None) => return,
        Err(why) => {
            sh.emit(Event::RestoreFinished {
                job,
                connection,
                database,
                outcome: RestoreOutcome::Failed(why),
            });
            return;
        }
    };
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
