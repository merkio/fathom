//! Export jobs: each runs as its own task with its own database session, so it never holds up a
//! tab; it can be cancelled, and is cancelled when its connection closes.

use std::collections::HashMap;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use application::export::ExportFormat;
use application::redact::redact;
use application::usecases::{
    CancelSignal, ExportData, ExportResult, ExportTarget, Exported, export_key, table_statement,
};
use client_core::{Event, ExportDone, ExportOutcome, ExportSource, JobId, SessionId};
use domain::ConnectionId;
use futures::future::{Either, select};

use super::{PoisonError, Shared, text};
use application::error::UseCaseError;

/// How often a job that does not stop is asked again.
const CANCEL_AGAIN: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Jobs {
    running: Mutex<HashMap<JobId, (ConnectionId, CancelSignal)>>,
    ended: tokio::sync::Notify,
}

impl Jobs {
    fn lock(&self) -> MutexGuard<'_, HashMap<JobId, (ConnectionId, CancelSignal)>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn cancel_connection(&self, connection: ConnectionId) {
        for (of, cancel) in self.lock().values() {
            if *of == connection {
                cancel.cancel();
            }
        }
    }

    pub(super) fn cancel_all(&self) {
        for (_, cancel) in self.lock().values() {
            cancel.cancel();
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
    pub connection: ConnectionId,
    pub database: Option<String>,
    pub source: ExportSource,
    pub destination: String,
    pub folder: String,
    pub name: String,
    pub format: ExportFormat,
    pub table: Option<String>,
}

/// Registers the job and starts it. Returns at once.
pub(super) fn start(sh: &Arc<Shared>, job: JobId, request: Request) {
    let cancel = CancelSignal::default();
    {
        let mut running = sh.jobs.lock();
        if running.contains_key(&job) {
            return; // the same command twice
        }
        running.insert(job, (request.connection, cancel.clone()));
    }
    let sh = sh.clone();
    tokio::spawn(async move {
        let started = Instant::now();
        let outcome = match run(&sh, job, request, &cancel).await {
            Ok(done) => ExportOutcome::Done(ExportDone {
                location: done.location,
                rows: done.rows,
                bytes: done.bytes,
                truncated: done.truncated,
            }),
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
        sh.jobs.lock().remove(&job);
        sh.emit(Event::ExportFinished { job, outcome });
        sh.jobs.ended.notify_waiters();
    });
}

pub(super) fn cancel(sh: &Arc<Shared>, job: JobId) {
    let Some(cancel) = sh.jobs.lock().get(&job).map(|(_, c)| c.clone()) else {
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

async fn run(
    sh: &Arc<Shared>,
    job: JobId,
    request: Request,
    cancel: &CancelSignal,
) -> Result<Exported, UseCaseError> {
    let uc = &sh.use_cases;
    // Looked up before waiting for a slot: the tab's session says how to quote names.
    let (tab_dialect, tab_read_only) = {
        let open = sh
            .session(request.session)
            .await
            .map_err(UseCaseError::Blocked)?;
        (open.dialect, open.read_only)
    };
    let _slot = unless_cancelled(cancel, sh.export_slots.acquire())
        .await?
        .map_err(|_| UseCaseError::Cancelled)?;
    sh.emit(Event::ExportStarted(job));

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

    let (statement, table) = match &request.source {
        ExportSource::Rows(rows) => {
            return export
                .run(
                    ExportData::Rows(rows),
                    ExportTarget {
                        storage: destination.as_ref(),
                        path: &path,
                        format: request.format,
                        table: request.table.as_deref().unwrap_or("exported_data"),
                        dialect: &tab_dialect,
                    },
                    None,
                    cancel,
                    &mut progress,
                )
                .await;
        }
        ExportSource::Query(sql) => (
            sql.clone(),
            request
                .table
                .clone()
                .unwrap_or_else(|| "exported_data".into()),
        ),
        ExportSource::Table { schema, table } => {
            (table_statement(&tab_dialect, schema, table), table.clone())
        }
    };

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
            ExportData::Statement {
                connection: request.connection,
                session: session.as_ref(),
                sql: &statement,
                // Either of the two says read-only: the stored profile may have changed since.
                read_only: tab_read_only || profile.read_only(),
            },
            ExportTarget {
                storage: destination.as_ref(),
                path: &path,
                format: request.format,
                table: &table,
                dialect: &dialect,
            },
            uc.export.max_rows,
            cancel,
            &mut progress,
        )
        .await;
    uc.close_session.execute(session).await;
    result
}
