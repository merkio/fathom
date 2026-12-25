//! The left column: the explorer with its search and toggles, then the saved queries.

use client_core::keymap::Action;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, IconName, Sizable as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, Context, Entity, IntoElement, Render, Role, SharedString, Subscription,
    TestSupportExt as _, Window, div, px,
};

use crate::explorer::Explorer;
use crate::model::{Changed, Model};
use crate::theme::palette;
use crate::widgets::{muted, note, said, section_label};

pub(crate) struct Sidebar {
    model: Entity<Model>,
    explorer: Entity<Explorer>,
    filter: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl Sidebar {
    pub fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Find an object..."));
        let explorer = cx.new(|cx| Explorer::new(model.clone(), cx));
        let subscriptions = vec![
            cx.subscribe(&model, |_, _, changed: &Changed, cx| {
                if *changed == Changed::All {
                    cx.notify();
                }
            }),
            cx.subscribe(&filter, |this, filter, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = filter.read(cx).value().to_string();
                    this.model.update(cx, |m, cx| {
                        m.act(cx, |p| p.explorer_filter = text);
                    });
                }
            }),
        ];
        Self {
            model,
            explorer,
            filter,
            _subscriptions: subscriptions,
        }
    }

    pub fn explorer(&self) -> Entity<Explorer> {
        self.explorer.clone()
    }

    fn saved_queries(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let mut list = div()
            .id("saved-queries")
            .flex()
            .flex_col()
            .gap_0p5()
            .max_h(px(180.))
            .overflow_y_scroll();
        if presenter.saved.is_empty() {
            let key = presenter.keymap.hint(Action::SaveQuery).unwrap_or_default();
            list = list.child(note(format!("Press {key} to keep a query"), cx));
        }
        for (ix, q) in presenter.saved.iter().enumerate() {
            let id = q.id;
            let row = div().flex().items_center().gap_1();
            let row = if presenter.confirm_delete == Some(id) {
                row.child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_color(p.danger)
                        .child(format!("Delete `{}`?", q.name)),
                )
                .child(
                    Button::new(("confirm-delete-saved", ix))
                        .danger()
                        .xsmall()
                        .label("Delete")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model.update(cx, |m, cx| {
                                m.act(cx, |p| p.confirm_delete_saved());
                            });
                        })),
                )
                .child(
                    Button::new(("keep-saved", ix))
                        .outline()
                        .xsmall()
                        .label("Keep")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model.update(cx, |m, cx| {
                                m.act(cx, |p| p.cancel_delete_saved());
                            });
                        })),
                )
            } else {
                let open_here = presenter.tabs.iter().any(|t| t.saved == Some(id));
                row.child(
                    div().flex_1().min_w_0().child(
                        Button::new(("open-saved", ix))
                            .ghost()
                            .small()
                            .w_full()
                            .justify_start()
                            .accessibility_label(q.name.clone())
                            .tooltip(q.text.lines().next().unwrap_or_default().to_owned())
                            .child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .when(open_here, |d| d.text_color(p.accent_text))
                                    .child(q.name.clone()),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.model
                                    .update(cx, |m, cx| m.act(cx, |p| p.open_saved(id)));
                            })),
                    ),
                )
                .child(
                    Button::new(("delete-saved", ix))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .accessibility_label(format!("Delete saved query {}", q.name))
                        .tooltip("Delete this saved query")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.model.update(cx, |m, cx| {
                                m.act(cx, |p| p.request_delete_saved(id));
                            });
                        })),
                )
            };
            list = list.child(row);
        }
        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_1()
            .pt_2()
            .border_t_1()
            .border_color(p.border)
            .child(section_label("Saved queries", cx))
            .child(list)
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let toggle_hint = presenter
            .keymap
            .hint(Action::ToggleExplorer)
            .unwrap_or_default();
        let all = presenter.prefs.all_databases;
        let empty = presenter.connections.is_empty();
        let problems = presenter.connection_problems.clone();
        let add = |cx: &mut Context<Self>, id: &'static str| {
            Button::new(id).on_click(cx.listener(|this, _, _, cx| {
                this.model
                    .update(cx, |m, cx| m.act(cx, |p| p.new_connection_form()));
            }))
        };
        div()
            .id("sidebar")
            .role(Role::Navigation)
            .aria_label("Explorer")
            .test_support()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .bg(p.surface)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_label("Explorer", cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(p.text_faint)
                                    .child(toggle_hint),
                            )
                            .child(
                                add(cx, "add-instance")
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Plus)
                                    .accessibility_label("Add a database instance")
                                    .tooltip("Add a database instance"),
                            ),
                    ),
            )
            .child(
                Input::new(&self.filter)
                    .small()
                    .aria_label("Find an object")
                    .prefix(
                        Icon::new(IconName::Search)
                            .xsmall()
                            .text_color(p.text_muted),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_label("Instances", cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(12.))
                            .child(
                                Checkbox::new("all-databases")
                                    .small()
                                    .checked(all)
                                    .label("All databases")
                                    .on_change(cx.listener(|this, _, _, cx| {
                                        this.model.update(cx, |m, cx| {
                                            m.act(cx, |p| p.toggle_all_databases());
                                        });
                                    })),
                            )
                            .child(
                                Button::new("manage-instances")
                                    .link()
                                    .xsmall()
                                    .label("Manage...")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.model.update(cx, |m, cx| {
                                            m.act(cx, |p| p.open_instances(None));
                                        });
                                    })),
                            ),
                    ),
            )
            .children(problems.into_iter().map(|m| {
                said(SharedString::from(m.clone()), m)
                    .text_size(px(12.))
                    .text_color(p.danger)
            }))
            .map(|d| {
                if empty {
                    d.child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap_1()
                            .child(muted("No instances yet.", cx))
                            .child(
                                add(cx, "add-first-instance")
                                    .link()
                                    .small()
                                    .label("Add a database instance"),
                            ),
                    )
                } else {
                    d.child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(AnyView::from(self.explorer.clone())),
                    )
                }
            })
            .child(self.saved_queries(cx))
            .child(
                div().flex_shrink_0().child(
                    Button::new("storage-connections")
                        .ghost()
                        .small()
                        .w_full()
                        .justify_start()
                        .accessibility_label("Storage connections...")
                        .child(div().w_full().child("Storage connections..."))
                        .tooltip("Where exports, scripts and backups can be written")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model
                                .update(cx, |m, cx| m.act(cx, |p| p.open_storage_dialog()));
                        })),
                ),
            )
    }
}
