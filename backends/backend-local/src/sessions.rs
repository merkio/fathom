//! What a tab's session has done, and whose turn it is.
//!
//! An export of a tab's query runs it again in a session of its own, which only gives the same
//! data when the tab's session holds nothing a new one lacks. Every statement run in a session
//! is therefore classified (`sql_tools::session_effect`, conservative). When the session may
//! hold state, the export has to run in that session itself: it takes the session exclusively,
//! and everything else on it waits.

use std::collections::HashMap;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use application::usecases::CancelSignal;
use client_core::{SessionId, TabId};
use futures::future::{Either, select};
use sql_tools::SessionEffect;

use super::OpenSession;

#[derive(Default)]
pub(super) struct SessionState {
    /// The session may hold settings, temporary tables or uncommitted changes.
    may_differ: AtomicBool,
    /// Counts the statements that may have changed the settings.
    changes: AtomicU64,
    /// Ordinary work shares it (the driver puts it in order, as before); an export that runs in
    /// this session takes it alone, so that cancelling the export can only stop the export.
    pub(super) turn: tokio::sync::RwLock<()>,
}

impl SessionState {
    /// Call before the statement runs: it counts whether it then succeeds or not.
    pub(super) fn note(&self, effect: SessionEffect) {
        if effect > SessionEffect::Nothing {
            self.may_differ.store(true, Ordering::SeqCst);
        }
        if effect == SessionEffect::Settings {
            self.changes.fetch_add(1, Ordering::SeqCst);
        }
    }

    pub(super) fn may_differ(&self) -> bool {
        self.may_differ.load(Ordering::SeqCst)
    }

    pub(super) fn changes(&self) -> u64 {
        self.changes.load(Ordering::SeqCst)
    }
}

/// A tab's statement that has been sent and has not ended.
#[derive(Clone)]
struct Statement {
    cancel: CancelSignal,
    /// It has its turn: cancelling it means cancelling in the database.
    running: bool,
}

/// The conditions under which a tab's last statement ran.
#[derive(Clone)]
pub(super) struct Ran {
    pub session: SessionId,
    pub sql: String,
    /// The session may have differed from a new one.
    pub had_state: bool,
    /// [`SessionState::changes`] when it ran.
    pub changes: u64,
}

#[derive(Default)]
pub(super) struct Tabs {
    statements: Mutex<HashMap<TabId, Statement>>,
    ran: Mutex<HashMap<TabId, Ran>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Tabs {
    /// A statement was sent. Called in command order, so a later cancel finds it.
    pub(super) fn sent(&self, tab: TabId) {
        lock(&self.statements).insert(
            tab,
            Statement {
                cancel: CancelSignal::default(),
                running: false,
            },
        );
    }

    /// The user cancelled the tab's statement. A waiting one is dropped here; a running one
    /// still has to be stopped in the database, see [`Tabs::is_running`].
    pub(super) fn cancel(&self, tab: TabId) {
        if let Some(statement) = lock(&self.statements).get(&tab) {
            statement.cancel.cancel();
        }
    }

    /// The front end has gone: nothing that waits starts any more.
    pub(super) fn cancel_all(&self) {
        for statement in lock(&self.statements).values() {
            statement.cancel.cancel();
        }
    }

    pub(super) fn is_running(&self, tab: TabId) -> bool {
        lock(&self.statements).get(&tab).is_some_and(|s| s.running)
    }

    /// Waits for the session, unless the statement is cancelled first. `None`: cancelled.
    pub(super) async fn turn<'a>(
        &self,
        tab: TabId,
        open: &'a OpenSession,
    ) -> Option<tokio::sync::RwLockReadGuard<'a, ()>> {
        let cancel = lock(&self.statements).get(&tab).map(|s| s.cancel.clone())?;
        let guard = match select(pin!(open.state.turn.read()), pin!(cancel.cancelled())).await {
            Either::Left((guard, _)) => guard,
            Either::Right(_) => return None,
        };
        let mut statements = lock(&self.statements);
        if cancel.is_cancelled() {
            return None;
        }
        if let Some(statement) = statements.get_mut(&tab) {
            statement.running = true;
        }
        Some(guard)
    }

    pub(super) fn ended(&self, tab: TabId) {
        lock(&self.statements).remove(&tab);
    }

    pub(super) fn record(&self, tab: TabId, ran: Ran) {
        lock(&self.ran).insert(tab, ran);
    }

    pub(super) fn last_ran(&self, tab: TabId) -> Option<Ran> {
        lock(&self.ran).get(&tab).cloned()
    }
}
