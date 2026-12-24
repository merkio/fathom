//! "Save to storage" and "Open from storage": `.sql` files on the configured destinations.

use eframe::egui::{self, Frame, Margin, RichText, Stroke};

use super::export::{kind_label, size_label};
use crate::theme;
use client_core::presenter::{Load, Presenter, ScriptMode};

pub fn show(ctx: &egui::Context, p: &mut Presenter) {
    let Some(dialog) = &p.scripts else {
        return;
    };
    let pal = *theme::palette_for(ctx.theme());
    let mode = dialog.mode;
    let chosen = dialog.destination.clone();
    let busy = dialog.busy;
    let error = dialog.error.clone();
    let confirm = dialog.confirm_delete.clone();
    let mut folder = dialog.folder.clone();
    let mut name = dialog.name.clone();
    let mut filter = dialog.filter.clone();
    let (listing_note, loading) = match &dialog.files {
        Load::Loading => (None, true),
        Load::Failed(e) => (Some((e.clone(), pal.danger)), false),
        Load::Ready(l) if l.truncated => (
            Some((
                "There are more files than are shown.".to_owned(),
                pal.warning,
            )),
            false,
        ),
        Load::Ready(l) if l.files.is_empty() => (
            Some(("No .sql files here.".to_owned(), pal.text_muted)),
            false,
        ),
        Load::Ready(_) => (None, false),
    };
    let files = p.script_files();
    let escape = p.palette.is_none()
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    let (mut close, mut save, mut refresh) = (false, false, false);
    let (mut confirm_delete, mut keep) = (false, false);
    let (mut choose, mut open, mut ask) = (None, None, None);

    egui::Window::new("storage_scripts")
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .fixed_size([560.0, 0.0])
        .frame(
            Frame::NONE
                .fill(pal.bg)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(egui::CornerRadius::same(12))
                .shadow(ctx.global_style().visuals.popup_shadow)
                .inner_margin(Margin::same(20)),
        )
        .show(ctx, |ui| {
            let (title, what) = match mode {
                ScriptMode::Save => (
                    "Save to storage",
                    "Writes the SQL as a new .sql file. Existing files are never overwritten.",
                ),
                ScriptMode::Open => (
                    "Open from storage",
                    "Opens a .sql file in a new tab. It is not run.",
                ),
            };
            ui.label(RichText::new(title).size(20.0).strong());
            ui.label(RichText::new(what).color(pal.text_muted));
            ui.add_space(8.0);
            theme::section_label(ui, "Storage");
            let selected = p
                .destinations
                .iter()
                .find(|d| Some(&d.name) == chosen.as_ref())
                .map_or_else(
                    || "No storage configured".to_owned(),
                    |d| format!("{}  ({})", d.name, kind_label(&d.kind)),
                );
            egui::ComboBox::from_id_salt("script_destination")
                .selected_text(selected)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for d in &p.destinations {
                        let active = Some(&d.name) == chosen.as_ref();
                        if ui.selectable_label(active, &d.name).clicked() {
                            choose = Some(d.name.clone());
                        }
                    }
                });
            ui.add_space(8.0);
            match mode {
                ScriptMode::Save => {
                    ui.label(
                        RichText::new("Folder path")
                            .size(12.0)
                            .color(pal.text_muted),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut folder)
                            .hint_text("queries/reports/")
                            .desired_width(f32::INFINITY),
                    );
                    ui.label(RichText::new("File name").size(12.0).color(pal.text_muted));
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut name)
                            .hint_text("script.sql")
                            .desired_width(f32::INFINITY),
                    );
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        save = true;
                    }
                }
                ScriptMode::Open => {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut filter)
                                .hint_text("Filter by name...")
                                .desired_width(420.0),
                        );
                        refresh = ui.button("Refresh").clicked();
                    });
                    if loading {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new("Listing...").color(pal.text_muted));
                        });
                    }
                    egui::ScrollArea::vertical()
                        .id_salt("script_files")
                        .max_height(260.0)
                        .min_scrolled_height(260.0)
                        .show(ui, |ui| {
                            for f in &files {
                                ui.horizontal(|ui| {
                                    if confirm.as_ref() == Some(&f.path) {
                                        ui.label(
                                            RichText::new(format!(
                                                "Delete `{}` from the storage?",
                                                f.path
                                            ))
                                            .color(pal.danger),
                                        );
                                        confirm_delete = ui.small_button("Delete").clicked();
                                        keep = ui.small_button("Keep").clicked();
                                        return;
                                    }
                                    let link = ui.add_enabled(!busy, egui::Link::new(&f.path));
                                    if link.clicked() {
                                        open = Some(f.path.clone());
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new("x").color(pal.text_faint),
                                                    )
                                                    .frame(false),
                                                )
                                                .on_hover_text("Delete this file")
                                                .clicked()
                                            {
                                                ask = Some(f.path.clone());
                                            }
                                            ui.label(
                                                RichText::new(size_label(f.size))
                                                    .size(11.0)
                                                    .color(pal.text_muted),
                                            );
                                        },
                                    );
                                });
                            }
                        });
                    if let Some((note, color)) = &listing_note {
                        ui.label(RichText::new(note).color(*color));
                    }
                }
            }
            if let Some(error) = &error {
                ui.add_space(6.0);
                ui.label(RichText::new(error).color(pal.danger));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if mode == ScriptMode::Save {
                        save |= ui
                            .add_enabled(!busy && chosen.is_some(), theme::primary_button("Save"))
                            .clicked();
                    }
                    close = ui.button("Close").clicked();
                    if busy {
                        ui.spinner();
                    }
                });
            });
        });

    if let Some(dialog) = p.scripts.as_mut() {
        dialog.folder = folder;
        dialog.name = name;
        dialog.filter = filter;
    }
    if let Some(name) = choose {
        p.choose_script_destination(&name);
    }
    if refresh {
        p.refresh_scripts();
    }
    if let Some(path) = ask {
        p.request_delete_script(&path);
    }
    if confirm_delete {
        p.confirm_delete_script();
    }
    if keep {
        p.cancel_delete_script();
    }
    if let Some(path) = open {
        p.open_script(&path);
    }
    if save {
        p.save_script();
    }
    if close || escape {
        p.close_scripts();
    }
}
