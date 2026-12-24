use async_trait::async_trait;
use domain::{
    ApplyOutcome, ConnectionProfile, DatabaseList, Dialect, DriverKind, QueryRequest, QueryResult,
    SchemaTree, TableChanges,
};
use secrecy::SecretString;
use thiserror::Error;

use crate::rows::{RowSink, StreamOutcome};

impl From<sql_tools::changes::ChangeError> for DbError {
    fn from(e: sql_tools::changes::ChangeError) -> Self {
        DbError::Query(e.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DbError {
    #[error("connection failed: {0}")]
    Connection(String),
    #[error("authentication failed")]
    Authentication,
    #[error("query failed: {0}")]
    Query(String),
    #[error("query timed out")]
    Timeout,
    #[error("query cancelled")]
    Cancelled,
    #[error("unsupported: {0}")]
    Unsupported(String),
}

/// What part of the schema to load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntrospectScope {
    /// Everything the session can see, without the server's own (system) databases unless the
    /// session is connected to one.
    All,
    /// A single schema by name.
    Schema(String),
}

/// A database kind. One implementation per `db-*` crate.
#[async_trait]
pub trait DatabaseDriver: Send + Sync {
    fn kind(&self) -> DriverKind;
    fn dialect(&self) -> Dialect;
    async fn connect(
        &self,
        profile: &ConnectionProfile,
        secret: Option<SecretString>,
    ) -> Result<Box<dyn DbSession>, DbError>;
}

/// An open connection to a database.
#[async_trait]
pub trait DbSession: Send + Sync {
    /// The databases of the server, empty ones included, and the session's own database.
    async fn list_databases(&self) -> Result<DatabaseList, DbError>;
    async fn introspect(&self, scope: IntrospectScope) -> Result<SchemaTree, DbError>;
    async fn execute(&self, req: QueryRequest) -> Result<QueryResult, DbError>;
    /// Like `execute`, but hands the rows to `sink` in batches as they arrive instead of
    /// collecting them, so a result of any size needs bounded memory. `req.row_limit` applies;
    /// `req.timeout` does not (a stream lasts as long as its data; stop it with `cancel`).
    /// `cancel` makes it fail with `Cancelled`. After any outcome, including a sink that broke
    /// off or an error after rows had arrived, the session stays usable.
    async fn stream(
        &self,
        _req: QueryRequest,
        _sink: &mut dyn RowSink,
    ) -> Result<StreamOutcome, DbError> {
        Err(DbError::Unsupported(
            "this database cannot stream results".into(),
        ))
    }
    /// Cancels the statement currently running on this session, if any.
    async fn cancel(&self) -> Result<(), DbError>;
    /// Applies staged row edits. Every change is keyed by primary key and bound as a parameter
    /// (build the statements with `sql_tools::changes::build`). Databases with transactions apply the
    /// whole batch atomically and roll back on any failure; the rest stop at the first failure.
    /// A transaction the user opened in the session is never committed or rolled back: the batch
    /// becomes part of it (all or nothing, behind a savepoint) and the outcome says so.
    /// The default says the database cannot do it.
    async fn apply_changes(&self, _changes: TableChanges) -> Result<ApplyOutcome, DbError> {
        Err(DbError::Unsupported(
            "this database cannot apply row edits".into(),
        ))
    }
    async fn close(self: Box<Self>);
}
