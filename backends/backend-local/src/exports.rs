//! Jobs (exports, and in `backups` backups and restores). Each export runs as its own task with its own database session, so it never holds up a
//! tab; it can be cancelled, and is cancelled when its connection closes.

use std::collections::HashMap;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use application::export::ExportFormat;
use application::redact::redact;
use application::usecases::{
    CancelSignal, ExportData, ExportResult, ExportTarget, Exported, export_key,
};
use client_core::{
    Event, ExportDone, ExportOutcome, ExportSource, JobId, JobInfo, JobKind, JobStatus, SessionId,
    TabId,
};
use domain::ConnectionId;
use futures::future::{Either, select};

use super::jobs_log::ClientId;
use super::{OpenSession, PoisonError, Shared, text};
use application::error::UseCaseError;

/// Why an export ended with the front end that started it.
const ENDED_WITH_SESSION: &str = "The page or connection that started this export closed. It ran \
    in that tab's session, to give the data the tab showed, so it ended with it.";
const TAKEN: &str = "Another job has this id.";

/// How often a job that does not stop is asked again.
const CANCEL_AGAIN: Duration = Duration::from_secs(1);

struct Job {
    /// The front end that started it.
    owner: ClientId,
    /// It was stopped because its tab's session went away with its front end.
    abandoned: bool,
    connection: ConnectionId,
    /// The database it works on, when it is known.
    database: Option<String>,
    cancel: CancelSignal,
    /// The tab's session the job runs in, if not one of its own.
    borrows: Option<SessionId>,
    /// A restore does not use the connection's sessions, so closing them does not stop it.
    restore: bool,
}

#[derive(Default)]
pub(super) struct Jobs {
    running: Mutex<HashMap<JobId, Job>>,
    ended: tokio::sync::Notify,
}

impl Jobs {
    fn lock(&self) -> MutexGuard<'_, HashMap<JobId, Job>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn cancel_where(&self, of: impl Fn(&Job) -> bool) {
        for job in self.lock().values() {
            if of(job) {
                job.cancel.cancel();
            }
        }
    }

    /// The connection was closed: stops what reads through it.
    pub(super) fn cancel_connection(&self, connection: ConnectionId) {
        self.cancel_where(|job| job.connection == connection && !job.restore);
    }

    /// The connection was deleted: stops everything on it.
    pub(super) fn cancel_deleted(&self, connection: ConnectionId) {
        self.cancel_where(|job| job.connection == connection);
    }

    /// A database is about to be overwritten: stops what reads it.
    pub(super) fn cancel_readers(&self, connection: ConnectionId, database: &str) {
        self.cancel_where(|job| {
            job.connection == connection
                && !job.restore
                && job.database.as_deref().is_none_or(|d| d == database)
        });
    }

    /// Registers a job and returns its cancel signal; `None` when the same command arrived
    /// twice. Fails when another front end's job has the id, or when a restore into the same
    /// database is already running.
    pub(super) fn register(
        &self,
        owner: ClientId,
        id: JobId,
        connection: ConnectionId,
        database: Option<String>,
        restore: bool,
    ) -> Result<Option<CancelSignal>, String> {
        let mut running = self.lock();
        match running.get(&id) {
            // The same command twice.
            Some(job) if job.owner == owner => return Ok(None),
            Some(_) => return Err(TAKEN.into()),
            None => {}
        }
        if restore
            && running
                .values()
                .any(|j| j.restore && j.connection == connection && j.database == database)
        {
            return Err("That database is already being restored.".into());
        }
        let cancel = CancelSignal::default();
        running.insert(
            id,
            Job {
                owner,
                abandoned: false,
                connection,
                database,
                cancel: cancel.clone(),
                borrows: None,
                restore,
            },
        );
        Ok(Some(cancel))
    }

    /// Ends a job: it leaves the registry before its end is reported, so that whoever hears of
    /// it can use the id again; those waiting for all jobs are woken after the report.
    pub(super) fn finish(&self, id: JobId, report: impl FnOnce()) {
        self.lock().remove(&id);
        report();
        self.ended.notify_waiters();
    }

    pub(super) fn cancel_borrowers(&self, session: SessionId) {
        self.cancel_where(|job| job.borrows == Some(session));
    }

    /// The front end has gone: its exports that run in one of its sessions stop with it.
    pub(super) fn abandon(&self, owner: ClientId) {
        for job in self.lock().values_mut() {
            if job.owner == owner && job.borrows.is_some() {
                job.abandoned = true;
                job.cancel.cancel();
            }
        }
    }

    fn is_abandoned(&self, id: JobId) -> bool {
        self.lock().get(&id).is_some_and(|job| job.abandoned)
    }

    pub(super) fn cancel_all(&self) {
        self.cancel_where(|_| true);
    }

    fn borrow(&self, id: JobId, session: SessionId) {
        if let Some(job) = self.lock().get_mut(&id) {
            job.borrows = Some(session);
        }
    }

    /// Resolves once no job is left.
    pub(super) async fn wait(&self) {
        loop {
            let mut ended = pin!(self.ended.notified());
            ended.as_mut().enable();
            if self.lock().is_empty() {
                return;
            }
            ended.await;
        }
    }
}

pub(super) struct Request {
    pub session: SessionId,
    pub tab: Option<TabId>,
    pub confirmed: bool,
    pub connection: ConnectionId,
    pub database: Option<String>,
    pub source: ExportSource,
    pub destination: String,
    pub folder: String,
    pub name: String,
    pub format: ExportFormat,
    pub table: Option<String>,
}

/// What the export needs to know of the session it was started from.
#[derive(Clone, Copy)]
struct FromSession {
    dialect: domain::Dialect,
    read_only: bool,
    /// It could hold state a new session lacks when the export was asked for.
    differed: bool,
}

/// Registers the job and starts it. Returns at once.
pub(super) async fn start(sh: &Arc<Shared>, job: JobId, request: Request) {
    // Looked at now, while the front end is certainly still there: it may be gone by the time
    // the job runs, and the job goes on without it.
    let from = sh.session(request.session).await.map(|open| FromSession {
        dialect: open.dialect,
        read_only: open.read_only,
        differed: open.state.may_differ(),
    });
    let registered = sh.jobs.register(
        sh.client,
        job,
        request.connection,
        request.database.clone(),
        false,
    );
    let cancel = match registered {
        Ok(Some(cancel)) => cancel,
        Ok(None) => return,
        Err(why) => {
            let outcome = ExportOutcome::Failed(why);
            sh.reply(Event::ExportFinished { job, outcome });
            return;
        }
    };
    let label = export_key(&request.folder, &request.name, request.format)
        .unwrap_or_else(|_| request.name.clone());
    sh.board.add(
        JobInfo {
            job,
            kind: JobKind::Export,
            connection: request.connection,
            database: request.database.clone(),
            destination: request.destination.clone(),
            label,
            status: JobStatus::Queued,
            rows: 0,
            bytes: 0,
            total: None,
            phase: None,
        },
        sh.client,
    );
    let sh = sh.clone();
    tokio::spawn(async move {
        let started = Instant::now();
        let ran = match from {
            Ok(from) => run(&sh, job, request, from, &cancel).await,
            Err(why) => Err(UseCaseError::Blocked(why)),
        };
        let outcome = match ran {
            Ok(done) => ExportOutcome::Done(ExportDone {
                location: done.location,
                rows: done.rows,
                bytes: done.bytes,
                truncated: done.truncated,
            }),
            Err(_) if sh.jobs.is_abandoned(job) => ExportOutcome::Failed(ENDED_WITH_SESSION.into()),
            Err(UseCaseError::Cancelled) => ExportOutcome::Cancelled,
            // The message of an error that the cancel caused is noise.
            Err(_) if cancel.is_cancelled() => ExportOutcome::Cancelled,
            Err(e) => ExportOutcome::Failed(text(e)),
        };
        // Counts only: never the location (it can contain bucket and folder names).
        let elapsed_ms = started.elapsed().as_millis() as u64;
        match &outcome {
            ExportOutcome::Done(done) => tracing::info!(
                job = job.0,
                rows = done.rows,
                bytes = done.bytes,
                truncated = done.truncated,
                elapsed_ms,
                "export finished"
            ),
            ExportOutcome::Cancelled => {
                tracing::info!(job = job.0, elapsed_ms, "export cancelled");
            }
            ExportOutcome::Failed(message) => {
                tracing::warn!(job = job.0, elapsed_ms, error = %redact(message), "export failed");
            }
        }
        sh.jobs
            .finish(job, || sh.emit(Event::ExportFinished { job, outcome }));
    });
}

pub(super) fn cancel(sh: &Arc<Shared>, job: JobId) {
    let Some(cancel) = sh.jobs.lock().get(&job).map(|j| j.cancel.clone()) else {
        return;
    };
    cancel.cancel();
    // A cancel that reaches the database just before the statement starts is lost there.
    let sh = sh.clone();
    tokio::spawn(async move {
        for _ in 0..30 {
            tokio::time::sleep(CANCEL_AGAIN).await;
            if !sh.jobs.lock().contains_key(&job) {
                break;
            }
            cancel.cancel();
        }
    });
}

/// `work`, unless the job is cancelled first.
async fn unless_cancelled<T>(
    cancel: &CancelSignal,
    work: impl Future<Output = T>,
) -> Result<T, UseCaseError> {
    match select(pin!(work), pin!(cancel.cancelled())).await {
        Either::Left((done, _)) => Ok(done),
        Either::Right(_) => Err(UseCaseError::Cancelled),
    }
}

/// Whether the export has to run in the tab's session, because only that gives the data the
/// user saw. `open` is that session if it still exists, `differed` whether it could hold state
/// when the export was asked for.
fn needs_tab_session(
    sh: &Shared,
    request: &Request,
    open: Option<&OpenSession>,
    differed: bool,
) -> Result<bool, UseCaseError> {
    let gone = || {
        UseCaseError::Blocked(if sh.is_gone() {
            ENDED_WITH_SESSION.into()
        } else {
            "The session settings or uncommitted changes these results came with have changed \
             or are gone. Run the query again, or export the rows on screen."
                .into()
        })
    };
    match &request.source {
        ExportSource::Rows(_) => Ok(false),
        // A temporary table or an open transaction changes what a table holds, too.
        ExportSource::Table { .. } => match open {
            Some(open) => Ok(open.state.may_differ()),
            None if differed => Err(gone()),
            None => Ok(false),
        },
        ExportSource::Query(sql) => {
            let ran = request
                .tab
                .and_then(|tab| sh.tabs.last_ran(tab))
                .filter(|ran| ran.sql == *sql)
                .ok_or_else(|| {
                    UseCaseError::Blocked("Run the query again, then export it.".into())
                })?;
            if !ran.had_state {
                // It ran in a session like any new one.
                return Ok(false);
            }
            match open {
                Some(open)
                    if ran.session == request.session && open.state.changes() == ran.changes =>
                {
                    Ok(true)
                }
                _ => Err(gone()),
            }
        }
    }
}

async fn run(
    sh: &Arc<Shared>,
    job: JobId,
    request: Request,
    from: FromSession,
    cancel: &CancelSignal,
) -> Result<Exported, UseCaseError> {
    let uc = &sh.use_cases;
    // The session itself is not kept, so that closing it closes it.
    let FromSession {
        dialect: tab_dialect,
        read_only: tab_read_only,
        differed,
    } = from;
    let _slot = unless_cancelled(cancel, sh.export_slots.acquire())
        .await?
        .map_err(|_| UseCaseError::Cancelled)?;

    let mut open = sh.session(request.session).await.ok();
    let in_tab = needs_tab_session(sh, &request, open.as_deref(), differed)?;
    if in_tab {
        sh.jobs.borrow(job, request.session);
        // Looked up again: from here on, closing the session cancels this job.
        open = sh.session(request.session).await.ok();
    } else {
        open = None;
    }
    sh.emit(Event::ExportStarted {
        job,
        holds_session: in_tab,
    });

    let destination = uc.destinations.get(&request.destination).ok_or_else(|| {
        UseCaseError::Blocked(format!(
            "`{}` is not a configured destination.",
            request.destination
        ))
    })?;
    let path = export_key(&request.folder, &request.name, request.format)?;
    let export = ExportResult::new(&uc.execute_query).with_encoders(uc.encoders.clone());
    let events = sh.clone();
    let mut progress = move |p: application::usecases::ExportProgress| {
        events.emit(Event::ExportProgress {
            job,
            rows: p.rows,
            bytes: p.bytes,
        });
    };
    let table = match &request.source {
        ExportSource::Table { table, .. } => table.as_str(),
        _ => request.table.as_deref().unwrap_or("exported_data"),
    };
    let target = |dialect| ExportTarget {
        storage: destination.as_ref(),
        path: &path,
        format: request.format,
        table,
        dialect,
    };
    if let ExportSource::Rows(rows) = &request.source {
        return export
            .run(
                ExportData::Rows(rows),
                target(&tab_dialect),
                None,
                cancel,
                &mut progress,
            )
            .await;
    }
    let data = |session, read_only| match &request.source {
        ExportSource::Table { schema, table } => ExportData::Table {
            connection: request.connection,
            session,
            schema,
            table,
            read_only,
        },
        ExportSource::Query(sql) => ExportData::Statement {
            connection: request.connection,
            session,
            sql,
            read_only,
            confirmed: request.confirmed,
        },
        ExportSource::Rows(rows) => ExportData::Rows(rows),
    };

    if in_tab {
        let open = open.ok_or_else(|| {
            if sh.is_gone() {
                UseCaseError::Blocked(ENDED_WITH_SESSION.into())
            } else {
                UseCaseError::Cancelled
            }
        })?;
        let result = {
            // Waits for what runs in the session now. A cancel while waiting stops only this.
            let _turn = unless_cancelled(cancel, open.state.turn.write()).await?;
            // A statement that was waiting before us may have changed the session.
            needs_tab_session(sh, &request, Some(&open), differed)?;
            export
                .run(
                    data(open.session.as_ref(), open.read_only),
                    target(&open.dialect),
                    uc.export.max_rows,
                    cancel,
                    &mut progress,
                )
                .await
        };
        // The session was closed meanwhile: this was its last user.
        if let Some(open) = Arc::into_inner(open) {
            uc.close_session.execute(open.session).await;
        }
        return result;
    }

    // A session of the job's own, in the same database, so that no tab has to wait.
    let (profile, session) = unless_cancelled(
        cancel,
        uc.open_session
            .execute_in(request.connection, request.database.clone()),
    )
    .await??;
    let dialect = uc.dialect_for(&profile.driver_kind);
    let result = export
        .run(
            // Either of the two says read-only: the stored profile may have changed since.
            data(session.as_ref(), tab_read_only || profile.read_only()),
            target(&dialect),
            uc.export.max_rows,
            cancel,
            &mut progress,
        )
        .await;
    uc.close_session.execute(session).await;
    result
}
