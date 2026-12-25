//! What the window shows while no query tab is open: the saved connections to open, and the
//! few other things that can be done from here.

use client_core::keymap::Action;
use client_core::presenter::{Presenter, instance_title};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Selectable as _, Sizable as _, StyledExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, IntoElement, Role, TestSupportExt as _, div, px};

use crate::forms::telling;
use crate::model::Model;
use crate::theme::{self, palette};
use crate::widgets::{icon, muted, note, section_label};

/// Connections listed here; all of them are in the explorer.
const LISTED: usize = 8;

pub(crate) fn screen(model: &Entity<Model>, cx: &App) -> impl IntoElement + use<> {
    let p = palette(cx);
    let presenter = model.read(cx).presenter();
    let connections = presenter.connections.iter().take(LISTED).enumerate();
    let connections: Vec<_> = connections
        .map(|(ix, c)| {
            let id = c.id;
            let open = presenter.open.iter().any(|o| o.connection == id);
            let connecting = presenter.connecting.contains(&id);
            let title = instance_title(c);
            let status = presenter.instance_status(c);
            Button::new(("start-connection", ix))
                .outline()
                .h_auto()
                .w_full()
                .py_2()
                .justify_start()
                .selected(connecting)
                .accessibility_label(format!("Connect to {title}"))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(icon("database").text_color(if open {
                            p.success
                        } else {
                            p.text_faint
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().font_semibold().child(title))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(theme::SMALL))
                                        .text_color(p.text_muted)
                                        .child(status),
                                ),
                        )
                        .when(connecting, |d| d.child(Spinner::new().small())),
                )
                .on_click(telling(model, move |p| {
                    // An open one gets another tab.
                    let session = p
                        .open
                        .iter()
                        .find(|o| o.connection == id)
                        .map(|o| o.session);
                    match session {
                        Some(session) => {
                            p.new_tab(session);
                        }
                        None => p.connect(id),
                    }
                }))
        })
        .collect();
    let more = presenter.connections.len().saturating_sub(LISTED);
    let palette_key = presenter
        .keymap
        .hint(Action::CommandPalette)
        .unwrap_or_default();
    let action = |id: &'static str, label: &'static str, f: fn(&mut Presenter)| {
        Button::new(id)
            .ghost()
            .small()
            .label(label)
            .on_click(telling(model, f))
    };
    div()
        .id("start-screen")
        .role(Role::Region)
        .aria_label("Start")
        .test_support()
        .size_full()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .p_6()
        .child(
            div()
                .w_full()
                .max_w(px(460.))
                .flex()
                .flex_col()
                .gap_3()
                .child(div().text_size(px(20.)).font_bold().child("Fathom"))
                .child(muted("Open a connection to start writing queries", cx))
                .when(!connections.is_empty(), |d| {
                    d.child(section_label("Connections", cx))
                        .children(connections)
                })
                .when(more > 0, |d| {
                    d.child(note(format!("{more} more in the explorer"), cx))
                })
                .child(
                    div().flex().child(
                        Button::new("start-add")
                            .primary()
                            .small()
                            .label("New connection")
                            .on_click(telling(model, Presenter::new_connection_form)),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .pt_3()
                        .border_t_1()
                        .border_color(p.border)
                        .child(action("start-storage", "Storage", |p| {
                            p.open_storage_dialog();
                        }))
                        .child(action("start-restore", "Restore a backup", |p| {
                            p.open_restore_dialog(None, None);
                        }))
                        .child(action("start-settings", "Settings", |p| {
                            p.settings_open = true;
                        })),
                )
                .child(note(
                    format!("{palette_key} searches commands, tables and saved queries."),
                    cx,
                )),
        )
}
