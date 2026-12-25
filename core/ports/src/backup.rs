//! Backing up and restoring one database. One implementation per database kind, separate from
//! its [`crate::DatabaseDriver`].
//!
//! Rules every implementation keeps:
//!
//! - Memory does not grow with the size of the database.
//! - A backup and a restore end promptly with [`BackupError::Cancelled`] when asked to, and leave
//!   no process or temporary file behind.
//! - Passwords reach other programs only through their environment, never their arguments, and
//!   appear in no error message.
//! - Database and table names are data: none can become an option or a statement.
//! - An error from the source or the sink is returned as it is. A restore that read from a
//!   source that failed (a broken file) stops before the data it was given takes effect as a
//!   whole.
//! - Restoring a hostile file runs no program on this machine.

use async_trait::async_trait;
use domain::{
    BackupCapabilities, BackupContent, ConnectionProfile, DriverKind, Manifest, TableName,
};
use secrecy::SecretString;
use thiserror::Error;

use crate::DbError;
use crate::tools::ToolError;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BackupError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Tool(#[from] ToolError),
    /// The stored file could not be written or read.
    #[error("{0}")]
    Io(String),
    /// What is stored is not what was backed up, or not understood.
    #[error("{0}")]
    Corrupt(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("cancelled")]
    Cancelled,
}

/// Says when to stop.
#[async_trait]
pub trait Cancellation: Send + Sync {
    fn is_cancelled(&self) -> bool;
    /// Resolves when cancelled. Only one caller waits at a time.
    async fn cancelled(&self);
}

/// Where a backup is written.
#[async_trait]
pub trait ByteSink: Send {
    async fn write(&mut self, data: &[u8]) -> Result<(), BackupError>;
}

/// What a restore reads. The end is only reported once everything read has been verified.
#[async_trait]
pub trait ByteSource: Send {
    /// The next piece, or `None` at the end.
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, BackupError>;
}

/// A server and how to get in. The profile's `database` is where the user usually connects; the
/// database worked on is always given separately.
pub struct ServerAccess {
    pub profile: ConnectionProfile,
    pub password: Option<SecretString>,
    /// Use only what `profile` and `password` say: a tool takes no certificate, key, CA,
    /// password, service or login file, and no ticket, of the user it runs as. Set on a server,
    /// where the profile may name a host of a front end's choosing.
    pub isolated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInfo {
    /// What a manifest records as `engine` ("postgres", "mariadb", ...).
    pub engine: String,
    pub version: String,
}

/// Whether a backup made by one kind of server can be restored into another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Compatibility {
    Same,
    /// Possible, with this to say about it.
    Warn(String),
    Refuse(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupSummary {
    pub server: ServerInfo,
    pub tool_version: Option<String>,
    /// Kept in the manifest and given back to [`BackupEngine::restore`].
    pub properties: std::collections::BTreeMap<String, String>,
    pub warnings: Vec<String>,
}

pub struct RestoreSpec<'a> {
    /// What the backup says about itself. It is untrusted: it may have been edited.
    pub manifest: &'a Manifest,
    /// Also restore owners and privileges (only where the engine supports it).
    pub owners: bool,
}

#[async_trait]
pub trait BackupEngine: Send + Sync {
    /// The driver kind of the connections it backs up.
    fn kind(&self) -> DriverKind;
    fn capabilities(&self) -> BackupCapabilities;

    /// Belongs to the server; never restored into.
    fn is_system_database(&self, _database: &str) -> bool {
        false
    }

    /// What the user types to confirm that a database may be overwritten, and what names its
    /// folder of backups.
    fn database_label(&self, database: &str) -> String {
        database.to_owned()
    }

    fn compatibility(&self, backup_engine: &str, server: &ServerInfo) -> Compatibility {
        if backup_engine == server.engine {
            Compatibility::Same
        } else {
            Compatibility::Refuse(format!(
                "This is a backup of a {backup_engine} database; it cannot be restored into {}.",
                server.engine
            ))
        }
    }

    /// The server, and that everything needed to restore a backup in `format` is there and
    /// suitable (tools and their versions). Called before anything is changed.
    async fn check_restore(
        &self,
        access: &ServerAccess,
        format: &str,
    ) -> Result<ServerInfo, BackupError>;

    /// The tables that can be chosen for a backup.
    async fn tables(
        &self,
        access: &ServerAccess,
        database: &str,
    ) -> Result<Vec<TableName>, BackupError>;

    /// `None`: there is no such database. `Some(true)`: it holds nothing of the user's.
    async fn is_empty(
        &self,
        access: &ServerAccess,
        database: &str,
    ) -> Result<Option<bool>, BackupError>;

    /// Whether any of these tables (empty: any table) of an existing database holds a row. Used
    /// before loading data only.
    async fn has_rows(
        &self,
        access: &ServerAccess,
        database: &str,
        tables: &[TableName],
    ) -> Result<bool, BackupError>;

    /// Creates a new, empty database. Fails when it exists.
    async fn create_database(
        &self,
        access: &ServerAccess,
        database: &str,
        manifest: &Manifest,
    ) -> Result<(), BackupError>;

    /// Removes everything in an existing database, ending other sessions on it where the engine
    /// would otherwise wait for them. Only called once the user confirmed it.
    async fn recreate_database(
        &self,
        access: &ServerAccess,
        database: &str,
        manifest: &Manifest,
    ) -> Result<(), BackupError>;

    /// Writes a backup of `database` to `out`. `tables` empty means the whole database.
    #[allow(clippy::too_many_arguments)] // the parts of one request
    async fn backup(
        &self,
        access: &ServerAccess,
        database: &str,
        content: BackupContent,
        tables: &[TableName],
        format: &str,
        out: &mut dyn ByteSink,
        cancel: &dyn Cancellation,
    ) -> Result<BackupSummary, BackupError>;

    /// Restores into an existing database, which is empty unless only data is loaded.
    async fn restore(
        &self,
        access: &ServerAccess,
        database: &str,
        spec: RestoreSpec<'_>,
        input: &mut dyn ByteSource,
        cancel: &dyn Cancellation,
    ) -> Result<(), BackupError>;
}
