//! Backups with `pg_dump`, restored with `pg_restore` (custom format) or `psql` (plain SQL).
//!
//! A plain dump is SQL that `psql` also searches for its own commands (`\!` runs a program), so
//! it is restored in `psql`'s restricted mode, in one transaction that only Fathom commits.

mod plain;

use std::sync::Arc;

use async_trait::async_trait;
use domain::{
    BackupCapabilities, BackupContent, ConnectionProfile, DriverKind, DumpFormat, Manifest,
    TableName,
};
use ports::{
    BackupEngine, BackupError, BackupSummary, ByteSink, ByteSource, Cancellation, DbError,
    RestoreSpec, ServerAccess, ServerInfo, ToolError, ToolInvocation, ToolRunner, Tools,
};
use sqlx::postgres::{PgConnectOptions, PgConnection};
use sqlx::{AssertSqlSafe, ConnectOptions, Connection, Row};

use crate::driver::options;
use crate::errors::{map_connect_error, map_error};
use plain::Restricted;

const CUSTOM: &str = "pg-custom";
const PLAIN: &str = "pg-plain";
const ENGINE: &str = "postgres";
/// The server's own; `postgres` is what Fathom connects to when it manages databases.
const SYSTEM: [&str; 3] = ["postgres", "template0", "template1"];
const USER_SCHEMA: &str = "n.nspname NOT IN ('pg_catalog', 'information_schema')
    AND n.nspname NOT LIKE 'pg\\_toast%' AND n.nspname NOT LIKE 'pg\\_temp\\_%'";

pub struct PostgresBackup {
    runner: Arc<dyn ToolRunner>,
    tools: Tools,
}

fn db(e: sqlx::Error) -> BackupError {
    BackupError::Db(map_error(e))
}

fn quote(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}

fn literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// A value of a libpq connection string.
fn conninfo_value(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// Everything about the server except the password, as one `--dbname` value: so a database
/// called `--foo` or `host=x` is only ever a name.
fn conninfo(profile: &ConnectionProfile, database: &str) -> String {
    let mut parts = vec![
        ("host", profile.host.clone()),
        ("port", profile.port.unwrap_or(5432).to_string()),
        ("user", profile.username.clone()),
        ("dbname", database.to_owned()),
        ("connect_timeout", "10".to_owned()),
        ("application_name", "fathom".to_owned()),
    ];
    for key in ["sslmode", "sslrootcert", "sslcert", "sslkey"] {
        if let Some(value) = profile.options.get(key).map(|v| v.trim())
            && !value.is_empty()
        {
            parts.push((key, value.to_owned()));
        }
    }
    parts
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| format!("{k}={}", conninfo_value(&v)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A path under which there can be nothing.
const NOWHERE: &str = "/dev/null/none";

/// Keeps libpq from everything of the user it runs as that the connection does not name: the
/// files in `~/.postgresql`, the password and service files, the variables that stand for
/// connection settings, and a Kerberos ticket. What the connection string names still wins.
fn isolate(invocation: &mut ToolInvocation, profile: &ConnectionProfile) {
    let named = |key: &str| {
        profile
            .options
            .get(key)
            .is_some_and(|v| !v.trim().is_empty())
    };
    invocation.unset.extend(
        [
            "PGSSLMODE",
            "PGSSLNEGOTIATION",
            "PGREQUIRESSL",
            "PGCHANNELBINDING",
            "PGREQUIREAUTH",
            "PGOPTIONS",
            "PGTARGETSESSIONATTRS",
        ]
        .map(str::to_owned),
    );
    let mut env: Vec<(&str, String)> = [
        "PGPASSFILE",
        "PGSERVICEFILE",
        "PGSYSCONFDIR",
        "PGSSLCERT",
        "PGSSLKEY",
        "PGSSLCRL",
        "PGSSLCRLDIR",
        "KRB5_CLIENT_KTNAME",
    ]
    .map(|name| (name, NOWHERE.to_owned()))
    .into();
    env.push(("KRB5CCNAME", format!("FILE:{NOWHERE}")));
    env.push(("PGGSSENCMODE", "disable".into()));
    // Checking the host name without a CA of its own means the system's roots, which is what
    // the session itself trusts.
    let verify_full = profile.options.get("sslmode").map(|m| m.trim()) == Some("verify-full");
    let roots = if verify_full { "system" } else { NOWHERE };
    env.push(("PGSSLROOTCERT", roots.into()));
    // libpq 16 and newer; older ones ignore it and find no certificate at `PGSSLCERT`.
    if !named("sslcert") {
        env.push(("PGSSLCERTMODE", "disable".into()));
    }
    invocation
        .env
        .extend(env.into_iter().map(|(k, v)| (k.to_owned(), v)));
}

/// The version number in what `--version` prints ("pg_dump (PostgreSQL) 18.1 (Debian ...)").
fn tool_version(output: &str) -> Option<(u32, u32)> {
    let word = output
        .split_whitespace()
        .find(|w| w.starts_with(|c: char| c.is_ascii_digit()))?;
    let mut numbers = word
        .split(|c: char| !c.is_ascii_digit())
        .map(str::parse::<u32>);
    let major = numbers.next()?.ok()?;
    let minor = numbers.next().and_then(Result::ok).unwrap_or(0);
    Some((major, minor))
}

/// `psql` has had `\restrict` since these releases.
fn can_restrict((major, minor): (u32, u32)) -> bool {
    let first = match major {
        13 => 22,
        14 => 19,
        15 => 14,
        16 => 10,
        17 => 6,
        m => return m >= 18,
    };
    minor >= first
}

struct Server {
    major: u32,
    version: String,
}

impl Server {
    fn info(&self) -> ServerInfo {
        ServerInfo {
            engine: ENGINE.into(),
            version: self.version.clone(),
        }
    }
}

impl PostgresBackup {
    pub fn new(runner: Arc<dyn ToolRunner>, tools: Tools) -> Self {
        Self { runner, tools }
    }

    fn options(
        &self,
        access: &ServerAccess,
        database: &str,
    ) -> Result<PgConnectOptions, BackupError> {
        Ok(options(&access.profile, access.password.as_ref())?.database(database))
    }

    async fn connect(
        &self,
        access: &ServerAccess,
        database: &str,
    ) -> Result<PgConnection, BackupError> {
        self.options(access, database)?
            .connect()
            .await
            .map_err(|e| BackupError::Db(map_connect_error(e)))
    }

    /// A connection for managing databases: not to the one being managed.
    async fn maintenance(&self, access: &ServerAccess) -> Result<PgConnection, BackupError> {
        let profile = access.profile.database.as_deref();
        let mut first = None;
        for database in ["postgres", "template1"].into_iter().chain(profile) {
            match self.connect(access, database).await {
                Ok(conn) => return Ok(conn),
                Err(e @ BackupError::Db(DbError::Authentication)) => return Err(e),
                Err(e) => first = first.or(Some(e)),
            }
        }
        Err(first.unwrap_or(BackupError::Db(DbError::Connection(
            "no database to connect to".into(),
        ))))
    }

    async fn server(conn: &mut PgConnection) -> Result<Server, BackupError> {
        let row = sqlx::query(
            "SELECT current_setting('server_version'),
                    current_setting('server_version_num')::int4",
        )
        .fetch_one(conn)
        .await
        .map_err(db)?;
        let version: String = row.try_get(0).map_err(db)?;
        let number: i32 = row.try_get(1).map_err(db)?;
        Ok(Server {
            major: u32::try_from(number / 10_000).unwrap_or(0),
            version: version
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_owned(),
        })
    }

    async fn exists(conn: &mut PgConnection, database: &str) -> Result<bool, BackupError> {
        sqlx::query("SELECT EXISTS (SELECT 1 FROM pg_database WHERE datname = $1)")
            .bind(database)
            .fetch_one(conn)
            .await
            .map_err(db)?
            .try_get(0)
            .map_err(db)
    }

    /// The tool, checked to be there and no older than the server.
    async fn tool(
        &self,
        name: &str,
        server: &Server,
    ) -> Result<(ToolInvocation, String), BackupError> {
        let command = self.tools.command(name, name);
        let answer = self
            .runner
            .output(ToolInvocation::new(
                command.clone(),
                vec!["--version".into()],
            ))
            .await?;
        let unsuitable = |why: String| {
            BackupError::Tool(ToolError::Unsuitable(format!(
                "{why} Install the client tools of PostgreSQL {} or newer, or set `{name}` under \
                 [backup.tools] in fathom.toml.",
                server.major
            )))
        };
        let version = tool_version(&answer)
            .ok_or_else(|| unsuitable(format!("`{name} --version` did not say its version.")))?;
        if name == "psql" {
            if !can_restrict(version) {
                return Err(unsuitable(format!(
                    "psql {}.{} cannot restore a plain dump safely (it has no `\\restrict`; \
                     13.22, 14.19, 15.14, 16.10, 17.6 and 18 do).",
                    version.0, version.1
                )));
            }
        } else if version.0 < server.major {
            return Err(unsuitable(format!(
                "{name} {}.{} is older than the server ({}).",
                version.0, version.1, server.version
            )));
        }
        let shown = format!("{name} {}.{}", version.0, version.1);
        Ok((ToolInvocation::new(command, Vec::new()), shown))
    }

    /// The arguments and environment every tool run needs.
    fn connected(
        mut invocation: ToolInvocation,
        access: &ServerAccess,
        database: &str,
    ) -> ToolInvocation {
        invocation.args.push("--no-password".into());
        invocation
            .args
            .push(format!("--dbname={}", conninfo(&access.profile, database)));
        // Nothing inherited may point the tool at another server or hand it another password.
        invocation.unset = ["PGPASSWORD", "PGHOSTADDR", "PGSERVICE"]
            .map(str::to_owned)
            .into();
        if let Some(password) = &access.password {
            invocation
                .secrets
                .push(("PGPASSWORD".into(), password.clone()));
        }
        if access.isolated {
            isolate(&mut invocation, &access.profile);
        }
        invocation
    }

    /// The chosen tables, and for partitioned ones their partitions, which hold the rows.
    async fn with_partitions(
        conn: &mut PgConnection,
        tables: &[TableName],
    ) -> Result<Vec<TableName>, BackupError> {
        let mut all = Vec::new();
        for table in tables {
            let rows = sqlx::query(
                "WITH RECURSIVE tree(oid) AS (
                     SELECT c.oid FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
                     WHERE n.nspname = $1 AND c.relname = $2
                   UNION
                     SELECT i.inhrelid FROM pg_inherits i JOIN tree t ON i.inhparent = t.oid
                     JOIN pg_class child ON child.oid = i.inhrelid WHERE child.relispartition
                 )
                 SELECT n.nspname::text, c.relname::text FROM tree
                 JOIN pg_class c ON c.oid = tree.oid JOIN pg_namespace n ON n.oid = c.relnamespace",
            )
            .bind(&table.schema)
            .bind(&table.name)
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?;
            if rows.is_empty() {
                return Err(BackupError::Db(DbError::Query(format!(
                    "there is no table {}.{}",
                    quote(&table.schema),
                    quote(&table.name)
                ))));
            }
            for row in rows {
                all.push(TableName {
                    schema: row.try_get(0).map_err(db)?,
                    name: row.try_get(1).map_err(db)?,
                });
            }
        }
        all.sort();
        all.dedup();
        Ok(all)
    }

    async fn run_sql(conn: &mut PgConnection, sql: String) -> Result<(), BackupError> {
        sqlx::raw_sql(AssertSqlSafe(sql))
            .execute(conn)
            .await
            .map_err(db)?;
        Ok(())
    }

    /// `CREATE DATABASE` from an untouched template, with the backup's encoding.
    async fn create(
        conn: &mut PgConnection,
        database: &str,
        owner: Option<&str>,
        encoding: Option<&str>,
        collation: Option<(&str, &str)>,
    ) -> Result<(), BackupError> {
        let mut sql = format!("CREATE DATABASE {} TEMPLATE template0", quote(database));
        if let Some(owner) = owner {
            sql.push_str(&format!(" OWNER {}", quote(owner)));
        }
        if let Some(encoding) = encoding {
            sql.push_str(&format!(" ENCODING {}", literal(encoding)));
        }
        if let Some((collate, ctype)) = collation {
            sql.push_str(&format!(
                " LC_COLLATE {} LC_CTYPE {}",
                literal(collate),
                literal(ctype)
            ));
        }
        match Self::run_sql(conn, sql.clone()).await {
            Ok(()) => Ok(()),
            // The server's locale does not go with that encoding.
            Err(_) if encoding.is_some() && collation.is_none() => {
                sql.push_str(" LC_COLLATE 'C' LC_CTYPE 'C'");
                Self::run_sql(conn, sql).await
            }
            Err(e) => Err(e),
        }
    }
}

#[async_trait]
impl BackupEngine for PostgresBackup {
    fn kind(&self) -> DriverKind {
        DriverKind::new(ENGINE)
    }

    fn capabilities(&self) -> BackupCapabilities {
        BackupCapabilities {
            contents: BackupContent::ALL.into(),
            choose_tables: true,
            formats: vec![
                DumpFormat::new(CUSTOM, "pg_dump custom format", "dump.pgdump", false),
                DumpFormat::new(PLAIN, "Plain SQL", "dump.sql", false),
            ],
            restore_owners: true,
            notes: [
                "Roles and tablespaces belong to the server and are not part of the backup.",
                "Owners and privileges are not restored unless you ask; a plain SQL backup does \
                 not hold them.",
                "Chosen tables come without the types, functions and other objects they use.",
                "A data-only restore runs the triggers of the database it loads into, unless a \
                 superuser restores the custom format.",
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
        let mut conn = self.maintenance(access).await?;
        let server = Self::server(&mut conn).await?;
        let tool = match format {
            CUSTOM => "pg_restore",
            PLAIN => "psql",
            other => {
                return Err(BackupError::Unsupported(format!(
                    "PostgreSQL cannot restore the `{other}` format"
                )));
            }
        };
        self.tool(tool, &server).await?;
        Ok(server.info())
    }

    async fn tables(
        &self,
        access: &ServerAccess,
        database: &str,
    ) -> Result<Vec<TableName>, BackupError> {
        let mut conn = self.connect(access, database).await?;
        let rows = sqlx::query(AssertSqlSafe(format!(
            "SELECT n.nspname::text, c.relname::text
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
             WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f') AND NOT c.relispartition
               AND {USER_SCHEMA}
             ORDER BY 1, 2"
        )))
        .fetch_all(&mut conn)
        .await
        .map_err(db)?;
        rows.iter()
            .map(|r| {
                Ok(TableName {
                    schema: r.try_get(0).map_err(db)?,
                    name: r.try_get(1).map_err(db)?,
                })
            })
            .collect()
    }

    async fn is_empty(
        &self,
        access: &ServerAccess,
        database: &str,
    ) -> Result<Option<bool>, BackupError> {
        let mut conn = self.maintenance(access).await?;
        if !Self::exists(&mut conn, database).await? {
            return Ok(None);
        }
        let mut conn = self.connect(access, database).await?;
        let used: bool = sqlx::query(AssertSqlSafe(format!(
            "SELECT EXISTS (
                 SELECT 1 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
                 WHERE {USER_SCHEMA}
                 UNION ALL
                 SELECT 1 FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
                 WHERE {USER_SCHEMA}
                 UNION ALL
                 SELECT 1 FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace
                 WHERE t.typtype IN ('d', 'e', 'r') AND {USER_SCHEMA}
                 UNION ALL
                 SELECT 1 FROM pg_namespace n WHERE {USER_SCHEMA} AND n.nspname <> 'public'
                 UNION ALL
                 SELECT 1 FROM pg_largeobject_metadata
             )"
        )))
        .fetch_one(&mut conn)
        .await
        .map_err(db)?
        .try_get(0)
        .map_err(db)?;
        Ok(Some(!used))
    }

    async fn has_rows(
        &self,
        access: &ServerAccess,
        database: &str,
        tables: &[TableName],
    ) -> Result<bool, BackupError> {
        let all;
        let tables = if tables.is_empty() {
            all = self.tables(access, database).await?;
            &all
        } else {
            tables
        };
        let mut conn = self.connect(access, database).await?;
        for table in tables {
            let name = format!("{}.{}", quote(&table.schema), quote(&table.name));
            // Only ordinary and partitioned tables are loaded into.
            let loaded: bool = sqlx::query(
                "SELECT EXISTS (SELECT 1 FROM pg_class WHERE oid = to_regclass($1)
                                AND relkind IN ('r', 'p'))",
            )
            .bind(&name)
            .fetch_one(&mut conn)
            .await
            .map_err(db)?
            .try_get(0)
            .map_err(db)?;
            if !loaded {
                continue;
            }
            let rows: bool = sqlx::query(AssertSqlSafe(format!(
                "SELECT EXISTS (SELECT 1 FROM {name})"
            )))
            .fetch_one(&mut conn)
            .await
            .map_err(db)?
            .try_get(0)
            .map_err(db)?;
            if rows {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn create_database(
        &self,
        access: &ServerAccess,
        database: &str,
        manifest: &Manifest,
    ) -> Result<(), BackupError> {
        let mut conn = self.maintenance(access).await?;
        let encoding = manifest.properties.get("encoding").map(String::as_str);
        Self::create(&mut conn, database, None, encoding, None).await
    }

    async fn recreate_database(
        &self,
        access: &ServerAccess,
        database: &str,
        _manifest: &Manifest,
    ) -> Result<(), BackupError> {
        let mut conn = self.maintenance(access).await?;
        // The new one gets what the old one had.
        let row = sqlx::query(
            "SELECT pg_get_userbyid(datdba)::text, pg_encoding_to_char(encoding)::text,
                    datcollate::text, datctype::text
             FROM pg_database WHERE datname = $1",
        )
        .bind(database)
        .fetch_one(&mut conn)
        .await
        .map_err(db)?;
        let owner: String = row.try_get(0).map_err(db)?;
        let encoding: String = row.try_get(1).map_err(db)?;
        let collate: String = row.try_get(2).map_err(db)?;
        let ctype: String = row.try_get(3).map_err(db)?;
        Self::run_sql(
            &mut conn,
            format!("DROP DATABASE {} WITH (FORCE)", quote(database)),
        )
        .await?;
        Self::create(
            &mut conn,
            database,
            Some(&owner),
            Some(&encoding),
            Some((&collate, &ctype)),
        )
        .await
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
        let mut conn = self.connect(access, database).await?;
        let server = Self::server(&mut conn).await?;
        let (tool, tool_version) = self.tool("pg_dump", &server).await?;
        let encoding: String = sqlx::query(
            "SELECT pg_encoding_to_char(encoding)::text FROM pg_database
             WHERE datname = current_database()",
        )
        .fetch_one(&mut conn)
        .await
        .map_err(db)?
        .try_get(0)
        .map_err(db)?;

        let mut invocation = Self::connected(tool, access, database);
        let args = &mut invocation.args;
        match format {
            CUSTOM => args.push("--format=custom".into()),
            PLAIN => {
                args.extend(["--format=plain", "--no-owner", "--no-privileges"].map(str::to_owned))
            }
            other => {
                return Err(BackupError::Unsupported(format!(
                    "PostgreSQL cannot write the `{other}` format"
                )));
            }
        }
        match content {
            BackupContent::Full => {}
            BackupContent::SchemaOnly => args.push("--schema-only".into()),
            BackupContent::DataOnly => args.push("--data-only".into()),
        }
        if !tables.is_empty() {
            args.push("--strict-names".into());
            for table in Self::with_partitions(&mut conn, tables).await? {
                // Quoted, so the name is taken literally and not as a pattern.
                args.push(format!(
                    "--table={}.{}",
                    quote(&table.schema),
                    quote(&table.name)
                ));
            }
        }
        conn.close().await.map_err(db)?;
        self.runner.run(invocation, None, Some(out), cancel).await?;
        Ok(BackupSummary {
            server: server.info(),
            tool_version: Some(tool_version),
            properties: [("encoding".to_owned(), encoding)].into(),
            warnings: Vec::new(),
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
        let mut conn = self.connect(access, database).await?;
        let server = Self::server(&mut conn).await?;
        // A dump of chosen tables does not create the schemas they are in.
        if spec.manifest.content != BackupContent::DataOnly {
            let mut schemas: Vec<&str> = spec
                .manifest
                .tables
                .iter()
                .map(|t| t.schema.as_str())
                .filter(|s| *s != "public")
                .collect();
            schemas.sort_unstable();
            schemas.dedup();
            for schema in schemas {
                Self::run_sql(
                    &mut conn,
                    format!("CREATE SCHEMA IF NOT EXISTS {}", quote(schema)),
                )
                .await?;
            }
        }
        // Loading data only must not fire the triggers that wrote some of it the first time.
        // Only a superuser may switch them off.
        let superuser: bool = sqlx::query("SELECT current_setting('is_superuser') = 'on'")
            .fetch_one(&mut conn)
            .await
            .map_err(db)?
            .try_get(0)
            .map_err(db)?;
        let disable_triggers = superuser && spec.manifest.content == BackupContent::DataOnly;
        conn.close().await.map_err(db)?;

        match spec.manifest.dump_format.as_str() {
            CUSTOM => {
                let (tool, _) = self.tool("pg_restore", &server).await?;
                let mut invocation = Self::connected(tool, access, database);
                invocation
                    .args
                    .extend(["--exit-on-error", "--single-transaction"].map(str::to_owned));
                if disable_triggers {
                    invocation.args.push("--disable-triggers".into());
                }
                if !spec.owners {
                    invocation
                        .args
                        .extend(["--no-owner", "--no-privileges"].map(str::to_owned));
                }
                self.runner.run(invocation, Some(input), None, cancel).await
            }
            PLAIN => {
                let (tool, _) = self.tool("psql", &server).await?;
                let mut invocation = Self::connected(tool, access, database);
                invocation.args.extend(
                    [
                        "--no-psqlrc",
                        "--quiet",
                        "--set=ON_ERROR_STOP=1",
                        "--file=-",
                    ]
                    .map(str::to_owned),
                );
                let mut restricted =
                    Restricted::new(input, &uuid::Uuid::new_v4().simple().to_string());
                self.runner
                    .run(invocation, Some(&mut restricted), None, cancel)
                    .await
            }
            other => Err(BackupError::Unsupported(format!(
                "PostgreSQL cannot restore the `{other}` format"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use domain::DriverKind;

    use super::*;

    #[test]
    fn names_in_a_connection_string_are_only_names() {
        let mut p = ConnectionProfile::new("p", DriverKind::new("postgres"), "db.local");
        p.username = "o'hara".into();
        p.options.insert("sslmode".into(), "require".into());
        let info = conninfo(&p, "--foo' host=evil \\");
        assert!(info.contains("user='o\\'hara'"), "{info}");
        assert!(info.contains("dbname='--foo\\' host=evil \\\\'"), "{info}");
        assert!(info.contains("sslmode='require'"), "{info}");
        assert!(!info.contains("password"));
    }

    #[test]
    fn versions_are_read_from_what_the_tools_print() {
        for (text, version) in [
            (
                "pg_dump (PostgreSQL) 18.1 (Debian 18.1-1.pgdg13+2)",
                Some((18, 1)),
            ),
            ("psql (PostgreSQL) 16.10", Some((16, 10))),
            ("pg_restore (PostgreSQL) 17beta1", Some((17, 0))),
            ("nonsense", None),
        ] {
            assert_eq!(tool_version(text), version, "{text}");
        }
        assert!(can_restrict((18, 0)) && can_restrict((16, 10)) && can_restrict((13, 22)));
        assert!(!can_restrict((16, 9)) && !can_restrict((12, 30)));
    }

    fn given(options: &[(&str, &str)], isolated: bool) -> ToolInvocation {
        let mut profile = ConnectionProfile::new("p", DriverKind::new("postgres"), "db.local");
        for (k, v) in options {
            profile.options.insert((*k).into(), (*v).into());
        }
        let access = ServerAccess {
            profile,
            password: None,
            isolated,
        };
        let tool = ToolInvocation::new(ports::ToolCommand::new("pg_dump"), Vec::new());
        PostgresBackup::connected(tool, &access, "d")
    }

    fn env<'a>(tool: &'a ToolInvocation, name: &str) -> Option<&'a str> {
        tool.env
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn on_a_server_the_tools_get_nothing_of_the_user_they_run_as() {
        let tool = given(&[], true);
        for name in [
            "PGPASSFILE",
            "PGSERVICEFILE",
            "PGSYSCONFDIR",
            "PGSSLCERT",
            "PGSSLKEY",
            "PGSSLROOTCERT",
            "PGSSLCRL",
            "PGSSLCRLDIR",
            "KRB5_CLIENT_KTNAME",
        ] {
            assert_eq!(env(&tool, name), Some(NOWHERE), "{name}");
        }
        assert_eq!(env(&tool, "PGSSLCERTMODE"), Some("disable"));
        assert_eq!(env(&tool, "PGGSSENCMODE"), Some("disable"));
        assert_eq!(env(&tool, "KRB5CCNAME"), Some("FILE:/dev/null/none"));
        for name in [
            "PGSERVICE",
            "PGSSLMODE",
            "PGHOSTADDR",
            "PGPASSWORD",
            "PGOPTIONS",
        ] {
            assert!(tool.unset.iter().any(|u| u == name), "{name}");
        }
        assert!(tool.secrets.is_empty());

        // What the connection names goes in the connection string, which wins.
        let tool = given(&[("sslcert", "/c.pem"), ("sslmode", "verify-full")], true);
        assert_eq!(env(&tool, "PGSSLCERTMODE"), None);
        assert_eq!(env(&tool, "PGSSLROOTCERT"), Some("system"));
        assert!(tool.args.iter().any(|a| a.contains("sslcert='/c.pem'")));
    }

    #[test]
    fn on_the_desktop_the_tools_keep_the_users_own_files() {
        let tool = given(&[], false);
        assert!(tool.env.is_empty(), "{:?}", tool.env);
        assert!(!tool.unset.iter().any(|u| u == "PGSSLMODE"));
    }
}
