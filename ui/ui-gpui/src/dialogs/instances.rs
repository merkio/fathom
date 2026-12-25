//! "Database instances": which databases of each instance the explorer shows.

use client_core::presenter::{InstanceTab, Presenter, instances_heading};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Disableable as _, IconName, Sizable as _, StyledExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, IntoElement, Render, Role, Subscription, Window, div, px, uniform_list,
};

use super::{Built, footer, subtitle, tell};
use crate::model::{Changed, Model};
use crate::theme::palette;
use crate::widgets::{muted, note, said, section_label};

struct Instances {
    model: Entity<Model>,
    search: Entity<InputState>,
    /// Which instance the search box belongs to.
    selected: Option<domain::ConnectionId>,
    _subscriptions: Vec<Subscription>,
}

impl Instances {
    fn databases(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let presenter = self.model.read(cx).presenter();
        let Some(state) = presenter.instances.clone() else {
            return div();
        };
        let rows = presenter.visible_database_rows();
        let connected = state
            .selected
            .is_some_and(|id| presenter.open.iter().any(|o| o.connection == id));
        let total = presenter.databases_of_selected().len();
        let empty = if connected {
            "No databases match."
        } else {
            "Connect to this instance to list its databases."
        };
        let count = rows.len();
        let model = self.model.clone();
        let checked = state.checked.clone();
        let p = palette(cx);
        let list = uniform_list("instance-databases", count, move |range, _, _| {
            range
                .map(|ix| {
                    let row = rows[ix].clone();
                    let (model, name) = (model.clone(), row.name.clone());
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(px(28.))
                        .child(
                            Checkbox::new(("database-row", ix))
                                .small()
                                .checked(checked.contains(&row.name))
                                .label(row.name.clone())
                                .accessibility_label(row.name.clone())
                                .on_change(move |_, _, cx| {
                                    model.update(cx, |m, cx| {
                                        m.act(cx, |p| p.toggle_database(&name));
                                    });
                                }),
                        )
                        .child(div().text_color(p.text_muted).text_size(px(12.)).child(
                            if row.counted {
                                format!("{} tables", row.tables)
                            } else {
                                "not open".to_owned()
                            },
                        ))
                })
                .collect()
        })
        .h(px(220.));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(section_label("Show in explorer", cx))
            .child(
                Input::new(&self.search)
                    .small()
                    .aria_label("Search databases"),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(tell(
                        Button::new("select-all-databases")
                            .link()
                            .small()
                            .label("Select all"),
                        &self.model,
                        cx,
                        Presenter::select_all_databases,
                    ))
                    .child(tell(
                        Button::new("refresh-databases")
                            .link()
                            .small()
                            .label("Refresh list"),
                        &self.model,
                        cx,
                        Presenter::refresh_instance_databases,
                    )),
            )
            .when(count == 0, |d| d.child(muted(empty, cx).h(px(220.))))
            .when(count > 0, |d| d.child(list))
            .child(said(
                "databases-selected",
                format!(
                    "{} of {total} databases selected \u{00B7} Hiding does not disconnect a \
                     database.",
                    state.checked.len()
                ),
            ))
            .text_size(px(13.))
    }
}

impl Render for Instances {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let Some(state) = presenter.instances.clone() else {
            return div();
        };
        let connections = presenter.connections.clone();
        let connected: Vec<bool> = connections
            .iter()
            .map(|c| presenter.open.iter().any(|o| o.connection == c.id))
            .collect();
        let selected = state
            .selected
            .and_then(|id| connections.iter().find(|c| c.id == id))
            .cloned();
        let list = connections.iter().enumerate().map(|(ix, c)| {
            let active = state.selected == Some(c.id);
            let status = format!(
                "{} \u{00B7} {}",
                c.driver_kind.as_str(),
                if connected[ix] {
                    "Connected"
                } else {
                    "Disconnected"
                }
            );
            let id = c.id;
            tell(
                Button::new(("instance", ix))
                    .ghost()
                    .w_full()
                    .h(px(46.))
                    .justify_start()
                    .aria_selected(active)
                    .accessibility_label(format!("{}, {status}", c.name))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .items_start()
                            .child(
                                div()
                                    .truncate()
                                    .when(active, |d| d.text_color(p.accent_text).font_semibold())
                                    .child(c.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(p.text_muted)
                                    .child(status),
                            ),
                    )
                    .when(active, |b| b.bg(p.accent_soft)),
                &self.model,
                cx,
                move |p| p.select_instance(id),
            )
        });
        let list: Vec<_> = list.collect();
        let count = connections.len();
        let left = div()
            .w(px(250.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_1()
            .pr_3()
            .border_r_1()
            .border_color(p.border)
            .child(section_label(&instances_heading(count), cx))
            .child(
                div()
                    .id("instance-list")
                    .flex_1()
                    .min_h_0()
                    .max_h(px(300.))
                    .overflow_y_scroll()
                    .children(list),
            )
            .child(tell(
                Button::new("add-another-instance")
                    .outline()
                    .small()
                    .icon(IconName::Plus)
                    .label("Add instance"),
                &self.model,
                cx,
                |p| {
                    p.close_instances();
                    p.new_connection_form();
                },
            ));
        let right = match selected {
            None => div().child(muted("Add an instance to get started", cx)),
            Some(profile) => {
                let id = profile.id;
                let port = profile
                    .port
                    .map_or_else(|| "default".to_owned(), |p| p.to_string());
                let tab = state.tab;
                let switch = |cx: &mut Context<Self>, id: &'static str, label, to: InstanceTab| {
                    div()
                        .border_b_2()
                        .border_color(if tab == to {
                            p.accent
                        } else {
                            gpui_kit::transparent_black()
                        })
                        .child(tell(
                            Button::new(id)
                                .ghost()
                                .small()
                                .role(Role::Tab)
                                .aria_selected(tab == to)
                                .label(label),
                            &self.model,
                            cx,
                            move |p| {
                                if let Some(open) = p.instances.as_mut() {
                                    open.tab = to;
                                }
                            },
                        ))
                };
                let tabs = div()
                    .flex()
                    .gap_2()
                    .border_b_1()
                    .border_color(p.border)
                    .child(switch(
                        cx,
                        "tab-databases",
                        "Databases",
                        InstanceTab::Databases,
                    ))
                    .child(switch(
                        cx,
                        "tab-instance",
                        "Connection",
                        InstanceTab::Connection,
                    ));
                let body = match tab {
                    InstanceTab::Databases => self.databases(cx),
                    InstanceTab::Connection => {
                        let facts = [
                            ("Engine", profile.driver_kind.as_str().to_owned()),
                            ("Host", profile.host.clone()),
                            ("Port", port.clone()),
                            (
                                "Default database",
                                profile.database.clone().unwrap_or_else(|| "-".into()),
                            ),
                            ("User", profile.username.clone()),
                        ];
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(facts.into_iter().map(|(label, value)| {
                                div()
                                    .flex()
                                    .gap_3()
                                    .child(div().w(px(130.)).text_color(p.text_muted).child(label))
                                    .child(value)
                            }))
                            .child(note(
                                "Passwords are kept in the system keychain, never shown here.",
                                cx,
                            ))
                    }
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .child(div().font_bold().child(profile.name.clone()))
                            .child(tell(
                                Button::new("edit-instance")
                                    .link()
                                    .small()
                                    .label("Edit connection..."),
                                &self.model,
                                cx,
                                move |p| {
                                    p.close_instances();
                                    p.edit_connection(id);
                                },
                            )),
                    )
                    .child(muted(format!("{}:{port}", profile.host), cx))
                    .child(tabs)
                    .child(body)
            }
        };
        let nothing = state.selected.is_none();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(subtitle(
                "Connect once. Choose exactly what appears in your explorer.",
                cx,
            ))
            .child(
                div()
                    .flex()
                    .gap_4()
                    .h(px(400.))
                    .child(left)
                    .child(right.flex_1().min_w_0()),
            )
            .child(
                footer()
                    .justify_between()
                    .child(note(
                        "Visibility is saved per instance in this workspace.",
                        cx,
                    ))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(tell(
                                Button::new("cancel-instances").outline().label("Cancel"),
                                &self.model,
                                cx,
                                Presenter::close_instances,
                            ))
                            .child(tell(
                                Button::new("save-visibility")
                                    .primary()
                                    .label("Save visibility")
                                    .disabled(nothing),
                                &self.model,
                                cx,
                                Presenter::save_visibility,
                            )),
                    ),
            )
    }
}

pub(super) fn build(model: Entity<Model>, window: &mut Window, cx: &mut App) -> Built {
    let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search databases..."));
    let view = cx.new(|cx| {
        let subscriptions = vec![
            cx.subscribe(
                &search,
                |this: &mut Instances, search, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        let text = search.read(cx).value().to_string();
                        this.model.update(cx, |m, cx| {
                            m.act(cx, |p| {
                                if let Some(open) = p.instances.as_mut() {
                                    open.search = text;
                                }
                            });
                        });
                    }
                },
            ),
            cx.subscribe_in(
                &model,
                window,
                |this: &mut Instances, model, _: &Changed, window, cx| {
                    // Another instance starts with an empty search.
                    let state = model.read(cx).presenter().instances.as_ref();
                    let selected = state.and_then(|s| s.selected);
                    if selected != this.selected {
                        this.selected = selected;
                        this.search.update(cx, |s, cx| s.set_value("", window, cx));
                    }
                    cx.notify();
                },
            ),
        ];
        let selected = model
            .read(cx)
            .presenter()
            .instances
            .as_ref()
            .and_then(|s| s.selected);
        Instances {
            model,
            search,
            selected,
            _subscriptions: subscriptions,
        }
    });
    Built {
        view: view.into(),
        width: px(860.),
        title: "Database instances".into(),
        confirm: None,
    }
}
