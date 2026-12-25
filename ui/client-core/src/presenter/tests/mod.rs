use std::time::Duration;

use super::*;
use crate::ai::{AiMode, AiRunState, ModelsState};
use crate::bridge::{ExportDone, ExportOutcome, ExportSource, JobId};
use application::export::ExportFormat;
use application::llm::StatementKind;
use application::ports::ModelInfo;
use application::usecases::AssistReply;
use application::usecases::SavedTab;
use application::usecases::{InlineCompletion, InlineSettings};
use sql_tools::{Suggestion, SuggestionKind, SuggestionSource};

fn presenter() -> Presenter {
    let mut p = Presenter::new(vec![(DriverKind::new("postgres"), Dialect::ANSI)], vec![]);
    assert!(matches!(
        p.take_commands().as_slice(),
        [
            Command::LoadConnections,
            Command::LoadAiSettings,
            Command::LoadInlineSettings,
            Command::LoadUiPrefs,
            Command::LoadDestinations,
            Command::LoadSavedQueries
        ]
    ));
    p
}

fn profile() -> ConnectionProfile {
    ConnectionProfile::new("main", DriverKind::new("postgres"), "localhost")
}

/// Presenter with one connection opened and one tab selected.
fn connected() -> (Presenter, ConnectionId, SessionId, TabId) {
    let mut p = presenter();
    let profile = profile();
    let id = profile.id;
    p.handle(Event::Connections(Ok(vec![profile])));
    p.connect(id);
    p.handle(Event::Connected {
        connection: id,
        result: Ok(SessionId(1)),
    });
    let tab = p.selected.expect("tab opened on connect");
    p.take_commands();
    (p, id, SessionId(1), tab)
}

fn result(rows: usize) -> QueryResult {
    QueryResult {
        rows: vec![vec![domain::Value::Int(1)]; rows],
        elapsed: Duration::ZERO,
        ..QueryResult::empty()
    }
}

#[test]
fn connecting_opens_a_tab_and_loads_schema() {
    let mut p = presenter();
    let profile = profile();
    let id = profile.id;
    p.handle(Event::Connections(Ok(vec![profile])));
    p.connect(id);
    p.connect(id); // double click while connecting is ignored
    assert!(matches!(p.take_commands().as_slice(), [Command::Connect(c)] if *c == id));

    p.handle(Event::Connected {
        connection: id,
        result: Ok(SessionId(7)),
    });
    assert!(p.connecting.is_empty());
    assert_eq!(p.open.len(), 1);
    assert_eq!(p.tabs.len(), 1);
    assert_eq!(p.selected_tab().map(|t| t.title.as_str()), Some("main #1"));
    let cmds = p.take_commands();
    assert!(matches!(cmds[0], Command::LoadSchema(SessionId(7))));
    assert!(matches!(cmds[1], Command::LoadHistory(c) if c == id));
}

#[test]
fn failed_connect_reports_error_and_allows_retry() {
    let mut p = presenter();
    let id = ConnectionId::new();
    p.connect(id);
    p.handle(Event::Connected {
        connection: id,
        result: Err("refused".into()),
    });
    assert!(matches!(&p.status, Some(Status::Error(m)) if m.contains("refused")));
    p.take_commands();
    p.connect(id);
    assert_eq!(p.take_commands().len(), 1);
}

#[test]
fn run_sends_execute_once_and_tracks_state() {
    let (mut p, conn, session, tab) = connected();
    p.run(tab); // empty text: nothing happens
    assert!(p.take_commands().is_empty());

    p.tab_mut(tab).expect("tab").text = "select 1".into();
    p.run(tab);
    p.run(tab); // already running
    let cmds = p.take_commands();
    assert_eq!(cmds.len(), 1);
    assert!(
        matches!(&cmds[0], Command::Execute { session: s, connection: c, text, .. }
        if *s == session && *c == conn && text == "select 1")
    );
    assert!(matches!(
        p.selected_tab().map(|t| &t.state),
        Some(TabState::Running)
    ));

    p.handle(Event::QueryFinished {
        tab,
        result: Ok(result(2)),
    });
    assert!(
        matches!(p.selected_tab().map(|t| &t.state), Some(TabState::Done(r)) if r.rows.len() == 2)
    );
    assert!(matches!(p.take_commands().as_slice(), [Command::LoadHistory(c)] if *c == conn));
}

#[test]
fn query_failure_is_shown_in_the_tab() {
    let (mut p, _, _, tab) = connected();
    p.tab_mut(tab).expect("tab").text = "bad".into();
    p.run(tab);
    p.handle(Event::QueryFinished {
        tab,
        result: Err("syntax error".into()),
    });
    assert!(
        matches!(p.selected_tab().map(|t| &t.state), Some(TabState::Failed(m)) if m == "syntax error")
    );
}

#[test]
fn cancel_only_while_running() {
    let (mut p, _, session, tab) = connected();
    p.cancel(tab);
    assert!(p.take_commands().is_empty());
    p.tab_mut(tab).expect("tab").text = "select pg_sleep(60)".into();
    p.run(tab);
    p.take_commands();
    p.cancel(tab);
    assert!(
        matches!(p.take_commands().as_slice(), [Command::Cancel { session: s, .. }] if *s == session)
    );
}

#[test]
fn closing_a_running_tab_cancels_it() {
    let (mut p, _, session, tab) = connected();
    p.tab_mut(tab).expect("tab").text = "select 1".into();
    p.run(tab);
    p.take_commands();
    p.close_tab(tab);
    assert!(p.tabs.is_empty() && p.selected.is_none());
    assert!(
        matches!(p.take_commands().as_slice(), [Command::Cancel { session: s, .. }] if *s == session)
    );
}

#[test]
fn disconnect_removes_session_and_its_tabs_without_cancelling() {
    let (mut p, _, session, _) = connected();
    p.new_tab(session);
    p.take_commands();
    p.handle(Event::Disconnected(session));
    assert!(p.open.is_empty() && p.tabs.is_empty() && p.selected.is_none());
    assert!(
        !p.take_commands()
            .iter()
            .any(|c| matches!(c, Command::Cancel { .. }))
    );
}

#[test]
fn history_applies_only_to_the_selected_tabs_connection() {
    let (mut p, conn, _, _) = connected();
    let entry = |t: &str| HistoryEntry {
        connection_id: conn,
        text: t.into(),
        executed_at: std::time::UNIX_EPOCH,
        elapsed: Duration::ZERO,
        succeeded: true,
    };
    p.handle(Event::History {
        connection: ConnectionId::new(),
        result: Ok(vec![entry("other")]),
    });
    assert!(p.history.is_empty());
    p.handle(Event::History {
        connection: conn,
        result: Ok(vec![entry("select 42")]),
    });
    p.use_history(0);
    assert_eq!(p.selected_tab().map(|t| t.text.as_str()), Some("select 42"));
}

#[test]
fn selecting_another_tab_reloads_history() {
    let (mut p, conn, session, first) = connected();
    let second = p.new_tab(session).expect("tab");
    p.take_commands();
    p.select_tab(first);
    assert!(matches!(p.take_commands().as_slice(), [Command::LoadHistory(c)] if *c == conn));
    p.select_tab(first); // no change, no command
    assert!(p.take_commands().is_empty());
    p.select_tab(second);
    assert_eq!(p.take_commands().len(), 1);
}

#[test]
fn saving_the_form_sends_profile_and_password_once() {
    let mut p = presenter();
    p.new_connection_form();
    let form = p.form.as_mut().expect("form");
    form.name = "db".into();
    form.password = "pw".into();
    p.save_form();
    let cmds = p.take_commands();
    assert!(matches!(
        &cmds[0],
        Command::SaveConnection {
            password: Some(_),
            ..
        }
    ));
    assert!(p.form.as_ref().is_some_and(|f| f.password.is_empty()));

    p.handle(Event::Saved(Ok(profile())));
    assert!(p.form.is_none());
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::LoadConnections]
    ));
}

#[test]
fn invalid_form_does_not_send_anything() {
    let mut p = presenter();
    p.new_connection_form();
    p.form.as_mut().expect("form").port = "abc".into();
    p.save_form();
    assert!(p.take_commands().is_empty());
    assert!(matches!(p.status, Some(Status::Error(_))));
}

#[test]
fn testing_keeps_the_typed_password_in_the_form() {
    let mut p = presenter();
    p.new_connection_form();
    p.form.as_mut().expect("form").password = "pw".into();
    p.test_form();
    assert!(p.testing);
    assert!(matches!(
        &p.take_commands()[0],
        Command::TestConnection {
            password: Some(_),
            ..
        }
    ));
    assert_eq!(p.form.as_ref().map(|f| f.password.as_str()), Some("pw"));
    p.handle(Event::TestFinished(Err("bad password".into())));
    assert!(!p.testing);
    assert!(matches!(&p.status, Some(Status::Error(m)) if m.contains("bad password")));
}

fn schema() -> SchemaTree {
    use domain::{Catalog, Column, DataType, Schema, Table, TableKind};
    let mut customers = Table::new("customers", TableKind::Table);
    customers.columns.push(Column {
        name: "email".into(),
        data_type: DataType::new("text"),
        nullable: true,
        default: None,
    });
    SchemaTree {
        search_path: Vec::new(),
        catalogs: vec![Catalog {
            name: "db".into(),
            schemas: vec![Schema {
                name: "public".into(),
                tables: vec![customers],
            }],
        }],
    }
}

fn with_schema() -> (Presenter, SessionId, TabId) {
    let (mut p, _, session, tab) = connected();
    p.handle(Event::Schema {
        session,
        result: Ok(schema()),
    });
    (p, session, tab)
}

#[test]
fn suggestions_need_the_schema_and_use_it_offline() {
    let (mut p, _, session, tab) = connected();
    p.tab_mut(tab).expect("tab").text = "SELECT * FROM cu".into();
    assert!(p.suggestions(tab, 16).is_empty(), "schema still loading");

    p.handle(Event::Schema {
        session,
        result: Ok(schema()),
    });
    let s = p.suggestions(tab, 16);
    assert_eq!(
        s.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(),
        // With an alias, unless that setting is off.
        ["customers c"]
    );
    assert!(
        p.take_commands().is_empty(),
        "completion must not send commands"
    );
}

#[test]
fn schema_failure_means_no_suggestions() {
    let (mut p, _, session, tab) = connected();
    p.handle(Event::Schema {
        session,
        result: Err("denied".into()),
    });
    p.tab_mut(tab).expect("tab").text = "SELECT * FROM ".into();
    assert!(p.suggestions(tab, 14).is_empty());
}

#[test]
fn accepting_a_suggestion_replaces_the_prefix_and_returns_the_cursor() {
    let (mut p, _, tab) = with_schema();
    p.tab_mut(tab).expect("tab").text = "SELECT * FROM cu WHERE 1=1".into();
    let s = p.suggestions(tab, 16).remove(0);
    let cursor = p.accept_suggestion(tab, &s);
    assert_eq!(
        p.selected_tab().map(|t| t.text.as_str()),
        Some("SELECT * FROM customers c WHERE 1=1")
    );
    assert_eq!(cursor, Some("SELECT * FROM customers c".len()));
}

#[test]
fn stale_suggestions_are_rejected_not_applied() {
    let (mut p, _, tab) = with_schema();
    p.tab_mut(tab).expect("tab").text = "é".into();
    // The range is inside the two-byte character.
    let bad = Suggestion::new(
        1..2,
        "x",
        sql_tools::SuggestionKind::Keyword,
        sql_tools::SuggestionSource::Local,
    );
    assert_eq!(p.accept_suggestion(tab, &bad), None);
    assert_eq!(p.selected_tab().map(|t| t.text.as_str()), Some("é"));
}

#[test]
fn ddl_refreshes_the_schema_but_selects_do_not() {
    let (mut p, session, tab) = with_schema();
    for (sql, refreshes) in [("select 1", false), ("CREATE TABLE t (id int)", true)] {
        p.tab_mut(tab).expect("tab").text = sql.into();
        p.run(tab);
        p.take_commands();
        p.handle(Event::QueryFinished {
            tab,
            result: Ok(result(0)),
        });
        let cmds = p.take_commands();
        let refreshed = cmds
            .iter()
            .any(|c| matches!(c, Command::LoadSchema(s) if *s == session));
        assert_eq!(refreshed, refreshes, "{sql}");
    }
    assert!(
        matches!(p.open[0].schema, Load::Loading),
        "schema marked stale while reloading"
    );
}

#[test]
fn failed_ddl_does_not_refresh() {
    let (mut p, _, tab) = with_schema();
    p.tab_mut(tab).expect("tab").text = "DROP TABLE nope".into();
    p.run(tab);
    p.take_commands();
    p.handle(Event::QueryFinished {
        tab,
        result: Err("no such table".into()),
    });
    assert!(
        !p.take_commands()
            .iter()
            .any(|c| matches!(c, Command::LoadSchema(_)))
    );
}

#[test]
fn editing_while_a_ddl_runs_does_not_change_what_is_checked() {
    let (mut p, _, tab) = with_schema();
    p.tab_mut(tab).expect("tab").text = "DROP TABLE t".into();
    p.run(tab);
    p.take_commands();
    p.tab_mut(tab).expect("tab").text = "select 1".into(); // edited after sending
    p.handle(Event::QueryFinished {
        tab,
        result: Ok(result(0)),
    });
    assert!(
        p.take_commands()
            .iter()
            .any(|c| matches!(c, Command::LoadSchema(_)))
    );
}

#[test]
fn dialect_follows_the_connections_driver() {
    let mut dialect = Dialect::ANSI;
    dialect.name = "special";
    let mut p = Presenter::new(vec![(DriverKind::new("postgres"), dialect)], vec![]);
    let profile = profile();
    let id = profile.id;
    p.handle(Event::Connections(Ok(vec![profile])));
    p.connect(id);
    p.handle(Event::Connected {
        connection: id,
        result: Ok(SessionId(1)),
    });
    let tab = p.selected.expect("tab");
    assert_eq!(p.tab_dialect(tab).name, "special");
    assert_eq!(p.driver_kinds(), vec![DriverKind::new("postgres")]);
}

#[test]
fn popup_shows_while_typing_and_hides_after_escape_until_something_changes() {
    let (mut p, _, tab) = with_schema();
    p.tab_mut(tab).expect("tab").text = "SELECT * FROM cu".into();
    assert_eq!(p.popup(tab, 16).len(), 1);
    p.dismiss_popup(tab, 16);
    assert!(p.popup(tab, 16).is_empty(), "dismissed");
    assert!(p.popup(tab, 15).len() == 1, "moving the cursor reopens it");
    p.tab_mut(tab).expect("tab").text = "SELECT * FROM cuz".into();
    assert!(p.popup(tab, 17).is_empty(), "no table starts with cuz");
}

#[test]
fn popup_needs_a_typed_prefix_unless_requested() {
    let (mut p, _, tab) = with_schema();
    p.tab_mut(tab).expect("tab").text = "SELECT * FROM ".into();
    assert!(p.popup(tab, 14).is_empty(), "nothing typed yet");
    p.request_popup(tab, 14);
    assert_eq!(p.popup(tab, 14).len(), 1, "Ctrl+Space shows it");
    assert!(
        p.popup(tab, 13).is_empty(),
        "request only holds at its cursor"
    );
}

#[test]
fn popup_opens_after_a_dot_and_hides_for_an_exact_single_match() {
    let (mut p, _, tab) = with_schema();
    p.tab_mut(tab).expect("tab").text = "SELECT customers. FROM customers".into();
    assert_eq!(p.popup(tab, 17).len(), 1);
    p.tab_mut(tab).expect("tab").text = "SELECT * FROM customers".into();
    assert!(p.popup(tab, 23).is_empty(), "already fully typed");
}

#[test]
fn selection_wraps_resets_on_change_and_stays_in_range() {
    let (mut p, _, tab) = with_schema();
    p.tab_mut(tab).expect("tab").text = "SELECT  FROM customers".into();
    p.request_popup(tab, 7);
    let n = p.popup(tab, 7).len();
    assert!(n >= 2, "columns and functions");
    p.move_selection(tab, -1, n);
    assert_eq!(p.selected_tab().map(|t| t.completion.selected), Some(n - 1));
    p.move_selection(tab, 1, n);
    assert_eq!(p.selected_tab().map(|t| t.completion.selected), Some(0));
    p.move_selection(tab, 1, n);
    p.tab_mut(tab).expect("tab").text.push(' ');
    p.popup(tab, 7);
    assert_eq!(
        p.selected_tab().map(|t| t.completion.selected),
        Some(0),
        "reset on change"
    );
    p.move_selection(tab, 1, 0); // empty list: no panic
}

pub(super) fn fake_providers() -> Vec<(ProviderId, bool)> {
    vec![
        (ProviderId::new("local"), false),
        (ProviderId::new("cloud"), true),
    ]
}

/// Connected, schema loaded, provider `local` and model `m` chosen.
pub(super) fn ai_ready() -> (Presenter, TabId) {
    let mut p = Presenter::new(
        vec![(DriverKind::new("postgres"), Dialect::ANSI)],
        fake_providers(),
    );
    p.take_commands();
    let profile = profile();
    let id = profile.id;
    p.handle(Event::Connections(Ok(vec![profile])));
    p.connect(id);
    p.handle(Event::Connected {
        connection: id,
        result: Ok(SessionId(1)),
    });
    p.handle(Event::Schema {
        session: SessionId(1),
        result: Ok(schema()),
    });
    p.handle(Event::AiSettings(Ok(AiSettings {
        provider: Some(ProviderId::new("local")),
        model: Some(ModelId::new("m")),
    })));
    let tab = p.selected.expect("tab");
    p.take_commands();
    (p, tab)
}

pub(super) fn only_ask(p: &mut Presenter) -> AiAsk {
    let mut cmds = p.take_commands();
    assert_eq!(cmds.len(), 1, "{cmds:?}");
    match cmds.remove(0) {
        Command::AiAsk(ask) => *ask,
        other => panic!("expected AiAsk, got {other:?}"),
    }
}

pub(super) fn rows(n: usize) -> QueryResult {
    QueryResult {
        columns: vec![domain::ResultColumn {
            name: "name".into(),
            data_type: domain::DataType::new("text"),
        }],
        rows: (0..n)
            .map(|i| vec![domain::Value::Text(format!("secret-{i}"))])
            .collect(),
        ..QueryResult::empty()
    }
}

pub(super) fn reply(text: &str, sql: Option<&str>) -> AssistReply {
    AssistReply {
        text: text.into(),
        sql: sql.map(str::to_owned),
        explanation: String::new(),
        safety: None,
        warning: None,
        usage: None,
    }
}

pub(super) fn titles(p: &Presenter) -> Vec<String> {
    p.palette_items().into_iter().map(|i| i.title).collect()
}

pub(super) fn two_schemas() -> SchemaTree {
    use domain::{Catalog, Schema, Table, TableKind};
    let t = |n: &str| Table::new(n, TableKind::Table);
    SchemaTree {
        search_path: Vec::new(),
        catalogs: vec![Catalog {
            name: "db".into(),
            schemas: vec![
                Schema {
                    name: "commerce".into(),
                    tables: vec![t("a"), t("b")],
                },
                Schema {
                    name: "analytics".into(),
                    tables: vec![t("c")],
                },
                Schema {
                    name: "audit".into(),
                    tables: vec![],
                },
            ],
        }],
    }
}

pub(super) fn instances_ready() -> (Presenter, ConnectionId) {
    let (mut p, id, session, _) = connected();
    p.handle(Event::Schema {
        session,
        result: Ok(two_schemas()),
    });
    (p, id)
}

pub(super) fn ran(p: &mut Presenter, tab: TabId, sql: &str) {
    p.tab_mut(tab).expect("tab").text = sql.into();
    p.run(tab);
    p.take_commands();
    p.handle(Event::QueryFinished {
        tab,
        result: Ok(rows(3)),
    });
    p.take_commands();
}

pub(super) fn destinations() -> Vec<DestinationInfo> {
    vec![
        DestinationInfo {
            name: "Local exports".into(),
            kind: "local".into(),
            location: "/data/exports".into(),
            ..DestinationInfo::default()
        },
        DestinationInfo {
            name: "Analytics archive".into(),
            kind: "s3".into(),
            location: "s3://acme/exports/".into(),
            editable: true,
            ..DestinationInfo::default()
        },
    ]
}

/// A tab that ran `sql` (3 rows) with destinations loaded and the dialog's choices set.
pub(super) fn export_ready(sql: &str) -> (Presenter, TabId) {
    let (mut p, tab) = ai_ready();
    p.handle(Event::Destinations {
        items: destinations(),
        problems: vec![],
        kinds: vec![],
    });
    ran(&mut p, tab, sql);
    (p, tab)
}

pub(super) fn inline_on() -> InlineSettings {
    InlineSettings {
        enabled: true,
        provider: Some(ProviderId::new("local")),
        model: Some(ModelId::new("tiny")),
    }
}

/// Ready presenter with the editor text `text` and the cursor at its end.
pub(super) fn inline_ready(settings: InlineSettings, text: &str) -> (Presenter, TabId) {
    let (mut p, tab) = ai_ready();
    p.handle(Event::InlineSettings(Ok(settings)));
    p.tab_mut(tab).expect("tab").text = text.into();
    p.take_commands();
    (p, tab)
}

pub(super) fn inline_cmds(p: &mut Presenter) -> Vec<Command> {
    p.take_commands()
        .into_iter()
        .filter(|c| matches!(c, Command::InlineSuggest { .. } | Command::InlineCancel(_)))
        .collect()
}

const T: fn(u64) -> Duration = Duration::from_millis;

pub(super) fn completion(text: &str, safety: Option<StatementKind>) -> InlineCompletion {
    InlineCompletion {
        suggestion: Suggestion::new(0..0, text, SuggestionKind::Inline, SuggestionSource::Llm),
        safety,
    }
}

pub(super) fn keyed_schema() -> SchemaTree {
    use domain::{Catalog, Column, DataType, Schema, Table, TableKind};
    let col = |n: &str, ty: &str| Column {
        name: n.into(),
        data_type: DataType::new(ty),
        nullable: true,
        default: None,
    };
    let mut customers = Table::new("customers", TableKind::Table);
    customers.columns = vec![
        col("id", "integer"),
        col("name", "text"),
        col("plan", "text"),
    ];
    customers.primary_key = vec!["id".into()];
    SchemaTree {
        search_path: Vec::new(),
        catalogs: vec![Catalog {
            name: "db".into(),
            schemas: vec![Schema {
                name: "public".into(),
                tables: vec![customers],
            }],
        }],
    }
}

pub(super) fn customers_result() -> QueryResult {
    use domain::{DataType, ResultColumn};
    let c = |n: &str| ResultColumn {
        name: n.into(),
        data_type: DataType::new("text"),
    };
    let row = |id: i64, name: &str, plan: Option<&str>| {
        vec![
            domain::Value::Int(id),
            domain::Value::Text(name.into()),
            plan.map_or(domain::Value::Null, |p| domain::Value::Text(p.into())),
        ]
    };
    QueryResult {
        columns: vec![c("id"), c("name"), c("plan")],
        rows: vec![
            row(1042, "Olivia", Some("Free")),
            row(1041, "Liam", None),
            row(1040, "Emma", Some("Pro")),
        ],
        elapsed: Duration::ZERO,
        ..QueryResult::empty()
    }
}

/// A tab that ran `sql` against a connection whose schema has the keyed `customers` table.
pub(super) fn grid_ready_with(sql: &str, read_only: bool) -> (Presenter, TabId) {
    let mut p = presenter();
    let mut profile = profile();
    profile.set_read_only(read_only);
    let id = profile.id;
    p.handle(Event::Connections(Ok(vec![profile])));
    p.connect(id);
    p.handle(Event::Connected {
        connection: id,
        result: Ok(SessionId(1)),
    });
    p.handle(Event::Schema {
        session: SessionId(1),
        result: Ok(keyed_schema()),
    });
    let tab = p.selected.expect("tab");
    p.tab_mut(tab).expect("tab").text = sql.into();
    p.run(tab);
    p.handle(Event::QueryFinished {
        tab,
        result: Ok(customers_result()),
    });
    p.take_commands();
    (p, tab)
}

pub(super) fn grid_ready() -> (Presenter, TabId) {
    grid_ready_with("SELECT * FROM public.customers", false)
}

pub(super) fn edit(p: &mut Presenter, tab: TabId, row: usize, col: usize, text: &str) {
    p.begin_cell_edit(tab, row, col);
    p.tab_mut(tab).expect("tab").grid.draft = text.into();
    p.commit_cell_edit(tab);
}

pub(super) fn saved_query(
    name: &str,
    text: &str,
    connection: Option<ConnectionId>,
) -> domain::SavedQuery {
    domain::SavedQuery {
        id: domain::SavedQueryId::new(),
        name: name.into(),
        text: text.into(),
        connection,
        updated_at: std::time::UNIX_EPOCH,
    }
}

pub(super) fn with_text(sql: &str) -> (Presenter, TabId) {
    let (mut p, _, _, tab) = connected();
    p.tab_mut(tab).expect("tab").text = sql.into();
    (p, tab)
}

pub(super) fn saved_cmd(
    p: &mut Presenter,
) -> Option<(Option<domain::SavedQueryId>, String, String)> {
    p.take_commands().into_iter().find_map(|c| match c {
        Command::SaveQuery { draft, .. } => Some((draft.id, draft.name, draft.text)),
        _ => None,
    })
}

mod assistant;
mod backup;
mod cells;
mod completion;
mod databases;
mod desktop;
mod export;
mod grid;
mod inline;
mod instances;
mod palette;
mod row_editing;
mod saved;
mod scripts;

#[test]
fn a_declared_connection_cannot_be_edited_deleted_or_given_a_default() {
    let mut p = presenter();
    let mut declared = profile();
    declared.set_declared(true);
    let id = declared.id;
    p.handle(Event::Connections(Ok(vec![declared])));
    p.take_commands();
    p.edit_connection(id);
    p.request_delete_connection(id);
    assert!(p.deleting_connection.is_none());
    p.confirm_delete_connection();
    assert!(p.form.is_none());
    assert!(p.take_commands().is_empty());
}

#[test]
fn problems_of_declared_connections_are_kept_and_shown() {
    let mut p = presenter();
    p.handle(Event::ConnectionProblems(vec!["`a`: broken".into()]));
    assert_eq!(p.connection_problems, ["`a`: broken"]);
    assert_eq!(p.status, Some(Status::Error("`a`: broken".into())));
}

#[test]
fn jobs_of_an_earlier_page_are_listed_and_follow_their_events() {
    use crate::bridge::{JobInfo, JobStatus};
    let info = |job, status| JobInfo {
        job: JobId(job),
        kind: JobKind::Export,
        connection: ConnectionId::new(),
        database: None,
        destination: "Archive".into(),
        label: "a.csv".into(),
        status,
        rows: 10,
        bytes: 20,
        total: None,
        phase: None,
    };
    let running = JobStatus::Running {
        holds_session: false,
    };
    let mut p = presenter();
    p.handle(Event::Jobs(vec![
        info(1, running.clone()),
        info(2, JobStatus::Exported(ExportOutcome::Failed("no".into()))),
    ]));
    assert_eq!(p.jobs.len(), 2);
    assert_eq!(p.jobs[0].state, JobState::Running);
    assert_eq!((p.jobs[0].rows, p.jobs[0].file.as_str()), (10, "a.csv"));
    assert_eq!(p.jobs[1].state, JobState::Failed("no".into()));
    p.handle(Event::ExportProgress {
        job: JobId(1),
        rows: 30,
        bytes: 40,
    });
    // Told again (another page started one): what is listed is not repeated or set back.
    p.handle(Event::Jobs(vec![info(1, running)]));
    assert_eq!((p.jobs.len(), p.jobs[0].rows), (2, 30));
    p.cancel_job(JobId(1));
    assert!(
        p.take_commands()
            .iter()
            .any(|c| matches!(c, Command::CancelExport(JobId(1))))
    );
}

#[test]
fn a_front_end_says_when_typed_passwords_will_not_last() {
    let mut p = presenter();
    assert_eq!(p.secrets_note(), None);
    let info = |secrets_persist| application::usecases::HostInfo {
        hosted: true,
        secrets_persist,
        storage_kinds: Vec::new(),
    };
    p.set_host(info(true));
    assert_eq!(p.secrets_note(), None);
    p.set_host(info(false));
    assert_eq!(p.secrets_note(), Some(SECRETS_IN_MEMORY));
}

#[test]
fn deleting_a_connection_asks_first() {
    let mut p = presenter();
    let of = profile();
    let id = of.id;
    p.handle(Event::Connections(Ok(vec![of])));
    p.take_commands();
    p.request_delete_connection(id);
    assert_eq!(p.deleting_connection, Some(id));
    assert!(p.take_commands().is_empty());
    p.cancel_delete_connection();
    p.confirm_delete_connection();
    assert!(p.take_commands().is_empty());
    p.request_delete_connection(id);
    p.confirm_delete_connection();
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::DeleteConnection(deleted)] if *deleted == id
    ));
    assert!(p.deleting_connection.is_none());
}
