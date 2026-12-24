//! The application as a shell runs it (backend, use cases, a real driver and a folder), driven
//! by commands, for tests of what an export really contains.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use application::export::ExportFormat;
use application::ports::{DatabaseDriver, SystemClock};
use application::registry::{DestinationRegistry, DriverRegistry, LlmRegistry};
use application::usecases::{ExecuteOptions, ExportOptions, Ports, StorageConnections, UseCases};
use backend_local::Backend;
use client_core::{Command, Event, ExportOutcome, ExportSource, JobId, SessionId, TabId};
use domain::{ConnectionId, ConnectionProfile, QueryResult, Value};
use export_local::FolderStorage;
use secrecy::SecretString;
use test_support::{
    InMemoryConnections, InMemoryHistory, InMemorySavedQueries, InMemorySecrets, InMemorySettings,
};

pub struct App {
    pub backend: Backend,
    events: Receiver<Event>,
    folder: tempfile::TempDir,
    pub session: SessionId,
    connection: ConnectionId,
    jobs: u64,
}

/// A finished export.
#[derive(Debug)]
pub struct Export {
    /// It ran in the tab's session.
    pub in_tab_session: bool,
    pub outcome: ExportOutcome,
    /// The file's lines without the header, when there is a file.
    pub rows: Vec<String>,
}

impl App {
    pub fn connect(
        driver: Arc<dyn DatabaseDriver>,
        profile: ConnectionProfile,
        password: Option<SecretString>,
        max_rows: Option<u32>,
    ) -> Self {
        let mut drivers = DriverRegistry::new();
        drivers.register(driver);
        let folder = tempfile::tempdir().unwrap();
        let mut destinations = DestinationRegistry::new();
        destinations.register(
            "Folder",
            Arc::new(FolderStorage::new(
                "local",
                folder.path().to_path_buf(),
                false,
            )),
        );
        let secrets = Arc::new(InMemorySecrets::default());
        let use_cases = UseCases::new(
            Ports {
                connections: Arc::new(InMemoryConnections::default()),
                history: Arc::new(InMemoryHistory::default()),
                secrets: secrets.clone(),
                clock: Arc::new(SystemClock),
                drivers: Arc::new(drivers),
                providers: Arc::new(LlmRegistry::new()),
                settings: Arc::new(InMemorySettings::default()),
                saved_queries: Arc::new(InMemorySavedQueries::default()),
            },
            ExecuteOptions::default(),
        )
        .with_export(ExportOptions { max_rows })
        .with_destinations(Arc::new(StorageConnections::new(
            Arc::new(InMemorySettings::default()),
            secrets,
            Vec::new(),
            Vec::new(),
            destinations,
        )));
        let (backend, events) = Backend::spawn(Arc::new(use_cases), || {});
        let connection = profile.id;
        backend.send(Command::SaveConnection { profile, password });
        let mut app = Self {
            backend,
            events,
            folder,
            session: SessionId(0),
            connection,
            jobs: 0,
        };
        assert!(matches!(app.next(), Event::Saved(Ok(_))));
        app.backend.send(Command::Connect(connection));
        match app.next() {
            Event::Connected {
                result: Ok(session),
                ..
            } => app.session = session,
            other => panic!("connect: {other:?}"),
        }
        app
    }

    pub fn next(&self) -> Event {
        self.events
            .recv_timeout(Duration::from_secs(90))
            .expect("an event")
    }

    /// Runs a statement in tab 1, as the editor does.
    pub fn run(&self, sql: &str) -> QueryResult {
        self.run_in(1, sql)
    }

    /// Runs a statement in another tab of the same session.
    pub fn run_in(&self, tab: u64, sql: &str) -> QueryResult {
        self.backend.send(Command::Execute {
            tab: TabId(tab),
            session: self.session,
            connection: self.connection,
            text: sql.into(),
        });
        match self.next() {
            Event::QueryFinished { result: Ok(r), .. } => r,
            other => panic!("`{sql}`: {other:?}"),
        }
    }

    /// The first column of the statement's rows.
    pub fn values(&self, sql: &str) -> Vec<Value> {
        self.run(sql)
            .rows
            .into_iter()
            .map(|r| r[0].clone())
            .collect()
    }

    /// Asks for an export (of tab 1's result, or of a table) and returns its job.
    pub fn start(&mut self, source: ExportSource) -> JobId {
        self.jobs += 1;
        let job = JobId(self.jobs);
        let tab = matches!(source, ExportSource::Query(_)).then_some(TabId(1));
        self.backend.send(Command::StartExport {
            job,
            session: self.session,
            tab,
            confirmed: false,
            connection: self.connection,
            database: None,
            source,
            destination: "Folder".into(),
            folder: String::new(),
            name: format!("export{}", self.jobs),
            format: ExportFormat::Csv,
            table: None,
        });
        job
    }

    /// Waits for the job, cancelling it at its first progress when asked to.
    pub fn finish(&self, job: JobId, cancel: bool) -> Export {
        let mut in_tab_session = false;
        let mut cancelled = false;
        let outcome = loop {
            match self.next() {
                Event::ExportStarted { holds_session, .. } => in_tab_session = holds_session,
                Event::ExportProgress { .. } => {
                    if cancel && !cancelled {
                        cancelled = true;
                        self.backend.send(Command::CancelExport(job));
                    }
                }
                Event::ExportFinished { outcome, .. } => break outcome,
                other => panic!("unexpected {other:?}"),
            }
        };
        let file = self.folder.path().join(format!("export{}.csv", job.0));
        let rows = std::fs::read_to_string(file)
            .map(|text| text.lines().skip(1).map(str::to_owned).collect())
            .unwrap_or_default();
        Export {
            in_tab_session,
            outcome,
            rows,
        }
    }

    pub fn export_query(&mut self, sql: &str) -> Export {
        let job = self.start(ExportSource::Query(sql.into()));
        self.finish(job, false)
    }

    pub fn export_table(&mut self, schema: &str, table: &str) -> Export {
        let job = self.start(ExportSource::Table {
            schema: schema.into(),
            table: table.into(),
        });
        self.finish(job, false)
    }

    /// No unfinished file is left in the folder.
    pub fn assert_no_partial_files(&self) {
        for entry in std::fs::read_dir(self.folder.path()).unwrap() {
            let name = entry.unwrap().file_name();
            assert!(
                !name.to_string_lossy().starts_with(".fathom-"),
                "{name:?} was left behind"
            );
        }
    }
}

pub fn done(export: &Export) -> bool {
    matches!(export.outcome, ExportOutcome::Done(_))
}
