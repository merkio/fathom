//! Backups of MySQL and MariaDB with `mysqldump` or `mariadb-dump` (to match the server),
//! restored with `mysql` or `mariadb`.
//!
//! The client reads commands of its own in a script (`\!` and `system` run programs, `source`
//! reads files), so it always runs in binary mode, which turns them off, with MariaDB's sandbox
//! and without `LOAD DATA LOCAL`.

mod without_use;

use std::sync::Arc;

use async_trait::async_trait;
use domain::{
    BackupCapabilities, BackupContent, ConnectionProfile, DriverKind, DumpFormat, Manifest,
    TableName,
};
use ports::{
    BackupEngine, BackupError, BackupSummary, ByteSink, ByteSource, Cancellation, Compatibility,
    RestoreSpec, ServerAccess, ServerInfo, ToolCommand, ToolError, ToolInvocation, ToolRunner,
    Tools,
};
use sqlx::mysql::MySqlConnection;
use sqlx::{AssertSqlSafe, Connection, Executor, Row};

use crate::driver::options;
use crate::errors::{map_connect_error, map_error};
use without_use::WithoutUse;

const FORMAT: &str = "mysql-sql";
const MYSQL: &str = "mysql";
const MARIADB: &str = "mariadb";
const SYSTEM: [&str; 4] = ["mysql", "information_schema", "performance_schema", "sys"];
/// Dropping a database waits for whoever uses its tables; not for ever.
const LOCK_WAIT_SECONDS: u32 = 60;

pub struct MySqlBackup {
    runner: Arc<dyn ToolRunner>,
    tools: Tools,
}

fn db(e: sqlx::Error) -> BackupError {
    BackupError::Db(map_error(e))
}

fn quote(identifier: &str) -> String {
    format!("`{}`", identifier.replace('`', "``"))
}

/// A character set or collation name, as it may stand in a statement.
fn is_word(value: &str) -> bool {
    !value.is_empty() && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The version in what `--version` prints. The client version of MariaDB tools is not the one
/// that counts: "mariadb-dump from 11.8.2-MariaDB, client 10.20 ...", "mysqldump Ver 10.19
/// Distrib 10.11.6-MariaDB", "mysqldump  Ver 8.4.3 for Linux".
fn tool_version(output: &str) -> Option<(u32, u32)> {
    let words: Vec<&str> = output.split_whitespace().collect();
    let after = |marker: &str| {
        words
            .iter()
            .position(|w| *w == marker)
            .and_then(|i| words.get(i + 1))
    };
    let word = after("Distrib")
        .or_else(|| after("from"))
        .or_else(|| after("Ver"))?;
    let mut numbers = word
        .split(|c: char| !c.is_ascii_digit())
        .map(str::parse::<u32>);
    let major = numbers.next()?.ok()?;
    let minor = numbers.next().and_then(Result::ok).unwrap_or(0);
    Some((major, minor))
}

/// The major version in "mysqldump 8.4", as [`check_version`] writes it.
fn tool_major(shown: &str) -> u32 {
    shown
        .rsplit(' ')
        .next()
        .and_then(|v| v.split('.').next())
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

struct Server {
    mariadb: bool,
    major: u32,
    version: String,
}

impl Server {
    fn parse(version: &str) -> Self {
        let mariadb = version.contains("MariaDB");
        let number = version.split('-').next().unwrap_or_default();
        Self {
            mariadb,
            major: number
                .split('.')
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0),
            version: number.to_owned(),
        }
    }

    fn engine(&self) -> &'static str {
        if self.mariadb { MARIADB } else { MYSQL }
    }

    fn info(&self) -> ServerInfo {
        ServerInfo {
            engine: self.engine().into(),
            version: self.version.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Program {
    Dump,
    Client,
}

/// Where to connect, as the tool understands it. The password goes in the environment.
fn connection_args(profile: &ConnectionProfile, mariadb: bool) -> Vec<String> {
    // `--no-defaults` must come first: no option file may change what runs.
    let mut args = vec![
        "--no-defaults".to_owned(),
        "--protocol=TCP".to_owned(),
        format!("--host={}", profile.host),
        format!("--port={}", profile.port.unwrap_or(3306)),
        format!("--user={}", profile.username),
        "--default-character-set=utf8mb4".to_owned(),
    ];
    let mode = profile
        .options
        .get("sslmode")
        .map_or("prefer", String::as_str);
    let tls: &[&str] = match (mariadb, mode) {
        (false, "disable") => &["--ssl-mode=DISABLED"],
        (false, "require") => &["--ssl-mode=REQUIRED"],
        (false, "verify-ca") => &["--ssl-mode=VERIFY_CA"],
        (false, "verify-full" | "verify-identity") => &["--ssl-mode=VERIFY_IDENTITY"],
        (false, _) => &["--ssl-mode=PREFERRED"],
        (true, "disable") => &["--skip-ssl"],
        (true, "require") => &["--ssl", "--skip-ssl-verify-server-cert"],
        (true, "verify-ca" | "verify-full" | "verify-identity") => {
            &["--ssl", "--ssl-verify-server-cert"]
        }
        (true, _) => &["--skip-ssl-verify-server-cert"],
    };
    args.extend(tls.iter().map(|a| (*a).to_owned()));
    for (key, option) in [
        ("sslrootcert", "--ssl-ca"),
        ("sslcert", "--ssl-cert"),
        ("sslkey", "--ssl-key"),
    ] {
        if let Some(path) = profile.options.get(key).map(|v| v.trim())
            && !path.is_empty()
        {
            args.push(format!("{option}={path}"));
        }
    }
    args
}

/// A path under which there can be nothing.
const NOWHERE: &str = "/dev/null/none";

/// Keeps a client from what `--no-defaults` leaves open: the login file `.mylogin.cnf`, the
/// Oracle Cloud key in `~/.oci` (which a server can ask for, through a client plugin), and a
/// Kerberos ticket. Neither client looks for TLS certificates or keys that it was not given.
fn isolate(invocation: &mut ToolInvocation) {
    // A program run directly finds everything of its user through `HOME`. A command with
    // arguments of its own (`podman run ...`) needs `HOME`, and what it starts does not see
    // the files there.
    if invocation.command.args.is_empty() {
        invocation.env.push(("HOME".into(), NOWHERE.into()));
    }
    invocation
        .unset
        .extend(["MYSQL_UNIX_PORT", "MYSQL_HOME", "MARIADB_HOME"].map(str::to_owned));
    invocation.env.extend(
        [
            ("MYSQL_TEST_LOGIN_FILE", NOWHERE.to_owned()),
            ("KRB5CCNAME", format!("FILE:{NOWHERE}")),
            ("KRB5_CLIENT_KTNAME", NOWHERE.to_owned()),
        ]
        .map(|(k, v)| (k.to_owned(), v)),
    );
}

fn invocation(command: ToolCommand, access: &ServerAccess, mariadb: bool) -> ToolInvocation {
    let mut invocation = ToolInvocation::new(command, connection_args(&access.profile, mariadb));
    invocation.unset = ["MYSQL_PWD", "MYSQL_HOST", "MYSQL_TCP_PORT"]
        .map(str::to_owned)
        .into();
    if let Some(password) = &access.password {
        invocation
            .secrets
            .push(("MYSQL_PWD".into(), password.clone()));
    }
    if access.isolated {
        isolate(&mut invocation);
    }
    invocation
}

impl MySqlBackup {
    pub fn new(runner: Arc<dyn ToolRunner>, tools: Tools) -> Self {
        Self { runner, tools }
    }

    async fn connect(&self, access: &ServerAccess) -> Result<MySqlConnection, BackupError> {
        // No database: the one worked on is always named.
        let mut profile = access.profile.clone();
        profile.database = None;
        let options = options(&profile, access.password.as_ref())?;
        sqlx::ConnectOptions::connect(&options)
            .await
            .map_err(|e| BackupError::Db(map_connect_error(e)))
    }

    async fn server(conn: &mut MySqlConnection) -> Result<Server, BackupError> {
        let version: String = sqlx::query("SELECT CAST(VERSION() AS CHAR)")
            .fetch_one(conn)
            .await
            .map_err(db)?
            .try_get(0)
            .map_err(db)?;
        Ok(Server::parse(&version))
    }

    /// The command for the server's kind of tool, checked, with what it answered to
    /// `--version`.
    async fn tool(
        &self,
        program: Program,
        server: &Server,
    ) -> Result<(ToolCommand, String), BackupError> {
        let mysql = match program {
            Program::Dump => ("mysqldump", "mysqldump"),
            Program::Client => ("mysql", "mysql"),
        };
        let candidates = if server.mariadb {
            let mariadb = match program {
                Program::Dump => ("mariadb_dump", "mariadb-dump"),
                Program::Client => ("mariadb", "mariadb"),
            };
            // MariaDB's own name first; older installations only have the MySQL one.
            if !self.tools.is_configured(mariadb.0) && self.tools.is_configured(mysql.0) {
                vec![mysql]
            } else if self.tools.is_configured(mariadb.0) {
                vec![mariadb]
            } else {
                vec![mariadb, mysql]
            }
        } else {
            vec![mysql]
        };
        let mut missing = None;
        for (key, name) in candidates {
            let command = self.tools.command(key, name);
            let question = ToolInvocation::new(command.clone(), vec!["--version".into()]);
            match self.runner.output(question).await {
                Ok(answer) => {
                    let shown = check_version(key, &answer, server)?;
                    return Ok((command, shown));
                }
                Err(e @ BackupError::Tool(ToolError::NotFound { .. })) => missing = Some(e),
                Err(e) => return Err(e),
            }
        }
        Err(missing.unwrap_or_else(|| {
            BackupError::Tool(ToolError::Unsuitable("no dump tool to run".into()))
        }))
    }

    /// The client, with the options that keep a dump from doing anything but SQL.
    async fn client(
        &self,
        access: &ServerAccess,
        server: &Server,
    ) -> Result<ToolInvocation, BackupError> {
        let (command, _) = self.tool(Program::Client, server).await?;
        let help = ToolInvocation::new(
            command.clone(),
            vec!["--no-defaults".into(), "--help".into()],
        );
        let help = self.runner.output(help).await?;
        let has = |option: &str| help.contains(option);
        let unsafe_client = |missing: &str| {
            BackupError::Tool(ToolError::Unsuitable(format!(
                "This client has no `{missing}`, so a dump could run programs through it. Use a \
                 newer {} client.",
                if server.mariadb { "MariaDB" } else { "MySQL" }
            )))
        };
        if !has("--binary-mode") {
            return Err(unsafe_client("--binary-mode"));
        }
        let mut invocation = invocation(command, access, server.mariadb);
        invocation
            .args
            .extend(["--binary-mode", "--local-infile=0"].map(str::to_owned));
        // Only this client has the option. `/dev/null`: the file must exist. `--loose-`:
        // clients older than the option only warn.
        if access.isolated && !server.mariadb {
            invocation
                .args
                .push("--loose-oci-config-file=/dev/null".into());
        }
        if server.mariadb {
            if !has("--sandbox") {
                return Err(unsafe_client("--sandbox"));
            }
            invocation.args.push("--sandbox".into());
        } else if has("--system-command") {
            invocation.args.push("--skip-system-command".into());
        }
        Ok(invocation)
    }

    async fn exists(conn: &mut MySqlConnection, database: &str) -> Result<bool, BackupError> {
        let n: i64 =
            sqlx::query("SELECT COUNT(*) FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = ?")
                .bind(database)
                .fetch_one(conn)
                .await
                .map_err(db)?
                .try_get(0)
                .map_err(db)?;
        Ok(n > 0)
    }

    async fn charset(
        conn: &mut MySqlConnection,
        database: &str,
    ) -> Result<(String, String), BackupError> {
        let row = sqlx::query(
            "SELECT CAST(DEFAULT_CHARACTER_SET_NAME AS CHAR), CAST(DEFAULT_COLLATION_NAME AS CHAR)
             FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = ?",
        )
        .bind(database)
        .fetch_optional(conn)
        .await
        .map_err(db)?
        .ok_or_else(|| {
            BackupError::Db(ports::DbError::Query(format!(
                "there is no database {}",
                quote(database)
            )))
        })?;
        Ok((row.try_get(0).map_err(db)?, row.try_get(1).map_err(db)?))
    }

    /// The procedures, functions or events of a database as statements the client runs.
    async fn stored(
        &self,
        access: &ServerAccess,
        database: &str,
        kind: &str,
    ) -> Result<String, BackupError> {
        let mut conn = self.connect(access).await?;
        let list = if kind == "EVENT" {
            "SELECT CAST(EVENT_NAME AS CHAR) FROM information_schema.EVENTS
             WHERE EVENT_SCHEMA = ? AND ? = 'EVENT' ORDER BY 1"
        } else {
            "SELECT CAST(ROUTINE_NAME AS CHAR) FROM information_schema.ROUTINES
             WHERE ROUTINE_SCHEMA = ? AND ROUTINE_TYPE = ? ORDER BY 1"
        };
        let rows = sqlx::query(list)
            .bind(database)
            .bind(kind)
            .fetch_all(&mut conn)
            .await
            .map_err(db)?;
        let column = match kind {
            "PROCEDURE" => "Create Procedure",
            "FUNCTION" => "Create Function",
            _ => "Create Event",
        };
        let mut out = String::new();
        for row in rows {
            let name: String = row.try_get(0).map_err(db)?;
            let show = sqlx::raw_sql(AssertSqlSafe(format!(
                "SHOW CREATE {kind} {}.{}",
                quote(database),
                quote(&name)
            )));
            let shown = conn.fetch_one(show).await.map_err(db)?;
            let text = |column: &str| -> Result<String, BackupError> {
                let bytes: Vec<u8> = shown.try_get_unchecked(column).map_err(db)?;
                String::from_utf8(bytes).map_err(|e| BackupError::Io(e.to_string()))
            };
            let mode = text("sql_mode")?.replace('\'', "");
            out.push_str(&format!("SET sql_mode = '{mode}';\n"));
            if kind == "EVENT" {
                let zone = text("time_zone")?.replace('\'', "");
                out.push_str(&format!("SET time_zone = '{zone}';\n"));
            }
            out.push_str(&format!(
                "DELIMITER $fathom$\n{} $fathom$\nDELIMITER ;\n",
                text(column)?
            ));
        }
        Ok(out)
    }

    async fn run_sql(conn: &mut MySqlConnection, sql: String) -> Result<(), BackupError> {
        conn.execute(sqlx::raw_sql(AssertSqlSafe(sql)))
            .await
            .map_err(db)?;
        Ok(())
    }

    async fn create(
        conn: &mut MySqlConnection,
        database: &str,
        charset: Option<&str>,
        collation: Option<&str>,
    ) -> Result<(), BackupError> {
        let mut sql = format!("CREATE DATABASE {}", quote(database));
        if let Some(charset) = charset.filter(|v| is_word(v)) {
            sql.push_str(&format!(" CHARACTER SET {charset}"));
        }
        if let Some(collation) = collation.filter(|v| is_word(v)) {
            sql.push_str(&format!(" COLLATE {collation}"));
        }
        Self::run_sql(conn, sql).await
    }
}

/// The tool must be of the server's kind and not older than it.
fn check_version(key: &str, answer: &str, server: &Server) -> Result<String, BackupError> {
    let kind = if server.mariadb { "MariaDB" } else { "MySQL" };
    let unsuitable = |why: String| {
        BackupError::Tool(ToolError::Unsuitable(format!(
            "{why} Install the client tools of {kind} {} or newer, or set `{key}` under \
             [backup.tools] in fathom.toml.",
            server.major
        )))
    };
    if answer.contains("MariaDB") != server.mariadb {
        return Err(unsuitable(format!(
            "`{key}` is not a {kind} tool, but the server is {kind}."
        )));
    }
    let version = tool_version(answer)
        .ok_or_else(|| unsuitable(format!("`{key} --version` did not say its version.")))?;
    if version.0 < server.major {
        return Err(unsuitable(format!(
            "`{key}` {}.{} is older than the server ({}).",
            version.0, version.1, server.version
        )));
    }
    Ok(format!("{key} {}.{}", version.0, version.1))
}

#[async_trait]
impl BackupEngine for MySqlBackup {
    fn kind(&self) -> DriverKind {
        DriverKind::new(MYSQL)
    }

    fn capabilities(&self) -> BackupCapabilities {
        BackupCapabilities {
            contents: BackupContent::ALL.into(),
            choose_tables: true,
            formats: vec![DumpFormat::new(FORMAT, "SQL, compressed", "dump.sql", true)],
            restore_owners: false,
            notes: [
                "Users and privileges are not part of the backup. Views, triggers and routines \
                 keep their definer.",
                "The snapshot is consistent for InnoDB tables.",
                "A data-only restore runs the triggers of the database it loads into.",
                "Chosen tables come without routines and events.",
            ]
            .map(str::to_owned)
            .into(),
        }
    }

    fn is_system_database(&self, database: &str) -> bool {
        SYSTEM.iter().any(|s| s.eq_ignore_ascii_case(database))
    }

    fn compatibility(&self, backup_engine: &str, server: &ServerInfo) -> Compatibility {
        if backup_engine == server.engine {
            Compatibility::Same
        } else if [MYSQL, MARIADB].contains(&backup_engine) {
            Compatibility::Warn(format!(
                "This backup was made on {backup_engine} and the server is {}: their SQL \
                 differs, and the restore can fail or change definitions.",
                server.engine
            ))
        } else {
            Compatibility::Refuse(format!(
                "This is a backup of a {backup_engine} database; it cannot be restored into {}.",
                server.engine
            ))
        }
    }

    async fn check_restore(
        &self,
        access: &ServerAccess,
        format: &str,
    ) -> Result<ServerInfo, BackupError> {
        if format != FORMAT {
            return Err(BackupError::Unsupported(format!(
                "MySQL cannot restore the `{format}` format"
            )));
        }
        let mut conn = self.connect(access).await?;
        let server = Self::server(&mut conn).await?;
        self.client(access, &server).await?;
        Ok(server.info())
    }

    async fn tables(
        &self,
        access: &ServerAccess,
        database: &str,
    ) -> Result<Vec<TableName>, BackupError> {
        let mut conn = self.connect(access).await?;
        let rows = sqlx::query(
            "SELECT CAST(TABLE_NAME AS CHAR) FROM information_schema.TABLES
             WHERE TABLE_SCHEMA = ? ORDER BY 1",
        )
        .bind(database)
        .fetch_all(&mut conn)
        .await
        .map_err(db)?;
        rows.iter()
            .map(|r| {
                Ok(TableName::new(
                    database,
                    r.try_get::<String, _>(0).map_err(db)?,
                ))
            })
            .collect()
    }

    async fn is_empty(
        &self,
        access: &ServerAccess,
        database: &str,
    ) -> Result<Option<bool>, BackupError> {
        let mut conn = self.connect(access).await?;
        if !Self::exists(&mut conn, database).await? {
            return Ok(None);
        }
        let objects: i64 = sqlx::query(
            "SELECT CAST(
                 (SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA = ?)
               + (SELECT COUNT(*) FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = ?)
               + (SELECT COUNT(*) FROM information_schema.EVENTS WHERE EVENT_SCHEMA = ?)
             AS SIGNED)",
        )
        .bind(database)
        .bind(database)
        .bind(database)
        .fetch_one(&mut conn)
        .await
        .map_err(db)?
        .try_get(0)
        .map_err(db)?;
        Ok(Some(objects == 0))
    }

    async fn has_rows(
        &self,
        access: &ServerAccess,
        database: &str,
        tables: &[TableName],
    ) -> Result<bool, BackupError> {
        let mut conn = self.connect(access).await?;
        let rows = sqlx::query(
            "SELECT CAST(TABLE_NAME AS CHAR) FROM information_schema.TABLES
             WHERE TABLE_SCHEMA = ? AND TABLE_TYPE <> 'VIEW'",
        )
        .bind(database)
        .fetch_all(&mut conn)
        .await
        .map_err(db)?;
        for row in rows {
            let name: String = row.try_get(0).map_err(db)?;
            if !tables.is_empty() && !tables.iter().any(|t| t.name == name) {
                continue;
            }
            let found: i64 = sqlx::query(AssertSqlSafe(format!(
                "SELECT EXISTS (SELECT 1 FROM {}.{})",
                quote(database),
                quote(&name)
            )))
            .fetch_one(&mut conn)
            .await
            .map_err(db)?
            .try_get(0)
            .map_err(db)?;
            if found != 0 {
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
        let mut conn = self.connect(access).await?;
        let server = Self::server(&mut conn).await?;
        // A collation of the other kind of server may not exist here.
        let same = server.engine() == manifest.engine;
        Self::create(
            &mut conn,
            database,
            manifest.properties.get("character_set").map(String::as_str),
            manifest
                .properties
                .get("collation")
                .filter(|_| same)
                .map(String::as_str),
        )
        .await
    }

    async fn recreate_database(
        &self,
        access: &ServerAccess,
        database: &str,
        _manifest: &Manifest,
    ) -> Result<(), BackupError> {
        let mut conn = self.connect(access).await?;
        let (charset, collation) = Self::charset(&mut conn, database).await?;
        Self::run_sql(
            &mut conn,
            format!("SET SESSION lock_wait_timeout = {LOCK_WAIT_SECONDS}"),
        )
        .await?;
        Self::run_sql(&mut conn, format!("DROP DATABASE {}", quote(database))).await?;
        Self::create(&mut conn, database, Some(&charset), Some(&collation)).await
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
                "MySQL cannot write the `{format}` format"
            )));
        }
        let mut conn = self.connect(access).await?;
        let server = Self::server(&mut conn).await?;
        let (charset, collation) = Self::charset(&mut conn, database).await?;
        let (command, tool_version) = self.tool(Program::Dump, &server).await?;
        conn.close().await.map_err(db)?;

        let mut run = invocation(command, access, server.mariadb);
        let args = &mut run.args;
        args.extend(
            [
                "--single-transaction",
                "--quick",
                "--hex-blob",
                "--no-tablespaces",
            ]
            .map(str::to_owned),
        );
        if !server.mariadb {
            args.push("--set-gtid-purged=OFF".into());
        }
        let objects = ["--routines", "--events", "--triggers"];
        match content {
            BackupContent::Full => args.extend(objects.map(str::to_owned)),
            BackupContent::SchemaOnly => {
                args.push("--no-data".into());
                args.extend(objects.map(str::to_owned));
            }
            BackupContent::DataOnly => {
                args.extend(["--no-create-info", "--skip-triggers"].map(str::to_owned));
            }
        }
        // `mysqldump` before 9, and `mariadb-dump` (for events), escape these in its own `use` statement and then finds no
        // such database. `--databases` quotes it properly (except for routines and events,
        // which are written here instead), but puts a `USE` into the dump, which would undo
        // restoring under another name, so that line is taken out.
        let misquoted = (server.mariadb || tool_major(&tool_version) < 9)
            && database.contains(['"', '\'', '\\']);
        if misquoted {
            if database.chars().any(char::is_control) {
                return Err(BackupError::Unsupported(
                    "this dump tool cannot dump a database with such a name".into(),
                ));
            }
            args.extend(
                [
                    "--databases",
                    "--no-create-db",
                    "--skip-routines",
                    "--skip-events",
                ]
                .map(str::to_owned),
            );
            if !tables.is_empty() {
                // With `--databases` tables cannot be named, only left out.
                for other in self.tables(access, database).await? {
                    if !tables.iter().any(|t| t.name == other.name) {
                        args.push(format!("--ignore-table={database}.{}", other.name));
                    }
                }
            }
        }
        // Everything after this is a name, whatever it starts with.
        args.push("--".into());
        args.push(database.to_owned());
        if misquoted {
            let programs = tables.is_empty() && content != BackupContent::DataOnly;
            // Before the dump, so that its views can use the functions.
            if programs {
                for kind in ["PROCEDURE", "FUNCTION"] {
                    let text = self.stored(access, database, kind).await?;
                    out.write(text.as_bytes()).await?;
                }
            }
            let mut filtered = WithoutUse::new(out, &quote(database));
            self.runner
                .run(run, None, Some(&mut filtered), cancel)
                .await?;
            filtered.finish().await?;
            if programs {
                let events = self.stored(access, database, "EVENT").await?;
                out.write(events.as_bytes()).await?;
            }
        } else {
            args.extend(tables.iter().map(|t| t.name.clone()));
            self.runner.run(run, None, Some(out), cancel).await?;
        }
        Ok(BackupSummary {
            server: server.info(),
            tool_version: Some(tool_version),
            properties: [
                ("character_set".to_owned(), charset),
                ("collation".to_owned(), collation),
            ]
            .into(),
            warnings: Vec::new(),
        })
    }

    async fn restore(
        &self,
        access: &ServerAccess,
        database: &str,
        _spec: RestoreSpec<'_>,
        input: &mut dyn ByteSource,
        cancel: &dyn Cancellation,
    ) -> Result<(), BackupError> {
        let mut conn = self.connect(access).await?;
        let server = Self::server(&mut conn).await?;
        conn.close().await.map_err(db)?;
        let mut run = self.client(access, &server).await?;
        // As one argument, so a name is never an option.
        run.args.push(format!("--database={database}"));
        self.runner.run(run, Some(input), None, cancel).await
    }
}

#[cfg(test)]
mod tests {
    use domain::DriverKind;

    use super::*;

    #[test]
    fn versions_and_kinds_are_read_from_what_tools_print() {
        for (text, version) in [
            (
                "mysqldump  Ver 8.4.13 for Linux on x86_64 (MySQL Community Server - GPL)",
                (8, 4),
            ),
            (
                "mariadb-dump from 11.8.10-MariaDB, client 10.20 for debian-linux-gnu (x86_64)",
                (11, 8),
            ),
            (
                "mysqldump  Ver 10.19 Distrib 10.11.6-MariaDB, for debian-linux-gnu (x86_64)",
                (10, 11),
            ),
        ] {
            assert_eq!(tool_version(text), Some(version), "{text}");
        }
        let server = Server::parse("11.8.10-MariaDB-ubu2404");
        assert!(server.mariadb);
        assert_eq!((server.major, server.version.as_str()), (11, "11.8.10"));
        assert!(
            check_version("mysqldump", "mysqldump  Ver 8.4.13 for Linux", &server).is_err(),
            "a MySQL tool for a MariaDB server"
        );
        let newer = Server::parse("9.7.4");
        assert!(check_version("mysqldump", "mysqldump  Ver 8.4.13 for Linux", &newer).is_err());
        assert!(check_version("mysqldump", "mysqldump  Ver 9.7.4 for Linux", &newer).is_ok());
    }

    #[test]
    fn mysql_and_mariadb_backups_cross_with_a_warning_and_nothing_else_does() {
        let engine = MySqlBackup::new(Arc::new(tool_process_stub::Never), Tools::default());
        let server = Server::parse("8.4.3").info();
        assert_eq!(engine.compatibility("mysql", &server), Compatibility::Same);
        assert!(matches!(
            engine.compatibility("mariadb", &server),
            Compatibility::Warn(_)
        ));
        assert!(matches!(
            engine.compatibility("postgres", &server),
            Compatibility::Refuse(_)
        ));
    }

    /// A runner for tests that run nothing.
    mod tool_process_stub {
        use super::*;

        pub struct Never;

        #[async_trait]
        impl ToolRunner for Never {
            async fn output(&self, _: ToolInvocation) -> Result<String, BackupError> {
                Err(BackupError::Cancelled)
            }
            async fn run(
                &self,
                _: ToolInvocation,
                _: Option<&mut dyn ByteSource>,
                _: Option<&mut dyn ByteSink>,
                _: &dyn Cancellation,
            ) -> Result<(), BackupError> {
                Err(BackupError::Cancelled)
            }
        }
    }

    #[test]
    fn the_password_is_never_an_argument_and_tls_follows_the_connection() {
        let mut p = ConnectionProfile::new("p", DriverKind::new("mysql"), "db.local");
        p.options.insert("sslmode".into(), "verify-full".into());
        p.options.insert("sslrootcert".into(), "/ca.pem".into());
        let args = connection_args(&p, false);
        assert_eq!(args[0], "--no-defaults");
        assert!(args.contains(&"--ssl-mode=VERIFY_IDENTITY".to_owned()));
        assert!(args.contains(&"--ssl-ca=/ca.pem".to_owned()));
        assert!(!args.iter().any(|a| a.contains("password")));
        assert!(connection_args(&p, true).contains(&"--ssl-verify-server-cert".to_owned()));
    }

    #[test]
    fn on_a_server_the_clients_get_nothing_of_the_user_they_run_as() {
        let run = |command: ToolCommand, mariadb, isolated| {
            let access = ServerAccess {
                profile: ConnectionProfile::new("p", DriverKind::new("mysql"), "db.local"),
                password: None,
                isolated,
            };
            invocation(command, &access, mariadb)
        };
        let given = |mariadb, isolated| run(ToolCommand::new("mysqldump"), mariadb, isolated);
        for mariadb in [false, true] {
            let tool = given(mariadb, true);
            assert_eq!(tool.args[0], "--no-defaults");
            for (name, value) in [
                ("MYSQL_TEST_LOGIN_FILE", "/dev/null/none"),
                ("KRB5CCNAME", "FILE:/dev/null/none"),
                ("KRB5_CLIENT_KTNAME", "/dev/null/none"),
            ] {
                assert!(
                    tool.env.iter().any(|(k, v)| k == name && v == value),
                    "{name}: {:?}",
                    tool.env
                );
            }
            assert!(!tool.args.iter().any(|a| a.starts_with("--ssl-ca")));
            assert!(
                tool.env
                    .iter()
                    .any(|(k, v)| k == "HOME" && v == "/dev/null/none")
            );
            assert!(tool.unset.iter().any(|u| u == "MYSQL_PWD"));
            assert!(given(mariadb, false).env.is_empty());
        }
        // A container command keeps its `HOME`.
        let words = ["podman", "run", "mysqldump"].map(str::to_owned).to_vec();
        let wrapped = run(ToolCommand::from_words(words).expect("words"), false, true);
        assert!(!wrapped.env.iter().any(|(k, _)| k == "HOME"));
        assert!(
            wrapped
                .env
                .iter()
                .any(|(k, _)| k == "MYSQL_TEST_LOGIN_FILE")
        );
    }

    /// Answers as a client that has the options Fathom needs.
    struct Helps;

    #[async_trait]
    impl ToolRunner for Helps {
        async fn output(&self, tool: ToolInvocation) -> Result<String, BackupError> {
            Ok(if tool.args.iter().any(|a| a == "--version") {
                "mysql  Ver 8.4.0 for Linux on x86_64".into()
            } else {
                "--binary-mode --sandbox --local-infile".into()
            })
        }
        async fn run(
            &self,
            _: ToolInvocation,
            _: Option<&mut dyn ByteSource>,
            _: Option<&mut dyn ByteSink>,
            _: &dyn Cancellation,
        ) -> Result<(), BackupError> {
            Err(BackupError::Cancelled)
        }
    }

    #[test]
    fn the_restoring_client_is_given_no_oracle_cloud_key_on_a_server() {
        let engine = MySqlBackup::new(Arc::new(Helps), Tools::default());
        let server = Server::parse("8.4.0");
        for isolated in [true, false] {
            let access = ServerAccess {
                profile: ConnectionProfile::new("p", DriverKind::new("mysql"), "db.local"),
                password: None,
                isolated,
            };
            let tool =
                futures::executor::block_on(engine.client(&access, &server)).expect("a client");
            assert_eq!(
                tool.args
                    .iter()
                    .any(|a| a == "--loose-oci-config-file=/dev/null"),
                isolated,
                "{:?}",
                tool.args
            );
        }
    }
}
