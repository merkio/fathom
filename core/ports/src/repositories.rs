use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use domain::{ConnectionId, ConnectionProfile};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum StorageError {
    #[error("not found")]
    NotFound,
    #[error("storage failure: {0}")]
    Backend(String),
}

#[async_trait]
pub trait ConnectionRepository: Send + Sync {
    async fn list(&self) -> Result<Vec<ConnectionProfile>, StorageError>;
    async fn get(&self, id: ConnectionId) -> Result<ConnectionProfile, StorageError>;
    /// Inserts or replaces by id.
    async fn save(&self, profile: ConnectionProfile) -> Result<(), StorageError>;
    async fn delete(&self, id: ConnectionId) -> Result<(), StorageError>;
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HistoryEntry {
    pub connection_id: ConnectionId,
    pub text: String,
    pub executed_at: SystemTime,
    pub elapsed: Duration,
    pub succeeded: bool,
}

#[async_trait]
pub trait QueryHistoryRepository: Send + Sync {
    async fn append(&self, entry: HistoryEntry) -> Result<(), StorageError>;
    /// Most recent first.
    async fn recent(
        &self,
        connection_id: ConnectionId,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>, StorageError>;
}

/// Non-secret key/value settings. Never store secrets here.
#[async_trait]
pub trait SettingsRepository: Send + Sync {
    async fn get(&self, key: &str) -> Result<Option<String>, StorageError>;
    async fn set(&self, key: &str, value: &str) -> Result<(), StorageError>;
    /// Replaces a value with `change` of the stored one. A store that several programs may
    /// share does it as one step, so that neither loses what the other wrote.
    async fn update(
        &self,
        key: &str,
        change: &(dyn Fn(Option<String>) -> String + Send + Sync),
    ) -> Result<(), StorageError> {
        let value = change(self.get(key).await?);
        self.set(key, &value).await
    }
}

/// Named queries the user saved.
#[async_trait]
pub trait SavedQueryRepository: Send + Sync {
    /// All saved queries, ordered by name (case-insensitive).
    async fn list(&self) -> Result<Vec<domain::SavedQuery>, StorageError>;
    /// Inserts or replaces (by id).
    async fn save(&self, query: domain::SavedQuery) -> Result<(), StorageError>;
    async fn delete(&self, id: domain::SavedQueryId) -> Result<(), StorageError>;
}

/// One backup made from this installation: extra information only. Backups themselves are found
/// by their manifests in storage.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BackupRecord {
    pub connection_id: ConnectionId,
    pub database: String,
    pub engine: String,
    /// The storage connection's name.
    pub destination: String,
    /// The backup's folder there (empty when it failed before there was one).
    pub path: String,
    pub content: domain::BackupContent,
    pub started_at: SystemTime,
    #[serde(with = "domain::wire::text")]
    pub size: u64,
    /// `None` when it succeeded.
    pub error: Option<String>,
}

#[async_trait]
pub trait BackupHistoryRepository: Send + Sync {
    async fn record(&self, record: BackupRecord) -> Result<(), StorageError>;
    /// Most recent first.
    async fn backups(&self, limit: usize) -> Result<Vec<BackupRecord>, StorageError>;
    /// Removes the entries of a backup that was deleted.
    async fn forget(&self, destination: &str, path: &str) -> Result<(), StorageError>;
}
