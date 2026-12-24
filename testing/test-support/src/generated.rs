//! A driver whose results are generated row by row: as large as a test wants without holding
//! them, and pausable midway.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};

use async_trait::async_trait;
use domain::{
    ConnectionProfile, DataType, DatabaseList, Dialect, DriverKind, QueryRequest, QueryResult,
    ResultColumn, SchemaTree, Value,
};
use futures::future::poll_fn;
use ports::{
    Batcher, DatabaseDriver, DbError, DbSession, IntrospectScope, Push, RowSink, StreamOutcome,
};
use secrecy::SecretString;

use crate::lock;

/// Holds streams after their first batch until opened.
#[derive(Clone, Default)]
pub struct Gate(Arc<GateState>);

#[derive(Default)]
struct GateState {
    open: AtomicBool,
    wakers: Mutex<Vec<Waker>>,
}

impl Gate {
    pub fn open(&self) {
        self.0.open.store(true, Ordering::SeqCst);
        self.wake();
    }

    fn wake(&self) {
        for waker in lock(&self.0.wakers).drain(..) {
            waker.wake();
        }
    }
}

/// Every statement returns `rows` rows: `id` (1, 2, ...) and `pad` (`width` characters).
#[derive(Clone)]
pub struct GeneratedDriver {
    rows: u64,
    width: usize,
    gate: Option<Gate>,
    sessions: Arc<AtomicUsize>,
    cancels: Arc<AtomicUsize>,
    executed: Arc<Mutex<Vec<String>>>,
}

impl GeneratedDriver {
    pub fn new(rows: u64, width: usize) -> Self {
        Self {
            rows,
            width,
            gate: None,
            sessions: Arc::default(),
            cancels: Arc::default(),
            executed: Arc::default(),
        }
    }

    pub fn gated(mut self, gate: Gate) -> Self {
        self.gate = Some(gate);
        self
    }

    /// Sessions opened and not closed yet.
    pub fn open_sessions(&self) -> usize {
        self.sessions.load(Ordering::SeqCst)
    }

    /// How often any session was asked to cancel.
    pub fn cancels(&self) -> usize {
        self.cancels.load(Ordering::SeqCst)
    }

    /// Statements run through any session.
    pub fn executed(&self) -> Vec<String> {
        lock(&self.executed).clone()
    }

    pub fn session(&self) -> GeneratedSession {
        self.sessions.fetch_add(1, Ordering::SeqCst);
        GeneratedSession {
            driver: self.clone(),
            cancelled: AtomicBool::new(false),
        }
    }
}

pub struct GeneratedSession {
    driver: GeneratedDriver,
    cancelled: AtomicBool,
}

impl GeneratedSession {
    /// Until the gate opens or the session is cancelled.
    async fn wait_for_gate(&self) {
        let Some(gate) = &self.driver.gate else {
            return;
        };
        poll_fn(|cx| {
            lock(&gate.0.wakers).push(cx.waker().clone());
            if gate.0.open.load(Ordering::SeqCst) || self.cancelled.load(Ordering::SeqCst) {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
    }
}

#[async_trait]
impl DatabaseDriver for GeneratedDriver {
    fn kind(&self) -> DriverKind {
        DriverKind::new("generated")
    }

    fn dialect(&self) -> Dialect {
        Dialect::ANSI
    }

    async fn connect(
        &self,
        _: &ConnectionProfile,
        _: Option<SecretString>,
    ) -> Result<Box<dyn DbSession>, DbError> {
        Ok(Box::new(self.session()))
    }
}

#[async_trait]
impl DbSession for GeneratedSession {
    async fn list_databases(&self) -> Result<DatabaseList, DbError> {
        Ok(DatabaseList::default())
    }

    async fn introspect(&self, _: IntrospectScope) -> Result<SchemaTree, DbError> {
        Ok(SchemaTree::default())
    }

    /// A statement containing `slow` lasts until the gate opens or it is cancelled.
    async fn execute(&self, req: QueryRequest) -> Result<QueryResult, DbError> {
        let slow = req.text.contains("slow");
        lock(&self.driver.executed).push(req.text);
        if slow {
            self.cancelled.store(false, Ordering::SeqCst);
            self.wait_for_gate().await;
            if self.cancelled.load(Ordering::SeqCst) {
                return Err(DbError::Cancelled);
            }
        }
        Ok(QueryResult::empty())
    }

    async fn stream(
        &self,
        req: QueryRequest,
        sink: &mut dyn RowSink,
    ) -> Result<StreamOutcome, DbError> {
        lock(&self.driver.executed).push(req.text);
        self.cancelled.store(false, Ordering::SeqCst);
        let columns = [("id", "int8"), ("pad", "text")]
            .map(|(name, ty)| ResultColumn {
                name: name.into(),
                data_type: DataType::new(ty),
            })
            .to_vec();
        let mut outcome = StreamOutcome::default();
        if sink.columns(columns).await.is_break() {
            return Ok(outcome);
        }
        let mut batcher = Batcher::new(req.row_limit);
        for id in 1..=self.driver.rows {
            let row = vec![
                Value::Int(id as i64),
                Value::Text("x".repeat(self.driver.width)),
            ];
            match batcher.push(row) {
                Push::More => {}
                Push::Full(rows) => {
                    outcome.rows += rows.len() as u64;
                    let flow = sink.rows(rows).await;
                    self.wait_for_gate().await;
                    if self.cancelled.load(Ordering::SeqCst) {
                        return Err(DbError::Cancelled);
                    }
                    if flow.is_break() {
                        return Ok(outcome);
                    }
                }
                Push::Over => {
                    outcome.truncated = true;
                    break;
                }
            }
        }
        let rest = batcher.rest();
        if !rest.is_empty() {
            outcome.rows += rest.len() as u64;
            let _ = sink.rows(rest).await;
        }
        Ok(outcome)
    }

    async fn cancel(&self) -> Result<(), DbError> {
        self.driver.cancels.fetch_add(1, Ordering::SeqCst);
        self.cancelled.store(true, Ordering::SeqCst);
        if let Some(gate) = &self.driver.gate {
            gate.wake();
        }
        Ok(())
    }

    async fn close(self: Box<Self>) {
        self.driver.sessions.fetch_sub(1, Ordering::SeqCst);
    }
}
