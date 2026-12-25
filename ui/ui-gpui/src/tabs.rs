//! The tab bar and, under it, the query's connection, database and buttons.

use client_core::TabId;
use client_core::keymap::Action;
use client_core::presenter::{TabState, database_label};
use domain::DatabaseModel;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable as _, IconName, Sizable as _, StyledExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    Context, Entity, IntoElement, Render, Role, Subscription, TestSupportExt as _, Window, div, px,
};

use crate::model::{Changed, Model};
use crate::theme::palette;
use crate::widgets::{icon, muted, said};

pub(crate) struct Tabs {
    model: Entity<Model>,
    /// What was last drawn, so that typing does not redraw the bar.
    drawn: Vec<(TabId, String, bool, bool)>,
    _subscription: Subscription,
}

/// Each tab's title, whether it runs and whether it has unsaved changes.
fn titles(model: &Model) -> Vec<(TabId, String, bool, bool)> {
    let p = model.presenter();
    p.tabs
        .iter()
        .map(|t| {
            (
                t.id,
                t.title.clone(),
                matches!(t.state, TabState::Running),
                p.is_dirty(t.id),
            )
        })
        .collect()
}

impl Tabs {
    pub fn new(model: Entity<Model>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&model, |this, model, changed: &Changed, cx| {
            if *changed == Changed::All || titles(model.read(cx)) != this.drawn {
                cx.notify();
            }
        });
        Self {
            model,
            drawn: Vec::new(),
            _subscription: subscription,
        }
    }

    fn bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        self.drawn = titles(self.model.read(cx));
        let presenter = self.model.read(cx).presenter();
        let selected = presenter.selected;
        let can_add = !presenter.open.is_empty();
        let tabs = self
            .drawn
            .iter()
            .enumerate()
            .map(|(ix, (id, title, running, dirty))| {
                let (id, active) = (*id, selected == Some(*id));
                let mut shown = title.clone();
                if *running {
                    shown.push_str(" ...");
                }
                let spoken = if *dirty {
                    format!("{shown}, unsaved changes")
                } else {
                    shown.clone()
                };
                if *dirty {
                    shown = format!("\u{25CF} {shown}");
                }
                div()
                    .flex()
                    .items_center()
                    .h_full()
                    .flex_shrink_0()
                    .border_b_2()
                    .border_color(if active {
                        p.accent
                    } else {
                        gpui_kit::transparent_black()
                    })
                    .child(
                        Button::new(("tab", ix))
                            .ghost()
                            .small()
                            .role(Role::Tab)
                            .aria_selected(active)
                            .accessibility_label(spoken)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(icon("code-xml").small().text_color(if active {
                                        p.accent
                                    } else {
                                        p.text_faint
                                    }))
                                    .child(
                                        div()
                                            .max_w(px(220.))
                                            .truncate()
                                            .text_color(if active { p.text } else { p.text_muted })
                                            .child(shown),
                                    ),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.model
                                    .update(cx, |m, cx| m.act(cx, |p| p.select_tab(id)));
                            })),
                    )
                    .child(
                        Button::new(("close-tab", ix))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .accessibility_label(format!("Close {title}"))
                            .tooltip("Close tab")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.model
                                    .update(cx, |m, cx| m.act(cx, |p| p.close_tab(id)));
                            })),
                    )
            });
        let tabs: Vec<_> = tabs.collect();
        div()
            .id("tab-bar")
            .role(Role::TabList)
            .aria_label("Query tabs")
            .test_support()
            .flex()
            .items_center()
            .h(px(36.))
            .flex_shrink_0()
            .px_2()
            .gap_2()
            .border_b_1()
            .border_color(p.border)
            .overflow_x_scroll()
            .children(tabs)
            .when(can_add, |d| {
                d.child(
                    Button::new("new-tab")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Plus)
                        .accessibility_label("New query tab")
                        .tooltip("New query tab")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model.update(cx, |m, cx| {
                                m.act(cx, |p| {
                                    p.new_query();
                                });
                            });
                        })),
                )
            })
    }

    /// The connection of the tab and, where there is a choice, its database.
    fn database(&self, id: TabId, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let tab = presenter.tabs.iter().find(|t| t.id == id)?;
        let connection = tab.connection;
        let name = presenter
            .open
            .iter()
            .find(|o| o.connection == connection)?
            .name
            .clone();
        let slash = || div().text_color(p.text_faint).child("/");
        let row = div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(said("query-connection", name).font_semibold().truncate());
        if presenter.model_of(connection) == DatabaseModel::Single {
            let file = presenter
                .connections
                .iter()
                .find(|c| c.id == connection)
                .map(database_label)
                .filter(|d| !d.is_empty());
            return Some(
                row.when_some(file, |row, file| row.child(slash()).child(muted(file, cx))),
            );
        }
        let opening = tab.switching.is_some();
        let detached = tab.session.is_none();
        let shown = tab
            .switching
            .clone()
            .or_else(|| tab.database.clone())
            .unwrap_or_else(|| "(no database)".to_owned());
        let can_default = presenter.can_set_default(id);
        let model = self.model.clone();
        let button = Button::new("database")
            .outline()
            .small()
            .dropdown_caret(true)
            .label(shown.clone())
            .accessibility_label(format!("Database: {shown}"))
            .dropdown_menu(move |mut menu, _, cx: &mut Context<_>| {
                let presenter = model.read(cx).presenter();
                let current = presenter
                    .tabs
                    .iter()
                    .find(|t| t.id == id)
                    .and_then(|t| t.database.clone());
                for d in presenter.databases_for_tab(id) {
                    let mut label = d.name.clone();
                    if !d.accessible {
                        label.push_str("  (no access)");
                    } else if d.system {
                        label.push_str("  (system)");
                    }
                    let model = model.clone();
                    let database = d.name.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(current.as_ref() == Some(&d.name))
                            .disabled(!d.accessible)
                            .on_click(move |_, _, cx| {
                                model.update(cx, |m, cx| {
                                    m.act(cx, |p| p.switch_database(id, &database));
                                });
                            }),
                    );
                }
                menu.scrollable(true)
            });
        Some(
            row.child(slash())
                .child(button)
                .when(opening, |row| {
                    row.child(Spinner::new().small())
                        .child(muted("Opening...", cx))
                })
                .when(!opening && detached, |row| {
                    row.child(said("database-closed", "not open").text_color(p.text_muted))
                })
                .when(can_default, |row| {
                    row.child(
                        Button::new("set-default")
                            .ghost()
                            .small()
                            .label("Set as default")
                            .tooltip("Start this connection in this database")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.model.update(cx, |m, cx| {
                                    m.act(cx, |p| p.set_default_database(id));
                                });
                            })),
                    )
                }),
        )
    }

    fn toolbar(&self, id: TabId, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = palette(cx);
        let database = self.database(id, cx);
        let presenter = self.model.read(cx).presenter();
        let running = presenter
            .tabs
            .iter()
            .any(|t| t.id == id && matches!(t.state, TabState::Running));
        let run_key = presenter.keymap.hint(Action::RunQuery).unwrap_or_default();
        let save_key = presenter.keymap.hint(Action::SaveQuery).unwrap_or_default();
        div()
            .id("query-toolbar")
            .role(Role::Toolbar)
            .aria_label("Query")
            .test_support()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .py_1p5()
            .flex_shrink_0()
            .children(database)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .when(running, |d| {
                        d.child(Spinner::new().small())
                            .child(muted("Running...", cx))
                            .child(
                                Button::new("cancel-query")
                                    .outline()
                                    .small()
                                    .label("Cancel")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.model.update(cx, |m, cx| m.act(cx, |p| p.cancel(id)));
                                    })),
                            )
                    })
                    .child(
                        Button::new("save-to-storage")
                            .ghost()
                            .small()
                            .icon(icon("cloud-upload"))
                            .accessibility_label("Save to storage")
                            .tooltip("Write this SQL as a .sql file to a storage")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.model
                                    .update(cx, |m, cx| m.act(cx, |p| p.open_save_script()));
                            })),
                    )
                    .child(
                        Button::new("open-from-storage")
                            .ghost()
                            .small()
                            .icon(icon("cloud-download"))
                            .accessibility_label("Open from storage")
                            .tooltip("Open a .sql file in a new tab, without running it")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.model
                                    .update(cx, |m, cx| m.act(cx, |p| p.open_script_browser()));
                            })),
                    )
                    .child(
                        Button::new("save-query")
                            .outline()
                            .small()
                            .label("Save")
                            .tooltip(format!("Keep this query under a name ({save_key})"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.model
                                    .update(cx, |m, cx| m.act(cx, |p| p.save_current()));
                            })),
                    )
                    .child(
                        Button::new("run-query")
                            .primary()
                            .small()
                            .disabled(running)
                            .accessibility_label("Run query")
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(icon("play").xsmall())
                                    .child("Run query")
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(gpui_kit::white().opacity(0.8))
                                            .child(run_key),
                                    ),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.model.update(cx, |m, cx| m.act(cx, |p| p.run(id)));
                            })),
                    )
                    .text_color(p.text),
            )
    }
}

impl Render for Tabs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.model.read(cx).presenter().selected;
        let bar = self.bar(cx);
        let toolbar = selected.map(|id| self.toolbar(id, cx));
        div().flex().flex_col().child(bar).children(toolbar)
    }
}
