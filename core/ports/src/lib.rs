//! Ports: the traits (and their plain data types) that integrations implement and that
//! `application` consumes. No use cases, no concrete drivers.

pub mod backup;
pub mod clock;
pub mod database;
pub mod export;
pub mod llm;
pub mod registry;
pub mod repositories;
pub mod rows;
pub mod secrets;
pub mod storage;
pub mod streaming;
pub mod tools;

pub use backup::{
    BackupEngine, BackupError, BackupSummary, ByteSink, ByteSource, Cancellation, Compatibility,
    RestoreSpec, ServerAccess, ServerInfo,
};
pub use clock::{Clock, SystemClock};
pub use database::{DatabaseDriver, DbError, DbSession, IntrospectScope};
pub use export::{Encoders, ExportFormat, ResultEncoder, RowEncoder};
pub use llm::{LlmChunk, LlmError, LlmProvider, LlmRequest, LlmResponse, ModelInfo, Usage};
pub use repositories::{
    BackupHistoryRepository, BackupRecord, ConnectionRepository, HistoryEntry, QueryHistoryRepository, SavedQueryRepository,
    SettingsRepository, StorageError,
};
pub use rows::{BATCH_BYTES, BATCH_ROWS, Batcher, Push, RowSink, StreamOutcome};
pub use secrets::{SecretError, SecretStore};
pub use storage::{
    FileReader, FileStorage, FileStorageConfig, FileStorageError, FileStorageFactory, FileWriter,
    Listing, StoredFile,
};
pub use tools::{ToolCommand, ToolError, ToolInvocation, ToolRunner, Tools};
