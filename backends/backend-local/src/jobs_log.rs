//! Who is listening, and the jobs they can be told about.
//!
//! Exports, backups and restores belong to the host, not to the front end that started them:
//! their events go to every attached front end, and what they did so far is kept here so that a
//! front end that attaches later can show and cancel them. Both live behind one lock, so a new
//! front end gets each step either in the list or as an event, never neither.

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::{Mutex, MutexGuard, PoisonError};

use client_core::{Event, JobId, JobInfo, JobStatus, Notify};

/// Finished jobs kept for front ends that attach later.
const KEPT: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct ClientId(pub u64);

struct Listener {
    events: Sender<Event>,
    notify: Notify,
}

impl Listener {
    fn send(&self, event: Event) {
        // The front end may already be gone; nothing to do then.
        let _ = self.events.send(event);
        (self.notify)();
    }
}

#[derive(Default)]
struct State {
    listeners: HashMap<ClientId, Listener>,
    /// Oldest first.
    jobs: Vec<JobInfo>,
}

#[derive(Default)]
pub(super) struct Board(Mutex<State>);

fn ended(status: &JobStatus) -> bool {
    !matches!(status, JobStatus::Queued | JobStatus::Running { .. })
}

/// The job an event is about, and what it changes.
fn apply(jobs: &mut [JobInfo], event: &Event) {
    let find = |jobs: &mut [JobInfo], id: JobId, change: &mut dyn FnMut(&mut JobInfo)| {
        if let Some(job) = jobs.iter_mut().rfind(|j| j.job == id) {
            change(job);
        }
    };
    match event {
        Event::ExportStarted { job, holds_session } => find(jobs, *job, &mut |j| {
            j.status = JobStatus::Running {
                holds_session: *holds_session,
            };
        }),
        Event::JobRunning { job } => find(jobs, *job, &mut |j| {
            j.status = JobStatus::Running {
                holds_session: false,
            };
        }),
        Event::ExportProgress { job, rows, bytes } => find(jobs, *job, &mut |j| {
            j.rows = *rows;
            j.bytes = *bytes;
        }),
        Event::JobProgress {
            job,
            phase,
            bytes,
            total,
        } => find(jobs, *job, &mut |j| {
            j.phase = *phase;
            j.bytes = *bytes;
            j.total = *total;
        }),
        Event::ExportFinished { job, outcome } => find(jobs, *job, &mut |j| {
            j.status = JobStatus::Exported(outcome.clone());
        }),
        Event::BackupFinished { job, outcome } => find(jobs, *job, &mut |j| {
            j.status = JobStatus::BackedUp(outcome.clone());
        }),
        Event::RestoreFinished { job, outcome, .. } => find(jobs, *job, &mut |j| {
            j.status = JobStatus::Restored(outcome.clone());
        }),
        _ => {}
    }
}

impl Board {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A front end attached. It is told at once about the jobs there are.
    pub(super) fn attach(&self, id: ClientId, events: Sender<Event>, notify: Notify) {
        let mut state = self.lock();
        let listener = Listener { events, notify };
        if !state.jobs.is_empty() {
            listener.send(Event::Jobs(state.jobs.clone()));
        }
        state.listeners.insert(id, listener);
    }

    pub(super) fn detach(&self, id: ClientId) {
        self.lock().listeners.remove(&id);
    }

    pub(super) fn send_to(&self, id: ClientId, event: Event) {
        if let Some(listener) = self.lock().listeners.get(&id) {
            listener.send(event);
        }
    }

    /// An event of a job: noted, and sent to every front end.
    pub(super) fn publish(&self, event: Event) {
        let mut state = self.lock();
        apply(&mut state.jobs, &event);
        for listener in state.listeners.values() {
            listener.send(event.clone());
        }
    }

    /// A job was accepted. The front end that started it knows; the others are told.
    pub(super) fn add(&self, job: JobInfo, by: ClientId) {
        let mut state = self.lock();
        for (id, listener) in &state.listeners {
            if *id != by {
                listener.send(Event::Jobs(vec![job.clone()]));
            }
        }
        state.jobs.retain(|j| j.job != job.job);
        state.jobs.push(job);
        let mut finished = state.jobs.iter().filter(|j| ended(&j.status)).count();
        state.jobs.retain(|j| {
            let drop = finished > KEPT && ended(&j.status);
            finished -= usize::from(drop);
            !drop
        });
    }

    pub(super) fn jobs(&self) -> Vec<JobInfo> {
        self.lock().jobs.clone()
    }
}
