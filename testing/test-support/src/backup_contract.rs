//! Reusable contract for backup and restore, run against a real server through the whole
//! application: the engine under test supplies the statements that make a database and the
//! queries that describe it; the harness does the backing up and restoring.
//!
//! The suite panics on failure.

use async_trait::async_trait;
use domain::{BackupContent, Manifest, QueryRequest, Table, TableName, Value};
use ports::{DbSession, IntrospectScope};

/// The system under test, as a front end sees it.
#[async_trait]
pub trait BackupHarness: Send + Sync {
    /// A session in the database.
    async fn session(&self, database: &str) -> Box<dyn DbSession>;
    /// Makes an empty database, removing one left over.
    async fn fresh_database(&self, database: &str);
    async fn database_exists(&self, database: &str) -> bool;
    /// Returns the backup's folder.
    async fn backup(
        &self,
        database: &str,
        content: BackupContent,
        tables: &[TableName],
    ) -> Result<String, String>;
    /// A backup cancelled as soon as data flows. Returns the error.
    async fn cancelled_backup(&self, database: &str) -> String;
    /// `new`: into a database that does not exist yet.
    async fn restore(
        &self,
        backup: &str,
        database: &str,
        new: bool,
        confirmation: Option<&str>,
    ) -> Result<(), String>;
    /// A restore into a new database, cancelled as soon as data flows. Returns the error.
    async fn cancelled_restore(&self, backup: &str, database: &str) -> String;
    async fn manifest(&self, backup: &str) -> Manifest;
    /// The bytes of the manifest, as stored.
    async fn manifest_text(&self, backup: &str) -> String;
    /// Changes one byte of the data file.
    async fn corrupt(&self, backup: &str);
    async fn remove_manifest(&self, backup: &str);
    /// Every file in the storage.
    async fn files(&self) -> Vec<String>;
    /// The backups that are listed.
    async fn listed(&self) -> Vec<String>;
    fn set_read_only(&self, read_only: bool);
    /// `None`: the right password again.
    async fn set_password(&self, password: Option<&str>);
    /// What has to be typed to overwrite the database.
    fn label(&self, database: &str) -> String;
}

/// One database kind's side of the contract.
pub struct Scenario {
    /// Where the objects are made. Names should be awkward ones.
    pub database: String,
    /// Where backups are restored to; also awkward.
    pub restored: String,
    /// Another name, for the rest.
    pub third: String,
    /// Run one by one in `database`.
    pub setup: Vec<String>,
    /// Each must give the same rows in the restored database. `{db}` is replaced by the name
    /// of the database asked, for engines that need it.
    pub queries: Vec<String>,
    /// The tables whose row counts are checked.
    pub tables: Vec<String>,
    /// Tables that loading data only fills a second time, through triggers or materialized
    /// views the engine cannot switch off.
    pub refilled: Vec<String>,
    /// How a table is written in a query (`{db}` as above).
    pub table_reference: fn(database: &str, table: &str) -> String,
    /// Chosen for a backup of some tables, and a table left out of it.
    pub chosen: Vec<TableName>,
    pub left_out: Option<String>,
    /// Host names, user names and passwords, which no manifest may hold.
    pub private: Vec<String>,
    /// The server asks for a password (SQLite does not).
    pub authenticates: bool,
    /// Makes restored databases differ from a backup, to see that overwriting replaces.
    pub change: String,
}

const WRONG_PASSWORD: &str = "wrong-7f3a-password";

async fn run(session: &dyn DbSession, sql: &str) -> Result<Vec<Vec<Value>>, String> {
    session
        .execute(QueryRequest::sql(sql.to_owned()))
        .await
        .map(|r| r.rows)
        .map_err(|e| format!("`{sql}`: {e}"))
}

async fn must(session: &dyn DbSession, sql: &str) -> Vec<Vec<Value>> {
    run(session, sql)
        .await
        .unwrap_or_else(|e| panic!("backup contract: {e}"))
}

fn ok<T>(result: Result<T, String>, what: &str) -> T {
    result.unwrap_or_else(|e| panic!("backup contract: {what}: {e}"))
}

fn refused(result: Result<(), String>, what: &str, needle: &str) -> String {
    let Err(e) = result else {
        panic!("backup contract: {what} was not refused");
    };
    assert!(
        e.contains(needle),
        "backup contract: {what}: expected `{needle}` in: {e}"
    );
    e
}

impl Scenario {
    fn sql(&self, template: &str, database: &str) -> String {
        template.replace("{db}", database)
    }

    async fn answers(
        &self,
        harness: &dyn BackupHarness,
        database: &str,
    ) -> Vec<(String, Vec<Vec<Value>>)> {
        let session = harness.session(database).await;
        let mut out = Vec::new();
        for query in &self.queries {
            let rows = must(session.as_ref(), &self.sql(query, database)).await;
            out.push((query.clone(), rows));
        }
        session.close().await;
        out
    }

    /// The tables and views as introspection sees them, without the database's own name.
    async fn structure(&self, harness: &dyn BackupHarness, database: &str) -> Vec<(String, Table)> {
        let session = harness.session(database).await;
        let tree = session
            .introspect(IntrospectScope::All)
            .await
            .unwrap_or_else(|e| panic!("backup contract: introspect: {e}"));
        session.close().await;
        let own = |schema: &str| {
            if schema == database {
                String::new()
            } else {
                schema.to_owned()
            }
        };
        let mut tables: Vec<(String, Table)> = tree
            .tables()
            .filter(|(schema, _)| {
                // Engines that see every database at once show the others too.
                ![&self.database, &self.restored, &self.third]
                    .iter()
                    .any(|other| other.as_str() == *schema && *schema != database)
            })
            .map(|(schema, table)| {
                let mut table = table.clone();
                // A default may name its own database (`dictGet('db.dictionary', ...)`).
                for column in &mut table.columns {
                    if let Some(default) = &mut column.default {
                        *default = default.replace(&format!("'{database}."), "'.");
                    }
                }
                for key in &mut table.foreign_keys {
                    key.referenced_schema = key.referenced_schema.as_deref().map(own);
                }
                // Hidden tables of materialized views are named after ids.
                if table.name.starts_with(".inner") {
                    table.name = ".inner".into();
                }
                (own(schema), table)
            })
            .collect();
        tables.sort_by(|a, b| (&a.0, &a.1.name).cmp(&(&b.0, &b.1.name)));
        tables
    }

    async fn counts(&self, harness: &dyn BackupHarness, database: &str) -> Vec<Value> {
        let session = harness.session(database).await;
        let mut out = Vec::new();
        for table in &self.tables {
            let sql = format!(
                "SELECT count(*) FROM {}",
                (self.table_reference)(database, table)
            );
            out.extend(must(session.as_ref(), &sql).await.into_iter().flatten());
        }
        session.close().await;
        out
    }

    async fn assert_same(&self, harness: &dyn BackupHarness, database: &str, what: &str) {
        let expected = self.answers(harness, &self.database).await;
        for ((query, want), (_, got)) in expected.iter().zip(&self.answers(harness, database).await)
        {
            assert_eq!(got, want, "backup contract: {what}: {query}");
        }
        assert_eq!(
            self.structure(harness, database).await,
            self.structure(harness, &self.database).await,
            "backup contract: {what}: structure"
        );
    }
}

/// Everything, for engines that support every kind of backup; the parts that an engine does not
/// support are skipped as `capabilities` says.
pub async fn run_backup_contract(
    harness: &dyn BackupHarness,
    scenario: &Scenario,
    capabilities: &domain::BackupCapabilities,
) {
    let s = scenario;
    harness.fresh_database(&s.database).await;
    let session = harness.session(&s.database).await;
    for statement in &s.setup {
        must(session.as_ref(), &s.sql(statement, &s.database)).await;
    }
    session.close().await;

    let full = full_round_trip(harness, s).await;
    refusals(harness, s, &full).await;
    overwrite(harness, s, &full).await;
    partial(harness, s, capabilities).await;
    broken(harness, s).await;
    cancelled(harness, s, &full).await;
    if s.authenticates {
        wrong_password(harness, s, &full).await;
    }
}

async fn full_round_trip(harness: &dyn BackupHarness, s: &Scenario) -> String {
    let full = ok(
        harness.backup(&s.database, BackupContent::Full, &[]).await,
        "full backup",
    );
    let manifest = harness.manifest(&full).await;
    assert_eq!(manifest.database, harness.label(&s.database));
    assert_eq!(manifest.content, BackupContent::Full);
    assert!(manifest.size > 0 && manifest.sha256.len() == 64);
    assert!(!manifest.server_version.is_empty());
    let text = harness.manifest_text(&full).await;
    for secret in &s.private {
        assert!(!text.contains(secret), "backup contract: manifest: {text}");
    }
    assert!(harness.listed().await.contains(&full));

    harness.fresh_database(&s.restored).await;
    refused(
        harness.restore(&full, &s.restored, true, None).await,
        "a restore as new over an existing database",
        "already exists",
    );
    // Into an existing empty database: nothing to type.
    ok(
        harness.restore(&full, &s.restored, false, None).await,
        "restore into an empty database",
    );
    s.assert_same(harness, &s.restored, "into an empty database")
        .await;
    full
}

async fn refusals(harness: &dyn BackupHarness, s: &Scenario, full: &str) {
    harness.set_read_only(true);
    refused(
        harness.restore(full, &s.third, true, None).await,
        "a restore on a read-only connection",
        "Read-only",
    );
    ok(
        harness.backup(&s.database, BackupContent::Full, &[]).await,
        "a backup on a read-only connection",
    );
    harness.set_read_only(false);
    assert!(!harness.database_exists(&s.third).await);
    refused(
        harness.restore(full, &s.third, false, None).await,
        "a restore into a database that is not there",
        "no database",
    );
}

async fn overwrite(harness: &dyn BackupHarness, s: &Scenario, full: &str) {
    let session = harness.session(&s.restored).await;
    must(session.as_ref(), &s.sql(&s.change, &s.restored)).await;
    session.close().await;
    let changed = s.counts(harness, &s.restored).await;
    for confirmation in [None, Some(""), Some("yes"), Some(&s.database)] {
        refused(
            harness
                .restore(full, &s.restored, false, confirmation)
                .await,
            "overwriting without the name typed",
            "Type its name",
        );
    }
    assert_eq!(s.counts(harness, &s.restored).await, changed);
    let label = harness.label(&s.restored);
    ok(
        harness
            .restore(full, &s.restored, false, Some(&label))
            .await,
        "overwrite with the name typed",
    );
    s.assert_same(harness, &s.restored, "after overwriting")
        .await;
}

async fn partial(
    harness: &dyn BackupHarness,
    s: &Scenario,
    capabilities: &domain::BackupCapabilities,
) {
    let session = harness.session(&s.database).await;
    session.close().await;
    if capabilities.contents.contains(&BackupContent::SchemaOnly) {
        let schema = ok(
            harness
                .backup(&s.database, BackupContent::SchemaOnly, &[])
                .await,
            "schema-only backup",
        );
        let data = ok(
            harness
                .backup(&s.database, BackupContent::DataOnly, &[])
                .await,
            "data-only backup",
        );
        refused(
            harness.restore(&data, &s.third, true, None).await,
            "data only into a new database",
            "data-only",
        );
        ok(
            harness.restore(&schema, &s.third, true, None).await,
            "restore of the schema",
        );
        assert!(
            s.counts(harness, &s.third)
                .await
                .iter()
                .all(|c| *c == Value::Int(0)),
            "backup contract: a schema-only restore brought rows"
        );
        assert_eq!(
            s.structure(harness, &s.third).await,
            s.structure(harness, &s.database).await,
            "backup contract: schema only: structure"
        );
        // The tables are there and empty: nothing to type.
        ok(
            harness.restore(&data, &s.third, false, None).await,
            "restore of the data",
        );
        let loaded = s.counts(harness, &s.third).await;
        let original = s.counts(harness, &s.database).await;
        for ((table, got), want) in s.tables.iter().zip(&loaded).zip(&original) {
            if !s.refilled.contains(table) {
                assert_eq!(got, want, "backup contract: data only: rows of {table}");
            }
        }
        // Now they hold rows.
        refused(
            harness.restore(&data, &s.third, false, None).await,
            "loading data into tables with rows",
            "Type its name",
        );
    }
    if capabilities.choose_tables && !s.chosen.is_empty() {
        let some = ok(
            harness
                .backup(&s.database, BackupContent::Full, &s.chosen)
                .await,
            "backup of chosen tables",
        );
        assert_eq!(harness.manifest(&some).await.tables, s.chosen);
        harness.fresh_database(&s.third).await;
        ok(
            harness.restore(&some, &s.third, false, None).await,
            "restore of chosen tables",
        );
        let session = harness.session(&s.third).await;
        for table in &s.chosen {
            let written = s.tables.iter().find(|t| t.contains(&table.name));
            let written = written.map_or(table.name.as_str(), String::as_str);
            let sql = format!(
                "SELECT count(*) FROM {}",
                (s.table_reference)(&s.third, written)
            );
            must(session.as_ref(), &sql).await;
        }
        if let Some(left_out) = &s.left_out {
            let sql = format!(
                "SELECT count(*) FROM {}",
                (s.table_reference)(&s.third, left_out)
            );
            assert!(
                run(session.as_ref(), &sql).await.is_err(),
                "backup contract: a table that was not chosen is there"
            );
        }
        session.close().await;
    }
}

async fn broken(harness: &dyn BackupHarness, s: &Scenario) {
    let damaged = ok(
        harness.backup(&s.database, BackupContent::Full, &[]).await,
        "backup to damage",
    );
    harness.corrupt(&damaged).await;
    harness.fresh_database(&s.third).await;
    let session = harness.session(&s.third).await;
    session.close().await;
    // Overwriting with a damaged file changes nothing.
    let before = s.counts(harness, &s.restored).await;
    refused(
        harness
            .restore(
                &damaged,
                &s.restored,
                false,
                Some(&harness.label(&s.restored)),
            )
            .await,
        "overwriting from a damaged file",
        "damaged",
    );
    assert_eq!(s.counts(harness, &s.restored).await, before);

    let unfinished = ok(
        harness.backup(&s.database, BackupContent::Full, &[]).await,
        "backup to unfinish",
    );
    harness.remove_manifest(&unfinished).await;
    assert!(!harness.listed().await.contains(&unfinished));
    refused(
        harness.restore(&unfinished, &s.third, false, None).await,
        "a restore without a manifest",
        "no manifest",
    );
}

async fn cancelled(harness: &dyn BackupHarness, s: &Scenario, full: &str) {
    let before = harness.files().await;
    let e = harness.cancelled_backup(&s.database).await;
    assert!(e.to_lowercase().contains("cancel"), "backup contract: {e}");
    assert_eq!(
        harness.files().await,
        before,
        "backup contract: a cancelled backup left files"
    );

    let target = format!("{}-c", s.third);
    let e = harness.cancelled_restore(full, &target).await;
    assert!(
        e.contains("cancelled") && e.contains("left behind"),
        "backup contract: cancelled restore: {e}"
    );
}

async fn wrong_password(harness: &dyn BackupHarness, s: &Scenario, full: &str) {
    harness.set_password(Some(WRONG_PASSWORD)).await;
    let backup = harness.backup(&s.database, BackupContent::Full, &[]).await;
    let restore = harness
        .restore(full, &format!("{}-w", s.third), true, None)
        .await;
    let (Err(backup), Err(restore)) = (backup, restore) else {
        panic!("backup contract: a wrong password was accepted");
    };
    for message in [backup, restore] {
        assert!(
            !message.contains(WRONG_PASSWORD),
            "backup contract: the password is in an error: {message}"
        );
    }
    harness.set_password(None).await;
}
