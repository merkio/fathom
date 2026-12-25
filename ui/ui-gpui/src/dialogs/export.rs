//! "Export": the rows or tables, where to and in which format, and the progress of what was
//! started here. What is offered and refused is the presenter's decision.

use application::export::ExportFormat;
use application::usecases::Rerun;
use client_core::presenter::{ExportJob, Presenter, kind_label};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, IntoElement, Render, SharedString, Subscription, Window, div,
    px,
};

use super::jobs::job_row;
use super::{Built, footer, scrolling, subtitle};
use crate::forms::{Bound, BoundSpec, choices, labelled, storage_picker, telling};
use crate::model::{Changed, Model};
use crate::theme::{self, palette};
use crate::widgets::{note, said};

const FORMATS: [(ExportFormat, &str); 4] = [
    (ExportFormat::Csv, "CSV"),
    (ExportFormat::Json, "JSON"),
    (ExportFormat::Sql, "SQL"),
    (ExportFormat::Parquet, "Parquet"),
];

/// Which rows of a result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rows {
    All,
    Screen,
    Ticked,
}

struct Export {
    model: Entity<Model>,
    folder: Bound,
    name: Bound,
    _subscription: Subscription,
}

impl Export {
    fn form(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let export = &presenter.export;
        let tables = presenter.export_table_files();
        let current = export
            .destination
            .as_ref()
            .and_then(|n| presenter.destinations.iter().find(|d| &d.name == n))
            .cloned();
        let (ticked, hint) = (presenter.selected_row_count(), presenter.export_row_hint());
        let partial = presenter.export_screen_truncated();
        let rerun = export.rerun.clone();
        let format = export.format;
        let rows = if export.selected_only {
            Rows::Ticked
        } else if export.on_screen {
            Rows::Screen
        } else {
            Rows::All
        };
        let (confirm, has_destinations) =
            (export.confirm_rerun, !presenter.destinations.is_empty());
        let chosen = export.destination.clone();
        let path = current.as_ref().and_then(|d| {
            let key =
                application::usecases::export_key(&export.folder, &export.name, format).ok()?;
            Some(format!("{}/{key}", d.location.trim_end_matches('/')))
        });
        let small = |text: String| div().text_size(px(theme::SMALL)).child(text);
        let mut out: Vec<AnyElement> = Vec::new();

        out.push(
            labelled(
                "Destination",
                div()
                    .flex()
                    .gap_2()
                    .child(storage_picker(
                        "export-destination",
                        chosen.as_deref(),
                        &self.model,
                        cx,
                        |p, name| p.choose_destination(name),
                    ))
                    .child(
                        Button::new("manage-storage")
                            .link()
                            .small()
                            .label("Manage connections...")
                            .on_click(telling(&self.model, Presenter::open_storage_dialog)),
                    ),
                cx,
            )
            .into_any_element(),
        );
        if let Some(d) = &current {
            out.push(
                note(
                    format!("Files go to {} ({})", d.location, kind_label(&d.kind)),
                    cx,
                )
                .into_any_element(),
            );
        } else if !has_destinations {
            out.push(
                said(
                    "no-destinations",
                    "No destinations are configured. Add one under Manage connections, or in \
                     fathom.toml.",
                )
                .text_color(p.danger)
                .into_any_element(),
            );
        }
        out.push(
            div()
                .flex()
                .gap_2()
                .child(labelled("Folder path", self.folder.input("Folder path"), cx).flex_1())
                .when(tables.is_empty(), |d| {
                    d.child(labelled("File name", self.name.input("File name"), cx).flex_1())
                })
                .into_any_element(),
        );
        if !tables.is_empty() {
            out.push(
                labelled(
                    "One file per table",
                    div()
                        .id("export-files")
                        .flex_shrink_0()
                        .max_h(px(110.))
                        .overflow_y_scroll()
                        .children(tables.iter().enumerate().map(|(ix, file)| {
                            said(("export-file", ix), file.clone()).text_size(px(theme::SMALL))
                        })),
                    cx,
                )
                .into_any_element(),
            );
        } else if let Some(path) = path {
            out.push(note(path, cx).into_any_element());
        }
        out.push(
            labelled(
                "Format",
                choices(
                    "export-format",
                    FORMATS.map(|(f, label)| (f, SharedString::from(label), true)),
                    &format,
                    &self.model,
                    |p, format| p.export.format = format,
                ),
                cx,
            )
            .into_any_element(),
        );
        if tables.is_empty() {
            let mut options = Vec::new();
            // Running the statement again.
            if !matches!(rerun, Rerun::Refused(_)) {
                options.push((Rows::All, format!("All ({hint}+)").into(), true));
            }
            if rerun != Rerun::Allowed {
                options.push((Rows::Screen, format!("On screen ({hint})").into(), true));
            }
            options.push((
                Rows::Ticked,
                format!("Selected rows ({ticked})").into(),
                ticked > 0,
            ));
            out.push(
                labelled(
                    "Rows",
                    choices("export-rows", options, &rows, &self.model, |p, rows| {
                        p.export.selected_only = rows == Rows::Ticked;
                        p.export.on_screen = rows == Rows::Screen;
                    }),
                    cx,
                )
                .into_any_element(),
            );
            let why = match &rerun {
                Rerun::Allowed => None,
                Rerun::Refused(why) | Rerun::NeedsConfirmation(why) => Some(why.clone()),
            };
            if let Some(why) = why {
                out.push(
                    said("export-rerun", why)
                        .text_color(p.warning)
                        .into_any_element(),
                );
            }
            if matches!(rerun, Rerun::NeedsConfirmation(_)) && rows == Rows::All {
                let model = self.model.clone();
                out.push(
                    Checkbox::new("confirm-rerun")
                        .small()
                        .checked(confirm)
                        .label("Execute this statement again")
                        .accessibility_label("Execute this statement again")
                        .on_change(move |on: &bool, _, cx| {
                            let on = *on;
                            crate::forms::tell(&model, cx, |p| p.export.confirm_rerun = on);
                        })
                        .into_any_element(),
                );
            }
            if rows == Rows::Screen && partial {
                out.push(
                    said(
                        "export-partial",
                        format!(
                            "The grid holds only the first {hint} rows; the others are not \
                             exported."
                        ),
                    )
                    .text_color(p.danger)
                    .into_any_element(),
                );
            }
        }
        let what = if !tables.is_empty() {
            "Exports every row of each table."
        } else if rows == Rows::All {
            "Runs the query again and exports every row it returns."
        } else {
            "Exports the rows on screen; nothing is executed."
        };
        out.push(
            div()
                .flex()
                .flex_col()
                .px_2()
                .py_1()
                .rounded(px(6.))
                .bg(p.surface)
                .child(said("export-what", what))
                .child(
                    small(
                        "Pending edits are not included. Existing files are never overwritten."
                            .to_owned(),
                    )
                    .text_color(p.text_muted),
                )
                .when(format == ExportFormat::Sql, |d| {
                    d.child(
                        small("SQL files hold INSERT statements; Fathom never runs them.".into())
                            .text_color(p.text_muted),
                    )
                })
                .into_any_element(),
        );
        out
    }
}

impl Render for Export {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let (folder, name) = (
            presenter.export.folder.clone(),
            presenter.export.name.clone(),
        );
        self.folder.sync(&folder, window, cx);
        self.name.sync(&name, window, cx);
        let presenter = self.model.read(cx).presenter();
        let watched: Vec<ExportJob> = presenter
            .export
            .watching
            .iter()
            .filter_map(|id| presenter.job(*id).cloned())
            .collect();
        let error = presenter.export.error.clone();
        let button = presenter.export_button();
        let blocked = presenter.export.destination.is_none() || presenter.export_unconfirmed();
        let running = !watched.is_empty();
        let body: Vec<AnyElement> = if running {
            watched
                .iter()
                .enumerate()
                .map(|(ix, job)| job_row(ix, job, &self.model, cx))
                .chain([
                    note("Closing this window does not stop the export.", cx).into_any_element()
                ])
                .collect()
        } else {
            self.form(cx)
        };
        let buttons = if running {
            footer()
                .child(
                    Button::new("cancel-export-jobs")
                        .outline()
                        .small()
                        .label("Cancel export")
                        .on_click(telling(&self.model, Presenter::cancel_watched_jobs)),
                )
                .child(
                    Button::new("export-in-background")
                        .primary()
                        .small()
                        .label("Run in background")
                        .on_click(telling(&self.model, Presenter::close_export_dialog)),
                )
        } else {
            footer()
                .child(
                    Button::new("close-export")
                        .outline()
                        .small()
                        .label("Cancel")
                        .on_click(telling(&self.model, Presenter::close_export_dialog)),
                )
                .child(
                    Button::new("start-export")
                        .primary()
                        .small()
                        .label(button.clone())
                        .accessibility_label(button)
                        .disabled(blocked)
                        .on_click(telling(&self.model, Presenter::start_export)),
                )
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(subtitle(
                "Writes new files to a storage. Existing files are never overwritten.",
                cx,
            ))
            .child(scrolling("export-body", window).children(body))
            .children(error.map(|e| said("export-error", e).text_color(p.danger)))
            .child(buttons)
    }
}

pub(super) fn build(model: Entity<Model>, window: &mut Window, cx: &mut App) -> Built {
    let presenter = model.read(cx).presenter();
    let title = presenter.export_title();
    let export = presenter.export.clone();
    let view = cx.new(|cx| {
        let folder = Bound::new(
            &model,
            BoundSpec::new(export.folder)
                .placeholder("Optional, e.g. exports/customers/")
                .enter(Presenter::start_export),
            |p, text| p.export.folder = text,
            window,
            cx,
        );
        let file = format!("fathom-export.{}", export.format.extension());
        let name = Bound::new(
            &model,
            BoundSpec::new(export.name)
                .placeholder(file)
                .enter(Presenter::start_export),
            |p, text| p.export.name = text,
            window,
            cx,
        );
        let subscription = cx.subscribe(&model, |_, _, _: &Changed, cx| cx.notify());
        Export {
            model,
            folder,
            name,
            _subscription: subscription,
        }
    });
    Built {
        view: view.into(),
        width: px(640.),
        title: title.into(),
        confirm: Some(Presenter::start_export),
    }
}
