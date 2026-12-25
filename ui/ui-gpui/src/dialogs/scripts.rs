//! "Save to storage" and "Open from storage": `.sql` files on the configured destinations.

use client_core::presenter::{Load, Presenter, ScriptMode, ScriptsDialog, size_label};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable as _, IconName, Sizable as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, IntoElement, Render, Subscription, Window, div, px,
};

use super::{Built, footer, subtitle};
use crate::forms::{Bound, BoundSpec, labelled, storage_picker, telling};
use crate::model::{Changed, Model};
use crate::theme::{self, palette};
use crate::widgets::{busy, muted, said};

struct Scripts {
    model: Entity<Model>,
    folder: Bound,
    name: Bound,
    filter: Bound,
    _subscription: Subscription,
}

fn set(p: &mut Presenter, f: impl FnOnce(&mut ScriptsDialog)) {
    if let Some(dialog) = p.scripts.as_mut() {
        f(dialog);
    }
}

impl Scripts {
    fn files(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let Some(dialog) = presenter.scripts.as_ref() else {
            return div().into_any_element();
        };
        let (confirm, working) = (dialog.confirm_delete.clone(), dialog.busy);
        let (listing_note, loading) = match &dialog.files {
            Load::Loading => (None, true),
            Load::Failed(e) => (Some((e.clone(), p.danger)), false),
            Load::Ready(l) if l.truncated => (
                Some(("There are more files than are shown.".to_owned(), p.warning)),
                false,
            ),
            Load::Ready(l) if l.files.is_empty() => (
                Some(("No .sql files here.".to_owned(), p.text_muted)),
                false,
            ),
            Load::Ready(_) => (None, false),
        };
        let files = presenter.script_files();
        let rows = files.into_iter().enumerate().map(|(ix, f)| {
            let row = div().flex().items_center().gap_2();
            if confirm.as_ref() == Some(&f.path) {
                return row
                    .child(
                        said(
                            "delete-script-question",
                            format!("Delete `{}` from the storage?", f.path),
                        )
                        .flex_1()
                        .min_w_0()
                        .text_color(p.danger),
                    )
                    .child(
                        Button::new(("confirm-delete-script", ix))
                            .danger()
                            .xsmall()
                            .label("Delete")
                            .accessibility_label("Delete file")
                            .on_click(telling(&self.model, Presenter::confirm_delete_script)),
                    )
                    .child(
                        Button::new(("keep-script", ix))
                            .outline()
                            .xsmall()
                            .label("Keep")
                            .accessibility_label("Keep file")
                            .on_click(telling(&self.model, Presenter::cancel_delete_script)),
                    );
            }
            let (open, delete) = (f.path.clone(), f.path.clone());
            row.child(
                div().flex_1().min_w_0().child(
                    Button::new(("open-script", ix))
                        .ghost()
                        .small()
                        .w_full()
                        .justify_start()
                        .accessibility_label(f.path.clone())
                        .child(div().w_full().truncate().child(f.path.clone()))
                        .disabled(working)
                        .on_click(telling(&self.model, move |p| p.open_script(&open))),
                ),
            )
            .child(
                div()
                    .text_size(px(theme::TINY))
                    .text_color(p.text_muted)
                    .child(size_label(f.size)),
            )
            .child(
                Button::new(("delete-script", ix))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .accessibility_label(format!("Delete {}", f.path))
                    .tooltip("Delete this file")
                    .on_click(telling(&self.model, move |p| {
                        p.request_delete_script(&delete);
                    })),
            )
        });
        let rows: Vec<_> = rows.collect();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().child(self.filter.input("Filter by name")))
                    .child(
                        Button::new("refresh-scripts")
                            .outline()
                            .small()
                            .label("Refresh")
                            .on_click(telling(&self.model, Presenter::refresh_scripts)),
                    ),
            )
            .when(loading, |d| d.child(busy("Listing...", cx)))
            .child(
                div()
                    .id("script-files")
                    .flex_shrink_0()
                    .h(px(240.))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .children(listing_note.map(|(text, color)| said("script-note", text).text_color(color)))
            .into_any_element()
    }
}

impl Render for Scripts {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let Some(dialog) = self.model.read(cx).presenter().scripts.as_ref() else {
            return div();
        };
        let mode = dialog.mode;
        let (chosen, working, error) = (
            dialog.destination.clone(),
            dialog.busy,
            dialog.error.clone(),
        );
        let (folder, name, filter) = (
            dialog.folder.clone(),
            dialog.name.clone(),
            dialog.filter.clone(),
        );
        self.folder.sync(&folder, window, cx);
        self.name.sync(&name, window, cx);
        self.filter.sync(&filter, window, cx);
        let body = match mode {
            ScriptMode::Save => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(labelled(
                    "Folder path",
                    self.folder.input("Folder path"),
                    cx,
                ))
                .child(labelled("File name", self.name.input("File name"), cx))
                .into_any_element(),
            ScriptMode::Open => self.files(cx),
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(subtitle(
                match mode {
                    ScriptMode::Save => {
                        "Writes the SQL as a new .sql file. Existing files are never overwritten."
                    }
                    ScriptMode::Open => "Opens a .sql file in a new tab. It is not run.",
                },
                cx,
            ))
            .child(labelled(
                "Storage",
                div().flex().child(storage_picker(
                    "script-storage",
                    chosen.as_deref(),
                    &self.model,
                    cx,
                    |p, name| p.choose_script_destination(name),
                )),
                cx,
            ))
            .when(chosen.is_none(), |d| {
                d.child(muted("No storage is configured.", cx))
            })
            .child(body)
            .children(error.map(|e| said("script-error", e).text_color(p.danger)))
            .child(
                footer()
                    .when(working, |d| d.child(Spinner::new().small()))
                    .child(
                        Button::new("close-scripts")
                            .outline()
                            .small()
                            .label("Close")
                            .on_click(telling(&self.model, Presenter::close_scripts)),
                    )
                    .when(mode == ScriptMode::Save, |d| {
                        d.child(
                            Button::new("save-script")
                                .primary()
                                .small()
                                .label("Save")
                                .accessibility_label("Save the script")
                                .disabled(working || chosen.is_none())
                                .on_click(telling(&self.model, Presenter::save_script)),
                        )
                    }),
            )
    }
}

pub(super) fn build(model: Entity<Model>, window: &mut Window, cx: &mut App) -> Built {
    let dialog = model.read(cx).presenter().scripts.as_ref();
    let mode = dialog.map_or(ScriptMode::Open, |d| d.mode);
    let (folder, name) =
        dialog.map_or_else(Default::default, |d| (d.folder.clone(), d.name.clone()));
    let view = cx.new(|cx| {
        let folder = Bound::new(
            &model,
            BoundSpec::new(folder)
                .placeholder("queries/reports/")
                .enter(Presenter::save_script),
            |p, text| set(p, |d| d.folder = text),
            window,
            cx,
        );
        let name = Bound::new(
            &model,
            BoundSpec::new(name)
                .placeholder("script.sql")
                .enter(Presenter::save_script),
            |p, text| set(p, |d| d.name = text),
            window,
            cx,
        );
        let filter = Bound::new(
            &model,
            BoundSpec::new("").placeholder("Filter by name..."),
            |p, text| set(p, |d| d.filter = text),
            window,
            cx,
        );
        let subscription = cx.subscribe(&model, |_, _, _: &Changed, cx| cx.notify());
        let focus = if mode == ScriptMode::Save {
            name.state.clone()
        } else {
            filter.state.clone()
        };
        window.defer(cx, move |window, cx| {
            focus.update(cx, |s, cx| s.focus(window, cx));
        });
        Scripts {
            model,
            folder,
            name,
            filter,
            _subscription: subscription,
        }
    });
    Built {
        view: view.into(),
        width: px(580.),
        title: match mode {
            ScriptMode::Save => "Save to storage",
            ScriptMode::Open => "Open from storage",
        }
        .into(),
        confirm: None,
    }
}
