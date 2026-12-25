//! Composition root, shared by every shell (desktop, server): the only place that knows concrete
//! adapter types. Each shell calls [`build`] and then starts its own front end or transport.

pub mod config;
pub mod logging;

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use application::declared::DeclaredConnections;
use application::policy::Policy;
use application::ports::{FileStorageFactory, SecretStore, SystemClock, ToolRunner, Tools};
use application::registry::{BackupRegistry, DriverRegistry, LlmRegistry};
use application::usecases::{
    ExecuteOptions, ExportOptions, HostRules, Ports, StorageConnections, UseCases,
};
#[cfg(any(feature = "llm-anthropic", feature = "llm-openai"))]
use domain::SecretRef;
use secrets_memory::MemorySecretStore;
use storage_sqlite::SqliteStore;

#[cfg(feature = "keyring")]
const KEYRING_SERVICE: &str = "fathom";

pub fn data_dir() -> anyhow::Result<PathBuf> {
    let dir = match std::env::var_os("FATHOM_DATA_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => directories::ProjectDirs::from("", "", "fathom")
            .context("could not determine the application data directory")?
            .data_dir()
            .to_path_buf(),
    };
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

/// OS keychain when available. Headless machines have none, so passwords then live in memory
/// only (they are never written to disk) and must be re-entered after a restart.
fn secret_store() -> Arc<dyn SecretStore> {
    if std::env::var("FATHOM_SECRET_STORE").as_deref() == Ok("memory") {
        return Arc::new(MemorySecretStore::new());
    }
    keyring_or_memory()
}

#[cfg(not(feature = "keyring"))]
fn keyring_or_memory() -> Arc<dyn SecretStore> {
    Arc::new(MemorySecretStore::new())
}

#[cfg(feature = "keyring")]
fn keyring_or_memory() -> Arc<dyn SecretStore> {
    use secrecy::SecretString;
    use secrets_keyring::KeyringSecretStore;
    let keyring = KeyringSecretStore::new(KEYRING_SERVICE);
    let probe = domain::SecretRef::new("startup-probe");
    let usable = futures::executor::block_on(async {
        keyring.set(&probe, SecretString::from("probe")).await?;
        keyring.delete(&probe).await
    });
    match usable {
        Ok(()) => Arc::new(keyring),
        Err(e) => {
            eprintln!("OS keychain unavailable ({e}); passwords will be kept in memory only");
            Arc::new(MemorySecretStore::new())
        }
    }
}

/// LLM providers: one registration line each. Keys live in the secret store under the given
/// references; the settings screen saves them there. Ollama needs none and defaults to the local
/// machine, so nothing leaves it unless the user picks a cloud provider.
///
/// `FATHOM_OLLAMA_URL` and `FATHOM_OPENAI_BASE_URL` point the adapters at other servers (for
/// example a remote Ollama or an OpenAI-compatible endpoint).
#[allow(unused_mut, unused_variables)] // every adapter is a Cargo feature
fn llm_providers(secrets: Arc<dyn SecretStore>) -> anyhow::Result<LlmRegistry> {
    let mut registry = LlmRegistry::new();

    #[cfg(feature = "llm-ollama")]
    {
        let ollama = match std::env::var("FATHOM_OLLAMA_URL") {
            Ok(url) => llm_ollama::OllamaConfig::with_base_url(url),
            Err(_) => llm_ollama::OllamaConfig::default(),
        };
        registry.register(Arc::new(llm_ollama::OllamaProvider::new(ollama)?));
    }

    #[cfg(feature = "llm-anthropic")]
    {
        let anthropic_key = SecretRef::new("llm/anthropic");
        let anthropic = llm_anthropic::AnthropicConfig::new(anthropic_key.clone());
        registry.register_with_key(
            Arc::new(llm_anthropic::AnthropicProvider::new(
                anthropic,
                secrets.clone(),
            )?),
            anthropic_key,
        );
    }

    #[cfg(feature = "llm-openai")]
    {
        let openai_key = SecretRef::new("llm/openai");
        let mut openai = llm_openai::OpenAiConfig::new(openai_key.clone());
        if let Ok(url) = std::env::var("FATHOM_OPENAI_BASE_URL") {
            openai = openai.with_base_url(url);
        }
        registry.register_with_key(
            Arc::new(llm_openai::OpenAiProvider::new(openai, secrets)?),
            openai_key,
        );
    }

    Ok(registry)
}

/// Exports go to the user's Documents folder (or home), else the data directory.
fn export_dir(data_dir: &std::path::Path) -> PathBuf {
    directories::UserDirs::new()
        .and_then(|d| {
            d.document_dir()
                .map(PathBuf::from)
                .or_else(|| Some(d.home_dir().to_path_buf()))
        })
        .unwrap_or_else(|| data_dir.join("exports"))
}

/// Export adapters: one line each. Which of them may be used is decided by `enabled` in the
/// configuration file, not here.
fn export_factories() -> Vec<Box<dyn FileStorageFactory>> {
    vec![
        Box::new(export_local::FolderFactory::local()),
        Box::new(export_local::FolderFactory::smb()),
        Box::new(export_local::FolderFactory::nfs()),
        #[cfg(feature = "export-s3")]
        Box::new(export_s3::S3Factory),
    ]
}

/// Binary export encoders: one line each.
fn export_encoders() -> application::export::Encoders {
    let mut encoders = application::export::Encoders::new();
    encoders.register(Arc::new(export_parquet::ParquetEncoder));
    encoders
}

/// Backup engines: one line each, beside the driver of the same database. The tools they run
/// come from `[backup.tools]` or `PATH`.
#[allow(unused_mut, unused_variables)] // every adapter is a Cargo feature
pub fn backup_engines(tools: &Tools) -> BackupRegistry {
    let runner: Arc<dyn ToolRunner> = Arc::new(tool_process::ProcessRunner::new());
    let mut engines = BackupRegistry::new();
    #[cfg(feature = "db-postgres")]
    engines.register(Arc::new(db_postgres::PostgresBackup::new(
        runner.clone(),
        tools.clone(),
    )));
    #[cfg(feature = "db-mysql")]
    engines.register(Arc::new(db_mysql::MySqlBackup::new(
        runner.clone(),
        tools.clone(),
    )));
    #[cfg(feature = "db-sqlite")]
    engines.register(Arc::new(db_sqlite::SqliteBackup::new()));
    #[cfg(feature = "db-clickhouse")]
    engines.register(Arc::new(db_clickhouse::ClickHouseBackup::new()));
    engines
}

/// Reads `fathom.toml` (or the file named by `FATHOM_CONFIG`). A missing file is normal; a broken
/// one is reported and ignored, so the application always starts.
pub fn load_config(data: &std::path::Path) -> config::Config {
    let path = std::env::var_os("FATHOM_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| data.join("fathom.toml"));
    let Ok(text) = std::fs::read_to_string(&path) else {
        return config::Config {
            enabled: config::default_enabled(),
            ..config::Config::default()
        };
    };
    let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
    let env = |name: &str| std::env::var(name).ok();
    let read_file = |p: &str| std::fs::read_to_string(p).ok();
    match config::parse(&text, &env, &read_file, home.as_deref()) {
        Ok(config) => {
            tracing::info!(
                file = %path.display(),
                destinations = config.destinations.len(),
                problems = config.problems.len(),
                "configuration loaded"
            );
            config
        }
        Err(message) => {
            tracing::warn!(file = %path.display(), error = %message, "configuration ignored");
            let problem = format!("{}: {message}", path.display());
            config::Config {
                enabled: config::default_enabled(),
                connection_problems: vec![problem.clone()],
                problems: vec![problem],
                ..config::Config::default()
            }
        }
    }
}

/// The declared connections this machine may open; the others are explained.
fn declared_connections(
    policy: Policy,
    config: &mut config::Config,
    drivers: &DriverRegistry,
) -> DeclaredConnections {
    let mut problems = std::mem::take(&mut config.connection_problems);
    let mut connections = std::mem::take(&mut config.connections);
    connections.retain(|c| {
        let kind = &c.profile.driver_kind;
        let allowed = if drivers.get(kind).is_none() {
            Err(format!(
                "there is no `{}` driver (use {})",
                kind.as_str(),
                drivers
                    .kinds()
                    .iter()
                    .map(|k| k.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        } else {
            policy.driver(kind)
        };
        allowed
            .map_err(|why| problems.push(format!("`{}`: {why}", c.profile.name)))
            .is_ok()
    });
    DeclaredConnections::new(connections, problems)
}

/// Everything a shell needs to start.
pub struct Wired {
    pub use_cases: Arc<UseCases>,
    pub config: config::Config,
    pub data_dir: PathBuf,
}

/// Opens the data directory, logging, the stores and every registered adapter. `policy` says
/// whether this is the user's own machine or a server that front ends reach.
pub fn build(policy: Policy) -> anyhow::Result<Wired> {
    let data = data_dir()?;
    logging::init(&data);
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "starting");
    let store = Arc::new(SqliteStore::open(data.join("fathom.sqlite"))?);

    #[allow(unused_mut)] // every adapter is a Cargo feature
    let mut drivers = DriverRegistry::new();
    #[cfg(feature = "db-postgres")]
    drivers.register(Arc::new(db_postgres::PostgresDriver::new()));
    #[cfg(feature = "db-mysql")]
    drivers.register(Arc::new(db_mysql::MySqlDriver::new()));
    #[cfg(feature = "db-sqlite")]
    drivers.register(Arc::new(db_sqlite::SqliteDriver::new()));
    #[cfg(feature = "db-clickhouse")]
    drivers.register(Arc::new(db_clickhouse::ClickHouseDriver::new()));

    let mut config = load_config(&data);
    let declared = declared_connections(policy, &mut config, &drivers);
    for problem in declared.problems() {
        tracing::warn!(problem = %problem, "declared connection");
    }
    let secrets = secret_store();
    let llm = llm_providers(secrets.clone())?;

    let storage = Arc::new(
        StorageConnections::new(
            store.clone(),
            secrets.clone(),
            export_factories(),
            config.enabled.clone(),
            config::build_registry_under(
                policy,
                &config,
                &export_factories(),
                &export_dir(&data),
            ),
        )
        .with_policy(policy),
    );
    let use_cases = UseCases::hosted_on(
        HostRules {
            policy,
            declared: Arc::new(declared),
        },
        Ports {
            connections: store.clone(),
            history: store.clone(),
            settings: store.clone(),
            saved_queries: store.clone(),
            secrets,
            clock: Arc::new(SystemClock),
            drivers: Arc::new(drivers),
            providers: Arc::new(llm),
        },
        ExecuteOptions::default(),
    )
    .with_export(ExportOptions {
        max_rows: config.max_export_rows,
    })
    .with_encoders(export_encoders())
    .with_backups(backup_engines(&config.tools), store)
    .with_destinations(storage);

    Ok(Wired {
        use_cases: Arc::new(use_cases),
        config,
        data_dir: data,
    })
}
