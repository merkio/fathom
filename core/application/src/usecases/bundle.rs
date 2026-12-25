//! Wiring helper: builds every use case from the ports once, so `app` stays a thin composition
//! root and the UI receives ready-made use cases.

use std::sync::Arc;

use domain::{DriverKind, ProviderId};

use crate::declared::{DeclaredConnections, WithDeclared};
use crate::export::Encoders;
use crate::gate::Gate;
use crate::policy::Policy;
use crate::ports::{
    BackupHistoryRepository, Clock, ConnectionRepository, QueryHistoryRepository,
    SavedQueryRepository, SecretStore, SettingsRepository,
};
use crate::registry::{BackupRegistry, DestinationRegistry, DriverRegistry, LlmRegistry};
use crate::usecases::{
    AiSettingsStore, ApiKeys, ApplyChanges, Assistant, Backups, BrowseSchema, CloseSession,
    DeleteConnection, ExecuteOptions, ExecuteQuery, ExplorerVisibilityStore, ListConnections,
    ListModels, NoBackupHistory, OpenSession, QueryHistory, SaveConnection, SavedQueries,
    SetDefaultDatabase, StorageConnections, StorageKindForm, SuggestInline, TabsStore,
    TestConnection, UiPrefsStore, WindowLayoutStore,
};

/// The adapters (as ports) the use cases need.
pub struct Ports {
    pub connections: Arc<dyn ConnectionRepository>,
    pub history: Arc<dyn QueryHistoryRepository>,
    pub secrets: Arc<dyn SecretStore>,
    pub clock: Arc<dyn Clock>,
    pub drivers: Arc<DriverRegistry>,
    pub providers: Arc<LlmRegistry>,
    pub settings: Arc<dyn SettingsRepository>,
    pub saved_queries: Arc<dyn SavedQueryRepository>,
}

/// Which machine the use cases run on, and what its configuration declares.
#[derive(Default)]
pub struct HostRules {
    pub policy: Policy,
    pub declared: Arc<DeclaredConnections>,
}

/// What a front end has to know about the machine to offer only what works there.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HostInfo {
    /// A server that front ends reach over the network: no SQLite connections, no options
    /// that name files, socket paths or AWS profiles from a front end.
    pub hosted: bool,
    /// Typed passwords and keys are still there after a restart.
    pub secrets_persist: bool,
    /// The storage kinds a front end may add, each with its form.
    pub storage_kinds: Vec<StorageKindForm>,
}

/// Token budget for the schema part of a prompt.
const SCHEMA_TOKEN_BUDGET: usize = 3000;

/// Limits on exports. (Where files go is decided by the configured destinations.)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportOptions {
    /// The most rows one export may hold (`None`: no cap).
    pub max_rows: Option<u32>,
}

pub struct UseCases {
    pub list_connections: ListConnections,
    pub save_connection: SaveConnection,
    pub delete_connection: DeleteConnection,
    pub test_connection: TestConnection,
    pub open_session: OpenSession,
    pub close_session: CloseSession,
    pub set_default_database: SetDefaultDatabase,
    pub tabs: TabsStore,
    pub browse_schema: BrowseSchema,
    pub execute_query: ExecuteQuery,
    pub apply_changes: ApplyChanges,
    pub query_history: QueryHistory,
    pub assistant: Assistant,
    pub ai_settings: AiSettingsStore,
    pub api_keys: ApiKeys,
    pub list_models: ListModels,
    pub suggest_inline: SuggestInline,
    pub export: ExportOptions,
    /// Binary export encoders (Parquet), registered by the composition root.
    pub encoders: Encoders,
    /// The export destinations the user configured.
    pub destinations: Arc<StorageConnections>,
    pub ui_prefs: UiPrefsStore,
    /// The window of the GPUI desktop.
    pub window_layout: WindowLayoutStore,
    pub saved_queries: SavedQueries,
    pub explorer_visibility: ExplorerVisibilityStore,
    pub backups: Backups,
    connections: Arc<dyn ConnectionRepository>,
    gate: Gate,
    clock: Arc<dyn Clock>,
    drivers: Arc<DriverRegistry>,
    providers: Arc<LlmRegistry>,
}

impl UseCases {
    pub fn new(ports: Ports, options: ExecuteOptions) -> Self {
        Self::hosted_on(HostRules::default(), ports, options)
    }

    /// [`Self::new`] under the rules of a machine, with the connections declared there.
    pub fn hosted_on(host: HostRules, ports: Ports, options: ExecuteOptions) -> Self {
        let Ports {
            connections,
            history,
            secrets,
            clock,
            drivers,
            providers,
            settings,
            saved_queries,
        } = ports;
        let gate = Gate {
            policy: host.policy,
            declared: host.declared.clone(),
            secrets: secrets.clone(),
        };
        let connections: Arc<dyn ConnectionRepository> = Arc::new(WithDeclared {
            declared: host.declared,
            saved: connections,
        });
        Self {
            backups: Backups::new(
                Arc::new(BackupRegistry::new()),
                connections.clone(),
                secrets.clone(),
                Arc::new(NoBackupHistory),
                clock.clone(),
            )
            .with_gate(gate.clone()),
            connections: connections.clone(),
            gate: gate.clone(),
            clock: clock.clone(),
            list_connections: ListConnections::new(connections.clone()),
            save_connection: SaveConnection::new(connections.clone(), secrets.clone())
                .with_gate(gate.clone()),
            delete_connection: DeleteConnection::new(connections.clone(), secrets.clone())
                .with_gate(gate.clone()),
            test_connection: TestConnection::new(drivers.clone(), secrets.clone())
                .with_gate(gate.clone()),
            set_default_database: SetDefaultDatabase::new(connections.clone())
                .with_gate(gate.clone()),
            tabs: TabsStore::new(settings.clone()),
            open_session: OpenSession::new(connections, drivers.clone(), secrets.clone())
                .with_gate(gate),
            close_session: CloseSession,
            browse_schema: BrowseSchema,
            execute_query: ExecuteQuery::new(history.clone(), clock.clone(), options),
            apply_changes: ApplyChanges,
            query_history: QueryHistory::new(history),
            assistant: Assistant::new(providers.clone(), SCHEMA_TOKEN_BUDGET),
            suggest_inline: SuggestInline::new(providers.clone(), settings.clone()),
            export: ExportOptions::default(),
            encoders: Encoders::new(),
            destinations: Arc::new(StorageConnections::new(
                settings.clone(),
                secrets.clone(),
                Vec::new(),
                Vec::new(),
                DestinationRegistry::new(),
            )),
            ui_prefs: UiPrefsStore::new(settings.clone()),
            window_layout: WindowLayoutStore::new(settings.clone(), "ui.gpui.window"),
            saved_queries: SavedQueries::new(saved_queries, clock.clone()),
            explorer_visibility: ExplorerVisibilityStore::new(settings.clone()),
            ai_settings: AiSettingsStore::new(settings),
            api_keys: ApiKeys::new(providers.clone(), secrets),
            list_models: ListModels::new(providers.clone()),
            drivers,
            providers,
        }
    }

    /// What a front end is told about this machine.
    pub fn host_info(&self) -> HostInfo {
        HostInfo {
            hosted: self.gate.policy.is_hosted(),
            secrets_persist: self.secrets_persist(),
            storage_kinds: self.destinations.forms(),
        }
    }

    /// The rules of the machine these use cases run on.
    pub fn policy(&self) -> Policy {
        self.gate.policy
    }

    /// Whether typed passwords and keys survive a restart.
    pub fn secrets_persist(&self) -> bool {
        self.gate.secrets.persistent()
    }

    /// What was wrong with connections declared in the configuration.
    pub fn connection_problems(&self) -> Vec<String> {
        self.gate.declared.problems().to_vec()
    }

    /// Each connectable database kind with its dialect (keywords, quoting) for the editor.
    pub fn dialects(&self) -> Vec<(DriverKind, domain::Dialect)> {
        let mut dialects = self.drivers.dialects();
        dialects.retain(|(kind, _)| self.gate.policy.driver(kind).is_ok());
        dialects
    }

    /// Sets the backup engines and where the history of backups is kept.
    pub fn with_backups(
        mut self,
        engines: BackupRegistry,
        history: Arc<dyn BackupHistoryRepository>,
    ) -> Self {
        self.backups = Backups::new(
            Arc::new(engines),
            self.connections.clone(),
            self.gate.secrets.clone(),
            history,
            self.clock.clone(),
        )
        .with_gate(self.gate.clone());
        self
    }

    /// Sets the export row cap.
    pub fn with_export(mut self, export: ExportOptions) -> Self {
        self.export = export;
        self
    }

    /// Sets the binary export encoders.
    pub fn with_encoders(mut self, encoders: Encoders) -> Self {
        self.encoders = encoders;
        self
    }

    /// Sets the configured export destinations.
    pub fn with_destinations(mut self, destinations: Arc<StorageConnections>) -> Self {
        self.destinations = destinations;
        self
    }

    /// The dialect of a database kind, or the ANSI default if the kind is unknown.
    pub fn dialect_for(&self, kind: &DriverKind) -> domain::Dialect {
        self.drivers
            .dialects()
            .into_iter()
            .find(|(k, _)| k == kind)
            .map_or(domain::Dialect::ANSI, |(_, d)| d)
    }

    /// Registered LLM providers and whether each needs an API key.
    pub fn llm_providers(&self) -> Vec<(ProviderId, bool)> {
        self.providers
            .ids()
            .into_iter()
            .map(|id| {
                let needs_key = self.providers.key_ref(&id).is_some();
                (id, needs_key)
            })
            .collect()
    }

    /// Database kinds that can currently be connected to.
    pub fn driver_kinds(&self) -> Vec<DriverKind> {
        self.dialects().into_iter().map(|(kind, _)| kind).collect()
    }
}
