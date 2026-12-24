use eframe::egui::{self, Panel, RichText, Stroke};

use client_core::keymap::Action;

use crate::theme;
use client_core::bridge::TabId;
use client_core::presenter::{Presenter, TabState};
use domain::DatabaseModel;

pub fn show(ui: &mut egui::Ui, p: &mut Presenter) {
    tab_bar(ui, p);
    let Some(id) = p.selected else {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.weak("Open a connection to start writing queries");
        });
        return;
    };

    let running = matches!(p.selected_tab().map(|t| &t.state), Some(TabState::Running));
    let (mut run, mut cancel, mut save) = (false, false, false);
    let (mut save_to_storage, mut open_from_storage) = (false, false);
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        let pal = *theme::palette(ui);
        database_bar(ui, p, id);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            let label = format!(
                "Run query   {}",
                p.keymap.hint(Action::RunQuery).unwrap_or_default()
            );
            run = ui
                .add_enabled(!running, theme::primary_button(label))
                .clicked();
            save = ui
                .button("Save")
                .on_hover_text(format!(
                    "Keep this query under a name ({})",
                    p.keymap.hint(Action::SaveQuery).unwrap_or_default()
                ))
                .clicked();
            save_to_storage = ui
                .button("Save to storage")
                .on_hover_text("Write this SQL as a .sql file to a storage")
                .clicked();
            open_from_storage = ui
                .button("Open from storage")
                .on_hover_text("Open a .sql file in a new tab, without running it")
                .clicked();
            if running {
                cancel = ui.button("Cancel").clicked();
                ui.spinner();
                ui.label(RichText::new("Running...").color(pal.text_muted));
            }
        });
    });
    ui.add_space(6.0);
    if !running && p.fired(Action::RunQuery) {
        run = true;
    }

    if p.prefs.results {
        Panel::bottom("results_panel")
            .resizable(true)
            .default_size((ui.available_height() * 0.55).max(260.0))
            .min_size(120.0)
            .show(ui, |ui| {
                if p.selected_tab().is_some_and(|t| t.grid.has_pending()) {
                    Panel::bottom("pending_bar_panel")
                        .frame(egui::Frame::NONE)
                        .show(ui, |ui| super::results::pending_bar(ui, p));
                }
                Panel::bottom("results_footer_panel")
                    .frame(egui::Frame::NONE)
                    .show_separator_line(false)
                    .show(ui, |ui| super::results::footer(ui, p));
                super::results::show(ui, p);
            });
    }

    Panel::bottom("ai_card_panel")
        .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(16, 8)))
        .show_separator_line(false)
        .show(ui, |ui| super::ai_card::show(ui, p));

    let height = ui.available_height();
    egui::ScrollArea::vertical()
        .id_salt(("editor", id.0))
        .auto_shrink([false, false])
        .show(ui, |ui| super::code_editor::show(ui, p, id, height));

    if save {
        p.save_current();
    }
    if save_to_storage {
        p.open_save_script();
    }
    if open_from_storage {
        p.open_script_browser();
    }
    if run {
        p.run(id);
    }
    if cancel {
        p.cancel(id);
    }
}

/// The connection of the tab and, where there is a choice, its database.
fn database_bar(ui: &mut egui::Ui, p: &mut Presenter, id: TabId) {
    let pal = *theme::palette(ui);
    let Some(tab) = p.tabs.iter().find(|t| t.id == id) else {
        return;
    };
    let connection = tab.connection;
    let Some(name) = p
        .open
        .iter()
        .find(|o| o.connection == connection)
        .map(|o| o.name.clone())
    else {
        return;
    };
    ui.label(RichText::new(name).strong());
    if p.model_of(connection) == DatabaseModel::Single {
        let file = p
            .connections
            .iter()
            .find(|c| c.id == connection)
            .map(super::database_label)
            .filter(|d| !d.is_empty());
        if let Some(file) = file {
            ui.label(RichText::new("/").color(pal.text_faint));
            ui.label(RichText::new(file).color(pal.text_muted));
        }
        return;
    }
    ui.label(RichText::new("/").color(pal.text_faint));
    let opening = tab.switching.is_some();
    let detached = tab.session.is_none();
    let shown = tab
        .switching
        .clone()
        .or_else(|| tab.database.clone())
        .unwrap_or_else(|| "(no database)".to_owned());
    let current = tab.database.clone();
    let mut chosen = None;
    egui::ComboBox::from_id_salt("tab_database")
        .selected_text(&shown)
        .show_ui(ui, |ui| {
            for d in p.databases_for_tab(id) {
                let mut label = d.name.clone();
                if !d.accessible {
                    label.push_str("  (no access)");
                } else if d.system {
                    label.push_str("  (system)");
                }
                let selected = current.as_ref() == Some(&d.name);
                if ui
                    .add_enabled(d.accessible, egui::Button::selectable(selected, label))
                    .clicked()
                {
                    chosen = Some(d.name);
                }
            }
        });
    if opening {
        ui.spinner();
        ui.label(RichText::new("Opening...").color(pal.text_muted));
    } else if detached {
        ui.label(RichText::new("not open").color(pal.text_muted))
            .on_hover_text("Run the query to open this database");
    }
    let set_default = p.can_set_default(id)
        && ui
            .add(egui::Button::new(
                RichText::new("Set as default").color(pal.text_muted),
            ))
            .on_hover_text("Start this connection in this database")
            .clicked();
    if let Some(database) = chosen {
        p.switch_database(id, &database);
    }
    if set_default {
        p.set_default_database(id);
    }
}

fn tab_bar(ui: &mut egui::Ui, p: &mut Presenter) {
    let pal = *theme::palette(ui);
    let mut select: Option<TabId> = None;
    let mut close: Option<TabId> = None;
    let mut add = false;
    ui.horizontal_wrapped(|ui| {
        ui.add_space(8.0);
        for tab in &p.tabs {
            let selected = p.selected == Some(tab.id);
            let running = matches!(tab.state, TabState::Running);
            let mut title = if running {
                format!("{} ...", tab.title)
            } else {
                tab.title.clone()
            };
            if p.is_dirty(tab.id) {
                title = format!("\u{25CF} {title}");
            }
            ui.label(RichText::new("</>").monospace().color(if selected {
                pal.accent
            } else {
                pal.text_faint
            }));
            let text = RichText::new(title).color(if selected { pal.text } else { pal.text_muted });
            let response = ui.add(egui::Button::new(text).frame(false));
            if response.clicked() {
                select = Some(tab.id);
            }
            if selected {
                let r = response.rect;
                ui.painter().line_segment(
                    [r.left_bottom(), r.right_bottom()],
                    Stroke::new(2.0, pal.accent),
                );
            }
            if ui
                .add(egui::Button::new(RichText::new("x").color(pal.text_faint)).frame(false))
                .on_hover_text("Close tab")
                .clicked()
            {
                close = Some(tab.id);
            }
            ui.add_space(6.0);
        }
        if !p.open.is_empty()
            && ui
                .add(egui::Button::new("+").frame(false))
                .on_hover_text("New query tab")
                .clicked()
        {
            add = true;
        }
    });
    ui.separator();
    if let Some(id) = select {
        p.select_tab(id);
    }
    if let Some(id) = close {
        p.close_tab(id);
    }
    if add {
        p.new_query();
    }
}
