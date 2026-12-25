use application::export::ExportFormat;
use application::usecases::Rerun;
use eframe::egui::{self, Frame, Margin, RichText, Stroke};

use crate::theme;
use client_core::JobId;
use client_core::presenter::{ExportJob, HOLDS_SESSION, JobState, Presenter, Tone, kind_label};

const FORMATS: &[(ExportFormat, &str)] = &[
    (ExportFormat::Csv, "CSV"),
    (ExportFormat::Json, "JSON"),
    (ExportFormat::Sql, "SQL"),
    (ExportFormat::Parquet, "Parquet"),
];

/// One job: its file, how far it is, and Cancel while it runs. Returns the job to cancel.
pub fn job_row(ui: &mut egui::Ui, job: &ExportJob) -> Option<JobId> {
    let pal = *theme::palette(ui);
    let mut cancel = None;
    ui.horizontal(|ui| {
        if matches!(job.state, JobState::Running | JobState::Cancelling) {
            ui.spinner();
        }
        let title = job.title();
        ui.label(RichText::new(title).strong());
        ui.label(RichText::new(&job.destination).color(pal.text_muted));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if job.state.is_active()
                && ui
                    .add_enabled(
                        job.state != JobState::Cancelling,
                        egui::Button::new("Cancel"),
                    )
                    .clicked()
            {
                cancel = Some(job.id);
            }
        });
    });
    let (text, tone) = job.status();
    let color = match tone {
        Tone::Muted => pal.text_muted,
        Tone::Success => pal.success,
        Tone::Danger => pal.danger,
    };
    ui.label(RichText::new(text).size(11.0).color(color));
    if let Some(note) = &job.note {
        ui.label(RichText::new(note).size(11.0).color(pal.warning));
    }
    if job.holds_session && job.state.is_active() {
        ui.label(
            RichText::new(HOLDS_SESSION)
            .size(11.0)
            .color(pal.warning),
        );
    }
    cancel
}

/// The "Export results" dialog. Draws nothing unless it was opened.
pub fn show(ctx: &egui::Context, p: &mut Presenter) {
    if !p.export.dialog_open {
        return;
    }
    let pal = *theme::palette_for(ctx.theme());
    let escape = p.palette.is_none()
        && p.storage_dialog.is_none()
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    let (mut export, mut cancel, mut manage) = (false, false, false);
    let mut choose: Option<String> = None;
    let mut name = p.export.name.clone();
    let mut folder = p.export.folder.clone();
    let mut format = p.export.format;
    let mut selected_only = p.export.selected_only;
    let mut on_screen = p.export.on_screen;
    let mut confirm_rerun = p.export.confirm_rerun;
    let rerun = p.export.rerun.clone();
    let ticked = p.selected_row_count();
    let hint = p.export_row_hint();
    let partial = p.export_screen_truncated();
    let watched: Vec<ExportJob> = p
        .export
        .watching
        .iter()
        .filter_map(|id| p.job(*id).cloned())
        .collect();
    let running = !watched.is_empty();
    let tables = p.export_table_files();
    let error = p.export.error.clone();
    let title = p.export_title();
    let button = p.export_button();
    let unconfirmed = p.export_unconfirmed();
    let mut cancel_job = None;
    let mut cancel_jobs = false;
    let current = p
        .export
        .destination
        .as_ref()
        .and_then(|n| p.destinations.iter().find(|d| &d.name == n))
        .cloned();
    let kinds: Vec<String> = {
        let mut k: Vec<String> = Vec::new();
        for d in &p.destinations {
            if !k.contains(&d.kind) {
                k.push(d.kind.clone());
            }
        }
        k
    };

    egui::Window::new("export_results")
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .fixed_size([640.0, 0.0])
        .frame(
            Frame::NONE
                .fill(pal.bg)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(egui::CornerRadius::same(12))
                .shadow(ctx.global_style().visuals.popup_shadow)
                .inner_margin(Margin::same(20)),
        )
        .show(ctx, |ui| {
            ui.label(RichText::new(&title).size(20.0).strong());
            ui.label(RichText::new("Take your data wherever you work.").color(pal.text_muted));
            ui.add_space(8.0);
            if running {
                // The window sizes itself to its content, so the list must say how tall it may
                // get; without the minimum it collapses to a single row.
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .min_scrolled_height(320.0)
                    .show(ui, |ui| {
                        for job in &watched {
                            cancel_job = cancel_job.or(job_row(ui, job));
                            ui.add_space(4.0);
                        }
                    });
                ui.label(
                    RichText::new("Closing this window does not stop the export.")
                        .size(11.0)
                        .color(pal.text_muted),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        cancel = ui.add(theme::primary_button("Run in background")).clicked();
                        cancel_jobs = ui.button("Cancel export").clicked();
                    });
                });
                return;
            }

            theme::section_label(ui, "Destination");
            if p.destinations.is_empty() {
                ui.label(
                    RichText::new(
                        "No destinations are configured. Add them to fathom.toml (see the README).",
                    )
                    .color(pal.danger),
                );
            }
            ui.horizontal(|ui| {
                for kind in &kinds {
                    let active = current.as_ref().is_some_and(|c| &c.kind == kind);
                    if ui.selectable_label(active, kind_label(kind)).clicked()
                        && let Some(first) = p.destinations.iter().find(|d| &d.kind == kind)
                    {
                        choose = Some(first.name.clone());
                    }
                }
            });
            if let Some(cur) = &current {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Saved connection")
                            .size(12.0)
                            .color(pal.text_muted),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.link("Manage connections...").clicked() {
                            manage = true;
                        }
                    });
                });
                egui::ComboBox::from_id_salt("export_destination")
                    .selected_text(format!("{}  ({})", cur.name, kind_label(&cur.kind)))
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        for d in p.destinations.iter().filter(|d| d.kind == cur.kind) {
                            if ui.selectable_label(d.name == cur.name, &d.name).clicked() {
                                choose = Some(d.name.clone());
                            }
                        }
                    });
                ui.label(
                    RichText::new(format!("Files go to {}", cur.location))
                        .size(11.0)
                        .color(pal.text_muted),
                );
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("Folder path")
                            .size(12.0)
                            .color(pal.text_muted),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut folder)
                            .hint_text("exports/customers/2026-11-27/")
                            .desired_width(330.0),
                    );
                });
                if tables.is_empty() {
                    ui.vertical(|ui| {
                        ui.label(RichText::new("File name").size(12.0).color(pal.text_muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut name)
                                .hint_text(format!("fathom-export.{}", format.extension()))
                                .desired_width(250.0),
                        );
                    });
                }
            });
            if !tables.is_empty() {
                ui.label(
                    RichText::new("One file per table:")
                        .size(12.0)
                        .color(pal.text_muted),
                );
                egui::ScrollArea::vertical()
                    .id_salt("export_table_files")
                    .max_height(100.0)
                    .min_scrolled_height(100.0)
                    .show(ui, |ui| {
                        for file in &tables {
                            ui.label(RichText::new(file).size(11.0));
                        }
                    });
            } else if let Some(cur) = &current
                && let Ok(key) = application::usecases::export_key(&folder, &name, format)
            {
                ui.label(
                    RichText::new(format!(
                        "{}{key}",
                        cur.location.trim_end_matches('/').to_owned() + "/"
                    ))
                    .size(11.0)
                    .color(pal.text_muted),
                );
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    theme::section_label(ui, "Format");
                    ui.horizontal(|ui| {
                        for (f, label) in FORMATS {
                            ui.selectable_value(&mut format, *f, *label);
                        }
                    });
                });
                ui.add_space(40.0);
                ui.vertical(|ui| {
                    if !tables.is_empty() {
                        theme::section_label(ui, "Rows");
                        ui.label("All");
                        return;
                    }
                    theme::section_label(ui, "Rows");
                    ui.horizontal(|ui| {
                        // Running the statement again.
                        if !matches!(rerun, Rerun::Refused(_))
                            && ui
                                .selectable_label(
                                    !selected_only && !on_screen,
                                    format!("All ({hint}+)"),
                                )
                                .on_hover_text("The query is run again, without the grid's limit")
                                .clicked()
                        {
                            (selected_only, on_screen) = (false, false);
                        }
                        if rerun != Rerun::Allowed
                            && ui
                                .selectable_label(
                                    !selected_only && on_screen,
                                    format!("On screen ({hint})"),
                                )
                                .on_hover_text("The rows in the grid; nothing is executed")
                                .clicked()
                        {
                            (selected_only, on_screen) = (false, true);
                        }
                        ui.add_enabled_ui(ticked > 0, |ui| {
                            ui.selectable_value(
                                &mut selected_only,
                                true,
                                format!("Selected rows ({ticked})"),
                            );
                        });
                    });
                });
            });
            if tables.is_empty() {
                match &rerun {
                    Rerun::Allowed => {}
                    Rerun::Refused(why) => {
                        ui.add_space(6.0);
                        ui.label(RichText::new(why).color(pal.warning));
                    }
                    Rerun::NeedsConfirmation(why) => {
                        ui.add_space(6.0);
                        ui.label(RichText::new(why).color(pal.warning));
                        if !selected_only && !on_screen {
                            ui.checkbox(&mut confirm_rerun, "Execute this statement again");
                        }
                    }
                }
            }

            if tables.is_empty() && on_screen && !selected_only && partial {
                ui.label(
                    RichText::new(format!(
                        "The grid holds only the first {hint} rows; the others are not exported."
                    ))
                    .color(pal.danger),
                );
            }

            ui.add_space(8.0);
            Frame::NONE
                .fill(pal.surface)
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let what = if !tables.is_empty() {
                        "Exports every row of each table."
                    } else {
                        "Exports the last executed result."
                    };
                    ui.label(RichText::new(what).strong());
                    ui.label(
                        RichText::new(
                            "Pending edits are not included. Existing files are never overwritten.",
                        )
                        .size(11.0)
                        .color(pal.text_muted),
                    );
                    if format == ExportFormat::Sql {
                        ui.label(
                            RichText::new(
                                "SQL files hold INSERT statements; Fathom never runs them.",
                            )
                            .size(11.0)
                            .color(pal.text_muted),
                        );
                    }
                });
            if let Some(error) = &error {
                ui.add_space(6.0);
                ui.label(RichText::new(error).color(pal.danger));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    export = ui
                        .add_enabled(
                            current.is_some() && !unconfirmed,
                            theme::primary_button(&button),
                        )
                        .clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
        });

    p.export.name = name;
    p.export.folder = folder;
    p.export.format = format;
    p.export.selected_only = selected_only && ticked > 0;
    p.export.on_screen = on_screen;
    p.export.confirm_rerun = confirm_rerun;
    if let Some(name) = choose {
        p.choose_destination(&name);
    }
    if manage {
        p.open_storage_dialog();
    }
    if let Some(job) = cancel_job {
        p.cancel_job(job);
    }
    if cancel_jobs {
        p.cancel_watched_jobs();
    }
    if export {
        p.start_export();
    } else if cancel || escape {
        p.close_export_dialog();
    }
}
