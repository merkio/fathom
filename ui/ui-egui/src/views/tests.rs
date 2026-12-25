//! The views drawn headless: real frames, with pointer and keyboard input, over a presenter
//! whose backend is the test.

use client_core::Command;
use client_core::presenter::{CellView, Presenter};
use domain::{ConnectionProfile, DriverKind};
use eframe::egui::{self, Event, PointerButton, Pos2, RawInput, Rect, Shape, vec2};

fn texts(shape: &Shape, out: &mut Vec<(String, Rect)>) {
    match shape {
        Shape::Text(t) => out.push((
            t.galley.text().to_owned(),
            Rect::from_min_size(t.pos, t.galley.size()),
        )),
        Shape::Vec(shapes) => shapes.iter().for_each(|s| texts(s, out)),
        _ => {}
    }
}

fn frame(ctx: &egui::Context, p: &mut Presenter, events: Vec<Event>) -> Vec<(String, Rect)> {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
        events,
        ..RawInput::default()
    };
    let mut found = Vec::new();
    let mut output = ctx.run_ui(input, |ui| super::show(ui, p));
    for clipped in &output.shapes {
        texts(&clipped.shape, &mut found);
    }
    // Nothing is painted: the font textures are not wanted.
    output.textures_delta.clear();
    found
}

/// Settles the layout, then returns everything written on the screen.
fn draw(ctx: &egui::Context, p: &mut Presenter) -> Vec<(String, Rect)> {
    frame(ctx, p, Vec::new());
    frame(ctx, p, Vec::new())
}

fn shown(drawn: &[(String, Rect)], text: &str) -> bool {
    drawn.iter().any(|(t, _)| t.contains(text))
}

fn click(ctx: &egui::Context, p: &mut Presenter, label: &str) {
    let drawn = draw(ctx, p);
    let at = drawn
        .iter()
        .find(|(t, _)| t == label)
        .unwrap_or_else(|| panic!("no `{label}` on the screen"))
        .1
        .center();
    press(ctx, p, at);
}

fn press(ctx: &egui::Context, p: &mut Presenter, at: Pos2) {
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    frame(ctx, p, vec![Event::PointerMoved(at), button(true)]);
    frame(ctx, p, vec![button(false)]);
}

fn context() -> egui::Context {
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx, application::usecases::ThemePreference::Light);
    ctx
}

#[test]
fn deleting_a_connection_is_asked_about_and_only_yes_deletes() {
    let ctx = context();
    let mut p = Presenter::new(Vec::new(), Vec::new());
    let profile = ConnectionProfile::new("Warehouse", DriverKind::new("postgres"), "db");
    let id = profile.id;
    p.connections = vec![profile];
    p.take_commands();

    p.request_delete_connection(id);
    assert!(shown(&draw(&ctx, &mut p), "Delete `Warehouse`"));
    click(&ctx, &mut p, "Keep it");
    assert_eq!(p.deleting_connection, None);
    assert!(p.take_commands().is_empty());

    p.request_delete_connection(id);
    click(&ctx, &mut p, "Delete connection");
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::DeleteConnection(deleted)] if *deleted == id
    ));
}

#[test]
fn the_viewer_shows_the_value_and_copies_it() {
    let ctx = context();
    let mut p = Presenter::new(Vec::new(), Vec::new());
    p.viewer = Some(CellView {
        column: "payload".into(),
        data_type: "bytea".into(),
        size: "3 bytes".into(),
        text: "00000000  41 42 00".into(),
        null: false,
        binary: true,
    });
    let drawn = draw(&ctx, &mut p);
    for text in ["payload", "bytea, 3 bytes", "41 42 00"] {
        assert!(shown(&drawn, text), "{text}");
    }
    click(&ctx, &mut p, "Copy");
    click(&ctx, &mut p, "Done");
    assert!(p.viewer.is_none());
}

#[test]
fn deleting_a_storage_connection_is_asked_about_and_only_yes_deletes() {
    let ctx = context();
    let mut p = Presenter::new(Vec::new(), Vec::new());
    p.handle(client_core::Event::Destinations {
        items: vec![application::registry::DestinationInfo {
            name: "Archive".into(),
            kind: "s3".into(),
            location: "s3://archive".into(),
            editable: true,
            settings: Default::default(),
        }],
        problems: Vec::new(),
        kinds: vec!["s3".into()],
    });
    p.take_commands();
    p.open_storage_dialog();

    click(&ctx, &mut p, "Delete");
    assert!(p.take_commands().is_empty(), "asked first");
    assert!(shown(
        &draw(&ctx, &mut p),
        "Delete the storage connection `Archive`"
    ));
    click(&ctx, &mut p, "Keep it");
    assert_eq!(p.deleting_storage, None);
    assert!(p.take_commands().is_empty());

    click(&ctx, &mut p, "Delete");
    // Escape takes back the question, not the dialog under it.
    frame(&ctx, &mut p, vec![escape()]);
    assert_eq!(p.deleting_storage, None);
    assert!(p.storage_dialog.is_some());
    assert!(p.take_commands().is_empty());

    click(&ctx, &mut p, "Delete");
    click(&ctx, &mut p, "Delete storage connection");
    assert!(matches!(
        p.take_commands().as_slice(),
        [Command::DeleteStorage(name)] if name == "Archive"
    ));
}

fn escape() -> Event {
    Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Default::default(),
    }
}

fn host(secrets_persist: bool) -> application::usecases::HostInfo {
    application::usecases::HostInfo {
        secrets_persist,
        ..Default::default()
    }
}

#[test]
fn where_secrets_are_kept_in_memory_every_place_that_takes_one_says_so() {
    use client_core::presenter::{RightPanel, SECRETS_IN_MEMORY};
    let said = |drawn: &[(String, Rect)]| shown(drawn, SECRETS_IN_MEMORY);
    for persist in [false, true] {
        let ctx = context();
        let mut p = Presenter::new(Vec::new(), vec![(domain::ProviderId::new("openai"), true)]);
        p.set_host(host(persist));
        p.new_connection_form();
        assert_eq!(said(&draw(&ctx, &mut p)), !persist, "connection form");
        p.cancel_form();

        p.open_storage_dialog();
        assert_eq!(said(&draw(&ctx, &mut p)), !persist, "storage dialog");
        p.close_storage_dialog();

        p.ai_select_provider(domain::ProviderId::new("openai"));
        p.right_panel = RightPanel::Ai;
        p.prefs.side_panel = true;
        assert_eq!(said(&draw(&ctx, &mut p)), !persist, "AI key");
    }
}

/// A connected SQLite server with one table of two columns.
fn with_table(p: &mut Presenter, tables: usize) {
    use client_core::{Event as Backend, SessionId};
    let profile = ConnectionProfile::new("Notes", DriverKind::new("sqlite"), "local");
    let id = profile.id;
    p.handle(Backend::Connections(Ok(vec![profile])));
    p.connect(id);
    p.handle(Backend::Connected {
        connection: id,
        result: Ok(SessionId(1)),
    });
    let column = |name: &str, data_type: &str, nullable| domain::Column {
        name: name.into(),
        data_type: domain::DataType::new(data_type),
        nullable,
        default: None,
    };
    let tables = (0..tables)
        .map(|n| {
            let mut table = domain::Table::new(format!("t{n:05}"), domain::TableKind::Table);
            table.columns = vec![
                column("ident", "integer", false),
                column("body", "text", true),
            ];
            table.primary_key = vec!["ident".into()];
            table
        })
        .collect();
    p.handle(Backend::Schema {
        session: SessionId(1),
        result: Ok(domain::SchemaTree {
            search_path: vec!["main".into()],
            catalogs: vec![domain::Catalog {
                name: "main".into(),
                schemas: vec![domain::Schema {
                    name: "main".into(),
                    tables,
                }],
            }],
        }),
    });
    p.take_commands();
}

#[test]
fn escape_closes_the_preview_of_an_ai_request() {
    let ctx = context();
    let mut p = Presenter::new(Vec::new(), Vec::new());
    p.prefs.side_panel = true;
    p.right_panel = client_core::presenter::RightPanel::Ai;
    p.ai.preview = Some(application::usecases::PromptPreview {
        provider: domain::ProviderId::new("ollama"),
        model: domain::ModelId::new("small"),
        template: "explain/1".into(),
        system: "You explain SQL.".into(),
        messages: Vec::new(),
        includes_sample_rows: false,
        schema_tables_sent: 0,
        schema_tables_total: 0,
    });
    assert!(shown(&draw(&ctx, &mut p), "You explain SQL."));
    frame(&ctx, &mut p, vec![escape()]);
    assert!(p.ai.preview.is_none());
}

#[test]
fn a_table_unfolds_to_its_columns_also_among_thousands() {
    let ctx = context();
    let mut p = Presenter::new(
        vec![(DriverKind::new("sqlite"), domain::Dialect::ANSI)],
        Vec::new(),
    );
    with_table(&mut p, 3000);
    let drawn = draw(&ctx, &mut p);
    assert!(shown(&drawn, "t00000"));
    assert!(!shown(&drawn, "ident"), "folded");
    assert!(
        drawn.iter().filter(|(t, _)| t.starts_with("t0")).count() < 100,
        "only the rows in view are drawn"
    );

    // The arrow unfolds; it does not open the table in the editor.
    let text = p.selected_tab().map(|t| t.text.clone());
    let arrow = drawn
        .iter()
        .filter(|(t, _)| t == "\u{23F5}")
        .map(|(_, r)| r.center())
        .max_by(|a, b| a.x.total_cmp(&b.x).then(b.y.total_cmp(&a.y)))
        .expect("an arrow");
    press(&ctx, &mut p, arrow);
    assert!(p.is_table_expanded(client_core::SessionId(1), "main", "t00000"));
    let drawn = draw(&ctx, &mut p);
    for text in ["ident", "integer not null", "PK", "body", "text"] {
        assert!(shown(&drawn, text), "{text}");
    }
    assert_eq!(p.selected_tab().map(|t| t.text.clone()), text);
}

// ---- the main flows: what a person does, and what the backend is told ----------------------

use client_core::{Event as Backend, SessionId};
use domain::{
    Column, DataType, DatabaseInfo, DatabaseList, DatabaseModel, Dialect, ResultColumn, SchemaTree,
    Table, TableKind, Value,
};

fn key(k: egui::Key, modifiers: egui::Modifiers) -> Vec<Event> {
    vec![Event::Key {
        key: k,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }]
}

fn type_text(ctx: &egui::Context, p: &mut Presenter, text: &str) {
    frame(ctx, p, vec![Event::Text(text.to_owned())]);
}

/// Clicks a field, found by what is written `down` points above it, or in it while it is
/// empty (`down` = 0).
fn click_field(ctx: &egui::Context, p: &mut Presenter, label: &str, down: f32) {
    let drawn = draw(ctx, p);
    let at = drawn
        .iter()
        .find(|(t, _)| t == label)
        .unwrap_or_else(|| panic!("no `{label}` on the screen"))
        .1;
    press(ctx, p, at.left_center() + vec2(12.0, down));
}

/// Clicks the last thing drawn with this text: a button in a dialog or a menu, where the
/// screen under it has the same words.
fn click_last(ctx: &egui::Context, p: &mut Presenter, label: &str) {
    let at = draw(ctx, p)
        .iter()
        .rfind(|(t, _)| t == label)
        .unwrap_or_else(|| panic!("no `{label}` on the screen"))
        .1
        .center();
    press(ctx, p, at);
}

/// The commands sent, without what is saved or read by the way.
fn asked(p: &mut Presenter) -> Vec<Command> {
    let mut commands = p.take_commands();
    commands.retain(|c| !matches!(c, Command::SaveTabs { .. } | Command::LoadHistory(_)));
    commands
}

fn postgres() -> Presenter {
    Presenter::new(
        vec![(
            DriverKind::new("postgres"),
            Dialect {
                databases: DatabaseModel::Isolated,
                ..Dialect::ANSI
            },
        )],
        Vec::new(),
    )
}

fn customers() -> SchemaTree {
    let column = |name: &str, data_type: &str| Column {
        name: name.into(),
        data_type: DataType::new(data_type),
        nullable: false,
        default: None,
    };
    let mut table = Table::new("customers", TableKind::Table);
    table.columns = vec![column("id", "integer"), column("name", "text")];
    table.primary_key = vec!["id".into()];
    SchemaTree {
        search_path: vec!["public".into()],
        catalogs: vec![domain::Catalog {
            name: "shop".into(),
            schemas: vec![domain::Schema {
                name: "public".into(),
                tables: vec![table],
            }],
        }],
    }
}

/// A server with two databases, the session in `shop` with its schema loaded.
fn connected() -> (egui::Context, Presenter, domain::ConnectionId) {
    let ctx = context();
    let mut p = postgres();
    let profile = ConnectionProfile::new("Warehouse", DriverKind::new("postgres"), "db");
    let id = profile.id;
    p.handle(Backend::Connections(Ok(vec![profile])));
    p.connect(id);
    p.handle(Backend::Connected {
        connection: id,
        result: Ok(SessionId(1)),
    });
    let database = |name: &str| DatabaseInfo {
        name: name.into(),
        accessible: true,
        system: false,
    };
    p.handle(Backend::Databases {
        session: SessionId(1),
        result: Ok(DatabaseList {
            current: Some("shop".into()),
            databases: vec![database("shop"), database("app")],
        }),
    });
    p.handle(Backend::Schema {
        session: SessionId(1),
        result: Ok(customers()),
    });
    p.take_commands();
    (ctx, p, id)
}

/// Runs `SELECT * FROM customers` with the keyboard and answers with two rows.
fn with_rows() -> (egui::Context, Presenter, domain::ConnectionId) {
    let (ctx, mut p, id) = connected();
    let tab = p.selected.expect("a tab");
    p.tab_mut(tab).expect("tab").text = "SELECT * FROM customers".into();
    draw(&ctx, &mut p);
    frame(
        &ctx,
        &mut p,
        key(egui::Key::Enter, egui::Modifiers::COMMAND),
    );
    let sent = asked(&mut p);
    assert!(
        matches!(sent.as_slice(), [Command::Execute { text, .. }] if text == "SELECT * FROM customers"),
        "{sent:?}"
    );
    let column = |name: &str, data_type: &str| ResultColumn {
        name: name.into(),
        data_type: DataType::new(data_type),
    };
    p.handle(Backend::QueryFinished {
        tab,
        result: Ok(domain::QueryResult {
            columns: vec![column("id", "integer"), column("name", "text")],
            rows: vec![
                vec![Value::Int(1), Value::Text("Olivia".into())],
                vec![Value::Int(2), Value::Text("Noah".into())],
            ],
            rows_affected: None,
            elapsed: std::time::Duration::from_millis(12),
            truncated: false,
        }),
    });
    p.take_commands();
    (ctx, p, id)
}

#[test]
fn a_new_server_is_saved_with_its_password_and_no_database() {
    let ctx = context();
    let mut p = postgres();
    draw(&ctx, &mut p);
    p.take_commands();
    click(&ctx, &mut p, "Add a database instance");
    click_field(&ctx, &mut p, "Instance name", 22.0);
    type_text(&ctx, &mut p, "Warehouse");
    click_field(&ctx, &mut p, "Username", 22.0);
    type_text(&ctx, &mut p, "alice");
    click_field(&ctx, &mut p, "Password", 22.0);
    type_text(&ctx, &mut p, "s3cret");
    click(&ctx, &mut p, "Connect & choose databases");
    let sent = p.take_commands();
    let [Command::SaveConnection { profile, password }] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert_eq!(
        (profile.name.as_str(), profile.username.as_str()),
        ("Warehouse", "alice")
    );
    assert_eq!(profile.database, None);
    assert!(password.is_some());
}

#[test]
fn the_explorer_unfolds_the_tabs_database_and_a_click_folds_it() {
    let (ctx, mut p, _) = connected();
    // The explorer's row, not the same word in a sentence elsewhere.
    let listed = |drawn: &[(String, Rect)]| drawn.iter().any(|(t, _)| t == "customers");
    // Folding is animated.
    ctx.all_styles_mut(|style| style.animation_time = 0.0);
    let drawn = draw(&ctx, &mut p);
    assert!(listed(&drawn), "the current database is open");
    // The tab in another database: this one folds, and unfolds again when the tab is back,
    // although it was drawn folded meanwhile.
    let tab = p.selected.expect("a tab");
    p.tab_mut(tab).expect("tab").database = Some("app".into());
    assert!(!listed(&draw(&ctx, &mut p)));
    p.tab_mut(tab).expect("tab").database = Some("shop".into());
    assert!(listed(&draw(&ctx, &mut p)));
    // By its name it folds, and stays folded.
    let at = draw(&ctx, &mut p)
        .into_iter()
        .find(|(t, r)| t == "shop" && r.left() < 250.0)
        .expect("the database in the explorer")
        .1
        .center();
    press(&ctx, &mut p, at);
    assert!(!listed(&draw(&ctx, &mut p)));
}

#[test]
fn a_query_is_completed_and_run_with_the_keyboard() {
    let (ctx, mut p, _) = connected();
    click_field(&ctx, &mut p, "SELECT ...", 0.0);
    type_text(&ctx, &mut p, "SELECT * FROM custom");
    let drawn = draw(&ctx, &mut p);
    assert!(shown(&drawn, "tbl"), "the popup: {drawn:?}");
    frame(&ctx, &mut p, key(egui::Key::Tab, egui::Modifiers::NONE));
    let text = p.selected_tab().expect("tab").text.clone();
    assert!(text.starts_with("SELECT * FROM customers"), "{text}");
    asked(&mut p);
    frame(
        &ctx,
        &mut p,
        key(egui::Key::Enter, egui::Modifiers::COMMAND),
    );
    assert!(matches!(
        asked(&mut p).as_slice(),
        [Command::Execute { .. }]
    ));
}

#[test]
fn an_edited_row_is_written_only_when_the_review_is_confirmed() {
    let (ctx, mut p, _) = with_rows();
    let at = draw(&ctx, &mut p)
        .into_iter()
        .find(|(t, _)| t == "Olivia")
        .expect("the cell")
        .1
        .center();
    press(&ctx, &mut p, at);
    press(&ctx, &mut p, at);
    draw(&ctx, &mut p);
    frame(&ctx, &mut p, key(egui::Key::A, egui::Modifiers::COMMAND));
    type_text(&ctx, &mut p, "Olive");
    frame(&ctx, &mut p, key(egui::Key::Enter, egui::Modifiers::NONE));
    assert!(shown(&draw(&ctx, &mut p), "1 pending change"));
    assert!(asked(&mut p).is_empty(), "staging sends nothing");
    frame(
        &ctx,
        &mut p,
        key(
            egui::Key::Enter,
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        ),
    );
    assert!(shown(&draw(&ctx, &mut p), "Review changes"));
    assert!(asked(&mut p).is_empty());
    click(&ctx, &mut p, "Apply 1 change");
    assert!(matches!(
        asked(&mut p).as_slice(),
        [Command::ApplyChanges { .. }]
    ));
}

fn folder(p: &mut Presenter) {
    p.handle(Backend::Destinations {
        items: vec![application::registry::DestinationInfo {
            name: "Archive".into(),
            kind: "local".into(),
            location: "/archive".into(),
            ..Default::default()
        }],
        problems: Vec::new(),
        kinds: vec!["local".into()],
    });
}

#[test]
fn a_table_is_exported_from_its_menu() {
    let (ctx, mut p, _) = connected();
    folder(&mut p);
    let at = draw(&ctx, &mut p)
        .into_iter()
        .find(|(t, r)| t == "customers" && r.left() < 250.0)
        .expect("the table")
        .1
        .center();
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Default::default(),
    };
    frame(&ctx, &mut p, vec![Event::PointerMoved(at), button(true)]);
    frame(&ctx, &mut p, vec![button(false)]);
    click(&ctx, &mut p, "Export...");
    assert!(shown(&draw(&ctx, &mut p), "customers.csv"));
    click_last(&ctx, &mut p, "Export table");
    let sent = asked(&mut p);
    assert!(
        matches!(sent.as_slice(), [Command::StartExport { destination, .. }] if destination == "Archive"),
        "{sent:?}"
    );
}

#[test]
fn a_backup_is_started_and_restored_only_after_its_review() {
    let (ctx, mut p, id) = connected();
    folder(&mut p);
    p.open_backup_dialog(Some(id), Some("shop"));
    p.handle(Backend::BackupOptions {
        connection: id,
        database: "shop".into(),
        result: Ok(application::usecases::BackupOptions {
            capabilities: domain::BackupCapabilities {
                contents: domain::BackupContent::ALL.into(),
                choose_tables: false,
                formats: vec![domain::DumpFormat::new("custom", "Custom", "dump", false)],
                restore_owners: false,
                notes: Vec::new(),
            },
            tables: Vec::new(),
        }),
    });
    p.take_commands();
    click(&ctx, &mut p, "Back up");
    assert!(matches!(
        asked(&mut p).as_slice(),
        [Command::StartBackup { .. }]
    ));

    p.jobs_open = false;
    p.open_restore_dialog(Some(id), None);
    p.handle(Backend::Backups {
        destination: "Archive".into(),
        result: Ok(application::usecases::BackupList {
            entries: Vec::new(),
            truncated: false,
        }),
    });
    asked(&mut p);
    assert!(shown(&draw(&ctx, &mut p), "There are no backups here yet."));
    // Nothing chosen: there is nothing to review.
    click(&ctx, &mut p, "Review restore");
    assert!(asked(&mut p).is_empty());
    frame(&ctx, &mut p, vec![escape()]);
    assert!(p.restore_dialog.is_none());
}

#[test]
fn a_storage_connection_is_added_and_escape_leaves_its_form_first() {
    let ctx = context();
    let mut p = postgres();
    folder(&mut p);
    p.open_storage_dialog();
    click(&ctx, &mut p, "+ Add");
    click_last(&ctx, &mut p, "Local folder");
    assert!(p.storage_form.is_some());
    frame(&ctx, &mut p, vec![escape()]);
    assert!(p.storage_form.is_none() && p.storage_dialog.is_some());

    click(&ctx, &mut p, "+ Add");
    click_last(&ctx, &mut p, "Local folder");
    click_field(&ctx, &mut p, "Analytics archive", 0.0);
    type_text(&ctx, &mut p, "disk");
    click_field(&ctx, &mut p, "/home/me/fathom-exports", 0.0);
    type_text(&ctx, &mut p, "/tmp/out");
    p.take_commands();
    click_last(&ctx, &mut p, "Save");
    let sent = asked(&mut p);
    assert!(
        matches!(sent.as_slice(), [Command::SaveStorage(d)] if d.name == "disk"),
        "{sent:?}"
    );
}

#[test]
fn a_query_is_saved_under_a_name() {
    let (ctx, mut p, _) = connected();
    let tab = p.selected.expect("a tab");
    p.tab_mut(tab).expect("tab").text = "SELECT 1".into();
    draw(&ctx, &mut p);
    frame(&ctx, &mut p, key(egui::Key::S, egui::Modifiers::COMMAND));
    draw(&ctx, &mut p);
    type_text(&ctx, &mut p, "one");
    frame(&ctx, &mut p, key(egui::Key::Enter, egui::Modifiers::NONE));
    let sent = asked(&mut p);
    assert!(
        matches!(sent.as_slice(), [Command::SaveQuery { draft, .. }] if draft.name == "one"),
        "{sent:?}"
    );
}

#[test]
fn the_palette_opens_a_table_without_running_it() {
    let (ctx, mut p, _) = connected();
    draw(&ctx, &mut p);
    frame(&ctx, &mut p, key(egui::Key::K, egui::Modifiers::COMMAND));
    draw(&ctx, &mut p);
    type_text(&ctx, &mut p, "custom");
    draw(&ctx, &mut p);
    frame(&ctx, &mut p, key(egui::Key::Enter, egui::Modifiers::NONE));
    assert!(p.palette.is_none());
    let text = p.selected_tab().expect("tab").text.clone();
    assert!(text.contains("\"public\".\"customers\""), "{text}");
    assert!(asked(&mut p).is_empty(), "nothing runs");
}

#[test]
fn a_script_is_saved_to_a_storage_and_escape_takes_back_a_question_first() {
    let (ctx, mut p, _) = connected();
    folder(&mut p);
    let tab = p.selected.expect("a tab");
    p.tab_mut(tab).expect("tab").text = "SELECT 1".into();
    click(&ctx, &mut p, "Save to storage");
    click_field(&ctx, &mut p, "script.sql", 0.0);
    type_text(&ctx, &mut p, "report");
    p.take_commands();
    click_last(&ctx, &mut p, "Save");
    assert!(matches!(
        asked(&mut p).as_slice(),
        [Command::SaveScript { .. }]
    ));
    frame(&ctx, &mut p, vec![escape()]);
    assert!(p.scripts.is_none());

    click(&ctx, &mut p, "Open from storage");
    p.handle(Backend::Scripts {
        destination: "Archive".into(),
        result: Ok(application::ports::Listing {
            files: vec![application::ports::StoredFile {
                path: "a.sql".into(),
                size: 8,
                modified: None,
            }],
            truncated: false,
        }),
    });
    p.request_delete_script("a.sql");
    assert!(shown(
        &draw(&ctx, &mut p),
        "Delete `a.sql` from the storage?"
    ));
    frame(&ctx, &mut p, vec![escape()]);
    assert!(
        p.scripts
            .as_ref()
            .is_some_and(|d| d.confirm_delete.is_none())
    );
    frame(&ctx, &mut p, vec![escape()]);
    assert!(p.scripts.is_none());
}
