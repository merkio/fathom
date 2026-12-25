use domain::{Catalog, DatabaseInfo, DatabaseList, DatabaseModel, Schema, Table, TableKind};

use super::*;
use crate::presenter::DatabaseState;

const PG: &str = "postgres";
const MY: &str = "mysql";
const LITE: &str = "sqlite";

fn dialect(databases: DatabaseModel) -> Dialect {
    Dialect {
        databases,
        ..Dialect::ANSI
    }
}

fn info(name: &str, accessible: bool, system: bool) -> DatabaseInfo {
    DatabaseInfo {
        name: name.into(),
        accessible,
        system,
    }
}

/// `app`, `shop`, an empty one, one without access and a system one.
fn list(current: Option<&str>) -> DatabaseList {
    DatabaseList {
        current: current.map(str::to_owned),
        databases: vec![
            info("app", true, false),
            info("empty", true, false),
            info("locked", false, false),
            info("shop", true, false),
            info("sys", true, true),
        ],
    }
}

fn tree(schemas: &[(&str, &[&str])]) -> SchemaTree {
    SchemaTree {
        search_path: Vec::new(),
        catalogs: vec![Catalog {
            name: "server".into(),
            schemas: schemas
                .iter()
                .map(|(name, tables)| Schema {
                    name: (*name).into(),
                    tables: tables
                        .iter()
                        .map(|t| {
                            let mut table = Table::new(*t, TableKind::Table);
                            table.columns = vec![domain::Column {
                                name: "id".into(),
                                data_type: domain::DataType::new("integer"),
                                nullable: false,
                                default: None,
                            }];
                            table.primary_key = vec!["id".into()];
                            table
                        })
                        .collect(),
                })
                .collect(),
        }],
    }
}

struct Server {
    p: Presenter,
    id: ConnectionId,
    tab: TabId,
}

/// Connected to `app`, its list and schema loaded, nothing stored about the tabs yet.
fn server(kind: &str, database: Option<&str>) -> Server {
    let mut p = Presenter::new(
        vec![
            (DriverKind::new(PG), dialect(DatabaseModel::Isolated)),
            (DriverKind::new(MY), dialect(DatabaseModel::Shared)),
            (DriverKind::new(LITE), dialect(DatabaseModel::Single)),
        ],
        vec![],
    );
    let mut profile = ConnectionProfile::new("main", DriverKind::new(kind), "localhost");
    profile.database = database.map(str::to_owned);
    let id = profile.id;
    p.handle(Event::Connections(Ok(vec![profile])));
    p.connect(id);
    p.handle(Event::Connected {
        connection: id,
        result: Ok(SessionId(1)),
    });
    let tab = p.selected.expect("tab");
    Server { p, id, tab }
}

fn ready(kind: &str) -> Server {
    let mut s = server(kind, Some("app"));
    s.p.handle(Event::Databases {
        session: SessionId(1),
        result: Ok(list(Some("app"))),
    });
    let schema = if kind == MY {
        tree(&[("app", &["users"]), ("shop", &["orders"])])
    } else {
        tree(&[("public", &["users"])])
    };
    s.p.handle(Event::Schema {
        session: SessionId(1),
        result: Ok(schema),
    });
    s.p.take_commands();
    s
}

fn opened(s: &mut Server, database: &str, session: u64) {
    s.p.handle(Event::DatabaseOpened {
        connection: s.id,
        database: database.into(),
        result: Ok(SessionId(session)),
    });
}

fn tab(p: &Presenter, id: TabId) -> &QueryTab {
    p.tabs.iter().find(|t| t.id == id).expect("tab")
}

fn text(p: &mut Presenter, id: TabId, sql: &str) {
    p.tab_mut(id).expect("tab").text = sql.into();
}

fn executes(commands: &[Command]) -> Vec<(SessionId, String)> {
    commands
        .iter()
        .filter_map(|c| match c {
            Command::Execute { session, text, .. } => Some((*session, text.clone())),
            _ => None,
        })
        .collect()
}

fn opens(commands: &[Command]) -> Vec<String> {
    commands
        .iter()
        .filter_map(|c| match c {
            Command::OpenDatabase { database, .. } => Some(database.clone()),
            _ => None,
        })
        .collect()
}

fn node_names(p: &Presenter, id: ConnectionId) -> Vec<String> {
    p.explorer_databases(id)
        .expect("database level")
        .into_iter()
        .map(|n| n.name)
        .collect()
}

fn state(p: &Presenter, id: ConnectionId, name: &str) -> DatabaseState {
    p.explorer_databases(id)
        .expect("database level")
        .into_iter()
        .find(|n| n.name == name)
        .expect("node")
        .state
}

#[test]
fn connecting_also_asks_for_the_databases_and_the_stored_tabs() {
    let mut s = server(PG, Some("app"));
    let commands = s.p.take_commands();
    let tail: Vec<_> = commands.iter().rev().take(2).collect();
    assert!(matches!(tail[0], Command::LoadTabs(c) if *c == s.id));
    assert!(matches!(tail[1], Command::LoadDatabases(SessionId(1))));
    assert_eq!(tab(&s.p, s.tab).database.as_deref(), Some("app"));
}

#[test]
fn the_server_says_which_database_the_session_is_in() {
    let mut s = server(PG, None);
    assert_eq!(tab(&s.p, s.tab).database, None);
    s.p.handle(Event::Databases {
        session: SessionId(1),
        result: Ok(list(Some("postgres"))),
    });
    assert_eq!(tab(&s.p, s.tab).database.as_deref(), Some("postgres"));
    assert_eq!(s.p.open[0].database.as_deref(), Some("postgres"));
}

#[test]
fn switching_opens_the_database_once_and_runs_nothing_meanwhile() {
    let mut s = ready(PG);
    text(&mut s.p, s.tab, "select 1");
    let other = s.p.new_tab(SessionId(1)).expect("tab");
    s.p.take_commands();
    s.p.switch_database(s.tab, "shop");
    s.p.switch_database(other, "shop");
    s.p.switch_database(s.tab, "shop");
    assert_eq!(opens(&s.p.take_commands()), ["shop"], "no duplicates");
    s.p.run(s.tab);
    assert!(executes(&s.p.take_commands()).is_empty());
    assert_eq!(tab(&s.p, s.tab).database.as_deref(), Some("app"));

    opened(&mut s, "shop", 2);
    for id in [s.tab, other] {
        assert_eq!(tab(&s.p, id).session, Some(SessionId(2)));
        assert_eq!(tab(&s.p, id).database.as_deref(), Some("shop"));
        assert_eq!(tab(&s.p, id).switching, None);
    }
    s.p.take_commands();
    s.p.run(s.tab);
    assert_eq!(
        executes(&s.p.take_commands()),
        [(SessionId(2), "select 1".to_owned())]
    );
    // Both databases are open now, so switching is immediate.
    s.p.switch_database(other, "app");
    assert!(opens(&s.p.take_commands()).is_empty());
    assert_eq!(tab(&s.p, other).session, Some(SessionId(1)));
}

#[test]
fn a_failed_switch_leaves_the_tab_where_it_was_and_says_why() {
    let mut s = ready(PG);
    text(&mut s.p, s.tab, "select 1");
    s.p.switch_database(s.tab, "shop");
    s.p.handle(Event::DatabaseOpened {
        connection: s.id,
        database: "shop".into(),
        result: Err("permission denied".into()),
    });
    let t = tab(&s.p, s.tab);
    assert_eq!(
        (t.session, t.database.as_deref(), t.switching.as_deref()),
        (Some(SessionId(1)), Some("app"), None)
    );
    assert!(matches!(&s.p.status, Some(Status::Error(m)) if m.contains("permission denied")));
    assert_eq!(
        state(&s.p, s.id, "shop"),
        DatabaseState::Failed("permission denied".into())
    );
    s.p.take_commands();
    s.p.run(s.tab);
    assert_eq!(executes(&s.p.take_commands())[0].0, SessionId(1));
}

#[test]
fn switching_is_refused_while_a_query_runs() {
    let mut s = ready(PG);
    text(&mut s.p, s.tab, "select 1");
    s.p.run(s.tab);
    s.p.take_commands();
    s.p.switch_database(s.tab, "shop");
    assert!(s.p.take_commands().is_empty());
    assert_eq!(tab(&s.p, s.tab).switching, None);
    assert!(matches!(&s.p.status, Some(Status::Error(m)) if m.contains("finish")));
}

/// A tab with a result and one staged edit, on a server with several databases.
fn with_staged_edit() -> Server {
    let mut s = ready(PG);
    s.p.handle(Event::Schema {
        session: SessionId(1),
        result: Ok(keyed_schema()),
    });
    text(&mut s.p, s.tab, "SELECT * FROM public.customers");
    s.p.run(s.tab);
    s.p.handle(Event::QueryFinished {
        tab: s.tab,
        result: Ok(customers_result()),
    });
    edit(&mut s.p, s.tab, 0, 1, "Olive");
    s.p.take_commands();
    s
}

#[test]
fn staged_edits_are_dropped_only_after_confirming_and_after_the_switch() {
    let mut s = with_staged_edit();
    s.p.switch_database(s.tab, "shop");
    assert_eq!(s.p.confirm_switch, Some((s.tab, "shop".into())));
    assert!(
        s.p.take_commands().is_empty(),
        "nothing happens before the answer"
    );
    s.p.cancel_database_switch();
    assert!(tab(&s.p, s.tab).grid.has_pending());

    s.p.switch_database(s.tab, "shop");
    s.p.confirm_database_switch();
    assert_eq!(opens(&s.p.take_commands()), ["shop"]);
    assert!(
        tab(&s.p, s.tab).grid.has_pending(),
        "kept until the switch happens"
    );
    // Nothing can be applied to the old database while the tab waits.
    s.p.apply_staged(s.tab);
    assert!(s.p.take_commands().is_empty());

    opened(&mut s, "shop", 2);
    let t = tab(&s.p, s.tab);
    assert!(!t.grid.has_pending());
    assert!(matches!(t.state, TabState::Idle));
}

#[test]
fn a_failed_switch_keeps_the_staged_edits() {
    let mut s = with_staged_edit();
    s.p.switch_database(s.tab, "shop");
    s.p.confirm_database_switch();
    s.p.handle(Event::DatabaseOpened {
        connection: s.id,
        database: "shop".into(),
        result: Err("down".into()),
    });
    assert!(tab(&s.p, s.tab).grid.has_pending());
    assert!(matches!(tab(&s.p, s.tab).state, TabState::Done(_)));
}

#[test]
fn disconnecting_closes_every_session_and_a_late_one_too() {
    let mut s = ready(PG);
    s.p.switch_database(s.tab, "shop");
    opened(&mut s, "shop", 2);
    s.p.switch_database(s.tab, "empty");
    s.p.take_commands();
    s.p.disconnect(SessionId(2));
    let closed: Vec<_> =
        s.p.take_commands()
            .into_iter()
            .filter_map(|c| match c {
                Command::Disconnect(session) => Some(session),
                _ => None,
            })
            .collect();
    assert_eq!(closed, [SessionId(1), SessionId(2)]);
    s.p.open_database(s.id, "empty");
    assert!(
        opens(&s.p.take_commands()).is_empty(),
        "nothing is opened while closing"
    );
    s.p.handle(Event::Disconnected(SessionId(1)));
    s.p.handle(Event::Disconnected(SessionId(2)));
    assert!(s.p.open.is_empty() && s.p.tabs.is_empty());
    s.p.take_commands();
    opened(&mut s, "empty", 3);
    assert!(s.p.open.is_empty());
    assert!(matches!(
        s.p.take_commands().as_slice(),
        [Command::Disconnect(SessionId(3))]
    ));
}

#[test]
fn set_as_default_saves_and_updates_the_profile() {
    let mut s = ready(PG);
    assert!(!s.p.can_set_default(s.tab), "already the default");
    s.p.switch_database(s.tab, "shop");
    opened(&mut s, "shop", 2);
    s.p.take_commands();
    assert!(s.p.can_set_default(s.tab));
    s.p.set_default_database(s.tab);
    assert!(matches!(
        s.p.take_commands().as_slice(),
        [Command::SetDefaultDatabase { database, .. }] if database == "shop"
    ));
    let mut saved = s.p.connections[0].clone();
    saved.database = Some("shop".into());
    s.p.handle(Event::DefaultDatabaseSaved(Ok(saved)));
    assert_eq!(s.p.connections[0].database.as_deref(), Some("shop"));
    assert!(!s.p.can_set_default(s.tab));
    s.p.handle(Event::DefaultDatabaseSaved(Err("disk".into())));
    assert!(matches!(&s.p.status, Some(Status::Error(m)) if m.contains("disk")));
}

#[test]
fn single_database_engines_offer_no_choice() {
    let mut s = server(LITE, Some("/tmp/a.db"));
    s.p.handle(Event::Databases {
        session: SessionId(1),
        result: Ok(DatabaseList {
            current: Some("main".into()),
            databases: vec![info("main", true, false)],
        }),
    });
    s.p.take_commands();
    assert_eq!(tab(&s.p, s.tab).database, None);
    assert!(s.p.databases_for_tab(s.tab).is_empty());
    assert!(!s.p.can_set_default(s.tab));
    assert!(s.p.explorer_databases(s.id).is_none());
    s.p.switch_database(s.tab, "main");
    assert!(s.p.take_commands().is_empty());
}

#[test]
fn a_lone_use_switches_the_tab_on_a_shared_engine_instead_of_running() {
    let mut s = ready(MY);
    text(&mut s.p, s.tab, "USE shop;");
    s.p.run(s.tab);
    let commands = s.p.take_commands();
    assert!(executes(&commands).is_empty());
    assert_eq!(opens(&commands), ["shop"]);
    opened(&mut s, "shop", 2);
    assert_eq!(tab(&s.p, s.tab).database.as_deref(), Some("shop"));
}

#[test]
fn use_runs_as_written_where_databases_are_isolated() {
    let mut s = ready(PG);
    text(&mut s.p, s.tab, "USE shop");
    s.p.run(s.tab);
    assert_eq!(executes(&s.p.take_commands()).len(), 1);
}

#[test]
fn after_a_script_with_use_nothing_runs_until_the_database_is_known() {
    let mut s = ready(MY);
    let other = s.p.new_tab(SessionId(1)).expect("tab");
    text(&mut s.p, s.tab, "USE shop; SELECT 1");
    text(&mut s.p, other, "SELECT 2");
    s.p.take_commands();
    s.p.run(s.tab);
    assert_eq!(executes(&s.p.take_commands()).len(), 1);
    s.p.run(other);
    assert!(executes(&s.p.take_commands()).is_empty(), "shared session");

    s.p.handle(Event::QueryFinished {
        tab: s.tab,
        result: Err("half way".into()),
    });
    assert!(
        s.p.take_commands()
            .iter()
            .any(|c| matches!(c, Command::LoadDatabases(SessionId(1)))),
        "reloaded even after a failure"
    );
    s.p.run(other);
    assert!(executes(&s.p.take_commands()).is_empty());

    s.p.handle(Event::Databases {
        session: SessionId(1),
        result: Ok(list(Some("shop"))),
    });
    for id in [s.tab, other] {
        assert_eq!(tab(&s.p, id).database.as_deref(), Some("shop"));
    }
    s.p.run(other);
    assert_eq!(executes(&s.p.take_commands()).len(), 1);
}

#[test]
fn a_use_script_is_refused_while_another_tab_uses_the_session() {
    let mut s = ready(MY);
    let other = s.p.new_tab(SessionId(1)).expect("tab");
    text(&mut s.p, s.tab, "SELECT sleep(9)");
    text(&mut s.p, other, "USE shop; SELECT 1");
    s.p.run(s.tab);
    s.p.take_commands();
    s.p.run(other);
    assert!(s.p.take_commands().is_empty());
}

#[test]
fn creating_or_dropping_a_database_reloads_the_list() {
    for (kind, sql) in [(PG, "CREATE DATABASE x"), (MY, "DROP DATABASE x")] {
        let mut s = ready(kind);
        ran(&mut s.p, s.tab, "select 1");
        text(&mut s.p, s.tab, sql);
        s.p.run(s.tab);
        s.p.take_commands();
        s.p.handle(Event::QueryFinished {
            tab: s.tab,
            result: Ok(result(0)),
        });
        assert!(
            s.p.take_commands()
                .iter()
                .any(|c| matches!(c, Command::LoadDatabases(SessionId(1)))),
            "{sql}"
        );
    }
}

#[test]
fn a_shared_engines_grid_edits_only_the_sessions_database() {
    let mut s = ready(MY);
    s.p.handle(Event::Schema {
        session: SessionId(1),
        result: Ok(tree(&[("another", &["users"]), ("app", &["users"])])),
    });
    ran_rows(&mut s, "SELECT * FROM users");
    assert_eq!(
        s.p.grid_source(s.tab).map(|g| g.schema),
        Some("app".into()),
        "not the namesake listed first"
    );
}

fn ran_rows(s: &mut Server, sql: &str) {
    text(&mut s.p, s.tab, sql);
    s.p.run(s.tab);
    s.p.handle(Event::QueryFinished {
        tab: s.tab,
        result: Ok(customers_result()),
    });
    s.p.take_commands();
}

#[test]
fn the_selector_hides_system_and_locked_databases_unless_asked() {
    let mut s = ready(PG);
    let names = |p: &Presenter, id| {
        p.databases_for_tab(id)
            .into_iter()
            .map(|d| d.name)
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&s.p, s.tab), ["app", "empty", "shop"]);
    assert_eq!(node_names(&s.p, s.id), ["app", "empty", "shop"]);
    s.p.toggle_all_databases();
    assert!(matches!(
        s.p.take_commands().as_slice(),
        [Command::SaveUiPrefs(prefs)] if prefs.all_databases
    ));
    assert_eq!(
        names(&s.p, s.tab),
        ["app", "empty", "locked", "shop", "sys"]
    );
    assert_eq!(node_names(&s.p, s.id).len(), 5);
    s.p.reset_layout();
    assert!(s.p.prefs.all_databases, "not part of the layout");
}

#[test]
fn an_isolated_database_opens_when_expanded_and_shows_its_own_schemas() {
    let mut s = ready(PG);
    assert_eq!(state(&s.p, s.id, "app"), DatabaseState::Ready);
    assert_eq!(state(&s.p, s.id, "shop"), DatabaseState::Closed);
    s.p.open_database(s.id, "shop");
    s.p.open_database(s.id, "shop");
    assert_eq!(state(&s.p, s.id, "shop"), DatabaseState::Opening);
    assert_eq!(opens(&s.p.take_commands()), ["shop"]);
    opened(&mut s, "shop", 2);
    assert_eq!(state(&s.p, s.id, "shop"), DatabaseState::Loading);
    s.p.handle(Event::Schema {
        session: SessionId(2),
        result: Err("boom".into()),
    });
    assert_eq!(
        state(&s.p, s.id, "shop"),
        DatabaseState::Failed("boom".into())
    );
    s.p.handle(Event::Schema {
        session: SessionId(2),
        result: Ok(tree(&[("sales", &["orders"])])),
    });
    let nodes = s.p.explorer_databases(s.id).expect("nodes");
    let shop = nodes.iter().find(|n| n.name == "shop").expect("shop");
    assert_eq!(shop.session, Some(SessionId(2)));
    assert_eq!(shop.schemas[0].name, "sales");
}

#[test]
fn closing_a_database_keeps_its_tabs_which_reopen_it() {
    let mut s = ready(PG);
    assert!(!s.p.can_close_database(s.id, "app"), "the only session");
    s.p.switch_database(s.tab, "shop");
    opened(&mut s, "shop", 2);
    text(&mut s.p, s.tab, "select 1");
    s.p.take_commands();
    s.p.close_database(s.id, "shop");
    assert!(matches!(
        s.p.take_commands().as_slice(),
        [Command::Disconnect(SessionId(2))]
    ));
    s.p.handle(Event::Disconnected(SessionId(2)));
    assert_eq!(tab(&s.p, s.tab).session, None);
    assert_eq!(tab(&s.p, s.tab).database.as_deref(), Some("shop"));
    assert_eq!(state(&s.p, s.id, "shop"), DatabaseState::Closed);
    s.p.run(s.tab);
    let commands = s.p.take_commands();
    assert_eq!(opens(&commands), ["shop"]);
    assert!(executes(&commands).is_empty());
}

#[test]
fn a_shared_engine_reads_every_database_from_one_session() {
    let mut s = ready(MY);
    assert_eq!(state(&s.p, s.id, "shop"), DatabaseState::Ready);
    assert_eq!(state(&s.p, s.id, "empty"), DatabaseState::Ready);
    let nodes = s.p.explorer_databases(s.id).expect("nodes");
    let shop = nodes.iter().find(|n| n.name == "shop").expect("shop");
    assert_eq!(shop.schemas[0].tables[0].name, "orders");
    assert!(
        nodes
            .iter()
            .find(|n| n.name == "empty")
            .is_some_and(|n| n.schemas.is_empty())
    );
    s.p.toggle_all_databases();
    // A system database is read only by a session of its own.
    assert_eq!(state(&s.p, s.id, "sys"), DatabaseState::Closed);
}

#[test]
fn ddl_on_a_shared_engine_reloads_every_session() {
    let mut s = ready(MY);
    s.p.switch_database(s.tab, "shop");
    opened(&mut s, "shop", 2);
    text(&mut s.p, s.tab, "CREATE TABLE t (id int)");
    s.p.take_commands();
    s.p.run(s.tab);
    s.p.take_commands();
    s.p.handle(Event::QueryFinished {
        tab: s.tab,
        result: Ok(result(0)),
    });
    let loads =
        s.p.take_commands()
            .iter()
            .filter(|c| matches!(c, Command::LoadSchema(_)))
            .count();
    assert_eq!(loads, 2);
}

#[test]
fn the_palette_lists_a_shared_engines_tables_once() {
    let mut s = ready(MY);
    s.p.switch_database(s.tab, "shop");
    opened(&mut s, "shop", 2);
    s.p.handle(Event::Schema {
        session: SessionId(2),
        result: Ok(tree(&[("app", &["users"]), ("shop", &["orders"])])),
    });
    s.p.open_palette();
    s.p.set_palette_query("orders".into());
    let found: Vec<_> =
        s.p.palette_items()
            .into_iter()
            .filter(|i| i.section == "Tables")
            .collect();
    assert_eq!(found.len(), 1);
    assert!(
        matches!(
            found[0].action,
            PaletteAction::OpenTable {
                session: SessionId(2),
                ..
            }
        ),
        "the selected tab's session"
    );
}

#[test]
fn visibility_chooses_databases_on_isolated_engines() {
    let mut s = ready(PG);
    s.p.open_instances(Some(s.id));
    let rows: Vec<_> =
        s.p.visible_database_rows()
            .into_iter()
            .map(|d| (d.name, d.counted))
            .collect();
    assert_eq!(
        rows,
        [
            ("app".to_owned(), true),
            ("empty".to_owned(), false),
            ("shop".to_owned(), false)
        ]
    );
    s.p.toggle_database("empty");
    s.p.save_visibility();
    assert_eq!(node_names(&s.p, s.id), ["app", "shop"]);
}

#[test]
fn choices_saved_as_schema_names_by_older_versions_show_everything() {
    let mut s = ready(PG);
    s.p.handle(Event::Visibility {
        connection: s.id,
        result: Ok(Some(vec!["public".into(), "audit".into()])),
    });
    assert_eq!(node_names(&s.p, s.id), ["app", "empty", "shop"]);
    s.p.open_instances(Some(s.id));
    assert_eq!(s.p.instances.as_ref().map(|i| i.checked.len()), Some(3));
}

#[test]
fn a_dialog_opened_before_the_list_arrived_drops_an_outdated_choice() {
    let mut s = server(PG, Some("app"));
    s.p.handle(Event::Visibility {
        connection: s.id,
        result: Ok(Some(vec!["public".into()])),
    });
    s.p.open_instances(Some(s.id));
    s.p.handle(Event::Databases {
        session: SessionId(1),
        result: Ok(list(Some("app"))),
    });
    assert_eq!(s.p.instances.as_ref().map(|i| i.checked.len()), Some(3));
    // Ticks the user has changed are left alone by a later refresh of the list.
    s.p.toggle_database("shop");
    s.p.handle(Event::Databases {
        session: SessionId(1),
        result: Ok(list(Some("app"))),
    });
    assert_eq!(s.p.instances.as_ref().map(|i| i.checked.len()), Some(2));
}

#[test]
fn a_dialog_opened_before_the_list_arrived_ticks_everything_when_it_does() {
    let mut s = server(PG, Some("app"));
    s.p.open_instances(Some(s.id));
    assert_eq!(s.p.instances.as_ref().map(|i| i.checked.len()), Some(0));
    s.p.handle(Event::Databases {
        session: SessionId(1),
        result: Ok(list(Some("app"))),
    });
    assert_eq!(s.p.instances.as_ref().map(|i| i.checked.len()), Some(3));
    // Once the list is there, unticking everything stays.
    for name in ["app", "empty", "shop"] {
        s.p.toggle_database(name);
    }
    s.p.handle(Event::Databases {
        session: SessionId(1),
        result: Ok(list(Some("app"))),
    });
    assert_eq!(s.p.instances.as_ref().map(|i| i.checked.len()), Some(0));
}

#[test]
fn an_explicitly_empty_choice_still_hides_everything() {
    let mut s = ready(PG);
    s.p.toggle_all_databases();
    s.p.handle(Event::Visibility {
        connection: s.id,
        result: Ok(Some(vec![])),
    });
    assert!(node_names(&s.p, s.id).is_empty());
}

// ---- stored tabs ---------------------------------------------------------------------------

fn saved_tab(title: &str, sql: &str, database: Option<&str>) -> SavedTab {
    SavedTab {
        title: title.into(),
        text: sql.into(),
        database: database.map(str::to_owned),
        saved: None,
    }
}

fn restore(s: &mut Server, tabs: Vec<SavedTab>) {
    s.p.handle(Event::Tabs {
        connection: s.id,
        result: Ok(tabs),
    });
}

fn saves(commands: Vec<Command>) -> Vec<Vec<SavedTab>> {
    commands
        .into_iter()
        .filter_map(|c| match c {
            Command::SaveTabs { tabs, .. } => Some(tabs),
            _ => None,
        })
        .collect()
}

#[test]
fn stored_tabs_replace_the_blank_one_and_open_their_database_only_when_used() {
    let mut s = ready(PG);
    restore(
        &mut s,
        vec![
            saved_tab("one", "select 1", Some("app")),
            saved_tab("two", "select 2", Some("shop")),
        ],
    );
    let titles: Vec<_> = s.p.tabs.iter().map(|t| t.title.clone()).collect();
    assert_eq!(titles, ["one", "two"]);
    let (one, two) = (s.p.tabs[0].id, s.p.tabs[1].id);
    assert_eq!(s.p.selected, Some(one));
    assert!(opens(&s.p.take_commands()).is_empty(), "not selected yet");
    s.p.select_tab(two);
    assert_eq!(opens(&s.p.take_commands()), ["shop"]);
    s.p.run(two);
    assert!(executes(&s.p.take_commands()).is_empty());
    opened(&mut s, "shop", 2);
    assert_eq!(tab(&s.p, two).session, Some(SessionId(2)));
}

#[test]
fn a_restored_tab_whose_database_fails_keeps_it_and_run_retries() {
    let mut s = ready(PG);
    restore(&mut s, vec![saved_tab("two", "drop table x", Some("gone"))]);
    let id = s.p.selected.expect("tab");
    s.p.handle(Event::DatabaseOpened {
        connection: s.id,
        database: "gone".into(),
        result: Err("does not exist".into()),
    });
    assert_eq!(tab(&s.p, id).database.as_deref(), Some("gone"));
    assert_eq!(tab(&s.p, id).session, None);
    s.p.take_commands();
    s.p.run(id);
    let commands = s.p.take_commands();
    assert_eq!(opens(&commands), ["gone"]);
    assert!(executes(&commands).is_empty(), "never somewhere else");
}

#[test]
fn a_restored_tab_waits_to_learn_the_first_sessions_database() {
    let mut s = server(PG, None);
    restore(&mut s, vec![saved_tab("one", "select 1", Some("app"))]);
    assert!(opens(&s.p.take_commands()).is_empty());
    s.p.handle(Event::Databases {
        session: SessionId(1),
        result: Ok(list(Some("app"))),
    });
    assert!(opens(&s.p.take_commands()).is_empty());
    assert_eq!(s.p.tabs[0].session, Some(SessionId(1)));
}

#[test]
fn a_blank_tab_that_was_typed_in_is_kept() {
    let mut s = ready(PG);
    text(&mut s.p, s.tab, "typed early");
    restore(&mut s, vec![saved_tab("one", "select 1", Some("app"))]);
    assert_eq!(s.p.tabs.len(), 2);
    assert_eq!(s.p.selected, Some(s.tab));
}

#[test]
fn tabs_are_saved_when_they_change_at_most_every_two_seconds() {
    let mut s = ready(PG);
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    text(&mut s.p, s.tab, "select 1");
    assert!(
        saves(s.p.take_commands_at(at(0))).is_empty(),
        "not before the stored ones are loaded"
    );
    restore(&mut s, vec![]);
    let first = saves(s.p.take_commands_at(at(10)));
    assert_eq!(first.len(), 1);
    assert_eq!(first[0][0].text, "select 1");
    assert_eq!(first[0][0].database.as_deref(), Some("app"));
    assert!(
        saves(s.p.take_commands_at(at(5000))).is_empty(),
        "unchanged"
    );
    text(&mut s.p, s.tab, "select 2");
    assert_eq!(saves(s.p.take_commands_at(at(5010))).len(), 1);
    text(&mut s.p, s.tab, "select 3");
    assert!(saves(s.p.take_commands_at(at(6000))).is_empty(), "too soon");
    assert_eq!(
        s.p.tabs_save_in(at(6000)),
        Some(Duration::from_millis(1010))
    );
    assert_eq!(saves(s.p.take_commands_at(at(7010))).len(), 1);
    assert_eq!(s.p.tabs_save_in(at(7010)), None);
    s.p.new_tab(SessionId(1));
    assert!(
        saves(s.p.take_commands_at(at(20_000))).is_empty(),
        "empty tabs are skipped"
    );
}

#[test]
fn a_failed_load_of_the_tabs_never_overwrites_them() {
    let mut s = ready(PG);
    s.p.handle(Event::Tabs {
        connection: s.id,
        result: Err("locked".into()),
    });
    text(&mut s.p, s.tab, "select 1");
    assert!(saves(s.p.take_commands()).is_empty());
    s.p.disconnect(SessionId(1));
    assert!(saves(s.p.take_commands()).is_empty());
}

#[test]
fn disconnecting_saves_the_last_changes_and_never_the_emptied_list() {
    let mut s = ready(PG);
    restore(&mut s, vec![saved_tab("one", "select 1", Some("app"))]);
    let id = s.p.selected.expect("tab");
    text(&mut s.p, id, "select 2");
    s.p.disconnect(SessionId(1));
    let saved = saves(s.p.take_commands());
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0][0].text, "select 2");
    s.p.handle(Event::Disconnected(SessionId(1)));
    assert!(s.p.tabs.is_empty());
    let later = Instant::now() + Duration::from_secs(60);
    assert!(saves(s.p.take_commands_at(later)).is_empty());
}
