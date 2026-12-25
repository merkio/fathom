//! The explorer: instances, their schemas and tables as one tree, then saved queries and the
//! link to storage connections (the design's left column).

use eframe::egui::{self, Frame, Margin, Panel, RichText, Sense};

use domain::{ConnectionId, DatabaseModel};

use crate::theme;
use client_core::bridge::SessionId;
use client_core::keymap::Action;
use client_core::presenter::{DatabaseNode, DatabaseState, Load, Presenter};

use super::saved;

/// What the tree asked for this frame. Applied after drawing, because drawing borrows the state.
enum Act {
    Connect(ConnectionId),
    Disconnect(SessionId),
    NewQuery(SessionId),
    Refresh(ConnectionId),
    NewQueryIn(ConnectionId, String),
    OpenDatabase(ConnectionId, String),
    RefreshDatabase(ConnectionId, String),
    CloseDatabase(ConnectionId, String),
    Backup(ConnectionId, Option<String>),
    Restore(ConnectionId, Option<String>),
    Edit(ConnectionId),
    Delete(ConnectionId),
    OpenTable(SessionId, String, String),
    PickTable(SessionId, String, String),
    ExportTable(SessionId, String, String),
}

pub fn show(ui: &mut egui::Ui, p: &mut Presenter) {
    let pal = *theme::palette(ui);

    // Saved queries and the storage link stay at the bottom; the tree scrolls above them.
    Panel::bottom("sidebar_bottom")
        .frame(Frame::NONE)
        .show_separator_line(false)
        .show(ui, |ui| {
            saved::sidebar(ui, p);
            ui.add_space(6.0);
            ui.separator();
            let link = ui.add(
                egui::Button::new(
                    RichText::new("\u{25A4}  Storage connections...").color(pal.text_muted),
                )
                .frame(false),
            );
            if link
                .on_hover_text("Where exports and scripts can be written")
                .clicked()
            {
                p.open_storage_dialog();
            }
        });

    ui.horizontal(|ui| {
        theme::section_label(ui, "Explorer");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(egui::Button::new(RichText::new("+").size(16.0)).frame(false))
                .on_hover_text("Add a database instance")
                .clicked()
            {
                p.new_connection_form();
            }
            ui.label(
                RichText::new(p.keymap.hint(Action::ToggleExplorer).unwrap_or_default())
                    .size(10.5)
                    .color(pal.text_faint),
            );
        });
    });
    ui.add(
        egui::TextEdit::singleline(&mut p.explorer_filter)
            .hint_text("\u{1F50D}  Find an object...")
            .desired_width(f32::INFINITY),
    );
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        theme::section_label(ui, "Instances");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.link("Manage...").clicked() {
                p.open_instances(None);
            }
            let mut all = p.prefs.all_databases;
            if ui
                .checkbox(&mut all, "All databases")
                .on_hover_text("Also list system databases and ones you may not open")
                .changed()
            {
                p.toggle_all_databases();
            }
        });
    });

    let filter = p.explorer_filter.trim().to_lowercase();
    let mut act: Option<Act> = None;
    egui::ScrollArea::vertical()
        .id_salt("explorer_tree")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if p.connections.is_empty() {
                ui.add_space(6.0);
                ui.label(RichText::new("No instances yet.").color(pal.text_muted));
                if ui.link("Add a database instance").clicked() {
                    p.new_connection_form();
                }
            }
            for problem in &p.connection_problems {
                ui.label(RichText::new(problem).size(11.0).color(pal.danger));
            }
            for c in &p.connections {
                instance(ui, p, c.id, &filter, &mut act);
                ui.add_space(4.0);
            }
        });

    match act {
        Some(Act::Connect(id)) => p.connect(id),
        Some(Act::Disconnect(s)) => p.disconnect(s),
        Some(Act::NewQuery(s)) => {
            p.new_tab(s);
        }
        Some(Act::Refresh(id)) => p.refresh_connection(id),
        Some(Act::NewQueryIn(c, db)) => {
            p.new_query_in(c, &db);
        }
        Some(Act::OpenDatabase(c, db)) => p.open_database(c, &db),
        Some(Act::RefreshDatabase(c, db)) => p.refresh_database(c, &db),
        Some(Act::CloseDatabase(c, db)) => p.close_database(c, &db),
        Some(Act::Backup(c, db)) => p.open_backup_dialog(Some(c), db.as_deref()),
        Some(Act::Restore(c, db)) => p.open_restore_dialog(Some(c), db.as_deref()),
        Some(Act::Edit(id)) => p.edit_connection(id),
        Some(Act::Delete(id)) => p.request_delete_connection(id),
        Some(Act::OpenTable(s, schema, table)) => p.open_table(s, &schema, &table),
        Some(Act::PickTable(s, schema, table)) => p.toggle_picked_table(s, &schema, &table),
        Some(Act::ExportTable(s, schema, table)) => p.export_tables(s, &schema, &table),
        None => {}
    }
}

/// Said where a connection from the configuration file would have its edit actions.
const DECLARED: &str = "Declared in fathom.toml";

fn instance(
    ui: &mut egui::Ui,
    p: &Presenter,
    id: ConnectionId,
    filter: &str,
    act: &mut Option<Act>,
) {
    let pal = *theme::palette(ui);
    let Some(c) = p.connections.iter().find(|c| c.id == id) else {
        return;
    };
    let open = p.open.iter().find(|o| o.connection == id);
    let connecting = p.connecting.contains(&id);
    let status = if open.is_some() {
        let place = super::place_label(c);
        if place.is_empty() {
            c.driver_kind.as_str().to_owned()
        } else {
            place
        }
    } else if connecting {
        "Connecting...".to_owned()
    } else {
        format!("{} \u{00B7} Disconnected", c.driver_kind.as_str())
    };
    let declared = c.declared();
    let title = if c.read_only() {
        format!("{} (read-only)", c.name)
    } else {
        c.name.clone()
    };

    let mut header = |ui: &mut egui::Ui| {
        let icon_color = if open.is_some() {
            pal.success
        } else {
            pal.text_faint
        };
        ui.label(RichText::new("\u{1F5C4}").color(icon_color).size(15.0));
        ui.vertical(|ui| {
            let name =
                ui.add(egui::Label::new(RichText::new(&title).strong()).sense(Sense::click()));
            ui.label(RichText::new(&status).size(11.0).color(pal.text_muted));
            // A disconnected instance connects on click; a connected one has its arrow.
            if name.clicked() && open.is_none() && !connecting {
                *act = Some(Act::Connect(id));
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.menu_button(RichText::new("\u{22EF}").color(pal.text_muted), |ui| {
                match open {
                    Some(o) => {
                        if ui.button("New query").clicked() {
                            *act = Some(Act::NewQuery(o.session));
                            ui.close();
                        }
                        if ui.button("Refresh schema").clicked() {
                            *act = Some(Act::Refresh(id));
                            ui.close();
                        }
                        if ui.button("Disconnect").clicked() {
                            *act = Some(Act::Disconnect(o.session));
                            ui.close();
                        }
                    }
                    None => {
                        if ui
                            .add_enabled(!connecting, egui::Button::new("Connect"))
                            .clicked()
                        {
                            *act = Some(Act::Connect(id));
                            ui.close();
                        }
                    }
                }
                ui.separator();
                if open.is_some() && ui.button("Back up...").clicked() {
                    *act = Some(Act::Backup(id, None));
                    ui.close();
                }
                if ui.button("Restore a backup...").clicked() {
                    *act = Some(Act::Restore(id, None));
                    ui.close();
                }
                ui.separator();
                if declared {
                    ui.label(RichText::new(DECLARED).color(pal.text_muted));
                    return;
                }
                if ui.button("Edit...").clicked() {
                    *act = Some(Act::Edit(id));
                    ui.close();
                }
                if ui.button("Delete").clicked() {
                    *act = Some(Act::Delete(id));
                    ui.close();
                }
            });
            if connecting {
                ui.spinner();
            }
        });
    };

    match open {
        Some(o) => {
            let state_id = ui.make_persistent_id(("instance", id.0));
            egui::collapsing_header::CollapsingState::load_with_default_open(
                ui.ctx(),
                state_id,
                true,
            )
            .show_header(ui, |ui| header(ui))
            .body(|ui| {
                if let Some(nodes) = p.explorer_databases(id) {
                    if nodes.is_empty() {
                        ui.label(RichText::new("No databases shown.").color(pal.text_muted));
                    }
                    for node in &nodes {
                        database(ui, p, id, node, filter, act);
                    }
                    return;
                }
                match &o.schema {
                    Load::Loading => loading(ui, "Loading schema..."),
                    Load::Failed(e) => {
                        ui.label(RichText::new(e).color(pal.danger));
                    }
                    Load::Ready(tree) => {
                        // Where databases are isolated, the visibility choice is about them,
                        // not about the schemas of one.
                        let isolated = o.dialect.databases == DatabaseModel::Isolated;
                        let shown: Vec<&domain::Schema> = tree
                            .catalogs
                            .iter()
                            .flat_map(|c| &c.schemas)
                            .filter(|s| isolated || p.is_database_visible(id, &s.name))
                            .collect();
                        schemas(ui, p, o.session, &shown, filter, act);
                    }
                }
            });
        }
        None => {
            ui.horizontal(|ui| header(ui));
        }
    }
}

fn loading(ui: &mut egui::Ui, what: &str) {
    let pal = *theme::palette(ui);
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(RichText::new(what).color(pal.text_muted));
    });
}

fn matches(table: &domain::Table, filter: &str) -> bool {
    filter.is_empty() || table.name.to_lowercase().contains(filter)
}

/// One database of a server. Expanding one that is not open opens it.
fn database(
    ui: &mut egui::Ui,
    p: &Presenter,
    connection: ConnectionId,
    node: &DatabaseNode<'_>,
    filter: &str,
    act: &mut Option<Act>,
) {
    let pal = *theme::palette(ui);
    let found = node
        .schemas
        .iter()
        .any(|s| s.tables.iter().any(|t| matches(t, filter)));
    if !filter.is_empty() && !found && !node.name.to_lowercase().contains(filter) {
        return;
    }
    let id = ui.make_persistent_id(("database", connection.0, &node.name));
    let current = p
        .selected_tab()
        .is_some_and(|t| t.connection == connection && t.database.as_ref() == Some(&node.name));
    let open_by_default = node.state != DatabaseState::Closed && (current || !filter.is_empty());
    let state = egui::collapsing_header::CollapsingState::load_with_default_open(
        ui.ctx(),
        id,
        open_by_default,
    );
    let was_open = state.is_open();
    let mut name_clicked = false;
    let (toggle, _, _) = state
        .show_header(ui, |ui| {
            let color = if node.accessible && !node.system {
                pal.text
            } else {
                pal.text_muted
            };
            let mut label = RichText::new(&node.name).color(color);
            if current {
                label = label.strong();
            }
            name_clicked = ui
                .add(egui::Label::new(label).sense(Sense::click()))
                .clicked();
            if !node.accessible {
                ui.label(RichText::new("no access").size(11.0).color(pal.text_faint));
            } else if node.system {
                ui.label(RichText::new("system").size(11.0).color(pal.text_faint));
            }
            if !node.accessible {
                return;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.menu_button(RichText::new("\u{22EF}").color(pal.text_muted), |ui| {
                    let db = || node.name.clone();
                    if ui.button("New query here").clicked() {
                        *act = Some(Act::NewQueryIn(connection, db()));
                        ui.close();
                    }
                    if ui.button("Refresh").clicked() {
                        *act = Some(Act::RefreshDatabase(connection, db()));
                        ui.close();
                    }
                    if ui.button("Back up...").clicked() {
                        *act = Some(Act::Backup(connection, Some(db())));
                        ui.close();
                    }
                    if !node.system && ui.button("Restore into...").clicked() {
                        *act = Some(Act::Restore(connection, Some(db())));
                        ui.close();
                    }
                    if ui
                        .add_enabled(node.closable, egui::Button::new("Close"))
                        .clicked()
                    {
                        *act = Some(Act::CloseDatabase(connection, db()));
                        ui.close();
                    }
                });
            });
        })
        .body(|ui| match &node.state {
            DatabaseState::Closed if !node.accessible => {
                ui.label(RichText::new("You may not open this database.").color(pal.text_muted));
            }
            DatabaseState::Closed => {
                if ui.link("Open").clicked() {
                    *act = Some(Act::OpenDatabase(connection, node.name.clone()));
                }
            }
            DatabaseState::Opening => loading(ui, "Opening..."),
            DatabaseState::Loading => loading(ui, "Loading schema..."),
            DatabaseState::Failed(e) => {
                ui.label(RichText::new(e).color(pal.danger));
                if ui.link("Retry").clicked() {
                    *act = Some(Act::RefreshDatabase(connection, node.name.clone()));
                }
            }
            DatabaseState::Ready => {
                let Some(session) = node.session else { return };
                if node.schemas.iter().all(|s| s.tables.is_empty()) {
                    ui.label(RichText::new("No tables.").color(pal.text_muted));
                } else if p.model_of(connection) == DatabaseModel::Shared {
                    // The database is the schema: no level in between.
                    for schema in &node.schemas {
                        schema_groups(ui, p, session, schema, filter, act);
                    }
                } else {
                    schemas(ui, p, session, &node.schemas, filter, act);
                }
            }
        });
    if name_clicked {
        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            id,
            open_by_default,
        );
        state.toggle(ui);
        state.store(ui.ctx());
    }
    let expanded = !was_open && (name_clicked || toggle.clicked());
    if expanded && node.state == DatabaseState::Closed && node.accessible {
        *act = Some(Act::OpenDatabase(connection, node.name.clone()));
    }
}

fn schemas(
    ui: &mut egui::Ui,
    p: &Presenter,
    session: SessionId,
    schemas: &[&domain::Schema],
    filter: &str,
    act: &mut Option<Act>,
) {
    let pal = *theme::palette(ui);
    let multiple = schemas.len();
    for schema in schemas {
        if !filter.is_empty() && !schema.tables.iter().any(|t| matches(t, filter)) {
            continue;
        }
        let id = ui.make_persistent_id(("schema", session.0, &schema.name));
        let open_by_default = multiple <= 3 || !filter.is_empty();
        egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            id,
            open_by_default,
        )
        .show_header(ui, |ui| {
            ui.label(RichText::new(&schema.name).color(pal.text));
        })
        .body(|ui| schema_groups(ui, p, session, schema, filter, act));
    }
}

/// The "Tables" and "Views" of one schema.
fn schema_groups(
    ui: &mut egui::Ui,
    p: &Presenter,
    session: SessionId,
    schema: &domain::Schema,
    filter: &str,
    act: &mut Option<Act>,
) {
    let of_kind = |kind| {
        schema
            .tables
            .iter()
            .filter(|t| t.kind == kind && matches(t, filter))
            .collect::<Vec<&domain::Table>>()
    };
    let tables = of_kind(domain::TableKind::Table);
    let views = of_kind(domain::TableKind::View);
    group(ui, p, session, &schema.name, "Tables", &tables, true, act);
    if !views.is_empty() {
        group(
            ui,
            p,
            session,
            &schema.name,
            "Views",
            &views,
            !filter.is_empty(),
            act,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn group(
    ui: &mut egui::Ui,
    p: &Presenter,
    session: SessionId,
    schema: &str,
    title: &str,
    tables: &[&domain::Table],
    open: bool,
    act: &mut Option<Act>,
) {
    let pal = *theme::palette(ui);
    let id = ui.make_persistent_id(("group", session.0, schema, title));
    egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, open)
        .show_header(ui, |ui| {
            ui.label(RichText::new(title).color(pal.text));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(tables.len().to_string())
                        .size(11.0)
                        .color(pal.text_muted),
                );
            });
        })
        .body(|ui| {
            for t in tables {
                let what = || (session, schema.to_owned(), t.name.clone());
                match table_row(ui, p, session, schema, t) {
                    Some(TableClick::Open) => {
                        let (s, schema, table) = what();
                        *act = Some(Act::OpenTable(s, schema, table));
                    }
                    Some(TableClick::Pick) => {
                        let (s, schema, table) = what();
                        *act = Some(Act::PickTable(s, schema, table));
                    }
                    Some(TableClick::Export) => {
                        let (s, schema, table) = what();
                        *act = Some(Act::ExportTable(s, schema, table));
                    }
                    None => {}
                }
            }
        });
}

enum TableClick {
    Open,
    Pick,
    Export,
}

/// One table. A click opens `SELECT * ... LIMIT 100` in the editor (without running it), a
/// Ctrl+click picks it for exporting with others, the context menu exports; the tooltip lists
/// the columns.
fn table_row(
    ui: &mut egui::Ui,
    p: &Presenter,
    session: SessionId,
    schema: &str,
    table: &domain::Table,
) -> Option<TableClick> {
    let pal = *theme::palette(ui);
    let picked = p.is_picked(session, schema, &table.name);
    let selected = picked
        || p.explorer_selected.as_ref() == Some(&(session, schema.to_owned(), table.name.clone()));
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), Sense::click());
    if selected || response.hovered() {
        let fill = if selected {
            pal.accent_soft
        } else {
            pal.chrome
        };
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(6), fill);
    }
    let color = if selected { pal.accent } else { pal.text };
    ui.painter().text(
        rect.left_center() + egui::vec2(8.0, 0.0),
        egui::Align2::LEFT_CENTER,
        if picked { "\u{2714}" } else { "\u{25A6}" },
        egui::FontId::proportional(13.0),
        pal.text_muted,
    );
    ui.painter().text(
        rect.left_center() + egui::vec2(30.0, 0.0),
        egui::Align2::LEFT_CENTER,
        &table.name,
        egui::FontId::proportional(13.0),
        color,
    );
    let mut click = response.clicked().then(|| {
        if ui.input(|i| i.modifiers.command) {
            TableClick::Pick
        } else {
            TableClick::Open
        }
    });
    response.context_menu(|ui| {
        let n = p.export_table_count(session, schema, &table.name);
        let label = if n > 1 {
            format!("Export {n} tables...")
        } else {
            "Export...".to_owned()
        };
        if ui.button(label).clicked() {
            click = Some(TableClick::Export);
            ui.close();
        }
        let pick = if picked {
            "Remove from the export selection"
        } else {
            "Select for export (Ctrl+click)"
        };
        if ui.button(pick).clicked() {
            click = Some(TableClick::Pick);
            ui.close();
        }
    });
    response.on_hover_ui(|ui| {
        ui.label(RichText::new(&table.name).strong());
        for col in &table.columns {
            let pk = if table.primary_key.contains(&col.name) {
                "  PK"
            } else {
                ""
            };
            let null = if col.nullable { "" } else { "  NOT NULL" };
            ui.label(format!("{}  {}{pk}{null}", col.name, col.data_type.0));
        }
    });
    click
}

#[allow(dead_code)]
fn _frame_margin() -> Margin {
    Margin::ZERO
}
