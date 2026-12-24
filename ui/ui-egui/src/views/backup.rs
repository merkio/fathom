//! The backup dialog, the restore dialog with the backups of a storage connection, and the
//! backup history. What they offer and refuse is decided by the presenter and the use cases.

use application::usecases::{RestoreCheck, RestoreMode};
use domain::{BackupContent, ConnectionId, DatabaseModel};
use eframe::egui::{self, Frame, Margin, RichText, Stroke};

use super::export::size_label;
use crate::theme;
use client_core::presenter::{Load, Presenter};

pub fn show(ctx: &egui::Context, p: &mut Presenter) {
    backup_dialog(ctx, p);
    restore_dialog(ctx, p);
    history(ctx, p);
}

fn window<'a>(ctx: &egui::Context, id: &'a str, width: f32) -> egui::Window<'a> {
    let pal = theme::palette_for(ctx.theme());
    egui::Window::new(id)
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .fixed_size([width, 0.0])
        .frame(
            Frame::NONE
                .fill(pal.bg)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(egui::CornerRadius::same(12))
                .shadow(ctx.global_style().visuals.popup_shadow)
                .inner_margin(Margin::same(20)),
        )
}

fn escaped(ctx: &egui::Context, p: &Presenter) -> bool {
    p.palette.is_none()
        && p.storage_dialog.is_none()
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
}

fn small(ui: &mut egui::Ui, text: impl Into<String>, color: egui::Color32) {
    ui.label(RichText::new(text).size(11.0).color(color));
}

/// A list that may be long, in a window sized to its content.
fn list_area(ui: &mut egui::Ui, id: &str, height: f32, add: impl FnOnce(&mut egui::Ui)) {
    egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height(height)
        .min_scrolled_height(height)
        .show(ui, add);
}

/// The storage connection, chosen from those configured.
fn storage_picker(
    ui: &mut egui::Ui,
    p: &Presenter,
    id: &str,
    current: Option<&str>,
) -> Option<String> {
    let mut chosen = None;
    egui::ComboBox::from_id_salt(id)
        .selected_text(current.unwrap_or("Choose..."))
        .width(260.0)
        .show_ui(ui, |ui| {
            for d in &p.destinations {
                if ui
                    .selectable_label(current == Some(d.name.as_str()), &d.name)
                    .clicked()
                {
                    chosen = Some(d.name.clone());
                }
            }
        });
    chosen
}

fn backup_dialog(ctx: &egui::Context, p: &mut Presenter) {
    let Some(dialog) = p.backup_dialog.as_ref() else {
        return;
    };
    let pal = *theme::palette_for(ctx.theme());
    let escape = escaped(ctx, p);
    let server = p
        .connections
        .iter()
        .find(|c| c.id == dialog.connection)
        .map_or_else(String::new, |c| c.name.clone());
    let (mut start, mut close, mut manage) = (false, false, false);
    let mut toggle_database = None;
    let mut toggle_table = None;
    let mut content = dialog.content;
    let mut format = dialog.format.clone();
    let mut choose_tables = dialog.choose_tables;
    let mut folder = dialog.folder.clone();
    let mut destination = None;

    window(ctx, "backup_databases", 560.0).show(ctx, |ui| {
        ui.label(RichText::new("Back up databases").size(20.0).strong());
        ui.label(RichText::new(format!("From {server}")).color(pal.text_muted));
        ui.add_space(8.0);

        theme::section_label(ui, "Databases");
        list_area(ui, "backup_databases_list", 110.0, |ui| {
            for (name, picked) in &dialog.databases {
                let mut ticked = *picked;
                if ui.checkbox(&mut ticked, name).changed() {
                    toggle_database = Some(name.clone());
                }
            }
        });

        ui.add_space(6.0);
        match &dialog.options {
            Load::Loading => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Asking the server...");
                });
            }
            Load::Failed(e) => {
                ui.label(RichText::new(e).color(pal.danger));
            }
            Load::Ready(options) => {
                let capabilities = &options.capabilities;
                if capabilities.contents.len() > 1 {
                    theme::section_label(ui, "Contents");
                    ui.horizontal(|ui| {
                        for c in BackupContent::ALL {
                            if capabilities.contents.contains(&c) {
                                ui.selectable_value(&mut content, c, c.label());
                            }
                        }
                    });
                }
                if capabilities.formats.len() > 1 {
                    theme::section_label(ui, "Format");
                    ui.horizontal(|ui| {
                        for f in &capabilities.formats {
                            ui.selectable_value(&mut format, f.id.clone(), &f.label);
                        }
                    });
                }
                if dialog.can_choose_tables() {
                    ui.checkbox(&mut choose_tables, "Only chosen tables");
                    if choose_tables {
                        list_area(ui, "backup_tables", 120.0, |ui| {
                            for table in &options.tables {
                                let mut ticked = dialog.tables.contains(table);
                                let label = format!("{}.{}", table.schema, table.name);
                                if ui.checkbox(&mut ticked, label).changed() {
                                    toggle_table = Some(table.clone());
                                }
                            }
                        });
                    }
                }
                for note in &capabilities.notes {
                    small(ui, note, pal.text_muted);
                }
            }
        }

        ui.add_space(8.0);
        theme::section_label(ui, "To");
        ui.horizontal(|ui| {
            destination = storage_picker(ui, p, "backup_storage", dialog.destination.as_deref());
            if ui.link("Manage connections...").clicked() {
                manage = true;
            }
        });
        ui.label(
            RichText::new("Folder path")
                .size(12.0)
                .color(pal.text_muted),
        );
        ui.add(
            egui::TextEdit::singleline(&mut folder)
                .hint_text("backups/")
                .desired_width(360.0),
        );
        small(
            ui,
            "Each database goes to <folder>/<connection>/<database>/<UTC time>/.",
            pal.text_muted,
        );
        small(
            ui,
            "Fathom does not encrypt backups: protect the storage (S3 can encrypt on the server).",
            pal.warning,
        );
        if let Some(error) = &dialog.error {
            ui.add_space(6.0);
            ui.label(RichText::new(error).color(pal.danger));
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let n = dialog.picked().len();
                let label = if n > 1 {
                    format!("Back up {n} databases")
                } else {
                    "Back up".to_owned()
                };
                start = ui
                    .add_enabled(n > 0, theme::primary_button(label))
                    .clicked();
                close = ui.button("Cancel").clicked();
            });
        });
    });

    if let Some(d) = p.backup_dialog.as_mut() {
        d.content = content;
        d.format = format;
        d.choose_tables = choose_tables;
        d.folder = folder;
        if destination.is_some() {
            d.destination = destination;
        }
    }
    if let Some(name) = toggle_database {
        p.toggle_backup_database(&name);
    }
    if let Some(table) = toggle_table {
        p.toggle_backup_table(&table);
    }
    if manage {
        p.open_storage_dialog();
    }
    if start {
        p.start_backup();
    } else if close || escape {
        p.close_backup_dialog();
    }
}

/// What the restore dialog asked for this frame.
#[derive(Default)]
struct Act {
    storage: Option<String>,
    select: Option<String>,
    connection: Option<ConnectionId>,
    mode: Option<RestoreMode>,
    database: Option<String>,
    refresh: bool,
    review: bool,
    start: bool,
    close: bool,
    delete: bool,
    confirm_delete: bool,
    keep: bool,
    confirmation: Option<String>,
    owners: Option<bool>,
}

fn review(ui: &mut egui::Ui, p: &Presenter, check: &RestoreCheck, act: &mut Act) {
    let pal = *theme::palette(ui);
    let Some(dialog) = p.restore_dialog.as_ref() else {
        return;
    };
    for warning in &check.warnings {
        ui.label(RichText::new(warning).size(12.0).color(pal.warning));
    }
    if let Some(refusal) = &check.refusal {
        ui.label(RichText::new(refusal).color(pal.danger));
        return;
    }
    if check.can_restore_owners {
        let mut owners = dialog.owners;
        if ui
            .checkbox(&mut owners, "Also restore owners and privileges")
            .on_hover_text("The roles must exist on the server; they are not in the backup")
            .changed()
        {
            act.owners = Some(owners);
        }
    }
    if let Some(name) = &check.confirm {
        ui.label(RichText::new(format!("Type `{name}` to go on:")).strong());
        let mut typed = dialog.confirmation.clone();
        if ui
            .add(egui::TextEdit::singleline(&mut typed).desired_width(260.0))
            .changed()
        {
            act.confirmation = Some(typed);
        }
    }
}

fn restore_dialog(ctx: &egui::Context, p: &mut Presenter) {
    let Some(dialog) = p.restore_dialog.as_ref() else {
        return;
    };
    let pal = *theme::palette_for(ctx.theme());
    let escape = escaped(ctx, p);
    let mut act = Act::default();

    window(ctx, "restore_backup", 680.0).show(ctx, |ui| {
        ui.label(RichText::new("Restore a backup").size(20.0).strong());
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            theme::section_label(ui, "Storage");
            act.storage = storage_picker(ui, p, "restore_storage", dialog.destination.as_deref());
            act.refresh = ui.button("Refresh").clicked();
        });
        match &dialog.list {
            Load::Loading => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading the manifests...");
                });
            }
            Load::Failed(e) => {
                ui.label(RichText::new(e).color(pal.danger));
            }
            Load::Ready(list) => {
                if list.entries.is_empty() {
                    ui.label(RichText::new("There are no backups here yet.").color(pal.text_muted));
                }
                if list.truncated {
                    small(ui, "Not every file was looked at.", pal.warning);
                }
                list_area(ui, "backup_list", 170.0, |ui| {
                    for entry in &list.entries {
                        let selected = dialog.selected.as_ref() == Some(&entry.path);
                        let label = match &entry.manifest {
                            Ok(m) => format!(
                                "{}   {}   {} {}   {}   {}",
                                m.created_at,
                                m.database,
                                m.engine,
                                m.server_version,
                                m.content.label(),
                                size_label(m.size)
                            ),
                            Err(e) => format!("{}: {e}", entry.path),
                        };
                        if ui
                            .selectable_label(selected, label)
                            .on_hover_text(&entry.path)
                            .clicked()
                        {
                            act.select = Some(entry.path.clone());
                        }
                    }
                });
            }
        }

        ui.add_space(8.0);
        theme::section_label(ui, "Restore into");
        let connection = dialog
            .connection
            .and_then(|id| p.connections.iter().find(|c| c.id == id));
        egui::ComboBox::from_id_salt("restore_connection")
            .selected_text(connection.map_or("Choose a connection...", |c| c.name.as_str()))
            .width(260.0)
            .show_ui(ui, |ui| {
                for c in &p.connections {
                    if ui
                        .selectable_label(Some(c.id) == dialog.connection, &c.name)
                        .clicked()
                    {
                        act.connection = Some(c.id);
                    }
                }
            });
        let file = dialog
            .connection
            .is_some_and(|c| p.model_of(c) == DatabaseModel::Single);
        ui.horizontal(|ui| {
            let mut mode = dialog.mode;
            ui.radio_value(&mut mode, RestoreMode::NewDatabase, "A new database");
            ui.radio_value(&mut mode, RestoreMode::Existing, "An existing database");
            if mode != dialog.mode {
                act.mode = Some(mode);
            }
        });
        let mut database = dialog.database.clone();
        let hint = if file {
            "Full path of the database file"
        } else {
            "Database name"
        };
        if ui
            .add(
                egui::TextEdit::singleline(&mut database)
                    .hint_text(hint)
                    .desired_width(420.0),
            )
            .changed()
        {
            act.database = Some(database);
        }

        ui.add_space(6.0);
        match &dialog.check {
            None => small(
                ui,
                "Restoring runs the SQL stored in the backup. Only restore backups you trust.",
                pal.warning,
            ),
            Some(Load::Loading) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Looking at the server...");
                });
            }
            Some(Load::Failed(e)) => {
                ui.label(RichText::new(e).color(pal.danger));
            }
            Some(Load::Ready(check)) => review(ui, p, check, &mut act),
        }
        if dialog.job.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Restoring; progress and Cancel are in the jobs list.");
            });
        }

        if dialog.confirm_delete {
            ui.add_space(6.0);
            ui.label(
                RichText::new("Delete this backup? Its manifest and data file are removed.")
                    .color(pal.danger),
            );
            ui.horizontal(|ui| {
                act.confirm_delete = ui.button("Delete backup").clicked();
                act.keep = ui.button("Keep it").clicked();
            });
        }

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            act.delete = ui
                .add_enabled(
                    dialog.selected.is_some() && !dialog.confirm_delete,
                    egui::Button::new("Delete..."),
                )
                .clicked();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if matches!(dialog.check, Some(Load::Ready(_))) {
                    act.start = ui
                        .add_enabled(dialog.ready(), theme::primary_button("Restore"))
                        .clicked();
                } else {
                    act.review = ui
                        .add_enabled(
                            dialog.selected.is_some() && dialog.job.is_none(),
                            theme::primary_button("Review restore"),
                        )
                        .clicked();
                }
                act.close = ui.button("Close").clicked();
            });
        });
    });

    if let Some(name) = act.storage {
        p.choose_backup_storage(&name);
    }
    if let Some(connection) = act.connection {
        p.edit_restore(|d| d.connection = Some(connection));
    }
    if let Some(mode) = act.mode {
        p.edit_restore(|d| d.mode = mode);
    }
    if let Some(database) = act.database {
        p.edit_restore(|d| d.database = database);
    }
    if let Some(path) = act.select {
        p.select_backup(&path);
    }
    if let Some(d) = p.restore_dialog.as_mut() {
        if let Some(typed) = act.confirmation {
            d.confirmation = typed;
        }
        if let Some(owners) = act.owners {
            d.owners = owners;
        }
    }
    if act.refresh {
        p.refresh_backups();
    }
    if act.delete {
        p.request_delete_backup();
    }
    if act.confirm_delete {
        p.confirm_delete_backup();
    }
    if act.keep {
        p.cancel_delete_backup();
    }
    if act.review {
        p.review_restore();
    }
    if act.start {
        p.start_restore();
    }
    if act.close || escape {
        p.close_restore_dialog();
    }
}

fn history(ctx: &egui::Context, p: &mut Presenter) {
    let Some(history) = p.backup_history.as_ref() else {
        return;
    };
    let pal = *theme::palette_for(ctx.theme());
    let escape = escaped(ctx, p);
    let mut close = false;
    window(ctx, "backup_history", 680.0).show(ctx, |ui| {
        ui.label(RichText::new("Backup history").size(20.0).strong());
        small(
            ui,
            "Made from this computer. Backups themselves are listed under Restore.",
            pal.text_muted,
        );
        ui.add_space(8.0);
        match history {
            Load::Loading => {
                ui.spinner();
            }
            Load::Failed(e) => {
                ui.label(RichText::new(e).color(pal.danger));
            }
            Load::Ready(records) if records.is_empty() => {
                ui.label(RichText::new("No backups yet.").color(pal.text_muted));
            }
            Load::Ready(records) => list_area(ui, "history_list", 340.0, |ui| {
                for r in records {
                    let connection = p
                        .connections
                        .iter()
                        .find(|c| c.id == r.connection_id)
                        .map_or("(deleted connection)", |c| c.name.as_str());
                    let ago = r
                        .started_at
                        .elapsed()
                        .map_or_else(|_| String::new(), |d| age(d.as_secs()));
                    ui.label(
                        RichText::new(format!("{connection} / {}   {ago}", r.database)).strong(),
                    );
                    match &r.error {
                        None => small(
                            ui,
                            format!(
                                "{}, {} to {}: {}",
                                r.content.label(),
                                size_label(r.size),
                                r.destination,
                                r.path
                            ),
                            pal.text_muted,
                        ),
                        Some(e) => small(ui, format!("Failed: {e}"), pal.danger),
                    }
                    ui.separator();
                }
            }),
        }
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = ui.button("Close").clicked();
            });
        });
    });
    if close || escape {
        p.close_backup_history();
    }
}

fn age(seconds: u64) -> String {
    match seconds {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86_400 => format!("{} h ago", seconds / 3600),
        _ => format!("{} days ago", seconds / 86_400),
    }
}
