//! Ports: the traits (and their plain data types) that integrations implement and that
//! `application` consumes. No use cases, no concrete drivers.

pub mod clock;
pub mod database;
pub mod export;
pub mod llm;
pub mod registry;
pub mod repositories;
pub mod rows;
pub mod secrets;
pub mod streaming;

pub use clock::{Clock, SystemClock};
pub use database::{DatabaseDriver, DbError, DbSession, IntrospectScope};
pub use export::{
    DestinationConfig, DestinationFactory, Encoders, ExportDestination, ExportError, ExportFormat,
    ResultEncoder,
};
pub use llm::{LlmChunk, LlmError, LlmProvider, LlmRequest, LlmResponse, ModelInfo, Usage};
pub use repositories::{
    ConnectionRepository, HistoryEntry, QueryHistoryRepository, SavedQueryRepository,
    SettingsRepository, StorageError,
};
pub use rows::{BATCH_BYTES, BATCH_ROWS, Batcher, Push, RowSink, StreamOutcome};
pub use secrets::{SecretError, SecretStore};
