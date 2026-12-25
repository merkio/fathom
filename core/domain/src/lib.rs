//! Domain entities and value objects. No I/O, no async runtime, no framework dependencies.

pub mod backup;
pub mod changes;
pub mod connection;
pub mod dialect;
pub mod error;
pub mod llm;
pub mod query;
pub mod saved_query;
pub mod schema;
pub mod wire;

pub use backup::{BackupCapabilities, BackupContent, DumpFormat, Manifest, TableName};
pub use changes::{ApplyOutcome, RowChange, TableChanges};
pub use connection::{ConnectionId, ConnectionProfile, DriverKind, SecretRef};
pub use dialect::{DatabaseModel, Dialect, Function, LimitStyle};
pub use error::DomainError;
pub use llm::{ChatMessage, ModelId, ProviderId, Role};
pub use query::{QueryLanguage, QueryRequest, QueryResult, ResultColumn, Value};
pub use saved_query::{SavedQuery, SavedQueryId};
pub use schema::{
    Catalog, Column, DataType, DatabaseInfo, DatabaseList, ForeignKey, Index, Schema, SchemaTree,
    Table, TableKind,
};
