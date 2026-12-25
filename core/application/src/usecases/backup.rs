//! Backing up and restoring databases, and the rules that protect what is already there:
//! nothing is changed before the backup was checked, a database with something in it is only
//! overwritten when its name was typed (checked against the server, not against what a screen
//! showed), and read-only connections refuse restores.

use std::sync::Arc;

use async_trait::async_trait;
use domain::backup::{MANIFEST_FILE, MANIFEST_FORMAT};
use domain::{
    BackupCapabilities, BackupContent, ConnectionId, ConnectionProfile, DumpFormat, Manifest,
    TableName,
};
use serde::{Deserialize, Serialize};

use crate::backup::{
    StorageSink, StorageSource, Stored, data_path, manifest_path, parse_manifest, safe_segment,
    timestamp,
};
use crate::error::UseCaseError;
use crate::error_text::describe;
use crate::gate::Gate;
use crate::ports::registry::BackupRegistry;
use crate::ports::storage::write_file;
use crate::ports::{
    BackupEngine, BackupError, BackupHistoryRepository, BackupRecord, Cancellation, Clock,
    Compatibility, ConnectionRepository, FileStorage, FileStorageError, RestoreSpec, SecretStore,
    ServerAccess, ServerInfo, StorageError, ToolError,
};

/// The most a manifest may be.
const MAX_MANIFEST: usize = 4 * 1024 * 1024;
/// The most files looked at for manifests in one folder.
const MAX_LISTED: usize = 20_000;

const EXECUTES_SQL: &str = "Restoring runs the SQL stored in the backup with this connection's \
                            rights. Only restore backups you trust.";

fn use_case(e: BackupError) -> UseCaseError {
    match e {
        BackupError::Db(e) => UseCaseError::Db(e),
        BackupError::Cancelled => UseCaseError::Cancelled,
        BackupError::Tool(e @ ToolError::NotFound { .. }) => UseCaseError::Blocked(format!(
            "{e}\nHint: install the database's client tools, or set the tool under \
             [backup.tools] in fathom.toml (a path, or a command such as a container)."
        )),
        BackupError::Unsupported(m) => UseCaseError::Blocked(format!("Not supported: {m}")),
        e => UseCaseError::Blocked(e.to_string()),
    }
}

/// What a backup dialog needs for one database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupOptions {
    pub capabilities: BackupCapabilities,
    /// The tables that can be chosen, when the engine lets them be chosen.
    pub tables: Vec<TableName>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupRequest {
    pub connection: ConnectionId,
    pub database: String,
    /// The storage connection's name.
    pub destination: String,
    /// A folder inside it (may be empty).
    pub folder: String,
    pub content: BackupContent,
    /// Empty: the whole database.
    pub tables: Vec<TableName>,
    /// A [`DumpFormat::id`]; empty: the engine's default.
    pub format: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupDone {
    /// The backup's folder in the storage.
    pub path: String,
    /// Where the data file is, for display.
    pub location: String,
    #[serde(with = "domain::wire::text")]
    pub size: u64,
    pub warnings: Vec<String>,
}

/// One backup found in storage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupEntry {
    pub path: String,
    /// `Err`: why it cannot be used.
    pub manifest: Result<Manifest, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupList {
    /// Newest first.
    pub entries: Vec<BackupEntry>,
    /// Not all of the folder was looked at.
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RestoreMode {
    /// A database that does not exist yet, created for the restore.
    NewDatabase,
    Existing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreRequest {
    pub destination: String,
    /// The backup's folder.
    pub path: String,
    pub connection: ConnectionId,
    pub database: String,
    pub mode: RestoreMode,
    /// What the user typed to allow overwriting a database that holds something.
    pub confirmation: Option<String>,
    /// Also restore owners and privileges.
    pub owners: bool,
}

/// What a restore would meet, for the dialog. The restore itself checks everything again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreCheck {
    pub manifest: Manifest,
    /// What has to be typed before the restore may overwrite (`None`: nothing to type).
    pub confirm: Option<String>,
    /// Why this restore is refused.
    pub refusal: Option<String>,
    pub warnings: Vec<String>,
    /// Owners and privileges can be restored for this backup.
    pub can_restore_owners: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RestorePhase {
    /// Checking the whole file before anything is changed.
    Verifying,
    Restoring,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreDone {
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreFailed {
    pub cancelled: bool,
    /// What happened, including what was left behind.
    pub message: String,
}

/// Lets a front end's backend act right before a database is changed.
#[async_trait]
pub trait RestoreHooks: Send + Sync {
    /// The backup was checked and the restore is allowed: close what must be closed.
    async fn before_change(&self, _connection: ConnectionId, _database: &str) {}
}

pub struct NoHooks;

#[async_trait]
impl RestoreHooks for NoHooks {}

/// Records nothing: for wiring without a history.
pub struct NoBackupHistory;

#[async_trait]
impl BackupHistoryRepository for NoBackupHistory {
    async fn record(&self, _record: BackupRecord) -> Result<(), StorageError> {
        Ok(())
    }
    async fn backups(&self, _limit: usize) -> Result<Vec<BackupRecord>, StorageError> {
        Ok(Vec::new())
    }
    async fn forget(&self, _destination: &str, _path: &str) -> Result<(), StorageError> {
        Ok(())
    }
}

pub struct Backups {
    engines: Arc<BackupRegistry>,
    connections: Arc<dyn ConnectionRepository>,
    gate: Gate,
    history: Arc<dyn BackupHistoryRepository>,
    clock: Arc<dyn Clock>,
}

struct Target {
    engine: Arc<dyn BackupEngine>,
    access: ServerAccess,
}

/// What a restore into a database that exists has to do first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prepare {
    Create,
    /// Restore into it as it is.
    Keep,
    /// It holds something: empty it first.
    Recreate,
}

fn check_name(database: &str) -> Result<(), UseCaseError> {
    if database.is_empty() || database.contains('\0') {
        return Err(UseCaseError::Blocked("Enter a database name.".into()));
    }
    Ok(())
}

impl Backups {
    pub fn new(
        engines: Arc<BackupRegistry>,
        connections: Arc<dyn ConnectionRepository>,
        secrets: Arc<dyn SecretStore>,
        history: Arc<dyn BackupHistoryRepository>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            engines,
            connections,
            gate: Gate::open(secrets),
            history,
            clock,
        }
    }

    pub(crate) fn with_gate(mut self, gate: Gate) -> Self {
        self.gate = gate;
        self
    }

    async fn target(&self, id: ConnectionId) -> Result<Target, UseCaseError> {
        let profile: ConnectionProfile = match self.connections.get(id).await {
            Ok(p) => p,
            Err(StorageError::NotFound) => return Err(UseCaseError::ConnectionNotFound(id)),
            Err(e) => return Err(e.into()),
        };
        let engine = self.engines.get(&profile.driver_kind).ok_or_else(|| {
            UseCaseError::Blocked(format!(
                "This build cannot back up `{}` databases.",
                profile.driver_kind.as_str()
            ))
        })?;
        self.gate.allow(&profile)?;
        let password = self.gate.password(&profile, None).await?;
        Ok(Target {
            engine,
            access: ServerAccess {
                profile,
                password,
                isolated: self.gate.policy.is_hosted(),
            },
        })
    }

    pub async fn options(
        &self,
        connection: ConnectionId,
        database: &str,
    ) -> Result<BackupOptions, UseCaseError> {
        check_name(database)?;
        let target = self.target(connection).await?;
        let capabilities = target.engine.capabilities();
        let tables = if capabilities.choose_tables {
            target
                .engine
                .tables(&target.access, database)
                .await
                .map_err(use_case)?
        } else {
            Vec::new()
        };
        Ok(BackupOptions {
            capabilities,
            tables,
        })
    }

    /// Backs up one database into a new folder of the storage. The manifest is written last.
    pub async fn backup(
        &self,
        storage: &dyn FileStorage,
        request: &BackupRequest,
        cancel: &dyn Cancellation,
        progress: &mut (dyn FnMut(u64) + Send),
    ) -> Result<BackupDone, UseCaseError> {
        let started = self.clock.now();
        let mut engine_name = String::new();
        let result = self
            .write_backup(storage, request, cancel, progress, &mut engine_name)
            .await;
        let record = BackupRecord {
            connection_id: request.connection,
            database: request.database.clone(),
            engine: engine_name,
            destination: request.destination.clone(),
            path: result
                .as_ref()
                .map_or_else(|_| String::new(), |d| d.path.clone()),
            content: request.content,
            started_at: started,
            size: result.as_ref().map_or(0, |d| d.size),
            error: result.as_ref().err().map(|e| describe(e).to_text()),
        };
        // The history is extra: losing an entry must not turn a good backup into a failure.
        let _ = self.history.record(record).await;
        result
    }

    async fn write_backup(
        &self,
        storage: &dyn FileStorage,
        request: &BackupRequest,
        cancel: &dyn Cancellation,
        progress: &mut (dyn FnMut(u64) + Send),
        engine_name: &mut String,
    ) -> Result<BackupDone, UseCaseError> {
        check_name(&request.database)?;
        let target = self.target(request.connection).await?;
        let capabilities = target.engine.capabilities();
        if !capabilities.contents.contains(&request.content) {
            return Err(UseCaseError::Blocked(format!(
                "`{}` backups are not supported for this database.",
                request.content.label()
            )));
        }
        if !request.tables.is_empty() && !capabilities.choose_tables {
            return Err(UseCaseError::Blocked(
                "Tables cannot be chosen for this database.".into(),
            ));
        }
        let format: &DumpFormat = capabilities
            .formats
            .iter()
            .find(|f| request.format.is_empty() || f.id == request.format)
            .ok_or_else(|| UseCaseError::Blocked("That backup format does not exist.".into()))?;

        let (created_at, stamp) = timestamp(self.clock.now());
        let parent = [
            request.folder.trim_matches('/'),
            &safe_segment(&target.access.profile.name),
            &safe_segment(&target.engine.database_label(&request.database)),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/");
        // A second backup within the same second gets a folder of its own.
        let mut dir = format!("{parent}/{stamp}");
        let mut n = 1;
        let writer = loop {
            let path = format!("{dir}/{}", format.data_file());
            match storage.create(&path).await {
                Ok(writer) => break writer,
                Err(FileStorageError::AlreadyExists(_)) if n < 100 => {
                    n += 1;
                    dir = format!("{parent}/{stamp}-{n}");
                }
                Err(e) => return Err(e.into()),
            }
        };

        let mut sink = StorageSink::new(writer, format.gzip, cancel, progress);
        let summary = target
            .engine
            .backup(
                &target.access,
                &request.database,
                request.content,
                &request.tables,
                &format.id,
                &mut sink,
                cancel,
            )
            .await;
        let summary = match summary {
            Ok(summary) if !cancel.is_cancelled() => summary,
            other => {
                sink.abort().await;
                return Err(other.err().map_or(UseCaseError::Cancelled, use_case));
            }
        };
        *engine_name = summary.server.engine.clone();
        let (location, stored) = sink.finish().await.map_err(use_case)?;

        let manifest = Manifest {
            format_version: MANIFEST_FORMAT,
            engine: summary.server.engine,
            server_version: summary.server.version,
            tool_version: summary.tool_version,
            fathom_version: env!("CARGO_PKG_VERSION").to_owned(),
            database: target.engine.database_label(&request.database),
            content: request.content,
            tables: request.tables.clone(),
            created_at,
            dump_format: format.id.clone(),
            data_file: format.data_file(),
            size: stored.size,
            sha256: stored.sha256,
            properties: summary.properties,
            warnings: summary.warnings.clone(),
        };
        let bytes = manifest_file(&manifest).map_err(|e| UseCaseError::Blocked(e.to_string()))?;
        if let Err(e) = write_file(storage, &manifest_path(&dir), &bytes).await {
            // Without a manifest it is incomplete and could never be used; this run made it.
            let _ = storage
                .delete(&format!("{dir}/{}", format.data_file()))
                .await;
            return Err(e.into());
        }
        Ok(BackupDone {
            path: dir,
            location,
            size: manifest.size,
            warnings: summary.warnings,
        })
    }

    /// The backups in a folder of a storage, found by their manifests.
    pub async fn list(
        &self,
        storage: &dyn FileStorage,
        folder: &str,
    ) -> Result<BackupList, UseCaseError> {
        let listing = storage.list(folder, MAX_LISTED).await?;
        let mut entries = Vec::new();
        for file in &listing.files {
            let dir = if file.path == MANIFEST_FILE {
                ""
            } else if let Some(dir) = file
                .path
                .strip_suffix(MANIFEST_FILE)
                .and_then(|d| d.strip_suffix('/'))
            {
                dir
            } else {
                continue;
            };
            entries.push(BackupEntry {
                path: dir.to_owned(),
                manifest: read_manifest(storage, dir).await,
            });
        }
        let created = |e: &BackupEntry| {
            e.manifest
                .as_ref()
                .map_or_else(|_| String::new(), |m| m.created_at.clone())
        };
        entries.sort_by(|a, b| {
            created(b)
                .cmp(&created(a))
                .then_with(|| b.path.cmp(&a.path))
        });
        Ok(BackupList {
            entries,
            truncated: listing.truncated,
        })
    }

    /// Deletes one backup, manifest first, so that what is left if this stops halfway is not
    /// taken for a backup. Only ever called on the user's confirmed request.
    pub async fn delete(
        &self,
        storage: &dyn FileStorage,
        destination: &str,
        dir: &str,
    ) -> Result<(), UseCaseError> {
        let manifest = read_manifest(storage, dir)
            .await
            .map_err(UseCaseError::Blocked)?;
        let data = data_path(dir, &manifest).map_err(UseCaseError::Blocked)?;
        storage.delete(&manifest_path(dir)).await?;
        match storage.delete(&data).await {
            Ok(()) | Err(FileStorageError::NotFound(_)) => {}
            Err(e) => return Err(e.into()),
        }
        let _ = self.history.forget(destination, dir).await;
        Ok(())
    }

    pub async fn history(&self, limit: usize) -> Result<Vec<BackupRecord>, UseCaseError> {
        Ok(self.history.backups(limit).await?)
    }

    /// Everything that can be said before a restore starts. Changes nothing.
    pub async fn check_restore(
        &self,
        storage: &dyn FileStorage,
        request: &RestoreRequest,
    ) -> Result<RestoreCheck, UseCaseError> {
        let manifest = read_manifest(storage, &request.path)
            .await
            .map_err(UseCaseError::Blocked)?;
        let target = self.target(request.connection).await?;
        let mut check = RestoreCheck {
            can_restore_owners: target.engine.capabilities().restore_owners,
            manifest,
            confirm: None,
            refusal: None,
            warnings: vec![EXECUTES_SQL.to_owned()],
        };
        let allowed = async {
            let (server, warnings) = preflight(&target, &check.manifest, request).await?;
            let prepare = prepare(&target, &check.manifest, request).await?;
            Ok::<_, UseCaseError>((server, warnings, prepare))
        };
        match allowed.await {
            Ok((_, warnings, prepare)) => {
                check.warnings.extend(warnings);
                if prepare.1 {
                    let label = target.engine.database_label(&request.database);
                    check.confirm = Some(label.clone());
                    check
                        .warnings
                        .push(overwrite_warning(&label, &check.manifest, prepare.0));
                }
            }
            Err(e) => check.refusal = Some(describe(&e).to_text()),
        }
        check.warnings.extend(check.manifest.warnings.clone());
        Ok(check)
    }

    /// Restores a backup. The order matters: refusals that need no work, the whole file checked,
    /// then the target looked at again, and only then is anything changed.
    pub async fn restore(
        &self,
        storage: &dyn FileStorage,
        request: &RestoreRequest,
        hooks: &dyn RestoreHooks,
        cancel: &dyn Cancellation,
        progress: &mut (dyn FnMut(RestorePhase, u64, u64) + Send),
    ) -> Result<RestoreDone, RestoreFailed> {
        let mut left_behind = None;
        let result = self
            .run_restore(storage, request, hooks, cancel, progress, &mut left_behind)
            .await;
        result.map_err(|e| {
            let cancelled = e == UseCaseError::Cancelled || cancel.is_cancelled();
            let mut message = if cancelled {
                "The restore was cancelled.".to_owned()
            } else {
                format!("The restore failed: {}", describe(&e).to_text())
            };
            if let Some(left) = left_behind {
                message.push('\n');
                message.push_str(&left);
            }
            RestoreFailed { cancelled, message }
        })
    }

    #[allow(clippy::too_many_arguments)] // the parts of one restore
    async fn run_restore(
        &self,
        storage: &dyn FileStorage,
        request: &RestoreRequest,
        hooks: &dyn RestoreHooks,
        cancel: &dyn Cancellation,
        progress: &mut (dyn FnMut(RestorePhase, u64, u64) + Send),
        left_behind: &mut Option<String>,
    ) -> Result<RestoreDone, UseCaseError> {
        let manifest = read_manifest(storage, &request.path)
            .await
            .map_err(UseCaseError::Blocked)?;
        let target = self.target(request.connection).await?;
        let (_, mut warnings) = preflight(&target, &manifest, request).await?;
        // Also here, so that nothing is read for a restore that would be refused anyway.
        confirmed(
            &target,
            request,
            prepare(&target, &manifest, request).await?.1,
        )?;

        let data = data_path(&request.path, &manifest).map_err(UseCaseError::Blocked)?;
        let format = target
            .engine
            .capabilities()
            .formats
            .into_iter()
            .find(|f| f.id == manifest.dump_format)
            .ok_or_else(|| {
                UseCaseError::Blocked(format!(
                    "The backup is in the `{}` format, which this database cannot restore.",
                    manifest.dump_format
                ))
            })?;
        let expected = Stored {
            size: manifest.size,
            sha256: manifest.sha256.clone(),
        };
        {
            let mut checked = |done| progress(RestorePhase::Verifying, done, manifest.size);
            StorageSource::new(
                storage.open(&data).await?,
                format.gzip,
                expected.clone(),
                cancel,
                &mut checked,
            )
            .check()
            .await
            .map_err(use_case)?;
        }

        // Looked at again, now: checking a large file takes time.
        confirmed(
            &target,
            request,
            prepare(&target, &manifest, request).await?.1,
        )?;
        let reader = storage.open(&data).await?;
        hooks
            .before_change(request.connection, &request.database)
            .await;
        // And once more, right before the change: a statement of a session that was just
        // closed may still have written something.
        let (prepare, in_use) = prepare(&target, &manifest, request).await?;
        confirmed(&target, request, in_use)?;
        if cancel.is_cancelled() {
            return Err(UseCaseError::Cancelled);
        }
        let database = &request.database;
        let access = &target.access;
        match prepare {
            Prepare::Create => {
                target
                    .engine
                    .create_database(access, database, &manifest)
                    .await
                    .map_err(use_case)?;
                *left_behind = Some(format!(
                    "The new database `{database}` was created by this restore and is left \
                     behind, possibly with only part of the data. Delete it before trying again."
                ));
            }
            Prepare::Keep => {
                *left_behind = Some(format!("`{database}` may now hold part of the backup."));
            }
            Prepare::Recreate => {
                *left_behind = Some(format!(
                    "`{database}` had already been emptied; it is left empty or partly restored."
                ));
                target
                    .engine
                    .recreate_database(access, database, &manifest)
                    .await
                    .map_err(use_case)?;
            }
        }
        let mut restored = |done| progress(RestorePhase::Restoring, done, manifest.size);
        let mut source = StorageSource::new(reader, format.gzip, expected, cancel, &mut restored);
        target
            .engine
            .restore(
                access,
                database,
                RestoreSpec {
                    manifest: &manifest,
                    owners: request.owners && target.engine.capabilities().restore_owners,
                },
                &mut source,
                cancel,
            )
            .await
            .map_err(use_case)?;
        warnings.extend(manifest.warnings.clone());
        Ok(RestoreDone { warnings })
    }
}

/// The manifest as it is stored. Messages write its size as text (JavaScript could not hold a
/// large one exactly); the file keeps the number that every version of Fathom reads.
fn manifest_file(manifest: &Manifest) -> serde_json::Result<Vec<u8>> {
    let mut value = serde_json::to_value(manifest)?;
    value["size"] = manifest.size.into();
    serde_json::to_vec_pretty(&value)
}

async fn read_manifest(storage: &dyn FileStorage, dir: &str) -> Result<Manifest, String> {
    let incomplete =
        || format!("`{dir}` has no manifest: it is not a backup, or one that was not finished.");
    let mut reader = match storage.open(&manifest_path(dir)).await {
        Ok(reader) => reader,
        Err(FileStorageError::NotFound(_)) => return Err(incomplete()),
        Err(e) => return Err(e.to_string()),
    };
    let mut bytes = Vec::new();
    while let Some(chunk) = reader.next_chunk().await.map_err(|e| e.to_string())? {
        bytes.extend(chunk);
        if bytes.len() > MAX_MANIFEST {
            return Err("The manifest is implausibly large.".into());
        }
    }
    parse_manifest(&bytes)
}

/// The refusals that depend only on the request, the backup and the server's kind.
async fn preflight(
    target: &Target,
    manifest: &Manifest,
    request: &RestoreRequest,
) -> Result<(ServerInfo, Vec<String>), UseCaseError> {
    check_name(&request.database)?;
    if target.access.profile.read_only() {
        return Err(UseCaseError::Blocked(
            "Read-only connections refuse restores.".into(),
        ));
    }
    if target.engine.is_system_database(&request.database) {
        return Err(UseCaseError::Blocked(format!(
            "`{}` belongs to the server; nothing is restored into it.",
            request.database
        )));
    }
    if manifest.content == BackupContent::DataOnly && request.mode == RestoreMode::NewDatabase {
        return Err(UseCaseError::Blocked(
            "A data-only backup has no tables: restore it into an existing database that has \
             them."
                .into(),
        ));
    }
    let server = target
        .engine
        .check_restore(&target.access, &manifest.dump_format)
        .await
        .map_err(use_case)?;
    let mut warnings = Vec::new();
    match target.engine.compatibility(&manifest.engine, &server) {
        Compatibility::Same => {}
        Compatibility::Warn(warning) => warnings.push(warning),
        Compatibility::Refuse(why) => return Err(UseCaseError::Blocked(why)),
    }
    let major = |v: &str| {
        v.split(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|n| n.parse::<u32>().ok())
    };
    if let (Some(from), Some(to)) = (major(&manifest.server_version), major(&server.version))
        && from > to
    {
        warnings.push(format!(
            "The backup was made on version {} and the server is {}: restoring into an older \
             server can fail.",
            manifest.server_version, server.version
        ));
    }
    Ok((server, warnings))
}

/// Looks at the target on the server now: what has to happen to it, and whether that needs the
/// typed name (`true`). Refuses when it must not happen.
async fn prepare(
    target: &Target,
    manifest: &Manifest,
    request: &RestoreRequest,
) -> Result<(Prepare, bool), UseCaseError> {
    let database = &request.database;
    let state = target
        .engine
        .is_empty(&target.access, database)
        .await
        .map_err(use_case)?;
    let data_only = manifest.content == BackupContent::DataOnly;
    match (request.mode, state) {
        (RestoreMode::NewDatabase, None) => Ok((Prepare::Create, false)),
        (RestoreMode::NewDatabase, Some(_)) => Err(UseCaseError::Blocked(format!(
            "`{database}` already exists. Choose another name, or restore into the existing \
             database."
        ))),
        (RestoreMode::Existing, None) => Err(UseCaseError::Blocked(format!(
            "There is no database `{database}`."
        ))),
        (RestoreMode::Existing, Some(empty)) => {
            // Loading data only needs the tables to be there; what matters is their rows.
            let (in_use, prepare) = if data_only {
                let rows = target
                    .engine
                    .has_rows(&target.access, database, &manifest.tables)
                    .await
                    .map_err(use_case)?;
                (rows, Prepare::Keep)
            } else if empty {
                (false, Prepare::Keep)
            } else {
                (true, Prepare::Recreate)
            };
            Ok((prepare, in_use))
        }
    }
}

/// A target that holds something needs its name typed, exactly.
fn confirmed(target: &Target, request: &RestoreRequest, in_use: bool) -> Result<(), UseCaseError> {
    let label = target.engine.database_label(&request.database);
    if in_use && request.confirmation.as_deref() != Some(label.as_str()) {
        return Err(UseCaseError::Blocked(format!(
            "`{label}` holds data. Type its name exactly to overwrite it."
        )));
    }
    Ok(())
}

fn overwrite_warning(label: &str, manifest: &Manifest, prepare: Prepare) -> String {
    if prepare == Prepare::Keep {
        return format!(
            "`{label}` already holds rows. The backup's rows are added to them; type the name \
             to go on."
        );
    }
    let mut warning = format!(
        "`{label}` is not empty. Everything in it is deleted and other sessions on it are \
         disconnected; type its name to go on."
    );
    if !manifest.tables.is_empty() {
        warning.push_str(&format!(
            " The backup holds only {} chosen table(s): everything else in `{label}` is lost.",
            manifest.tables.len()
        ));
    }
    warning
}
