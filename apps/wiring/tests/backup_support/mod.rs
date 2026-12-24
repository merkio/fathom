//! The application as a shell wires it (use cases, the real engines and storage), for the
//! backup contract; and the client tools run from the servers' own images.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex, PoisonError};

use application::backup::manifest_path;
use application::error::UseCaseError;
use application::error_text::describe;
use application::ports::{
    ConnectionRepository, DatabaseDriver, DbSession, FileStorage, SecretStore, SystemClock,
    ToolCommand, Tools,
};
use application::registry::{DriverRegistry, LlmRegistry};
use application::usecases::{
    BackupRequest, CancelSignal, ExecuteOptions, NoHooks, Ports, RestoreMode, RestorePhase,
    RestoreRequest, UseCases,
};
use async_trait::async_trait;
use domain::{
    BackupContent, ConnectionId, ConnectionProfile, Manifest, QueryRequest, SecretRef, TableName,
};
use export_local::FolderStorage;
use secrecy::SecretString;
use storage_sqlite::SqliteStore;
use test_support::backup_contract::BackupHarness;
use test_support::{
    InMemoryConnections, InMemoryHistory, InMemorySavedQueries, InMemorySecrets, InMemorySettings,
};

// ---- tools from container images -------------------------------------------------------------

/// The container command line: what `FATHOM_TEST_CONTAINER_CLI` says, else Podman when it is
/// what testcontainers talks to, else Docker.
pub fn container_cli() -> String {
    std::env::var("FATHOM_TEST_CONTAINER_CLI").unwrap_or_else(|_| {
        let podman = std::env::var("DOCKER_HOST").is_ok_and(|h| h.contains("podman"));
        if podman { "podman" } else { "docker" }.to_owned()
    })
}

/// Marks the containers one test binary starts, to see that none is left.
pub fn label() -> String {
    format!("fathom-backup-test={}", std::process::id())
}

/// `program` from `image`, as `[backup.tools]` would say it.
pub fn in_container(
    image: &str,
    password_env: &str,
    mounts: &[&str],
    program: &str,
) -> ToolCommand {
    let label = format!("--label={}", label());
    let mut args = vec![
        "run",
        "--rm",
        "-i",
        "--init",
        "--network=host",
        &label,
        "-e",
        password_env,
    ];
    for mount in mounts {
        args.extend(["-v", mount]);
    }
    args.extend([image, program]);
    ToolCommand {
        program: container_cli(),
        args: args.into_iter().map(str::to_owned).collect(),
    }
}

/// Waits for the containers of the tools to be gone.
pub async fn no_containers_left() {
    let filter = format!("label={}", label());
    for attempt in 0.. {
        let out = std::process::Command::new(container_cli())
            .args(["ps", "-a", "-q", "--filter", &filter])
            .output()
            .expect("list containers");
        let left = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if left.is_empty() {
            return;
        }
        assert!(attempt < 100, "containers left behind: {left}");
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
}

pub fn tools(entries: &[(&str, ToolCommand)]) -> Tools {
    Tools(
        entries
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone()))
            .collect(),
    )
}

// ---- the application -------------------------------------------------------------------------

/// How databases are made and removed on each engine.
#[derive(Clone)]
pub enum Admin {
    /// Connect to `database`, run these with `{name}` replaced by the quoted name.
    Server {
        database: &'static str,
        quote: char,
        drop: &'static str,
        create: &'static str,
    },
    /// A database is a file.
    File,
}

pub struct Harness {
    pub uc: UseCases,
    pub storage: Arc<dyn FileStorage>,
    pub driver: Arc<dyn DatabaseDriver>,
    pub connections: Arc<InMemoryConnections>,
    pub secrets: Arc<InMemorySecrets>,
    pub id: ConnectionId,
    profile: Mutex<ConnectionProfile>,
    password: Option<String>,
    admin: Admin,
    _folder: Option<tempfile::TempDir>,
}

pub fn folder_storage() -> (Arc<dyn FileStorage>, tempfile::TempDir) {
    let folder = tempfile::tempdir().unwrap();
    let storage = Arc::new(FolderStorage::new(
        "local",
        folder.path().to_path_buf(),
        false,
    ));
    (storage, folder)
}

pub fn use_cases(
    driver: Arc<dyn DatabaseDriver>,
    tools: &Tools,
    connections: Arc<InMemoryConnections>,
    secrets: Arc<InMemorySecrets>,
) -> UseCases {
    let mut drivers = DriverRegistry::new();
    drivers.register(driver);
    UseCases::new(
        Ports {
            connections,
            history: Arc::new(InMemoryHistory::default()),
            secrets,
            clock: Arc::new(SystemClock),
            drivers: Arc::new(drivers),
            providers: Arc::new(LlmRegistry::new()),
            settings: Arc::new(InMemorySettings::default()),
            saved_queries: Arc::new(InMemorySavedQueries::default()),
        },
        ExecuteOptions::default(),
    )
    .with_backups(
        wiring::backup_engines(tools),
        Arc::new(SqliteStore::open_in_memory().unwrap()),
    )
}

impl Harness {
    pub async fn new(
        driver: Arc<dyn DatabaseDriver>,
        mut profile: ConnectionProfile,
        password: Option<&str>,
        admin: Admin,
        tools: &Tools,
        storage: Option<Arc<dyn FileStorage>>,
    ) -> Self {
        let connections = Arc::new(InMemoryConnections::default());
        let secrets = Arc::new(InMemorySecrets::default());
        if let Some(password) = password {
            let key = SecretRef::for_connection(profile.id);
            secrets
                .set(&key, SecretString::from(password))
                .await
                .unwrap();
            profile.secret_ref = Some(key);
        }
        connections.save(profile.clone()).await.unwrap();
        let (storage, folder) = match storage {
            Some(storage) => (storage, None),
            None => {
                let (storage, folder) = folder_storage();
                (storage, Some(folder))
            }
        };
        Self {
            uc: use_cases(driver.clone(), tools, connections.clone(), secrets.clone()),
            storage,
            driver,
            connections,
            secrets,
            id: profile.id,
            profile: Mutex::new(profile),
            password: password.map(str::to_owned),
            admin,
            _folder: folder,
        }
    }

    fn profile(&self) -> ConnectionProfile {
        self.profile
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub async fn connect(&self, database: &str) -> Box<dyn DbSession> {
        let mut profile = self.profile();
        profile.database = Some(database.to_owned());
        self.driver
            .connect(&profile, self.password.as_deref().map(SecretString::from))
            .await
            .unwrap_or_else(|e| panic!("connect to {database}: {e}"))
    }

    pub async fn run_backup(
        &self,
        database: &str,
        content: BackupContent,
        tables: &[TableName],
        cancel: &CancelSignal,
        progress: &mut (dyn FnMut(u64) + Send),
    ) -> Result<String, UseCaseError> {
        let request = BackupRequest {
            connection: self.id,
            database: database.to_owned(),
            destination: "Backups".into(),
            folder: "nightly".into(),
            content,
            tables: tables.to_vec(),
            format: String::new(),
        };
        self.uc
            .backups
            .backup(self.storage.as_ref(), &request, cancel, progress)
            .await
            .map(|done| done.path)
    }

    pub fn request(
        &self,
        backup: &str,
        database: &str,
        new: bool,
        confirmation: Option<&str>,
    ) -> RestoreRequest {
        RestoreRequest {
            destination: "Backups".into(),
            path: backup.to_owned(),
            connection: self.id,
            database: database.to_owned(),
            mode: if new {
                RestoreMode::NewDatabase
            } else {
                RestoreMode::Existing
            },
            confirmation: confirmation.map(str::to_owned),
            owners: false,
        }
    }

    pub async fn read(&self, path: &str) -> Vec<u8> {
        let mut reader = self.storage.open(path).await.unwrap();
        let mut out = Vec::new();
        while let Some(chunk) = reader.next_chunk().await.unwrap() {
            out.extend(chunk);
        }
        out
    }
}

#[async_trait]
impl BackupHarness for Harness {
    async fn session(&self, database: &str) -> Box<dyn DbSession> {
        self.connect(database).await
    }

    async fn fresh_database(&self, database: &str) {
        match &self.admin {
            Admin::Server {
                database: admin,
                quote,
                drop,
                create,
            } => {
                let session = self.connect(admin).await;
                let escaped = database.replace(*quote, &format!("{quote}{quote}"));
                let name = format!("{quote}{escaped}{quote}");
                for statement in [drop, create] {
                    session
                        .execute(QueryRequest::sql(statement.replace("{name}", &name)))
                        .await
                        .unwrap_or_else(|e| panic!("{statement} {name}: {e}"));
                }
                session.close().await;
            }
            Admin::File => {
                let _ = std::fs::remove_file(database);
                std::fs::write(database, b"").unwrap();
            }
        }
    }

    async fn database_exists(&self, database: &str) -> bool {
        match &self.admin {
            Admin::Server {
                database: admin, ..
            } => {
                let session = self.connect(admin).await;
                let list = session.list_databases().await.unwrap();
                session.close().await;
                list.databases.iter().any(|d| d.name == database)
            }
            Admin::File => std::path::Path::new(database).exists(),
        }
    }

    async fn backup(
        &self,
        database: &str,
        content: BackupContent,
        tables: &[TableName],
    ) -> Result<String, String> {
        self.run_backup(
            database,
            content,
            tables,
            &CancelSignal::default(),
            &mut |_| {},
        )
        .await
        .map_err(|e| describe(&e).to_text())
    }

    async fn cancelled_backup(&self, database: &str) -> String {
        let cancel = CancelSignal::default();
        let signal = cancel.clone();
        let result = self
            .run_backup(
                database,
                BackupContent::Full,
                &[],
                &cancel,
                &mut move |_| signal.cancel(),
            )
            .await;
        describe(&result.expect_err("a cancelled backup succeeded")).to_text()
    }

    async fn restore(
        &self,
        backup: &str,
        database: &str,
        new: bool,
        confirmation: Option<&str>,
    ) -> Result<(), String> {
        let request = self.request(backup, database, new, confirmation);
        self.uc
            .backups
            .restore(
                self.storage.as_ref(),
                &request,
                &NoHooks,
                &CancelSignal::default(),
                &mut |_, _, _| {},
            )
            .await
            .map(|_| ())
            .map_err(|e| e.message)
    }

    async fn cancelled_restore(&self, backup: &str, database: &str) -> String {
        let cancel = CancelSignal::default();
        let signal = cancel.clone();
        let request = self.request(backup, database, true, None);
        let result = self
            .uc
            .backups
            .restore(
                self.storage.as_ref(),
                &request,
                &NoHooks,
                &cancel,
                &mut move |phase, _, _| {
                    if phase == RestorePhase::Restoring {
                        signal.cancel();
                    }
                },
            )
            .await;
        let failed = result.expect_err("a cancelled restore succeeded");
        assert!(failed.cancelled, "{}", failed.message);
        failed.message
    }

    async fn manifest(&self, backup: &str) -> Manifest {
        serde_json::from_slice(&self.read(&manifest_path(backup)).await).unwrap()
    }

    async fn manifest_text(&self, backup: &str) -> String {
        String::from_utf8(self.read(&manifest_path(backup)).await).unwrap()
    }

    async fn corrupt(&self, backup: &str) {
        let manifest = self.manifest(backup).await;
        let path = format!("{backup}/{}", manifest.data_file);
        let mut data = self.read(&path).await;
        let middle = data.len() / 2;
        data[middle] ^= 0x55;
        self.storage.delete(&path).await.unwrap();
        application::ports::storage::write_file(self.storage.as_ref(), &path, &data)
            .await
            .unwrap();
    }

    async fn remove_manifest(&self, backup: &str) {
        self.storage.delete(&manifest_path(backup)).await.unwrap();
    }

    async fn files(&self) -> Vec<String> {
        let listing = self.storage.list("", 10_000).await.unwrap();
        listing.files.into_iter().map(|f| f.path).collect()
    }

    async fn listed(&self) -> Vec<String> {
        let list = self
            .uc
            .backups
            .list(self.storage.as_ref(), "")
            .await
            .unwrap();
        list.entries
            .into_iter()
            .filter(|e| e.manifest.is_ok())
            .map(|e| e.path)
            .collect()
    }

    fn set_read_only(&self, read_only: bool) {
        let mut profile = self.profile.lock().unwrap_or_else(PoisonError::into_inner);
        profile.set_read_only(read_only);
        futures::executor::block_on(self.connections.save(profile.clone())).unwrap();
    }

    async fn set_password(&self, password: Option<&str>) {
        let password = password.or(self.password.as_deref()).unwrap_or_default();
        self.secrets
            .set(
                &SecretRef::for_connection(self.id),
                SecretString::from(password),
            )
            .await
            .unwrap();
    }

    fn label(&self, database: &str) -> String {
        match &self.admin {
            Admin::File => std::path::Path::new(database)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            Admin::Server { .. } => database.to_owned(),
        }
    }
}

// ---- a backup someone else made ---------------------------------------------------------------

/// Stores `data` as a complete, correct-looking backup, as someone else could.
pub async fn plant(
    harness: &Harness,
    folder: &str,
    engine: &str,
    format: &str,
    data_file: &str,
    data: &[u8],
) -> String {
    use application::ports::ByteSink;
    let gzip = data_file.ends_with(".gz");
    let cancel = CancelSignal::default();
    let mut progress = |_| {};
    let writer = harness
        .storage
        .create(&format!("{folder}/{data_file}"))
        .await
        .unwrap();
    let mut sink = application::backup::StorageSink::new(writer, gzip, &cancel, &mut progress);
    sink.write(data).await.unwrap();
    let (_, stored) = sink.finish().await.unwrap();
    let manifest = Manifest {
        format_version: 1,
        engine: engine.into(),
        server_version: "1".into(),
        tool_version: None,
        fathom_version: "0".into(),
        database: "theirs".into(),
        content: BackupContent::Full,
        tables: Vec::new(),
        created_at: "2026-01-01T00:00:00Z".into(),
        dump_format: format.into(),
        data_file: data_file.into(),
        size: stored.size,
        sha256: stored.sha256,
        properties: Default::default(),
        warnings: Vec::new(),
    };
    application::ports::storage::write_file(
        harness.storage.as_ref(),
        &manifest_path(folder),
        &serde_json::to_vec(&manifest).unwrap(),
    )
    .await
    .unwrap();
    folder.to_owned()
}

/// A folder of this machine that the tools' containers see as `/canary`: whatever a dump
/// manages to run leaves a file there.
pub struct Canary(tempfile::TempDir);

impl Canary {
    pub fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    pub fn mount(&self) -> String {
        format!("{}:/canary:z", self.0.path().display())
    }

    pub fn files(&self) -> Vec<String> {
        std::fs::read_dir(self.0.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }
}

/// Runs a tool directly, without any of Fathom's protections, to show that what a test feeds
/// Fathom would otherwise run a program.
pub fn unprotected(tool: &ToolCommand, args: &[&str], env: (&str, &str), script: &str) {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new(&tool.program)
        .args(&tool.args)
        .args(args)
        .env(env.0, env.1)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    child.wait().unwrap();
}
