//! Use cases. Each is a small struct holding the ports it needs.

pub mod ai;
pub mod assistant;
pub mod autocomplete;
pub mod backup;
pub mod bundle;
pub mod connections;
pub mod data;
pub mod explorer;
pub mod export;
pub mod inline;
pub mod saved_queries;
pub mod scripts;
pub mod storage_connections;
pub mod tabs;
pub mod ui_prefs;
mod window_layout;

pub use ai::{AiSettings, AiSettingsStore, ApiKeys, ListModels};
pub use assistant::{AssistReply, AssistRequest, AssistTask, Assistant, PromptPreview};
pub use autocomplete::CompleteSql;
pub use backup::{
    BackupDone, BackupEntry, BackupList, BackupOptions, BackupRequest, Backups, NoBackupHistory,
    NoHooks, RestoreCheck, RestoreDone, RestoreFailed, RestoreHooks, RestoreMode, RestorePhase,
    RestoreRequest,
};
pub use bundle::{ExportOptions, HostInfo, HostRules, Ports, UseCases};
pub use connections::{
    CloseSession, DeleteConnection, ListConnections, OpenSession, SaveConnection,
    SetDefaultDatabase, TestConnection,
};
pub use data::{ApplyChanges, BrowseSchema, ExecuteOptions, ExecuteQuery, QueryHistory};
pub use explorer::ExplorerVisibilityStore;
pub use export::{
    CancelSignal, ExportData, ExportProgress, ExportResult, ExportTarget, Exported,
    PROGRESS_INTERVAL, export_key, table_statement,
};
pub use inline::{
    InlineCompletion, InlineRequest, InlineSettings, InlineSettingsStore, SuggestInline,
};
pub use saved_queries::{SaveDraft, SavedQueries};
pub use scripts::{MAX_SCRIPT_BYTES, Scripts, script_path};
pub use sql_tools::safety::{Rerun, rerun_of};
pub use storage_connections::{
    ConnectionDraft, FieldSpec, FormField, StorageConnections, StorageKindForm, form_for,
    form_under,
};
pub use tabs::{SavedTab, TabsStore};
pub use ui_prefs::{ThemePreference, UiPrefs, UiPrefsStore};
pub use window_layout::{WindowLayout, WindowLayoutStore};
