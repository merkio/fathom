//! Backups of ClickHouse over HTTP: every object's definition and, for engines that hold data
//! themselves, the data in the server's Native format, in one archive in dependency order.
//!
//! ClickHouse has no snapshot across tables, and the archive is not one.

mod archive;
mod order;
mod sql;

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::pin;

use async_trait::async_trait;
use bytes::Bytes;
use clickhouse::Client;
use domain::{
    BackupCapabilities, BackupContent, DriverKind, DumpFormat, Manifest, TableName,
};
use futures::future::{Either, select};
use ports::{
    BackupEngine, BackupError, BackupSummary, ByteSink, ByteSource, Cancellation, DbError,
    RestoreSpec, ServerAccess, ServerInfo,
};

use crate::driver::client;
use crate::error::map_error;
use crate::introspect::{fetch, s};
use archive::{Header, ObjectKind, Reader};
use sql::{quote, rename_database};

const FORMAT: &str = "clickhouse-archive";
const ENGINE: &str = "clickhouse";
const SYSTEM: [&str; 3] = ["system", "information_schema", "INFORMATION_SCHEMA"];
/// Engines whose own storage holds the rows. Every `*MergeTree` does too.
const DATA_ENGINES: [&str; 7] = [
    "Log",
    "TinyLog",
    "StripeLog",
    "Memory",
    "EmbeddedRocksDB",
    "Join",
    "File",
];

#[derive(Debug, Default, Clone, Copy)]
pub struct ClickHouseBackup;

impl ClickHouseBackup {
    pub fn new() -> Self {
        Self
    }
}

fn db(e: clickhouse::error::Error) -> BackupError {
    BackupError::Db(map_error(e))
}

fn holds_data(engine: &str) -> bool {
    engine.ends_with("MergeTree") || DATA_ENGINES.contains(&engine)
}

/// `work`, unless cancelled first.
async fn unless_cancelled<T>(
    cancel: &dyn Cancellation,
    work: impl Future<Output = T> + Send,
) -> Result<T, BackupError> {
    if cancel.is_cancelled() {
        return Err(BackupError::Cancelled);
    }
    match select(pin!(work), cancel.cancelled()).await {
        Either::Left((done, _)) => Ok(done),
        Either::Right(_) => Err(BackupError::Cancelled),
    }
}

fn connect(access: &ServerAccess) -> Result<Client, BackupError> {
    // No database: every name is written out in full.
    let mut profile = access.profile.clone();
    profile.database = None;
    Ok(client(&profile, access.password.clone())?)
}

async fn run(client: &Client, statement: &str) -> Result<(), BackupError> {
    client
        .query_raw(statement)
        .with_setting("wait_end_of_query", "1")
        // Dropping a database must not be refused for the size of its tables.
        .with_setting("max_table_size_to_drop", "0")
        .with_setting("max_partition_size_to_drop", "0")
        .execute()
        .await
        .map_err(db)
}

async fn version(client: &Client) -> Result<ServerInfo, BackupError> {
    let rows = fetch(client, "SELECT version()", None).await?;
    Ok(ServerInfo {
        engine: ENGINE.into(),
        version: rows.first().map(|r| s(r, 0)).unwrap_or_default(),
    })
}

async fn count(client: &Client, sql: &str, database: &str) -> Result<u64, BackupError> {
    let rows = fetch(client, sql, Some(database)).await?;
    Ok(rows
        .first()
        .and_then(|r| s(r, 0).parse().ok())
        .unwrap_or(0))
}

async fn exists(client: &Client, database: &str) -> Result<bool, BackupError> {
    let found = count(
        client,
        "SELECT toString(count()) FROM system.databases WHERE name = ?",
        database,
    )
    .await?;
    Ok(found > 0)
}

/// One table, view or dictionary of a database.
struct Object {
    name: String,
    engine: String,
    create: String,
    uuid: String,
    loading: Vec<String>,
}

impl Object {
    fn inner(name: &str) -> bool {
        name.starts_with(".inner.") || name.starts_with(".inner_id.")
    }

    fn kind(&self, inner_tables: &[String]) -> ObjectKind {
        match self.engine.as_str() {
            "Dictionary" => ObjectKind::Dictionary,
            "View" | "LiveView" | "WindowView" => ObjectKind::View,
            "MaterializedView" => {
                let own = [
                    format!(".inner_id.{}", self.uuid),
                    format!(".inner.{}", self.name),
                ];
                if own.iter().any(|n| inner_tables.contains(n)) {
                    ObjectKind::MaterializedView
                } else {
                    ObjectKind::ViewTo
                }
            }
            _ => ObjectKind::Table,
        }
    }

    /// Whether the data is in this object (for a view with its own table, in that).
    fn has_data(&self, kind: ObjectKind) -> bool {
        match kind {
            ObjectKind::Table => holds_data(&self.engine),
            // A refreshable view fills itself.
            ObjectKind::MaterializedView => !sql::tokens(&self.create)
                .iter()
                .any(|t| matches!(&t.kind, sql::Kind::Name(n) if n == "REFRESH")),
            _ => false,
        }
    }
}

/// The objects of a database, and the names of the hidden tables of materialized views.
async fn objects(
    client: &Client,
    database: &str,
) -> Result<(Vec<Object>, Vec<String>), BackupError> {
    let rows = fetch(
        client,
        "SELECT name, engine, create_table_query, toString(uuid), \
         arrayStringConcat(arrayFilter((t, d) -> d = database, loading_dependencies_table, \
         loading_dependencies_database), '\\n') \
         FROM system.tables WHERE database = ? AND NOT is_temporary ORDER BY name",
        Some(database),
    )
    .await?;
    let mut inner = Vec::new();
    let mut objects = Vec::new();
    for row in rows {
        let name = s(&row, 0);
        if Object::inner(&name) {
            inner.push(name);
            continue;
        }
        objects.push(Object {
            engine: s(&row, 1),
            create: s(&row, 2),
            uuid: s(&row, 3),
            loading: s(&row, 4).lines().map(str::to_owned).collect(),
            name,
        });
    }
    Ok((objects, inner))
}

/// The columns that are stored, per table: what is read is what is inserted again.
async fn columns(
    client: &Client,
    database: &str,
) -> Result<BTreeMap<String, Vec<String>>, BackupError> {
    let rows = fetch(
        client,
        "SELECT table, name FROM system.columns WHERE database = ? \
         AND default_kind NOT IN ('ALIAS', 'EPHEMERAL') ORDER BY table, position",
        Some(database),
    )
    .await?;
    let mut all: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in rows {
        all.entry(s(&row, 0)).or_default().push(s(&row, 1));
    }
    Ok(all)
}

fn column_list(columns: &[String]) -> String {
    columns
        .iter()
        .map(|c| quote(c))
        .collect::<Vec<_>>()
        .join(", ")
}

async fn copy_out(
    client: &Client,
    database: &str,
    header: &Header,
    out: &mut dyn ByteSink,
    cancel: &dyn Cancellation,
) -> Result<(), BackupError> {
    // `query_raw`: a `?` in a name is not a parameter.
    let select = format!(
        "SELECT {} FROM {}.{}",
        column_list(&header.columns),
        quote(database),
        quote(&header.name)
    );
    let mut cursor = client
        .query_raw(&select)
        .fetch_bytes("Native")
        .map_err(db)?;
    loop {
        match unless_cancelled(cancel, cursor.next()).await?.map_err(db)? {
            Some(chunk) => archive::piece(out, &chunk).await?,
            None => break,
        }
    }
    archive::end_data(out).await
}

async fn copy_in(
    client: &Client,
    database: &str,
    header: &Header,
    reader: &mut Reader<'_>,
    cancel: &dyn Cancellation,
) -> Result<(), BackupError> {
    let statement = format!(
        "INSERT INTO {}.{} ({}) FORMAT Native",
        quote(database),
        quote(&header.name),
        column_list(&header.columns)
    );
    // Not ended (on any failure), the insert is aborted.
    let mut insert = client
        .insert_formatted_with(statement)
        .with_setting("insert_allow_materialized_columns", "1")
        .with_setting("async_insert", "0")
        .with_setting("insert_deduplicate", "0")
        .with_setting("max_partitions_per_insert_block", "0");
    while let Some(data) = reader.data().await? {
        unless_cancelled(cancel, insert.send(Bytes::from(data)))
            .await?
            .map_err(db)?;
    }
    unless_cancelled(cancel, insert.end()).await?.map_err(db)
}

async fn skip(reader: &mut Reader<'_>) -> Result<(), BackupError> {
    while reader.data().await?.is_some() {}
    Ok(())
}

#[async_trait]
impl BackupEngine for ClickHouseBackup {
    fn kind(&self) -> DriverKind {
        DriverKind::new(ENGINE)
    }

    fn capabilities(&self) -> BackupCapabilities {
        BackupCapabilities {
            contents: BackupContent::ALL.into(),
            choose_tables: true,
            formats: vec![DumpFormat::new(
                FORMAT,
                "Definitions and data, compressed",
                "clickhouse.fathom",
                true,
            )],
            restore_owners: false,
            notes: [
                "ClickHouse has no snapshot across tables: rows written while the backup runs \
                 may be in some tables and not in others.",
                "Views, Distributed, Kafka, dictionaries and other engines that hold no data of \
                 their own are backed up as definitions only.",
                "Users, grants and settings profiles are not part of the backup.",
                "A data-only restore runs the materialized views of the database it loads into.",
            ]
            .map(str::to_owned)
            .into(),
        }
    }

    fn is_system_database(&self, database: &str) -> bool {
        SYSTEM.contains(&database)
    }

    async fn check_restore(
        &self,
        access: &ServerAccess,
        format: &str,
    ) -> Result<ServerInfo, BackupError> {
        if format != FORMAT {
            return Err(BackupError::Unsupported(format!(
                "ClickHouse cannot restore the `{format}` format"
            )));
        }
        version(&connect(access)?).await
    }

    async fn tables(
        &self,
        access: &ServerAccess,
        database: &str,
    ) -> Result<Vec<TableName>, BackupError> {
        let (objects, _) = objects(&connect(access)?, database).await?;
        Ok(objects
            .into_iter()
            .map(|o| TableName::new(database, o.name))
            .collect())
    }

    async fn is_empty(
        &self,
        access: &ServerAccess,
        database: &str,
    ) -> Result<Option<bool>, BackupError> {
        let client = connect(access)?;
        if !exists(&client, database).await? {
            return Ok(None);
        }
        let objects = count(
            &client,
            "SELECT toString(count()) FROM system.tables WHERE database = ?",
            database,
        )
        .await?;
        Ok(Some(objects == 0))
    }

    async fn has_rows(
        &self,
        access: &ServerAccess,
        database: &str,
        tables: &[TableName],
    ) -> Result<bool, BackupError> {
        let client = connect(access)?;
        let (objects, _) = objects(&client, database).await?;
        for object in objects {
            if !holds_data(&object.engine)
                || (!tables.is_empty() && !tables.iter().any(|t| t.name == object.name))
            {
                continue;
            }
            let found = fetch(
                &client,
                &format!(
                    "SELECT 1 FROM {}.{} LIMIT 1",
                    quote(database).replace('?', "??"),
                    quote(&object.name).replace('?', "??")
                ),
                None,
            )
            .await?;
            if !found.is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn create_database(
        &self,
        access: &ServerAccess,
        database: &str,
        _manifest: &Manifest,
    ) -> Result<(), BackupError> {
        run(
            &connect(access)?,
            &format!("CREATE DATABASE {}", quote(database)),
        )
        .await
    }

    async fn recreate_database(
        &self,
        access: &ServerAccess,
        database: &str,
        manifest: &Manifest,
    ) -> Result<(), BackupError> {
        run(
            &connect(access)?,
            &format!("DROP DATABASE {} SYNC", quote(database)),
        )
        .await?;
        self.create_database(access, database, manifest).await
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
        if format != FORMAT {
            return Err(BackupError::Unsupported(format!(
                "ClickHouse cannot write the `{format}` format"
            )));
        }
        let client = connect(access)?;
        let server = version(&client).await?;
        if !exists(&client, database).await? {
            return Err(BackupError::Db(DbError::Query(format!(
                "there is no database {}",
                quote(database)
            ))));
        }
        let (mut objects, inner) = objects(&client, database).await?;
        if !tables.is_empty() {
            for table in tables {
                if !objects.iter().any(|o| o.name == table.name) {
                    return Err(BackupError::Db(DbError::Query(format!(
                        "there is no table {}",
                        quote(&table.name)
                    ))));
                }
            }
            objects.retain(|o| tables.iter().any(|t| t.name == o.name));
        }
        let columns = columns(&client, database).await?;
        let mut warnings = Vec::new();
        let names: Vec<&str> = objects.iter().map(|o| o.name.as_str()).collect();
        let nodes: Vec<order::Node> = objects
            .iter()
            .map(|o| {
                let kind = o.kind(&inner);
                let mut needs = sql::references(&o.create, database, &names);
                needs.extend(o.loading.iter().cloned());
                order::Node {
                    name: o.name.clone(),
                    kind,
                    data: o.has_data(kind),
                    needs,
                }
            })
            .collect();

        archive::start(out).await?;
        for at in order::sorted(&nodes) {
            let (object, node) = (&objects[at], &nodes[at]);
            let data = node.data && content != BackupContent::SchemaOnly;
            if content == BackupContent::DataOnly && !data {
                continue;
            }
            if object.create.contains("'[HIDDEN]'") {
                warnings.push(format!(
                    "The definition of `{}` holds a password that the server does not reveal: \
                     set it again after restoring.",
                    object.name
                ));
            }
            if object.engine == "Set" {
                warnings.push(format!(
                    "`{}` is a Set table: what is in it cannot be read back and is not in the \
                     backup.",
                    object.name
                ));
            }
            let header = Header {
                name: object.name.clone(),
                kind: node.kind,
                create: object.create.clone(),
                columns: if data {
                    columns.get(&object.name).cloned().unwrap_or_default()
                } else {
                    Vec::new()
                },
            };
            archive::object(out, &header).await?;
            if !header.columns.is_empty() {
                copy_out(&client, database, &header, out, cancel).await?;
            }
        }
        archive::finish(out).await?;
        Ok(BackupSummary {
            server,
            tool_version: None,
            properties: BTreeMap::new(),
            warnings,
        })
    }

    async fn restore(
        &self,
        access: &ServerAccess,
        database: &str,
        spec: RestoreSpec<'_>,
        input: &mut dyn ByteSource,
        cancel: &dyn Cancellation,
    ) -> Result<(), BackupError> {
        let client = connect(access)?;
        let from = &spec.manifest.database;
        let data_only = spec.manifest.content == BackupContent::DataOnly;
        let mut reader = Reader::new(input).await?;
        while let Some(header) = reader.object().await? {
            if cancel.is_cancelled() {
                return Err(BackupError::Cancelled);
            }
            if !data_only {
                let create = rename_database(&header.create, from, database);
                unless_cancelled(cancel, run(&client, &create)).await??;
            }
            if header.columns.is_empty() {
                continue;
            }
            // Loading into the tables a view reads from fills the view again.
            if data_only && header.kind == ObjectKind::MaterializedView {
                skip(&mut reader).await?;
            } else {
                copy_in(&client, database, &header, &mut reader, cancel).await?;
            }
        }
        Ok(())
    }
}
