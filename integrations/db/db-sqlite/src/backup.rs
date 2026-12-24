//! Backups with SQLite's online backup: a consistent copy of the database file, made while it
//! is in use, and copied back the same way (the target changes in one step or not at all).
//!
//! A database is its file: a "database name" here is the file's path.

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use domain::{
    BackupCapabilities, BackupContent, DriverKind, DumpFormat, Manifest, TableName,
};
use ports::{
    BackupEngine, BackupError, BackupSummary, ByteSink, ByteSource, Cancellation, DbError,
    RestoreSpec, ServerAccess, ServerInfo,
};
use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, OpenFlags};
use tempfile::TempDir;

const FORMAT: &str = "sqlite-database";
const ENGINE: &str = "sqlite";
/// Pages copied between two looks at whether to stop.
const PAGES: i32 = 256;
const PIECE: usize = 64 * 1024;
const BUSY: Duration = Duration::from_secs(10);

#[derive(Debug, Default, Clone, Copy)]
pub struct SqliteBackup;

impl SqliteBackup {
    pub fn new() -> Self {
        Self
    }
}

fn info() -> ServerInfo {
    ServerInfo {
        engine: ENGINE.into(),
        version: rusqlite::version().to_owned(),
    }
}

fn sql(path: &Path, e: rusqlite::Error) -> BackupError {
    BackupError::Db(DbError::Query(format!("{}: {e}", path.display())))
}

fn io(e: std::io::Error) -> BackupError {
    BackupError::Io(format!("temporary file: {e}"))
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, BackupError> + Send + 'static,
) -> Result<T, BackupError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| BackupError::Io(e.to_string()))?
}

/// A folder only this user can read, removed with everything in it when dropped.
fn private_dir() -> Result<TempDir, BackupError> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("fathom-sqlite-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    builder.tempdir().map_err(io)
}

fn open(path: &Path, flags: OpenFlags) -> Result<Connection, BackupError> {
    let conn = Connection::open_with_flags(
        path,
        flags | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_URI,
    )
    .map_err(|e| sql(path, e))?;
    conn.busy_timeout(BUSY).map_err(|e| sql(path, e))?;
    Ok(conn)
}

/// Copies one database over another, stopping when told to (the target then keeps what it had).
fn copy(
    from: &Connection,
    to: &mut Connection,
    path: &Path,
    stop: &AtomicBool,
) -> Result<(), BackupError> {
    let backup = Backup::new(from, to).map_err(|e| sql(path, e))?;
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err(BackupError::Cancelled);
        }
        match backup.step(PAGES).map_err(|e| sql(path, e))? {
            StepResult::Done => return Ok(()),
            StepResult::More => {}
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

/// Runs blocking work that watches a stop flag, setting it when cancelled. The work is always
/// waited for, so that nothing is left running.
async fn stoppable<T: Send + 'static>(
    cancel: &dyn Cancellation,
    work: impl FnOnce(&AtomicBool) -> Result<T, BackupError> + Send + 'static,
) -> Result<T, BackupError> {
    let stop = Arc::new(AtomicBool::new(cancel.is_cancelled()));
    let flag = stop.clone();
    let mut task = tokio::task::spawn_blocking(move || work(&flag));
    let done = tokio::select! {
        done = &mut task => done,
        () = cancel.cancelled() => {
            stop.store(true, Ordering::SeqCst);
            task.await
        }
    };
    done.map_err(|e| BackupError::Io(e.to_string()))?
}

fn exists(path: &Path) -> Result<Option<u64>, BackupError> {
    match std::fs::metadata(path) {
        Ok(m) if m.is_file() => Ok(Some(m.len())),
        Ok(_) => Err(BackupError::Db(DbError::Connection(format!(
            "{} is not a file",
            path.display()
        )))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(BackupError::Db(DbError::Connection(format!(
            "{}: {e}",
            path.display()
        )))),
    }
}

#[async_trait]
impl BackupEngine for SqliteBackup {
    fn kind(&self) -> DriverKind {
        DriverKind::new(ENGINE)
    }

    fn capabilities(&self) -> BackupCapabilities {
        BackupCapabilities {
            contents: vec![BackupContent::Full],
            choose_tables: false,
            formats: vec![DumpFormat::new(
                FORMAT,
                "SQLite database, compressed",
                "database.sqlite",
                true,
            )],
            restore_owners: false,
            notes: Vec::new(),
        }
    }

    fn database_label(&self, database: &str) -> String {
        Path::new(database)
            .file_name()
            .map_or_else(|| database.to_owned(), |n| n.to_string_lossy().into_owned())
    }

    async fn check_restore(
        &self,
        _access: &ServerAccess,
        format: &str,
    ) -> Result<ServerInfo, BackupError> {
        if format != FORMAT {
            return Err(BackupError::Unsupported(format!(
                "SQLite cannot restore the `{format}` format"
            )));
        }
        Ok(info())
    }

    async fn tables(
        &self,
        _access: &ServerAccess,
        _database: &str,
    ) -> Result<Vec<TableName>, BackupError> {
        Ok(Vec::new())
    }

    async fn is_empty(
        &self,
        _access: &ServerAccess,
        database: &str,
    ) -> Result<Option<bool>, BackupError> {
        let path = PathBuf::from(database);
        blocking(move || match exists(&path)? {
            None => Ok(None),
            Some(0) => Ok(Some(true)),
            Some(_) => {
                let conn = open(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
                let objects: i64 = conn
                    .query_row(
                        "SELECT count(*) FROM sqlite_master WHERE name NOT LIKE 'sqlite\\_%' \
                         ESCAPE '\\'",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(|e| sql(&path, e))?;
                Ok(Some(objects == 0))
            }
        })
        .await
    }

    async fn has_rows(
        &self,
        access: &ServerAccess,
        database: &str,
        _tables: &[TableName],
    ) -> Result<bool, BackupError> {
        // Data-only restores are not supported; anything in the file counts.
        Ok(self.is_empty(access, database).await? == Some(false))
    }

    async fn create_database(
        &self,
        _access: &ServerAccess,
        database: &str,
        _manifest: &Manifest,
    ) -> Result<(), BackupError> {
        let path = PathBuf::from(database);
        if !path.is_absolute() {
            return Err(BackupError::Db(DbError::Connection(
                "Enter the full path of the new database file.".into(),
            )));
        }
        blocking(move || {
            // Never over an existing file.
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .map(|_| ())
                .map_err(|e| {
                    BackupError::Db(DbError::Connection(format!("{}: {e}", path.display())))
                })
        })
        .await
    }

    async fn recreate_database(
        &self,
        _access: &ServerAccess,
        _database: &str,
        _manifest: &Manifest,
    ) -> Result<(), BackupError> {
        // Copying the backup over the file replaces everything in it, in one step.
        Ok(())
    }

    async fn backup(
        &self,
        access: &ServerAccess,
        database: &str,
        content: BackupContent,
        tables: &[TableName],
        format: &str,
        out: &mut dyn ByteSink,
        cancel: &dyn Cancellation,
    ) -> Result<BackupSummary, BackupError> {
        if content != BackupContent::Full || !tables.is_empty() || format != FORMAT {
            return Err(BackupError::Unsupported(
                "SQLite backups are of the whole database".into(),
            ));
        }
        let _ = access;
        let source = PathBuf::from(database);
        let dir = private_dir()?;
        let copy_path = dir.path().join("database");
        let target = copy_path.clone();
        stoppable(cancel, move |stop| {
            if exists(&source)?.is_none() {
                return Err(BackupError::Db(DbError::Connection(format!(
                    "{} does not exist",
                    source.display()
                ))));
            }
            // Read-write where allowed: a database in WAL mode needs it to be read.
            let from = open(&source, OpenFlags::SQLITE_OPEN_READ_WRITE)
                .or_else(|_| open(&source, OpenFlags::SQLITE_OPEN_READ_ONLY))?;
            let mut to = open(
                &target,
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
            )?;
            copy(&from, &mut to, &source, stop)
        })
        .await?;

        let mut file = std::fs::File::open(&copy_path).map_err(io)?;
        loop {
            if cancel.is_cancelled() {
                return Err(BackupError::Cancelled);
            }
            let (back, chunk) = blocking(move || {
                let mut chunk = vec![0; PIECE];
                let n = file.read(&mut chunk).map_err(io)?;
                chunk.truncate(n);
                Ok((file, chunk))
            })
            .await?;
            file = back;
            if chunk.is_empty() {
                break;
            }
            out.write(&chunk).await?;
        }
        Ok(BackupSummary {
            server: info(),
            tool_version: None,
            properties: Default::default(),
            warnings: Vec::new(),
        })
    }

    async fn restore(
        &self,
        _access: &ServerAccess,
        database: &str,
        _spec: RestoreSpec<'_>,
        input: &mut dyn ByteSource,
        cancel: &dyn Cancellation,
    ) -> Result<(), BackupError> {
        let target = PathBuf::from(database);
        let dir = private_dir()?;
        let copy_path = dir.path().join("database");
        let mut file = std::fs::File::create(&copy_path).map_err(io)?;
        while let Some(chunk) = input.next_chunk().await? {
            if cancel.is_cancelled() {
                return Err(BackupError::Cancelled);
            }
            file = blocking(move || {
                file.write_all(&chunk).map_err(io)?;
                Ok(file)
            })
            .await?;
        }
        drop(file);
        stoppable(cancel, move |stop| {
            let broken =
                |why: String| BackupError::Corrupt(format!("The backup is not usable: {why}"));
            let from = open(&copy_path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            // The file may come from someone else: its own SQL may call nothing unusual.
            from.execute_batch("PRAGMA trusted_schema = OFF;")
                .map_err(|e| broken(e.to_string()))?;
            let check: String = from
                .query_row("PRAGMA quick_check(1)", [], |r| r.get(0))
                .map_err(|e| broken(e.to_string()))?;
            if check != "ok" {
                return Err(broken(check));
            }
            let mut to = open(&target, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            copy(&from, &mut to, &target, stop)
        })
        .await
    }
}
