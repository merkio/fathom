//! "Storage connections": those of `fathom.toml` (read-only) and the ones added here, with a
//! connection test and the form whose fields the backend gives.

use application::usecases::FormField;
use client_core::presenter::{Presenter, StorageForm, TestState, kind_label};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, StyledExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, IntoElement, Render, SharedString, Subscription, Window, div,
    px,
};

use super::{Built, footer, subtitle};
use crate::forms::{Bound, BoundSpec, labelled, picker, telling};
use crate::model::{Changed, Model};
use crate::theme::{self, palette};
use crate::widgets::{band, muted, note, said};

/// The inputs of the form on screen.
struct Inputs {
    /// The connection and kind they were made for.
    of: (Option<String>, String),
    name: Bound,
    /// In the order of the fields; none where the field is a choice.
    fields: Vec<(FormField, Option<Bound>)>,
}

struct Storage {
    model: Entity<Model>,
    inputs: Option<Inputs>,
    _subscription: Subscription,
}

fn value_of(form: &StorageForm, field: &FormField) -> String {
    let values = if field.secret {
        &form.secrets
    } else {
        &form.settings
    };
    values.get(&field.key).cloned().unwrap_or_default()
}

impl Storage {
    /// Makes the inputs of a form that has just been opened and drops those of a closed one.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let presenter = self.model.read(cx).presenter();
        let Some(form) = presenter.storage_form.clone() else {
            self.inputs = None;
            return;
        };
        let of = (form.original.clone(), form.kind.clone());
        if self.inputs.as_ref().is_some_and(|i| i.of == of) {
            return;
        }
        let fields = presenter.storage_fields(&form.kind);
        let name = Bound::new(
            &self.model,
            BoundSpec::new(form.name.clone())
                .placeholder("Analytics archive")
                .enter(Presenter::submit_storage_form),
            |p, text| {
                if let Some(f) = p.storage_form.as_mut() {
                    f.name = text;
                }
            },
            window,
            cx,
        );
        let fields = fields
            .into_iter()
            .map(|field| {
                let input = field.choices.is_empty().then(|| {
                    let mut spec = BoundSpec::new(value_of(&form, &field))
                        .enter(Presenter::submit_storage_form)
                        .placeholder(if field.secret && form.stored_secrets {
                            "unchanged (type to replace)".to_owned()
                        } else {
                            field.hint.clone()
                        });
                    if field.secret {
                        spec = spec.secret();
                    }
                    let (key, secret) = (field.key.clone(), field.secret);
                    Bound::new(
                        &self.model,
                        spec,
                        move |p, text| {
                            if let Some(f) = p.storage_form.as_mut() {
                                let values = if secret {
                                    &mut f.secrets
                                } else {
                                    &mut f.settings
                                };
                                values.insert(key.clone(), text);
                            }
                        },
                        window,
                        cx,
                    )
                });
                (field, input)
            })
            .collect();
        let focus = name.state.clone();
        window.defer(cx, move |window, cx| {
            focus.update(cx, |s, cx| s.focus(window, cx));
        });
        self.inputs = Some(Inputs { of, name, fields });
    }

    fn list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let selected = presenter.storage_dialog.clone().flatten();
        let editing = presenter.storage_form.is_some();
        let items = presenter.destinations.iter().enumerate().map(|(ix, d)| {
            let active = !editing && selected.as_deref() == Some(d.name.as_str());
            let name = d.name.clone();
            let detail = format!(
                "{}{}",
                kind_label(&d.kind),
                if d.editable {
                    ""
                } else {
                    " \u{00B7} fathom.toml"
                }
            );
            Button::new(("storage", ix))
                .ghost()
                .small()
                .w_full()
                .h_auto()
                .py_1()
                .justify_start()
                .selected(active)
                .aria_selected(active)
                .accessibility_label(format!("{}, {detail}", d.name))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .child(div().truncate().child(d.name.clone()))
                        .child(
                            div()
                                .text_size(px(theme::TINY))
                                .text_color(p.text_muted)
                                .child(detail),
                        ),
                )
                .on_click(telling(&self.model, move |p| {
                    p.cancel_storage_form();
                    p.select_storage(&name);
                }))
        });
        let items: Vec<_> = items.collect();
        let add = presenter
            .storage_kinds
            .iter()
            .enumerate()
            .map(|(ix, kind)| {
                let kind = kind.clone();
                let label = format!("+ Add {}", application::usecases::form_for(&kind).0);
                Button::new(("add-storage", ix))
                    .outline()
                    .small()
                    .label(label.clone())
                    .accessibility_label(label)
                    .on_click(telling(&self.model, move |p| p.new_storage_form(&kind)))
            });
        let none = presenter.storage_kinds.is_empty();
        let add: Vec<_> = add.collect();
        div()
            .w(px(230.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_1()
            .pr_2()
            .border_r_1()
            .border_color(p.border)
            .child(
                div()
                    .id("storage-list")
                    .flex_shrink_0()
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .children(items),
            )
            .children(add)
            .when(none, |d| d.child(note("No adapters are enabled.", cx)))
    }

    fn details(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let selected = presenter.storage_dialog.clone().flatten();
        let Some(d) =
            selected.and_then(|n| presenter.destinations.iter().find(|d| d.name == n).cloned())
        else {
            return muted("No storage connections yet. Add one.", cx).into_any_element();
        };
        let test = presenter.destination_tests.get(&d.name).cloned();
        let (tested, color) = match &test {
            None => ("Not tested", p.text_muted),
            Some(TestState::Testing) => ("Testing...", p.text_muted),
            Some(TestState::Ok) => ("Connected", p.success),
            Some(TestState::Failed(_)) => ("Failed", p.danger),
        };
        let source = if d.editable {
            "Saved in this app"
        } else {
            "fathom.toml (read-only)"
        };
        let row = |id: &'static str, label: &'static str, value: String| {
            div()
                .flex()
                .gap_2()
                .child(
                    div()
                        .w(px(80.))
                        .flex_shrink_0()
                        .text_color(p.text_muted)
                        .child(label),
                )
                .child(said(id, value).min_w_0())
        };
        let (testing, name) = (matches!(test, Some(TestState::Testing)), d.name.clone());
        let (edit, delete) = (d.name.clone(), d.name.clone());
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap_2()
                    .child(said("storage-name", d.name.clone()).font_bold())
                    .child(said("storage-state", tested).text_color(color)),
            )
            .child(row("storage-kind", "Type", kind_label(&d.kind)))
            .child(row("storage-location", "Location", d.location.clone()))
            .child(row("storage-source", "Source", source.to_owned()))
            .when_some(
                match test {
                    Some(TestState::Failed(m)) => Some(m),
                    _ => None,
                },
                |el, message| el.child(said("storage-failure", message).text_color(p.danger)),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("test-storage")
                            .outline()
                            .small()
                            .label("Test connection")
                            .tooltip("Writes and removes a tiny probe file")
                            .disabled(testing)
                            .on_click(telling(&self.model, move |p| p.test_destination(&name))),
                    )
                    .when(d.editable, |el| {
                        el.child(
                            Button::new("edit-storage")
                                .outline()
                                .small()
                                .label("Edit")
                                .on_click(telling(&self.model, move |p| {
                                    p.edit_storage_form(&edit);
                                })),
                        )
                        .child(
                            Button::new("delete-storage")
                                .outline()
                                .small()
                                .label("Delete")
                                .on_click(telling(&self.model, move |p| {
                                    p.request_delete_storage(&delete);
                                })),
                        )
                    }),
            )
            .into_any_element()
    }

    fn form(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = palette(cx);
        let inputs = self.inputs.as_ref()?;
        let form = self.model.read(cx).presenter().storage_form.clone()?;
        let secrets = self.model.read(cx).presenter().secrets_note();
        let title = if form.original.is_some() {
            "Edit connection"
        } else {
            "New connection"
        };
        let fields: Vec<gpui_kit::Div> = inputs
            .fields
            .iter()
            .enumerate()
            .map(|(ix, (field, input))| {
                let label = if field.required {
                    format!("{} *", field.label)
                } else {
                    field.label.clone()
                };
                match input {
                    Some(input) => labelled(label, input.input(field.label.clone()), cx),
                    None => {
                        let current = value_of(&form, field);
                        let shown = |v: &str| -> SharedString {
                            if v.is_empty() {
                                "None".into()
                            } else {
                                v.to_owned().into()
                            }
                        };
                        let options = field
                            .choices
                            .iter()
                            .map(|c| (shown(c), *c == current))
                            .collect();
                        let (key, choices) = (field.key.clone(), field.choices.clone());
                        labelled(
                            label,
                            picker(
                                ("storage-choice", ix),
                                &field.label,
                                shown(&current),
                                options,
                                &self.model,
                                move |p, at| {
                                    if let Some((f, value)) =
                                        p.storage_form.as_mut().zip(choices.get(at))
                                    {
                                        f.settings.insert(key.clone(), value.clone());
                                    }
                                },
                            ),
                            cx,
                        )
                    }
                }
            })
            .collect();
        let testing = matches!(form.test, Some(TestState::Testing));
        let tested = match &form.test {
            Some(TestState::Ok) => Some((
                "Connected: a probe file was written and removed.".to_owned(),
                p.success,
            )),
            Some(TestState::Failed(m)) => Some((m.clone(), p.danger)),
            Some(TestState::Testing) => Some(("Testing...".to_owned(), p.text_muted)),
            None => None,
        };
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(said("storage-form-title", title).font_bold())
                .child(note(
                    application::usecases::form_for(&form.kind).0.to_owned(),
                    cx,
                ))
                .child(labelled(
                    "Connection name",
                    inputs.name.input("Connection name"),
                    cx,
                ))
                // Two beside each other, so that a long form fits the window.
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .children(fields.into_iter().map(|f| f.w(px(240.)))),
                )
                .children(secrets.map(|s| note(s, cx)))
                .children(
                    form.error
                        .clone()
                        .map(|e| said("storage-error", e).text_color(p.danger)),
                )
                .children(
                    tested.map(|(text, color)| said("storage-tested", text).text_color(color)),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("test-storage-form")
                                .outline()
                                .small()
                                .label("Test connection")
                                .disabled(testing)
                                .on_click(telling(&self.model, Presenter::test_storage_form)),
                        )
                        .child(
                            Button::new("save-storage")
                                .primary()
                                .small()
                                .label("Save")
                                .disabled(form.busy)
                                .on_click(telling(&self.model, Presenter::submit_storage_form)),
                        )
                        .child(
                            Button::new("cancel-storage-form")
                                .outline()
                                .small()
                                .label("Cancel")
                                .on_click(telling(&self.model, Presenter::cancel_storage_form)),
                        ),
                )
                .into_any_element(),
        )
    }
}

impl Render for Storage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        self.follow(window, cx);
        let problems = self.model.read(cx).presenter().destination_problems.clone();
        let list = self.list(cx);
        let right = match self.form(cx) {
            Some(form) => form,
            None => self.details(cx),
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(subtitle(
                "Destinations for exports, SQL scripts and backups. Separate from your database \
                 connections.",
                cx,
            ))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .min_h(px(280.))
                    .child(list)
                    .child(div().flex_1().min_w_0().child(right)),
            )
            .when(!problems.is_empty(), |d| {
                d.child(
                    band(p.warning_soft, p.warning)
                        .child(div().font_bold().child("Problems in the configuration"))
                        .children(problems.into_iter().enumerate().map(|(ix, m)| {
                            said(("storage-problem", ix), m).text_size(px(theme::SMALL))
                        })),
                )
            })
            .child(
                footer()
                    .justify_between()
                    .child(note(
                        "Stored keys are never shown. Connections from fathom.toml are read-only.",
                        cx,
                    ))
                    .child(
                        Button::new("close-storage")
                            .outline()
                            .small()
                            .label("Close")
                            .accessibility_label("Close storage connections")
                            .on_click(telling(&self.model, Presenter::close_storage_dialog)),
                    ),
            )
    }
}

pub(super) fn build(model: Entity<Model>, cx: &mut App) -> Built {
    let view = cx.new(|cx| {
        let subscription = cx.subscribe(&model, |_, _, _: &Changed, cx| cx.notify());
        Storage {
            model,
            inputs: None,
            _subscription: subscription,
        }
    });
    Built {
        view: view.into(),
        width: px(780.),
        title: "Storage connections".into(),
        confirm: None,
    }
}
