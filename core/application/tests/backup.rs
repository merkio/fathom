//! The rules of backing up and restoring, with a fake engine and a storage in memory: what is
//! refused, in which order things happen, and what is left after a failure.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use application::error::UseCaseError;
use application::ports::registry::BackupRegistry;
use application::ports::{
    BackupEngine, BackupError, BackupHistoryRepository, BackupRecord, BackupSummary, ByteSink,
    ByteSource, Cancellation, ConnectionRepository, FileReader, FileStorage, FileStorageError,
    FileWriter, Listing, RestoreSpec, ServerAccess, ServerInfo, StorageError, StoredFile,
    SystemClock,
};
use application::usecases::{
    BackupRequest, Backups, CancelSignal, NoHooks, RestoreFailed, RestoreHooks, RestoreMode,
    RestoreRequest,
};
use async_trait::async_trait;
use domain::{
    BackupCapabilities, BackupContent, ConnectionId, ConnectionProfile, DriverKind, DumpFormat,
    Manifest, TableName,
};
use futures::executor::block_on;
use test_support::{InMemoryConnections, InMemorySecrets};

// ---- storage ---------------------------------------------------------------------------------

#[derive(Clone, Default)]
struct Memory {
    files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    /// Files whose path ends so cannot be written.
    refuse: Option<&'static str>,
    log: Arc<Mutex<Vec<String>>>,
}

struct Writer(Memory, String, Vec<u8>);

#[async_trait]
impl FileWriter for Writer {
    async fn write(&mut self, data: &[u8]) -> Result<(), FileStorageError> {
        self.2.extend_from_slice(data);
        Ok(())
    }
    async fn finish(self: Box<Self>) -> Result<String, FileStorageError> {
        if self.0.refuse.is_some_and(|end| self.1.ends_with(end)) {
            return Err(FileStorageError::Other("no space left".into()));
        }
        self.0.files.lock().unwrap().insert(self.1.clone(), self.2);
        Ok(self.1)
    }
    async fn abort(self: Box<Self>) -> Result<(), FileStorageError> {
        Ok(())
    }
}

struct Reader(Option<Vec<u8>>);

#[async_trait]
impl FileReader for Reader {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, FileStorageError> {
        Ok(self.0.take())
    }
}

#[async_trait]
impl FileStorage for Memory {
    fn kind(&self) -> &'static str {
        "memory"
    }
    fn describe(&self) -> String {
        "memory".into()
    }
    async fn test(&self) -> Result<(), FileStorageError> {
        Ok(())
    }
    async fn create(&self, path: &str) -> Result<Box<dyn FileWriter>, FileStorageError> {
        if self.files.lock().unwrap().contains_key(path) {
            return Err(FileStorageError::AlreadyExists(path.into()));
        }
        Ok(Box::new(Writer(self.clone(), path.into(), Vec::new())))
    }
    async fn open(&self, path: &str) -> Result<Box<dyn FileReader>, FileStorageError> {
        let data = self.files.lock().unwrap().get(path).cloned();
        let data = data.ok_or_else(|| FileStorageError::NotFound(path.into()))?;
        Ok(Box::new(Reader(Some(data))))
    }
    async fn list(&self, _: &str, _: usize) -> Result<Listing, FileStorageError> {
        let files = self.files.lock().unwrap();
        Ok(Listing {
            files: files
                .iter()
                .map(|(path, data)| StoredFile {
                    path: path.clone(),
                    size: data.len() as u64,
                    modified: None,
                })
                .collect(),
            truncated: false,
        })
    }
    async fn delete(&self, path: &str) -> Result<(), FileStorageError> {
        self.log.lock().unwrap().push(format!("delete {path}"));
        self.files
            .lock()
            .unwrap()
            .remove(path)
            .map(|_| ())
            .ok_or_else(|| FileStorageError::NotFound(path.into()))
    }
}

// ---- engine ----------------------------------------------------------------------------------

/// A server whose databases are byte strings.
#[derive(Default)]
struct Server {
    /// What each request for the tables said about using the user's own files.
    isolated: Mutex<Vec<bool>>,
    databases: Mutex<BTreeMap<String, Vec<u8>>>,
    /// Everything that changed the server, in order.
    changes: Mutex<Vec<String>>,
    fail_restore: Mutex<bool>,
    fail_backup: Mutex<bool>,
    /// After this many looks at whether a database is empty, someone else writes into it.
    fill_after_looks: Mutex<Option<(u32, String)>>,
}

struct Fake(Arc<Server>);

#[async_trait]
impl BackupEngine for Fake {
    fn kind(&self) -> DriverKind {
        DriverKind::new("fake")
    }
    fn capabilities(&self) -> BackupCapabilities {
        BackupCapabilities {
            contents: BackupContent::ALL.into(),
            choose_tables: true,
            formats: vec![DumpFormat::new("fake", "Fake", "dump", true)],
            restore_owners: false,
            notes: Vec::new(),
        }
    }
    fn is_system_database(&self, database: &str) -> bool {
        database == "system"
    }
    async fn check_restore(&self, _: &ServerAccess, _: &str) -> Result<ServerInfo, BackupError> {
        Ok(ServerInfo {
            engine: "fake".into(),
            version: "2".into(),
        })
    }
    async fn tables(&self, access: &ServerAccess, _: &str) -> Result<Vec<TableName>, BackupError> {
        self.0.isolated.lock().unwrap().push(access.isolated);
        Ok(vec![TableName::new("s", "t")])
    }
    async fn is_empty(
        &self,
        _: &ServerAccess,
        database: &str,
    ) -> Result<Option<bool>, BackupError> {
        let empty = self
            .0
            .databases
            .lock()
            .unwrap()
            .get(database)
            .map(Vec::is_empty);
        let mut fill = self.0.fill_after_looks.lock().unwrap();
        if let Some((looks, name)) = fill.as_mut() {
            *looks -= 1;
            if *looks == 0 {
                self.0
                    .databases
                    .lock()
                    .unwrap()
                    .insert(name.clone(), b"theirs".to_vec());
                *fill = None;
            }
        }
        Ok(empty)
    }
    async fn has_rows(
        &self,
        _: &ServerAccess,
        database: &str,
        _: &[TableName],
    ) -> Result<bool, BackupError> {
        Ok(self
            .0
            .databases
            .lock()
            .unwrap()
            .get(database)
            .is_some_and(|d| !d.is_empty()))
    }
    async fn create_database(
        &self,
        _: &ServerAccess,
        database: &str,
        _: &Manifest,
    ) -> Result<(), BackupError> {
        self.0
            .changes
            .lock()
            .unwrap()
            .push(format!("create {database}"));
        self.0
            .databases
            .lock()
            .unwrap()
            .insert(database.into(), Vec::new());
        Ok(())
    }
    async fn recreate_database(
        &self,
        _: &ServerAccess,
        database: &str,
        _: &Manifest,
    ) -> Result<(), BackupError> {
        self.0
            .changes
            .lock()
            .unwrap()
            .push(format!("recreate {database}"));
        self.0
            .databases
            .lock()
            .unwrap()
            .insert(database.into(), Vec::new());
        Ok(())
    }
    async fn backup(
        &self,
        _: &ServerAccess,
        database: &str,
        _: BackupContent,
        _: &[TableName],
        _: &str,
        out: &mut dyn ByteSink,
        _: &dyn Cancellation,
    ) -> Result<BackupSummary, BackupError> {
        let data = self.0.databases.lock().unwrap()[database].clone();
        out.write(&data).await?;
        if *self.0.fail_backup.lock().unwrap() {
            return Err(BackupError::Unsupported("broke".into()));
        }
        Ok(BackupSummary {
            server: ServerInfo {
                engine: "fake".into(),
                version: "2".into(),
            },
            tool_version: Some("faketool 2".into()),
            properties: BTreeMap::new(),
            warnings: Vec::new(),
        })
    }
    async fn restore(
        &self,
        _: &ServerAccess,
        database: &str,
        _: RestoreSpec<'_>,
        input: &mut dyn ByteSource,
        _: &dyn Cancellation,
    ) -> Result<(), BackupError> {
        self.0
            .changes
            .lock()
            .unwrap()
            .push(format!("restore {database}"));
        if *self.0.fail_restore.lock().unwrap() {
            return Err(BackupError::Unsupported("broke".into()));
        }
        let mut data = Vec::new();
        while let Some(chunk) = input.next_chunk().await? {
            data.extend(chunk);
        }
        self.0
            .databases
            .lock()
            .unwrap()
            .insert(database.into(), data);
        Ok(())
    }
}

#[derive(Default)]
struct History(Mutex<Vec<BackupRecord>>);

#[async_trait]
impl BackupHistoryRepository for History {
    async fn record(&self, record: BackupRecord) -> Result<(), StorageError> {
        self.0.lock().unwrap().push(record);
        Ok(())
    }
    async fn backups(&self, _: usize) -> Result<Vec<BackupRecord>, StorageError> {
        Ok(self.0.lock().unwrap().clone())
    }
    async fn forget(&self, _: &str, path: &str) -> Result<(), StorageError> {
        self.0.lock().unwrap().retain(|r| r.path != path);
        Ok(())
    }
}

// ---- the system ------------------------------------------------------------------------------

struct World {
    backups: Backups,
    server: Arc<Server>,
    storage: Memory,
    history: Arc<History>,
    connection: ConnectionId,
    read_only: ConnectionId,
}

fn world() -> World {
    let server = Arc::new(Server::default());
    server
        .databases
        .lock()
        .unwrap()
        .insert("shop".into(), b"rows and rows of the shop".to_vec());
    let mut engines = BackupRegistry::new();
    engines.register(Arc::new(Fake(server.clone())));
    let connections = Arc::new(InMemoryConnections::default());
    let profile = ConnectionProfile::new("prod/eu", DriverKind::new("fake"), "secret.host");
    let mut read_only = ConnectionProfile::new("ro", DriverKind::new("fake"), "secret.host");
    read_only.set_read_only(true);
    block_on(connections.save(profile.clone())).unwrap();
    block_on(connections.save(read_only.clone())).unwrap();
    let history = Arc::new(History::default());
    World {
        backups: Backups::new(
            Arc::new(engines),
            connections,
            Arc::new(InMemorySecrets::default()),
            history.clone(),
            Arc::new(SystemClock),
        ),
        server,
        storage: Memory::default(),
        history,
        connection: profile.id,
        read_only: read_only.id,
    }
}

impl World {
    fn backup_of(
        &self,
        connection: ConnectionId,
        content: BackupContent,
    ) -> Result<String, UseCaseError> {
        let request = BackupRequest {
            connection,
            database: "shop".into(),
            destination: "Backups".into(),
            folder: "nightly/".into(),
            content,
            tables: Vec::new(),
            format: String::new(),
        };
        block_on(self.backups.backup(
            &self.storage,
            &request,
            &CancelSignal::default(),
            &mut |_| {},
        ))
        .map(|d| d.path)
    }

    fn backup(&self) -> String {
        self.backup_of(self.connection, BackupContent::Full)
            .expect("backup")
    }

    fn request(&self, backup: &str, database: &str, mode: RestoreMode) -> RestoreRequest {
        RestoreRequest {
            destination: "Backups".into(),
            path: backup.into(),
            connection: self.connection,
            database: database.into(),
            mode,
            confirmation: None,
            owners: false,
        }
    }

    fn restore(&self, request: &RestoreRequest) -> Result<(), RestoreFailed> {
        block_on(self.backups.restore(
            &self.storage,
            request,
            &NoHooks,
            &CancelSignal::default(),
            &mut |_, _, _| {},
        ))
        .map(|_| ())
    }

    fn changes(&self) -> Vec<String> {
        self.server.changes.lock().unwrap().clone()
    }

    fn database(&self, name: &str) -> Option<Vec<u8>> {
        self.server.databases.lock().unwrap().get(name).cloned()
    }

    fn manifest(&self, backup: &str) -> Manifest {
        let files = self.storage.files.lock().unwrap();
        serde_json::from_slice(&files[&format!("{backup}/manifest.json")]).unwrap()
    }

    fn put(&self, path: &str, data: Vec<u8>) {
        self.storage.files.lock().unwrap().insert(path.into(), data);
    }

    fn set(&self, database: &str, data: &[u8]) {
        self.server
            .databases
            .lock()
            .unwrap()
            .insert(database.into(), data.to_vec());
    }
}

fn refused(result: Result<(), RestoreFailed>, needle: &str) -> String {
    let message = result.expect_err("refused").message;
    assert!(message.contains(needle), "{needle}: {message}");
    message
}

#[test]
fn a_backup_lies_in_its_own_folder_with_a_manifest_that_names_no_host_or_user() {
    let w = world();
    let first = w.backup();
    let second = w.backup();
    assert_ne!(first, second, "two in the same second");
    assert!(first.starts_with("nightly/prod_eu/shop/20"), "{first}");
    let manifest = w.manifest(&first);
    // In the file the size stays a number, as every version of Fathom reads it.
    let file: serde_json::Value =
        serde_json::from_slice(&w.storage.files.lock().unwrap()[&format!("{first}/manifest.json")])
            .unwrap();
    assert_eq!(file["size"].as_u64(), Some(manifest.size));
    assert_eq!(manifest.database, "shop");
    assert_eq!(manifest.engine, "fake");
    assert_eq!(manifest.data_file, "dump.gz");
    let text = serde_json::to_string(&manifest).unwrap();
    assert!(
        !text.contains("secret.host") && !text.contains("prod"),
        "{text}"
    );
    let list = block_on(w.backups.list(&w.storage, "")).unwrap();
    assert_eq!(list.entries.len(), 2);
    assert_eq!(w.history.0.lock().unwrap().len(), 2);
}

#[test]
fn a_failed_backup_leaves_nothing_behind_and_is_in_the_history() {
    let w = world();
    *w.server.fail_backup.lock().unwrap() = true;
    assert!(w.backup_of(w.connection, BackupContent::Full).is_err());
    assert!(w.storage.files.lock().unwrap().is_empty());
    let history = w.history.0.lock().unwrap().clone();
    assert!(history[0].error.as_deref().unwrap().contains("broke"));
}

#[test]
fn a_backup_whose_manifest_cannot_be_written_removes_its_data() {
    let mut w = world();
    w.storage.refuse = Some("manifest.json");
    assert!(w.backup_of(w.connection, BackupContent::Full).is_err());
    assert!(w.storage.files.lock().unwrap().is_empty());
}

#[test]
fn read_only_connections_back_up_but_never_restore() {
    let w = world();
    let backup = w
        .backup_of(w.read_only, BackupContent::Full)
        .expect("backup");
    let mut request = w.request(&backup, "copy", RestoreMode::NewDatabase);
    request.connection = w.read_only;
    refused(w.restore(&request), "Read-only");
    assert!(w.changes().is_empty());
}

#[test]
fn a_new_database_is_created_and_must_be_new() {
    let w = world();
    let backup = w.backup();
    w.restore(&w.request(&backup, "copy", RestoreMode::NewDatabase))
        .expect("restore");
    assert_eq!(w.database("copy"), w.database("shop"));
    assert_eq!(w.changes(), ["create copy", "restore copy"]);
    refused(
        w.restore(&w.request(&backup, "copy", RestoreMode::NewDatabase)),
        "already exists",
    );
    refused(
        w.restore(&w.request(&backup, "nowhere", RestoreMode::Existing)),
        "no database",
    );
    refused(
        w.restore(&w.request(&backup, "system", RestoreMode::Existing)),
        "belongs to the server",
    );
}

#[test]
fn overwriting_needs_the_name_typed_exactly() {
    let w = world();
    let backup = w.backup();
    w.set("copy", b"precious");
    let mut request = w.request(&backup, "copy", RestoreMode::Existing);
    for typed in [None, Some("Copy"), Some("copy "), Some("shop")] {
        request.confirmation = typed.map(str::to_owned);
        refused(w.restore(&request), "Type its name");
    }
    assert_eq!(w.database("copy"), Some(b"precious".to_vec()));
    assert!(w.changes().is_empty());
    request.confirmation = Some("copy".into());
    w.restore(&request).expect("confirmed");
    assert_eq!(w.changes(), ["recreate copy", "restore copy"]);
}

#[test]
fn an_empty_database_needs_no_confirmation_and_is_not_dropped() {
    let w = world();
    let backup = w.backup();
    w.set("copy", b"");
    w.restore(&w.request(&backup, "copy", RestoreMode::Existing))
        .expect("restore");
    assert_eq!(w.changes(), ["restore copy"]);
}

#[test]
fn emptiness_is_looked_at_again_right_before_the_restore() {
    let w = world();
    let backup = w.backup();
    w.set("copy", b"");
    // Someone writes into it after the first look, while the file is being checked.
    *w.server.fill_after_looks.lock().unwrap() = Some((1, "copy".into()));
    refused(
        w.restore(&w.request(&backup, "copy", RestoreMode::Existing)),
        "Type its name",
    );
    assert_eq!(w.database("copy"), Some(b"theirs".to_vec()));
    assert!(w.changes().is_empty());
}

#[test]
fn a_damaged_file_is_found_before_anything_is_dropped_or_created() {
    let w = world();
    let backup = w.backup();
    let path = format!("{backup}/dump.gz");
    let mut data = w.storage.files.lock().unwrap()[&path].clone();
    let last = data.len() - 1;
    data[last] ^= 1;
    w.put(&path, data);
    w.set("copy", b"precious");
    let mut request = w.request(&backup, "copy", RestoreMode::Existing);
    request.confirmation = Some("copy".into());
    refused(w.restore(&request), "damaged");
    refused(
        w.restore(&w.request(&backup, "fresh", RestoreMode::NewDatabase)),
        "damaged",
    );
    assert!(w.changes().is_empty());
    assert_eq!(w.database("copy"), Some(b"precious".to_vec()));
}

#[test]
fn an_unfinished_backup_or_a_newer_manifest_is_refused_with_why() {
    let w = world();
    let backup = w.backup();
    let manifest = format!("{backup}/manifest.json");
    w.put(&manifest, br#"{"format_version": 7}"#.to_vec());
    let list = block_on(w.backups.list(&w.storage, "")).unwrap();
    assert!(
        matches!(&list.entries[0].manifest, Err(e) if e.contains("newer Fathom")),
        "{list:?}"
    );
    refused(
        w.restore(&w.request(&backup, "copy", RestoreMode::NewDatabase)),
        "newer Fathom",
    );
    w.storage.files.lock().unwrap().remove(&manifest);
    assert!(
        block_on(w.backups.list(&w.storage, ""))
            .unwrap()
            .entries
            .is_empty()
    );
    refused(
        w.restore(&w.request(&backup, "copy", RestoreMode::NewDatabase)),
        "no manifest",
    );
    assert!(w.changes().is_empty());
}

#[test]
fn a_manifest_cannot_point_outside_its_folder() {
    let w = world();
    let backup = w.backup();
    let mut manifest = w.manifest(&backup);
    manifest.data_file = "../other/dump.gz".into();
    w.put(
        &format!("{backup}/manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    );
    refused(
        w.restore(&w.request(&backup, "copy", RestoreMode::NewDatabase)),
        "not beside it",
    );
    assert!(block_on(w.backups.delete(&w.storage, "Backups", &backup)).is_err());
    assert!(w.storage.log.lock().unwrap().is_empty());
}

#[test]
fn a_backup_of_another_kind_of_database_is_refused() {
    let w = world();
    let backup = w.backup();
    let mut manifest = w.manifest(&backup);
    manifest.engine = "other".into();
    w.put(
        &format!("{backup}/manifest.json"),
        serde_json::to_vec(&manifest).unwrap(),
    );
    refused(
        w.restore(&w.request(&backup, "copy", RestoreMode::NewDatabase)),
        "cannot be restored into",
    );
    assert!(w.changes().is_empty());
}

#[test]
fn data_only_goes_into_existing_tables() {
    let w = world();
    let backup = w.backup_of(w.connection, BackupContent::DataOnly).unwrap();
    refused(
        w.restore(&w.request(&backup, "copy", RestoreMode::NewDatabase)),
        "data-only",
    );
    w.set("copy", b"rows");
    let mut request = w.request(&backup, "copy", RestoreMode::Existing);
    refused(w.restore(&request), "Type its name");
    request.confirmation = Some("copy".into());
    w.restore(&request).expect("restore");
    assert_eq!(w.changes(), ["restore copy"], "nothing is dropped");
}

#[test]
fn a_failed_restore_says_what_it_left_behind() {
    let w = world();
    let backup = w.backup();
    *w.server.fail_restore.lock().unwrap() = true;
    refused(
        w.restore(&w.request(&backup, "copy", RestoreMode::NewDatabase)),
        "The new database `copy` was created by this restore and is left behind",
    );
    let mut request = w.request(&backup, "copy", RestoreMode::Existing);
    w.set("copy", b"x");
    request.confirmation = Some("copy".into());
    refused(w.restore(&request), "had already been emptied");
}

#[test]
fn hooks_run_only_when_the_database_is_about_to_change() {
    struct Count(Mutex<u32>);
    #[async_trait]
    impl RestoreHooks for Count {
        async fn before_change(&self, _: ConnectionId, _: &str) {
            *self.0.lock().unwrap() += 1;
        }
    }
    let w = world();
    let backup = w.backup();
    let hooks = Count(Mutex::new(0));
    let run = |request: &RestoreRequest| {
        block_on(w.backups.restore(
            &w.storage,
            request,
            &hooks,
            &CancelSignal::default(),
            &mut |_, _, _| {},
        ))
    };
    w.set("copy", b"x");
    assert!(run(&w.request(&backup, "copy", RestoreMode::Existing)).is_err());
    assert_eq!(*hooks.0.lock().unwrap(), 0);
    run(&w.request(&backup, "new", RestoreMode::NewDatabase)).expect("restore");
    assert_eq!(*hooks.0.lock().unwrap(), 1);
}

#[test]
fn something_written_while_sessions_are_closed_still_stops_the_restore() {
    struct Write(Arc<Server>);
    #[async_trait]
    impl RestoreHooks for Write {
        async fn before_change(&self, _: ConnectionId, database: &str) {
            let mut databases = self.0.databases.lock().unwrap();
            databases.insert(database.into(), b"late".to_vec());
        }
    }
    let w = world();
    let backup = w.backup();
    w.set("copy", b"");
    let result = block_on(w.backups.restore(
        &w.storage,
        &w.request(&backup, "copy", RestoreMode::Existing),
        &Write(w.server.clone()),
        &CancelSignal::default(),
        &mut |_, _, _| {},
    ));
    assert!(result.unwrap_err().message.contains("Type its name"));
    assert!(w.changes().is_empty());
    assert_eq!(w.database("copy"), Some(b"late".to_vec()));
}

#[test]
fn the_check_says_what_will_be_needed_without_changing_anything() {
    let w = world();
    let backup = w.backup();
    w.set("copy", b"precious");
    let check = |database: &str, mode| {
        block_on(
            w.backups
                .check_restore(&w.storage, &w.request(&backup, database, mode)),
        )
        .expect("check")
    };
    let existing = check("copy", RestoreMode::Existing);
    assert_eq!(existing.confirm.as_deref(), Some("copy"));
    assert_eq!(existing.refusal, None);
    assert!(existing.warnings.iter().any(|w| w.contains("runs the SQL")));
    let new = check("fresh", RestoreMode::NewDatabase);
    assert_eq!((new.confirm, new.refusal), (None, None));
    let taken = check("copy", RestoreMode::NewDatabase);
    assert!(taken.refusal.expect("refused").contains("already exists"));
    assert!(w.changes().is_empty());
}

#[test]
fn deleting_removes_the_manifest_first_and_forgets_the_history_entry() {
    let w = world();
    let backup = w.backup();
    let other = w.backup();
    block_on(w.backups.delete(&w.storage, "Backups", &backup)).expect("delete");
    assert_eq!(
        *w.storage.log.lock().unwrap(),
        [
            format!("delete {backup}/manifest.json"),
            format!("delete {backup}/dump.gz")
        ]
    );
    assert_eq!(w.storage.files.lock().unwrap().len(), 2);
    let history = w.history.0.lock().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].path, other);
}

#[test]
fn on_a_server_the_engines_are_told_to_use_nothing_of_the_users_own() {
    use application::policy::Policy;
    use application::usecases::{ExecuteOptions, HostRules, Ports, UseCases};
    use test_support::{InMemoryHistory, InMemorySavedQueries, InMemorySettings};

    for (policy, isolated) in [(Policy::Hosted, true), (Policy::Desktop, false)] {
        let server = Arc::new(Server::default());
        let mut engines = BackupRegistry::new();
        engines.register(Arc::new(Fake(server.clone())));
        let connections = Arc::new(InMemoryConnections::default());
        let profile = ConnectionProfile::new("p", DriverKind::new("fake"), "db.local");
        let id = profile.id;
        block_on(connections.save(profile)).unwrap();
        let use_cases = UseCases::hosted_on(
            HostRules {
                policy,
                ..HostRules::default()
            },
            Ports {
                connections,
                history: Arc::new(InMemoryHistory::default()),
                secrets: Arc::new(InMemorySecrets::default()),
                clock: Arc::new(SystemClock),
                drivers: Arc::default(),
                providers: Arc::default(),
                settings: Arc::new(InMemorySettings::default()),
                saved_queries: Arc::new(InMemorySavedQueries::default()),
            },
            ExecuteOptions::default(),
        )
        .with_backups(engines, Arc::new(History::default()));
        block_on(use_cases.backups.options(id, "shop")).unwrap();
        assert_eq!(*server.isolated.lock().unwrap(), [isolated], "{policy:?}");
    }
}
