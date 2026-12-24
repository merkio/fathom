use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use domain::{
    ConnectionProfile, DatabaseList, DatabaseModel, Dialect, DriverKind, QueryRequest, QueryResult,
    SchemaTree,
};
use ports::{
    Batcher, DatabaseDriver, DbError, DbSession, IntrospectScope, Push, RowSink, StreamOutcome,
};
use secrecy::SecretString;

use crate::lock;

/// Scriptable in-memory database driver.
#[derive(Clone)]
pub struct FakeDriver {
    kind: DriverKind,
    schema: SchemaTree,
    databases: DatabaseList,
    connected_to: Arc<Mutex<Vec<Option<String>>>>,
    result: QueryResult,
    connect_error: Option<DbError>,
    executed: Arc<Mutex<Vec<String>>>,
    secrets_seen: Arc<Mutex<Vec<Option<String>>>>,
}

impl FakeDriver {
    pub fn new(kind: &str) -> Self {
        Self {
            kind: DriverKind::new(kind),
            schema: SchemaTree::default(),
            databases: DatabaseList::default(),
            connected_to: Arc::default(),
            result: QueryResult::empty(),
            connect_error: None,
            executed: Arc::default(),
            secrets_seen: Arc::default(),
        }
    }

    pub fn with_schema(mut self, schema: SchemaTree) -> Self {
        self.schema = schema;
        self
    }

    pub fn with_databases(mut self, databases: DatabaseList) -> Self {
        self.databases = databases;
        self
    }

    /// The database each `connect` call asked for, in order.
    pub fn connected_to(&self) -> Vec<Option<String>> {
        lock(&self.connected_to).clone()
    }

    pub fn with_result(mut self, result: QueryResult) -> Self {
        self.result = result;
        self
    }

    pub fn failing_connect(mut self, error: DbError) -> Self {
        self.connect_error = Some(error);
        self
    }

    /// Statements executed through any session of this driver, in order.
    pub fn executed(&self) -> Vec<String> {
        lock(&self.executed).clone()
    }

    /// Whether each `connect` call received a secret. Values are never recorded.
    pub fn secret_presence(&self) -> Vec<bool> {
        lock(&self.secrets_seen)
            .iter()
            .map(Option::is_some)
            .collect()
    }
}

#[async_trait]
impl DatabaseDriver for FakeDriver {
    fn kind(&self) -> DriverKind {
        self.kind.clone()
    }

    fn dialect(&self) -> Dialect {
        Dialect {
            databases: if self.databases.databases.is_empty() {
                DatabaseModel::Single
            } else {
                DatabaseModel::Isolated
            },
            ..Dialect::ANSI
        }
    }

    async fn connect(
        &self,
        profile: &ConnectionProfile,
        secret: Option<SecretString>,
    ) -> Result<Box<dyn DbSession>, DbError> {
        lock(&self.connected_to).push(profile.database.clone());
        lock(&self.secrets_seen).push(secret.map(|_| String::new()));
        if let Some(e) = &self.connect_error {
            return Err(e.clone());
        }
        Ok(Box::new(FakeSession {
            schema: self.schema.clone(),
            databases: DatabaseList {
                current: profile
                    .database
                    .clone()
                    .or_else(|| self.databases.current.clone()),
                databases: self.databases.databases.clone(),
            },
            result: self.result.clone(),
            executed: Arc::clone(&self.executed),
            cancelled: Arc::default(),
        }))
    }
}

pub struct FakeSession {
    schema: SchemaTree,
    databases: DatabaseList,
    result: QueryResult,
    executed: Arc<Mutex<Vec<String>>>,
    cancelled: Arc<Mutex<u32>>,
}

impl FakeSession {
    pub fn cancel_count(&self) -> u32 {
        *lock(&self.cancelled)
    }
}

#[async_trait]
impl DbSession for FakeSession {
    async fn list_databases(&self) -> Result<DatabaseList, DbError> {
        Ok(self.databases.clone())
    }

    async fn introspect(&self, _scope: IntrospectScope) -> Result<SchemaTree, DbError> {
        Ok(self.schema.clone())
    }

    async fn execute(&self, req: QueryRequest) -> Result<QueryResult, DbError> {
        lock(&self.executed).push(req.text);
        let mut result = self.result.clone();
        // Like a real driver: honour the row limit and say when rows were left out.
        if let Some(limit) = req.row_limit.map(|l| l as usize)
            && result.rows.len() > limit
        {
            result.rows.truncate(limit);
            result.truncated = true;
        }
        Ok(result)
    }

    /// The scripted result, in batches, like a real driver.
    async fn stream(
        &self,
        req: QueryRequest,
        sink: &mut dyn RowSink,
    ) -> Result<StreamOutcome, DbError> {
        lock(&self.executed).push(req.text);
        let mut outcome = StreamOutcome::default();
        if sink.columns(self.result.columns.clone()).await.is_break() {
            return Ok(outcome);
        }
        let mut batcher = Batcher::new(req.row_limit);
        for row in &self.result.rows {
            match batcher.push(row.clone()) {
                Push::More => {}
                Push::Full(rows) => {
                    outcome.rows += rows.len() as u64;
                    if sink.rows(rows).await.is_break() {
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
        *lock(&self.cancelled) += 1;
        Ok(())
    }

    async fn close(self: Box<Self>) {}
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;
    use ports::registry::DriverRegistry;
    use std::sync::Arc;

    use super::*;

    fn profile() -> ConnectionProfile {
        ConnectionProfile::new("p", DriverKind::new("fake"), "localhost")
    }

    #[test]
    fn executes_and_records_statements() {
        let driver = FakeDriver::new("fake");
        let session = block_on(driver.connect(&profile(), None)).expect("connect");
        block_on(session.execute(QueryRequest::sql("select 1"))).expect("execute");
        assert_eq!(driver.executed(), vec!["select 1".to_string()]);
        assert_eq!(driver.secret_presence(), vec![false]);
    }

    #[test]
    fn connect_failure_is_scriptable() {
        let driver = FakeDriver::new("fake").failing_connect(DbError::Authentication);
        let err = block_on(driver.connect(&profile(), None)).err();
        assert_eq!(err, Some(DbError::Authentication));
    }

    #[test]
    fn registry_resolves_driver_by_kind() {
        let mut registry = DriverRegistry::new();
        registry.register(Arc::new(FakeDriver::new("fake")));
        assert!(registry.get(&DriverKind::new("fake")).is_some());
        assert!(registry.get(&DriverKind::new("other")).is_none());
        assert_eq!(registry.kinds(), vec![DriverKind::new("fake")]);
    }
}
