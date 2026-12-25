//! The smaller dialogs: the two questions, the cell viewer, saving a query and the shortcuts.

use client_core::keymap::{Keymap, format_shortcut};
use client_core::presenter::{NULL_TEXT, Presenter};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{Sizable as _, StyledExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, ClipboardItem, Context, Entity, IntoElement, Render, Subscription, Window, div,
    px,
};

use super::{Built, field, footer, subtitle, tell};
use crate::model::{Changed, Model};
use crate::theme::{self, palette};
use crate::widgets::{band, muted, said, section_label};

/// A view that only draws from the model, redrawn when it changes.
struct Plain {
    model: Entity<Model>,
    draw: fn(&mut Plain, &mut Context<Plain>) -> gpui_kit::AnyElement,
    _subscription: Subscription,
}

impl Render for Plain {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        (self.draw)(self, cx)
    }
}

fn plain(
    model: Entity<Model>,
    draw: fn(&mut Plain, &mut Context<Plain>) -> gpui_kit::AnyElement,
    cx: &mut App,
) -> AnyView {
    cx.new(|cx| {
        let subscription = cx.subscribe(&model, |_, _, _: &Changed, cx| cx.notify());
        Plain {
            model,
            draw,
            _subscription: subscription,
        }
    })
    .into()
}

pub(super) fn switch(model: Entity<Model>, cx: &mut App) -> Built {
    let view = plain(
        model,
        |this, cx| {
            let question = this.model.read(cx).presenter().switch_question();
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(said("switch-question", question.unwrap_or_default()))
                .child(
                    footer()
                        .child(tell(
                            Button::new("cancel-switch").outline().label("Cancel"),
                            &this.model,
                            cx,
                            |p| p.cancel_database_switch(),
                        ))
                        .child(tell(
                            Button::new("confirm-switch")
                                .danger()
                                .label("Discard and switch"),
                            &this.model,
                            cx,
                            |p| p.confirm_database_switch(),
                        )),
                )
                .into_any_element()
        },
        cx,
    );
    Built {
        view,
        width: px(440.),
        title: "Switch database?".into(),
        confirm: None,
    }
}

pub(super) fn delete_connection(model: Entity<Model>, cx: &mut App) -> Built {
    let view = plain(
        model,
        |this, cx| {
            let question = this.model.read(cx).presenter().delete_connection_question();
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(said("delete-question", question.unwrap_or_default()))
                .child(
                    footer()
                        .child(tell(
                            Button::new("keep-connection").outline().label("Keep it"),
                            &this.model,
                            cx,
                            |p| p.cancel_delete_connection(),
                        ))
                        .child(tell(
                            Button::new("delete-connection")
                                .danger()
                                .label("Delete connection"),
                            &this.model,
                            cx,
                            |p| p.confirm_delete_connection(),
                        )),
                )
                .into_any_element()
        },
        cx,
    );
    Built {
        view,
        width: px(440.),
        title: "Delete connection?".into(),
        confirm: None,
    }
}

pub(super) fn delete_storage(model: Entity<Model>, cx: &mut App) -> Built {
    let view = plain(
        model,
        |this, cx| {
            let question = this.model.read(cx).presenter().delete_storage_question();
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(said(
                    "delete-storage-question",
                    question.unwrap_or_default(),
                ))
                .child(
                    footer()
                        .child(tell(
                            Button::new("keep-storage").outline().label("Keep it"),
                            &this.model,
                            cx,
                            |p| p.cancel_delete_storage(),
                        ))
                        .child(tell(
                            Button::new("confirm-delete-storage")
                                .danger()
                                .label("Delete storage connection"),
                            &this.model,
                            cx,
                            |p| p.confirm_delete_storage(),
                        )),
                )
                .into_any_element()
        },
        cx,
    );
    Built {
        view,
        width: px(440.),
        title: "Delete storage connection?".into(),
        confirm: None,
    }
}

/// Exactly what a request would send.
pub(super) fn preview(model: Entity<Model>, cx: &mut App) -> Built {
    let view = plain(
        model,
        |this, cx| {
            let p = palette(cx);
            let Some(preview) = this.model.read(cx).presenter().ai.preview.clone() else {
                return div().into_any_element();
            };
            let mono = {
                use gpui_kit::component::ActiveTheme as _;
                cx.theme().mono_font_family.clone()
            };
            let block = |id: gpui_kit::ElementId, title: String, text: String| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().font_bold().child(title))
                    .child(
                        said(id, text)
                            .font_family(mono.clone())
                            .text_size(px(theme::SMALL)),
                    )
            };
            let rows = if preview.includes_sample_rows {
                "INCLUDED (you ticked the box)"
            } else {
                "not included"
            };
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(said(
                    "preview-to",
                    format!(
                        "To {} ({}), template {}",
                        preview.provider.as_str(),
                        preview.model.as_str(),
                        preview.template
                    ),
                ))
                .child(said(
                    "preview-what",
                    format!(
                        "Schema: {} of {} tables. Row data: {rows}.",
                        preview.schema_tables_sent, preview.schema_tables_total
                    ),
                ))
                .child(
                    div()
                        .id("preview-text")
                        .flex_shrink_0()
                        .max_h(px(420.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .p_2()
                        .rounded(px(6.))
                        .bg(p.surface)
                        .child(block(
                            "preview-system".into(),
                            "System".to_owned(),
                            preview.system.clone(),
                        ))
                        .children(preview.messages.iter().enumerate().map(|(ix, m)| {
                            block(
                                ("preview-message", ix).into(),
                                format!("{:?}", m.role),
                                m.content.clone(),
                            )
                        })),
                )
                .child(footer().child(tell(
                    Button::new("close-preview").outline().label("Close"),
                    &this.model,
                    cx,
                    |p| p.ai.preview = None,
                )))
                .into_any_element()
        },
        cx,
    );
    Built {
        view,
        width: px(680.),
        title: "What will be sent".into(),
        confirm: None,
    }
}

struct Viewer {
    model: Entity<Model>,
    text: Entity<TextareaState>,
}

impl Render for Viewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let Some(view) = self.model.read(cx).presenter().viewer.clone() else {
            return div();
        };
        let body = if view.null {
            div()
                .h(px(120.))
                .italic()
                .text_color(p.text_muted)
                .child(said("cell-value", NULL_TEXT))
        } else if view.text.is_empty() {
            div().h(px(120.)).child(muted("Empty text", cx))
        } else {
            div().child(
                Textarea::new(&self.text)
                    .readonly(true)
                    .h(px(360.))
                    .aria_label(format!("Value of {}", view.column)),
            )
        };
        let text = view.text.clone();
        let model = self.model.clone();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(said(
                "cell-type",
                format!("{}, {}", view.data_type, view.size),
            ))
            .child(body)
            .child(
                footer()
                    .child(
                        Button::new("copy-value")
                            .outline()
                            .label("Copy")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                                model.update(cx, |m, cx| {
                                    m.act(cx, |p| p.status_info("Copied the value"));
                                });
                            })),
                    )
                    .child(tell(
                        Button::new("close-viewer").primary().label("Done"),
                        &self.model,
                        cx,
                        Presenter::close_viewer,
                    )),
            )
    }
}

pub(super) fn viewer(model: Entity<Model>, window: &mut Window, cx: &mut App) -> Built {
    let shown = model.read(cx).presenter().viewer.clone();
    let title = shown
        .as_ref()
        .map_or_else(String::new, |v| v.column.clone());
    let text = cx.new(|cx| {
        let text = shown.map_or_else(String::new, |v| v.text);
        TextareaState::new(window, cx).default_value(text)
    });
    Built {
        view: cx.new(|_| Viewer { model, text }).into(),
        width: px(680.),
        title: title.into(),
        confirm: Some(Presenter::close_viewer),
    }
}

struct Save {
    model: Entity<Model>,
    name: Entity<InputState>,
    _subscription: Subscription,
}

impl Render for Save {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(subtitle(
                "Keep this SQL under a name, to open it again from the sidebar.",
                cx,
            ))
            .child(field("Name", Input::new(&self.name).aria_label("Name"), cx))
            .child(
                footer()
                    .child(tell(
                        Button::new("cancel-save").outline().label("Cancel"),
                        &self.model,
                        cx,
                        Presenter::cancel_save_dialog,
                    ))
                    .child(tell(
                        Button::new("confirm-save").primary().label("Save"),
                        &self.model,
                        cx,
                        Presenter::confirm_save,
                    )),
            )
    }
}

pub(super) fn save_query(model: Entity<Model>, window: &mut Window, cx: &mut App) -> Built {
    let dialog = model.read(cx).presenter().save_dialog.clone();
    let as_new = dialog.as_ref().is_some_and(|d| d.as_new);
    let name = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("customers.sql")
            .default_value(dialog.map_or_else(String::new, |d| d.name))
    });
    let view = cx.new(|cx| {
        let subscription = cx.subscribe(&name, |this: &mut Save, name, event: &InputEvent, cx| {
            let text = name.read(cx).value().to_string();
            match event {
                InputEvent::Change => {
                    this.model
                        .update(cx, |m, cx| m.act(cx, |p| p.set_save_name(text)));
                }
                InputEvent::PressEnter { .. } => {
                    this.model
                        .update(cx, |m, cx| m.act(cx, Presenter::confirm_save));
                }
                InputEvent::Focus | InputEvent::Blur => {}
            }
        });
        Save {
            model,
            name: name.clone(),
            _subscription: subscription,
        }
    });
    let focus = name.clone();
    window.defer(cx, move |window, cx| {
        focus.update(cx, |s, cx| s.focus(window, cx));
    });
    Built {
        view: view.into(),
        width: px(440.),
        title: if as_new {
            "Save query as"
        } else {
            "Save query"
        }
        .into(),
        confirm: None,
    }
}

pub(super) fn shortcuts(model: Entity<Model>, cx: &mut App) -> Built {
    let view = plain(
        model,
        |this, cx| {
            let p = palette(cx);
            let presenter = this.model.read(cx).presenter();
            let cell = |text: String| div().flex_1().min_w_0().child(text);
            let head = |text| div().flex_1().child(section_label(text, cx));
            let rows: Vec<_> = presenter
                .actions()
                .map(|action| {
                    let bound: Vec<String> = presenter
                        .keymap
                        .bindings(action)
                        .iter()
                        .map(format_shortcut)
                        .collect();
                    let changed = presenter.keymap.bindings(action) != Keymap::defaults(action);
                    let text = if bound.is_empty() {
                        "not assigned".to_owned()
                    } else {
                        bound.join("  or  ")
                    };
                    div()
                        .flex()
                        .gap_4()
                        .py_0p5()
                        .child(cell(action.label().to_owned()))
                        .child(
                            div()
                                .flex_1()
                                .when(changed, |d| d.text_color(p.accent_text))
                                .child(said(
                                    gpui_kit::SharedString::from(format!(
                                        "shortcut-{}",
                                        action.id()
                                    )),
                                    text,
                                )),
                        )
                        .child(cell(action.id().to_owned()).text_color(p.text_muted))
                })
                .collect();
            let problems: Vec<String> = presenter.keymap.problems().to_vec();
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(subtitle(
                    "Change them in the [keys] table of fathom.toml (see \
                     fathom.example.toml). Restart Fathom to apply.",
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .gap_4()
                        .child(head("Action"))
                        .child(head("Shortcut"))
                        .child(head("Name in fathom.toml")),
                )
                .child(
                    div()
                        .id("shortcut-rows")
                        .flex_shrink_0()
                        .max_h(px(400.))
                        .overflow_y_scroll()
                        .children(rows),
                )
                .when(!problems.is_empty(), |d| {
                    d.child(
                        band(p.warning_soft, p.warning)
                            .child(div().font_bold().child("Problems in [keys]"))
                            .children(problems),
                    )
                })
                .child(
                    muted(
                        "Highlighted shortcuts differ from the defaults. Copy, paste and text \
                         editing keys belong to your system.",
                        cx,
                    )
                    .text_size(px(12.)),
                )
                .child(
                    footer().child(tell(
                        Button::new("close-shortcuts")
                            .outline()
                            .small()
                            .label("Close"),
                        &this.model,
                        cx,
                        |p| p.shortcuts_dialog = false,
                    )),
                )
                .into_any_element()
        },
        cx,
    );
    Built {
        view,
        width: px(660.),
        title: "Keyboard shortcuts".into(),
        confirm: None,
    }
}
