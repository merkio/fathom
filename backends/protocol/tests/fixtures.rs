//! One JSON example of every message, in `fixtures/client.json` (front end to server) and
//! `fixtures/server.json`. The TypeScript side tests against these files; this fails when they
//! are out of date, or when a message has no example.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)] // a test

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, UNIX_EPOCH};

use application::export::ExportFormat;
use application::llm::{SafetyReport, StatementKind};
use application::ports::{BackupRecord, HistoryEntry, Listing, ModelInfo, StoredFile, Usage};
use application::registry::DestinationInfo;
use application::usecases::{
    AiSettings, AssistReply, BackupDone, BackupEntry, BackupList, BackupOptions, BackupRequest,
    ConnectionDraft, FormField, HostInfo, InlineCompletion, InlineSettings, PromptPreview,
    RestoreCheck, RestoreDone, RestoreMode, RestorePhase, RestoreRequest, SaveDraft, SavedTab,
    StorageKindForm, UiPrefs,
};
use client_core::{
    AiAsk, AiId, AiTask, BackupOutcome, Command, Event, ExportDone, ExportOutcome, ExportSource,
    JobId, JobInfo, JobKind, JobStatus, RestoreOutcome, SessionId, TabId,
};
use domain::{
    ApplyOutcome, BackupCapabilities, BackupContent, Catalog, ChatMessage, Column, ConnectionId,
    ConnectionProfile, DataType, DatabaseInfo, DatabaseList, Dialect, DriverKind, DumpFormat,
    ForeignKey, Index, Manifest, ModelId, ProviderId, QueryResult, ResultColumn, Role, RowChange,
    SavedQuery, SavedQueryId, Schema, SchemaTree, SecretRef, Table, TableChanges, TableKind,
    TableName, Value,
};
use protocol::{
    ClientFrame, DialectInfo, KeyCombo, KeyOverride, ServerFrame, ServerKeys, VERSION, Welcome,
};
use secrecy::SecretString;
use sql_tools::{Suggestion, SuggestionKind, SuggestionSource};

fn connection() -> ConnectionId {
    ConnectionId("11111111-2222-4333-8444-555555555555".parse().unwrap())
}

fn saved_id() -> SavedQueryId {
    SavedQueryId("66666666-7777-4888-9999-aaaaaaaaaaaa".parse().unwrap())
}

fn secret(s: &str) -> SecretString {
    SecretString::from(s)
}

fn text(s: &str) -> String {
    s.to_owned()
}

fn profile() -> ConnectionProfile {
    let mut p = ConnectionProfile::new("Reporting", DriverKind::new("postgres"), "db.internal");
    p.id = connection();
    p.port = Some(5432);
    p.database = Some(text("shop"));
    p.username = text("report");
    p.secret_ref = Some(SecretRef::for_connection(p.id));
    p.options.insert(text("sslmode"), text("require"));
    p
}

/// Every kind of value, with the ones that JSON or JavaScript could get wrong.
fn values() -> Vec<Value> {
    vec![
        Value::Null,
        Value::Bool(true),
        Value::Int(i64::MIN),
        Value::Int(i64::MAX),
        Value::Int(9_007_199_254_740_993),
        // A `UInt64` beyond `i64` arrives as a decimal.
        Value::Decimal(u64::MAX.to_string()),
        Value::Decimal(text(
            "-12345678901234567890123456789.000000000000000000123450",
        )),
        Value::Float(0.1),
        Value::Float(-0.0),
        Value::Float(f64::MAX),
        Value::Float(f64::MIN_POSITIVE),
        Value::Float(f64::NAN),
        Value::Float(f64::INFINITY),
        Value::Float(f64::NEG_INFINITY),
        Value::Text(text("é e\u{301} \u{1F600} \u{2028} \0")),
        Value::Bytes(vec![]),
        Value::Bytes(vec![0, 1, 2, 253, 254, 255]),
        Value::Temporal(text("2026-01-02T03:04:05.123456+01:00")),
        Value::Temporal(text("2026-01-02")),
        Value::Json(text(r#"{"id":12345678901234567890}"#)),
    ]
}

fn result() -> QueryResult {
    QueryResult {
        columns: values()
            .iter()
            .enumerate()
            .map(|(i, _)| ResultColumn {
                name: format!("c{i}"),
                data_type: DataType::new("text"),
            })
            .collect(),
        rows: vec![values()],
        rows_affected: Some(u64::MAX),
        elapsed: Duration::from_micros(1_234_567),
        truncated: true,
    }
}

fn schema() -> SchemaTree {
    let mut table = Table::new("orders", TableKind::Table);
    table.columns.push(Column {
        name: text("id"),
        data_type: DataType::new("bigint"),
        nullable: false,
        default: Some(text("nextval('orders_id_seq')")),
    });
    table.primary_key.push(text("id"));
    table.indexes.push(Index {
        name: text("orders_pkey"),
        columns: vec![text("id")],
        unique: true,
    });
    table.foreign_keys.push(ForeignKey {
        name: text("fk"),
        columns: vec![text("id")],
        referenced_schema: Some(text("public")),
        referenced_table: text("customers"),
        referenced_columns: vec![text("id")],
    });
    SchemaTree {
        catalogs: vec![Catalog {
            name: text("shop"),
            schemas: vec![Schema {
                name: text("public"),
                tables: vec![table, Table::new("v", TableKind::View)],
            }],
        }],
        search_path: vec![text("public")],
    }
}

fn changes() -> TableChanges {
    TableChanges {
        schema: Some(text("public")),
        table: text("orders"),
        column_types: vec![(text("id"), text("bigint"))],
        changes: vec![
            RowChange::Update {
                key: vec![(text("id"), Value::Int(i64::MAX))],
                set: vec![(text("total"), Value::Decimal(text("0.10")))],
            },
            RowChange::Delete {
                key: vec![(text("id"), Value::Int(i64::MIN))],
            },
        ],
    }
}

fn ask() -> Box<AiAsk> {
    Box::new(AiAsk {
        id: AiId(4),
        provider: ProviderId::new("ollama"),
        model: ModelId::new("llama3"),
        driver: DriverKind::new("postgres"),
        schema: SchemaTree::default(),
        task: AiTask::Generate {
            question: text("top customers"),
            current_sql: None,
        },
        sample_rows: None,
    })
}

fn backup_request() -> BackupRequest {
    BackupRequest {
        connection: connection(),
        database: text("shop"),
        destination: text("Archive"),
        folder: String::new(),
        content: BackupContent::SchemaOnly,
        tables: vec![TableName::new("public", "orders")],
        format: String::new(),
    }
}

fn restore_request() -> RestoreRequest {
    RestoreRequest {
        destination: text("Archive"),
        path: text("Reporting/shop/20260102T030405Z"),
        connection: connection(),
        database: text("shop_copy"),
        mode: RestoreMode::NewDatabase,
        confirmation: None,
        owners: false,
    }
}

fn manifest() -> Manifest {
    Manifest {
        format_version: 1,
        engine: text("postgres"),
        server_version: text("18.1"),
        tool_version: Some(text("pg_dump 18.1")),
        fathom_version: text("0.2.0"),
        database: text("shop"),
        content: BackupContent::Full,
        tables: vec![],
        created_at: text("2026-01-02T03:04:05Z"),
        dump_format: text("pg-custom"),
        data_file: text("dump.pgdump"),
        size: u64::MAX,
        sha256: "ab".repeat(32),
        properties: BTreeMap::from([(text("encoding"), text("UTF8"))]),
        warnings: vec![],
    }
}

fn draft() -> ConnectionDraft {
    ConnectionDraft {
        original_name: None,
        name: text("Archive"),
        kind: text("s3"),
        settings: BTreeMap::from([(text("bucket"), text("acme"))]),
        secrets: BTreeMap::from([(text("secret_access_key"), secret("example-secret"))]),
    }
}

fn saved_tab() -> SavedTab {
    SavedTab {
        title: text("Query 1"),
        text: text("select 1"),
        database: Some(text("shop")),
        saved: Some(saved_id()),
    }
}

fn suggestion() -> Suggestion {
    let mut s = Suggestion::new(
        0..3,
        "SELECT",
        SuggestionKind::Keyword,
        SuggestionSource::Llm,
    );
    s.matches.push(0..3);
    s
}

fn export(job: u64, source: ExportSource) -> Command {
    Command::StartExport {
        job: JobId(job),
        session: SessionId(1),
        tab: Some(TabId(2)),
        confirmed: false,
        connection: connection(),
        database: None,
        source,
        destination: text("Archive"),
        folder: text("exports"),
        name: text("orders"),
        format: ExportFormat::Parquet,
        table: None,
    }
}

fn commands() -> Vec<(&'static str, Command)> {
    use Command as C;
    let id = connection();
    let session = SessionId(1);
    let tab = TabId(2);
    let provider = ProviderId::new("openai");
    let dest = || text("Archive");
    vec![
        ("", C::LoadConnections),
        (
            "",
            C::SaveConnection {
                profile: profile(),
                password: Some(secret("example-password")),
            },
        ),
        ("", C::DeleteConnection(id)),
        (
            "",
            C::TestConnection {
                profile: profile(),
                password: None,
            },
        ),
        ("", C::Connect(id)),
        (
            "",
            C::OpenDatabase {
                connection: id,
                database: text("shop"),
            },
        ),
        ("", C::Disconnect(session)),
        ("", C::LoadSchema(session)),
        ("", C::LoadDatabases(session)),
        (
            "",
            C::SetDefaultDatabase {
                connection: id,
                database: text("shop"),
            },
        ),
        ("", C::LoadTabs(id)),
        (
            "",
            C::SaveTabs {
                connection: id,
                tabs: vec![saved_tab()],
            },
        ),
        (
            "",
            C::Execute {
                tab,
                session,
                connection: id,
                text: text("select 1"),
            },
        ),
        ("", C::Cancel { session, tab }),
        ("", C::LoadHistory(id)),
        ("", C::AiAsk(ask())),
        ("", C::AiStop(AiId(4))),
        ("", C::AiPreview(ask())),
        ("", C::LoadAiSettings),
        (
            "",
            C::SaveAiSettings(AiSettings {
                provider: Some(provider.clone()),
                model: None,
            }),
        ),
        (
            "",
            C::SaveApiKey {
                provider: provider.clone(),
                key: secret("example-key"),
            },
        ),
        ("", C::ClearApiKey(provider.clone())),
        ("", C::LoadApiKeyStatus(provider.clone())),
        ("", C::ListModels(provider)),
        (
            "",
            C::InlineSuggest {
                id: AiId(5),
                session,
                text: text("sel"),
                cursor: 3,
            },
        ),
        ("", C::InlineCancel(AiId(5))),
        ("", C::LoadInlineSettings),
        ("", C::SaveInlineSettings(InlineSettings::default())),
        ("", C::LoadUiPrefs),
        ("", C::SaveUiPrefs(UiPrefs::default())),
        ("", C::LoadVisibility(id)),
        (
            "",
            C::ApplyChanges {
                tab,
                session,
                changes: changes(),
            },
        ),
        (
            "",
            C::SaveVisibility {
                connection: id,
                visible: vec![text("public")],
            },
        ),
        ("", export(7, ExportSource::Query(text("select 1")))),
        (
            "Table",
            export(
                8,
                ExportSource::Table {
                    schema: text("public"),
                    table: text("orders"),
                },
            ),
        ),
        ("Rows", export(9, ExportSource::Rows(result()))),
        ("", C::CancelExport(JobId(7))),
        ("", C::LoadJobs),
        (
            "",
            C::LoadBackupOptions {
                connection: id,
                database: text("shop"),
            },
        ),
        (
            "",
            C::StartBackup {
                job: JobId(10),
                request: backup_request(),
            },
        ),
        ("", C::ListBackups(dest())),
        ("", C::CheckRestore(restore_request())),
        (
            "",
            C::StartRestore {
                job: JobId(11),
                request: restore_request(),
            },
        ),
        (
            "",
            C::DeleteBackup {
                destination: dest(),
                path: text("Reporting/shop/20260102T030405Z"),
            },
        ),
        ("", C::LoadBackupHistory),
        (
            "",
            C::SaveScript {
                destination: dest(),
                folder: String::new(),
                name: text("q"),
                text: text("select 1"),
            },
        ),
        ("", C::ListScripts(dest())),
        (
            "",
            C::OpenScript {
                destination: dest(),
                path: text("q.sql"),
            },
        ),
        (
            "",
            C::DeleteScript {
                destination: dest(),
                path: text("q.sql"),
            },
        ),
        ("", C::LoadDestinations),
        ("", C::LoadSavedQueries),
        (
            "",
            C::SaveQuery {
                tab,
                draft: SaveDraft {
                    id: None,
                    name: text("Totals"),
                    text: text("select 1"),
                    connection: Some(id),
                },
            },
        ),
        ("", C::DeleteSavedQuery(saved_id())),
        ("", C::TestDestination(dest())),
        ("", C::SaveStorage(draft())),
        ("", C::DeleteStorage(dest())),
        ("", C::TestStorageDraft(draft())),
    ]
}

fn job(job: u64, kind: JobKind, status: JobStatus) -> JobInfo {
    JobInfo {
        job: JobId(job),
        kind,
        connection: connection(),
        database: Some(text("shop")),
        destination: text("Archive"),
        label: text("shop"),
        status,
        rows: u64::MAX,
        bytes: 1 << 60,
        total: Some(u64::MAX),
        phase: Some(RestorePhase::Verifying),
    }
}

fn done() -> ExportDone {
    ExportDone {
        location: text("s3://acme/exports/orders.csv"),
        rows: u64::MAX,
        bytes: u64::MAX,
        truncated: false,
    }
}

fn backup_done() -> BackupDone {
    BackupDone {
        path: text("Reporting/shop/20260102T030405Z"),
        location: text("s3://acme/Reporting/shop/20260102T030405Z/dump.pgdump"),
        size: u64::MAX,
        warnings: vec![],
    }
}

fn events() -> Vec<(&'static str, Event)> {
    use Event as E;
    let id = connection();
    let session = SessionId(1);
    let tab = TabId(2);
    let err = || text("It did not work.");
    let at = UNIX_EPOCH + Duration::new(1_767_323_045, 500);
    vec![
        (
            "",
            E::Jobs(vec![
                job(1, JobKind::Export, JobStatus::Queued),
                job(
                    2,
                    JobKind::Export,
                    JobStatus::Running {
                        holds_session: true,
                    },
                ),
                job(
                    3,
                    JobKind::Export,
                    JobStatus::Exported(ExportOutcome::Done(done())),
                ),
                job(
                    4,
                    JobKind::Backup,
                    JobStatus::BackedUp(BackupOutcome::Done(backup_done())),
                ),
                job(
                    5,
                    JobKind::Restore,
                    JobStatus::Restored(RestoreOutcome::Done(RestoreDone { warnings: vec![] })),
                ),
            ]),
        ),
        (
            "",
            E::ConnectionProblems(vec![text("`a`: `host` is missing")]),
        ),
        ("", E::Connections(Ok(vec![profile()]))),
        ("Failed", E::Connections(Err(err()))),
        ("", E::Saved(Ok(profile()))),
        ("", E::Deleted(Ok(id))),
        ("", E::TestFinished(Ok(()))),
        (
            "",
            E::Connected {
                connection: id,
                result: Ok(session),
            },
        ),
        (
            "",
            E::DatabaseOpened {
                connection: id,
                database: text("shop"),
                result: Err(err()),
            },
        ),
        ("", E::Disconnected(session)),
        (
            "",
            E::Databases {
                session,
                result: Ok(DatabaseList {
                    current: Some(text("shop")),
                    databases: vec![DatabaseInfo {
                        name: text("shop"),
                        accessible: true,
                        system: false,
                    }],
                }),
            },
        ),
        ("", E::DefaultDatabaseSaved(Ok(profile()))),
        (
            "",
            E::Tabs {
                connection: id,
                result: Ok(vec![saved_tab()]),
            },
        ),
        (
            "",
            E::Schema {
                session,
                result: Ok(schema()),
            },
        ),
        (
            "",
            E::QueryFinished {
                tab,
                result: Ok(result()),
            },
        ),
        (
            "",
            E::History {
                connection: id,
                result: Ok(vec![HistoryEntry {
                    connection_id: id,
                    text: text("select 1"),
                    executed_at: at,
                    elapsed: Duration::from_millis(3),
                    succeeded: true,
                }]),
            },
        ),
        (
            "",
            E::AiText {
                id: AiId(4),
                text: text("SELECT"),
            },
        ),
        (
            "",
            E::AiFinished {
                id: AiId(4),
                result: Ok(AssistReply {
                    text: text("..."),
                    sql: Some(text("select 1")),
                    explanation: String::new(),
                    safety: Some(SafetyReport {
                        statements: vec![StatementKind::Read],
                        parse_error: None,
                    }),
                    warning: None,
                    usage: Some(Usage {
                        input_tokens: 10,
                        output_tokens: 2,
                    }),
                }),
            },
        ),
        (
            "",
            E::AiPreview(PromptPreview {
                provider: ProviderId::new("ollama"),
                model: ModelId::new("llama3"),
                template: text("generate"),
                system: text("..."),
                messages: vec![ChatMessage::new(Role::User, "hi")],
                includes_sample_rows: false,
                schema_tables_sent: 1,
                schema_tables_total: 2,
            }),
        ),
        ("", E::AiSettings(Ok(AiSettings::default()))),
        (
            "",
            E::ApiKeyStatus {
                provider: ProviderId::new("openai"),
                set: Some(true),
            },
        ),
        (
            "",
            E::Models {
                provider: ProviderId::new("openai"),
                result: Ok(vec![ModelInfo {
                    id: ModelId::new("m"),
                    display_name: text("M"),
                }]),
            },
        ),
        ("", E::Notice(Ok(text("Saved")))),
        (
            "",
            E::InlineText {
                id: AiId(5),
                completion: InlineCompletion {
                    suggestion: suggestion(),
                    safety: Some(StatementKind::Read),
                },
            },
        ),
        (
            "",
            E::InlineDone {
                id: AiId(5),
                error: None,
            },
        ),
        ("", E::InlineSettings(Ok(InlineSettings::default()))),
        ("", E::UiPrefs(Ok(UiPrefs::default()))),
        (
            "",
            E::ChangesApplied {
                tab,
                result: Ok(ApplyOutcome {
                    applied: 2,
                    rows_affected: Some(2),
                    atomic: true,
                    in_open_transaction: false,
                }),
            },
        ),
        (
            "",
            E::Visibility {
                connection: id,
                result: Ok(None),
            },
        ),
        (
            "",
            E::SavedQueries(Ok(vec![SavedQuery {
                id: saved_id(),
                name: text("Totals"),
                text: text("select 1"),
                connection: None,
                updated_at: at,
            }])),
        ),
        (
            "",
            E::QuerySaved {
                tab,
                result: Err(err()),
            },
        ),
        (
            "",
            E::Destinations {
                items: vec![DestinationInfo {
                    name: text("Archive"),
                    kind: text("s3"),
                    location: text("s3://acme/"),
                    editable: true,
                    settings: BTreeMap::from([(text("bucket"), text("acme"))]),
                }],
                problems: vec![],
                kinds: vec![text("s3")],
            },
        ),
        ("", E::StorageSaved(Ok(()))),
        (
            "",
            E::DestinationTested {
                name: String::new(),
                result: Ok(()),
            },
        ),
        (
            "",
            E::ExportStarted {
                job: JobId(7),
                holds_session: false,
            },
        ),
        (
            "",
            E::ExportProgress {
                job: JobId(7),
                rows: u64::MAX,
                bytes: 0,
            },
        ),
        (
            "",
            E::ExportFinished {
                job: JobId(7),
                outcome: ExportOutcome::Done(done()),
            },
        ),
        (
            "Failed",
            E::ExportFinished {
                job: JobId(7),
                outcome: ExportOutcome::Failed(err()),
            },
        ),
        (
            "",
            E::BackupOptions {
                connection: id,
                database: text("shop"),
                result: Ok(BackupOptions {
                    capabilities: BackupCapabilities {
                        contents: BackupContent::ALL.to_vec(),
                        choose_tables: true,
                        formats: vec![DumpFormat::new("pg-custom", "Custom", "dump.pgdump", false)],
                        restore_owners: true,
                        notes: vec![],
                    },
                    tables: vec![TableName::new("public", "orders")],
                }),
            },
        ),
        ("", E::JobRunning { job: JobId(10) }),
        (
            "",
            E::JobProgress {
                job: JobId(10),
                phase: Some(RestorePhase::Restoring),
                bytes: u64::MAX,
                total: None,
            },
        ),
        (
            "",
            E::BackupFinished {
                job: JobId(10),
                outcome: BackupOutcome::Cancelled,
            },
        ),
        (
            "",
            E::RestoreFinished {
                job: JobId(11),
                connection: id,
                database: text("shop_copy"),
                outcome: RestoreOutcome::Cancelled(err()),
            },
        ),
        (
            "",
            E::SessionsReopened {
                database: text("shop"),
                sessions: vec![session],
            },
        ),
        ("", E::SessionClosed(session)),
        (
            "",
            E::Backups {
                destination: text("Archive"),
                result: Ok(BackupList {
                    entries: vec![
                        BackupEntry {
                            path: text("a"),
                            manifest: Ok(manifest()),
                        },
                        BackupEntry {
                            path: text("b"),
                            manifest: Err(err()),
                        },
                    ],
                    truncated: false,
                }),
            },
        ),
        (
            "",
            E::RestoreChecked {
                request: restore_request(),
                result: Ok(Box::new(RestoreCheck {
                    manifest: manifest(),
                    confirm: Some(text("shop_copy")),
                    refusal: None,
                    warnings: vec![],
                    can_restore_owners: true,
                })),
            },
        ),
        (
            "",
            E::BackupDeleted {
                destination: text("Archive"),
                path: text("a"),
                result: Ok(()),
            },
        ),
        (
            "",
            E::BackupHistory(Ok(vec![BackupRecord {
                connection_id: id,
                database: text("shop"),
                engine: text("postgres"),
                destination: text("Archive"),
                path: text("a"),
                content: BackupContent::DataOnly,
                started_at: at,
                size: u64::MAX,
                error: None,
            }])),
        ),
        ("", E::ScriptSaved(Ok(text("s3://acme/q.sql")))),
        (
            "",
            E::Scripts {
                destination: text("Archive"),
                result: Ok(Listing {
                    files: vec![StoredFile {
                        path: text("q.sql"),
                        size: u64::MAX,
                        modified: Some(at),
                    }],
                    truncated: false,
                }),
            },
        ),
        (
            "",
            E::ScriptOpened {
                destination: text("Archive"),
                path: text("q.sql"),
                result: Ok(text("select 1")),
            },
        ),
        (
            "",
            E::ScriptDeleted {
                destination: text("Archive"),
                path: text("q.sql"),
                result: Ok(()),
            },
        ),
    ]
}

fn welcome() -> Welcome {
    Welcome {
        version: VERSION,
        dialects: vec![DialectInfo::new(
            DriverKind::new("postgres"),
            &Dialect::ANSI,
        )],
        llm_providers: vec![(ProviderId::new("ollama"), false)],
        host: HostInfo {
            hosted: true,
            secrets_persist: false,
            storage_kinds: vec![StorageKindForm {
                kind: text("s3"),
                label: text("Amazon S3"),
                fields: vec![FormField {
                    key: text("bucket"),
                    label: text("Bucket"),
                    secret: false,
                    required: true,
                    hint: String::new(),
                    choices: vec![],
                }],
            }],
        },
        keys: ServerKeys {
            overrides: vec![KeyOverride {
                action: text("run_query"),
                shortcuts: vec![KeyCombo {
                    command: true,
                    alt: false,
                    shift: false,
                    key: text("R"),
                }],
            }],
            problems: vec![text("keys.x: no such action.")],
        },
    }
}

/// The variant a serialised enum value is: `"Name"` or `{"Name": ...}`.
fn variant(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Object(o) => o.keys().next().expect("a variant").clone(),
        other => panic!("not an enum: {other}"),
    }
}

/// Checks that every variant of `name` is among `seen`.
fn covered(sources: &support::Sources, name: &str, seen: &BTreeSet<String>) {
    for wanted in sources.variants(name) {
        assert!(seen.contains(&wanted), "no fixture of {name}::{wanted}");
    }
}

fn file<T: serde::Serialize + serde::de::DeserializeOwned>(path: &str, frames: &[(String, T)]) {
    let mut out = String::from("{\n");
    for (i, (name, frame)) in frames.iter().enumerate() {
        let json = protocol::encode(frame).expect("encode");
        // Decoding and encoding again changes nothing: nothing is lost on the way.
        let back: T = protocol::decode(&json).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(protocol::encode(&back).expect("encode"), json, "{name}");
        let comma = if i + 1 == frames.len() { "" } else { "," };
        out.push_str(&format!("\"{name}\": {json}{comma}\n"));
    }
    out.push_str("}\n");
    let parsed: serde_json::Value = serde_json::from_str(&out).expect("the file is JSON");
    assert_eq!(
        parsed.as_object().expect("an object").len(),
        frames.len(),
        "two fixtures have one name"
    );
    support::golden(path, &out);
}

#[test]
fn every_message_has_an_up_to_date_fixture() {
    let sources = support::Sources::read();
    let mut command_variants = BTreeSet::new();
    let mut client = vec![(
        text("Hello"),
        ClientFrame::Hello {
            version: VERSION,
            token: secret("example-token"),
        },
    )];
    for (suffix, command) in commands() {
        let name = variant(&serde_json::to_value(&command).expect("serialise"));
        command_variants.insert(name.clone());
        client.push((name + suffix, ClientFrame::Command(Box::new(command))));
    }
    covered(&sources, "Command", &command_variants);

    let mut event_variants = BTreeSet::new();
    let mut server = vec![
        (text("Welcome"), ServerFrame::Welcome(welcome())),
        (
            text("Rejected"),
            ServerFrame::Rejected {
                reason: text("wrong access token"),
            },
        ),
        (
            text("Chunk"),
            ServerFrame::Chunk {
                part: text("{\"Event\":"),
                last: false,
            },
        ),
    ];
    for (suffix, event) in events() {
        let name = variant(&serde_json::to_value(&event).expect("serialise"));
        event_variants.insert(name.clone());
        server.push((name + suffix, ServerFrame::Event(Box::new(event))));
    }
    covered(&sources, "Event", &event_variants);
    let kinds: BTreeSet<String> = values()
        .iter()
        .map(|v| variant(&serde_json::to_value(v).expect("serialise")))
        .collect();
    covered(&sources, "Value", &kinds);

    file("backends/protocol/fixtures/client.json", &client);
    file("backends/protocol/fixtures/server.json", &server);
}

#[test]
fn values_come_back_from_the_wire_exactly() {
    let text = protocol::encode(&values()).expect("encode");
    // What a JavaScript number could not hold is in strings.
    for exact in [
        r#"{"Int":"-9223372036854775808"}"#,
        r#"{"Int":"9223372036854775807"}"#,
        r#"{"Decimal":"18446744073709551615"}"#,
        r#"{"Float":"NaN"}"#,
        r#"{"Float":"-Infinity"}"#,
        r#"{"Bytes":"AAEC/f7/"}"#,
    ] {
        assert!(text.contains(exact), "{exact} is not in {text}");
    }
    let back: Vec<Value> = protocol::decode(&text).expect("decode");
    for (before, after) in values().iter().zip(&back) {
        match (before, after) {
            (Value::Float(a), Value::Float(b)) => {
                assert!(
                    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan()),
                    "{a} {b}"
                );
            }
            _ => assert_eq!(before, after),
        }
    }
    // A number where digits in a string belong has perhaps been rounded already: refused.
    for bad in [
        r#"{"Int":1}"#,
        r#"{"Int":"1.5"}"#,
        r#"{"Int":"9223372036854775808"}"#,
        r#"{"Float":"nan"}"#,
        r#"{"Bytes":[1]}"#,
    ] {
        assert!(protocol::decode::<Value>(bad).is_err(), "{bad}");
    }
}

#[test]
fn counts_up_to_u64_max_survive_and_a_manifest_on_disk_still_reads() {
    let event = Event::ExportProgress {
        job: JobId(1),
        rows: u64::MAX,
        bytes: u64::MAX - 1,
    };
    let json = protocol::encode(&event).expect("encode");
    assert!(json.contains(r#""rows":"18446744073709551615""#), "{json}");
    let Ok(Event::ExportProgress { rows, bytes, .. }) = protocol::decode::<Event>(&json) else {
        panic!("wrong event");
    };
    assert_eq!((rows, bytes), (u64::MAX, u64::MAX - 1));
    // `manifest.json` written by every version has a plain number.
    let mut on_disk = serde_json::to_value(manifest()).expect("serialise");
    on_disk["size"] = 123u64.into();
    let read: Manifest = serde_json::from_value(on_disk).expect("read");
    assert_eq!(read.size, 123);
}
