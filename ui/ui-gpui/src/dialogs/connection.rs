//! The add and edit form of a database instance.

use client_core::form::ConnectionForm;
use client_core::presenter::{OPTIONS_HELP, Presenter, SECRETS_SAVED};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, IntoElement, Render, Role, Subscription, Window, div, px};

use super::{Built, field, footer, subtitle, tell};
use crate::model::{Changed, Model};
use crate::theme::palette;
use crate::widgets::note;

/// A text field of the form.
#[derive(Clone, Copy)]
enum Field {
    Name,
    Host,
    Port,
    Database,
    Username,
    Password,
}

const FIELDS: [Field; 6] = [
    Field::Name,
    Field::Host,
    Field::Port,
    Field::Database,
    Field::Username,
    Field::Password,
];

impl Field {
    fn label(self) -> &'static str {
        match self {
            Field::Name => "Instance name",
            Field::Host => "Host",
            Field::Port => "Port",
            Field::Database => "Database (optional), or file for SQLite",
            Field::Username => "Username",
            Field::Password => "Password",
        }
    }

    fn of(self, f: &mut ConnectionForm) -> &mut String {
        match self {
            Field::Name => &mut f.name,
            Field::Host => &mut f.host,
            Field::Port => &mut f.port,
            Field::Database => &mut f.database,
            Field::Username => &mut f.username,
            Field::Password => &mut f.password,
        }
    }
}

struct Form {
    model: Entity<Model>,
    inputs: Vec<Entity<InputState>>,
    options: Entity<TextareaState>,
    _subscriptions: Vec<Subscription>,
}

/// Enter: what the dialog's main button does.
fn submit(p: &mut Presenter) {
    match p.form.as_ref().map(ConnectionForm::is_editing) {
        Some(true) => p.save_form(),
        Some(false) => p.save_form_and_choose(),
        None => {}
    }
}

impl Form {
    fn set(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut ConnectionForm)) {
        self.model.update(cx, |m, cx| {
            m.act(cx, |p| {
                if let Some(form) = p.form.as_mut() {
                    f(form);
                }
            });
        });
    }

    fn input(&self, field_: Field, cx: &App) -> gpui_kit::Div {
        let input = Input::new(&self.inputs[field_ as usize]).aria_label(field_.label());
        let input = if matches!(field_, Field::Password) {
            input.mask_toggle()
        } else {
            input
        };
        field(field_.label(), input, cx)
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let presenter = self.model.read(cx).presenter();
        let Some(form) = presenter.form.as_ref() else {
            return div();
        };
        let editing = form.is_editing();
        let advanced = form.show_advanced;
        let read_only = form.read_only;
        let inline = form.inline_ai;
        let kind = form.driver_kind.clone();
        let testing = presenter.testing;
        let secrets = presenter.secrets_note().unwrap_or(SECRETS_SAVED);
        let tab_button = |id: &'static str, label: &'static str, active: bool, to: bool| {
            (
                Button::new(id)
                    .ghost()
                    .small()
                    .role(Role::Tab)
                    .aria_selected(active)
                    .label(label),
                active,
                to,
            )
        };
        let tabs = [
            tab_button("tab-connection", "Connection", !advanced, false),
            tab_button("tab-options", "TLS / SSL and options", advanced, true),
        ]
        .map(|(button, active, to)| {
            div()
                .border_b_2()
                .border_color(if active {
                    p.accent
                } else {
                    gpui_kit::transparent_black()
                })
                .child(button.on_click(cx.listener(move |this, _, _, cx| {
                    this.set(cx, |f| f.show_advanced = to);
                })))
        });
        let body = if advanced {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(field(
                    "Driver options (one key=value per line)",
                    Textarea::new(&self.options)
                        .h(px(160.))
                        .aria_label("Driver options"),
                    cx,
                ))
                .child(note(OPTIONS_HELP, cx))
        } else {
            let model = self.model.clone();
            let engine = Button::new("engine")
                .outline()
                .w_full()
                .dropdown_caret(true)
                .label(kind.clone())
                .accessibility_label(format!("Database engine: {kind}"))
                .dropdown_menu(move |mut menu, _, cx: &mut Context<_>| {
                    for k in model.read(cx).presenter().driver_kinds() {
                        let model = model.clone();
                        let name = k.as_str().to_owned();
                        menu = menu.item(
                            PopupMenuItem::new(name.clone())
                                .checked(name == kind)
                                .on_click(move |_, _, cx| {
                                    let name = name.clone();
                                    model.update(cx, |m, cx| {
                                        m.act(cx, |p| {
                                            if let Some(f) = p.form.as_mut() {
                                                f.driver_kind = name;
                                            }
                                        });
                                    });
                                }),
                        );
                    }
                    menu
                });
            let two = |a: gpui_kit::Div, b: gpui_kit::Div, narrow: bool| {
                div().flex().gap_3().child(a.flex_1()).child(if narrow {
                    b.w(px(140.))
                } else {
                    b.flex_1()
                })
            };
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(field("Database engine", engine, cx))
                .child(self.input(Field::Name, cx))
                .child(two(
                    self.input(Field::Host, cx),
                    self.input(Field::Port, cx),
                    true,
                ))
                .child(two(
                    self.input(Field::Database, cx),
                    self.input(Field::Username, cx),
                    false,
                ))
                .child(self.input(Field::Password, cx))
                .child(note(secrets, cx))
                .child(
                    Checkbox::new("read-only")
                        .small()
                        .checked(read_only)
                        .label("Read-only: only allow plain reads (blocks writes and DDL)")
                        .on_change(cx.listener(|this, checked: &bool, _, cx| {
                            let on = *checked;
                            this.set(cx, |f| f.read_only = on);
                        })),
                )
                .child(field(
                    "AI inline suggestions",
                    crate::forms::choices(
                        "inline-override",
                        [
                            (None, "Use the global setting"),
                            (Some(true), "On for this connection"),
                            (Some(false), "Off for this connection"),
                        ]
                        .map(|(v, label)| (v, gpui_kit::SharedString::from(label), true)),
                        &inline,
                        &self.model,
                        |p, choice| {
                            if let Some(f) = p.form.as_mut() {
                                f.inline_ai = choice;
                            }
                        },
                    ),
                    cx,
                ))
        };
        let primary =
            |label: &'static str, id: &'static str| Button::new(id).primary().label(label);
        let buttons = footer()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(tell(
                        Button::new("test-connection")
                            .outline()
                            .label("Test connection")
                            .disabled(testing),
                        &self.model,
                        cx,
                        Presenter::test_form,
                    ))
                    .when(testing, |d| d.child(Spinner::new().small())),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(tell(
                        Button::new("cancel-connection").outline().label("Cancel"),
                        &self.model,
                        cx,
                        Presenter::cancel_form,
                    ))
                    .when(editing, |d| {
                        d.child(tell(
                            primary("Save", "save-connection"),
                            &self.model,
                            cx,
                            Presenter::save_form,
                        ))
                    })
                    .when(!editing, |d| {
                        d.child(tell(
                            Button::new("save-connection").outline().label("Save only"),
                            &self.model,
                            cx,
                            Presenter::save_form,
                        ))
                        .child(tell(
                            primary("Connect & choose databases", "connect-and-choose"),
                            &self.model,
                            cx,
                            Presenter::save_form_and_choose,
                        ))
                    }),
            );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(subtitle(
                "Save a connection, then select the databases you want to see.",
                cx,
            ))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .border_b_1()
                    .border_color(p.border)
                    .children(tabs),
            )
            .child(body)
            .child(buttons)
    }
}

pub(super) fn build(model: Entity<Model>, window: &mut Window, cx: &mut App) -> Built {
    let form = model.read(cx).presenter().form.clone().unwrap_or_default();
    let editing = form.is_editing();
    let mut values = form.clone();
    let inputs: Vec<Entity<InputState>> = FIELDS
        .into_iter()
        .map(|f| {
            let value = f.of(&mut values).clone();
            cx.new(|cx| {
                let input = InputState::new(window, cx).default_value(value);
                match f {
                    Field::Password => {
                        input
                            .masked(true)
                            .placeholder(if editing { "unchanged" } else { "" })
                    }
                    Field::Port => input.placeholder("driver default"),
                    _ => input,
                }
            })
        })
        .collect();
    let options = cx.new(|cx| {
        TextareaState::new(window, cx)
            .placeholder("sslmode=verify-full\nsslrootcert=/path/to/ca.pem")
            .default_value(form.extra_options.clone())
    });
    let name = inputs[Field::Name as usize].clone();
    let view = cx.new(|cx| {
        let mut subscriptions: Vec<Subscription> = FIELDS
            .into_iter()
            .zip(&inputs)
            .map(|(f, input)| {
                cx.subscribe(
                    input,
                    move |this: &mut Form, input, event: &InputEvent, cx| match event {
                        InputEvent::Change => {
                            let value = input.read(cx).value().to_string();
                            this.set(cx, |form| *f.of(form) = value);
                        }
                        InputEvent::PressEnter { .. } => {
                            this.model.update(cx, |m, cx| m.act(cx, submit));
                        }
                        InputEvent::Focus | InputEvent::Blur => {}
                    },
                )
            })
            .collect();
        subscriptions.push(cx.subscribe(
            &options,
            |this: &mut Form, options, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = options.read(cx).value().to_string();
                    this.set(cx, |form| form.extra_options = value);
                }
            },
        ));
        subscriptions.push(cx.subscribe(&model, |_, _, _: &Changed, cx| cx.notify()));
        Form {
            model,
            inputs,
            options,
            _subscriptions: subscriptions,
        }
    });
    window.defer(cx, move |window, cx| {
        name.update(cx, |s, cx| s.focus(window, cx));
    });
    Built {
        view: view.into(),
        width: px(620.),
        title: if editing {
            "Edit database instance"
        } else {
            "Add database instance"
        }
        .into(),
        confirm: Some(submit),
    }
}
