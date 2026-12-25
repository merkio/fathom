//! The explorer: instances, their schemas and tables as one tree, then saved queries and the
//! link to storage connections (the design's left column).

use eframe::egui::{self, Frame, Panel, RichText, Sense};

use domain::{ConnectionId, DatabaseModel};

use crate::theme;
use client_core::bridge::SessionId;
use client_core::keymap::Action;
use client_core::presenter::{
    DECLARED, DatabaseNode, DatabaseState, ExplorerKey, GroupKind, Load, Presenter,
    database_matches, group_open_by_default, instance_title, schema_open_by_default, table_matches,
};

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
    Expand(ExplorerKey, bool),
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

    let filter = p.explorer_needle();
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
        Some(Act::Expand(key, open)) => p.set_explorer_expanded(&key, open),
        None => {}
    }
}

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
    let status = p.instance_status(c);
    let declared = c.declared();
    let title = instance_title(c);

    let header = |ui: &mut egui::Ui, act: &mut Option<Act>| {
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
        Some(o) => folder(
            ui,
            p,
            ExplorerKey::Instance(id),
            true,
            act,
            |ui, _, act| header(ui, act),
            |ui, act| {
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
                        let shown = p.listed_schemas(o, tree);
                        schemas(ui, p, o.session, &shown, filter, act);
                    }
                }
            },
        ),
        None => {
            ui.horizontal(|ui| header(ui, act));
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

/// A row that unfolds. Whether it is open is the presenter's to say; a click on its arrow (or,
/// through `toggle`, on its name) is reported back to it.
fn folder(
    ui: &mut egui::Ui,
    p: &Presenter,
    key: ExplorerKey,
    default_open: bool,
    act: &mut Option<Act>,
    header: impl FnOnce(&mut egui::Ui, &mut bool, &mut Option<Act>),
    body: impl FnOnce(&mut egui::Ui, &mut Option<Act>),
) {
    let id = ui.make_persistent_id(&key);
    let open = p.is_explorer_expanded(&key, default_open);
    let mut state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, open);
    state.set_open(open);
    let mut toggle = false;
    let (arrow, _, _) = state
        .show_header(ui, |ui| header(ui, &mut toggle, act))
        .body(|ui| body(ui, act));
    if toggle || arrow.clicked() {
        *act = Some(Act::Expand(key, !open));
    }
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
    if !database_matches(node, filter) {
        return;
    }
    let current = p.is_current_database(connection, &node.name);
    let open_by_default = p.database_open_by_default(connection, node, filter);
    folder(
        ui,
        p,
        ExplorerKey::Database(connection, node.name.clone()),
        open_by_default,
        act,
        |ui, name_clicked, act| {
            let color = if node.accessible && !node.system {
                pal.text
            } else {
                pal.text_muted
            };
            let mut label = RichText::new(&node.name).color(color);
            if current {
                label = label.strong();
            }
            *name_clicked = ui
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
        },
        |ui, act| match &node.state {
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
        },
    );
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
        if !filter.is_empty() && !schema.tables.iter().any(|t| table_matches(t, filter)) {
            continue;
        }
        folder(
            ui,
            p,
            ExplorerKey::Schema(session, schema.name.clone()),
            schema_open_by_default(multiple, filter),
            act,
            |ui, _, _| {
                ui.label(RichText::new(&schema.name).color(pal.text));
            },
            |ui, act| schema_groups(ui, p, session, schema, filter, act),
        );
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
            .filter(|t| t.kind == kind && table_matches(t, filter))
            .collect::<Vec<&domain::Table>>()
    };
    let tables = of_kind(domain::TableKind::Table);
    let views = of_kind(domain::TableKind::View);
    group(
        ui,
        p,
        session,
        &schema.name,
        GroupKind::Tables,
        &tables,
        filter,
        act,
    );
    if !views.is_empty() {
        group(
            ui,
            p,
            session,
            &schema.name,
            GroupKind::Views,
            &views,
            filter,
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
    kind: GroupKind,
    tables: &[&domain::Table],
    filter: &str,
    act: &mut Option<Act>,
) {
    let pal = *theme::palette(ui);
    let title = match kind {
        GroupKind::Tables => "Tables",
        GroupKind::Views => "Views",
    };
    folder(
        ui,
        p,
        ExplorerKey::Group(session, schema.to_owned(), kind),
        group_open_by_default(kind, filter),
        act,
        |ui, _, _| {
            ui.label(RichText::new(title).color(pal.text));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(tables.len().to_string())
                        .size(11.0)
                        .color(pal.text_muted),
                );
            });
        },
        |ui, act| {
            for t in tables {
                let what = || (session, schema.to_owned(), t.name.clone());
                match table_row(ui, p, session, schema, t) {
                    Some(TableClick::Toggle(open)) => {
                        let (s, schema, table) = what();
                        *act = Some(Act::Expand(ExplorerKey::Table(s, schema, table), open));
                    }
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
                if p.is_table_expanded(session, schema, &t.name) {
                    columns(ui, p, session, schema, &t.name);
                }
            }
        },
    );
}

enum TableClick {
    Toggle(bool),
    Open,
    Pick,
    Export,
}

/// The columns of an unfolded table: name, type, whether it may be NULL and whether it is part
/// of the primary key.
fn columns(ui: &mut egui::Ui, p: &Presenter, session: SessionId, schema: &str, table: &str) {
    let pal = *theme::palette(ui);
    for column in p.table_columns(session, schema, table) {
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 20.0), Sense::hover());
        if !ui.is_rect_visible(rect) {
            continue;
        }
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let font = egui::FontId::proportional(12.0);
        if column.primary {
            painter.text(
                rect.left_center() + egui::vec2(22.0, 0.0),
                egui::Align2::LEFT_CENTER,
                "PK",
                egui::FontId::proportional(9.5),
                pal.accent,
            );
        }
        let name = painter.text(
            rect.left_center() + egui::vec2(42.0, 0.0),
            egui::Align2::LEFT_CENTER,
            &column.name,
            font.clone(),
            pal.text,
        );
        painter.text(
            egui::pos2(name.right() + 8.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            column.detail(),
            font,
            pal.text_muted,
        );
        response.on_hover_text(column.spoken());
    }
}

/// One table. A click opens `SELECT * ... LIMIT 100` in the editor (without running it), a
/// Ctrl+click picks it for exporting with others, the context menu exports; the arrow unfolds
/// the columns, which the tooltip lists too.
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
    // A server may have thousands of tables: only those in view are drawn.
    if !ui.is_rect_visible(rect) {
        return None;
    }
    let arrow = egui::Rect::from_min_size(rect.min, egui::vec2(18.0, rect.height()));
    let open = p.is_table_expanded(session, schema, &table.name);
    let toggle = ui.interact(arrow, response.id.with("arrow"), Sense::click());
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
    if !table.columns.is_empty() {
        ui.painter().text(
            arrow.center(),
            egui::Align2::CENTER_CENTER,
            if open { "\u{23F7}" } else { "\u{23F5}" },
            egui::FontId::proportional(9.0),
            pal.text_muted,
        );
    }
    ui.painter().text(
        rect.left_center() + egui::vec2(20.0, 0.0),
        egui::Align2::LEFT_CENTER,
        if picked { "\u{2714}" } else { "\u{25A6}" },
        egui::FontId::proportional(13.0),
        pal.text_muted,
    );
    ui.painter().text(
        rect.left_center() + egui::vec2(40.0, 0.0),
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
    if toggle.clicked() && !table.columns.is_empty() {
        click = Some(TableClick::Toggle(!open));
    }
    response.context_menu(|ui| {
        if ui.button("Open in the editor").clicked() {
            click = Some(TableClick::Open);
            ui.close();
        }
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
        for column in p.table_columns(session, schema, &table.name) {
            ui.label(column.spoken());
        }
    });
    click
}
