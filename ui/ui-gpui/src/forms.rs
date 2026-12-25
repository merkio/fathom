//! Controls the dialogs and the assistant share: text inputs that show a value of the presenter
//! and write back what is typed, a row of choices and a drop-down.

use std::cell::RefCell;
use std::rc::Rc;

use client_core::presenter::Presenter;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Selectable as _, Sizable as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, ElementId, Entity, IntoElement, Role, SharedString,
    Subscription, Window, div,
};

use crate::model::Model;
use crate::theme::{self, palette};

type Tell = Rc<dyn Fn(&mut Presenter)>;

/// Tells the presenter something.
pub(crate) fn tell(model: &Entity<Model>, cx: &mut App, f: impl FnOnce(&mut Presenter)) {
    model.update(cx, |m, cx| m.act(cx, f));
}

/// A click that tells the presenter something.
pub(crate) fn telling(
    model: &Entity<Model>,
    f: impl Fn(&mut Presenter) + 'static,
) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
    let model = model.clone();
    move |_, _, cx| tell(&model, cx, &f)
}

/// The presenter's value as last shown. The input is only written to when that changes, so
/// that what is being typed is never put back before the presenter has heard of it.
struct Seen(RefCell<String>);

impl Seen {
    fn changed(&self, value: &str) -> bool {
        let new = *self.0.borrow() != value;
        if new {
            value.clone_into(&mut self.0.borrow_mut());
        }
        new
    }
}

/// One line of text bound to a value of the presenter.
pub(crate) struct Bound {
    pub state: Entity<InputState>,
    seen: Seen,
    _subscription: Subscription,
}

/// What a [`Bound`] input is.
pub(crate) struct BoundSpec {
    pub value: String,
    pub placeholder: SharedString,
    /// A password or key.
    pub secret: bool,
    /// What Enter does, if anything.
    pub enter: Option<fn(&mut Presenter)>,
}

impl BoundSpec {
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            placeholder: SharedString::default(),
            secret: false,
            enter: None,
        }
    }

    pub fn placeholder(mut self, text: impl Into<SharedString>) -> Self {
        self.placeholder = text.into();
        self
    }

    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }

    pub fn enter(mut self, f: fn(&mut Presenter)) -> Self {
        self.enter = Some(f);
        self
    }
}

impl Bound {
    pub fn new<V: 'static>(
        model: &Entity<Model>,
        spec: BoundSpec,
        set: impl Fn(&mut Presenter, String) + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        let seen = Seen(RefCell::new(spec.value.clone()));
        let state = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(spec.placeholder)
                .masked(spec.secret)
                .default_value(spec.value)
        });
        let model = model.clone();
        let enter = spec.enter;
        let subscription = cx.subscribe(
            &state,
            move |_, state, event: &InputEvent, cx| match event {
                InputEvent::Change => {
                    let text = state.read(cx).value().to_string();
                    tell(&model, cx, |p| set(p, text));
                }
                InputEvent::PressEnter { .. } => {
                    if let Some(enter) = enter {
                        tell(&model, cx, enter);
                    }
                }
                InputEvent::Focus | InputEvent::Blur => {}
            },
        );
        Self {
            state,
            seen,
            _subscription: subscription,
        }
    }

    /// Shows what the presenter holds, where it was changed by something else than typing.
    pub fn sync(&self, value: &str, window: &mut Window, cx: &mut App) {
        if self.seen.changed(value) && self.state.read(cx).value() != value {
            let value = value.to_owned();
            self.state
                .update(cx, |s, cx| s.set_value(value, window, cx));
        }
    }

    pub fn input(&self, label: impl Into<SharedString>) -> Input {
        Input::new(&self.state).small().aria_label(label.into())
    }
}

/// Several lines of text bound to a value of the presenter.
pub(crate) struct BoundArea {
    pub state: Entity<TextareaState>,
    seen: Seen,
    _subscription: Subscription,
}

impl BoundArea {
    pub fn new<V: 'static>(
        model: &Entity<Model>,
        value: String,
        set: impl Fn(&mut Presenter, String) + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        let seen = Seen(RefCell::new(value.clone()));
        let state = cx.new(|cx| TextareaState::new(window, cx).default_value(value));
        let model = model.clone();
        let subscription = cx.subscribe(&state, move |_, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let text = state.read(cx).value().to_string();
                tell(&model, cx, |p| set(p, text));
            }
        });
        Self {
            state,
            seen,
            _subscription: subscription,
        }
    }

    pub fn sync(&self, value: &str, window: &mut Window, cx: &mut App) {
        if self.seen.changed(value) && self.state.read(cx).value() != value {
            let value = value.to_owned();
            self.state
                .update(cx, |s, cx| s.set_value(value, window, cx));
        }
    }

    pub fn textarea(&self, label: impl Into<SharedString>) -> Textarea {
        Textarea::new(&self.state).aria_label(label.into())
    }
}

/// A labelled control of a form.
pub(crate) fn labelled(label: impl Into<SharedString>, control: impl IntoElement, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_size(gpui_kit::px(theme::SMALL))
                .text_color(palette(cx).text_muted)
                .child(label.into()),
        )
        .child(control)
}

/// One of a few choices, all of them on screen. Each is labelled with what it says.
pub(crate) fn choices<T: Clone + PartialEq + 'static>(
    id: &'static str,
    options: impl IntoIterator<Item = (T, SharedString, bool)>,
    current: &T,
    model: &Entity<Model>,
    pick: impl Fn(&mut Presenter, T) + 'static,
) -> Div {
    let pick = Rc::new(pick);
    div()
        .flex()
        .flex_wrap()
        .gap_1()
        .children(
            options
                .into_iter()
                .enumerate()
                .map(|(ix, (value, label, enabled))| {
                    let on = value == *current;
                    let pick = pick.clone();
                    let tell: Tell = Rc::new(move |p| pick(p, value.clone()));
                    let model = model.clone();
                    Button::new((id, ix))
                        .outline()
                        .small()
                        .role(Role::RadioButton)
                        .selected(on)
                        .aria_selected(on)
                        .label(label.clone())
                        .accessibility_label(label)
                        .when(!enabled, |b| {
                            gpui_kit::component::Disableable::disabled(b, true)
                        })
                        .on_click(move |_, _, cx| {
                            let tell = tell.clone();
                            self::tell(&model, cx, |p| tell(p));
                        })
                }),
        )
}

/// A button that drops down a list to choose one of.
pub(crate) fn picker(
    id: impl Into<ElementId>,
    what: &str,
    shown: impl Into<SharedString>,
    options: Vec<(SharedString, bool)>,
    model: &Entity<Model>,
    pick: impl Fn(&mut Presenter, usize) + 'static,
) -> AnyElement {
    let shown: SharedString = shown.into();
    let pick = Rc::new(pick);
    let model = model.clone();
    Button::new(id)
        .outline()
        .small()
        .dropdown_caret(true)
        .label(shown.clone())
        .accessibility_label(format!("{what}: {shown}"))
        .dropdown_menu(move |mut menu, _, _: &mut Context<_>| {
            for (ix, (label, on)) in options.iter().enumerate() {
                let (model, pick) = (model.clone(), pick.clone());
                menu = menu.item(
                    PopupMenuItem::new(label.clone())
                        .checked(*on)
                        .on_click(move |_, _, cx| tell(&model, cx, |p| pick(p, ix))),
                );
            }
            menu.scrollable(true)
        })
        .into_any_element()
}

/// The configured storage connections to choose one of.
pub(crate) fn storage_picker(
    id: &'static str,
    current: Option<&str>,
    model: &Entity<Model>,
    cx: &App,
    pick: impl Fn(&mut Presenter, &str) + 'static,
) -> AnyElement {
    let destinations = &model.read(cx).presenter().destinations;
    let named = |d: &application::registry::DestinationInfo| {
        format!(
            "{} ({})",
            d.name,
            client_core::presenter::kind_label(&d.kind)
        )
    };
    let shown = destinations
        .iter()
        .find(|d| Some(d.name.as_str()) == current)
        .map_or_else(|| "No storage connection".to_owned(), named);
    let options = destinations
        .iter()
        .map(|d| (named(d).into(), Some(d.name.as_str()) == current))
        .collect();
    let names: Vec<String> = destinations.iter().map(|d| d.name.clone()).collect();
    picker(id, "Storage", shown, options, model, move |p, ix| {
        if let Some(name) = names.get(ix) {
            pick(p, name);
        }
    })
}
