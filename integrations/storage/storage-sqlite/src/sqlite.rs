use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use domain::{
    BackupContent, ConnectionId, ConnectionProfile, DriverKind, SavedQuery, SavedQueryId, SecretRef,
};
use ports::{
    BackupHistoryRepository, BackupRecord, ConnectionRepository, HistoryEntry,
    QueryHistoryRepository, SavedQueryRepository, SettingsRepository, StorageError,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use uuid::Uuid;

/// Current schema version, stored in `PRAGMA user_version`.
const SCHEMA_VERSION: i64 = 3;

const MIGRATION_V1: &str = "
CREATE TABLE connections (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    driver_kind TEXT NOT NULL,
    host TEXT NOT NULL,
    port INTEGER,
    database TEXT,
    username TEXT NOT NULL,
    secret_ref TEXT
);
CREATE TABLE connection_options (
    connection_id TEXT NOT NULL REFERENCES connections(id) ON DELETE CASCADE,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (connection_id, key)
);
CREATE TABLE query_history (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    connection_id TEXT NOT NULL,
    text TEXT NOT NULL,
    executed_at_ms INTEGER NOT NULL,
    elapsed_ms INTEGER NOT NULL,
    succeeded INTEGER NOT NULL
);
CREATE INDEX query_history_by_connection ON query_history(connection_id, seq);
CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
";

/// Version 2 adds saved queries. It only adds a table, so existing data is untouched.
const MIGRATION_V2: &str = "
    CREATE TABLE saved_queries (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        text TEXT NOT NULL,
        connection_id TEXT,
        updated_at_ms INTEGER NOT NULL
    );
    CREATE UNIQUE INDEX saved_queries_by_name ON saved_queries(lower(name));
";

/// Version 3 adds the history of backups. It only adds a table.
const MIGRATION_V3: &str = "
    CREATE TABLE backup_history (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        connection_id TEXT NOT NULL,
        database TEXT NOT NULL,
        engine TEXT NOT NULL,
        destination TEXT NOT NULL,
        path TEXT NOT NULL,
        content TEXT NOT NULL,
        started_at_ms INTEGER NOT NULL,
        size INTEGER NOT NULL,
        error TEXT
    );
";

fn schema_version(conn: &Connection) -> Result<i64, StorageError> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(backend)
}

/// Brings the file to [`SCHEMA_VERSION`] in one transaction, so that an interrupted upgrade can
/// be repeated, and takes the write lock before looking: two programs may open a new or old
/// file at the same moment.
fn upgrade(conn: &mut Connection) -> Result<(), StorageError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(backend)?;
    let version = schema_version(&tx)?;
    if version > SCHEMA_VERSION {
        return Err(StorageError::Backend(format!(
            "database schema version {version} is newer than supported {SCHEMA_VERSION}"
        )));
    }
    for (from, migration) in [MIGRATION_V1, MIGRATION_V2, MIGRATION_V3]
        .iter()
        .enumerate()
    {
        let to = from as i64 + 1;
        if version < to {
            tx.execute_batch(&format!("{migration} PRAGMA user_version = {to};"))
                .map_err(backend)?;
        }
    }
    tx.commit().map_err(backend)
}

/// SQLite-backed connection, history and settings repositories (one database file).
///
/// Operations are short and synchronous; use cases run on the background runtime.
pub struct SqliteStore {
    conn: Mutex<Connection>,
}

fn backend(e: rusqlite::Error) -> StorageError {
    StorageError::Backend(e.to_string())
}

impl SqliteStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        Self::from_connection(Connection::open(path).map_err(backend)?)
    }

    pub fn open_in_memory() -> Result<Self, StorageError> {
        Self::from_connection(Connection::open_in_memory().map_err(backend)?)
    }

    fn from_connection(mut conn: Connection) -> Result<Self, StorageError> {
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .map_err(backend)?;
        if schema_version(&conn)? != SCHEMA_VERSION {
            upgrade(&mut conn)?;
        }
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn parse_id(s: &str) -> Result<ConnectionId, StorageError> {
    Uuid::parse_str(s)
        .map(ConnectionId)
        .map_err(|e| StorageError::Backend(format!("invalid connection id in database: {e}")))
}

fn load_profile(conn: &Connection, id: &str) -> Result<Option<ConnectionProfile>, StorageError> {
    let row = conn
        .query_row(
            "SELECT id, name, driver_kind, host, port, database, username, secret_ref
             FROM connections WHERE id = ?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<u16>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, Option<String>>(7)?,
                ))
            },
        )
        .optional()
        .map_err(backend)?;
    let Some((id, name, kind, host, port, database, username, secret_ref)) = row else {
        return Ok(None);
    };
    let mut stmt = conn
        .prepare("SELECT key, value FROM connection_options WHERE connection_id = ?1")
        .map_err(backend)?;
    let options = stmt
        .query_map([&id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(backend)?
        .collect::<Result<_, _>>()
        .map_err(backend)?;
    Ok(Some(ConnectionProfile {
        id: parse_id(&id)?,
        name,
        driver_kind: DriverKind::new(kind),
        host,
        port,
        database,
        username,
        secret_ref: secret_ref.map(SecretRef::new),
        options,
    }))
}

#[async_trait]
impl ConnectionRepository for SqliteStore {
    async fn list(&self) -> Result<Vec<ConnectionProfile>, StorageError> {
        let conn = self.conn();
        let ids: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT id FROM connections")
                .map_err(backend)?;
            stmt.query_map([], |r| r.get(0))
                .map_err(backend)?
                .collect::<Result<_, _>>()
                .map_err(backend)?
        };
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(p) = load_profile(&conn, &id)? {
                out.push(p);
            }
        }
        Ok(out)
    }

    async fn get(&self, id: ConnectionId) -> Result<ConnectionProfile, StorageError> {
        load_profile(&self.conn(), &id.0.to_string())?.ok_or(StorageError::NotFound)
    }

    async fn save(&self, profile: ConnectionProfile) -> Result<(), StorageError> {
        let mut conn = self.conn();
        let tx = conn.transaction().map_err(backend)?;
        let id = profile.id.0.to_string();
        tx.execute(
            "INSERT INTO connections
                 (id, name, driver_kind, host, port, database, username, secret_ref)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET
                 name = ?2, driver_kind = ?3, host = ?4, port = ?5,
                 database = ?6, username = ?7, secret_ref = ?8",
            params![
                id,
                profile.name,
                profile.driver_kind.as_str(),
                profile.host,
                profile.port,
                profile.database,
                profile.username,
                profile.secret_ref.as_ref().map(SecretRef::as_str),
            ],
        )
        .map_err(backend)?;
        tx.execute(
            "DELETE FROM connection_options WHERE connection_id = ?1",
            [&id],
        )
        .map_err(backend)?;
        for (k, v) in &profile.options {
            tx.execute(
                "INSERT INTO connection_options (connection_id, key, value) VALUES (?1, ?2, ?3)",
                params![id, k, v],
            )
            .map_err(backend)?;
        }
        tx.commit().map_err(backend)
    }

    async fn delete(&self, id: ConnectionId) -> Result<(), StorageError> {
        self.conn()
            .execute("DELETE FROM connections WHERE id = ?1", [id.0.to_string()])
            .map_err(backend)?;
        Ok(())
    }
}

fn to_millis(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn from_millis(ms: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(u64::try_from(ms).unwrap_or(0))
}

#[async_trait]
impl QueryHistoryRepository for SqliteStore {
    async fn append(&self, entry: HistoryEntry) -> Result<(), StorageError> {
        self.conn()
            .execute(
                "INSERT INTO query_history
                     (connection_id, text, executed_at_ms, elapsed_ms, succeeded)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    entry.connection_id.0.to_string(),
                    entry.text,
                    to_millis(entry.executed_at),
                    i64::try_from(entry.elapsed.as_millis()).unwrap_or(i64::MAX),
                    entry.succeeded,
                ],
            )
            .map_err(backend)?;
        Ok(())
    }

    async fn recent(
        &self,
        connection_id: ConnectionId,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>, StorageError> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT text, executed_at_ms, elapsed_ms, succeeded FROM query_history
                 WHERE connection_id = ?1 ORDER BY seq DESC LIMIT ?2",
            )
            .map_err(backend)?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = stmt
            .query_map(params![connection_id.0.to_string(), limit], |r| {
                Ok(HistoryEntry {
                    connection_id,
                    text: r.get(0)?,
                    executed_at: from_millis(r.get(1)?),
                    elapsed: Duration::from_millis(u64::try_from(r.get::<_, i64>(2)?).unwrap_or(0)),
                    succeeded: r.get(3)?,
                })
            })
            .map_err(backend)?
            .collect::<Result<_, _>>()
            .map_err(backend)?;
        Ok(rows)
    }
}

#[async_trait]
impl SettingsRepository for SqliteStore {
    async fn get(&self, key: &str) -> Result<Option<String>, StorageError> {
        self.conn()
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()
            .map_err(backend)
    }

    async fn set(&self, key: &str, value: &str) -> Result<(), StorageError> {
        self.conn()
            .execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = ?2",
                params![key, value],
            )
            .map_err(backend)?;
        Ok(())
    }

    async fn update(
        &self,
        key: &str,
        change: &(dyn Fn(Option<String>) -> String + Send + Sync),
    ) -> Result<(), StorageError> {
        let mut conn = self.conn();
        // Immediate: the write lock is taken before the read, also against other processes.
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(backend)?;
        let stored: Option<String> = tx
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()
            .map_err(backend)?;
        tx.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = ?2",
            params![key, change(stored)],
        )
        .map_err(backend)?;
        tx.commit().map_err(backend)
    }
}

#[async_trait]
impl SavedQueryRepository for SqliteStore {
    async fn list(&self) -> Result<Vec<SavedQuery>, StorageError> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT id, name, text, connection_id, updated_at_ms FROM saved_queries
                 ORDER BY lower(name), id",
            )
            .map_err(backend)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })
            .map_err(backend)?;
        let mut out = Vec::new();
        for row in rows {
            let (id, name, text, connection, updated) = row.map_err(backend)?;
            out.push(SavedQuery {
                id: SavedQueryId(Uuid::parse_str(&id).map_err(|e| {
                    StorageError::Backend(format!("invalid saved query id in database: {e}"))
                })?),
                name,
                text,
                connection: connection.as_deref().map(parse_id).transpose()?,
                updated_at: from_millis(updated),
            });
        }
        Ok(out)
    }

    async fn save(&self, query: SavedQuery) -> Result<(), StorageError> {
        self.conn()
            .execute(
                "INSERT INTO saved_queries (id, name, text, connection_id, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(id) DO UPDATE SET
                     name = ?2, text = ?3, connection_id = ?4, updated_at_ms = ?5",
                params![
                    query.id.0.to_string(),
                    query.name,
                    query.text,
                    query.connection.map(|c| c.0.to_string()),
                    to_millis(query.updated_at),
                ],
            )
            .map_err(backend)?;
        Ok(())
    }

    async fn delete(&self, id: SavedQueryId) -> Result<(), StorageError> {
        self.conn()
            .execute(
                "DELETE FROM saved_queries WHERE id = ?1",
                [id.0.to_string()],
            )
            .map_err(backend)?;
        Ok(())
    }
}

fn content_name(content: BackupContent) -> &'static str {
    match content {
        BackupContent::Full => "full",
        BackupContent::SchemaOnly => "schema_only",
        BackupContent::DataOnly => "data_only",
    }
}

#[async_trait]
impl BackupHistoryRepository for SqliteStore {
    async fn record(&self, record: BackupRecord) -> Result<(), StorageError> {
        self.conn()
            .execute(
                "INSERT INTO backup_history
                     (connection_id, database, engine, destination, path, content,
                      started_at_ms, size, error)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    record.connection_id.0.to_string(),
                    record.database,
                    record.engine,
                    record.destination,
                    record.path,
                    content_name(record.content),
                    to_millis(record.started_at),
                    i64::try_from(record.size).unwrap_or(i64::MAX),
                    record.error,
                ],
            )
            .map_err(backend)?;
        Ok(())
    }

    async fn backups(&self, limit: usize) -> Result<Vec<BackupRecord>, StorageError> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT connection_id, database, engine, destination, path, content,
                        started_at_ms, size, error
                 FROM backup_history ORDER BY seq DESC LIMIT ?1",
            )
            .map_err(backend)?;
        let rows = stmt
            .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |r| {
                let connection: String = r.get(0)?;
                let content: String = r.get(5)?;
                let record = BackupRecord {
                    connection_id: ConnectionId(Uuid::nil()),
                    database: r.get(1)?,
                    engine: r.get(2)?,
                    destination: r.get(3)?,
                    path: r.get(4)?,
                    content: BackupContent::ALL
                        .into_iter()
                        .find(|c| content_name(*c) == content)
                        .unwrap_or_default(),
                    started_at: from_millis(r.get(6)?),
                    size: u64::try_from(r.get::<_, i64>(7)?).unwrap_or(0),
                    error: r.get(8)?,
                };
                Ok((connection, record))
            })
            .map_err(backend)?;
        let mut out = Vec::new();
        for row in rows {
            let (connection, record) = row.map_err(backend)?;
            out.push(BackupRecord {
                connection_id: parse_id(&connection)?,
                ..record
            });
        }
        Ok(out)
    }

    async fn forget(&self, destination: &str, path: &str) -> Result<(), StorageError> {
        self.conn()
            .execute(
                "DELETE FROM backup_history WHERE destination = ?1 AND path = ?2",
                [destination, path],
            )
            .map_err(backend)?;
        Ok(())
    }
}
