//! The jobs indicator in the header and the list of exports it opens.

use eframe::egui::{self, Frame, Margin, RichText, Stroke};

use super::export::job_row;
use crate::theme;
use client_core::presenter::Presenter;

/// "2 exporting" (or "Exports" once they ended); nothing before the first export.
pub fn indicator(ui: &mut egui::Ui, p: &mut Presenter) {
    if p.jobs.is_empty() {
        return;
    }
    let pal = *theme::palette(ui);
    let active = p.active_jobs();
    let text = if active == 0 {
        RichText::new("Exports").color(pal.text_muted)
    } else {
        RichText::new(format!("{active} exporting")).color(pal.accent)
    };
    if active > 0 {
        ui.spinner();
    }
    if ui
        .add(egui::Button::new(text).frame(false))
        .on_hover_text("Running and finished exports")
        .clicked()
    {
        p.jobs_open = !p.jobs_open;
    }
}

pub fn show(ctx: &egui::Context, p: &mut Presenter) {
    if !p.jobs_open {
        return;
    }
    let pal = *theme::palette_for(ctx.theme());
    let escape = p.palette.is_none()
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    let (mut close, mut clear) = (false, false);
    let mut cancel = None;

    egui::Window::new("export_jobs")
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::RIGHT_TOP, [-12.0, 52.0])
        .fixed_size([440.0, 0.0])
        .frame(
            Frame::NONE
                .fill(pal.bg)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(egui::CornerRadius::same(12))
                .shadow(ctx.global_style().visuals.popup_shadow)
                .inner_margin(Margin::same(16)),
        )
        .show(ctx, |ui| {
            ui.label(RichText::new("Exports").size(16.0).strong());
            ui.add_space(6.0);
            if p.jobs.is_empty() {
                ui.label(RichText::new("Nothing has been exported yet.").color(pal.text_muted));
            }
            egui::ScrollArea::vertical()
                .max_height(360.0)
                .min_scrolled_height(360.0)
                .show(ui, |ui| {
                    // The newest first.
                    for job in p.jobs.iter().rev() {
                        cancel = cancel.or(job_row(ui, job));
                        ui.separator();
                    }
                });
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui.button("Close").clicked();
                    clear = ui.button("Clear finished").clicked();
                });
            });
        });

    if let Some(job) = cancel {
        p.cancel_job(job);
    }
    if clear {
        p.clear_finished_jobs();
    }
    if close || escape {
        p.jobs_open = false;
    }
}
