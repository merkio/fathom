//! The dialogs the presenter holds open. Each is a view of its own, made when the presenter
//! opens it and dropped when it closes it; Escape and the backdrop only ask the presenter.

mod connection;
mod instances;
mod palette;
mod review;
mod simple;

use client_core::presenter::Dialog;
use gpui_kit::component::button::Button;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Context, Div, Entity, IntoElement, Pixels, SharedString, Window, div, px,
};

use crate::model::Model;
use crate::theme::palette;

/// A dialog to show: its contents, how wide it is, and what it is called.
pub(crate) struct Built {
    pub view: AnyView,
    pub width: Pixels,
    pub title: SharedString,
    /// What Enter does where no control takes it, if anything.
    pub confirm: Option<fn(&mut client_core::presenter::Presenter)>,
}

pub(crate) fn build(
    dialog: Dialog,
    model: &Entity<Model>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    let m = model.clone();
    match dialog {
        Dialog::ConnectionForm => connection::build(m, window, cx),
        Dialog::Instances => instances::build(m, window, cx),
        Dialog::Palette => palette::build(m, window, cx),
        Dialog::Review => review::build(m, cx),
        Dialog::SwitchDatabase => simple::switch(m, cx),
        Dialog::DeleteConnection => simple::delete_connection(m, cx),
        Dialog::CellViewer => simple::viewer(m, window, cx),
        Dialog::SaveQuery => simple::save_query(m, window, cx),
        Dialog::Shortcuts => simple::shortcuts(m, cx),
    }
}

/// The line under a dialog's title.
fn subtitle(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_color(palette(cx).text_muted).child(text.into())
}

/// The row of buttons at the bottom.
fn footer() -> Div {
    div().flex().items_center().justify_end().gap_2().pt_2()
}

/// A labelled input of a form.
fn field(label: &'static str, control: impl IntoElement, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_size(px(12.))
                .text_color(palette(cx).text_muted)
                .child(label),
        )
        .child(control)
}

/// A button that tells the presenter something.
fn tell<V: 'static>(
    button: Button,
    model: &Entity<Model>,
    cx: &mut Context<V>,
    f: impl Fn(&mut client_core::presenter::Presenter) + 'static,
) -> Button {
    let model = model.clone();
    button.on_click(cx.listener(move |_, _, _, cx| {
        model.update(cx, |m, cx| m.act(cx, |p| f(p)));
    }))
}
