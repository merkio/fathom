//! Views: pure egui drawing. They read presenter state and call presenter methods; they contain
//! no business logic.

mod ai;
mod ai_card;
mod backup;
mod code_editor;
mod connections;
mod editor;
mod export;
mod history;
mod instances;
mod jobs;
mod palette;
mod results;
mod saved;
mod scripts;
mod shortcuts_dialog;
mod sidebar;
mod storage;

use application::usecases::ThemePreference;
use eframe::egui::{self, Frame, Margin, Panel, RichText, Stroke};

use crate::theme;
use client_core::keymap::Action;
use client_core::presenter::{Dialog, Presenter, RightPanel, Status};

pub fn show(ui: &mut egui::Ui, p: &mut Presenter) {
    shortcuts(ui, p);
    let pal = *theme::palette(ui);
    let chrome = Frame::NONE
        .fill(pal.chrome)
        .stroke(Stroke::new(1.0, pal.border))
        .inner_margin(Margin::symmetric(14, 6));
    let surface = Frame::NONE
        .fill(pal.surface)
        .stroke(Stroke::new(1.0, pal.border))
        .inner_margin(Margin::same(10));

    Panel::top("header")
        .frame(chrome)
        .show(ui, |ui| header(ui, p));
    Panel::bottom("status")
        .frame(chrome)
        .show(ui, |ui| status_bar(ui, p));
    if p.prefs.explorer {
        Panel::left("sidebar")
            .frame(surface)
            .default_size(250.0)
            .min_size(200.0)
            .show(ui, |ui| sidebar::show(ui, p));
    }
    if p.prefs.side_panel {
        Panel::right("right_panel")
            .frame(surface)
            .default_size(340.0)
            .min_size(220.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut p.right_panel, RightPanel::History, "History");
                    ui.selectable_value(&mut p.right_panel, RightPanel::Ai, "AI assistant");
                });
                ui.separator();
                match p.right_panel {
                    RightPanel::History => history::show(ui, p),
                    RightPanel::Ai => ai::show(ui, p),
                }
            });
    }
    egui::CentralPanel::default()
        .frame(Frame::NONE.fill(pal.bg))
        .show(ui, |ui| editor::show(ui, p));
    connections::show_form(ui.ctx(), p);
    results::review_dialog(ui.ctx(), p);
    switch_dialog(ui.ctx(), p);
    delete_connection_dialog(ui.ctx(), p);
    results::cell_viewer(ui.ctx(), p);
    storage::show(ui.ctx(), p);
    delete_storage_dialog(ui.ctx(), p);
    export::show(ui.ctx(), p);
    scripts::show(ui.ctx(), p);
    backup::show(ui.ctx(), p);
    jobs::show(ui.ctx(), p);
    saved::save_dialog(ui.ctx(), p);
    instances::show(ui.ctx(), p);
    shortcuts_dialog::show(ui.ctx(), p);
    palette::show(ui.ctx(), p);
}

/// Whether Escape was pressed for this dialog: only the one on top takes it.
fn escaped(ctx: &egui::Context, p: &Presenter, dialog: Dialog) -> bool {
    p.top_dialog() == Some(dialog)
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
}

/// Asks before a database switch drops staged row edits.
fn switch_dialog(ctx: &egui::Context, p: &mut Presenter) {
    let Some(question) = p.switch_question() else {
        return;
    };
    let escape = escaped(ctx, p, Dialog::SwitchDatabase);
    let (mut switch, mut keep) = (false, false);
    egui::Window::new("Switch database?")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.label(question);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                switch = ui.button("Discard and switch").clicked();
                keep = ui.button("Cancel").clicked();
            });
        });
    if switch {
        p.confirm_database_switch();
    } else if keep || escape {
        p.cancel_database_switch();
    }
}

/// Asks before a saved connection is deleted.
fn delete_connection_dialog(ctx: &egui::Context, p: &mut Presenter) {
    let Some(question) = p.delete_connection_question() else {
        return;
    };
    let escape = escaped(ctx, p, Dialog::DeleteConnection);
    let (mut delete, mut keep) = (false, false);
    egui::Window::new("Delete connection?")
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.label(question);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                delete = ui.button("Delete connection").clicked();
                keep = ui.button("Keep it").clicked();
            });
        });
    if delete {
        p.confirm_delete_connection();
    } else if keep || escape {
        p.cancel_delete_connection();
    }
}

/// Asks before a storage connection is deleted.
fn delete_storage_dialog(ctx: &egui::Context, p: &mut Presenter) {
    let Some(question) = p.delete_storage_question() else {
        return;
    };
    let escape = escaped(ctx, p, Dialog::DeleteStorage);
    let (mut delete, mut keep) = (false, false);
    egui::Window::new("Delete storage connection?")
        .collapsible(false)
        .resizable(false)
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.label(question);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                delete = ui.button("Delete storage connection").clicked();
                keep = ui.button("Keep it").clicked();
            });
        });
    if delete {
        p.confirm_delete_storage();
    } else if keep || escape {
        p.cancel_delete_storage();
    }
}

/// Window-wide shortcuts.
fn shortcuts(ui: &egui::Ui, p: &mut Presenter) {
    let keymap = p.keymap.clone();
    p.fired = ui.input_mut(|i| crate::keys::poll(&keymap, i));
    for action in p.fired.clone() {
        p.perform(action);
    }
}

/// App name, the open query's breadcrumb, the layout menu, the theme switch and the palette.
fn header(ui: &mut egui::Ui, p: &mut Presenter) {
    let pal = *theme::palette(ui);
    let cmd_k = p.keymap.hint(Action::CommandPalette).unwrap_or_default();
    ui.horizontal(|ui| {
        ui.set_min_height(36.0);
        ui.label(RichText::new("Fathom").strong().size(14.0));
        let crumb = p.breadcrumb();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new(cmd_k).color(pal.text_muted))
                        .min_size(egui::vec2(64.0, 28.0)),
                )
                .on_hover_text("Search commands, tables and queries")
                .clicked()
            {
                p.open_palette();
            }
            let glyph = match p.prefs.theme {
                ThemePreference::System => "\u{25D0}",
                ThemePreference::Light => "\u{2600}",
                ThemePreference::Dark => "\u{263E}",
            };
            if ui
                .add(egui::Button::new(RichText::new(glyph).size(16.0)).frame(false))
                .on_hover_text(p.theme_hint())
                .clicked()
            {
                p.cycle_theme();
            }
            jobs::indicator(ui, p);
            ui.separator();
            let layout = RichText::new(format!(
                "\u{25A4}  Layout   {}",
                p.keymap.hint(Action::ResetLayout).unwrap_or_default()
            ))
            .color(pal.text_muted);
            ui.menu_button(layout, |ui| {
                let (mut explorer, mut results, mut side) =
                    (p.prefs.explorer, p.prefs.results, p.prefs.side_panel);
                if ui.checkbox(&mut explorer, "Explorer").changed() {
                    p.toggle_explorer();
                }
                if ui.checkbox(&mut results, "Results panel").changed() {
                    p.toggle_results();
                }
                if ui.checkbox(&mut side, "History and AI panel").changed() {
                    p.toggle_side_panel();
                }
                ui.separator();
                let (mut aliases, mut marks) = (p.prefs.table_aliases, p.prefs.diagnostics);
                if ui
                    .checkbox(&mut aliases, "Table aliases in completion")
                    .changed()
                {
                    p.toggle_table_aliases();
                }
                if ui.checkbox(&mut marks, "Underline unknown names").changed() {
                    p.toggle_diagnostics();
                }
                ui.separator();
                if ui.button("Reset layout").clicked() {
                    p.reset_layout();
                    ui.close();
                }
            });
            if let Some(crumb) = crumb {
                ui.add_space((ui.available_width() / 2.0 - 140.0).max(8.0));
                ui.label(RichText::new(crumb).color(pal.text_muted));
            }
        });
    });
}

/// Connection state on the left (with the latest message after it), engine and cursor on the
/// right.
fn status_bar(ui: &mut egui::Ui, p: &Presenter) {
    let pal = *theme::palette(ui);
    let line = p.status_line();
    ui.horizontal(|ui| {
        if line.connected {
            ui.label(RichText::new("\u{2713} Connected").color(pal.success));
            ui.label(RichText::new(&line.place).color(pal.text_muted));
        } else {
            ui.label(RichText::new("Not connected").color(pal.text_muted));
        }
        match &p.status {
            Some(Status::Info(m)) => {
                ui.separator();
                ui.label(RichText::new(m).color(pal.text_muted));
            }
            Some(Status::Error(m)) => {
                ui.separator();
                ui.label(RichText::new(m).color(pal.danger));
            }
            None => {}
        }
        if let Some((row, col)) = line.cursor {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(format!("Ln {row}, Col {col}")).color(pal.text_muted));
                ui.label(RichText::new("UTF-8").color(pal.text_muted));
                if let Some(engine) = &line.engine {
                    ui.label(RichText::new(engine).color(pal.text_muted));
                }
            });
        }
    });
}

/// The dialogs drawn headless: real frames, with the pointer clicking where a label was drawn.
#[cfg(test)]
mod dialog_tests {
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
}
